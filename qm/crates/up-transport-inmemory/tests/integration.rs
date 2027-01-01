// SPDX-License-Identifier: Apache-2.0
//! Integration tests for `up-transport-inmemory`.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests spawn threads and sleep to verify blocking wakeups and TTL expiry"
)]
#![allow(
    clippy::expect_used,
    reason = "test fixture helpers panic immediately on invalid test literals"
)]

use std::thread;
use std::time::{Duration, Instant};

use up_transport_inmemory::{
    EncodingId, InMemoryTransport, LocalAuthority, TransportConfig, TransportError, UAttributes,
    UCode, UMessage, UStatus, UUID, UUri,
};

const RAW: EncodingId = EncodingId(1);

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

    let h_drop = thread::spawn(move || rx_drop.recv());
    let h_revoke = thread::spawn(move || rx_revoke.recv_timeout(Duration::from_secs(10)));

    thread::sleep(Duration::from_millis(15));
    let start = Instant::now();
    drop(g_drop);
    g_revoke.revoke().unwrap();

    assert_eq!(h_drop.join().unwrap(), Err(TransportError::ListenerClosed));
    assert_eq!(
        h_revoke.join().unwrap(),
        Err(TransportError::ListenerClosed)
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "parked receivers did not wake promptly"
    );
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
    let transport = InMemoryTransport::new(TransportConfig::default());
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
fn rpc_ttl_freshness_rejects_expired_queued_response_before_dequeue() {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/1/1/1/0");
    let service = uri("/2/1/1/1");
    let (_svc_guard, svc_rx) = transport
        .register_listener(&any_caller, Some(&service))
        .unwrap();

    let mut waiter = transport
        .send_request(req_msg(200, &caller, &service, 20, b"hello"))
        .unwrap();

    let req = svc_rx.recv().unwrap();
    transport
        .send_response(resp_msg(201, req.attributes(), b"world"))
        .unwrap();

    // Wait past request TTL even though the response was already delivered to the waiter slot.
    thread::sleep(Duration::from_millis(35));
    assert_eq!(waiter.try_recv(), Err(TransportError::Expired));
    assert_eq!(transport.pending_rpc_count().unwrap(), 0);

    // Response with shorter own TTL than the request is also rejected before dequeue once stale.
    let mut waiter2 = transport
        .send_request(req_msg(202, &caller, &service, 2_000, b"hello2"))
        .unwrap();
    let req2 = svc_rx.recv().unwrap();
    let short_resp_attrs = UAttributes::response(id(203), req2.attributes())
        .unwrap()
        .with_ttl(15)
        .with_encoding(RAW);
    let short_resp = UMessage::from_parts(short_resp_attrs, Some(b"short-lived".to_vec())).unwrap();
    transport.send_response(short_resp).unwrap();
    thread::sleep(Duration::from_millis(25));
    assert_eq!(waiter2.try_recv(), Err(TransportError::Expired));
}

#[test]
fn listener_queue_discards_expired_messages_before_dequeue() {
    let transport = InMemoryTransport::new(TransportConfig::default());
    let topic = uri("/1/3/1/8001");
    let (_guard, rx) = transport.register_listener(&topic, None).unwrap();

    transport
        .publish(publish_msg_ttl(300, &topic, 15, b"stale"))
        .unwrap();
    transport
        .publish(publish_msg(301, &topic, b"fresh"))
        .unwrap();

    thread::sleep(Duration::from_millis(30));
    let next = rx.try_recv().unwrap().expect("fresh message survives");
    assert_eq!(next.id(), id(301));
    assert_eq!(payload_bytes(&next), b"fresh");
}

#[test]
fn payload_bound_and_concurrent_blocking_call() {
    let transport = InMemoryTransport::new(TransportConfig {
        max_payload_bytes: 32,
        ..TransportConfig::default()
    });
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
    let transport = InMemoryTransport::new(TransportConfig {
        max_pending_rpcs: 1,
        ..TransportConfig::default()
    });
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

    // Shorter recv_timeout returns Timeout while keeping the waiter alive.
    assert_eq!(
        w1.recv_timeout(Duration::from_millis(5)),
        Err(TransportError::Timeout)
    );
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

    // Late response sent after request TTL expires is rejected with Expired.
    let w3 = transport
        .send_request(req_msg(504, &caller, &service, 15, b"r3"))
        .unwrap();
    let req3 = svc_rx.recv().unwrap();
    thread::sleep(Duration::from_millis(25));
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
