// SPDX-License-Identifier: Apache-2.0
//! Focused clean-room tests covering `Tx`/`Rx`, `WireCodec`/`WireEnvelope`,
//! `UMessage`, `LeaseError`, and `Loopback`.
#![forbid(unsafe_code)]

mod common;

use common::{bidi_setup, route_setup, CompactWire, Outcome, TRACE_00, V7_ID, V7_REPLY_ID};
use up_core::frame::{AdmissionPath, PayloadSizing, TransportOrigin};
use up_core::lease::{LeaseError, LeaseTable, RxLease, TxReservation};
use up_core::loopback::LOOPBACK_ALIGN;
use up_core::prelude::*;
use up_core::profiles::{CompactBus, CompactFrame, EcuAttributes, EcuBus};

/// Simple 2-byte header (magic + payload length) and 1-byte XOR-checksum trailer envelope.
struct ChecksumEnvelope {
    magic: u8,
}

impl WireEnvelope for ChecksumEnvelope {
    fn header_len(&self) -> usize {
        2
    }

    fn trailer_len(&self) -> usize {
        1
    }

    fn seal(
        &self,
        header: &mut [u8],
        payload: &[u8],
        trailer: &mut [u8],
    ) -> Result<(), UStatusCode> {
        let len_u8 = u8::try_from(payload.len()).map_err(|_| UStatusCode::OUT_OF_RANGE)?;
        let [h0, h1] = header else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let [t0] = trailer else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *h0 = self.magic;
        *h1 = len_u8;
        let mut xor = self.magic ^ len_u8;
        for &b in payload {
            xor ^= b;
        }
        *t0 = xor;
        Ok(())
    }

    fn verify<'a>(&self, frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        if frame.len() < 3 {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let (&magic, &len_u8) = (
            frame.first().ok_or(UStatusCode::INVALID_ARGUMENT)?,
            frame.get(1).ok_or(UStatusCode::INVALID_ARGUMENT)?,
        );
        if magic != self.magic {
            return Err(UStatusCode::DATA_LOSS);
        }
        let expected_len = usize::from(len_u8);
        let payload_end = 2usize
            .checked_add(expected_len)
            .ok_or(UStatusCode::OUT_OF_RANGE)?;
        let total_len = payload_end
            .checked_add(1)
            .ok_or(UStatusCode::OUT_OF_RANGE)?;
        if frame.len() != total_len {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let payload = frame
            .get(2..payload_end)
            .ok_or(UStatusCode::INVALID_ARGUMENT)?;
        let &tag = frame
            .get(payload_end)
            .ok_or(UStatusCode::INVALID_ARGUMENT)?;
        let mut xor = magic ^ len_u8;
        for &b in payload {
            xor ^= b;
        }
        if xor != tag {
            return Err(UStatusCode::DATA_LOSS);
        }
        Ok(payload)
    }
}

/// Simple big-endian `(u16, u32)` payload codec for exercising `WireCodec` + `Tx::send_with`.
struct PairCodec(WireFormatId);

impl WireCodec for PairCodec {
    type Message = (u16, u32);

    fn wire_format(&self) -> WireFormatId {
        self.0
    }

    fn encode(&self, msg: &(u16, u32), out: &mut [u8]) -> Result<usize, UStatusCode> {
        let [a0, a1] = msg.0.to_be_bytes();
        let [b0, b1, b2, b3] = msg.1.to_be_bytes();
        let dst = out.get_mut(..6).ok_or(UStatusCode::RESOURCE_EXHAUSTED)?;
        dst.copy_from_slice(&[a0, a1, b0, b1, b2, b3]);
        Ok(6)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut (u16, u32)) -> Result<(), UStatusCode> {
        let &[a0, a1, b0, b1, b2, b3] = bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *out = (
            u16::from_be_bytes([a0, a1]),
            u32::from_be_bytes([b0, b1, b2, b3]),
        );
        Ok(())
    }
}

#[test]
fn umessage_constructors_builders_and_rpc_round_trip() -> Outcome {
    let caller: UUri = "/AA/1/1/0".parse()?;
    let method: UUri = "/BB/1/1/7".parse()?;
    let topic: UUri = "/CC/1/1/8001".parse()?;
    let auth_sink: UUri = "//vehicle-2/FFFF/FFFF/FF/FFFF".parse()?;

    // Empty message fails validation and framing.
    let empty = UMessage::empty();
    assert_eq!(empty.attributes(), None);
    assert_eq!(empty.payload(), None);
    assert_eq!(empty.payload_len(), None);
    assert_eq!(empty.kind(), None);
    assert_eq!(empty.id(), None);
    assert_eq!(empty.source(), None);
    assert_eq!(empty.sink(), None);
    assert_eq!(empty.encoding(), None);
    assert_eq!(
        empty.to_frame_meta_ref(WireFormatId(1)),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(
        empty.response_to(V7_REPLY_ID),
        Err(UAttributesValidationError::MissingAttributes)
    );

    // Publish with authority sink, priority, TTL, traceparent, and payload.
    let pub_msg = UMessage::publish(V7_ID, TopicAddress::new(&topic)?)?
        .with_sink(&auth_sink)
        .with_priority(UPriority::CS3)
        .with_ttl(TtlMs::SEC_5)
        .with_traceparent(TRACE_00)
        .with_payload(EncodingId(1), b"temp=22");
    assert!(pub_msg.can_send());
    assert_eq!(pub_msg.kind(), Some(UMessageType::Publish));
    assert_eq!(pub_msg.id(), Some(V7_ID));
    assert_eq!(pub_msg.source(), Some(&topic));
    assert_eq!(pub_msg.sink(), Some(&auth_sink));
    assert_eq!(pub_msg.encoding(), Some(EncodingId(1)));
    assert_eq!(pub_msg.payload_len(), Some(7));

    // Notification constructor.
    let notif = UMessage::notification(
        V7_ID,
        TopicAddress::new(&topic)?,
        ReplyAddress::new(&caller)?,
    )?
    .with_payload(EncodingId(2), b"bell");
    assert!(notif.can_send());
    assert_eq!(notif.kind(), Some(UMessageType::Notification));

    // Request -> Loopback -> Response round-trip using first-class UMessage.
    let req_msg = UMessage::request(
        V7_ID,
        ReplyAddress::new(&caller)?,
        MethodAddress::new(&method)?,
        TtlMs::SEC_1,
    )?
    .with_priority(UPriority::CS5)
    .with_permission_level(4)
    .with_token(b"jwt-secret")
    .with_payload(EncodingId(1), b"get");
    assert!(req_msg.can_send());

    let mut bus = EcuBus::<4, 64>::new(TransportOrigin(1));
    let setup = bidi_setup(64)?;
    let req_route = bus.prepare_tx(
        RouteSpec::new(&caller, Some(&method), WireFormatId(1)),
        setup,
    )?;
    let res_route = bus.prepare_tx(
        RouteSpec::new(&method, Some(&caller), WireFormatId(1)),
        setup,
    )?;

    bus.send(req_route, &req_msg, WireFormatId(1))?;

    let req_mark = bus.drain_mark();
    let mut captured_req = EcuAttributes::EMPTY;
    let req_payload = bus
        .recv(req_route, req_mark, |incoming| {
            assert_eq!(incoming.payload(), Some(&b"get"[..]));
            assert_eq!(
                incoming.attributes().and_then(|a| a.permission_level),
                Some(4)
            );
            let direct_reply = incoming
                .response_to(V7_REPLY_ID)
                .map_err(|e| e.to_status_code())?
                .with_commstatus(UStatusCode::OK)
                .with_payload(EncodingId(1), b"42");
            assert!(direct_reply.can_send());
            if let Some(hdr) = incoming.attributes() {
                captured_req
                    .copy_from_raw_ref(hdr)
                    .map_err(|e| e.to_status_code())?;
            }
            Ok(incoming.payload().unwrap_or(&[]).to_vec())
        })?
        .ok_or("missing request")?;
    assert_eq!(req_payload, b"get");

    let reply = UMessage::response(V7_REPLY_ID, &captured_req.as_attributes_ref())?
        .with_commstatus(UStatusCode::OK)
        .with_payload(EncodingId(1), b"42");
    assert!(reply.can_send());
    bus.send(res_route, &reply, WireFormatId(1))?;

    let res_mark = bus.drain_mark();
    let reply_body = bus.recv(res_route, res_mark, |reply| {
        assert_eq!(reply.kind(), Some(UMessageType::Response));
        assert_eq!(reply.id(), Some(V7_REPLY_ID));
        assert_eq!(reply.attributes().and_then(|a| a.request_id), Some(V7_ID));
        assert_eq!(
            reply.attributes().and_then(|a| a.commstatus),
            Some(UStatusCode::OK)
        );
        assert_eq!(reply.source(), Some(&method));
        assert_eq!(reply.sink(), Some(&caller));
        Ok(reply.payload().unwrap_or(&[]).to_vec())
    })?;
    assert_eq!(reply_body, Some(b"42".to_vec()));
    assert_eq!(bus.free_slots(), 4);
    assert!(bus.verify_free_slots_wiped());
    Ok(())
}

#[test]
fn wire_codec_and_envelope_compose_with_tx_send_with_and_rx_recv() -> Outcome {
    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let codec = PairCodec(WireFormatId(9));
    let env = ChecksumEnvelope { magic: 0xA5 };

    // Direct encode_framed / decode_framed with ChecksumEnvelope + tail zeroing.
    let mut raw = [0xFFu8; 16];
    let framed_len = encode_framed(&codec, &env, &(0x1234, 0x5678_9ABC), &mut raw)?;
    assert_eq!(framed_len, 2 + 6 + 1);
    assert_eq!(&raw[framed_len..], &[0u8; 7]);

    let mut out = (0u16, 0u32);
    decode_framed(&codec, &env, &raw[..framed_len], &mut out)?;
    assert_eq!(out, (0x1234, 0x5678_9ABC));

    // Tampered payload byte fails verification with DATA_LOSS.
    let mut tampered = raw;
    tampered[4] ^= 0x01;
    assert_eq!(
        decode_framed(&codec, &env, &tampered[..framed_len], &mut out),
        Err(UStatusCode::DATA_LOSS)
    );

    // Tampered header magic fails verification with DATA_LOSS.
    let mut bad_magic = raw;
    bad_magic[0] = 0x5A;
    assert_eq!(
        decode_framed(&codec, &env, &bad_magic[..framed_len], &mut out),
        Err(UStatusCode::DATA_LOSS)
    );

    // Short frame rejected before envelope verify.
    assert_eq!(
        decode_framed(&codec, &env, &raw[..2], &mut out),
        Err(UStatusCode::INVALID_ARGUMENT)
    );

    // Short destination buffer leaves buffer untouched on RESOURCE_EXHAUSTED.
    let mut tiny = [0xEEu8; 2];
    assert_eq!(
        encode_framed(&codec, &env, &(1, 2), &mut tiny),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    assert_eq!(tiny, [0xEEu8; 2]);

    // End-to-end zero-copy Tx::send_with + encode_framed -> Rx::recv + decode_framed.
    let mut bus = CompactBus::<2, 32>::new(TransportOrigin(4));
    let setup = bidi_setup(32)?;
    let route = bus.prepare_tx(RouteSpec::new(&topic, None, codec.wire_format()), setup)?;

    let header =
        UAttributesRef::publish(V7_ID, TopicAddress::new(&topic)?)?.with_encoding(EncodingId(1));
    let meta = FrameMetaRef::for_len(&header, Some(16), codec.wire_format())?;

    bus.send_with(route, &meta, |slot| {
        encode_framed(&codec, &env, &(0xCAFE, 0xDEAD_BEEF), slot)
    })?;

    let mark = bus.drain_mark();
    let lease = bus.poll(route, mark)?.ok_or("missing framed message")?;
    // Loopback shrinks stored payload_len to exact committed bytes (9) and wipes tail (9..32).
    assert_eq!(bus.meta(&lease)?.payload_len(), Some(9));
    assert!(bus.verify_loan_tail_wiped(&lease));
    let mut decoded = (0u16, 0u32);
    decode_framed(
        &codec,
        &env,
        bus.payload(&lease)?.ok_or("missing payload")?,
        &mut decoded,
    )?;
    assert_eq!(decoded, (0xCAFE, 0xDEAD_BEEF));
    assert_eq!(bus.release(lease)?, ReleaseOutcome::ExclusiveScrubbed);
    assert!(bus.verify_free_slots_wiped());

    // FrameMeta::decode_attributes_into with WireCodec (CompactWire).
    let wire = CompactWire::<512, 128> {
        format: WireFormatId(7),
        mask: 0x3C,
    };
    let mut attrs = EcuAttributes::EMPTY;
    attrs.copy_from_raw_ref(&header)?;
    let mut enc_buf = [0u8; 128];
    let n = encode_framed(&wire, &NoEnvelope, &attrs, &mut enc_buf)?;
    let mut decoded_frame = up_core::profiles::EcuFrame::EMPTY;
    decoded_frame.decode_attributes_into(&wire, &enc_buf[..n], Some(4))?;
    assert_eq!(*decoded_frame.attributes(), header);
    assert_eq!(decoded_frame.payload_len(), Some(4));
    assert_eq!(decoded_frame.wire_format(), WireFormatId(7));

    // Encoding/payload mismatch clears destination fail-closed.
    assert_eq!(
        decoded_frame.decode_attributes_into(&wire, &enc_buf[..n], None),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(decoded_frame.payload_len(), None);
    assert_eq!(decoded_frame.attributes().id(), None);
    Ok(())
}

#[test]
fn encode_framed_wipes_buffer_on_codec_or_seal_error() {
    struct BuggyCodec(UStatusCode, Option<usize>);
    impl WireCodec for BuggyCodec {
        type Message = ();
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(1)
        }
        fn encode(&self, _msg: &(), out: &mut [u8]) -> Result<usize, UStatusCode> {
            out.fill(0xAA);
            match self.1 {
                Some(over) => Ok(over),
                None => Err(self.0),
            }
        }
        fn decode_into(&self, _bytes: &[u8], _out: &mut ()) -> Result<(), UStatusCode> {
            Err(UStatusCode::OK)
        }
    }

    struct FailingEnvelope(UStatusCode);
    impl WireEnvelope for FailingEnvelope {
        fn header_len(&self) -> usize {
            2
        }
        fn trailer_len(&self) -> usize {
            2
        }
        fn seal(
            &self,
            header: &mut [u8],
            _p: &[u8],
            trailer: &mut [u8],
        ) -> Result<(), UStatusCode> {
            header.fill(0xBB);
            trailer.fill(0xCC);
            Err(self.0)
        }
        fn verify<'a>(&self, _frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
            Err(self.0)
        }
    }

    let env = ChecksumEnvelope { magic: 1 };

    // Codec returning bogus Err(OK) normalizes to INTERNAL and wipes buffer.
    let mut buf = [0x99u8; 10];
    assert_eq!(
        encode_framed(&BuggyCodec(UStatusCode::OK, None), &env, &(), &mut buf),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(buf, [0u8; 10]);

    // Codec returning written > body_room.len() fails with INTERNAL and wipes buffer.
    let mut buf2 = [0x99u8; 10];
    assert_eq!(
        encode_framed(&BuggyCodec(UStatusCode::OK, Some(99)), &env, &(), &mut buf2),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(buf2, [0u8; 10]);

    // Failing seal wipes header, payload, and trailer and normalizes bogus OK to INTERNAL.
    let mut buf3 = [0x99u8; 12];
    assert_eq!(
        encode_framed(
            &PairCodec(WireFormatId(1)),
            &FailingEnvelope(UStatusCode::OK),
            &(1, 2),
            &mut buf3
        ),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(buf3, [0u8; 12]);

    // decode_framed normalizes bogus OK from verify and decode_into to INTERNAL.
    assert_eq!(
        decode_framed(
            &BuggyCodec(UStatusCode::OK, None),
            &NoEnvelope,
            b"abc",
            &mut ()
        ),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(
        decode_framed(
            &PairCodec(WireFormatId(1)),
            &FailingEnvelope(UStatusCode::OK),
            &[0u8; 8],
            &mut (0, 0),
        ),
        Err(UStatusCode::INTERNAL)
    );

    // NoEnvelope rejects non-empty header/trailer passed directly to seal.
    let mut h = [0u8; 1];
    let mut t = [0u8; 0];
    assert_eq!(
        NoEnvelope.seal(&mut h, b"", &mut t),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
}

#[test]
fn wire_encode_and_decode_exact_fit_boundaries() -> Outcome {
    struct EmptyCodec;
    impl WireCodec for EmptyCodec {
        type Message = ();
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(10)
        }
        fn encode(&self, _msg: &(), _out: &mut [u8]) -> Result<usize, UStatusCode> {
            Ok(0)
        }
        fn decode_into(&self, bytes: &[u8], _out: &mut ()) -> Result<(), UStatusCode> {
            if bytes.is_empty() {
                Ok(())
            } else {
                Err(UStatusCode::INVALID_ARGUMENT)
            }
        }
    }

    struct VerifyReturnsDataLoss;
    impl WireEnvelope for VerifyReturnsDataLoss {
        fn header_len(&self) -> usize {
            2
        }
        fn trailer_len(&self) -> usize {
            1
        }
        fn seal(
            &self,
            _header: &mut [u8],
            _payload: &[u8],
            _trailer: &mut [u8],
        ) -> Result<(), UStatusCode> {
            Ok(())
        }
        fn verify<'a>(&self, _frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
            Err(UStatusCode::DATA_LOSS)
        }
    }

    let codec = PairCodec(WireFormatId(9));
    let env = ChecksumEnvelope { magic: 0xA5 };

    // Exact-fit non-empty payload: written == max_body (6) and total == out.len() (9).
    let mut exact_pair = [0xFFu8; 9];
    let n = encode_framed(&codec, &env, &(0x1357, 0x2468_ACE0), &mut exact_pair)?;
    assert_eq!(n, 9);
    let mut pair_out = (0u16, 0u32);
    decode_framed(&codec, &env, &exact_pair, &mut pair_out)?;
    assert_eq!(pair_out, (0x1357, 0x2468_ACE0));

    // Exact-fit empty payload: head == payload_end (2), max_body == written == 0,
    // and decode_framed accepts frame.len() == overhead (3).
    let mut exact_empty = [0xFFu8; 3];
    let empty_n = encode_framed(&EmptyCodec, &env, &(), &mut exact_empty)?;
    assert_eq!(empty_n, 3);
    assert_eq!(exact_empty, [0xA5, 0, 0xA5]);
    let mut unit_out = ();
    decode_framed(&EmptyCodec, &env, &exact_empty, &mut unit_out)?;

    // Exact-fit empty buffer with NoEnvelope (overhead == 0, out.len() == 0, frame.len() == 0).
    let mut zero_buf = [0u8; 0];
    assert_eq!(
        encode_framed(&EmptyCodec, &NoEnvelope, &(), &mut zero_buf),
        Ok(0)
    );
    decode_framed(&EmptyCodec, &NoEnvelope, &zero_buf, &mut unit_out)?;

    // Short frame (frame.len() < overhead) fails with INVALID_ARGUMENT before verify() runs.
    assert_eq!(
        decode_framed(
            &EmptyCodec,
            &VerifyReturnsDataLoss,
            &[0u8; 2],
            &mut unit_out
        ),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    Ok(())
}

#[test]
fn loopback_route_directions_sizing_drain_mark_and_bss_lifecycle() -> Outcome {
    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let spec = RouteSpec::new(&topic, None, WireFormatId(1));

    // .bss EMPTY + is_pristine + bind_origin once.
    let mut bus = CompactBus::<2, 16>::EMPTY;
    assert!(bus.is_pristine());
    assert_eq!(bus.origin(), TransportOrigin(0));
    bus.bind_origin(TransportOrigin(7))?;
    assert!(!bus.is_pristine());
    assert_eq!(bus.origin(), TransportOrigin(7));
    assert_eq!(
        bus.bind_origin(TransportOrigin(8)),
        Err(UStatusCode::FAILED_PRECONDITION)
    );

    // Direction enforcement at prepare_tx / prepare_rx.
    let send_only = route_setup(RouteDirection::SendOnly, 8, 16)?;
    let recv_only = route_setup(RouteDirection::ReceiveOnly, 8, 16)?;
    assert_eq!(
        bus.prepare_tx(spec, recv_only),
        Err(UStatusCode::FAILED_PRECONDITION)
    );
    assert_eq!(
        bus.prepare_rx(spec, send_only),
        Err(UStatusCode::FAILED_PRECONDITION)
    );

    // Alignment above LOOPBACK_ALIGN and payload above MTU are refused.
    let bad_align = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::SendOnly,
        LOOPBACK_ALIGN * 2,
        16,
    )?;
    assert_eq!(
        bus.prepare_tx(spec, bad_align),
        Err(UStatusCode::FAILED_PRECONDITION)
    );
    let too_big = route_setup(RouteDirection::SendOnly, 8, 32)?;
    assert_eq!(
        bus.prepare_tx(spec, too_big),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );

    // SendOnly route immediately reclaims & wipes slots on commit, and refuses poll.
    let tx_route = bus.prepare_tx(spec, send_only)?;
    assert_eq!(
        bus.poll(tx_route, bus.drain_mark()),
        Err(UStatusCode::FAILED_PRECONDITION)
    );
    let msg =
        UMessage::publish(V7_ID, TopicAddress::new(&topic)?)?.with_payload(EncodingId(1), b"fire");
    bus.send(tx_route, &msg, WireFormatId(1))?;
    assert_eq!(bus.free_slots(), 2);
    assert!(bus.verify_free_slots_wiped());

    // ReceiveOnly route refuses send/reserve.
    let rx_route = bus.prepare_rx(spec, recv_only)?;
    assert_eq!(
        bus.send(rx_route, &msg, WireFormatId(1)),
        Err(SettledCommitError::not_exposed(
            UStatusCode::FAILED_PRECONDITION
        ))
    );
    // Retire is idempotent on already-closed generations.
    bus.retire_tx(tx_route)?;
    bus.retire_tx(tx_route)?;
    bus.retire_rx(rx_route)?;
    bus.retire_rx(rx_route)?;

    // Fixed sizing rejects short writes and wipes slot.
    let fixed = bidi_setup(16)?.with_sizing(PayloadSizing::Fixed);
    let bidi = bus.prepare_tx(spec, fixed)?;
    let hdr =
        UAttributesRef::publish(V7_ID, TopicAddress::new(&topic)?)?.with_encoding(EncodingId(1));
    let meta8 = FrameMetaRef::for_len(&hdr, Some(8), WireFormatId(1))?;
    assert_eq!(
        bus.send_with(bidi, &meta8, |slot| {
            slot[..4].copy_from_slice(b"half");
            Ok(4)
        }),
        Err(SettledCommitError::not_exposed(
            UStatusCode::INVALID_ARGUMENT
        ))
    );
    assert_eq!(bus.free_slots(), 2);
    assert!(bus.verify_free_slots_wiped());

    // Closure error in send_with aborts & wipes slot; bogus OK normalizes to INTERNAL.
    assert_eq!(
        bus.send_with(bidi, &meta8, |slot| {
            slot.fill(0x55);
            Err(UStatusCode::OK)
        }),
        Err(SettledCommitError::not_exposed(UStatusCode::INTERNAL))
    );
    assert_eq!(bus.free_slots(), 2);
    assert!(bus.verify_free_slots_wiped());

    // DrainMark excludes frames committed after mark was captured.
    bus.send_with(bidi, &meta8, |slot| {
        slot.copy_from_slice(b"first000");
        Ok(8)
    })?;
    let mark = bus.drain_mark();
    bus.send_with(bidi, &meta8, |slot| {
        slot.copy_from_slice(b"second00");
        Ok(8)
    })?;
    let first = bus.recv(bidi, mark, |m| Ok(m.payload().unwrap_or(&[]).to_vec()))?;
    assert_eq!(first, Some(b"first000".to_vec()));
    assert_eq!(bus.recv(bidi, mark, |_| Ok(()))?, None);
    let second = bus.recv(bidi, bus.drain_mark(), |m| {
        Ok(m.payload().unwrap_or(&[]).to_vec())
    })?;
    assert_eq!(second, Some(b"second00".to_vec()));

    // clear_all wipes queued frames and invalidates open routes.
    bus.send_with(bidi, &meta8, |slot| {
        slot.copy_from_slice(b"queued00");
        Ok(8)
    })?;
    assert_eq!(bus.free_slots(), 1);
    bus.clear_all();
    assert_eq!(bus.free_slots(), 2);
    assert!(bus.verify_free_slots_wiped());
    assert_eq!(
        bus.poll(bidi, bus.drain_mark()),
        Err(UStatusCode::NOT_FOUND)
    );

    // Verify LeaseTable::unloan preserves queue order and LeaseError recovers foreign tokens.
    let mut t1 = LeaseTable::<2>::new(TransportOrigin(1));
    let mut t2 = LeaseTable::<2>::new(TransportOrigin(2));
    let r = RouteHandle::new(TransportOrigin(1), 0, 0);
    let tx = t1.reserve(r, 8)?;
    t1.commit(tx, 5)?;
    let loan = t1.take_ready(r, t1.drain_mark()).ok_or("missing loan")?;
    let foreign_err: LeaseError<RxLease> = t2.unloan(loan).expect_err("foreign unloan");
    assert_eq!(foreign_err.status(), UStatusCode::FAILED_PRECONDITION);
    assert!(foreign_err.token().is_some());
    let recovered = foreign_err.into_token().ok_or("lost loan")?;
    t1.unloan(recovered)?;
    let again = t1
        .take_ready(r, t1.drain_mark())
        .ok_or("missing unloaned")?;
    assert_eq!(t1.ready_len(&again), Ok(5));
    t1.release(again)?;
    let bogus_tx = TxReservation::issue(TransportOrigin(1), 0, 0, 8);
    assert_eq!(
        t1.abort(bogus_tx)
            .expect_err("forged local tx")
            .into_token(),
        None
    );
    let _ = CompactFrame::EMPTY;
    Ok(())
}

struct RoundtripExpect<'a> {
    encoded_meta: &'a [u8],
    payload: &'a [u8],
    access: LoanAccessClass,
    drain_profile: DrainProfile,
    release: ReleaseOutcome,
}

/// Generic caller forwarding one frame from an ingress `R: Rx` into an egress
/// `T: Tx` across `Held` and `SourceAccess` routes, verifying encoded metadata
/// passthrough, `payload()` refusal on `SourceAccess`, `copy_payload_into()`,
/// lease evidence (including non-zero aligned `payload_base`), exact finite
/// drain profile, release outcomes, and `NotExposed` commit refusal.
fn generic_roundtrip<T: Tx, R: Rx>(
    egress: &mut T,
    ingress: &mut R,
    egress_route: RouteHandle,
    ingress_route: RouteHandle,
    expect: &RoundtripExpect<'_>,
) -> Outcome {
    let profile = ingress.drain_profile(ingress_route)?;
    assert_eq!(profile, expect.drain_profile);

    let mark = ingress.drain_mark();
    let lease = ingress
        .poll(ingress_route, mark)?
        .ok_or("missing polled ingress frame")?;

    // Original encoded metadata bytes preserved verbatim without re-encoding.
    let raw_meta = ingress.metadata_bytes(&lease)?;
    assert_eq!(raw_meta, Some(expect.encoded_meta));
    let meta = ingress.meta(&lease)?;
    let expected_len = u32::try_from(expect.payload.len())?;
    assert_eq!(meta.payload_len(), Some(expected_len));

    // Per-arrival lease evidence matches route access class, buffer address, and committed shape.
    let evidence = ingress.lease_evidence(&lease)?;
    assert!(evidence.is_valid());
    assert_ne!(evidence.payload_base, 0);
    assert_eq!(
        evidence.payload_base & (evidence.payload_align as usize).wrapping_sub(1),
        0
    );
    assert_eq!(evidence.access_class, expect.access);
    assert_eq!(evidence.initialized_len, expected_len);
    assert!(evidence.extent >= expected_len);
    assert!(evidence.payload_align.is_power_of_two());
    assert_eq!(evidence.generation, lease.generation());

    // Direct `&[u8]` borrow must succeed on Held and MUST fail on SourceAccess.
    match expect.access {
        LoanAccessClass::Held => {
            let borrowed = ingress.payload(&lease)?.ok_or("missing held payload")?;
            assert_eq!(borrowed, expect.payload);
            assert_eq!(evidence.payload_base, borrowed.as_ptr().addr());
            assert_eq!(ingress.message(&lease)?.payload(), Some(expect.payload));
        }
        LoanAccessClass::SourceAccess => {
            assert_eq!(
                ingress.payload(&lease),
                Err(UStatusCode::FAILED_PRECONDITION)
            );
            assert_eq!(
                ingress.message(&lease),
                Err(UStatusCode::FAILED_PRECONDITION)
            );
        }
    }

    // Undersized copy destination fails closed without touching destination bytes.
    if !expect.payload.is_empty() {
        let mut tiny = vec![0xA5u8; expect.payload.len().saturating_sub(1)];
        assert_eq!(
            ingress.copy_payload_into(&lease, &mut tiny),
            Err(UStatusCode::RESOURCE_EXHAUSTED)
        );
        assert!(tiny.iter().all(|&b| b == 0xA5));
    }

    // Forward opaque encoded metadata and payload directly into egress Tx slot.
    let reservation = egress.reserve(egress_route, &meta, raw_meta)?;
    let copied_len = {
        let slot = egress.slot_mut(&reservation)?;
        ingress
            .copy_payload_into(&lease, slot)?
            .ok_or("expected present payload copy")?
    };
    assert_eq!(copied_len, expect.payload.len());
    let written = u32::try_from(copied_len)?;
    egress.commit(reservation, Some(written))?;

    // Pre-exposure commit failure (written > reserved capacity) MUST report NotExposed.
    let bad_res = egress.reserve(egress_route, &meta, raw_meta)?;
    let over_err = egress
        .commit(bad_res, Some(written.saturating_add(1)))
        .err()
        .ok_or("oversized commit must fail")?;
    assert_eq!(over_err.status(), UStatusCode::INVALID_ARGUMENT);
    assert_eq!(over_err.exposure(), CommitExposure::NotExposed);
    assert!(!over_err.is_uncertain());
    assert!(over_err.into_token().is_none());

    // Release ingress lease and check honest per-route disposition.
    assert_eq!(ingress.release(lease)?, expect.release);
    Ok(())
}

/// Generic caller verifying that a post-exposure commit fault reports
/// `CommitExposure::Uncertain` (never `NotExposed`), fails closed to
/// non-retryable `UNKNOWN` when coerced to a bare `UStatusCode`, and leaves the
/// exposed frame observable on receive.
fn generic_uncertain_commit<B: Tx + Rx>(
    bus: &mut B,
    route: RouteHandle,
    meta: &FrameMetaRef<'_>,
    expect: &RoundtripExpect<'_>,
    expected_status: UStatusCode,
) -> Outcome {
    let reservation = bus.reserve(route, meta, Some(expect.encoded_meta))?;
    bus.slot_mut(&reservation)?.copy_from_slice(expect.payload);
    let written = u32::try_from(expect.payload.len())?;

    let err = bus
        .commit(reservation, Some(written))
        .err()
        .ok_or("armed post-exposure commit fault must return Err")?;
    assert_eq!(err.status(), UStatusCode::UNKNOWN);
    assert!(!err.status().is_retryable());
    assert_eq!(err.exposure(), CommitExposure::Uncertain);
    assert!(err.is_uncertain());
    let settled = err.settled();
    assert_eq!(settled.status(), UStatusCode::UNKNOWN);
    assert!(!settled.status().is_retryable());
    assert_eq!(
        settled.nonzero_status(),
        up_core::status::NonZeroStatusCode::UNKNOWN
    );
    assert!(!settled.nonzero_status().is_retryable());
    assert_eq!(
        settled.raw_status_for_diagnostics().as_status_code(),
        expected_status
    );
    assert_eq!(settled.exposure(), CommitExposure::Uncertain);
    assert!(!settled.is_safe_to_retry());
    assert_eq!(settled.fault_class(), FaultClass::Integrity);
    let bare = UStatusCode::from(err);
    assert_eq!(bare, UStatusCode::UNKNOWN);
    assert!(!bare.is_retryable());

    // Frame was genuinely exposed to the receiver; caller must not retry.
    let mark = bus.drain_mark();
    let lease = bus
        .poll(route, mark)?
        .ok_or("uncertain commit must leave exposed frame observable on rx")?;
    assert_eq!(bus.metadata_bytes(&lease)?, Some(expect.encoded_meta));
    let mut copied = vec![0u8; expect.payload.len()];
    assert_eq!(
        bus.copy_payload_into(&lease, &mut copied)?,
        Some(expect.payload.len())
    );
    assert_eq!(&copied[..], expect.payload);
    assert_eq!(bus.release(lease)?, expect.release);
    Ok(())
}

/// Generic caller verifying that `Tx::send` and `Tx::send_with` preserve
/// `CommitExposure::Uncertain` (`is_safe_to_retry() == false`) when commit
/// fails after exposure, and coerce to non-retryable `UStatusCode::UNKNOWN`
/// when collapsed to a bare status.
fn generic_uncertain_send_helpers<B: Tx + Rx>(
    bus: &mut B,
    route: RouteHandle,
    msg: &UMessage<'_>,
    meta: &FrameMetaRef<'_>,
    expect: &RoundtripExpect<'_>,
    arm: &mut dyn FnMut(&mut B),
) -> Outcome {
    let format = meta.wire_format();
    // 1. `Tx::send` preserves `CommitExposure::Uncertain` and forbids retry.
    arm(bus);
    let send_err = bus
        .send(route, msg, format)
        .err()
        .ok_or("armed post-exposure send must return Err")?;
    assert_eq!(send_err.status(), UStatusCode::UNKNOWN);
    assert!(!send_err.status().is_retryable());
    assert_eq!(
        send_err.nonzero_status(),
        up_core::status::NonZeroStatusCode::UNKNOWN
    );
    assert_eq!(
        send_err.raw_status_for_diagnostics(),
        up_core::status::NonZeroStatusCode::UNAVAILABLE
    );
    assert_eq!(send_err.exposure(), CommitExposure::Uncertain);
    assert!(send_err.is_uncertain());
    assert!(!send_err.is_safe_to_retry());
    assert_eq!(send_err.fault_class(), FaultClass::Integrity);
    assert_eq!(UStatusCode::from(send_err), UStatusCode::UNKNOWN);
    assert!(!UStatusCode::from(send_err).is_retryable());

    let lease1 = bus
        .poll(route, bus.drain_mark())?
        .ok_or("uncertain send must leave queued frame observable")?;
    let mut copied1 = vec![0u8; expect.payload.len()];
    assert_eq!(
        bus.copy_payload_into(&lease1, &mut copied1)?,
        Some(expect.payload.len())
    );
    assert_eq!(&copied1[..], expect.payload);
    assert_eq!(bus.release(lease1)?, expect.release);

    // 2. `Tx::send_with` preserves `CommitExposure::Uncertain` and forbids retry.
    arm(bus);
    let send_with_err = bus
        .send_with(route, meta, |slot| {
            slot.copy_from_slice(expect.payload);
            Ok(expect.payload.len())
        })
        .err()
        .ok_or("armed post-exposure send_with must return Err")?;
    assert_eq!(send_with_err.status(), UStatusCode::UNKNOWN);
    assert!(!send_with_err.status().is_retryable());
    assert_eq!(
        send_with_err.nonzero_status(),
        up_core::status::NonZeroStatusCode::UNKNOWN
    );
    assert_eq!(
        send_with_err.raw_status_for_diagnostics(),
        up_core::status::NonZeroStatusCode::UNAVAILABLE
    );
    assert_eq!(send_with_err.exposure(), CommitExposure::Uncertain);
    assert!(send_with_err.is_uncertain());
    assert!(!send_with_err.is_safe_to_retry());
    assert_eq!(send_with_err.fault_class(), FaultClass::Integrity);
    assert_eq!(UStatusCode::from(send_with_err), UStatusCode::UNKNOWN);
    assert!(!UStatusCode::from(send_with_err).is_retryable());

    let lease2 = bus
        .poll(route, bus.drain_mark())?
        .ok_or("uncertain send_with must leave queued frame observable")?;
    let mut copied2 = vec![0u8; expect.payload.len()];
    assert_eq!(
        bus.copy_payload_into(&lease2, &mut copied2)?,
        Some(expect.payload.len())
    );
    assert_eq!(&copied2[..], expect.payload);
    assert_eq!(bus.release(lease2)?, expect.release);
    Ok(())
}

#[test]
fn generic_caller_covers_held_source_access_metadata_and_exposure() -> Outcome {
    /// Non-`Send`, non-`Sync` single-worker wrapper proving `Tx` and `Rx` carry
    /// no thread-safety supertrait bounds and simulating post-exposure commit
    /// acknowledgement loss purely inside tests (zero test hooks in `up-core`).
    struct SingleWorkerBus {
        inner: CompactBus<4, 64>,
        next_commit_ack_loss: Option<UStatusCode>,
        _not_send_or_sync: core::marker::PhantomData<*const ()>,
    }

    impl SingleWorkerBus {
        fn arm_commit_ack_loss(&mut self, code: UStatusCode) {
            self.next_commit_ack_loss = Some(code);
        }
    }

    impl Tx for SingleWorkerBus {
        fn prepare_tx(
            &mut self,
            spec: RouteSpec<'_>,
            setup: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            self.inner.prepare_tx(spec, setup)
        }
        fn retire_tx(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
            self.inner.retire_tx(route)
        }
        fn reserve(
            &mut self,
            route: RouteHandle,
            meta: &FrameMetaRef<'_>,
            encoded_meta: Option<&[u8]>,
        ) -> Result<TxReservation, UStatusCode> {
            self.inner.reserve(route, meta, encoded_meta)
        }
        fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
            self.inner.slot_mut(reservation)
        }
        fn commit(
            &mut self,
            reservation: TxReservation,
            written: Option<u32>,
        ) -> Result<(), LeaseError<TxReservation>> {
            self.inner.commit(reservation, written)?;
            if let Some(code) = self.next_commit_ack_loss.take() {
                return Err(LeaseError::uncertain(code));
            }
            Ok(())
        }
        fn abort(&mut self, reservation: TxReservation) -> Result<(), LeaseError<TxReservation>> {
            self.inner.abort(reservation)
        }
    }

    impl Rx for SingleWorkerBus {
        fn prepare_rx(
            &mut self,
            spec: RouteSpec<'_>,
            setup: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            self.inner.prepare_rx(spec, setup)
        }
        fn retire_rx(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
            self.inner.retire_rx(route)
        }
        fn drain_profile(&self, route: RouteHandle) -> Result<DrainProfile, UStatusCode> {
            self.inner.drain_profile(route)
        }
        fn drain_mark(&self) -> DrainMark {
            self.inner.drain_mark()
        }
        fn poll(
            &mut self,
            route: RouteHandle,
            mark: DrainMark,
        ) -> Result<Option<RxLease>, UStatusCode> {
            self.inner.poll(route, mark)
        }
        fn meta(&self, lease: &RxLease) -> Result<FrameMetaRef<'_>, UStatusCode> {
            self.inner.meta(lease)
        }
        fn metadata_bytes(&self, lease: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
            self.inner.metadata_bytes(lease)
        }
        fn lease_evidence(&self, lease: &RxLease) -> Result<LeaseEvidence, UStatusCode> {
            self.inner.lease_evidence(lease)
        }
        fn payload(&self, lease: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
            self.inner.payload(lease)
        }
        fn copy_payload_into(
            &self,
            lease: &RxLease,
            dst: &mut [u8],
        ) -> Result<Option<usize>, UStatusCode> {
            self.inner.copy_payload_into(lease, dst)
        }
        fn release(&mut self, lease: RxLease) -> Result<ReleaseOutcome, LeaseError<RxLease>> {
            self.inner.release(lease)
        }
    }

    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let format = WireFormatId(1);
    let spec = RouteSpec::new(&topic, None, format);
    let header =
        UAttributesRef::publish(V7_ID, TopicAddress::new(&topic)?)?.with_encoding(EncodingId(1));
    let raw_meta = b"\x08\x01\x12\x0copaque-attrs";
    let payload = b"zero-copy-body";

    let mut ingress = SingleWorkerBus {
        inner: CompactBus::<4, 64>::new(TransportOrigin(21)),
        next_commit_ack_loss: None,
        _not_send_or_sync: core::marker::PhantomData,
    };
    let mut egress = CompactBus::<4, 64>::new(TransportOrigin(22));

    let held_setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        64,
        64,
    )?
    .with_max_metadata_len(64);
    let source_setup = RouteSetup::new(
        AdmissionPath::SnapshotUntrustedWriter,
        RouteDirection::Bidirectional,
        64,
        64,
    )?
    .with_max_metadata_len(64);
    assert_eq!(held_setup.loan_access_class(), LoanAccessClass::Held);
    assert_eq!(
        source_setup.loan_access_class(),
        LoanAccessClass::SourceAccess
    );

    let in_held = ingress.prepare_tx(spec, held_setup)?;
    let in_source = ingress.prepare_rx(spec, source_setup)?;
    let out_held = egress.prepare_tx(spec, held_setup)?;

    // Seed ingress Held route, forward via live `generic_roundtrip<T: Tx, R: Rx>` into egress.
    let meta = FrameMetaRef::for_len(&header, Some(payload.len()), format)?;
    let seed_held = ingress.reserve(in_held, &meta, Some(raw_meta))?;
    ingress.slot_mut(&seed_held)?.copy_from_slice(payload);
    ingress.commit(seed_held, Some(u32::try_from(payload.len())?))?;

    let held_expect = RoundtripExpect {
        encoded_meta: raw_meta,
        payload,
        access: LoanAccessClass::Held,
        drain_profile: DrainProfile::CommitOrdered,
        release: ReleaseOutcome::ExclusiveScrubbed,
    };
    let source_expect = RoundtripExpect {
        encoded_meta: raw_meta,
        payload,
        access: LoanAccessClass::SourceAccess,
        drain_profile: DrainProfile::CommitOrdered,
        release: ReleaseOutcome::ExclusiveScrubbed,
    };

    generic_roundtrip(&mut egress, &mut ingress, out_held, in_held, &held_expect)?;

    // Confirm egress received exact encoded metadata + payload verbatim.
    let eg_lease1 = egress
        .poll(out_held, egress.drain_mark())?
        .ok_or("missing forwarded Held frame")?;
    assert_eq!(egress.metadata_bytes(&eg_lease1)?, Some(&raw_meta[..]));
    assert_eq!(egress.payload(&eg_lease1)?, Some(&payload[..]));
    assert_eq!(
        egress.release(eg_lease1)?,
        ReleaseOutcome::ExclusiveScrubbed
    );

    // Seed ingress SourceAccess route, forward via live `generic_roundtrip<T: Tx, R: Rx>`
    // (`payload()` MUST fail with FAILED_PRECONDITION; `copy_payload_into()` copies out).
    let seed_src = ingress.reserve(in_source, &meta, Some(raw_meta))?;
    ingress.slot_mut(&seed_src)?.copy_from_slice(payload);
    ingress.commit(seed_src, Some(u32::try_from(payload.len())?))?;

    generic_roundtrip(
        &mut egress,
        &mut ingress,
        out_held,
        in_source,
        &source_expect,
    )?;

    // Confirm egress received exact encoded metadata + payload verbatim from SourceAccess ingress.
    let eg_lease2 = egress
        .poll(out_held, egress.drain_mark())?
        .ok_or("missing forwarded SourceAccess frame")?;
    assert_eq!(egress.metadata_bytes(&eg_lease2)?, Some(&raw_meta[..]));
    assert_eq!(egress.payload(&eg_lease2)?, Some(&payload[..]));
    assert_eq!(
        egress.release(eg_lease2)?,
        ReleaseOutcome::ExclusiveScrubbed
    );

    // Absent payload on SourceAccess refuses `payload()`, returns `Ok(None)` from
    // `copy_payload_into`, and reports `payload_base == 0`.
    let absent_hdr = UAttributesRef::publish(V7_ID, TopicAddress::new(&topic)?)?;
    let absent_meta = FrameMetaRef::for_len(&absent_hdr, None, format)?;
    let tx_abs = ingress.reserve(in_source, &absent_meta, Some(raw_meta))?;
    ingress.commit(tx_abs, None)?;
    let abs_lease = ingress
        .poll(in_source, ingress.drain_mark())?
        .ok_or("missing absent-payload lease")?;
    assert_eq!(
        ingress.payload(&abs_lease),
        Err(UStatusCode::FAILED_PRECONDITION)
    );
    let mut untouched = [0xCCu8; 4];
    assert_eq!(ingress.copy_payload_into(&abs_lease, &mut untouched)?, None);
    assert_eq!(untouched, [0xCCu8; 4]);
    let abs_ev = ingress.lease_evidence(&abs_lease)?;
    assert!(abs_ev.is_valid());
    assert_eq!(abs_ev.payload_base, 0);
    assert_eq!(abs_ev.initialized_len, 0);
    assert_eq!(abs_ev.extent, 0);
    assert_eq!(abs_ev.access_class, LoanAccessClass::SourceAccess);
    assert_eq!(
        ingress.release(abs_lease)?,
        ReleaseOutcome::ExclusiveScrubbed
    );

    // `LeaseEvidence::is_valid` rejects invalid alignment, extent, misalignment, and address wrap.
    assert!(!LeaseEvidence {
        payload_base: 0,
        payload_align: 0,
        extent: 8,
        initialized_len: 4,
        generation: 0,
        access_class: LoanAccessClass::Held,
    }
    .is_valid());
    assert!(!LeaseEvidence {
        payload_base: 0,
        payload_align: 3,
        extent: 8,
        initialized_len: 4,
        generation: 0,
        access_class: LoanAccessClass::Held,
    }
    .is_valid());
    assert!(!LeaseEvidence {
        payload_base: 0x1000,
        payload_align: 64,
        extent: 4,
        initialized_len: 8,
        generation: 0,
        access_class: LoanAccessClass::Held,
    }
    .is_valid());
    assert!(!LeaseEvidence {
        payload_base: 0x1001,
        payload_align: 64,
        extent: 8,
        initialized_len: 4,
        generation: 0,
        access_class: LoanAccessClass::SourceAccess,
    }
    .is_valid());
    assert!(!LeaseEvidence {
        payload_base: usize::MAX & !63usize,
        payload_align: 64,
        extent: 128,
        initialized_len: 4,
        generation: 0,
        access_class: LoanAccessClass::SourceAccess,
    }
    .is_valid());

    // `Rx::recv` on SourceAccess fails with FAILED_PRECONDITION and still releases the lease.
    let tx_recv = ingress.reserve(
        in_source,
        &FrameMetaRef::for_len(&header, Some(4), format)?,
        None,
    )?;
    ingress.slot_mut(&tx_recv)?.copy_from_slice(b"test");
    ingress.commit(tx_recv, Some(4))?;
    assert_eq!(
        ingress.recv(in_source, ingress.drain_mark(), |_| Ok(())),
        Err(UStatusCode::FAILED_PRECONDITION)
    );
    assert_eq!(ingress.inner.free_slots(), 4);
    assert!(ingress.inner.verify_free_slots_wiped());

    // Encoded metadata boundary checks: empty Some(&[]) -> INVALID_ARGUMENT; > route max -> OUT_OF_RANGE;
    // 256 B fits backend LOOPBACK_META_CAP and 257 B fails with RESOURCE_EXHAUSTED.
    let meta4 = FrameMetaRef::for_len(&header, Some(4), format)?;
    assert_eq!(
        ingress.reserve(in_held, &meta4, Some(&[])),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(
        ingress.reserve(in_held, &meta4, Some(&[0xABu8; 65])),
        Err(UStatusCode::OUT_OF_RANGE)
    );
    let unbounded_meta_route = ingress.prepare_tx(
        spec,
        RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            64,
            64,
        )?,
    )?;
    assert_eq!(
        ingress.reserve(unbounded_meta_route, &meta4, Some(&[0xCDu8; 257])),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    let tx_256 = ingress.reserve(unbounded_meta_route, &meta4, Some(&[0xCDu8; 256]))?;
    ingress.abort(tx_256)?;
    ingress.retire_tx(unbounded_meta_route)?;

    // Post-exposure Uncertain commit fault via `commit`, `send`, and `send_with` (plus OK normalization).
    ingress.arm_commit_ack_loss(UStatusCode::UNAVAILABLE);
    generic_uncertain_commit(
        &mut ingress,
        in_held,
        &meta,
        &held_expect,
        UStatusCode::UNAVAILABLE,
    )?;

    ingress.arm_commit_ack_loss(UStatusCode::OK);
    generic_uncertain_commit(
        &mut ingress,
        in_source,
        &meta,
        &source_expect,
        UStatusCode::INTERNAL,
    )?;

    let send_msg = UMessage::new(header.clone(), Some(payload));
    generic_uncertain_send_helpers(
        &mut ingress,
        in_held,
        &send_msg,
        &meta,
        &held_expect,
        &mut |b| b.arm_commit_ack_loss(UStatusCode::UNAVAILABLE),
    )?;

    assert_eq!(ingress.inner.free_slots(), 4);
    assert!(ingress.inner.verify_free_slots_wiped());
    assert_eq!(egress.free_slots(), 4);
    assert!(egress.verify_free_slots_wiped());
    Ok(())
}

#[test]
fn uncertain_commit_projections_forbid_retry_and_prevent_duplicate_delivery() -> Outcome {
    use up_core::status::NonZeroStatusCode;

    enum FaultInjection {
        None,
        PostCommitUncertain(UStatusCode),
        PreCommitNotExposed(UStatusCode),
    }

    struct FaultInjectedBus {
        inner: CompactBus<2, 32>,
        fault: FaultInjection,
    }

    impl Tx for FaultInjectedBus {
        fn prepare_tx(
            &mut self,
            spec: RouteSpec<'_>,
            setup: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            self.inner.prepare_tx(spec, setup)
        }
        fn retire_tx(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
            self.inner.retire_tx(route)
        }
        fn reserve(
            &mut self,
            route: RouteHandle,
            meta: &FrameMetaRef<'_>,
            encoded_meta: Option<&[u8]>,
        ) -> Result<TxReservation, UStatusCode> {
            self.inner.reserve(route, meta, encoded_meta)
        }
        fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
            self.inner.slot_mut(reservation)
        }
        fn abort(&mut self, reservation: TxReservation) -> Result<(), LeaseError<TxReservation>> {
            self.inner.abort(reservation)
        }
        fn commit(
            &mut self,
            reservation: TxReservation,
            written: Option<u32>,
        ) -> Result<(), LeaseError<TxReservation>> {
            match core::mem::replace(&mut self.fault, FaultInjection::None) {
                FaultInjection::None => self.inner.commit(reservation, written),
                FaultInjection::PostCommitUncertain(code) => {
                    self.inner.commit(reservation, written)?;
                    Err(LeaseError::uncertain(code))
                }
                FaultInjection::PreCommitNotExposed(code) => {
                    let _ = self.inner.abort(reservation);
                    Err(LeaseError::consumed(code))
                }
            }
        }
    }

    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let msg =
        UMessage::publish(V7_ID, TopicAddress::new(&topic)?)?.with_payload(EncodingId(1), b"x");
    let format = WireFormatId(1);
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    )?;

    // Post-commit uncertain refusals MUST mask status(), nonzero_status(), and LeaseError::status()
    // to non-retryable UNKNOWN so no bare-code decision can trigger duplicate delivery.
    for (injected, expected_raw) in [
        (UStatusCode::UNAVAILABLE, NonZeroStatusCode::UNAVAILABLE),
        (
            UStatusCode::RESOURCE_EXHAUSTED,
            NonZeroStatusCode::RESOURCE_EXHAUSTED,
        ),
        (
            UStatusCode::DEADLINE_EXCEEDED,
            NonZeroStatusCode::DEADLINE_EXCEEDED,
        ),
        (UStatusCode::OK, NonZeroStatusCode::INTERNAL),
        (
            UStatusCode::from_raw(-42),
            NonZeroStatusCode::from_raw(-42).ok_or("nonzero -42")?,
        ),
    ] {
        for mode in 0..4usize {
            let mut bus = FaultInjectedBus {
                inner: CompactBus::new(TransportOrigin(1)),
                fault: FaultInjection::PostCommitUncertain(injected),
            };
            let route = bus.prepare_tx(RouteSpec::new(&topic, None, format), setup)?;
            let err = bus
                .send(route, &msg, format)
                .err()
                .ok_or("uncertain send must fail")?;
            let lease_err = LeaseError::<TxReservation>::uncertain(injected);

            assert_eq!(err.exposure(), CommitExposure::Uncertain);
            assert!(err.is_uncertain());
            assert!(!err.is_safe_to_retry());
            assert_eq!(err.fault_class(), FaultClass::Integrity);
            assert_eq!(err.status(), UStatusCode::UNKNOWN);
            assert!(!err.status().is_retryable());
            assert_eq!(err.status().fault_class(), Some(FaultClass::Integrity));
            assert_eq!(err.nonzero_status(), NonZeroStatusCode::UNKNOWN);
            assert!(!err.nonzero_status().is_retryable());
            assert_eq!(err.raw_status_for_diagnostics(), expected_raw);
            assert_eq!(UStatusCode::from(err), UStatusCode::UNKNOWN);

            assert_eq!(lease_err.status(), UStatusCode::UNKNOWN);
            assert!(!lease_err.status().is_retryable());
            assert_eq!(
                lease_err.settled().raw_status_for_diagnostics(),
                expected_raw
            );

            let retry_decision = match mode {
                0 => err.is_safe_to_retry(),
                1 => err.status().is_retryable(),
                2 => err.nonzero_status().is_retryable(),
                _ => lease_err.status().is_retryable(),
            };
            assert_eq!(UStatusCode::from(lease_err), UStatusCode::UNKNOWN);
            assert!(!retry_decision);
            if retry_decision {
                bus.send(route, &msg, format)?;
            }

            let mark = bus.inner.drain_mark();
            let mut delivered = 0usize;
            while let Some(loan) = bus.inner.poll(route, mark)? {
                assert_eq!(bus.inner.message(&loan)?.id(), Some(V7_ID));
                assert_eq!(bus.inner.payload(&loan)?, Some(&b"x"[..]));
                let _ = bus.inner.release(loan)?;
                delivered += 1;
            }
            assert_eq!(delivered, 1);
        }
    }

    // Genuine pre-exposure retryable control still permits retry and delivers once after retry.
    for retryable in [
        UStatusCode::UNAVAILABLE,
        UStatusCode::RESOURCE_EXHAUSTED,
        UStatusCode::DEADLINE_EXCEEDED,
    ] {
        let mut bus = FaultInjectedBus {
            inner: CompactBus::new(TransportOrigin(2)),
            fault: FaultInjection::PreCommitNotExposed(retryable),
        };
        let route = bus.prepare_tx(RouteSpec::new(&topic, None, format), setup)?;
        let err = bus
            .send(route, &msg, format)
            .err()
            .ok_or("pre-exposure send must fail")?;
        assert_eq!(err.exposure(), CommitExposure::NotExposed);
        assert_eq!(err.status(), retryable);
        assert!(err.status().is_retryable());
        assert!(err.nonzero_status().is_retryable());
        assert!(err.is_safe_to_retry());
        assert_eq!(err.raw_status_for_diagnostics().as_status_code(), retryable);

        bus.send(route, &msg, format)?;
        let mark = bus.inner.drain_mark();
        let mut delivered = 0usize;
        while let Some(loan) = bus.inner.poll(route, mark)? {
            assert_eq!(bus.inner.message(&loan)?.id(), Some(V7_ID));
            assert_eq!(bus.inner.payload(&loan)?, Some(&b"x"[..]));
            let _ = bus.inner.release(loan)?;
            delivered += 1;
        }
        assert_eq!(delivered, 1);
    }
    Ok(())
}
