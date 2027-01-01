// SPDX-License-Identifier: Apache-2.0

use super::*;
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
