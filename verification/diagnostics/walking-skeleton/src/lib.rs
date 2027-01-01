// SPDX-License-Identifier: Apache-2.0
//! `#![forbid(unsafe_code)]` cross-crate walking skeleton composing `up-core`,
//! `up-binding-core` (`SpscSlotPool::try_split`, `SlotWrite: TxBacking`, `TxEnvelope`,
//! `SlotRead::pin`, `ZeroizeOnDrop`), `up-rust` (`UMessage`, `UAttributes`, `UUri`, `UUID`),
//! and `up-transport-inmemory` (`InMemoryTransport`, `ListenerGuard`, `RpcWaiter`) in one
//! end-to-end consumer using bare `?`.
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` ·
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
#![forbid(unsafe_code)]

use std::error::Error;
use std::sync::{Arc, Barrier};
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
use up_rust::{UAttributes as HostedAttributes, UMessage as HostedMessage};
use up_transport_inmemory::{InMemoryTransport, TransportConfig, TransportError};

const TOPIC_URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
const CALLER_URI: UUri = local_uuri!(0x00AA, 1, 1, 0x0000);
const METHOD_URI: UUri = local_uuri!(0x00BB, 1, 1, 0x0007);
const TOPIC_ADDR: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const CALLER_ADDR: ReplyAddress<'static> = local_reply!(&CALLER_URI);
const METHOD_ADDR: MethodAddress<'static> = local_method!(&METHOD_URI);
const SLOT_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 64);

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
    /// True when dropping `ListenerGuard` transitioned `ListenerReceiver` to `ListenerClosed`.
    pub raii_drop_closed_listener: bool,
    /// True when `ZeroizeOnDrop` scrubbed both `TokenBuf` and `SafetySeed74` on scope exit.
    pub secrets_zeroized: bool,
    /// True when `ZeroizeOnDrop` scrubbed secrets on `?` early error return.
    pub early_error_zeroized: bool,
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
/// 5. `up-transport-inmemory` delivers both publish and correlated RPC request/response messages.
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
    let transport = InMemoryTransport::new(TransportConfig::default());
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

    // 4. Confirm `ZeroizeOnDrop` scrubs secrets on `?` early error return too.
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
        raii_drop_closed_listener,
        secrets_zeroized,
        early_error_zeroized,
    })
}

/// Proves across OS threads that RAII dropping a [`up_transport_inmemory::ListenerGuard`]
/// wakes a parked [`up_transport_inmemory::ListenerReceiver::recv`] promptly with
/// [`TransportError::ListenerClosed`].
///
/// # Errors
///
/// Propagates transport registration or thread-join errors via bare `?`.
pub fn verify_raii_drop_wakes_parked_receiver() -> Result<(), Box<dyn Error>> {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let (guard, rx) = transport.register_listener(&TOPIC_URI, None)?;
    let ready = Arc::new(Barrier::new(2));
    let worker_ready = Arc::clone(&ready);

    let handle = thread::spawn(move || {
        worker_ready.wait();
        rx.recv_timeout(Duration::from_secs(5))
    });

    ready.wait();
    // Give the worker thread a brief window to park on the condvar before RAII guard drop.
    thread::sleep(Duration::from_millis(10));
    drop(guard);

    let outcome = handle.join().map_err(|_| UStatusCode::INTERNAL)?;
    if outcome != Err(TransportError::ListenerClosed) {
        return Err(Box::new(UStatusCode::INTERNAL));
    }
    Ok(())
}
