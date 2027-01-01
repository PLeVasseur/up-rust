// SPDX-License-Identifier: Apache-2.0
//! Integration tests for `up-transport-inmemory`.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests spawn threads to verify blocking wakeups and concurrent RPCs"
)]
#![allow(
    clippy::expect_used,
    reason = "test fixture helpers panic immediately on invalid test literals"
)]

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Duration;

use up_rust::{
    BoxFuture, Capability, Exposure, ListenerGuard as ClassicListenerGuard, TransportHandle,
    TransportIdentity, UListener, UTransport,
};
use up_transport_inmemory::{
    EncodingId, InMemoryTransport, LocalAuthority, MonotonicClock, StdMonotonicClock,
    TransportConfig, TransportError, UAttributes, UCode, UMessage, UStatus, UUID, UUri, WallClock,
};

const RAW: EncodingId = EncodingId(1);
const TEST_UUID_EPOCH_MS: u64 = 0x0190_e4c3_1a2b;

struct ManualWallClock {
    now_ms: Mutex<Option<u64>>,
}

impl ManualWallClock {
    fn at(initial_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            now_ms: Mutex::new(Some(initial_ms)),
        })
    }

    fn advance(&self, delta_ms: u64) {
        let mut guard = self.now_ms.lock().expect("wall clock mutex not poisoned");
        if let Some(current) = *guard {
            *guard = Some(current.saturating_add(delta_ms));
        }
    }
}

impl WallClock for ManualWallClock {
    fn now_ms(&self) -> Option<u64> {
        *self.now_ms.lock().ok()?
    }
}

fn id_at(wall_ms: u64, n: u64) -> UUID {
    UUID::from_words((wall_ms << 16) | 0x7000, 0x8000_0000_0000_0000 | n)
}

struct ManualClock {
    now_ms: Mutex<Option<u64>>,
}

impl ManualClock {
    fn at(initial_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            now_ms: Mutex::new(Some(initial_ms)),
        })
    }

    fn set(&self, tick: Option<u64>) {
        *self.now_ms.lock().expect("test clock mutex not poisoned") = tick;
    }

    fn advance(&self, delta_ms: u64) {
        let mut guard = self.now_ms.lock().expect("test clock mutex not poisoned");
        if let Some(current) = *guard {
            *guard = Some(current.saturating_add(delta_ms));
        }
    }
}

impl MonotonicClock for ManualClock {
    fn tick_ms(&self) -> Option<u64> {
        *self.now_ms.lock().ok()?
    }
}

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(future);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => thread::park(),
        }
    }
}

fn id(n: u64) -> UUID {
    UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0000 | n)
}

fn uri(text: &str) -> UUri {
    text.parse().expect("valid UUri")
}

fn publish_msg(n: u64, topic: &UUri, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::publish(id(n), topic.clone())
        .expect("valid publish")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid publish msg")
}

fn publish_msg_ttl(n: u64, topic: &UUri, ttl_ms: u32, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::publish(id(n), topic.clone())
        .expect("valid publish")
        .with_ttl(ttl_ms)
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid publish msg")
}

fn notify_msg(n: u64, source: &UUri, sink: &UUri, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::notification(id(n), source.clone(), sink.clone())
        .expect("valid notification")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid notify msg")
}

fn req_msg(n: u64, caller: &UUri, service: &UUri, ttl_ms: u32, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::request(id(n), caller.clone(), service.clone(), ttl_ms)
        .expect("valid request")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid req msg")
}

fn resp_msg(n: u64, req: &UAttributes, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::response(id(n), req)
        .expect("valid response")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid resp msg")
}

fn payload_bytes(msg: &UMessage) -> &[u8] {
    msg.try_payload()
        .expect("valid payload")
        .expect("present payload")
}

#[derive(Default)]
struct RecordingListener {
    received: Mutex<Vec<UMessage>>,
    use_try_fast_path: bool,
}

impl RecordingListener {
    fn async_only() -> Self {
        Self {
            received: Mutex::new(Vec::new()),
            use_try_fast_path: false,
        }
    }

    fn sync_fast_path() -> Self {
        Self {
            received: Mutex::new(Vec::new()),
            use_try_fast_path: true,
        }
    }

    fn take(&self) -> Vec<UMessage> {
        let mut guard = self.received.lock().expect("listener mutex not poisoned");
        std::mem::take(&mut *guard)
    }
}

impl UListener for RecordingListener {
    fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.received
                .lock()
                .expect("listener mutex not poisoned")
                .push(message);
        })
    }

    fn try_on_receive(&self, message: UMessage) -> Result<(), UMessage> {
        if self.use_try_fast_path {
            self.received
                .lock()
                .expect("listener mutex not poisoned")
                .push(message);
            Ok(())
        } else {
            Err(message)
        }
    }
}

#[test]
fn bounded_listener_registration_and_duplicate_rejection() {
    let transport = InMemoryTransport::new(TransportConfig {
        max_listeners: 2,
        ..TransportConfig::default()
    });
    let t1 = uri("/1/1/1/8001");
    let t2 = uri("/1/1/1/8002");
    let t3 = uri("/1/1/1/8003");

    let (g1, _r1) = transport.register_listener(&t1, None).unwrap();
    assert_eq!(
        transport.register_listener(&t1, None).unwrap_err(),
        TransportError::DuplicateListener
    );

    let (g2, _r2) = transport.register_listener(&t2, None).unwrap();
    assert_eq!(
        transport.register_listener(&t3, None).unwrap_err(),
        TransportError::ListenerCapacityExceeded
    );
    assert_eq!(transport.listener_count().unwrap(), 2);
    assert_ne!(g1.id(), g2.id());

    g1.revoke().unwrap();
    assert_eq!(transport.listener_count().unwrap(), 1);

    // Slot freed after revoke allows re-registering the same filter.
    let (_g1b, _r1b) = transport.register_listener(&t1, None).unwrap();
    assert_eq!(transport.listener_count().unwrap(), 2);
    drop(g2);
    assert_eq!(transport.listener_count().unwrap(), 1);
}

#[test]
fn guard_drop_and_revoke_wake_parked_receivers_cleanly() {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let t_drop = uri("/10/1/1/8001");
    let t_revoke = uri("/10/1/1/8002");

    let (g_drop, rx_drop) = transport.register_listener(&t_drop, None).unwrap();
    let (g_revoke, rx_revoke) = transport.register_listener(&t_revoke, None).unwrap();
    let primed = Barrier::new(3);

    thread::scope(|scope| {
        let h_drop = scope.spawn(|| {
            assert_eq!(payload_bytes(&rx_drop.recv().unwrap()), b"prime-drop");
            primed.wait();
            rx_drop.recv()
        });
        let h_revoke = scope.spawn(|| {
            assert_eq!(payload_bytes(&rx_revoke.recv().unwrap()), b"prime-revoke");
            primed.wait();
            rx_revoke.recv_timeout(Duration::from_secs(10))
        });

        transport
            .publish(publish_msg(10_001, &t_drop, b"prime-drop"))
            .unwrap();
        transport
            .publish(publish_msg(10_002, &t_revoke, b"prime-revoke"))
            .unwrap();
        primed.wait();

        let clock = StdMonotonicClock::new();
        let before_ms = clock.tick_ms().expect("system monotonic clock sample");
        drop(g_drop);
        g_revoke.revoke().unwrap();

        assert_eq!(h_drop.join().unwrap(), Err(TransportError::ListenerClosed));
        assert_eq!(
            h_revoke.join().unwrap(),
            Err(TransportError::ListenerClosed)
        );
        let after_ms = clock.tick_ms().expect("system monotonic clock sample");
        assert!(
            after_ms.saturating_sub(before_ms) < 5_000,
            "parked receivers did not wake promptly"
        );
    });
}

#[test]
fn bounded_per_listener_publish_queue_and_fanout() {
    let transport = InMemoryTransport::new(TransportConfig {
        max_queue_len: 2,
        ..TransportConfig::default()
    });
    let topic = uri("/1/2/1/8001");
    let wildcard = uri("/1/2/1/FFFF");

    let (_g1, rx1) = transport.register_listener(&topic, None).unwrap();
    let (_g2, rx2) = transport.register_listener(&wildcard, None).unwrap();

    assert_eq!(transport.publish(publish_msg(1, &topic, b"m1")).unwrap(), 2);
    assert_eq!(transport.publish(publish_msg(2, &topic, b"m2")).unwrap(), 2);
    // Both queues are full; third publish must fail atomically with QueueFull.
    assert_eq!(
        transport.publish(publish_msg(3, &topic, b"m3")),
        Err(TransportError::QueueFull)
    );

    // Drain one from rx1 only; rx2 is still full so fan-out must still reject atomically.
    assert_eq!(payload_bytes(&rx1.recv().unwrap()), b"m1");
    assert_eq!(
        transport.publish(publish_msg(4, &topic, b"m4")),
        Err(TransportError::QueueFull)
    );

    // Drain one from rx2 as well; now publish succeeds to both listeners.
    assert_eq!(payload_bytes(&rx2.recv().unwrap()), b"m1");
    assert_eq!(transport.publish(publish_msg(5, &topic, b"m5")).unwrap(), 2);
    assert_eq!(payload_bytes(&rx1.recv().unwrap()), b"m2");
    assert_eq!(payload_bytes(&rx1.recv().unwrap()), b"m5");
    assert_eq!(payload_bytes(&rx2.recv().unwrap()), b"m2");
    assert_eq!(payload_bytes(&rx2.recv().unwrap()), b"m5");
}

#[test]
fn rpc_single_request_response_correlation_and_guards() {
    let mono = ManualClock::at(1_000);
    let wall = ManualWallClock::at(TEST_UUID_EPOCH_MS);
    let transport = InMemoryTransport::with_clocks(
        TransportConfig::default(),
        Arc::clone(&mono) as Arc<dyn MonotonicClock>,
        Arc::clone(&wall) as Arc<dyn WallClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let wrong_caller = uri("/99/1/1/0");
    let service = uri("/2/1/1/1");

    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    let mut waiter = transport
        .send_request(req_msg(100, &caller, &service, 2_000, b"get_temp"))
        .unwrap();
    assert_eq!(waiter.request_id(), id(100));

    // Duplicate in-flight request ID rejected.
    assert_eq!(
        transport
            .send_request(req_msg(100, &caller, &service, 2_000, b"dup"))
            .unwrap_err(),
        TransportError::DuplicateRequestId
    );

    let req = svc_rx.recv().unwrap();
    assert_eq!(payload_bytes(&req), b"get_temp");

    // Wrong reply-to endpoint rejected without corrupting the waiter slot.
    let spoof_req = UAttributes::request(id(100), wrong_caller, service.clone(), 2_000).unwrap();
    assert_eq!(
        transport.send_response(resp_msg(101, &spoof_req, b"spoof")),
        Err(TransportError::CorrelationMismatch)
    );

    // Valid correlated response succeeds.
    transport
        .send_response(resp_msg(102, req.attributes(), b"22.5C"))
        .unwrap();

    // Second response for the same request is rejected (single-response correlation).
    assert_eq!(
        transport.send_response(resp_msg(103, req.attributes(), b"second")),
        Err(TransportError::DuplicateResponse)
    );

    let resp = waiter.try_recv().unwrap().expect("fresh response");
    assert_eq!(payload_bytes(&resp), b"22.5C");
    assert_eq!(resp.attributes().request_id(), Some(id(100)));

    // Late response after consumption sees no matching request.
    assert_eq!(
        transport.send_response(resp_msg(104, req.attributes(), b"late")),
        Err(TransportError::NoMatchingRequest)
    );
}

#[test]
fn rpc_local_authority_alias_resolution_accepts_local_and_rejects_remote() {
    let authority: LocalAuthority = "ecu-b".parse().unwrap();
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_local_authority_and_clock(
        TransportConfig::default(),
        authority,
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller_local = uri("/1/1/1/0");
    let caller_named = uri("//ecu-b/1/1/1/0");
    let service_local = uri("/2/1/1/1");
    let service_named = uri("//ecu-b/2/1/1/1");
    let service_remote = uri("//ecu-c/2/1/1/1");

    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service_local))
        .unwrap();

    // Case 1: Request uses unnamed local URIs; response uses explicit `//ecu-b/...` URIs.
    let waiter1 = transport
        .send_request(req_msg(110, &caller_local, &service_local, 2_000, b"q1"))
        .unwrap();
    let _req1 = svc_rx.recv().unwrap();
    let remote_spoof_attrs =
        UAttributes::request(id(110), caller_named.clone(), service_remote, 2_000).unwrap();
    assert_eq!(
        transport.send_response(resp_msg(111, &remote_spoof_attrs, b"bad")),
        Err(TransportError::CorrelationMismatch)
    );
    let named_alias_req =
        UAttributes::request(id(110), caller_named.clone(), service_named.clone(), 2_000).unwrap();
    transport
        .send_response(resp_msg(112, &named_alias_req, b"ok-named"))
        .unwrap();
    assert_eq!(payload_bytes(&waiter1.recv().unwrap()), b"ok-named");

    // Case 2: Request uses explicit `//ecu-b/...` URIs; response uses unnamed local URIs.
    let waiter2 = transport
        .send_request(req_msg(113, &caller_named, &service_named, 2_000, b"q2"))
        .unwrap();
    let _req2 = svc_rx.recv().unwrap();
    let local_alias_req =
        UAttributes::request(id(113), caller_local.clone(), service_local.clone(), 2_000).unwrap();
    transport
        .send_response(resp_msg(114, &local_alias_req, b"ok-local"))
        .unwrap();
    assert_eq!(payload_bytes(&waiter2.recv().unwrap()), b"ok-local");

    // Case 3: Unnamed local authority does NOT treat `//ecu-b/...` as local alias.
    let unnamed_transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let (_u_guard, u_rx) = unnamed_transport
        .register_listener(&any_caller, Some(&service_local))
        .unwrap();
    let u_waiter = unnamed_transport
        .send_request(req_msg(115, &caller_local, &service_local, 2_000, b"q3"))
        .unwrap();
    let _ = u_rx.recv().unwrap();
    let named_req = UAttributes::request(id(115), caller_named, service_named, 2_000).unwrap();
    assert_eq!(
        unnamed_transport.send_response(resp_msg(116, &named_req, b"nope")),
        Err(TransportError::CorrelationMismatch)
    );
    drop(u_waiter);
}

#[test]
fn rpc_concurrent_expired_waiters_never_hijack_live_waiter() {
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    // First waiter uses id(120) with a 50 ms TTL and is NOT dropped until after reuse.
    let mut stale = transport
        .send_request(req_msg(120, &caller, &service, 50, b"old"))
        .unwrap();
    let _old_req = svc_rx.recv().unwrap();

    // Advance virtual clock deterministically past the inclusive TTL boundary (`now > deadline`).
    clock.advance(51);

    // Reuse id(120) for a live RPC running concurrently on another thread.
    let live_waiter = transport
        .send_request(req_msg(120, &caller, &service, 2_000, b"new"))
        .unwrap();
    let live_req = svc_rx.recv().unwrap();
    let ready = Barrier::new(2);
    let reply_transport = transport.clone();

    thread::scope(|scope| {
        let live_handle = scope.spawn(|| {
            ready.wait();
            live_waiter.recv()
        });

        ready.wait();
        // Poll and drop the expired waiter concurrently while the live waiter is waiting.
        assert_eq!(stale.try_recv(), Err(TransportError::Expired));
        drop(stale);

        reply_transport
            .send_response(resp_msg(121, live_req.attributes(), b"live-reply"))
            .unwrap();
        let resp = live_handle
            .join()
            .unwrap()
            .expect("live waiter must not be hijacked");
        assert_eq!(payload_bytes(&resp), b"live-reply");
    });
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
}

#[test]
fn rpc_ttl_freshness_rejects_expired_queued_response_before_dequeue() {
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    // Case 1: Queued response stays fresh at exact inclusive deadline (`now == deadline`),
    // then expires at `deadline + 1`.
    let mut w_fresh = transport
        .send_request(req_msg(199, &caller, &service, 50, b"fresh"))
        .unwrap();
    let req_fresh = svc_rx.recv().unwrap();
    transport
        .send_response(resp_msg(198, req_fresh.attributes(), b"still-valid"))
        .unwrap();
    clock.advance(50);
    assert_eq!(
        payload_bytes(&w_fresh.try_recv().unwrap().expect("fresh at deadline tie")),
        b"still-valid"
    );

    let mut waiter = transport
        .send_request(req_msg(200, &caller, &service, 50, b"hello"))
        .unwrap();
    let req = svc_rx.recv().unwrap();
    transport
        .send_response(resp_msg(201, req.attributes(), b"world"))
        .unwrap();

    // Advance 1 ms past request deadline even though response was already delivered to waiter slot.
    clock.advance(51);
    assert_eq!(waiter.try_recv(), Err(TransportError::Expired));
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);

    // Case 2: Response with shorter own TTL than request is fresh at resp_dl and expired at resp_dl + 1.
    let mut waiter2 = transport
        .send_request(req_msg(202, &caller, &service, 2_000, b"hello2"))
        .unwrap();
    let req2 = svc_rx.recv().unwrap();
    let short_resp_attrs = UAttributes::response(id(203), req2.attributes())
        .unwrap()
        .with_ttl(20)
        .with_encoding(RAW);
    let short_resp = UMessage::from_parts(short_resp_attrs, Some(b"short-lived".to_vec())).unwrap();
    transport.send_response(short_resp).unwrap();
    clock.advance(21);
    assert_eq!(waiter2.try_recv(), Err(TransportError::Expired));

    // Case 3: Response with longer own TTL than request is still capped by the request deadline.
    let mut waiter3 = transport
        .send_request(req_msg(204, &caller, &service, 100, b"hello3"))
        .unwrap();
    let req3 = svc_rx.recv().unwrap();
    clock.advance(60);
    let long_resp_attrs = UAttributes::response(id(205), req3.attributes())
        .unwrap()
        .with_ttl(5_000)
        .with_encoding(RAW);
    let long_resp = UMessage::from_parts(long_resp_attrs, Some(b"capped".to_vec())).unwrap();
    transport.send_response(long_resp).unwrap();
    clock.advance(41);
    assert_eq!(waiter3.try_recv(), Err(TransportError::Expired));
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
}

#[test]
fn listener_queue_discards_expired_messages_before_dequeue() {
    let clock = ManualClock::at(5_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let topic = uri("/1/3/1/8001");
    let (_guard_a, rx_a) = transport.register_listener(&topic, None).unwrap();
    let (_guard_b, rx_b) = transport
        .register_listener(&uri("/1/3/1/FFFF"), None)
        .unwrap();

    transport
        .publish(publish_msg_ttl(300, &topic, 50, b"stale"))
        .unwrap();
    transport
        .publish(publish_msg(301, &topic, b"fresh"))
        .unwrap();

    // At exact 50 ms elapsed (`now == deadline`), message 300 stays live on rx_a.
    clock.advance(50);
    let still_fresh = rx_a.try_recv().unwrap().expect("fresh at deadline tie");
    assert_eq!(still_fresh.id(), id(300));
    assert_eq!(payload_bytes(&still_fresh), b"stale");

    // At 51 ms elapsed (`now > deadline`), message 300 is discarded on rx_b and message 301 is dequeued.
    clock.advance(1);
    let next = rx_b.try_recv().unwrap().expect("fresh message survives");
    assert_eq!(next.id(), id(301));
    assert_eq!(payload_bytes(&next), b"fresh");
}

#[test]
fn recv_timeout_handles_zero_and_duration_max_overflow_cleanly() {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let topic = uri("/1/6/1/8001");
    let (guard, rx) = transport.register_listener(&topic, None).unwrap();

    // Zero timeout on empty queue returns Timeout immediately.
    assert_eq!(
        rx.recv_timeout(Duration::ZERO),
        Err(TransportError::Timeout)
    );

    // Duration::MAX saturates instead of overflowing or turning into an invalid wait.
    transport
        .publish(publish_msg(350, &topic, b"queued"))
        .unwrap();
    let got = rx.recv_timeout(Duration::MAX).unwrap();
    assert_eq!(payload_bytes(&got), b"queued");

    // Concurrent delivery wakes a receiver waiting on Duration::MAX cleanly.
    let ready = Barrier::new(2);
    thread::scope(|scope| {
        let sender = scope.spawn(|| {
            ready.wait();
            transport
                .publish(publish_msg(351, &topic, b"woken"))
                .unwrap();
        });
        ready.wait();
        let msg = rx.recv_timeout(Duration::MAX).unwrap();
        assert_eq!(payload_bytes(&msg), b"woken");
        sender.join().unwrap();
    });

    // Guard drop wakes a receiver waiting on Duration::MAX cleanly.
    let close_ready = Barrier::new(2);
    thread::scope(|scope| {
        let receiver = scope.spawn(|| {
            close_ready.wait();
            rx.recv_timeout(Duration::MAX)
        });
        close_ready.wait();
        drop(guard);
        assert_eq!(
            receiver.join().unwrap(),
            Err(TransportError::ListenerClosed)
        );
    });
}

#[test]
fn payload_bound_and_concurrent_blocking_call() {
    let wall = ManualWallClock::at(TEST_UUID_EPOCH_MS);
    let transport = InMemoryTransport::with_clocks(
        TransportConfig {
            max_payload_bytes: 32,
            ..TransportConfig::default()
        },
        Arc::new(StdMonotonicClock::new()),
        Arc::clone(&wall) as Arc<dyn WallClock>,
    );
    let topic = uri("/1/4/1/8001");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/4/1/0");
    let service = uri("/2/4/1/1");
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    assert_eq!(
        transport
            .publish(publish_msg(400, &topic, &[0u8; 33]))
            .unwrap_err(),
        TransportError::PayloadTooLarge { len: 33, max: 32 }
    );

    let server_transport = transport.clone();
    let server = thread::spawn(move || {
        let req = svc_rx.recv().unwrap();
        let reply = resp_msg(402, req.attributes(), b"pong");
        server_transport.send_response(reply).unwrap();
    });

    let resp = transport
        .call(req_msg(401, &caller, &service, 2_000, b"ping"))
        .unwrap();
    assert_eq!(payload_bytes(&resp), b"pong");
    server.join().unwrap();
}

#[test]
fn rpc_capacity_drop_cleanup_timeout_resume_and_late_response() {
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig {
            max_pending_rpcs: 1,
            ..TransportConfig::default()
        },
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/5/1/0");
    let service = uri("/2/5/1/1");
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    let mut w1 = transport
        .send_request(req_msg(500, &caller, &service, 2_000, b"r1"))
        .unwrap();
    // Second concurrent RPC hits max_pending_rpcs = 1.
    assert_eq!(
        transport
            .send_request(req_msg(501, &caller, &service, 2_000, b"r2"))
            .unwrap_err(),
        TransportError::RpcCapacityExceeded
    );

    // Zero recv_timeout before TTL returns Timeout while keeping the waiter alive.
    assert_eq!(
        w1.recv_timeout(Duration::ZERO),
        Err(TransportError::Timeout)
    );
    assert_eq!(transport.pending_rpc_count().unwrap(), 1);
    let req1 = svc_rx.recv().unwrap();
    transport
        .send_response(resp_msg(502, req1.attributes(), b"ok1"))
        .unwrap();
    assert_eq!(payload_bytes(&w1.recv().unwrap()), b"ok1");

    // Dropping an abandoned waiter immediately frees the RPC slot.
    let w2 = transport
        .send_request(req_msg(503, &caller, &service, 2_000, b"r2"))
        .unwrap();
    drop(w2);
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
    let _ = svc_rx.recv().unwrap();

    // Late response sent past inclusive request TTL expiry is rejected with Expired.
    let w3 = transport
        .send_request(req_msg(504, &caller, &service, 50, b"r3"))
        .unwrap();
    let req3 = svc_rx.recv().unwrap();
    clock.advance(51);
    assert_eq!(
        transport.send_response(resp_msg(505, req3.attributes(), b"late")),
        Err(TransportError::Expired)
    );
    assert_eq!(w3.recv(), Err(TransportError::Expired));
}

#[test]
fn notification_wildcards_local_authority_receiver_drop_and_reregister_isolation() {
    let authority: LocalAuthority = "ecu-b".parse().unwrap();
    let transport = InMemoryTransport::with_local_authority(TransportConfig::default(), authority);
    assert_eq!(transport.local_authority().as_authority().as_str(), "ecu-b");

    let sender = uri("//ecu-a/10/2/1/8001");
    let sink_named = uri("//ecu-b/20/1/1/0");
    let sink_local = uri("/20/1/1/0");
    let filter_src = uri("//*/10/FFFF/1/FFFF");

    let (g1, rx1) = transport
        .register_listener(&filter_src, Some(&sink_local))
        .unwrap();
    // Named alias for the same local authority collides as a duplicate listener.
    assert_eq!(
        transport
            .register_listener(&filter_src, Some(&sink_named))
            .unwrap_err(),
        TransportError::DuplicateListener
    );

    assert_eq!(
        transport
            .send_notification(notify_msg(600, &sender, &sink_named, b"evt"))
            .unwrap(),
        1
    );
    assert_eq!(payload_bytes(&rx1.recv().unwrap()), b"evt");

    // Revoke and immediately re-register the identical filter; old receiver stays closed.
    g1.revoke().unwrap();
    let (g2, rx2) = transport
        .register_listener(&filter_src, Some(&sink_named))
        .unwrap();
    transport
        .send_notification(notify_msg(601, &sender, &sink_named, b"evt2"))
        .unwrap();
    assert_eq!(rx1.try_recv(), Err(TransportError::ListenerClosed));
    assert_eq!(payload_bytes(&rx2.recv().unwrap()), b"evt2");

    // Dropping receiver keeps guard's duplicate reservation active, but stops enqueueing.
    drop(rx2);
    assert_eq!(
        transport
            .register_listener(&filter_src, Some(&sink_named))
            .unwrap_err(),
        TransportError::DuplicateListener
    );
    assert_eq!(
        transport
            .send_notification(notify_msg(602, &sender, &sink_named, b"dropped"))
            .unwrap(),
        0
    );
    g2.revoke().unwrap();

    // Error projection to UStatus maps canonical codes cleanly.
    assert_eq!(
        UStatus::from(TransportError::Poisoned).canonical_code(),
        Some(UCode::Internal)
    );
    assert_eq!(
        UStatus::from(TransportError::Expired).canonical_code(),
        Some(UCode::DeadlineExceeded)
    );
    assert_eq!(
        UStatus::from(TransportError::QueueFull).canonical_code(),
        Some(UCode::ResourceExhausted)
    );
}

#[test]
fn utransport_trait_push_pull_dedup_handle_and_rpc_interop() {
    let authority: LocalAuthority = "device1".parse().unwrap();
    let clock = ManualClock::at(1_000);
    let transport = Arc::new(InMemoryTransport::with_local_authority_and_clock(
        TransportConfig {
            max_listeners: 4,
            max_queue_len: 2,
            max_pending_rpcs: 4,
            max_payload_bytes: 64,
        },
        authority,
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    ));
    let handle = TransportHandle::new(transport.transport_id())
        .with_classic(Arc::clone(&transport) as Arc<dyn UTransport>)
        .unwrap();
    assert_eq!(handle.capabilities(), [Capability::Classic]);

    let topic_local = uri("/1/1/1/8001");
    let topic_named = uri("//device1/1/1/1/8001");

    // Unpolled SendFuture does nothing and stays NotExposed.
    let unpolled = UTransport::send(transport.as_ref(), publish_msg(700, &topic_local, b"ghost"));
    assert_eq!(unpolled.exposure(), Exposure::NotExposed);
    assert_eq!(unpolled.cancel(), Exposure::NotExposed);
    assert_eq!(
        block_on(UTransport::receive(transport.as_ref(), &topic_local, None))
            .unwrap_err()
            .canonical_code(),
        Some(UCode::NotFound)
    );

    // Unmatched UTransport::send buffers onto bounded pull queue, then UTransport::receive pops it.
    block_on(handle.send(publish_msg(701, &topic_named, b"pull-me"))).unwrap();
    let pulled = block_on(UTransport::receive(transport.as_ref(), &topic_local, None)).unwrap();
    assert_eq!(payload_bytes(&pulled), b"pull-me");

    // Oversized payload is refused with NotExposed.
    let oversized_err =
        block_on(handle.send_owned(publish_msg(702, &topic_local, &[0u8; 65]))).unwrap_err();
    assert_eq!(oversized_err.exposure(), Exposure::NotExposed);
    assert_eq!(
        oversized_err.status().canonical_code(),
        Some(UCode::InvalidArgument)
    );

    // Alias deduplication: registering the same Arc on resolved-equal filters returns same ListenerId
    // and delivers each message once until both guards are unregistered.
    let async_listener = Arc::new(RecordingListener::async_only());
    let fast_listener = Arc::new(RecordingListener::sync_fast_path());
    let g_short = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_local,
        None,
        Arc::clone(&async_listener) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g_named = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_named,
        None,
        Arc::clone(&async_listener) as Arc<dyn UListener>,
    ))
    .unwrap();
    assert_eq!(g_short.id(), g_named.id());
    assert_eq!(transport.listener_count().unwrap(), 1);

    // Second distinct UListener + a sync Queue listener all receive fan-out from UTransport::send.
    let g_fast = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_local,
        None,
        Arc::clone(&fast_listener) as Arc<dyn UListener>,
    ))
    .unwrap();
    let (sync_guard, sync_rx) = transport.register_listener(&topic_local, None).unwrap();
    assert_eq!(transport.listener_count().unwrap(), 3);

    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(703, &topic_named, b"fanout"),
    ))
    .unwrap();
    assert_eq!(async_listener.take().len(), 1);
    assert_eq!(fast_listener.take().len(), 1);
    assert_eq!(payload_bytes(&sync_rx.recv().unwrap()), b"fanout");

    // Unregistering one alias guard keeps the ref-counted listener active until the second drops.
    block_on(g_short.unregister()).unwrap();
    block_on(UTransport::send_owned(
        Arc::clone(&transport),
        publish_msg(704, &topic_local, b"still-alive"),
    ))
    .unwrap();
    assert_eq!(async_listener.take().len(), 1);
    assert_eq!(fast_listener.take().len(), 1);
    assert_eq!(payload_bytes(&sync_rx.recv().unwrap()), b"still-alive");

    block_on(g_named.unregister()).unwrap();
    block_on(g_fast.unregister()).unwrap();
    sync_guard.revoke().unwrap();
    assert_eq!(transport.listener_count().unwrap(), 0);

    // Interop: sync send_request answered through UTransport::send(Response).
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();
    let waiter = transport
        .send_request(req_msg(705, &caller, &service, 2_000, b"via-sync"))
        .unwrap();
    let req = svc_rx.recv().unwrap();
    block_on(UTransport::send(
        transport.as_ref(),
        resp_msg(706, req.attributes(), b"via-utransport"),
    ))
    .unwrap();
    assert_eq!(payload_bytes(&waiter.recv().unwrap()), b"via-utransport");
}

#[test]
fn deterministic_clock_reclaims_queue_pull_and_rpc_capacity_and_wakes_blocked_rpc() {
    let clock = ManualClock::at(10_000);
    let authority: LocalAuthority = "ecu-clock".parse().unwrap();
    let transport = Arc::new(InMemoryTransport::with_local_authority_and_clock(
        TransportConfig {
            max_listeners: 4,
            max_queue_len: 1,
            max_pending_rpcs: 1,
            max_payload_bytes: 64,
        },
        authority,
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    ));
    assert_eq!(
        transport.local_authority().as_authority().as_str(),
        "ecu-clock"
    );

    let topic_local = uri("/21/1/1/8001");
    let topic_named = uri("//ecu-clock/21/1/1/8001");
    let pull_topic = uri("/21/1/1/8002");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/21/1/1/0");
    let service = uri("/22/1/1/1");

    // 1. Listener queue capacity reclaims deterministically past inclusive TTL boundary.
    let (_pub_g, pub_rx) = transport.register_listener(&topic_local, None).unwrap();
    transport
        .publish(publish_msg_ttl(800, &topic_named, 100, b"first"))
        .unwrap();
    clock.advance(100);
    assert_eq!(
        transport.publish(publish_msg(801, &topic_named, b"blocked")),
        Err(TransportError::QueueFull)
    );
    clock.advance(1);
    assert_eq!(
        transport
            .publish(publish_msg(802, &topic_named, b"reclaimed"))
            .unwrap(),
        1
    );
    assert_eq!(payload_bytes(&pub_rx.recv().unwrap()), b"reclaimed");

    // 2. Unmatched UTransport pull queue respects inclusive TTL boundary and capacity reclamation.
    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg_ttl(803, &pull_topic, 50, b"pull-ttl"),
    ))
    .unwrap();
    clock.advance(50);
    let full_err = block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(804, &pull_topic, b"pull-full"),
    ))
    .unwrap_err();
    assert_eq!(full_err.exposure(), Exposure::NotExposed);
    assert_eq!(
        full_err.status().canonical_code(),
        Some(UCode::ResourceExhausted)
    );
    clock.advance(1);
    assert_eq!(
        block_on(UTransport::receive(transport.as_ref(), &pull_topic, None))
            .unwrap_err()
            .canonical_code(),
        Some(UCode::NotFound)
    );
    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(805, &pull_topic, b"pull-fresh"),
    ))
    .unwrap();
    let pulled = block_on(UTransport::receive(transport.as_ref(), &pull_topic, None)).unwrap();
    assert_eq!(payload_bytes(&pulled), b"pull-fresh");

    // 3. RPC capacity reclaims deterministically on TTL expiry, and blocked recv() wakes via sweep.
    let (_svc_g, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();
    let w1 = transport
        .send_request(req_msg(810, &caller, &service, 500, b"r1"))
        .unwrap();
    let _req1 = svc_rx.recv().unwrap();
    clock.advance(500);
    assert_eq!(
        transport
            .send_request(req_msg(811, &caller, &service, 500, b"r2"))
            .unwrap_err(),
        TransportError::RpcCapacityExceeded
    );

    let ready = Barrier::new(2);
    thread::scope(|scope| {
        let h_wait = scope.spawn(|| {
            ready.wait();
            w1.recv()
        });
        ready.wait();
        clock.advance(1);
        let _ = transport.sweep_expired().unwrap();
        assert_eq!(h_wait.join().unwrap(), Err(TransportError::Expired));
    });
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);

    // 4. UTransport::send and UTransport::receive refuse fail-closed when clock returns None.
    clock.set(None);
    let send_err = block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(812, &pull_topic, b"no-clock"),
    ))
    .unwrap_err();
    assert_eq!(send_err.exposure(), Exposure::NotExposed);
    assert_eq!(send_err.status().canonical_code(), Some(UCode::Unavailable));
    assert_eq!(
        block_on(UTransport::receive(transport.as_ref(), &pull_topic, None))
            .unwrap_err()
            .canonical_code(),
        Some(UCode::Unavailable)
    );

    // 5. Default system clock short recv_timeout smoke check stays Miri-clean.
    let sys_transport = InMemoryTransport::new(TransportConfig::default());
    let (_sys_g, sys_rx) = sys_transport.register_listener(&topic_local, None).unwrap();
    assert_eq!(
        sys_rx.recv_timeout(Duration::from_millis(2)),
        Err(TransportError::Timeout)
    );
}

#[derive(Default)]
struct GateState {
    open: bool,
    waker: Option<Waker>,
}

struct ExternalGate {
    state: Mutex<GateState>,
    entered: AtomicBool,
    entered_cv: Condvar,
    entered_mu: Mutex<bool>,
    done_cv: Condvar,
    done_mu: Mutex<usize>,
}

impl ExternalGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(GateState::default()),
            entered: AtomicBool::new(false),
            entered_cv: Condvar::new(),
            entered_mu: Mutex::new(false),
            done_cv: Condvar::new(),
            done_mu: Mutex::new(0),
        })
    }

    fn mark_entered(&self) {
        self.entered.store(true, Ordering::Release);
        let mut g = self.entered_mu.lock().expect("entered mutex");
        *g = true;
        self.entered_cv.notify_all();
    }

    fn wait_entered(&self) {
        let mut g = self.entered_mu.lock().expect("entered mutex");
        while !*g {
            g = self.entered_cv.wait(g).expect("entered cv");
        }
    }

    fn open(&self) {
        let waker = {
            let mut g = self.state.lock().expect("gate mutex");
            g.open = true;
            g.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    fn mark_done(&self) {
        let mut g = self.done_mu.lock().expect("done mutex");
        *g = g.saturating_add(1);
        self.done_cv.notify_all();
    }

    fn wait_done(&self, target: usize) {
        let mut g = self.done_mu.lock().expect("done mutex");
        while *g < target {
            g = self.done_cv.wait(g).expect("done cv");
        }
    }

    fn done_count(&self) -> usize {
        *self.done_mu.lock().expect("done mutex")
    }
}

struct GateWait(Arc<ExternalGate>);

impl Future for GateWait {
    type Output = ();

    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut g = self.0.state.lock().expect("gate mutex");
        if g.open {
            Poll::Ready(())
        } else {
            g.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

struct YieldN {
    remaining: usize,
}

impl Future for YieldN {
    type Output = ();

    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.remaining == 0 {
            Poll::Ready(())
        } else {
            self.remaining = self.remaining.saturating_sub(1);
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

#[test]
fn send_future_drop_after_acceptance_completes_parked_callback_on_external_wake() {
    struct ParkedListener {
        gate: Arc<ExternalGate>,
        received: Mutex<Vec<UMessage>>,
    }

    impl UListener for ParkedListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.gate.mark_entered();
                GateWait(Arc::clone(&self.gate)).await;
                self.received.lock().expect("received mutex").push(message);
                self.gate.mark_done();
            })
        }
    }

    struct ManyYieldListener {
        yields: usize,
        done_gate: Arc<ExternalGate>,
        received: Mutex<Vec<UMessage>>,
    }

    impl UListener for ManyYieldListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                YieldN {
                    remaining: self.yields,
                }
                .await;
                self.received.lock().expect("received mutex").push(message);
                self.done_gate.mark_done();
            })
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic = uri("/30/1/1/8001");

    let external_gate = ExternalGate::new();
    let l1 = Arc::new(ParkedListener {
        gate: Arc::clone(&external_gate),
        received: Mutex::new(Vec::new()),
    });
    let yield_done = ExternalGate::new();
    let l2 = Arc::new(ManyYieldListener {
        yields: 100, // strictly greater than 64 polls
        done_gate: Arc::clone(&yield_done),
        received: Mutex::new(Vec::new()),
    });
    let l3 = Arc::new(RecordingListener::sync_fast_path());

    let g1 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&l1) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g2 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&l2) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g3 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&l3) as Arc<dyn UListener>,
    ))
    .unwrap();

    // Poll SendFuture once: accepts the message, starts L1/L2/L3, and parks on L1/L2.
    {
        let mut send_fut = pin!(UTransport::send(
            transport.as_ref(),
            publish_msg(9_001, &topic, b"must-survive-drop"),
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(send_fut.as_mut().poll(&mut cx).is_pending());
        assert_eq!(send_fut.exposure(), Exposure::Uncertain);
        // Drop `send_fut` while L1 is awaiting external wake and L2 still needs >64 polls.
    }

    // L3 already ran synchronously; L2 completes all 100 polls on the transport-owned driver.
    assert_eq!(l3.take().len(), 1);
    yield_done.wait_done(1);
    assert_eq!(l2.received.lock().expect("l2").len(), 1);

    // L1 has entered and is still parked awaiting the external wake.
    external_gate.wait_entered();
    assert_eq!(external_gate.done_count(), 0);

    // External wake resumes L1 and runs it to completion even though SendFuture is gone.
    external_gate.open();
    external_gate.wait_done(1);
    let l1_msgs = l1.received.lock().expect("l1");
    assert_eq!(l1_msgs.len(), 1);
    assert_eq!(payload_bytes(&l1_msgs[0]), b"must-survive-drop");
    drop(l1_msgs);

    block_on(g1.unregister()).unwrap();
    block_on(g2.unregister()).unwrap();
    block_on(g3.unregister()).unwrap();
}

#[test]
fn nested_classic_send_falls_back_to_async_and_busy_sole_rpc_listener_is_not_skipped() {
    // Part A: Nested Classic send while a sync callback runs on the same busy registration must
    // NOT discard `Err(message)` when draining — it must fall back to async `on_receive`.
    struct MixedReentrantListener {
        transport: Arc<InMemoryTransport>,
        topic: UUri,
        async_gate: Arc<ExternalGate>,
        sync_received: Mutex<Vec<Vec<u8>>>,
        async_received: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for MixedReentrantListener {
        fn try_on_receive(&self, message: UMessage) -> Result<(), UMessage> {
            let bytes = payload_bytes(&message).to_vec();
            if bytes == b"trigger" {
                self.sync_received.lock().expect("sync").push(bytes);
                // Nested Classic send to the same busy registration while `try_on_receive` runs.
                block_on(UTransport::send(
                    self.transport.as_ref(),
                    publish_msg(9_102, &self.topic, b"nested-async"),
                ))
                .expect("nested Classic send succeeds upon acceptance");
                Ok(())
            } else {
                // Request async fallback via `on_receive` (`classic.rs:140`).
                Err(message)
            }
        }

        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.async_gate.mark_entered();
                GateWait(Arc::clone(&self.async_gate)).await;
                let bytes = payload_bytes(&message).to_vec();
                self.async_received.lock().expect("async").push(bytes);
                self.async_gate.mark_done();
            })
        }
    }

    let clock = ManualClock::at(1_000);
    let transport = Arc::new(InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    ));
    let topic = uri("/31/1/1/8001");
    let async_gate = ExternalGate::new();
    let mixed = Arc::new(MixedReentrantListener {
        transport: Arc::clone(&transport),
        topic: topic.clone(),
        async_gate: Arc::clone(&async_gate),
        sync_received: Mutex::new(Vec::new()),
        async_received: Mutex::new(Vec::new()),
    });
    let g_mixed = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&mixed) as Arc<dyn UListener>,
    ))
    .unwrap();

    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(9_101, &topic, b"trigger"),
    ))
    .unwrap();

    async_gate.wait_entered();
    async_gate.open();
    async_gate.wait_done(1);

    assert_eq!(
        *mixed.sync_received.lock().expect("sync"),
        vec![b"trigger".to_vec()]
    );
    assert_eq!(
        *mixed.async_received.lock().expect("async"),
        vec![b"nested-async".to_vec()]
    );
    block_on(g_mixed.unregister()).unwrap();

    // Part B: A busy sole push RPC listener must NOT be skipped after RpcWaiter creation.
    struct BusySoleRpcListener {
        transport: Arc<InMemoryTransport>,
        first_gate: Arc<ExternalGate>,
        count: AtomicUsize,
    }

    impl UListener for BusySoleRpcListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let seq = self.count.fetch_add(1, Ordering::AcqRel);
                if seq == 0 {
                    self.first_gate.mark_entered();
                    GateWait(Arc::clone(&self.first_gate)).await;
                    self.transport
                        .send_response(resp_msg(9_111, message.attributes(), b"reply-1"))
                        .expect("reply 1");
                } else {
                    self.transport
                        .send_response(resp_msg(9_112, message.attributes(), b"reply-2"))
                        .expect("reply 2");
                }
            })
        }
    }

    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/31/1/1/0");
    let service = uri("/32/1/1/1");
    let first_gate = ExternalGate::new();
    let rpc_svc = Arc::new(BusySoleRpcListener {
        transport: Arc::clone(&transport),
        first_gate: Arc::clone(&first_gate),
        count: AtomicUsize::new(0),
    });
    let g_rpc = block_on(UTransport::register_listener(
        transport.as_ref(),
        &any_caller,
        Some(&service),
        Arc::clone(&rpc_svc) as Arc<dyn UListener>,
    ))
    .unwrap();

    // First RPC enters and pauses on `first_gate`, marking the sole RPC listener busy.
    let w1 = transport
        .send_request(req_msg(9_110, &caller, &service, 5_000, b"req-1"))
        .unwrap();
    first_gate.wait_entered();

    // Second RPC arrives while the sole listener is busy: must queue and deliver after RPC #1.
    let w2 = transport
        .send_request(req_msg(9_120, &caller, &service, 5_000, b"req-2"))
        .unwrap();
    first_gate.open();

    assert_eq!(payload_bytes(&w1.recv().unwrap()), b"reply-1");
    assert_eq!(payload_bytes(&w2.recv().unwrap()), b"reply-2");
    block_on(g_rpc.unregister()).unwrap();
}

#[test]
fn unregister_waits_for_inflight_callback_and_exempts_self_unregister() {
    struct PausingListener {
        gate: Arc<ExternalGate>,
        finished: Arc<AtomicBool>,
        calls: AtomicUsize,
    }

    impl UListener for PausingListener {
        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::AcqRel);
                self.gate.mark_entered();
                GateWait(Arc::clone(&self.gate)).await;
                self.finished.store(true, Ordering::Release);
                self.gate.mark_done();
            })
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic = uri("/33/1/1/8001");
    let gate = ExternalGate::new();
    let finished = Arc::new(AtomicBool::new(false));
    let listener = Arc::new(PausingListener {
        gate: Arc::clone(&gate),
        finished: Arc::clone(&finished),
        calls: AtomicUsize::new(0),
    });
    let guard = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&listener) as Arc<dyn UListener>,
    ))
    .unwrap();

    // Start delivery and drop SendFuture so the callback stays paused mid-flight on the driver.
    {
        let mut send_fut = pin!(UTransport::send(
            transport.as_ref(),
            publish_msg(9_201, &topic, b"in-flight"),
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(send_fut.as_mut().poll(&mut cx).is_pending());
    }
    gate.wait_entered();
    assert!(!finished.load(Ordering::Acquire));

    // Outside task calls `unregister()`: must stay Pending while the callback is still in flight.
    let mut unreg = pin!(guard.unregister());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(unreg.as_mut().poll(&mut cx).is_pending());

    // Admission is already closed while draining: new sends go to pull queue, not this listener.
    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(9_202, &topic, b"after-draining"),
    ))
    .unwrap();
    let pulled = block_on(UTransport::receive(transport.as_ref(), &topic, None)).unwrap();
    assert_eq!(payload_bytes(&pulled), b"after-draining");
    assert_eq!(listener.calls.load(Ordering::Acquire), 1);

    // Still Pending before the callback finishes.
    assert!(unreg.as_mut().poll(&mut cx).is_pending());
    assert!(!finished.load(Ordering::Acquire));

    // Resume the callback and verify `unregister()` completes only after the callback finishes.
    let release_gate = Arc::clone(&gate);
    thread::scope(|scope| {
        let releaser = scope.spawn(move || {
            release_gate.open();
        });
        block_on(unreg).unwrap();
        assert!(finished.load(Ordering::Acquire));
        releaser.join().unwrap();
    });
    assert_eq!(transport.listener_count().unwrap(), 0);

    // Part B: Self-unregister from inside the callback itself must NOT deadlock.
    struct SelfUnregisterListener {
        guard: Mutex<Option<ClassicListenerGuard>>,
        unregistered: AtomicBool,
    }

    impl UListener for SelfUnregisterListener {
        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let guard = self.guard.lock().expect("guard mutex").take();
                if let Some(g) = guard {
                    g.unregister()
                        .await
                        .expect("self-unregister must not deadlock");
                    self.unregistered.store(true, Ordering::Release);
                }
            })
        }
    }

    let self_topic = uri("/33/1/1/8002");
    let self_listener = Arc::new(SelfUnregisterListener {
        guard: Mutex::new(None),
        unregistered: AtomicBool::new(false),
    });
    let self_guard = block_on(UTransport::register_listener(
        transport.as_ref(),
        &self_topic,
        None,
        Arc::clone(&self_listener) as Arc<dyn UListener>,
    ))
    .unwrap();
    *self_listener.guard.lock().expect("guard mutex") = Some(self_guard);

    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(9_203, &self_topic, b"self-unreg"),
    ))
    .unwrap();
    assert!(self_listener.unregistered.load(Ordering::Acquire));
    assert_eq!(transport.listener_count().unwrap(), 0);
}

#[cfg(not(miri))]
#[test]
fn default_constructor_enforces_uuidv7_creation_time_ttl() {
    use up_rust::platform::SystemWallClock;

    let now_ms = SystemWallClock.now_ms().expect("host wall clock");
    let transport = InMemoryTransport::new(TransportConfig::default());
    let topic = uri("/34/1/1/8001");
    let (_g, rx) = transport.register_listener(&topic, None).unwrap();

    // Backdated UUIDv7 (5 s old with 1 s TTL) must be rejected immediately on default instance.
    let stale_id = id_at(now_ms.saturating_sub(5_000), 1);
    let stale_attrs = UAttributes::publish(stale_id, topic.clone())
        .unwrap()
        .with_ttl(1_000)
        .with_encoding(RAW);
    let stale_msg = UMessage::from_parts(stale_attrs, Some(b"stale".to_vec())).unwrap();
    assert_eq!(
        transport.publish(stale_msg.clone()),
        Err(TransportError::Expired)
    );
    let send_err = block_on(UTransport::send(&transport, stale_msg)).unwrap_err();
    assert_eq!(send_err.exposure(), Exposure::NotExposed);
    assert_eq!(
        send_err.status().canonical_code(),
        Some(UCode::DeadlineExceeded)
    );

    // Fresh UUIDv7 created at current wall time with generous TTL is accepted and delivered.
    let fresh_id = id_at(now_ms, 2);
    let fresh_attrs = UAttributes::publish(fresh_id, topic.clone())
        .unwrap()
        .with_ttl(30_000)
        .with_encoding(RAW);
    let fresh_msg = UMessage::from_parts(fresh_attrs, Some(b"fresh".to_vec())).unwrap();
    assert_eq!(transport.publish(fresh_msg).unwrap(), 1);
    assert_eq!(payload_bytes(&rx.try_recv().unwrap().unwrap()), b"fresh");

    // `with_local_authority` default constructor also enforces UUIDv7 creation-time TTL.
    let authority: LocalAuthority = "ecu-default".parse().unwrap();
    let named_transport =
        InMemoryTransport::with_local_authority(TransportConfig::default(), authority);
    let stale_named_attrs = UAttributes::publish(id_at(now_ms.saturating_sub(5_000), 3), topic)
        .unwrap()
        .with_ttl(1_000)
        .with_encoding(RAW);
    assert_eq!(
        named_transport
            .publish(UMessage::from_parts(stale_named_attrs, Some(b"stale2".to_vec())).unwrap()),
        Err(TransportError::Expired)
    );
}

#[test]
fn creation_time_ttl_boundary_tie_and_mid_fanout_expiry() {
    let mono = ManualClock::at(1_000);
    let wall = ManualWallClock::at(20_000);
    let transport = Arc::new(InMemoryTransport::with_clocks(
        TransportConfig::default(),
        Arc::clone(&mono) as Arc<dyn MonotonicClock>,
        Arc::clone(&wall) as Arc<dyn WallClock>,
    ));
    let topic = uri("/35/1/1/8001");
    let (_q_guard, q_rx) = transport.register_listener(&topic, None).unwrap();

    // 1. Creation-time TTL admitted 60 ms after creation keeps only 40 ms remaining (no restart).
    let created_19940 = id_at(19_940, 1);
    let attrs_rem = UAttributes::publish(created_19940, topic.clone())
        .unwrap()
        .with_ttl(100)
        .with_encoding(RAW);
    transport
        .publish(UMessage::from_parts(attrs_rem, Some(b"rem40".to_vec())).unwrap())
        .unwrap();
    // Exact inclusive tie (`wall = 20_040 == 19_940 + 100`) stays live.
    wall.advance(40);
    mono.advance(40);
    assert_eq!(
        payload_bytes(&q_rx.try_recv().unwrap().expect("live at tie")),
        b"rem40"
    );

    // 2. Exact boundary tie at admission (`wall == created + ttl`) stays live; +1 ms expires.
    let tie_id = id_at(19_940, 2);
    let tie_attrs = UAttributes::publish(tie_id, topic.clone())
        .unwrap()
        .with_ttl(100)
        .with_encoding(RAW);
    transport
        .publish(UMessage::from_parts(tie_attrs, Some(b"tie-admit".to_vec())).unwrap())
        .unwrap();
    assert_eq!(
        payload_bytes(&q_rx.try_recv().unwrap().expect("live on exact tie")),
        b"tie-admit"
    );

    wall.advance(1);
    mono.advance(1);
    let past_id = id_at(19_940, 3);
    let past_attrs = UAttributes::publish(past_id, topic.clone())
        .unwrap()
        .with_ttl(100)
        .with_encoding(RAW);
    assert_eq!(
        transport.publish(UMessage::from_parts(past_attrs, Some(b"past".to_vec())).unwrap()),
        Err(TransportError::Expired)
    );
    drop(_q_guard);

    // 3. Mid-fanout expiry: slow first callback advances time past TTL before second callback.
    struct SlowAdvancingListener {
        mono: Arc<ManualClock>,
        wall: Arc<ManualWallClock>,
        advance_ms: u64,
        received: AtomicUsize,
    }

    impl UListener for SlowAdvancingListener {
        fn try_on_receive(&self, _message: UMessage) -> Result<(), UMessage> {
            self.received.fetch_add(1, Ordering::AcqRel);
            self.mono.advance(self.advance_ms);
            self.wall.advance(self.advance_ms);
            Ok(())
        }

        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    let fanout_topic = uri("/35/1/1/8002");
    let first = Arc::new(SlowAdvancingListener {
        mono: Arc::clone(&mono),
        wall: Arc::clone(&wall),
        advance_ms: 101,
        received: AtomicUsize::new(0),
    });
    let second = Arc::new(RecordingListener::sync_fast_path());
    let g_first = block_on(UTransport::register_listener(
        transport.as_ref(),
        &fanout_topic,
        None,
        Arc::clone(&first) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g_second = block_on(UTransport::register_listener(
        transport.as_ref(),
        &fanout_topic,
        None,
        Arc::clone(&second) as Arc<dyn UListener>,
    ))
    .unwrap();

    // Check mid-fanout expiry on `UTransport::send`.
    let now_wall = wall.now_ms().unwrap();
    let msg_send = UMessage::from_parts(
        UAttributes::publish(id_at(now_wall, 10), fanout_topic.clone())
            .unwrap()
            .with_ttl(100)
            .with_encoding(RAW),
        Some(b"fanout-send".to_vec()),
    )
    .unwrap();
    block_on(UTransport::send(transport.as_ref(), msg_send)).unwrap();
    assert_eq!(first.received.load(Ordering::Acquire), 1);
    assert_eq!(
        second.take().len(),
        0,
        "second callback must not run after message expires during first callback"
    );

    // Check mid-fanout expiry on synchronous `publish` too.
    let now_wall_2 = wall.now_ms().unwrap();
    let msg_pub = UMessage::from_parts(
        UAttributes::publish(id_at(now_wall_2, 11), fanout_topic)
            .unwrap()
            .with_ttl(100)
            .with_encoding(RAW),
        Some(b"fanout-pub".to_vec()),
    )
    .unwrap();
    assert_eq!(transport.publish(msg_pub).unwrap(), 2);
    assert_eq!(first.received.load(Ordering::Acquire), 2);
    assert_eq!(
        second.take().len(),
        0,
        "second callback must not run after message expires during first publish callback"
    );

    block_on(g_first.unregister()).unwrap();
    block_on(g_second.unregister()).unwrap();
}

#[test]
fn listener_drop_revoking_sibling_guard_does_not_deadlock() {
    struct GuardHolder {
        _held: ClassicListenerGuard,
    }

    impl UListener for GuardHolder {
        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));

    // Case 1: `unregister()` drops the last Arc to listener A, whose Drop revokes B's guard.
    let topic_b1 = uri("/36/1/1/8001");
    let topic_a1 = uri("/36/1/1/8002");
    let guard_b1 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_b1,
        None,
        Arc::new(RecordingListener::sync_fast_path()),
    ))
    .unwrap();
    let guard_a1 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_a1,
        None,
        Arc::new(GuardHolder { _held: guard_b1 }),
    ))
    .unwrap();
    assert_eq!(transport.listener_count().unwrap(), 2);
    block_on(guard_a1.unregister()).unwrap();
    assert_eq!(transport.listener_count().unwrap(), 0);

    // Case 2: synchronous `revoke()` follows the same non-deadlocking drop-outside-lock path.
    let topic_b2 = uri("/36/1/1/8003");
    let topic_a2 = uri("/36/1/1/8004");
    let guard_b2 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_b2,
        None,
        Arc::new(RecordingListener::sync_fast_path()),
    ))
    .unwrap();
    let guard_a2 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_a2,
        None,
        Arc::new(GuardHolder { _held: guard_b2 }),
    ))
    .unwrap();
    assert_eq!(transport.listener_count().unwrap(), 2);
    guard_a2.revoke().unwrap();
    assert_eq!(transport.listener_count().unwrap(), 0);
}

#[test]
fn send_owned_retains_driver_until_self_unregistering_yielding_callback_completes() {
    struct OneShotYieldingListener {
        guard: Mutex<Option<ClassicListenerGuard>>,
        recorded: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for OneShotYieldingListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let guard = self.guard.lock().expect("guard mutex").take();
                if let Some(g) = guard {
                    g.unregister().await.expect("self-unregister succeeds");
                    drop(g);
                }
                YieldN { remaining: 2 }.await;
                self.recorded
                    .lock()
                    .expect("recorded mutex")
                    .push(payload_bytes(&message).to_vec());
            })
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic = uri("/37/1/1/8001");
    let listener = Arc::new(OneShotYieldingListener {
        guard: Mutex::new(None),
        recorded: Mutex::new(Vec::new()),
    });
    let guard = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&listener) as Arc<dyn UListener>,
    ))
    .unwrap();
    *listener.guard.lock().expect("guard mutex") = Some(guard);

    // Move the last transport Arc into `send_owned`: the listener drops its guard before yielding,
    // so `send_owned` must keep the transport driver alive until delivery completes.
    let send_fut = UTransport::send_owned(transport, publish_msg(9_301, &topic, b"one-shot"));
    block_on(send_fut).unwrap();
    assert_eq!(
        *listener.recorded.lock().expect("recorded mutex"),
        vec![b"one-shot".to_vec()]
    );
}

#[test]
fn cross_transport_nested_send_completes_without_deadlock() {
    struct ListenerA {
        transport_b: Arc<InMemoryTransport>,
        topic_b: UUri,
        b_sent_reply: Arc<ExternalGate>,
        reply_done: Arc<ExternalGate>,
        received: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for ListenerA {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let bytes = payload_bytes(&message).to_vec();
                self.received
                    .lock()
                    .expect("a received")
                    .push(bytes.clone());
                if bytes == b"start" {
                    // Send to transport B while inside A's callback: must resolve on acceptance.
                    UTransport::send(
                        self.transport_b.as_ref(),
                        publish_msg(9_402, &self.topic_b, b"to-b"),
                    )
                    .await
                    .expect("nested send A -> B completes upon acceptance");
                    // Stay busy until B has resumed on B's driver and sent its reply back to A.
                    GateWait(Arc::clone(&self.b_sent_reply)).await;
                } else if bytes == b"reply" {
                    self.reply_done.mark_done();
                }
            })
        }
    }

    struct ListenerB {
        transport_a: Arc<InMemoryTransport>,
        topic_a: UUri,
        b_sent_reply: Arc<ExternalGate>,
    }

    impl UListener for ListenerB {
        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                // Move execution onto transport B's driver thread.
                YieldN { remaining: 1 }.await;
                // Reply to transport A while A's registration is still busy: must resolve on acceptance.
                UTransport::send(
                    self.transport_a.as_ref(),
                    publish_msg(9_403, &self.topic_a, b"reply"),
                )
                .await
                .expect("nested send B -> busy A completes upon acceptance");
                self.b_sent_reply.open();
            })
        }
    }

    let transport_a = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let transport_b = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic_a = uri("/38/1/1/8001");
    let topic_b = uri("/38/1/1/8002");
    let b_sent_reply = ExternalGate::new();
    let reply_done = ExternalGate::new();

    let listener_a = Arc::new(ListenerA {
        transport_b: Arc::clone(&transport_b),
        topic_b: topic_b.clone(),
        b_sent_reply: Arc::clone(&b_sent_reply),
        reply_done: Arc::clone(&reply_done),
        received: Mutex::new(Vec::new()),
    });
    let listener_b = Arc::new(ListenerB {
        transport_a: Arc::clone(&transport_a),
        topic_a: topic_a.clone(),
        b_sent_reply: Arc::clone(&b_sent_reply),
    });

    let g_a = block_on(UTransport::register_listener(
        transport_a.as_ref(),
        &topic_a,
        None,
        Arc::clone(&listener_a) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g_b = block_on(UTransport::register_listener(
        transport_b.as_ref(),
        &topic_b,
        None,
        Arc::clone(&listener_b) as Arc<dyn UListener>,
    ))
    .unwrap();

    block_on(UTransport::send(
        transport_a.as_ref(),
        publish_msg(9_401, &topic_a, b"start"),
    ))
    .unwrap();
    reply_done.wait_done(1);

    assert_eq!(
        *listener_a.received.lock().expect("a received"),
        vec![b"start".to_vec(), b"reply".to_vec()]
    );
    block_on(g_a.unregister()).unwrap();
    block_on(g_b.unregister()).unwrap();
}

#[test]
fn failed_clock_at_claim_or_advance_never_strands_timeless_or_ttl_messages() {
    use std::collections::VecDeque;

    struct ScriptedClock {
        ticks: Mutex<VecDeque<Option<u64>>>,
        calls: AtomicUsize,
    }

    impl ScriptedClock {
        fn new(seq: &[Option<u64>]) -> Arc<Self> {
            Arc::new(Self {
                ticks: Mutex::new(seq.iter().copied().collect()),
                calls: AtomicUsize::new(0),
            })
        }

        fn set_steady(&self, tick: Option<u64>) {
            let mut g = self.ticks.lock().expect("scripted clock mutex");
            g.clear();
            g.push_back(tick);
        }
    }

    impl MonotonicClock for ScriptedClock {
        fn tick_ms(&self) -> Option<u64> {
            self.calls.fetch_add(1, Ordering::AcqRel);
            let mut g = self.ticks.lock().expect("scripted clock mutex");
            if g.len() > 1 {
                g.pop_front().flatten()
            } else {
                g.front().copied().flatten()
            }
        }
    }

    // Part A: Timeless (`ttl == 0`) publish succeeds without sampling the clock at claim.
    let clock_a = ScriptedClock::new(&[Some(100), None]);
    let transport_a = Arc::new(InMemoryTransport::with_clock(
        TransportConfig {
            max_queue_len: 1,
            ..TransportConfig::default()
        },
        Arc::clone(&clock_a) as Arc<dyn MonotonicClock>,
    ));
    let topic_a = uri("/39/1/1/8001");
    let rec_a = Arc::new(RecordingListener::sync_fast_path());
    let g_a = block_on(UTransport::register_listener(
        transport_a.as_ref(),
        &topic_a,
        None,
        Arc::clone(&rec_a) as Arc<dyn UListener>,
    ))
    .unwrap();

    block_on(UTransport::send(
        transport_a.as_ref(),
        publish_msg(9_501, &topic_a, b"timeless-claim"),
    ))
    .unwrap();
    assert_eq!(clock_a.calls.load(Ordering::Acquire), 1);
    assert_eq!(
        rec_a
            .take()
            .into_iter()
            .map(|m| payload_bytes(&m).to_vec())
            .collect::<Vec<_>>(),
        vec![b"timeless-claim".to_vec()]
    );
    block_on(g_a.unregister()).unwrap();

    // Part B: TTL-bearing message facing a failed clock at claim is cleanly discarded (not
    // stranded) with `Unavailable` + `Exposure::Uncertain`, freeing the 1-slot queue on recovery.
    let clock_b = ScriptedClock::new(&[Some(100), None]);
    let transport_b = Arc::new(InMemoryTransport::with_clock(
        TransportConfig {
            max_queue_len: 1,
            ..TransportConfig::default()
        },
        Arc::clone(&clock_b) as Arc<dyn MonotonicClock>,
    ));
    let topic_b = uri("/39/1/1/8002");
    let rec_b = Arc::new(RecordingListener::sync_fast_path());
    let g_b = block_on(UTransport::register_listener(
        transport_b.as_ref(),
        &topic_b,
        None,
        Arc::clone(&rec_b) as Arc<dyn UListener>,
    ))
    .unwrap();

    let err = block_on(UTransport::send(
        transport_b.as_ref(),
        publish_msg_ttl(9_502, &topic_b, 500, b"ttl-claim-fail"),
    ))
    .unwrap_err();
    assert_eq!(err.exposure(), Exposure::Uncertain);
    assert_eq!(err.status().canonical_code(), Some(UCode::Unknown));
    assert!(!err.status().code().is_retryable());
    assert_eq!(
        err.raw_status_for_diagnostics().canonical_code(),
        Some(UCode::Unavailable)
    );
    assert!(rec_b.take().is_empty());

    clock_b.set_steady(Some(105));
    block_on(UTransport::send(
        transport_b.as_ref(),
        publish_msg_ttl(9_503, &topic_b, 500, b"after-claim-recovery"),
    ))
    .unwrap();
    assert_eq!(
        rec_b
            .take()
            .into_iter()
            .map(|m| payload_bytes(&m).to_vec())
            .collect::<Vec<_>>(),
        vec![b"after-claim-recovery".to_vec()]
    );
    block_on(g_b.unregister()).unwrap();

    // Part C: Failed clock at `advance_or_release` cleanly discards a queued TTL-bearing message
    // while still delivering a queued timeless message without sampling the clock.
    struct GateFirstListener {
        first_gate: Arc<ExternalGate>,
        received: Mutex<Vec<Vec<u8>>>,
        calls: AtomicUsize,
    }

    impl UListener for GateFirstListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let seq = self.calls.fetch_add(1, Ordering::AcqRel);
                if seq == 0 {
                    self.first_gate.mark_entered();
                    GateWait(Arc::clone(&self.first_gate)).await;
                }
                self.received
                    .lock()
                    .expect("gate-first received")
                    .push(payload_bytes(&message).to_vec());
                self.first_gate.mark_done();
            })
        }
    }

    let clock_c = ManualClock::at(200);
    let transport_c = Arc::new(InMemoryTransport::with_clock(
        TransportConfig {
            max_queue_len: 2,
            ..TransportConfig::default()
        },
        Arc::clone(&clock_c) as Arc<dyn MonotonicClock>,
    ));
    let topic_c = uri("/39/1/1/8003");
    let first_gate = ExternalGate::new();
    let listener_c = Arc::new(GateFirstListener {
        first_gate: Arc::clone(&first_gate),
        received: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    });
    let g_c = block_on(UTransport::register_listener(
        transport_c.as_ref(),
        &topic_c,
        None,
        Arc::clone(&listener_c) as Arc<dyn UListener>,
    ))
    .unwrap();

    let mut s1 = pin!(UTransport::send(
        transport_c.as_ref(),
        publish_msg_ttl(9_510, &topic_c, 500, b"first"),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(s1.as_mut().poll(&mut cx).is_pending());
    first_gate.wait_entered();

    let mut s2 = pin!(UTransport::send(
        transport_c.as_ref(),
        publish_msg_ttl(9_511, &topic_c, 500, b"queued-ttl"),
    ));
    assert!(s2.as_mut().poll(&mut cx).is_pending());

    let mut s3 = pin!(UTransport::send(
        transport_c.as_ref(),
        publish_msg(9_512, &topic_c, b"queued-timeless"),
    ));
    assert!(s3.as_mut().poll(&mut cx).is_pending());

    // Fail the clock before msg 1 completes so `advance_or_release` sees `None`:
    // msg 2 (TTL-bearing) must fail cleanly without stranding, and msg 3 (timeless) must deliver.
    clock_c.set(None);
    first_gate.open();

    block_on(s1).unwrap();
    let s2_err = block_on(s2).unwrap_err();
    assert_eq!(s2_err.exposure(), Exposure::Uncertain);
    assert_eq!(s2_err.status().canonical_code(), Some(UCode::Unknown));
    assert!(!s2_err.status().code().is_retryable());
    assert_eq!(
        s2_err.raw_status_for_diagnostics().canonical_code(),
        Some(UCode::Unavailable)
    );
    block_on(s3).unwrap();
    first_gate.wait_done(2);

    assert_eq!(
        *listener_c.received.lock().expect("gate-first received"),
        vec![b"first".to_vec(), b"queued-timeless".to_vec()]
    );
    clock_c.set(Some(210));
    block_on(UTransport::send(
        transport_c.as_ref(),
        publish_msg_ttl(9_513, &topic_c, 500, b"post-advance-recovery"),
    ))
    .unwrap();
    assert_eq!(
        listener_c
            .received
            .lock()
            .expect("gate-first received")
            .len(),
        3
    );
    block_on(g_c.unregister()).unwrap();
}

#[test]
fn driver_worker_isolates_panicking_callback_for_unrelated_listeners() {
    struct PanickingListener {
        gate: Arc<ExternalGate>,
        received_after_panic: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for PanickingListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let bytes = payload_bytes(&message).to_vec();
                if bytes == b"boom" {
                    self.gate.mark_entered();
                    GateWait(Arc::clone(&self.gate)).await;
                    panic!("simulated callback panic on driver thread");
                }
                self.received_after_panic
                    .lock()
                    .expect("after panic")
                    .push(bytes);
                self.gate.mark_done();
            })
        }
    }

    struct HealthyParkedListener {
        gate: Arc<ExternalGate>,
        received: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for HealthyParkedListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.gate.mark_entered();
                GateWait(Arc::clone(&self.gate)).await;
                self.received
                    .lock()
                    .expect("healthy received")
                    .push(payload_bytes(&message).to_vec());
                self.gate.mark_done();
            })
        }
    }

    struct PostPanicYieldListener {
        received: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for PostPanicYieldListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                YieldN { remaining: 1 }.await;
                self.received
                    .lock()
                    .expect("post-panic received")
                    .push(payload_bytes(&message).to_vec());
            })
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic_a = uri("/40/1/1/8001");
    let topic_b = uri("/40/1/1/8002");
    let topic_c = uri("/40/1/1/8003");

    let panic_gate = ExternalGate::new();
    let healthy_gate = ExternalGate::new();
    let listener_a = Arc::new(PanickingListener {
        gate: Arc::clone(&panic_gate),
        received_after_panic: Mutex::new(Vec::new()),
    });
    let listener_b = Arc::new(HealthyParkedListener {
        gate: Arc::clone(&healthy_gate),
        received: Mutex::new(Vec::new()),
    });
    let listener_c = Arc::new(PostPanicYieldListener {
        received: Mutex::new(Vec::new()),
    });

    let g_a = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_a,
        None,
        Arc::clone(&listener_a) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g_b = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_b,
        None,
        Arc::clone(&listener_b) as Arc<dyn UListener>,
    ))
    .unwrap();
    let g_c = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_c,
        None,
        Arc::clone(&listener_c) as Arc<dyn UListener>,
    ))
    .unwrap();

    // Park healthy listener B on the driver thread first.
    let mut send_b = pin!(UTransport::send(
        transport.as_ref(),
        publish_msg(9_601, &topic_b, b"healthy-msg"),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(send_b.as_mut().poll(&mut cx).is_pending());
    healthy_gate.wait_entered();

    // Park panicking listener A on the driver thread and queue a follow-up message behind it.
    let mut send_a_boom = pin!(UTransport::send(
        transport.as_ref(),
        publish_msg(9_602, &topic_a, b"boom"),
    ));
    assert!(send_a_boom.as_mut().poll(&mut cx).is_pending());
    panic_gate.wait_entered();

    let mut send_a_after = pin!(UTransport::send(
        transport.as_ref(),
        publish_msg(9_603, &topic_a, b"after-boom"),
    ));
    assert!(send_a_after.as_mut().poll(&mut cx).is_pending());

    // Trigger the panic on the driver thread; both A sends complete and driver stays alive.
    panic_gate.open();
    block_on(send_a_boom).unwrap();
    block_on(send_a_after).unwrap();
    panic_gate.wait_done(1);
    assert_eq!(
        *listener_a.received_after_panic.lock().expect("after panic"),
        vec![b"after-boom".to_vec()]
    );

    // Unrelated parked listener B still resumes and completes cleanly on the surviving driver.
    healthy_gate.open();
    block_on(send_b).unwrap();
    healthy_gate.wait_done(1);
    assert_eq!(
        *listener_b.received.lock().expect("healthy received"),
        vec![b"healthy-msg".to_vec()]
    );

    // Subsequent async work on a third listener C still runs on the driver thread.
    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(9_604, &topic_c, b"post-panic-ok"),
    ))
    .unwrap();
    assert_eq!(
        *listener_c.received.lock().expect("post-panic received"),
        vec![b"post-panic-ok".to_vec()]
    );

    block_on(g_a.unregister()).unwrap();
    block_on(g_b.unregister()).unwrap();
    block_on(g_c.unregister()).unwrap();
}

#[test]
fn nested_inline_listener_cannot_unregister_caller_before_caller_finishes() {
    struct CallerListenerA {
        transport: Arc<InMemoryTransport>,
        topic_b: UUri,
        b_finished_unreg: Arc<AtomicBool>,
        a_finished: Arc<AtomicBool>,
        a_saw_early_unreg: Arc<AtomicBool>,
    }

    impl UListener for CallerListenerA {
        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                // Send to B on the same transport: B runs inline with TLS stack `[A, B]` and
                // awaits `guard_a.unregister()`. B must park instead of treating A as self.
                UTransport::send(
                    self.transport.as_ref(),
                    publish_msg(9_702, &self.topic_b, b"trigger-b"),
                )
                .await
                .expect("nested send A -> B completes upon acceptance");
                // Yield once so if B had wrongly completed unregister, we observe it before A exits.
                YieldN { remaining: 1 }.await;
                if self.b_finished_unreg.load(Ordering::Acquire) {
                    self.a_saw_early_unreg.store(true, Ordering::Release);
                }
                self.a_finished.store(true, Ordering::Release);
            })
        }
    }

    struct CalleeListenerB {
        guard_a: Mutex<Option<ClassicListenerGuard>>,
        a_finished: Arc<AtomicBool>,
        b_finished_unreg: Arc<AtomicBool>,
        b_saw_a_finished: Arc<AtomicBool>,
        b_done: Arc<ExternalGate>,
    }

    impl UListener for CalleeListenerB {
        fn on_receive(&self, _message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let guard_a = self.guard_a.lock().expect("guard_a mutex").take();
                if let Some(g_a) = guard_a {
                    g_a.unregister()
                        .await
                        .expect("unregister A completes after A finishes");
                }
                self.b_finished_unreg.store(true, Ordering::Release);
                self.b_saw_a_finished
                    .store(self.a_finished.load(Ordering::Acquire), Ordering::Release);
                self.b_done.mark_done();
            })
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic_a = uri("/41/1/1/8001");
    let topic_b = uri("/41/1/1/8002");

    let a_finished = Arc::new(AtomicBool::new(false));
    let b_finished_unreg = Arc::new(AtomicBool::new(false));
    let a_saw_early_unreg = Arc::new(AtomicBool::new(false));
    let b_saw_a_finished = Arc::new(AtomicBool::new(false));
    let b_done = ExternalGate::new();

    let listener_a = Arc::new(CallerListenerA {
        transport: Arc::clone(&transport),
        topic_b: topic_b.clone(),
        b_finished_unreg: Arc::clone(&b_finished_unreg),
        a_finished: Arc::clone(&a_finished),
        a_saw_early_unreg: Arc::clone(&a_saw_early_unreg),
    });
    let listener_b = Arc::new(CalleeListenerB {
        guard_a: Mutex::new(None),
        a_finished: Arc::clone(&a_finished),
        b_finished_unreg: Arc::clone(&b_finished_unreg),
        b_saw_a_finished: Arc::clone(&b_saw_a_finished),
        b_done: Arc::clone(&b_done),
    });

    let g_a = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_a,
        None,
        Arc::clone(&listener_a) as Arc<dyn UListener>,
    ))
    .unwrap();
    *listener_b.guard_a.lock().expect("guard_a mutex") = Some(g_a);

    let g_b = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic_b,
        None,
        Arc::clone(&listener_b) as Arc<dyn UListener>,
    ))
    .unwrap();

    block_on(UTransport::send(
        transport.as_ref(),
        publish_msg(9_701, &topic_a, b"start-a"),
    ))
    .unwrap();
    b_done.wait_done(1);

    assert!(!a_saw_early_unreg.load(Ordering::Acquire));
    assert!(b_saw_a_finished.load(Ordering::Acquire));
    assert_eq!(transport.listener_count().unwrap(), 1);
    block_on(g_b.unregister()).unwrap();
    assert_eq!(transport.listener_count().unwrap(), 0);
}

#[test]
fn concurrent_unregister_and_revoke_on_guard_one_preserves_sibling_guard_messages() {
    struct GatedSharedListener {
        gate: Arc<ExternalGate>,
        calls: AtomicUsize,
        received: Mutex<Vec<Vec<u8>>>,
    }

    impl UListener for GatedSharedListener {
        fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let seq = self.calls.fetch_add(1, Ordering::AcqRel);
                if seq == 0 {
                    self.gate.mark_entered();
                    GateWait(Arc::clone(&self.gate)).await;
                }
                self.received
                    .lock()
                    .expect("shared received")
                    .push(payload_bytes(&message).to_vec());
                self.gate.mark_done();
            })
        }
    }

    let transport = Arc::new(InMemoryTransport::new(TransportConfig::default()));
    let topic = uri("/42/1/1/8001");
    let gate = ExternalGate::new();
    let listener = Arc::new(GatedSharedListener {
        gate: Arc::clone(&gate),
        calls: AtomicUsize::new(0),
        received: Mutex::new(Vec::new()),
    });

    // Register the same listener Arc twice so `refs == 2` behind one shared slot.
    let g1 = Arc::new(
        block_on(UTransport::register_listener(
            transport.as_ref(),
            &topic,
            None,
            Arc::clone(&listener) as Arc<dyn UListener>,
        ))
        .unwrap(),
    );
    let g2 = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&listener) as Arc<dyn UListener>,
    ))
    .unwrap();
    assert_eq!(g1.id(), g2.id());

    // Queue msg 2 behind busy msg 1.
    let mut s1 = pin!(UTransport::send(
        transport.as_ref(),
        publish_msg(9_801, &topic, b"msg-1"),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(s1.as_mut().poll(&mut cx).is_pending());
    gate.wait_entered();

    let mut s2 = pin!(UTransport::send(
        transport.as_ref(),
        publish_msg(9_802, &topic, b"msg-2"),
    ));
    assert!(s2.as_mut().poll(&mut cx).is_pending());

    // Race `g1.unregister()` and `g1.revoke()` across threads: at most one may enter the backend.
    let start = Barrier::new(2);
    let (unreg_res, revoke_res) = thread::scope(|scope| {
        let g1_unreg = Arc::clone(&g1);
        let g1_rev = Arc::clone(&g1);
        let start_ref = &start;
        let t_unreg = scope.spawn(move || {
            start_ref.wait();
            block_on(g1_unreg.unregister())
        });
        let t_rev = scope.spawn(move || {
            start_ref.wait();
            g1_rev.revoke()
        });
        (t_unreg.join().unwrap(), t_rev.join().unwrap())
    });

    let ok_count = usize::from(unreg_res.is_ok()) + usize::from(revoke_res.is_ok());
    assert_eq!(ok_count, 1, "exactly one teardown on guard 1 may succeed");
    if let Err(err) = unreg_res {
        assert!(
            matches!(
                err.canonical_code(),
                Some(UCode::FailedPrecondition | UCode::NotFound)
            ),
            "unexpected unregister error: {err:?}"
        );
    }
    if let Err(err) = revoke_res {
        assert!(
            matches!(
                err.canonical_code(),
                Some(UCode::FailedPrecondition | UCode::NotFound)
            ),
            "unexpected revoke error: {err:?}"
        );
    }

    // Sibling guard 2 stays live and its queued message 2 is preserved and delivered.
    assert_eq!(transport.listener_count().unwrap(), 1);
    drop(g1);
    assert_eq!(transport.listener_count().unwrap(), 1);

    gate.open();
    block_on(s1).unwrap();
    block_on(s2).unwrap();
    gate.wait_done(2);
    assert_eq!(
        *listener.received.lock().expect("shared received"),
        vec![b"msg-1".to_vec(), b"msg-2".to_vec()]
    );

    block_on(g2.unregister()).unwrap();
    assert_eq!(transport.listener_count().unwrap(), 0);
}

#[test]
fn partial_fanout_clock_failure_masks_retryable_status_and_blocks_duplicate_delivery() {
    struct FailOnSampleClock {
        calls: AtomicUsize,
        fail_at: usize,
    }

    impl MonotonicClock for FailOnSampleClock {
        fn tick_ms(&self) -> Option<u64> {
            (self.calls.fetch_add(1, Ordering::SeqCst) != self.fail_at).then_some(100)
        }
    }

    #[derive(Default)]
    struct CountingSink(Mutex<Vec<UMessage>>);

    impl UListener for CountingSink {
        fn try_on_receive(&self, msg: UMessage) -> Result<(), UMessage> {
            self.0.lock().expect("sink lock").push(msg);
            Ok(())
        }

        fn on_receive(&self, msg: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.0.lock().expect("sink lock").push(msg);
            })
        }
    }

    // Two push listeners on the same topic: clock succeeds at admission (#0) and the first
    // listener claim (#1), fails at the second listener claim (#2), then recovers (#3+).
    let transport = Arc::new(InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::new(FailOnSampleClock {
            calls: AtomicUsize::new(0),
            fail_at: 2,
        }),
    ));
    let topic = uri("/39/1/1/8004");
    let a = Arc::new(CountingSink::default());
    let b = Arc::new(CountingSink::default());
    let ga = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&a) as Arc<dyn UListener>,
    ))
    .unwrap();
    let gb = block_on(UTransport::register_listener(
        transport.as_ref(),
        &topic,
        None,
        Arc::clone(&b) as Arc<dyn UListener>,
    ))
    .unwrap();

    let msg = publish_msg_ttl(9_901, &topic, 500, b"deliver-once");
    let deliveries = || {
        let mut counts = [
            a.0.lock().expect("sink a").len(),
            b.0.lock().expect("sink b").len(),
        ];
        counts.sort();
        counts
    };

    let err = block_on(UTransport::send(transport.as_ref(), msg.clone())).unwrap_err();
    assert_eq!(err.exposure(), Exposure::Uncertain);
    assert_eq!(deliveries(), [0, 1]);

    // Status-driven retry caller must NOT resend after partial fan-out.
    if err.status().code().is_retryable() {
        let _ = block_on(UTransport::send(transport.as_ref(), msg.clone()));
    }
    assert_eq!(
        deliveries(),
        [0, 1],
        "uncertain partial fan-out must never trigger a status-driven duplicate delivery"
    );
    assert_eq!(err.status().canonical_code(), Some(UCode::Unknown));
    assert!(!err.status().code().is_retryable());
    assert_eq!(
        err.raw_status_for_diagnostics().canonical_code(),
        Some(UCode::Unavailable)
    );
    for sink in [&a, &b] {
        assert!(sink.0.lock().expect("sink").iter().all(|m| m == &msg));
    }
    block_on(ga.unregister()).unwrap();
    block_on(gb.unregister()).unwrap();

    // Control: pre-handoff clock failure at admission (#0) is `NotExposed`, keeps retryable
    // `Unavailable`, delivers to 0 listeners initially, and retries cleanly once the clock recovers.
    let pre_transport = Arc::new(InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::new(FailOnSampleClock {
            calls: AtomicUsize::new(0),
            fail_at: 0,
        }),
    ));
    let pre_a = Arc::new(CountingSink::default());
    let pre_b = Arc::new(CountingSink::default());
    let pre_ga = block_on(UTransport::register_listener(
        pre_transport.as_ref(),
        &topic,
        None,
        Arc::clone(&pre_a) as Arc<dyn UListener>,
    ))
    .unwrap();
    let pre_gb = block_on(UTransport::register_listener(
        pre_transport.as_ref(),
        &topic,
        None,
        Arc::clone(&pre_b) as Arc<dyn UListener>,
    ))
    .unwrap();
    let pre_deliveries = || {
        let mut counts = [
            pre_a.0.lock().expect("pre sink a").len(),
            pre_b.0.lock().expect("pre sink b").len(),
        ];
        counts.sort();
        counts
    };

    let pre_msg = publish_msg_ttl(9_902, &topic, 500, b"safe-retry");
    let pre_err = block_on(UTransport::send(pre_transport.as_ref(), pre_msg.clone())).unwrap_err();
    assert_eq!(pre_err.exposure(), Exposure::NotExposed);
    assert_eq!(pre_deliveries(), [0, 0]);
    assert_eq!(pre_err.status().canonical_code(), Some(UCode::Unavailable));
    assert!(pre_err.status().code().is_retryable());
    assert_eq!(
        pre_err.raw_status_for_diagnostics().canonical_code(),
        Some(UCode::Unavailable)
    );

    if pre_err.status().code().is_retryable() {
        block_on(UTransport::send(pre_transport.as_ref(), pre_msg.clone())).unwrap();
    }
    assert_eq!(pre_deliveries(), [1, 1]);
    for sink in [&pre_a, &pre_b] {
        assert_eq!(*sink.0.lock().expect("pre sink"), vec![pre_msg.clone()]);
    }
    block_on(pre_ga.unregister()).unwrap();
    block_on(pre_gb.unregister()).unwrap();
}
