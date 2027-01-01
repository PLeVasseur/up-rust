// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::sync::Barrier;
use std::thread;

const RAW: EncodingId = EncodingId(1);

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

fn id(n: u64) -> UUID {
    UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0000 | n)
}

fn uri(text: &str) -> UUri {
    text.parse().expect("valid test UUri")
}

fn pub_msg(n: u64, topic: &UUri, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::publish(id(n), topic.clone())
        .expect("valid publish attrs")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid publish msg")
}

fn pub_msg_ttl(n: u64, topic: &UUri, ttl_ms: u32, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::publish(id(n), topic.clone())
        .expect("valid publish attrs")
        .with_ttl(ttl_ms)
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid publish msg")
}

fn req_msg(n: u64, caller: &UUri, service: &UUri, ttl_ms: u32, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::request(id(n), caller.clone(), service.clone(), ttl_ms)
        .expect("valid request attrs")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid request msg")
}

fn resp_msg(n: u64, req: &UAttributes, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::response(id(n), req)
        .expect("valid response attrs")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid response msg")
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "poison refusal regression spawns a thread that panics while holding the mutex"
)]
fn poisoned_mutex_is_refused_everywhere_without_into_inner() {
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let topic = uri("/1/1/1/8000");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/2/1/1/0");
    let service = uri("/3/1/1/1");

    let (pub_guard, pub_rx) = transport.register_listener(&topic, None).unwrap();
    let (_svc_guard, _svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();
    let req = req_msg(10, &caller, &service, 5_000, b"ping");
    let req_attrs = req.attributes().clone();
    let mut waiter = transport.send_request(req).unwrap();

    // Poison the internal mutex by panicking on a separate thread while holding the guard.
    let shared_clone = Arc::clone(&transport.shared);
    let join = thread::spawn(move || {
        let _guard = shared_clone.core.state.lock().unwrap();
        panic!("intentional poison for refusal test");
    });
    assert!(join.join().is_err());

    assert_eq!(transport.listener_count(), Err(TransportError::Poisoned));
    assert_eq!(transport.pending_rpc_count(), Err(TransportError::Poisoned));
    assert_eq!(transport.sweep_expired(), Err(TransportError::Poisoned));
    assert_eq!(
        transport
            .register_listener(&uri("/9/1/1/8001"), None)
            .unwrap_err(),
        TransportError::Poisoned
    );
    assert_eq!(
        transport.publish(pub_msg(11, &topic, b"x")),
        Err(TransportError::Poisoned)
    );
    assert_eq!(
        transport
            .send_request(req_msg(12, &caller, &service, 1_000, b"q"))
            .unwrap_err(),
        TransportError::Poisoned
    );
    assert_eq!(
        transport.send_response(resp_msg(13, &req_attrs, b"a")),
        Err(TransportError::Poisoned)
    );
    assert_eq!(pub_rx.try_recv(), Err(TransportError::Poisoned));
    assert_eq!(pub_rx.recv(), Err(TransportError::Poisoned));
    assert_eq!(
        pub_rx.recv_timeout(Duration::from_millis(5)),
        Err(TransportError::Poisoned)
    );
    assert_eq!(waiter.try_recv(), Err(TransportError::Poisoned));
    assert_eq!(
        waiter.recv_timeout(Duration::from_millis(5)),
        Err(TransportError::Poisoned)
    );
    assert_eq!(pub_guard.revoke(), Err(TransportError::Poisoned));

    // Dropping handles against a poisoned mutex must not panic or abort.
    drop(pub_rx);
    drop(waiter);
    drop(_svc_guard);
    drop(_svc_rx);
}

#[test]
fn rpc_ttl_freshness_checked_before_dequeue_at_exact_deadline() {
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_guard, rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    // Case 1: At exact inclusive deadline (`now == deadline`) -> queued response stays live.
    let mut fresh_waiter = transport
        .send_request(req_msg(41, &caller, &service, 1_000, b"req1"))
        .unwrap();
    let req1 = rx.try_recv().unwrap().expect("request queued");
    transport
        .send_response(resp_msg(42, req1.attributes(), b"resp1"))
        .unwrap();
    clock.advance(1_000);
    assert_eq!(
        fresh_waiter
            .try_recv()
            .unwrap()
            .expect("fresh at inclusive deadline tie")
            .try_payload()
            .unwrap(),
        Some(&b"resp1"[..])
    );

    // Case 2: At `now == deadline + 1` -> queued response MUST be refused with Expired.
    let mut expired_waiter = transport
        .send_request(req_msg(43, &caller, &service, 1_000, b"req2"))
        .unwrap();
    let req2 = rx.try_recv().unwrap().expect("request queued");
    transport
        .send_response(resp_msg(44, req2.attributes(), b"resp2"))
        .unwrap();

    clock.advance(1_001);
    assert_eq!(expired_waiter.try_recv(), Err(TransportError::Expired));
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
    assert_eq!(
        expired_waiter.try_recv(),
        Err(TransportError::AlreadyCompleted)
    );
}

#[test]
fn duration_to_ms_ceil_and_saturating_deadline_handle_zero_subms_and_overflow() {
    assert_eq!(duration_to_ms_ceil(Duration::ZERO), 0);
    assert_eq!(duration_to_ms_ceil(Duration::from_nanos(1)), 1);
    assert_eq!(duration_to_ms_ceil(Duration::from_micros(999)), 1);
    assert_eq!(duration_to_ms_ceil(Duration::from_millis(1)), 1);
    assert_eq!(
        duration_to_ms_ceil(Duration::from_millis(5).saturating_add(Duration::from_nanos(1))),
        6
    );
    assert_eq!(duration_to_ms_ceil(Duration::MAX), u64::MAX);

    let now = 10_000u64;
    assert_eq!(saturating_deadline_ms(now, Duration::ZERO), now);
    assert_eq!(
        saturating_deadline_ms(now, Duration::from_secs(5)),
        15_000u64
    );
    assert_eq!(saturating_deadline_ms(now, Duration::MAX), u64::MAX);
}

#[test]
fn uri_resolved_eq_resolves_local_aliases_and_rejects_wildcards_or_remote() {
    let ecu_b: LocalAuthority = "ecu-b".parse().unwrap();
    let unnamed = LocalAuthority::unnamed();

    let short = uri("/2/1/1/1");
    let named_b = uri("//ecu-b/2/1/1/1");
    let named_c = uri("//ecu-c/2/1/1/1");
    let wild = uri("//*/2/1/1/1");

    assert!(uri_resolved_eq(&short, &named_b, &ecu_b));
    assert!(uri_resolved_eq(&named_b, &short, &ecu_b));
    assert!(!uri_resolved_eq(&short, &named_c, &ecu_b));
    assert!(!uri_resolved_eq(&named_b, &wild, &ecu_b));
    assert!(!uri_resolved_eq(&short, &wild, &ecu_b));

    assert!(uri_resolved_eq(&short, &short, &unnamed));
    assert!(!uri_resolved_eq(&short, &named_b, &unnamed));
}

#[test]
fn rpc_expired_waiter_poll_and_drop_cannot_hijack_reused_request_id() {
    let clock = ManualClock::at(1_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_guard, rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    // First waiter uses request_id = 77 and expires deterministically before being polled or dropped.
    let mut stale_waiter = transport
        .send_request(req_msg(77, &caller, &service, 1_000, b"stale"))
        .unwrap();
    let _stale_req = rx.try_recv().unwrap().expect("stale request queued");

    clock.advance(1_001);

    // Second waiter reuses request_id = 77; send_request evicts the expired first slot.
    let live_waiter = transport
        .send_request(req_msg(77, &caller, &service, 5_000, b"live"))
        .unwrap();
    assert_ne!(stale_waiter.waiter_id, live_waiter.waiter_id);
    assert_eq!(transport.pending_rpc_count().unwrap(), 1);

    let live_req = rx.try_recv().unwrap().expect("live request queued");

    // Polling AND dropping the stale waiter must NOT evict or disturb the live waiter.
    assert_eq!(stale_waiter.try_recv(), Err(TransportError::Expired));
    drop(stale_waiter);
    assert_eq!(transport.pending_rpc_count().unwrap(), 1);

    // Also test dropping an unpolled expired waiter directly while a live waiter reuses the ID.
    let unpolled_stale = transport
        .send_request(req_msg(78, &caller, &service, 1_000, b"stale2"))
        .unwrap();
    let _ = rx.try_recv().unwrap();
    clock.advance(1_001);

    let live_waiter2 = transport
        .send_request(req_msg(78, &caller, &service, 5_000, b"live2"))
        .unwrap();
    let live_req2 = rx.try_recv().unwrap().expect("live2 request queued");
    drop(unpolled_stale);
    assert_eq!(transport.pending_rpc_count().unwrap(), 2);

    // Both live waiters receive their responses cleanly.
    transport
        .send_response(resp_msg(177, live_req.attributes(), b"live-ok"))
        .unwrap();
    transport
        .send_response(resp_msg(178, live_req2.attributes(), b"live2-ok"))
        .unwrap();
    assert_eq!(
        live_waiter.recv().unwrap().try_payload().unwrap(),
        Some(&b"live-ok"[..])
    );
    assert_eq!(
        live_waiter2.recv().unwrap().try_payload().unwrap(),
        Some(&b"live2-ok"[..])
    );
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
}

#[test]
fn clock_unavailable_and_rollback_refuse_fail_closed_and_ttl_overflow_rejected() {
    let clock = ManualClock::at(100);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let topic = uri("/12/1/1/8001");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/12/1/1/0");
    let service = uri("/13/1/1/1");
    let (_pub_g, pub_rx) = transport.register_listener(&topic, None).unwrap();
    let (_svc_g, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    // Prime `last_tick_ms = Some(100)` with a valid request.
    let mut waiter = transport
        .send_request(req_msg(80, &caller, &service, 500, b"ping"))
        .unwrap();
    let req = svc_rx.try_recv().unwrap().expect("queued");

    // 1. Clock returns None -> all time-dependent operations fail closed without mutating state.
    clock.set(None);
    assert_eq!(
        transport.pending_rpc_count(),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(
        transport.sweep_expired(),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(
        transport.publish(pub_msg(81, &topic, b"x")),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(
        transport
            .send_request(req_msg(82, &caller, &service, 500, b"y"))
            .unwrap_err(),
        TransportError::ClockUnavailable
    );
    assert_eq!(
        transport.send_response(resp_msg(83, req.attributes(), b"z")),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(pub_rx.try_recv(), Err(TransportError::ClockUnavailable));
    assert_eq!(
        pub_rx.recv_timeout(Duration::ZERO),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(waiter.try_recv(), Err(TransportError::ClockUnavailable));
    assert_eq!(
        waiter.recv_timeout(Duration::ZERO),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(
        UStatus::from(TransportError::ClockUnavailable).canonical_code(),
        Some(UCode::Unavailable)
    );
    assert!(
        TransportError::ClockUnavailable
            .to_string()
            .contains("clock")
    );

    // 2. Clock regression (`99 < 100`) also fails closed and preserves `last_tick_ms = 100`.
    clock.set(Some(99));
    assert_eq!(
        transport.pending_rpc_count(),
        Err(TransportError::ClockUnavailable)
    );
    assert_eq!(waiter.try_recv(), Err(TransportError::ClockUnavailable));

    // 3. Recovery to `>= 100` succeeds and waiter was preserved intact.
    clock.set(Some(100));
    assert_eq!(transport.pending_rpc_count().unwrap(), 1);
    transport
        .send_response(resp_msg(84, req.attributes(), b"pong"))
        .unwrap();
    assert_eq!(
        waiter.recv().unwrap().try_payload().unwrap(),
        Some(&b"pong"[..])
    );

    // 4. TTL arithmetic overflow near `u64::MAX` is rejected cleanly.
    clock.set(Some(u64::MAX.saturating_sub(10)));
    assert_eq!(
        transport.publish(pub_msg_ttl(85, &topic, 11, b"overflow")),
        Err(TransportError::InvalidMessage("TTL overflow"))
    );
    assert_eq!(
        transport
            .send_request(req_msg(86, &caller, &service, 11, b"overflow"))
            .unwrap_err(),
        TransportError::InvalidMessage("TTL overflow")
    );
    // Exact `u64::MAX` boundary (`(u64::MAX - 10) + 10 == u64::MAX`) succeeds.
    assert_eq!(
        transport
            .publish(pub_msg_ttl(87, &topic, 10, b"exact-max"))
            .unwrap(),
        1
    );
    assert_eq!(pub_rx.try_recv().unwrap().expect("fresh").id(), id(87));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "deterministic parked-condvar test spawns receiver threads and waits on parked count"
)]
fn parked_condvar_receivers_wake_deterministically_on_drop_and_revoke() {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let (g_drop, rx_drop) = transport
        .register_listener(&uri("/11/1/1/8001"), None)
        .unwrap();
    let (g_revoke, rx_revoke) = transport
        .register_listener(&uri("/11/1/1/8002"), None)
        .unwrap();
    let started = Barrier::new(3);

    thread::scope(|scope| {
        let h_drop = scope.spawn(|| {
            started.wait();
            rx_drop.recv()
        });
        let h_revoke = scope.spawn(|| {
            started.wait();
            rx_revoke.recv_timeout(Duration::MAX)
        });

        started.wait();
        // Wait deterministically until both threads are parked inside `listener_cv.wait*`.
        loop {
            let parked = transport.shared.lock_state().unwrap().parked_receivers;
            if parked == 2 {
                break;
            }
            thread::yield_now();
        }

        drop(g_drop);
        g_revoke.revoke().unwrap();

        assert_eq!(h_drop.join().unwrap(), Err(TransportError::ListenerClosed));
        assert_eq!(
            h_revoke.join().unwrap(),
            Err(TransportError::ListenerClosed)
        );
    });
    assert_eq!(transport.shared.lock_state().unwrap().parked_receivers, 0);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "deterministic parked-condvar clock-advance test spawns blocked threads and synchronizes on parked counters"
)]
fn parked_receivers_and_rpc_waiters_timeout_and_expire_deterministically_on_clock_advance() {
    let clock = ManualClock::at(10_000);
    let transport = InMemoryTransport::with_clock(
        TransportConfig::default(),
        Arc::clone(&clock) as Arc<dyn MonotonicClock>,
    );
    let topic = uri("/14/1/1/8001");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/14/1/1/0");
    let service = uri("/15/1/1/1");

    let (_pub_guard, pub_rx) = transport.register_listener(&topic, None).unwrap();
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    let mut timeout_waiter = transport
        .send_request(req_msg(90, &caller, &service, 60_000, b"slow"))
        .unwrap();
    let slow_req = svc_rx.try_recv().unwrap().expect("slow req");
    let expire_waiter = transport
        .send_request(req_msg(91, &caller, &service, 20_000, b"expire"))
        .unwrap();
    let _expire_req = svc_rx.try_recv().unwrap().expect("expire req");

    let started = Barrier::new(4);
    thread::scope(|scope| {
        let h_rx = scope.spawn(|| {
            started.wait();
            pub_rx.recv_timeout(Duration::from_secs(30))
        });
        let h_timeout = scope.spawn(|| {
            started.wait();
            let res = timeout_waiter.recv_timeout(Duration::from_secs(30));
            (res, timeout_waiter)
        });
        let h_expire = scope.spawn(|| {
            started.wait();
            expire_waiter.recv()
        });

        started.wait();
        // Wait deterministically until all 3 threads have computed deadlines and parked.
        loop {
            let state = transport.shared.lock_state().unwrap();
            if state.parked_receivers == 1 && state.parked_waiters == 2 {
                break;
            }
            drop(state);
            thread::yield_now();
        }

        // Advance to exact t + 20_000: inclusive boundary tie stays live.
        clock.advance(20_000);
        assert_eq!(transport.pending_rpc_count().unwrap(), 2);

        // Advance to t + 20_001: expire_waiter (TTL 20s) expires; 30s timeouts stay parked.
        clock.advance(1);
        let _ = transport.sweep_expired().unwrap();
        assert_eq!(h_expire.join().unwrap(), Err(TransportError::Expired));
        assert_eq!(transport.pending_rpc_count().unwrap(), 1);

        // Advance to t + 29_999: 1 ms before 30s timeout; still parked.
        clock.advance(9_998);
        assert_eq!(transport.pending_rpc_count().unwrap(), 1);

        // Advance 1 ms to exact t + 30_000: both 30s recv_timeout calls wake with Timeout.
        clock.advance(1);
        let _ = transport.sweep_expired().unwrap();
        assert_eq!(h_rx.join().unwrap(), Err(TransportError::Timeout));
        let (timeout_res, alive_waiter) = h_timeout.join().unwrap();
        assert_eq!(timeout_res, Err(TransportError::Timeout));

        // Waiter that timed out before its 60s TTL is still alive and can receive its response.
        assert_eq!(transport.pending_rpc_count().unwrap(), 1);
        transport
            .send_response(resp_msg(92, slow_req.attributes(), b"late-but-within-ttl"))
            .unwrap();
        assert_eq!(
            alive_waiter.recv().unwrap().try_payload().unwrap(),
            Some(&b"late-but-within-ttl"[..])
        );
    });
    assert_eq!(transport.shared.lock_state().unwrap().parked_receivers, 0);
    assert_eq!(transport.shared.lock_state().unwrap().parked_waiters, 0);
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
}
