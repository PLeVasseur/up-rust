// SPDX-License-Identifier: Apache-2.0
//! Bare-metal QEMU smoke suite for clean-room `up-core` (`QEMU_EMULATED_ONLY`).
//!
//! Honest, non-loop-inflated check counts: exhaustive boundary loops fold into a single
//! boolean verdict per logical invariant instead of repeating `check(...)` per iteration.
#![forbid(unsafe_code)]

use up_core::attributes::{
    ct_eq_bytes, AuthoritySink, EncodingClass, EndpointError, TokenBuf, TraceParent,
    TraceParentError, TraceRules, UAttributesValidationError,
};
use up_core::frame::{BidiRoute, PayloadSizing, RxHeader, RxRoute, TransportOrigin, TxRoute};
use up_core::hex::{
    decode_byte, decode_into, decode_nibble, decode_u16, decode_u32, encode_byte_lower,
    encode_byte_upper, encode_lower_into, encode_nibble_lower, encode_nibble_upper,
    encode_u16_short_upper, HexError,
};
use up_core::lease::{LeaseError, LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::loopback::{Loopback, LOOPBACK_ALIGN};
use up_core::platform::{
    extent_fits, u32_to_usize, u64_to_usize, usize_to_u32, usize_to_u64, Endian, PowerOfTwoAlign,
    TargetProfile, WordWidth,
};
use up_core::prelude::*;
use up_core::profiles::{
    capacity_profile, widen_attributes_into, widen_frame_into, Compact, CompactAttributes,
    CompactBus, CompactFrame, Ecu, EcuAttributes, EcuFrame, HeaderProfile, Narrow,
    NarrowAttributes, NarrowFrame, Traced, TracedAttributes, TracedFrame,
};
use up_core::status::{FaultClass, NonZeroStatusCode};
use up_core::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
use up_core::uri::{UUriError, UriTextBuf};
use up_core::uuid::{SafetyIdIssuer, SafetyIdRefusal, SafetySeed74, UuidError, UuidV7State};
use up_core::wire::{decode_framed, encode_framed, NoEnvelope, WireCodec, WireEnvelope};
use up_core::{
    AuthorityName, EncodingId, EntityId, FrameMetaRef, MethodAddress, RefusalCode, ReplyAddress,
    RouteHandle, RouteSetup, RouteSpec, Rx, TopicAddress, Tx, UAttributesRef, UCode, UMessage,
    UMessageType, UPriority, UStatus, UStatusCode, UUri, UuidIssuer, WireFormatId, UUID,
};

const TOPIC_URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
const CALLER_URI: UUri = local_uuri!(0x00AA, 1, 1, 0x0000);
const METHOD_URI: UUri = local_uuri!(0x00BB, 1, 1, 0x0007);
const TOPIC_ADDR: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const CALLER_ADDR: ReplyAddress<'static> = local_reply!(&CALLER_URI);
const METHOD_ADDR: MethodAddress<'static> = local_method!(&METHOD_URI);
const V7_ID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
const V7_REPLY: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e10");
const TRACE_VALID: &[u8] = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
const BIDI_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);

const CODE_NAMES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

struct PairCodec(WireFormatId);

impl WireCodec for PairCodec {
    type Message = (u16, u32);

    fn wire_format(&self) -> WireFormatId {
        self.0
    }

    fn encode(&self, msg: &(u16, u32), out: &mut [u8]) -> Result<usize, UStatusCode> {
        let [a0, a1] = msg.0.to_be_bytes();
        let [b0, b1, b2, b3] = msg.1.to_be_bytes();
        let Some(dst) = out.get_mut(..6) else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        dst.copy_from_slice(&[a0, a1, b0, b1, b2, b3]);
        Ok(6)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut (u16, u32)) -> Result<(), UStatusCode> {
        let [a0, a1, b0, b1, b2, b3] = *bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *out = (
            u16::from_be_bytes([a0, a1]),
            u32::from_be_bytes([b0, b1, b2, b3]),
        );
        Ok(())
    }
}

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
        let Ok(len_u8) = u8::try_from(payload.len()) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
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
        let Some(&magic) = frame.first() else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Some(&len_u8) = frame.get(1) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        if magic != self.magic {
            return Err(UStatusCode::DATA_LOSS);
        }
        let Some(end) = 2usize.checked_add(usize::from(len_u8)) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        let Some(total) = end.checked_add(1) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        if frame.len() != total {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let Some(payload) = frame.get(2..end) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Some(&tag) = frame.get(end) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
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

struct CompactAttrCodec {
    id: UUID,
}

impl WireCodec for CompactAttrCodec {
    type Message = CompactAttributes;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(7)
    }

    fn encode(&self, msg: &CompactAttributes, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(first) = out.first_mut() else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        *first = if msg.encoding().is_some() { 0x5A } else { 0xA5 };
        Ok(1)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut CompactAttributes) -> Result<(), UStatusCode> {
        let [tag] = *bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Ok(mut view) = UAttributesRef::publish(self.id, TOPIC_ADDR) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        if tag == 0x5A {
            view = view.with_encoding(EncodingId(1));
        } else if tag != 0xA5 {
            return Err(UStatusCode::DATA_LOSS);
        }
        out.copy_from_raw_ref(&view)
            .map_err(|_| UStatusCode::RESOURCE_EXHAUSTED)
    }
}

#[inline(never)]
fn hex_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let mut byte_rt = true;
    let mut nibble_ok = true;
    for byte in 0..=u8::MAX {
        let valid = byte.is_ascii_hexdigit();
        byte_rt &= decode_nibble(byte).is_ok() == valid;
        let (lo, up) = (encode_byte_lower(byte), encode_byte_upper(byte));
        byte_rt &= decode_byte(lo) == Ok(byte) && decode_byte(up) == Ok(byte);
        byte_rt &= lo
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase());
        byte_rt &= up
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase());
        if byte <= 0x0f {
            nibble_ok &= encode_nibble_lower(byte).and_then(decode_nibble) == Ok(byte);
            nibble_ok &= encode_nibble_upper(byte).and_then(decode_nibble) == Ok(byte);
        } else {
            nibble_ok &= encode_nibble_lower(byte) == Err(HexError::NibbleOutOfRange);
            nibble_ok &= encode_nibble_upper(byte) == Err(HexError::NibbleOutOfRange);
        }
    }
    check("hex all 256 byte round-trip", byte_rt);
    check("hex nibble domain", nibble_ok);
    check(
        "hex invalid pair",
        decode_byte(*b"0g") == Err(HexError::InvalidDigit),
    );

    let raw = [0x00, 0x7f, 0x80, 0xab, 0xff];
    let mut text = [b'?'; 12];
    check(
        "hex slice encode",
        encode_lower_into(&raw, &mut text) == Ok(10) && &text == b"007f80abff??",
    );
    let mut back = [0x55; 6];
    check(
        "hex slice decode",
        decode_into(b"007F80abFF", &mut back) == Ok(5)
            && back == [0x00, 0x7f, 0x80, 0xab, 0xff, 0x55],
    );
    let mut small = [b'?'; 9];
    check(
        "hex encode fail-closed",
        encode_lower_into(&raw, &mut small) == Err(HexError::OutputTooSmall) && small == [b'?'; 9],
    );
    let mut untouched = [0x55; 4];
    check(
        "hex decode fail-closed",
        decode_into(b"0011zz", &mut untouched) == Err(HexError::InvalidDigit)
            && decode_into(b"00112", &mut untouched) == Err(HexError::InvalidLength)
            && decode_into(b"0011223344", &mut untouched) == Err(HexError::OutputTooSmall)
            && untouched == [0x55; 4]
            && decode_into(b"", &mut untouched) == Ok(0),
    );
    let mut short_ok = true;
    for value in [0u16, 0xf, 0x10, 0xff, 0x100, 0xfff, 0x1000, u16::MAX] {
        let (buf, len) = encode_u16_short_upper(value);
        let digits = buf.get(..len).unwrap_or_default();
        short_ok &= decode_u16(digits) == Ok(value);
        short_ok &= buf.iter().skip(len).all(|&c| c == 0);
    }
    check("hex short u16 boundary vectors", short_ok);
    check(
        "hex u16/u32 errors",
        decode_u16(b"") == Err(HexError::InvalidLength)
            && decode_u16(b"10000") == Err(HexError::InvalidLength)
            && decode_u32(b"DEADbeef") == Ok(0xdead_beef)
            && decode_u32(b"123456789") == Err(HexError::InvalidLength),
    );
}

#[inline(never)]
fn status_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let mut canonical_ok = true;
    for (raw, name) in (0i32..).zip(CODE_NAMES) {
        let c = UCode::from_i32(raw);
        canonical_ok &= c.map(UCode::to_i32) == Some(raw);
        canonical_ok &= c.map(UCode::is_ok) == Some(raw == 0);
        canonical_ok &= c.map(UCode::as_str) == Some(name);
        let r = c.and_then(RefusalCode::from_code);
        canonical_ok &= r.map(|x| x.code().to_i32()) == (raw != 0).then_some(raw);
    }
    check("status canonical 0..=16", canonical_ok);
    check(
        "status out of range",
        [i32::MIN, -1, 17, i32::MAX]
            .iter()
            .all(|&r| UCode::from_i32(r).is_none()),
    );
    check(
        "status nonzero and fault class",
        NonZeroStatusCode::from_status_or_internal(UStatusCode::OK).as_status_code()
            == UStatusCode::INTERNAL
            && NonZeroStatusCode::from_status_or_internal(UStatusCode::UNAVAILABLE).fault_class()
                == FaultClass::Transient
            && NonZeroStatusCode::from_status_or_internal(UStatusCode::DATA_LOSS).fault_class()
                == FaultClass::Integrity,
    );
    let ok = UStatus::success();
    let failed = UStatus::with_message(UCode::NotFound, "missing");
    let d1: &[&[u8]] = &[b"a", b"b"];
    let d2: &[&[u8]] = &[b"b", b"a"];
    check(
        "status constructors and details",
        ok.is_ok()
            && !ok.is_err()
            && ok.into_result() == Ok(())
            && failed.is_err()
            && failed.canonical_code() == Some(UCode::NotFound)
            && UStatus::with_details(UStatusCode::INTERNAL, Some("m"), d1)
                != UStatus::with_details(UStatusCode::INTERNAL, Some("m"), d2),
    );
}

#[inline(never)]
fn uuid_and_time_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let mut boundary_ok = true;
    for pos in 0..16usize {
        for byte in [0x00u8, 0x0f, 0x70, 0x80, 0xa5, 0xff] {
            let mut raw = [0x5au8; 16];
            if let Some(slot) = raw.get_mut(pos) {
                *slot = byte;
            }
            let id = UUID::from_be_bytes(raw);
            boundary_ok &= UUID::parse_hyphenated(&id.to_hyphenated()) == Ok(id);
            boundary_ok &= UUID::from_be_bytes(id.to_be_bytes()) == id;
        }
    }
    check("uuid boundary byte positions", boundary_ok);
    check(
        "uuid uprotocol parse",
        UUID::parse_uprotocol(b"00000000-0001-7000-8010-101010101a1a")
            .map(|u| (u.msb(), u.lsb(), u.version(), u.variant(), u.is_uprotocol()))
            == Ok((0x1_7000, 0x8010_1010_1010_1a1a, 7, 0b10, true)),
    );
    check(
        "uuid rejects wrong version and variant",
        UUID::parse_uprotocol(b"00000000-0001-4000-8000-0000000000ab")
            == Err(UuidError::WrongVersion)
            && UUID::parse_uprotocol(b"00000000-0001-7000-c000-0000000000ab")
                == Err(UuidError::WrongVariant)
            && UUID::parse_hyphenated(b"00000000_0001_7000_8010_101010101a1a")
                == Err(UuidError::MisplacedHyphen),
    );
    let mut issuer = UuidIssuer::EMPTY;
    let t0 = EpochMs::from_millis(1_800_000_000_000);
    let first = issuer.issue_next(t0, Entropy62::from_u64_masked(1));
    let second = issuer.issue_next(t0, Entropy62::from_u64_masked(2));
    check(
        "uuid issuer monotonic",
        matches!((first, second), (Ok(f), Ok(s)) if f < s),
    );
    let resumed_ok = UuidV7State::new(1000, 1, 2)
        .and_then(|s| UuidIssuer::resume(s, 3))
        .and_then(|mut i| i.issue(3, 1000, 4))
        .is_ok();
    check("uuid issuer resume", resumed_ok);

    let seed =
        SafetySeed74::from_be_bytes([0x02, 0xA5, 0xF0, 0x0D, 0x11, 0x22, 0x33, 0x44, 0x55, 0xF1]);
    let safety_ok = match SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)) {
        Ok(mut si) => {
            let a = si.next_id(Some(EpochMs::from_millis(200)));
            let b = si.next_id(Some(EpochMs::from_millis(150))); // backward wall clock still succeeds
            let c = si.next_id(None); // unreadable wall clock carries last_good_time (150)
            let ok = matches!(
                (a, b, c),
                (Ok(x), Ok(y), Ok(z))
                    if x != y
                        && y != z
                        && x != z
                        && x.timestamp_ms() == 200
                        && y.timestamp_ms() == 150
                        && z.timestamp_ms() == 150
            );
            si.clear();
            ok && si.is_exhausted()
                && si.next_id(Some(EpochMs::from_millis(300)))
                    == Err(SafetyIdRefusal::PeriodExhausted)
        }
        Err(_) => false,
    };
    check("safety id issuer rollback and clear", safety_ok);

    let dl = EpochDeadline::after_ttl(t0, TtlMs::SEC_1);
    let mdl = MonoDeadline::after_saturating(MonoMs::from_millis(10), DurationMs::from_millis(50));
    let bdl = BootDeadline::anchor_wire_ttl(
        t0,
        TtlMs::SEC_1,
        EpochMs::from_millis(1_800_000_000_200),
        BootMs::from_millis(500),
        DurationMs::ZERO,
    );
    check(
        "time deadlines and expiry",
        dl.is_some_and(|d| {
            !d.is_expired_at(EpochMs::from_millis(1_800_000_001_000))
                && d.is_reached_at(EpochMs::from_millis(1_800_000_001_000))
                && d.is_expired_at(EpochMs::from_millis(1_800_000_001_001))
        }) && !mdl.is_expired_at(MonoMs::from_millis(60))
            && mdl.is_reached_at(MonoMs::from_millis(60))
            && mdl.is_expired_at(MonoMs::from_millis(61))
            && bdl.is_some_and(|b| b.cutoff() == BootMs::from_millis(1300))
            && matches!(
                UAttributesRef::empty().expiry_status_at(t0),
                ExpiryStatus::Unbounded
            ),
    );
}

#[inline(never)]
fn uri_and_attributes_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let parsed = UUri::parse(b"//vehicle-1/10AB/1/1/8001");
    let rendered_ok = parsed.as_ref().is_ok_and(|u| {
        u.is_concrete()
            && u.is_event()
            && u.to_uri_text()
                .is_ok_and(|t| t.as_str() == "up://vehicle-1/10AB/1/1/8001")
    });
    check("uri parse and render", rendered_ok);
    check(
        "uri wildcard match",
        parsed
            .as_ref()
            .is_ok_and(|u| UUri::any().checked_match(u) == Ok(true)),
    );
    check(
        "uri authority and entity",
        AuthorityName::from_utf8_bytes(b"ecu.local").is_ok_and(|a| a.as_str() == "ecu.local")
            && EntityId::from_parts(0x10AB, 2).type_id() == 0x10AB
            && UriTextBuf::from_bytes(b"/10AB/1/1/8001")
                .is_ok_and(|b| b.as_str() == "/10AB/1/1/8001")
            && UUri::parse(b"") == Err(UUriError::InvalidSyntax)
            && UUriError::InvalidSyntax != UUriError::AuthorityTooLong,
    );

    let tok_ok = match TokenBuf::<16>::from_bytes(b"secret-tok") {
        Ok(mut tb) => {
            let eq = tb.ct_eq_bytes(b"secret-tok") && !tb.ct_eq_bytes(b"secret-toX");
            tb.clear();
            eq && tb.is_empty()
        }
        Err(_) => false,
    };
    check(
        "token buf ct_eq and clear",
        tok_ok && ct_eq_bytes(b"ab", b"ab") && !ct_eq_bytes(b"ab", b"ac"),
    );
    check(
        "traceparent validation",
        TraceParent::<64>::from_bytes(TRACE_VALID)
            .is_ok_and(|tp| tp.is_valid(TraceRules::KnownPrefix))
            && TraceParent::<64>::from_bytes(b"bad").is_ok_and(|tp| {
                tp.validate(TraceRules::KnownPrefix) == Err(TraceParentError::BadLength)
            }),
    );
    check(
        "typed addresses and kinds",
        TopicAddress::new(&TOPIC_URI).is_ok()
            && TopicAddress::new(&CALLER_URI) == Err(EndpointError::NotTopic)
            && MethodAddress::new(&METHOD_URI).is_ok()
            && ReplyAddress::new(&CALLER_URI).is_ok()
            && AuthoritySink::new(&TOPIC_URI)
                == Err(UAttributesValidationError::SinkNotAuthorityOnly)
            && UMessageType::from_i32(1) == Ok(Some(UMessageType::Publish))
            && UPriority::CS4.is_rpc_eligible()
            && EncodingId::CONTRACT.class() == EncodingClass::Contract,
    );

    let pub_msg = UMessage::publish(V7_ID, TOPIC_ADDR).map(|m| {
        m.with_priority(UPriority::CS3)
            .with_ttl(TtlMs::SEC_5)
            .with_traceparent(TRACE_VALID)
            .with_payload(EncodingId(1), b"temp=22")
    });
    check(
        "umessage publish builder",
        pub_msg.as_ref().is_ok_and(|m| {
            m.can_send()
                && m.kind() == Some(UMessageType::Publish)
                && m.payload() == Some(&b"temp=22"[..])
        }),
    );
    let notif = UMessage::notification(V7_ID, TOPIC_ADDR, CALLER_ADDR)
        .map(|m| m.with_payload(EncodingId(1), b"ring"));
    check(
        "umessage notification builder",
        notif.is_ok_and(|m| m.can_send()),
    );
    let empty_err = UMessage::empty().response_to(V7_REPLY);
    check(
        "umessage empty refused",
        empty_err == Err(UAttributesValidationError::MissingAttributes),
    );
}

#[inline(never)]
fn wire_and_frame_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let codec = PairCodec(WireFormatId(9));
    let env = ChecksumEnvelope { magic: 0xA5 };
    let mut buf = [0xFFu8; 16];
    let encoded = encode_framed(&codec, &env, &(0x1234, 0x5678_9ABC), &mut buf);
    check(
        "wire encode_framed and zero tail",
        encoded == Ok(9) && buf.get(9..) == Some(&[0u8; 7][..]),
    );
    let mut out = (0u16, 0u32);
    let dec_ok = buf
        .get(..9)
        .is_some_and(|f| decode_framed(&codec, &env, f, &mut out) == Ok(()));
    check(
        "wire decode_framed round-trip",
        dec_ok && out == (0x1234, 0x5678_9ABC),
    );
    let mut tampered = buf;
    if let Some(b) = tampered.get_mut(4) {
        *b ^= 1;
    }
    check(
        "wire tamper rejected",
        tampered.get(..9).is_some_and(|f| {
            decode_framed(&codec, &env, f, &mut out) == Err(UStatusCode::DATA_LOSS)
        }),
    );
    let mut tiny = [0xEEu8; 2];
    check(
        "wire short output untouched",
        encode_framed(&codec, &env, &(1, 2), &mut tiny) == Err(UStatusCode::RESOURCE_EXHAUSTED)
            && tiny == [0xEEu8; 2],
    );
    let no_env_len = encode_framed(&codec, &NoEnvelope, &(0xCAFE, 0xDEAD_BEEF), &mut buf);
    let mut out2 = (0u16, 0u32);
    check(
        "wire NoEnvelope round-trip",
        no_env_len == Ok(6)
            && buf
                .get(..6)
                .is_some_and(|f| decode_framed(&codec, &NoEnvelope, f, &mut out2) == Ok(()))
            && out2 == (0xCAFE, 0xDEAD_BEEF),
    );

    let hdr_codec = CompactAttrCodec { id: V7_ID };
    let mut attrs = CompactAttributes::EMPTY;
    let mut frame = CompactFrame::EMPTY;
    let mut hdr_buf = [0u8; 4];
    let frame_ok = UAttributesRef::publish(V7_ID, TOPIC_ADDR).is_ok_and(|v| {
        let v = v.with_encoding(EncodingId(1));
        attrs.copy_from_raw_ref(&v).is_ok()
            && encode_framed(&hdr_codec, &NoEnvelope, &attrs, &mut hdr_buf) == Ok(1)
            && hdr_buf
                .get(..1)
                .is_some_and(|b| frame.decode_attributes_into(&hdr_codec, b, Some(4)).is_ok())
            && RxHeader::from_meta(&frame).payload_len() == Some(4)
    });
    check("frame decode_attributes_into and RxHeader", frame_ok);
    let mismatch_cleared = hdr_buf.get(..1).is_some_and(|b| {
        frame.decode_attributes_into(&hdr_codec, b, None) == Err(UStatusCode::INVALID_ARGUMENT)
            && frame.payload_len().is_none()
            && frame.attributes().id().is_none()
    });
    check("frame mismatch clears destination", mismatch_cleared);
}

#[inline(never)]
fn lease_and_loopback_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let origin = TransportOrigin(1);
    let route = RouteHandle::new(origin, 0, 0);
    let mut table = LeaseTable::<2>::EMPTY;
    check(
        "lease bind_origin_pristine",
        table.is_pristine()
            && table.bind_origin_pristine(origin).is_ok()
            && table.bind_origin_pristine(origin) == Err(UStatusCode::FAILED_PRECONDITION),
    );
    let lease_ok = match (table.reserve(route, 16), table.reserve(route, 16)) {
        (Ok(tx1), Ok(tx2)) => {
            let full = table.reserve(route, 16) == Err(UStatusCode::RESOURCE_EXHAUSTED);
            let c1 = table.commit(tx1, 10).is_ok();
            let a2 = table.abort(tx2).is_ok();
            let mark = table.drain_mark();
            let rx_ok = match table.take_ready(route, mark) {
                Some(rx) => {
                    let len_ok = table.ready_len(&rx) == Ok(10)
                        && table.state(0) == Some(LeaseState::Loaned);
                    let unloan_ok = table.unloan(rx).is_ok();
                    let rel_ok = table
                        .take_ready(route, mark)
                        .is_some_and(|rx2| table.release(rx2).is_ok());
                    len_ok && unloan_ok && rel_ok
                }
                None => false,
            };
            full && c1 && a2 && rx_ok && table.free_slots() == 2
        }
        _ => false,
    };
    check("lease reserve/commit/abort/unloan/release", lease_ok);
    let foreign = TxReservation::issue(TransportOrigin(99), 0, 0, 16);
    let foreign_ok = match table.abort(foreign) {
        Err(err) => err.status() == UStatusCode::FAILED_PRECONDITION && err.into_token().is_some(),
        Ok(()) => false,
    };
    let foreign_rx = RxLease::issue(TransportOrigin(99), 0, 0);
    let foreign_rx_ok = match table.release(foreign_rx) {
        Err(err) => {
            let s: UStatusCode = err.into();
            s == UStatusCode::FAILED_PRECONDITION
        }
        Ok(()) => false,
    };
    let _ = LeaseError::<u32>::returned(UStatusCode::ABORTED, 1);
    check("lease foreign token recovery", foreign_ok && foreign_rx_ok);

    // Loopback Tx/Rx end-to-end: UMessage send/recv, send_with/encode_framed, exhaustion,
    // abort wipe, SendOnly reclaim, and slot reuse.
    let mut bus = CompactBus::<2, 32>::new(TransportOrigin(2));
    let spec = RouteSpec::new(&TOPIC_URI, None, WireFormatId(1));
    let route_res = bus.prepare_tx(spec, BIDI_SETUP);
    let Ok(r) = route_res else {
        check("loopback prepare_tx", false);
        return;
    };
    check(
        "directional route wrappers",
        TxRoute::new(r).handle() == r
            && RxRoute::new(r).handle() == r
            && BidiRoute::new(r).handle() == r,
    );

    let msg_ok = UMessage::publish(V7_ID, TOPIC_ADDR).is_ok_and(|m| {
        let m = m.with_payload(EncodingId(1), b"hello");
        bus.send(r, &m, WireFormatId(1)).is_ok()
    });
    let mark = bus.drain_mark();
    let recv_ok = bus.recv(r, mark, |rx| {
        Ok(rx.payload() == Some(&b"hello"[..]) && rx.id() == Some(V7_ID))
    }) == Ok(Some(true));
    check(
        "loopback Tx::send -> Rx::recv UMessage",
        msg_ok && recv_ok && bus.free_slots() == 2 && bus.verify_free_slots_wiped(),
    );

    // Zero-copy send_with + WireCodec + ChecksumEnvelope + tail wipe verification.
    let codec = PairCodec(WireFormatId(9));
    let env = ChecksumEnvelope { magic: 0x5A };
    let wire_spec = RouteSpec::new(&TOPIC_URI, None, WireFormatId(9));
    let wire_ok = bus.prepare_rx(wire_spec, BIDI_SETUP).is_ok_and(|wr| {
        let ok = UAttributesRef::publish(V7_ID, TOPIC_ADDR).is_ok_and(|h| {
            let h = h.with_encoding(EncodingId(1));
            FrameMetaRef::for_len(&h, Some(16), WireFormatId(9)).is_ok_and(|meta| {
                let sent = bus
                    .send_with(wr, &meta, |slot| {
                        encode_framed(&codec, &env, &(0x1337, 0xABCD_1234), slot)
                    })
                    .is_ok();
                let m = bus.drain_mark();
                let got = bus.poll(wr, m).is_ok_and(|opt| {
                    opt.is_some_and(|lease| {
                        let tail_ok = bus.verify_loan_tail_wiped(&lease);
                        let mut dec = (0u16, 0u32);
                        let body_ok = bus.payload(&lease).is_ok_and(|p| {
                            p.is_some_and(|b| decode_framed(&codec, &env, b, &mut dec).is_ok())
                        });
                        let rel_ok = bus.release(lease).is_ok();
                        tail_ok && body_ok && dec == (0x1337, 0xABCD_1234) && rel_ok
                    })
                });
                sent && got
            })
        });
        let retired = bus.retire_rx(wr).is_ok();
        ok && retired
    });
    check("loopback send_with + encode_framed + tail wipe", wire_ok);

    // Exhaustion + abort wipe + slot reuse.
    let reuse_ok = UAttributesRef::publish(V7_ID, TOPIC_ADDR).is_ok_and(|h| {
        let h = h.with_encoding(EncodingId(1));
        FrameMetaRef::for_len(&h, Some(8), WireFormatId(1)).is_ok_and(|meta| {
            let r1 = bus.reserve(r, &meta, None);
            let r2 = bus.reserve(r, &meta, None);
            let full = bus.reserve(r, &meta, None) == Err(UStatusCode::RESOURCE_EXHAUSTED);
            let abort_ok = match (r1, r2) {
                (Ok(t1), Ok(t2)) => {
                    if let Ok(slot) = bus.slot_mut(&t1) {
                        slot.fill(0xAA);
                    }
                    bus.abort(t1).is_ok() && bus.abort(t2).is_ok() && bus.verify_free_slots_wiped()
                }
                _ => false,
            };
            full && abort_ok && bus.free_slots() == 2
        })
    });
    check("loopback exhaustion, abort wipe, slot reuse", reuse_ok);

    // SendOnly immediate reclaim.
    let send_only_setup = route_setup!(DirectTrustedSealed, SendOnly, 8, 32);
    let send_only_ok = bus.prepare_tx(spec, send_only_setup).is_ok_and(|sr| {
        let ok = UMessage::publish(V7_ID, TOPIC_ADDR).is_ok_and(|m| {
            let m = m.with_payload(EncodingId(1), b"fire");
            bus.send(sr, &m, WireFormatId(1)).is_ok()
                && bus.free_slots() == 2
                && bus.verify_free_slots_wiped()
        });
        ok && bus.retire_tx(sr).is_ok()
    });
    check("loopback SendOnly immediate reclaim", send_only_ok);

    // Retire `r` before opening 2 RPC routes (CompactBus<2, 32> has capacity for 2 active routes).
    let retired_pub = bus.retire_tx(r).is_ok();
    // RPC request -> response round-trip via UMessage::response_to.
    let rpc_ok = retired_pub
        && match (
            bus.prepare_tx(
                RouteSpec::new(&CALLER_URI, Some(&METHOD_URI), WireFormatId(1)),
                BIDI_SETUP,
            ),
            bus.prepare_tx(
                RouteSpec::new(&METHOD_URI, Some(&CALLER_URI), WireFormatId(1)),
                BIDI_SETUP,
            ),
        ) {
            (Ok(req_r), Ok(res_r)) => {
                let sent = UMessage::request(V7_ID, CALLER_ADDR, METHOD_ADDR, TtlMs::SEC_1)
                    .is_ok_and(|req| {
                        let req = req.with_payload(EncodingId(1), b"ping");
                        bus.send(req_r, &req, WireFormatId(1)).is_ok()
                    });
                let m1 = bus.drain_mark();
                let mut captured = CompactAttributes::EMPTY;
                let got_req = bus.recv(req_r, m1, |inc| {
                    if let Some(h) = inc.attributes() {
                        let _ = captured.copy_from_raw_ref(h);
                    }
                    Ok(inc.payload() == Some(&b"ping"[..]))
                }) == Ok(Some(true));
                let sent_rep = UMessage::response(V7_REPLY, &captured.as_attributes_ref())
                    .is_ok_and(|rep| {
                        let rep = rep
                            .with_commstatus(UStatusCode::OK)
                            .with_payload(EncodingId(1), b"pong");
                        bus.send(res_r, &rep, WireFormatId(1)).is_ok()
                    });
                let m2 = bus.drain_mark();
                let got_rep = bus.recv(res_r, m2, |rep| {
                    Ok(rep.kind() == Some(UMessageType::Response)
                        && rep.payload() == Some(&b"pong"[..]))
                }) == Ok(Some(true));
                let _ = bus.retire_tx(req_r);
                let _ = bus.retire_tx(res_r);
                sent && got_req && sent_rep && got_rep
            }
            _ => false,
        };
    check("loopback RPC request/response round-trip", rpc_ok);
    bus.clear_all();
    check("loopback clear_all", bus.verify_free_slots_wiped());
}

#[inline(never)]
fn platform_and_profiles_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let p = TargetProfile::HOST;
    check(
        "platform host geometry",
        (p.width == WordWidth::Bits32 || p.width == WordWidth::Bits64)
            && p.endian == Endian::Little
            && extent_fits(WordWidth::Bits32, 0x1000, 64)
            && !extent_fits(WordWidth::Bits32, 0, 64)
            && u64_to_usize(42) == Some(42)
            && usize_to_u32(42) == Some(42)
            && u32_to_usize(42) == 42
            && usize_to_u64(42) == 42
            && LOOPBACK_ALIGN == 64,
    );
    check(
        "platform PowerOfTwoAlign",
        PowerOfTwoAlign::new(0).is_none()
            && PowerOfTwoAlign::new(3).is_none()
            && PowerOfTwoAlign::new(16).is_some_and(|a| {
                a.round_up_u64(17) == Some(32)
                    && a.round_up_usize(16) == Some(16)
                    && a.sum_is_aligned_u64(0x1004, 12)
            }),
    );
    let cap = capacity_profile::<Ecu>(2, 64, 4, 4, 4096);
    check(
        "profiles capacity_profile and bounds",
        cap.is_some_and(|c| c.token == 512 && c.trace == 128 && c.stack_bytes == 4096)
            && Compact::STACK_SAFE_BY_VALUE
            && Traced::STACK_SAFE_BY_VALUE
            && !Ecu::STACK_SAFE_BY_VALUE,
    );
    let mut c_attr = CompactAttributes::EMPTY;
    let mut t_attr = TracedAttributes::EMPTY;
    let mut n_attr = NarrowAttributes::EMPTY;
    let mut e_attr = EcuAttributes::EMPTY;
    let mut c_frame = CompactFrame::EMPTY;
    let mut t_frame = TracedFrame::EMPTY;
    let mut n_frame = NarrowFrame::EMPTY;
    let mut e_frame = EcuFrame::EMPTY;
    let widen_ok = UAttributesRef::publish(V7_ID, TOPIC_ADDR).is_ok_and(|v| {
        let v = v.with_encoding(EncodingId(1));
        c_attr.copy_from_raw_ref(&v).is_ok()
            && c_frame.init_validated(&v, Some(4), WireFormatId(1)).is_ok()
    });
    widen_attributes_into::<Compact, Traced>(&c_attr, &mut t_attr);
    widen_attributes_into::<Traced, Narrow>(&t_attr, &mut n_attr);
    widen_attributes_into::<Narrow, Ecu>(&n_attr, &mut e_attr);
    widen_frame_into::<Compact, Traced>(&c_frame, &mut t_frame);
    widen_frame_into::<Traced, Narrow>(&t_frame, &mut n_frame);
    widen_frame_into::<Narrow, Ecu>(&n_frame, &mut e_frame);
    check(
        "profiles monotonic widening Compact -> Ecu",
        widen_ok
            && e_attr.id() == Some(V7_ID)
            && e_frame.payload_len() == Some(4)
            && e_frame.wire_format() == WireFormatId(1),
    );
    let _ = Loopback::<1, 8, 0, 0>::EMPTY;
    let _ = PayloadSizing::Bounded;
}

pub fn up_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    hex_smoke(check);
    status_smoke(check);
    uuid_and_time_smoke(check);
    uri_and_attributes_smoke(check);
    wire_and_frame_smoke(check);
    lease_and_loopback_smoke(check);
    platform_and_profiles_smoke(check);
}
