// SPDX-License-Identifier: Apache-2.0
//! Integration tests and bare-metal MCU Pub/Sub/RPC LOC benchmark for `60 B`
//! `RxHeader`, typed header builders with `TtlMs` & same-ID reply guard,
//! `RouteSpec`, `McuEndpoint` with `(EpochMs, Entropy62)` & `WireWriter`,
//! and `Copy` role handles.

mod common;

use common::bidi_setup;
use core::mem::size_of;
use up_core::messaging::McuEndpoint;
use up_core::prelude::*;
use up_core::profiles::{CompactBus, EcuBus};

const SENSOR_TOPIC_URI: UUri = match UUri::local(0x10AB, 1, 1, 0x8001) {
    Ok(u) => u,
    Err(_) => panic!("valid topic uri"),
};
const BRAKE_METHOD_URI: UUri = match UUri::local(0x10AB, 1, 1, 0x0001) {
    Ok(u) => u,
    Err(_) => panic!("valid method uri"),
};
const CLIENT_REPLY_URI: UUri = match UUri::local(0x10AC, 1, 1, 0x0000) {
    Ok(u) => u,
    Err(_) => panic!("valid reply uri"),
};
const AUTHORITY_SINK_URI: UUri = UUri::from_packed_fields(
    AuthorityName::empty(),
    EntityId::from_parts(0xFFFF, 0xFFFF),
    0xFF,
    0xFFFF,
);

const SENSOR_TOPIC: TopicAddress<'static> = match TopicAddress::local(&SENSOR_TOPIC_URI) {
    Ok(t) => t,
    Err(_) => panic!("valid topic"),
};
const BRAKE_METHOD: MethodAddress<'static> = match MethodAddress::local(&BRAKE_METHOD_URI) {
    Ok(m) => m,
    Err(_) => panic!("valid method"),
};
const CLIENT_REPLY: ReplyAddress<'static> = match ReplyAddress::local(&CLIENT_REPLY_URI) {
    Ok(r) => r,
    Err(_) => panic!("valid reply"),
};
const CONST_ID: UUID = UUID::from_words(0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012);
const CONST_RESP_ID: UUID = UUID::from_words(0x0189_c7a6_8a3d_7123, 0xb456_789a_bcde_f013);
const CONST_PUB_REF: UAttributesRef<'static> = match UAttributesRef::publish(CONST_ID, SENSOR_TOPIC)
{
    Ok(h) => h,
    Err(_) => panic!("valid const publish"),
};
const CONST_NOTIF_REF: UAttributesRef<'static> =
    match UAttributesRef::notification(CONST_ID, SENSOR_TOPIC, CLIENT_REPLY) {
        Ok(h) => h,
        Err(_) => panic!("valid const notification"),
    };
const CONST_REQ_REF: UAttributesRef<'static> =
    match UAttributesRef::request_typed(CONST_ID, CLIENT_REPLY, BRAKE_METHOD, TtlMs::MS_500) {
        Ok(h) => h,
        Err(_) => panic!("valid const request"),
    };
const CONST_ROUTE_SPEC: RouteSpec<'static> =
    RouteSpec::new(&SENSOR_TOPIC_URI, None, WireFormatId(1));

// Verify static `.bss`-compatible const initialization of `McuEndpoint`.
static STATIC_ECU_ENDPOINT: McuEndpoint<EcuBus<4, 64>, 512, 128> = McuEndpoint {
    transport: EcuBus::<4, 64>::EMPTY,
    issuer: UuidIssuer::EMPTY,
};

const _: () = {
    const fn assert_copy<T: Copy>() {}
    // Exact 60 B Copy RxHeader (0 lifetimes, 0 const generics).
    assert!(size_of::<RxHeader>() == 60);
    assert_copy::<RxHeader>();
    assert_copy::<RouteSpec<'static>>();
    assert_copy::<SendOpts<'static>>();
    assert_copy::<Publisher<'static>>();
    assert_copy::<Notifier<'static>>();
    assert_copy::<Subscriber>();
    assert_copy::<RpcServer<'static>>();
    assert_copy::<RpcClient<'static>>();
    assert_copy::<RxBytesOutcome>();
    assert_copy::<AuthoritySink<'static>>();
    assert_copy::<RpcPriority>();

    assert!(size_of::<RouteSpec<'static>>() <= 24);
    assert!(size_of::<MessagingError>() <= 128);
    assert!(size_of::<RpcServeError>() <= 128);

    // Const checks on UStatusCode named constants.
    assert!(UStatusCode::OK.is_ok());
    macro_rules! check_code {
        ($($c:ident => $v:ident),+ $(,)?) => {
            $(assert!(UStatusCode::$c.raw_code() == UCode::$v.to_i32());)+
        };
    }
    check_code!(
        CANCELLED => Cancelled, UNKNOWN => Unknown, INVALID_ARGUMENT => InvalidArgument,
        DEADLINE_EXCEEDED => DeadlineExceeded, NOT_FOUND => NotFound, ALREADY_EXISTS => AlreadyExists,
        PERMISSION_DENIED => PermissionDenied, RESOURCE_EXHAUSTED => ResourceExhausted,
        FAILED_PRECONDITION => FailedPrecondition, ABORTED => Aborted, OUT_OF_RANGE => OutOfRange,
        UNIMPLEMENTED => Unimplemented, INTERNAL => Internal, UNAVAILABLE => Unavailable,
        DATA_LOSS => DataLoss, UNAUTHENTICATED => Unauthenticated,
    );

    // Const check on UAttributesRef const builders.
    assert!(CONST_PUB_REF.kind.is_some());
    assert!(CONST_NOTIF_REF.sink.is_some());
    assert!(CONST_REQ_REF.ttl == 500);
    assert!(CONST_ROUTE_SPEC.format.0 == 1);
};

#[test]
fn layout_sizes_and_const_eval() {
    assert_eq!(size_of::<RxHeader>(), 60);
    assert_eq!(CONST_PUB_REF.kind, Some(UMessageType::Publish));
    assert_eq!(CONST_NOTIF_REF.kind, Some(UMessageType::Notification));
    assert_eq!(CONST_REQ_REF.ttl, 500);
    assert_eq!(CONST_ROUTE_SPEC.format, WireFormatId(1));
}

// Verify all 6 `prelude::*` + `profiles::<p>::*` glob pairs have ZERO E0659 collisions.
macro_rules! check_glob_clean {
    ($name:ident, $profile:ident) => {
        mod $name {
            use up_core::prelude::*;
            use up_core::profiles::$profile::*;

            pub(super) fn check() {
                let bus = Loopback::<2, 32>::new(TransportOrigin(1));
                let _ = bus.free_slots();
                let ep: McuEndpoint<Loopback<2, 32>> = McuEndpoint {
                    transport: bus,
                    issuer: UuidIssuer::EMPTY,
                };
                assert_eq!(ep.transport().free_slots(), 2);
                assert_eq!(ep.issuer().revision(), 0);
            }
        }
    };
}

check_glob_clean!(glob_compact, compact);
check_glob_clean!(glob_traced, traced);
check_glob_clean!(glob_narrow, narrow);
check_glob_clean!(glob_ecu, ecu);
check_glob_clean!(glob_standard, standard);
check_glob_clean!(glob_large_token, large_token);

#[test]
fn glob_imports_and_static_endpoint() {
    glob_compact::check();
    glob_traced::check();
    glob_narrow::check();
    glob_ecu::check();
    glob_standard::check();
    glob_large_token::check();

    assert!(STATIC_ECU_ENDPOINT.transport().is_pristine());
    assert_eq!(STATIC_ECU_ENDPOINT.issuer().revision(), 0);
}

#[test]
fn typed_builders_redacted_debug_rx_header_and_same_id_guard() {
    let remote_sink_uri =
        UUri::parse(b"//remote.ecu/FFFF/FFFF/FF/FFFF").expect("remote authority sink");
    let asink = AuthoritySink::new(&remote_sink_uri).expect("wildcard authority sink");
    assert_eq!(asink.uri(), &remote_sink_uri);
    assert!(AuthoritySink::new(&AUTHORITY_SINK_URI).is_err());

    let ttl_250 = TtlMs::new(250).expect("positive ttl");
    let pub_hdr = PublishHeader::new(CONST_ID, SENSOR_TOPIC)
        .expect("publish header")
        .with_authority_sink(asink)
        .with_priority(UPriority::CS3)
        .with_ttl(ttl_250)
        .with_encoding(EncodingId(1))
        .with_traceparent(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
    let pub_ref = pub_hdr.as_attributes_ref();
    assert!(pub_ref.is_valid(true));
    assert_eq!(pub_ref.ttl, 250);
    assert_eq!(pub_ref.priority, UPriority::CS3.to_i32());

    let notif_hdr = NotificationHeader::new(CONST_ID, SENSOR_TOPIC, CLIENT_REPLY)
        .expect("notification header")
        .with_priority(UPriority::CS2)
        .with_ttl(TtlMs::MS_100)
        .with_encoding(EncodingId(2));
    assert!(notif_hdr.as_attributes_ref().is_valid(true));

    let secret_token = b"super-secret-jwt-bearer-token-9999";
    let req_hdr = RequestHeader::new(CONST_ID, CLIENT_REPLY, BRAKE_METHOD, TtlMs::MS_500)
        .expect("request header")
        .with_priority(RpcPriority::CS5)
        .with_permission_level(7)
        .with_token(secret_token)
        .with_encoding(EncodingId(1));
    let req_ref = req_hdr.as_attributes_ref();
    assert!(req_ref.is_valid(true));
    assert_eq!(req_ref.priority, UPriority::CS5.to_i32());

    // Redacted Debug: secret token bytes and exact token length must NOT appear.
    let req_dbg = format!("{req_hdr:?}");
    assert!(!req_dbg.contains("super-secret"));
    assert!(!req_dbg.contains("34"));
    assert!(req_dbg.contains("redacted"));

    let pub_dbg = format!("{pub_hdr:?}");
    assert!(pub_dbg.contains("PublishHeader"));

    // RxHeader round-trip & typed EpochMs/TtlMs/ExpiryStatus checks.
    let meta_ref = FrameMetaRef::describe(req_ref, Some(b"req"), WireFormatId(1)).expect("meta");
    let rx = RxHeader::from_meta_ref(&meta_ref);
    assert_eq!(rx.kind(), Some(UMessageType::Request));
    assert_eq!(rx.id(), Some(CONST_ID));
    assert_eq!(rx.priority(), UPriority::CS5.to_i32());
    assert_eq!(rx.ttl(), 500);
    assert_eq!(rx.ttl_ms(), Some(TtlMs::MS_500));
    assert_eq!(rx.permission_level(), Some(7));
    assert_eq!(rx.request_id(), None);
    assert_eq!(rx.commstatus(), None);
    assert_eq!(rx.encoding(), Some(EncodingId(1)));
    assert_eq!(rx.payload_len(), Some(3));
    assert_eq!(rx.wire_format(), WireFormatId(1));

    let ts = CONST_ID.timestamp_ms();
    let deadline_now = EpochMs::from_millis(ts.saturating_add(500));
    let past_now = EpochMs::from_millis(ts.saturating_add(501));
    let mid_now = EpochMs::from_millis(ts.saturating_add(200));
    assert!(!rx.is_expired_at(deadline_now));
    assert!(rx.is_expired_at(past_now));
    assert!(matches!(
        rx.expiry_status_at(mid_now),
        ExpiryStatus::Live { remaining, .. } if remaining == DurationMs::from_millis(300)
    ));
    assert_eq!(
        rx.remaining_ttl_at(mid_now),
        Some(DurationMs::from_millis(300))
    );
    assert_eq!(rx.expiry_status_at(past_now), ExpiryStatus::Expired);
    assert_eq!(rx.remaining_ttl_at(past_now), None);
    assert!(!req_ref.is_expired_at(deadline_now));
    assert!(req_ref.is_expired_at(past_now));

    let rx_dbg = format!("{rx:?}");
    assert!(rx_dbg.contains("RxHeader"));
    assert!(!rx_dbg.contains("super-secret"));

    // Same-ID reply guard enforced in BOTH `response_from_header` AND `ResponseHeader` AND `response_to`.
    assert_eq!(
        UAttributesRef::response_from_header(CONST_ID, rx, BRAKE_METHOD, CLIENT_REPLY).err(),
        Some(UAttributesValidationError::InvalidId)
    );
    assert_eq!(
        ResponseHeader::from_header(CONST_ID, rx, BRAKE_METHOD, CLIENT_REPLY).err(),
        Some(UAttributesValidationError::InvalidId)
    );
    assert_eq!(
        UAttributesRef::response_to(req_ref, CONST_ID).err(),
        Some(UAttributesValidationError::InvalidId)
    );
    assert_eq!(
        ResponseHeader::to_request(req_ref, CONST_ID).err(),
        Some(UAttributesValidationError::InvalidId)
    );

    // Distinct response UUID succeeds via `ResponseHeader::from_header` (0 borrows of transport!).
    let resp_hdr = ResponseHeader::from_header(CONST_RESP_ID, rx, BRAKE_METHOD, CLIENT_REPLY)
        .expect("response from RxHeader")
        .with_ucode(UCode::Ok)
        .with_encoding(EncodingId(1));
    let resp_ref = resp_hdr.as_attributes_ref();
    assert!(resp_ref.is_valid(true));
    assert_eq!(resp_ref.request_id, Some(CONST_ID));
    assert_eq!(resp_ref.source, Some(&BRAKE_METHOD_URI));
    assert_eq!(resp_ref.sink, Some(&CLIENT_REPLY_URI));
    assert_eq!(resp_ref.priority, UPriority::CS5.to_i32());
    assert_eq!(resp_ref.commstatus, Some(UStatusCode::OK));
    let resp_dbg = format!("{resp_hdr:?}");
    assert!(resp_dbg.contains("ResponseHeader"));

    // Build response via `UAttributesRef::response_to` as well.
    let resp_to = UAttributesRef::response_to(req_ref, CONST_RESP_ID).expect("response_to");
    assert_eq!(resp_to.request_id, Some(CONST_ID));
    assert_eq!(resp_to.source, Some(&BRAKE_METHOD_URI));
    assert_eq!(resp_to.sink, Some(&CLIENT_REPLY_URI));
    assert_eq!(resp_to.priority, UPriority::CS5.to_i32());
    assert_eq!(resp_to.ttl, 500);

    // Non-Request RxHeader rejected by response_from_header.
    let pub_meta = FrameMetaRef::describe(pub_ref, Some(b"x"), WireFormatId(1)).expect("meta");
    let pub_rx = RxHeader::from_meta_ref(&pub_meta);
    assert_eq!(
        UAttributesRef::response_from_header(CONST_RESP_ID, pub_rx, BRAKE_METHOD, CLIENT_REPLY)
            .err(),
        Some(UAttributesValidationError::NotRequest)
    );

    // Empty RxHeader: ttl == 0 is Unbounded and never expires.
    assert_eq!(RxHeader::EMPTY.ttl_ms(), None);
    assert_eq!(
        RxHeader::EMPTY.expiry_status_at(EpochMs::from_millis(ts)),
        ExpiryStatus::Unbounded
    );
    assert!(!RxHeader::EMPTY.is_expired_at(EpochMs::from_millis(ts)));
}

// First-order wire codec implementing `USerializedWireCore` for `send_wire` / `receive_wire_into`.
struct WheelSpeedWire;

#[derive(Debug, Default, PartialEq, Eq)]
struct WheelSpeed {
    rpm: u16,
    valid: u8,
}

impl USerializedWireCore for WheelSpeedWire {
    type Message = WheelSpeed;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(7)
    }

    fn encode(&self, msg: &WheelSpeed, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let [b0, b1, b2, ..] = out else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        let b = msg.rpm.to_le_bytes();
        *b0 = b[0];
        *b1 = b[1];
        *b2 = msg.valid;
        Ok(3)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut WheelSpeed) -> Result<(), UStatusCode> {
        let [b0, b1, b2, ..] = bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        out.rpm = u16::from_le_bytes([*b0, *b1]);
        out.valid = *b2;
        Ok(())
    }
}

// Compact MCU Pub + Sub + RPC Server on 1 bus.
mod mcu_app_benchmark {
    use up_core::prelude::*;
    use up_core::profiles::ecu::*;

    static WHEEL_TOPIC_URI: UUri = match UUri::local(0x10AB, 1, 1, 0x8001) {
        Ok(uri) => uri,
        Err(_) => panic!("valid local topic URI"),
    };
    pub(super) const WHEEL_ADDR: TopicAddress<'static> = match TopicAddress::local(&WHEEL_TOPIC_URI)
    {
        Ok(addr) => addr,
        Err(_) => panic!("valid topic resource"),
    };
    const WHEEL_TTL: TtlMs = match TtlMs::new(50) {
        Some(t) => t,
        None => panic!("nonzero ttl"),
    };

    pub(super) fn publish_wheel_speed<T: UZeroCopyTransportCore<512, 128> + UZeroCopyRefSubmit>(
        ecu: &mut McuEndpoint<T>,
        wheel_pub: Publisher<'static>,
        stamp: (EpochMs, Entropy62),
        rpm: u32,
        fault_bits: u16,
    ) -> Result<(), MessagingError> {
        let [r0, r1, r2, r3] = rpm.to_le_bytes();
        let [f0, f1] = fault_bits.to_le_bytes();
        let tuned = wheel_pub.with_ttl(WHEEL_TTL).with_priority(UPriority::CS2);
        ecu.send_bytes(tuned, stamp, &[r0, r1, r2, r3, f0, f1])
    }

    pub(super) fn poll_wheel_speed<T: UZeroCopyTransportCore<512, 128>>(
        ecu: &mut McuEndpoint<T>,
        wheel_sub: Subscriber,
        now: EpochMs,
    ) -> Result<Option<(u32, u16)>, ReceiveFailure> {
        let mut buf = [0u8; 6];
        let mark = ecu.drain_mark();
        let RxBytesOutcome::Frame(hdr) = ecu.receive_into(wheel_sub, mark, &mut buf)? else {
            return Ok(None);
        };
        if hdr.is_expired_at(now) || hdr.payload_len() != Some(6) {
            return Ok(None);
        }
        let [r0, r1, r2, r3, f0, f1] = buf;
        Ok(Some((
            u32::from_le_bytes([r0, r1, r2, r3]),
            u16::from_le_bytes([f0, f1]),
        )))
    }

    pub(super) fn poll_brake_rpc<T: UZeroCopyTransportCore<512, 128> + UZeroCopyRefSubmit>(
        ecu: &mut McuEndpoint<T>,
        rpc: RpcServer<'static>,
        stamp: (EpochMs, Entropy62),
    ) -> Result<bool, RpcServeError> {
        let mut rx_buf = [0u8; 8];
        let mark = ecu.drain_mark();
        let RxBytesOutcome::Frame(req) = ecu.poll_request(rpc, mark, &mut rx_buf)? else {
            return Ok(false);
        };
        if req.is_expired_at(stamp.0) {
            ecu.reply_status(rpc, req, stamp, UStatusCode::DEADLINE_EXCEEDED)?;
            return Ok(true);
        }
        let [d0, d1, d2, d3, flags, ..] = rx_buf;
        let decel_mm_s2 = u32::from_le_bytes([d0, d1, d2, d3]);
        if req.payload_len() != Some(5) || decel_mm_s2 > 10_000 {
            ecu.reply_status(rpc, req, stamp, UStatusCode::OUT_OF_RANGE)?;
            return Ok(true);
        }
        let pressure_bar = decel_mm_s2
            .saturating_div(100)
            .saturating_add(u32::from(flags));
        ecu.reply_ok(rpc, req, stamp, &pressure_bar.to_le_bytes())?;
        Ok(true)
    }
}

fn stamp(ms: u64, ent: u64) -> (EpochMs, Entropy62) {
    (EpochMs::from_millis(ms), Entropy62::from_u64_masked(ent))
}

fn ecu_ep(origin: u32) -> McuEndpoint<EcuBus<4, 64>, 512, 128> {
    let mut ep = McuEndpoint {
        transport: EcuBus::<4, 64>::EMPTY,
        issuer: UuidIssuer::EMPTY,
    };
    let bound = ep.transport_mut().bind_origin(TransportOrigin(origin));
    assert_eq!(bound, Ok(()));
    ep
}

#[test]
fn receive_with_filters_before_calling_the_reader() -> common::Outcome {
    use ReceiveOutcome::{Failed, Frame};
    struct Called(bool);
    impl LoanReader for Called {
        fn read(&mut self, _: &FrameMetaRef<'_>, _: Option<&[u8]>) -> Result<(), UStatusCode> {
            self.0 = true;
            Ok(())
        }
    }
    let mut ep = ecu_ep(1);
    let setup = bidi_setup(64)?;
    let tx = ep.open_publisher(SENSOR_TOPIC, EncodingId(2), WireFormatId(7), setup)?;
    let reject = Failed(ReceiveFault::Reader(UStatusCode::INVALID_ARGUMENT));
    for enc in [Some(EncodingId(1)), Some(tx.encoding()), None] {
        for fmt in [tx.wire_format(), WireFormatId(8)] {
            let sub = Subscriber::from_route(tx.route(), enc, fmt);
            for body in [Some(b"x".as_slice()), Some(&[]), None] {
                common::ok(match body {
                    Some(bytes) => ep.send_bytes(tx, stamp(1000, 1), bytes),
                    None => ep.send_empty(tx, stamp(1000, 1)),
                })?;
                let accept = fmt == tx.wire_format()
                    && (enc.is_none() || enc == body.map(|_| tx.encoding()));
                let mut called = Called(false);
                let got = common::ok(ep.receive_with(sub, ep.drain_mark(), &mut called))?;
                let expected = if accept { Frame } else { reject };
                assert_eq!(got, expected);
                assert_eq!(called.0, accept);
                assert_eq!(ep.transport.free_slots(), 4);
            }
        }
    }
    Ok(())
}

#[test]
fn combined_mcu_pubsub_rpc_application() {
    let mut ecu = ecu_ep(1);
    let bidi = bidi_setup(64).expect("setup");

    let wheel_pub = ecu
        .open_publisher(
            mcu_app_benchmark::WHEEL_ADDR,
            EncodingId(1),
            WireFormatId(1),
            bidi,
        )
        .expect("open pub");
    let wheel_sub = Subscriber::from_route(wheel_pub.route(), Some(EncodingId(1)), WireFormatId(1));
    let rpc_srv = ecu
        .open_rpc_server(
            BRAKE_METHOD,
            CLIENT_REPLY,
            EncodingId(1),
            WireFormatId(1),
            bidi,
        )
        .expect("open rpc server");
    let rpc_cli = RpcClient::from_routes(
        (rpc_srv.req_route(), rpc_srv.resp_route()),
        CLIENT_REPLY,
        BRAKE_METHOD,
        EncodingId(1),
        WireFormatId(1),
    );

    // 1. Pub -> Sub on the same bus.
    mcu_app_benchmark::publish_wheel_speed(&mut ecu, wheel_pub, stamp(1_000, 1), 1_420, 3)
        .expect("publish wheel speed");
    assert_eq!(
        mcu_app_benchmark::poll_wheel_speed(&mut ecu, wheel_sub, EpochMs::from_millis(1_010))
            .expect("poll wheel"),
        Some((1_420, 3))
    );

    // 2. RPC Client -> Server -> Reply on the SAME `&mut ecu` (0 borrow conflicts via Copy RxHeader).
    let mut req_payload = [0u8; 5];
    req_payload[..4].copy_from_slice(&4_500u32.to_le_bytes());
    req_payload[4] = 2;
    let req_id = ecu
        .call_bytes(rpc_cli, stamp(1_020, 2), &req_payload)
        .expect("rpc call");
    assert!(
        mcu_app_benchmark::poll_brake_rpc(&mut ecu, rpc_srv, stamp(1_025, 3))
            .expect("poll brake rpc")
    );

    // 3. RPC Client receives correlated response.
    let mut resp_buf = [0u8; 8];
    let mark = ecu.drain_mark();
    let RxBytesOutcome::Frame(resp_hdr) = ecu
        .poll_response(rpc_cli, mark, &mut resp_buf)
        .expect("poll resp")
    else {
        panic!("expected rpc response");
    };
    assert_eq!(resp_hdr.request_id(), Some(req_id));
    assert_eq!(resp_hdr.commstatus(), Some(UStatusCode::OK));
    assert_eq!(
        u32::from_le_bytes([resp_buf[0], resp_buf[1], resp_buf[2], resp_buf[3]]),
        47
    );
}

#[test]
fn wire_notification_empty_status_and_error_paths() {
    let mut ep = ecu_ep(4);
    let bidi = bidi_setup(64).expect("setup");

    // 1. First-order `send_wire` (via `loan::WireWriter`) + `receive_wire_into` (`USerializedWireCore`).
    let wire_pub = ep
        .open_publisher(SENSOR_TOPIC, EncodingId(1), WireFormatId(7), bidi)
        .expect("open wire pub");
    let wire_sub = Subscriber::from_route(wire_pub.route(), Some(EncodingId(1)), WireFormatId(7));
    ep.send_wire(
        wire_pub,
        stamp(2_000, 10),
        8,
        &WheelSpeedWire,
        &WheelSpeed {
            rpm: 3200,
            valid: 1,
        },
    )
    .expect("send_wire");
    let mut decoded = WheelSpeed::default();
    let mark = ep.drain_mark();
    match ep
        .receive_wire_into(wire_sub, mark, &WheelSpeedWire, &mut decoded)
        .expect("rx wire")
    {
        RxBytesOutcome::Frame(hdr) => {
            assert_eq!(hdr.wire_format(), WireFormatId(7));
            assert_eq!(hdr.payload_len(), Some(3));
            assert_eq!(
                decoded,
                WheelSpeed {
                    rpm: 3200,
                    valid: 1
                }
            );
        }
        other => panic!("expected frame, got {other:?}"),
    }

    let rev_before = ep.issuer().revision();
    let wrong_fmt_pub = ep
        .open_publisher(SENSOR_TOPIC, EncodingId(1), WireFormatId(99), bidi)
        .expect("open wrong fmt pub");
    let at = stamp(2_001, 11);
    let slots = ep.transport().snapshot();
    let newest = ep.issuer().newest().map(|id| id.to_uuid());
    let mut writer = WireWriter::new(&WheelSpeedWire, &decoded);
    for result in [
        ep.send_wire(wrong_fmt_pub, at, 8, &WheelSpeedWire, &decoded),
        ep.send_with(wrong_fmt_pub, at, 8, &mut writer),
        ep.send_with(wrong_fmt_pub, at, 0, &mut writer),
    ] {
        let err = result.expect_err("format mismatch");
        assert_eq!(err, MessagingError::Frame(UStatusCode::INVALID_ARGUMENT));
        assert_eq!(err.status(), UStatusCode::INVALID_ARGUMENT);
        assert_eq!(err.exposure(), Exposure::NotExposed);
        assert!(err.into_settled().is_ok());
    }
    assert_eq!(ep.transport().snapshot(), slots);
    assert_eq!(ep.issuer().newest().map(|id| id.to_uuid()), newest);
    assert_eq!(ep.issuer().revision(), rev_before);

    // 2. `send_empty` and `send_bytes_opts`.
    ep.send_empty(wrong_fmt_pub, stamp(2_002, 12))
        .expect("send_empty");
    let empty_sub = Subscriber::from_route(wrong_fmt_pub.route(), None, WireFormatId(99));
    let mut scratch = [0u8; 8];
    let mark = ep.drain_mark();
    match ep
        .receive_into(empty_sub, mark, &mut scratch)
        .expect("rx empty")
    {
        RxBytesOutcome::Frame(hdr) => {
            assert_eq!(hdr.payload_len(), None);
            assert_eq!(hdr.encoding(), None);
        }
        other => panic!("expected empty frame, got {other:?}"),
    }

    let ttl_400 = TtlMs::new(400).expect("positive ttl");
    let opts = SendOpts::new()
        .with_ttl(ttl_400)
        .with_priority(UPriority::CS4)
        .with_traceparent(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
    ep.send_bytes_opts(wrong_fmt_pub, stamp(2_003, 13), opts, b"hi")
        .expect("opts");
    let mark = ep.drain_mark();
    match ep
        .receive_into(empty_sub, mark, &mut scratch)
        .expect("rx opts")
    {
        RxBytesOutcome::Frame(hdr) => {
            assert_eq!(hdr.ttl(), 400);
            assert_eq!(hdr.ttl_ms(), Some(ttl_400));
            assert_eq!(hdr.priority(), UPriority::CS4.to_i32());
            assert_eq!(&scratch[..2], b"hi");
        }
        other => panic!("expected frame, got {other:?}"),
    }

    // 3. `open_notifier` + `notify_bytes` + `open_subscriber` + `reply_status`.
    let notif = ep
        .open_notifier(
            SENSOR_TOPIC,
            CLIENT_REPLY,
            EncodingId(1),
            WireFormatId(1),
            bidi,
        )
        .expect("open notifier")
        .with_ttl(TtlMs::MS_100)
        .with_priority(UPriority::CS2);
    let notif_sub = ep
        .open_subscriber(
            RouteSpec::new(&SENSOR_TOPIC_URI, Some(&CLIENT_REPLY_URI), WireFormatId(1)),
            Some(EncodingId(1)),
            bidi,
        )
        .expect("open subscriber");
    let notif_rx = Subscriber::from_route(notif.route(), Some(EncodingId(1)), WireFormatId(1));
    ep.notify_bytes(notif, stamp(2_004, 14), b"ok")
        .expect("notify");
    let mark = ep.drain_mark();
    match ep
        .receive_into(notif_rx, mark, &mut scratch)
        .expect("rx notify")
    {
        RxBytesOutcome::Frame(hdr) => {
            assert_eq!(hdr.kind(), Some(UMessageType::Notification));
            assert_eq!(&scratch[..2], b"ok");
        }
        other => panic!("expected notification, got {other:?}"),
    }
    let _ = notif_sub;

    // 4. `reply_status` sends an empty error response with commstatus set.
    let mut rpc_ep: McuEndpoint<CompactBus<4, 64>, 0, 0> = McuEndpoint {
        transport: CompactBus::new(TransportOrigin(5)),
        issuer: UuidIssuer::EMPTY,
    };
    let srv = rpc_ep
        .open_rpc_server(
            BRAKE_METHOD,
            CLIENT_REPLY,
            EncodingId(1),
            WireFormatId(1),
            bidi,
        )
        .expect("open rpc server");
    let cli = RpcClient::from_routes(
        (srv.req_route(), srv.resp_route()),
        CLIENT_REPLY,
        BRAKE_METHOD,
        EncodingId(1),
        WireFormatId(1),
    )
    .with_ttl(TtlMs::new(250).expect("positive ttl"))
    .with_priority(RpcPriority::CS6);
    let cid = rpc_ep
        .call_bytes(cli, stamp(3_000, 1), b"go")
        .expect("call");
    let mark = rpc_ep.drain_mark();
    let RxBytesOutcome::Frame(req_hdr) = rpc_ep
        .poll_request(srv, mark, &mut scratch)
        .expect("poll req")
    else {
        panic!("missing req");
    };
    assert_eq!(req_hdr.id(), Some(cid));
    rpc_ep
        .reply_status(
            srv,
            req_hdr,
            stamp(3_001, 2),
            UStatusCode::PERMISSION_DENIED,
        )
        .expect("reply_status");
    let mark = rpc_ep.drain_mark();
    let RxBytesOutcome::Frame(resp_hdr) = rpc_ep
        .poll_response(cli, mark, &mut scratch)
        .expect("poll resp")
    else {
        panic!("missing resp");
    };
    assert_eq!(resp_hdr.request_id(), Some(cid));
    assert_eq!(resp_hdr.commstatus(), Some(UStatusCode::PERMISSION_DENIED));
    assert_eq!(resp_hdr.payload_len(), None);

    // 5. Rollback on dual-route open when transport route table has only 1 free route slot.
    let mut full_ep: McuEndpoint<CompactBus<2, 64>, 0, 0> = McuEndpoint {
        transport: CompactBus::new(TransportOrigin(6)),
        issuer: UuidIssuer::EMPTY,
    };
    let _ = full_ep
        .open_publisher(SENSOR_TOPIC, EncodingId(1), WireFormatId(1), bidi)
        .expect("route 1");
    assert_eq!(
        full_ep
            .open_rpc_server(
                BRAKE_METHOD,
                CLIENT_REPLY,
                EncodingId(1),
                WireFormatId(1),
                bidi
            )
            .unwrap_err(),
        UStatusCode::RESOURCE_EXHAUSTED
    );
    // Route #2 was rolled back on failure, so opening 1 publisher still succeeds.
    let _ = full_ep
        .open_publisher(SENSOR_TOPIC, EncodingId(1), WireFormatId(1), bidi)
        .expect("2nd route freed by rollback");
}

#[test]
fn open_route_refusals_and_messaging_frame_error_normalize_raw_zero() {
    use common::assert_not_impl;
    use up_core::lease::{RxLease, TxReservation};

    assert_not_impl!(
        McuEndpoint<CompactBus<2, 32>, 0, 0>,
        PublishHeader<'static>,
        NotificationHeader<'static>,
        RequestHeader<'static>,
        ResponseHeader<'static>,
        MessagingError,
        RpcServeError => Copy
    );
    assert_not_impl!(
        McuEndpoint<CompactBus<2, 32>, 0, 0>,
        PublishHeader<'static>,
        NotificationHeader<'static>,
        RequestHeader<'static>,
        ResponseHeader<'static>,
        MessagingError,
        RpcServeError => Clone
    );

    struct ZeroRefusalPort {
        fail_after: u8,
        calls: u8,
        closed: u8,
    }
    impl UZeroCopyTransportCore<0, 0> for ZeroRefusalPort {
        fn admission(&self, _: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn prepare_loan_route(
            &mut self,
            _: &up_core::profiles::compact::FrameMeta,
            _: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn reserve_loan(
            &mut self,
            _: RouteHandle,
            _: &up_core::profiles::compact::FrameMeta,
        ) -> Result<TxReservation, UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn slot_mut(&mut self, _: &TxReservation) -> Result<&mut [u8], UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn commit_loan(&mut self, _: TxReservation, _: Option<u32>) -> Result<(), CommitRefused> {
            Err(CommitRefused::not_exposed(UStatusCode::OK))
        }
        fn abort_loan(&mut self, _: TxReservation) -> Result<(), CommitRefused> {
            Err(CommitRefused::not_exposed(UStatusCode::OK))
        }
        fn loan_drain_mark(&self) -> DrainMark {
            DrainMark(0)
        }
        fn try_receive_loan(
            &mut self,
            _: RouteHandle,
            _: DrainMark,
        ) -> Result<RxPoll, UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn lease_meta(
            &self,
            _: &RxLease,
        ) -> Result<&up_core::profiles::compact::FrameMeta, UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn view(&self, _: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
            Err(UStatusCode::OK)
        }
        fn return_loan(&mut self, _: RxLease) -> Result<(), ReturnRefused> {
            Err(ReturnRefused::consumed(UStatusCode::OK))
        }
        fn close_route(&mut self, _: RouteHandle) -> Result<(), UStatusCode> {
            self.closed = self.closed.saturating_add(1);
            Ok(())
        }
        fn service(&mut self, _: u32) -> Result<ServiceReport, UStatusCode> {
            Ok(ServiceReport {
                completed: 0,
                faulted: 0,
                more_work: false,
            })
        }
    }
    impl UZeroCopyRefSubmit for ZeroRefusalPort {
        fn prepare_loan_route_ref(
            &mut self,
            _: &FrameMetaRef<'_>,
            _: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            let idx = self.calls;
            self.calls = self.calls.saturating_add(1);
            if idx < self.fail_after {
                Ok(RouteHandle::new(TransportOrigin(9), u32::from(idx), 0))
            } else {
                Err(UStatusCode::OK)
            }
        }
        fn reserve_loan_ref(
            &mut self,
            _: RouteHandle,
            _: &FrameMetaRef<'_>,
        ) -> Result<TxReservation, UStatusCode> {
            Err(UStatusCode::OK)
        }
    }

    let setup = bidi_setup(32).expect("setup");
    let mut ep: McuEndpoint<ZeroRefusalPort, 0, 0> = McuEndpoint {
        transport: ZeroRefusalPort {
            fail_after: 0,
            calls: 0,
            closed: 0,
        },
        issuer: UuidIssuer::EMPTY,
    };
    assert_eq!(
        ep.open_publisher(SENSOR_TOPIC, EncodingId(1), WireFormatId(1), setup),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(
        ep.open_notifier(
            SENSOR_TOPIC,
            CLIENT_REPLY,
            EncodingId(1),
            WireFormatId(1),
            setup
        ),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(
        ep.open_subscriber(
            RouteSpec::new(&SENSOR_TOPIC_URI, None, WireFormatId(1)),
            None,
            setup
        ),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(
        ep.open_rpc_server(
            BRAKE_METHOD,
            CLIENT_REPLY,
            EncodingId(1),
            WireFormatId(1),
            setup
        ),
        Err(UStatusCode::INTERNAL)
    );
    // Second-route raw-0 failure rolls back route #1 and normalizes to INTERNAL.
    let mut ep_second: McuEndpoint<ZeroRefusalPort, 0, 0> = McuEndpoint {
        transport: ZeroRefusalPort {
            fail_after: 1,
            calls: 0,
            closed: 0,
        },
        issuer: UuidIssuer::EMPTY,
    };
    assert_eq!(
        ep_second.open_rpc_client(
            CLIENT_REPLY,
            BRAKE_METHOD,
            EncodingId(1),
            WireFormatId(1),
            setup
        ),
        Err(UStatusCode::INTERNAL)
    );
    assert_eq!(ep_second.transport().closed, 1);

    let frame_ok = MessagingError::Frame(UStatusCode::OK);
    assert_eq!(frame_ok.status(), UStatusCode::INTERNAL);
    assert!(format!("{frame_ok}").contains("INTERNAL"));
    assert_eq!(
        frame_ok.into_settled().expect("settled").status(),
        UStatusCode::INTERNAL
    );
}
