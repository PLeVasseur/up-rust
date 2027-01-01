// SPDX-License-Identifier: Apache-2.0
//! `#![forbid(unsafe_code)]` cross-crate walking skeleton composing `up-core`,
//! `up-binding-core` (`SpscSlotPool::try_split`, `SlotWrite: TxBacking`, `TxEnvelope`,
//! `SlotRead::pin`, `ZeroizeOnDrop`), `up-rust` (`UMessage`, `UAttributes`, `UUri`, `UUID`,
//! `UTransport`, `TransportHandle`, `UListener`), and `up-transport-inmemory`
//! (`InMemoryTransport`, `ListenerGuard`, `RpcWaiter`) in one end-to-end consumer using bare `?`.
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` ·
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
#![forbid(unsafe_code)]

use std::error::Error;
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Barrier, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;

use up_binding_core::ZeroizeOnDrop;
use up_binding_core::platform::{Align8, SpscSlotPool};
use up_core::attributes::TokenBuf;
use up_core::time::{Entropy62, EpochMs, TtlMs};
use up_core::uuid::SafetySeed74;
use up_core::{
    EncodingId, MethodAddress, RefusalCode, ReplyAddress, RouteSetup, TopicAddress, UAttributesRef,
    UCode, UMessage as CoreMessage, UPriority, UStatusCode, UUri, UuidIssuer, local_method,
    local_reply, local_topic, local_uuri, route_setup,
};
use up_rust::{
    AuthToken, BoxFuture, Capability, TransportHandle, TransportIdentity,
    UAttributes as HostedAttributes, UListener, UMessage as HostedMessage, UTransport,
};
use up_transport_inmemory::{
    InMemoryTransport, StdMonotonicClock, TransportConfig, TransportError, WallClock,
};

// Use the same epoch for message creation and UUIDv7 expiry checks.
struct FixtureWall(EpochMs);

impl WallClock for FixtureWall {
    fn now_ms(&self) -> Option<u64> {
        Some(self.0.as_millis())
    }
}

fn transport_at(epoch: EpochMs) -> Arc<InMemoryTransport> {
    Arc::new(InMemoryTransport::with_clocks(
        TransportConfig::default(),
        Arc::new(StdMonotonicClock::new()),
        Arc::new(FixtureWall(epoch)),
    ))
}

const TOPIC_URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
const TOPIC_URI_2: UUri = local_uuri!(0x10AB, 1, 1, 0x8002);
const TOPIC_URI_3: UUri = local_uuri!(0x10AB, 1, 1, 0x8003);
const CALLER_URI: UUri = local_uuri!(0x00AA, 1, 1, 0x0000);
const METHOD_URI: UUri = local_uuri!(0x00BB, 1, 1, 0x0007);
const TOPIC_ADDR: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const CALLER_ADDR: ReplyAddress<'static> = local_reply!(&CALLER_URI);
const METHOD_ADDR: MethodAddress<'static> = local_method!(&METHOD_URI);
const SLOT_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 64);
const LARGE_SLOT_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 1024);

/// End-to-end verification summary returned by [`run_walking_skeleton`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkeletonReport {
    /// Physical transmit slot base address.
    pub tx_base_addr: usize,
    /// Physical receive slot base address (equals `tx_base_addr` for zero-copy transfer).
    pub rx_base_addr: usize,
    /// True when the released slot was volatile-zeroed before reuse.
    pub slot_wiped_on_drop: bool,
    /// Number of listeners matched by the hosted `InMemoryTransport::publish`.
    pub publish_deliveries: usize,
    /// True when the hosted RPC response matched the request ID and payload.
    pub rpc_round_trip_ok: bool,
    /// True when [`InMemoryTransport`] delivered a message via [`TransportHandle`] and
    /// [`UTransport`].
    pub utransport_trait_round_trip_ok: bool,
    /// True when dropping `ListenerGuard` transitioned `ListenerReceiver` to `ListenerClosed`.
    pub raii_drop_closed_listener: bool,
    /// True when `ZeroizeOnDrop` scrubbed both `TokenBuf` and `SafetySeed74` on scope exit.
    pub secrets_zeroized: bool,
    /// True when `ZeroizeOnDrop` scrubbed secrets on `?` early error return.
    pub early_error_zeroized: bool,
}

/// Summary returned by [`run_multi_payload_workload`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiPayloadReport {
    /// Payload size exercised across zero-copy slot, pub/sub, `UTransport`, and RPC paths.
    pub payload_len: usize,
    /// Number of publish messages verified across all subscribers.
    pub verified_publishes: usize,
    /// True when the zero-copy SPSC transfer kept identical base addresses and wiped on drop.
    pub zero_copy_and_wiped: bool,
    /// True when the authenticated RPC round-trip (with `AuthToken` and `traceparent`) matched.
    pub rpc_verified: bool,
    /// True when the [`UTransport`] trait push listener received the expected message.
    pub utransport_verified: bool,
}

/// Minimal `UListener` using the zero-allocation `try_on_receive` fast path.
struct CaptureListener {
    last: Mutex<Option<HostedMessage>>,
}

impl CaptureListener {
    fn new() -> Self {
        Self {
            last: Mutex::new(None),
        }
    }

    fn take(&self) -> Result<Option<HostedMessage>, UStatusCode> {
        let mut guard = self.last.lock().map_err(|_| UStatusCode::INTERNAL)?;
        Ok(guard.take())
    }
}

impl UListener for CaptureListener {
    fn on_receive(&self, message: HostedMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Ok(mut guard) = self.last.lock() {
                *guard = Some(message);
            }
        })
    }

    fn try_on_receive(&self, message: HostedMessage) -> Result<(), HostedMessage> {
        match self.last.lock() {
            Ok(mut guard) => {
                *guard = Some(message);
                Ok(())
            }
            Err(_) => Err(message),
        }
    }
}

/// Polls an immediately-completing future once using `Waker::noop()`, avoiding any executor or
/// `thread::park` dependency.
fn poll_ready<F: Future>(future: F) -> Result<F::Output, UStatusCode> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = pin!(future);
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(out) => Ok(out),
        Poll::Pending => Err(UStatusCode::INTERNAL),
    }
}

/// Helper proving `ZeroizeOnDrop` volatile-scrubs credentials even on a `?` early return.
fn early_error_scrub_path(
    token: &mut TokenBuf<32>,
    seed: &mut SafetySeed74,
) -> Result<(), Box<dyn Error>> {
    let tok_guard = ZeroizeOnDrop::new(token);
    let seed_guard = ZeroizeOnDrop::new(seed);
    if tok_guard.expose_secret().is_empty() || seed_guard.low_bits() == 0 {
        return Err(Box::new(RefusalCode::INVALID_ARGUMENT));
    }
    Err(RefusalCode::PERMISSION_DENIED)?;
    Ok(())
}

/// Runs the single-threaded cross-crate walking skeleton under bare `?`:
///
/// 1. `up-core` + `up-binding-core::ZeroizeOnDrop` guards credential material.
/// 2. `up-binding-core::SpscSlotPool::try_split` + `SlotWrite: TxBacking` -> `TxEnvelope`
///    publishes an aligned frame and `SlotRead::pin` receives it zero-copy (`rx_base == tx_base`).
/// 3. `up-core::UMessage` borrows the pinned slot bytes and bridges into `up-rust::UMessage`.
/// 4. Dropping `RxPin` volatile-zeroes the slot before reuse.
/// 5. `up-transport-inmemory` delivers both publish and correlated RPC request/response messages,
///    and is also driven through the real `up_rust::UTransport` + `TransportHandle` traits.
/// 6. Dropping `ListenerGuard` unregisters the listener and surfaces `TransportError::ListenerClosed`.
/// 7. Dropping `ZeroizeOnDrop` guards scrubs secrets on both normal completion and `?` early return.
///
/// # Errors
///
/// Propagates any error from `up-core`, `up-binding-core`, `up-rust`, or `up-transport-inmemory`
/// directly via bare `?`.
pub fn run_walking_skeleton() -> Result<SkeletonReport, Box<dyn Error>> {
    let now = EpochMs::from_millis(1_800_000_000_000);
    let mut issuer = UuidIssuer::EMPTY;
    let pub_id = issuer.issue_next(now, Entropy62::from_u64_masked(11))?;
    let req_id = issuer.issue_next(now, Entropy62::from_u64_masked(22))?;
    let resp_id = issuer.issue_next(now, Entropy62::from_u64_masked(33))?;
    let trait_pub_id = issuer.issue_next(now, Entropy62::from_u64_masked(44))?;

    let mut session_token = TokenBuf::<32>::from_bytes(b"walking-skeleton-secret")?;
    let mut safety_seed =
        SafetySeed74::from_be_bytes([0x02, 0xA5, 0xF0, 0x0D, 0x11, 0x22, 0x33, 0x44, 0x55, 0xF1]);

    let (tx_base_addr, rx_base_addr, slot_wiped_on_drop, hosted_pub);
    {
        let tok_guard = ZeroizeOnDrop::new(&mut session_token);
        let seed_guard = ZeroizeOnDrop::new(&mut safety_seed);
        if tok_guard.expose_secret() != b"walking-skeleton-secret" || seed_guard.low_bits() == 0 {
            return Err(Box::new(RefusalCode::INTERNAL));
        }

        // 1. Zero-copy SPSC slot transfer using `SpscSlotPool::try_split` + `SlotWrite: TxBacking`.
        let pool = SpscSlotPool::<2, 128, Align8>::new();
        let (mut tx, mut rx) = pool.try_split()?;
        let slot = tx.try_claim()?;
        tx_base_addr = slot.base_addr();
        let payload = b"vehicle-speed=72";

        let mut env = slot.envelope(&SLOT_SETUP, 16, Some(payload.len()))?;
        env.write_metadata(pub_id.as_bytes())?;
        let written = env.fill_payload_writer(|w| w.put_slice(payload))?;
        if written != payload.len() {
            return Err(Box::new(RefusalCode::INTERNAL));
        }
        env.commit_no_prefix()?;

        let pin = rx.try_receive().ok_or(RefusalCode::DATA_LOSS)?.pin()?;
        let raw = pin.payload().ok_or(RefusalCode::DATA_LOSS)?;
        rx_base_addr = raw.as_ptr().addr();
        let (id_bytes, body) = raw
            .split_first_chunk::<16>()
            .ok_or(RefusalCode::DATA_LOSS)?;
        if id_bytes != pub_id.as_bytes() || body != payload {
            return Err(Box::new(RefusalCode::DATA_LOSS));
        }

        // 2. Borrow pinned zero-copy slot bytes as `up-core::UMessage`, then bridge to `up-rust`.
        let core_pub = CoreMessage::publish(pub_id, TOPIC_ADDR)?
            .with_priority(UPriority::CS3)
            .with_ttl(TtlMs::SEC_5)
            .with_payload(EncodingId(1), body);
        core_pub.validate()?;
        hosted_pub = HostedMessage::try_from(&core_pub)?;

        // Drop `RxPin` (consumer-side word-wide volatile erasure) and confirm clean reuse.
        drop(pin);
        let mut reclaimed = tx.try_claim()?;
        slot_wiped_on_drop = reclaimed.as_mut_slice().iter().all(|&b| b == 0);
        reclaimed.abort();
    }
    let secrets_zeroized = session_token.is_empty() && safety_seed.to_be_bytes() == [0u8; 10];

    // 3. Hosted `up-transport-inmemory` publish + RPC + RAII guard drop closure.
    let transport = transport_at(now);
    let any_caller: UUri = "//*/FFFF/FFFF/FF/0".parse()?;

    let (pub_guard, pub_rx) = transport.register_listener(&TOPIC_URI, None)?;
    let publish_deliveries = transport.publish(hosted_pub)?;
    let delivered_pub = pub_rx.recv()?;
    if delivered_pub.id() != pub_id
        || delivered_pub.try_payload()? != Some(&b"vehicle-speed=72"[..])
    {
        return Err(Box::new(UStatusCode::DATA_LOSS));
    }
    drop(delivered_pub);

    // RAII drop of `pub_guard` immediately closes `pub_rx` without an explicit `.revoke()`.
    drop(pub_guard);
    let raii_drop_closed_listener = matches!(
        (pub_rx.try_recv(), pub_rx.recv()),
        (
            Err(TransportError::ListenerClosed),
            Err(TransportError::ListenerClosed)
        )
    );
    drop(pub_rx);

    // Correlated RPC request -> response through `up-core` -> `up-rust` -> `up-transport-inmemory`.
    let (rpc_guard, rpc_rx) = transport.register_listener(&any_caller, Some(&METHOD_URI))?;
    let core_req = CoreMessage::request(req_id, CALLER_ADDR, METHOD_ADDR, TtlMs::SEC_1)?
        .with_priority(UPriority::CS5)
        .with_payload(EncodingId(1), b"get-gear");
    let hosted_req = HostedMessage::try_from(&core_req)?;

    let waiter = transport.send_request(hosted_req)?;
    let received_req = rpc_rx.recv()?;
    if received_req.try_payload()? != Some(&b"get-gear"[..]) {
        return Err(Box::new(UStatusCode::DATA_LOSS));
    }
    let resp_attrs = HostedAttributes::response(resp_id, received_req.attributes())?
        .with_encoding(EncodingId(1));
    drop(received_req);
    let hosted_resp = HostedMessage::from_parts(resp_attrs, Some(b"DRIVE".to_vec()))?;
    transport.send_response(hosted_resp)?;

    let received_resp = waiter.recv()?;
    let rpc_round_trip_ok = received_resp.attributes().request_id() == Some(req_id)
        && received_resp.try_payload()? == Some(&b"DRIVE"[..]);
    drop(received_resp);
    drop(rpc_guard);
    drop(rpc_rx);

    // 4. Exercise real `up_rust::UTransport` + `TransportHandle` traits on `InMemoryTransport`.
    let handle = TransportHandle::new(transport.transport_id())
        .with_classic(Arc::clone(&transport) as Arc<dyn UTransport>)?;
    let capture = Arc::new(CaptureListener::new());
    let trait_guard = poll_ready(UTransport::register_listener(
        transport.as_ref(),
        &TOPIC_URI,
        None,
        Arc::clone(&capture) as Arc<dyn UListener>,
    ))??;
    let trait_attrs =
        HostedAttributes::publish(trait_pub_id, TOPIC_URI)?.with_encoding(EncodingId(1));
    let trait_msg = HostedMessage::from_parts(trait_attrs, Some(b"via-utransport".to_vec()))?;
    let cap_used = poll_ready(handle.send(trait_msg))??;
    let captured = capture.take()?;
    poll_ready(trait_guard.unregister())??;
    let utransport_trait_round_trip_ok = cap_used == Capability::Classic
        && captured
            .as_ref()
            .and_then(|m| m.try_payload().ok().flatten())
            == Some(&b"via-utransport"[..]);
    drop(captured);
    drop(capture);
    drop(handle);
    drop(transport);

    // 5. Confirm `ZeroizeOnDrop` scrubs secrets on `?` early error return too.
    let mut err_tok = TokenBuf::<32>::from_bytes(b"early-err-secret")?;
    let mut err_seed = SafetySeed74::from_be_bytes([0xAA; 10]);
    let early_res = early_error_scrub_path(&mut err_tok, &mut err_seed);
    let early_error_zeroized =
        early_res.is_err() && err_tok.is_empty() && err_seed.to_be_bytes() == [0u8; 10];

    let _ = (UAttributesRef::empty(), UCode::Ok);
    Ok(SkeletonReport {
        tx_base_addr,
        rx_base_addr,
        slot_wiped_on_drop,
        publish_deliveries,
        rpc_round_trip_ok,
        utransport_trait_round_trip_ok,
        raii_drop_closed_listener,
        secrets_zeroized,
        early_error_zeroized,
    })
}

/// Exercises a realistic multi-listener, multi-payload, authenticated (`AuthToken` + W3C
/// `traceparent`) walking-skeleton workload across `SpscSlotPool`, `up-core`, `up-rust::UTransport`,
/// and `InMemoryTransport` without prematurely dropping the RPC request before response creation.
///
/// # Errors
///
/// Returns `INVALID_ARGUMENT` if `payload_len == 0` or `payload_len > 1024`, or propagates any
/// transport/binding error via bare `?`.
pub fn run_multi_payload_workload(
    payload_len: usize,
) -> Result<MultiPayloadReport, Box<dyn Error>> {
    if payload_len == 0 || payload_len > 1024 {
        return Err(Box::new(RefusalCode::INVALID_ARGUMENT));
    }
    let now = EpochMs::from_millis(1_800_000_001_000);
    let mut issuer = UuidIssuer::EMPTY;
    let payload = vec![0x5Au8; payload_len];
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let token_bytes = [b'K'; 128];

    // 1. Realistic-size zero-copy SPSC slot transfer + volatile drop-wipe.
    let zero_copy_and_wiped = {
        let pool = SpscSlotPool::<2, 1088, Align8>::new();
        let (mut tx, mut rx) = pool.try_split()?;
        let slot = tx.try_claim()?;
        let tx_addr = slot.base_addr();
        let slot_id = issuer.issue_next(now, Entropy62::from_u64_masked(101))?;
        let mut env = slot.envelope(&LARGE_SLOT_SETUP, 16, Some(payload.len()))?;
        env.write_metadata(slot_id.as_bytes())?;
        let written = env.fill_payload_writer(|w| w.put_slice(&payload))?;
        if written != payload.len() {
            return Err(Box::new(RefusalCode::INTERNAL));
        }
        env.commit_no_prefix()?;

        let pin = rx.try_receive().ok_or(RefusalCode::DATA_LOSS)?.pin()?;
        let raw = pin.payload().ok_or(RefusalCode::DATA_LOSS)?;
        let rx_addr = raw.as_ptr().addr();
        let (id_bytes, body) = raw
            .split_first_chunk::<16>()
            .ok_or(RefusalCode::DATA_LOSS)?;
        let matched = tx_addr == rx_addr && id_bytes == slot_id.as_bytes() && body == payload;
        drop(pin);
        let mut reclaimed = tx.try_claim()?;
        let wiped = reclaimed.as_mut_slice().iter().all(|&b| b == 0);
        reclaimed.abort();
        matched && wiped
    };

    // 2. Multi-listener pub/sub + UTransport trait push + overlapping authenticated RPC.
    let transport = transport_at(now);
    let handle = TransportHandle::new(transport.transport_id())
        .with_classic(Arc::clone(&transport) as Arc<dyn UTransport>)?;
    let any_caller: UUri = "//*/FFFF/FFFF/FF/0".parse()?;
    let topics = [TOPIC_URI, TOPIC_URI_2, TOPIC_URI_3];

    let (g1, rx1) = transport.register_listener(&topics[0], None)?;
    let (g2, rx2) = transport.register_listener(&topics[1], None)?;
    let (g3, rx3) = transport.register_listener(&topics[2], None)?;
    let (rpc_guard, rpc_rx) = transport.register_listener(&any_caller, Some(&METHOD_URI))?;
    let capture = Arc::new(CaptureListener::new());
    let trait_guard = poll_ready(UTransport::register_listener(
        transport.as_ref(),
        &topics[0],
        None,
        Arc::clone(&capture) as Arc<dyn UListener>,
    ))??;

    // Queue 4 realistic messages across 3 topics (topic 0 also fans out to the UListener).
    for i in 0u64..4 {
        let idx = usize::try_from(i % 3).unwrap_or(0);
        let topic = topics.get(idx).ok_or(UStatusCode::INTERNAL)?.clone();
        let msg_id =
            issuer.issue_next(now, Entropy62::from_u64_masked(200u64.saturating_add(i)))?;
        let attrs = HostedAttributes::publish(msg_id, topic)?
            .with_traceparent(traceparent)?
            .with_encoding(EncodingId(1));
        let msg = HostedMessage::from_parts(attrs, Some(payload.clone()))?;
        poll_ready(handle.send(msg))??;
    }

    // Overlapping authenticated RPC (request stays live while response is constructed and sent).
    let req_id = issuer.issue_next(now, Entropy62::from_u64_masked(300))?;
    let resp_id = issuer.issue_next(now, Entropy62::from_u64_masked(301))?;
    let req_attrs = HostedAttributes::request(req_id, CALLER_URI, METHOD_URI, 2_000)?
        .with_token(AuthToken::try_new(&token_bytes)?)
        .with_traceparent(traceparent)?
        .with_encoding(EncodingId(1));
    let waiter =
        transport.send_request(HostedMessage::from_parts(req_attrs, Some(payload.clone()))?)?;
    let received_req = rpc_rx.recv()?;
    let resp_attrs = HostedAttributes::response(resp_id, received_req.attributes())?
        .with_traceparent(traceparent)?
        .with_encoding(EncodingId(1));
    let hosted_resp = HostedMessage::from_parts(resp_attrs, Some(payload.clone()))?;
    transport.send_response(hosted_resp)?;
    let received_resp = waiter.recv()?;
    let rpc_verified = received_req.try_payload()? == Some(payload.as_slice())
        && received_resp.try_payload()? == Some(payload.as_slice())
        && received_resp.attributes().request_id() == Some(req_id);
    drop(received_resp);
    drop(received_req);

    let utransport_verified = capture
        .take()?
        .as_ref()
        .and_then(|m| m.try_payload().ok().flatten())
        == Some(payload.as_slice());

    let mut verified_publishes = 0usize;
    for rx in [&rx1, &rx2, &rx3] {
        while let Some(msg) = rx.try_recv()? {
            if msg.try_payload()? != Some(payload.as_slice()) {
                return Err(Box::new(UStatusCode::DATA_LOSS));
            }
            verified_publishes = verified_publishes.saturating_add(1);
        }
    }

    poll_ready(trait_guard.unregister())??;
    g1.revoke()?;
    g2.revoke()?;
    g3.revoke()?;
    rpc_guard.revoke()?;

    Ok(MultiPayloadReport {
        payload_len,
        verified_publishes,
        zero_copy_and_wiped,
        rpc_verified,
        utransport_verified,
    })
}

/// Proves across OS threads that RAII dropping a [`up_transport_inmemory::ListenerGuard`]
/// wakes a parked [`up_transport_inmemory::ListenerReceiver::recv_timeout`] promptly with
/// [`TransportError::ListenerClosed`], using deterministic priming + [`Barrier`] synchronization
/// with zero wall-clock sleeps.
///
/// # Errors
///
/// Propagates transport registration or thread-join errors via bare `?`.
#[expect(
    clippy::disallowed_methods,
    reason = "cross-thread wakeup verification explicitly spawns one scoped receiver thread"
)]
pub fn verify_raii_drop_wakes_parked_receiver() -> Result<(), Box<dyn Error>> {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let (guard, rx) = transport.register_listener(&TOPIC_URI, None)?;
    let primed = Barrier::new(2);
    let mut issuer = UuidIssuer::EMPTY;
    let prime_id = issuer.issue_next(
        EpochMs::from_millis(1_800_000_000_001),
        Entropy62::from_u64_masked(55),
    )?;
    let prime_attrs = HostedAttributes::publish(prime_id, TOPIC_URI)?.with_encoding(EncodingId(1));
    let prime_msg = HostedMessage::from_parts(prime_attrs, Some(b"prime".to_vec()))?;

    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let first = rx.recv()?;
            if first.id() != prime_id {
                return Err(TransportError::InvalidMessage("unexpected prime message"));
            }
            primed.wait();
            rx.recv_timeout(Duration::from_secs(5))
        });

        let delivered = transport.publish(prime_msg)?;
        if delivered != 1 {
            return Err(Box::new(UStatusCode::DATA_LOSS) as Box<dyn Error>);
        }
        primed.wait();
        drop(guard);

        let outcome = handle.join().map_err(|_| UStatusCode::INTERNAL)?;
        if outcome != Err(TransportError::ListenerClosed) {
            return Err(Box::new(UStatusCode::INTERNAL));
        }
        Ok(())
    })
}
