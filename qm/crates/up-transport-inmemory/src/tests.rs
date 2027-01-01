// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::sync::Barrier;
use std::thread;

const RAW: EncodingId = EncodingId(1);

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
    let transport = InMemoryTransport::new(TransportConfig::default());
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
        let _guard = shared_clone.state.lock().unwrap();
        panic!("intentional poison for refusal test");
    });
    assert!(join.join().is_err());

    assert_eq!(transport.listener_count(), Err(TransportError::Poisoned));
    assert_eq!(transport.pending_rpc_count(), Err(TransportError::Poisoned));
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
    let transport = InMemoryTransport::new(TransportConfig::default());
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_guard, rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    let mut waiter = transport
        .send_request(req_msg(42, &caller, &service, 1_000, b"req"))
        .unwrap();
    let req = rx.try_recv().unwrap().expect("request queued");
    transport
        .send_response(resp_msg(43, req.attributes(), b"resp"))
        .unwrap();

    // Response is queued in the waiter slot, but checking at `now == deadline` MUST refuse dequeue.
    let at_deadline = waiter.deadline;
    assert_eq!(
        waiter.try_recv_at(at_deadline),
        Err(TransportError::Expired)
    );
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);
    assert_eq!(waiter.try_recv(), Err(TransportError::AlreadyCompleted));
}

#[test]
fn saturating_deadline_handles_zero_normal_and_overflow() {
    let now = monotonic_now();
    assert_eq!(saturating_deadline(now, Duration::ZERO), now);
    assert_eq!(
        saturating_deadline(now, Duration::from_secs(5)),
        now.checked_add(Duration::from_secs(5))
            .expect("5s fits Instant")
    );
    let saturated = saturating_deadline(now, Duration::MAX);
    assert!(
        saturated > now,
        "overflowing Duration::MAX must saturate to a finite future Instant"
    );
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
    let transport = InMemoryTransport::new(TransportConfig::default());
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_guard, rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    // First waiter uses request_id = 77 and expires before being polled or dropped.
    let mut stale_waiter = transport
        .send_request(req_msg(77, &caller, &service, 1_000, b"stale"))
        .unwrap();
    let _stale_req = rx.try_recv().unwrap().expect("stale request queued");

    // Force-expire the first waiter slot deterministically without sleeping.
    {
        let mut state = transport.shared.lock_state().unwrap();
        let past = monotonic_now()
            .checked_sub(Duration::from_millis(1))
            .unwrap_or_else(monotonic_now);
        state.waiters[0].deadline = past;
        stale_waiter.deadline = past;
    }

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
    let unpolled_stale = {
        let mut w = transport
            .send_request(req_msg(78, &caller, &service, 1_000, b"stale2"))
            .unwrap();
        let _ = rx.try_recv().unwrap();
        let mut state = transport.shared.lock_state().unwrap();
        let past = monotonic_now()
            .checked_sub(Duration::from_millis(1))
            .unwrap_or_else(monotonic_now);
        if let Some(slot) = state
            .waiters
            .iter_mut()
            .find(|s| s.waiter_id == w.waiter_id)
        {
            slot.deadline = past;
        }
        w.deadline = past;
        w
    };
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
