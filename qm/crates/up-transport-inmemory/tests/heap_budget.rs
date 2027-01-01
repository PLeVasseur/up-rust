// SPDX-License-Identifier: Apache-2.0
//! Isolated counting `GlobalAlloc` peak live heap budget verification for `up-transport-inmemory`.

#![allow(
    unsafe_code,
    reason = "isolated integration test binary installs a counting GlobalAlloc delegating to System"
)]
#![allow(
    clippy::arithmetic_side_effects,
    reason = "test byte-delta accounting operates on bounded test allocations"
)]
#![allow(
    clippy::expect_used,
    reason = "test fixture helpers panic immediately on invalid test literals"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};

use up_rust::AuthToken;
use up_rust::platform::SystemWallClock;
use up_transport_inmemory::{
    EncodingId, InMemoryTransport, TransportConfig, TransportError, UAttributes, UMessage, UUID,
    UUri, WallClock,
};

struct CountingAlloc {
    tracking: AtomicBool,
    live_bytes: AtomicIsize,
    peak_bytes: AtomicUsize,
    alloc_calls: AtomicUsize,
}

impl CountingAlloc {
    const fn new() -> Self {
        Self {
            tracking: AtomicBool::new(false),
            live_bytes: AtomicIsize::new(0),
            peak_bytes: AtomicUsize::new(0),
            alloc_calls: AtomicUsize::new(0),
        }
    }

    fn reset_and_arm(&self) {
        self.tracking.store(false, Ordering::SeqCst);
        self.live_bytes.store(0, Ordering::SeqCst);
        self.peak_bytes.store(0, Ordering::SeqCst);
        self.alloc_calls.store(0, Ordering::SeqCst);
        self.tracking.store(true, Ordering::SeqCst);
    }

    fn disarm(&self) -> (usize, isize, usize) {
        self.tracking.store(false, Ordering::SeqCst);
        (
            self.peak_bytes.load(Ordering::SeqCst),
            self.live_bytes.load(Ordering::SeqCst),
            self.alloc_calls.load(Ordering::SeqCst),
        )
    }

    fn live(&self) -> isize {
        self.live_bytes.load(Ordering::SeqCst)
    }

    fn calls(&self) -> usize {
        self.alloc_calls.load(Ordering::SeqCst)
    }
}

// SAFETY: Delegates directly to `std::alloc::System` and records byte counters atomically.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() && self.tracking.load(Ordering::SeqCst) {
            self.alloc_calls.fetch_add(1, Ordering::SeqCst);
            let size = isize::try_from(layout.size()).unwrap_or(isize::MAX);
            let prev = self.live_bytes.fetch_add(size, Ordering::SeqCst);
            let now = usize::try_from(prev.saturating_add(size).max(0)).unwrap_or(usize::MAX);
            self.peak_bytes.fetch_max(now, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() && self.tracking.load(Ordering::SeqCst) {
            self.alloc_calls.fetch_add(1, Ordering::SeqCst);
            let size = isize::try_from(layout.size()).unwrap_or(isize::MAX);
            let prev = self.live_bytes.fetch_add(size, Ordering::SeqCst);
            let now = usize::try_from(prev.saturating_add(size).max(0)).unwrap_or(usize::MAX);
            self.peak_bytes.fetch_max(now, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if self.tracking.load(Ordering::SeqCst) {
            let size = isize::try_from(layout.size()).unwrap_or(isize::MAX);
            self.live_bytes.fetch_sub(size, Ordering::SeqCst);
        }
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() && self.tracking.load(Ordering::SeqCst) {
            self.alloc_calls.fetch_add(1, Ordering::SeqCst);
            let new_i = isize::try_from(new_size).unwrap_or(isize::MAX);
            let old_i = isize::try_from(layout.size()).unwrap_or(isize::MAX);
            // Conservative peak: count new buffer before releasing old buffer.
            let prev = self.live_bytes.fetch_add(new_i, Ordering::SeqCst);
            let high = usize::try_from(prev.saturating_add(new_i).max(0)).unwrap_or(usize::MAX);
            self.peak_bytes.fetch_max(high, Ordering::SeqCst);
            self.live_bytes.fetch_sub(old_i, Ordering::SeqCst);
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc::new();

const RAW: EncodingId = EncodingId(1);

fn id_at(wall_ms: u64, n: u64) -> UUID {
    UUID::from_words((wall_ms << 16) | 0x7000, 0x8000_0000_0000_0000 | n)
}

fn uri(text: &str) -> UUri {
    text.parse().expect("valid UUri")
}

fn publish_msg(wall_ms: u64, n: u64, topic: &UUri, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::publish(id_at(wall_ms, n), topic.clone())
        .expect("valid publish")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid publish msg")
}

fn req_msg(
    wall_ms: u64,
    n: u64,
    caller: &UUri,
    service: &UUri,
    ttl_ms: u32,
    payload: &[u8],
) -> UMessage {
    let attrs = UAttributes::request(id_at(wall_ms, n), caller.clone(), service.clone(), ttl_ms)
        .expect("valid request")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid req msg")
}

fn resp_msg(wall_ms: u64, n: u64, req: &UAttributes, payload: &[u8]) -> UMessage {
    let attrs = UAttributes::response(id_at(wall_ms, n), req)
        .expect("valid response")
        .with_encoding(RAW);
    UMessage::from_parts(attrs, Some(payload.to_vec())).expect("valid resp msg")
}

/// Verifies on-demand allocation stays `<= 4,096 B` live heap on the minimal baseline
/// startup + duplicate + 2-publish + RPC workload, with zero alloc on duplicate or
/// capacity rejection and `0 B` live heap after teardown.
#[test]
fn standard_workload_stays_within_4096b_live_heap_budget() {
    const HEAP_BUDGET_BYTES: usize = 4_096;

    let base_wall_ms = SystemWallClock
        .now_ms()
        .expect("host wall clock sample available");
    let topic = uri("/1/1/1/8001");
    let named_dup_topic = uri("//ecu.local/5/1/1/8005");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/2/1/1/0");
    let service = uri("/3/1/1/1");
    let payload_pub_1 = [0xA1u8; 64];
    let payload_pub_2 = [0xB2u8; 64];
    let payload_req = [0xC3u8; 64];
    let payload_resp = [0xD4u8; 64];

    ALLOC.reset_and_arm();
    let (startup_live, dup_alloc_delta, dup_live_delta);
    {
        let transport = InMemoryTransport::new(TransportConfig::default());
        startup_live = ALLOC.live();

        let (pub_guard, pub_rx) = transport.register_listener(&topic, None).unwrap();
        let (named_guard, _named_rx) = transport.register_listener(&named_dup_topic, None).unwrap();

        let calls_before_dup = ALLOC.calls();
        let live_before_dup = ALLOC.live();
        assert_eq!(
            transport.register_listener(&topic, None).unwrap_err(),
            TransportError::DuplicateListener
        );
        assert_eq!(
            transport
                .register_listener(&named_dup_topic, None)
                .unwrap_err(),
            TransportError::DuplicateListener
        );
        dup_alloc_delta = ALLOC.calls() - calls_before_dup;
        dup_live_delta = ALLOC.live() - live_before_dup;
        named_guard.revoke().unwrap();

        assert_eq!(
            transport
                .publish(publish_msg(base_wall_ms, 1, &topic, &payload_pub_1))
                .unwrap(),
            1
        );
        assert_eq!(
            transport
                .publish(publish_msg(base_wall_ms, 2, &topic, &payload_pub_2))
                .unwrap(),
            1
        );
        assert_eq!(
            pub_rx.recv().unwrap().try_payload().unwrap(),
            Some(payload_pub_1.as_slice())
        );
        assert_eq!(
            pub_rx.recv().unwrap().try_payload().unwrap(),
            Some(payload_pub_2.as_slice())
        );

        let (rpc_guard, rpc_rx) = transport
            .register_listener(&any_caller, Some(&service))
            .unwrap();
        let waiter = transport
            .send_request(req_msg(
                base_wall_ms,
                3,
                &caller,
                &service,
                60_000,
                &payload_req,
            ))
            .unwrap();
        let req = rpc_rx.recv().unwrap();
        assert_eq!(req.try_payload().unwrap(), Some(payload_req.as_slice()));
        let resp_to_send = resp_msg(base_wall_ms, 4, req.attributes(), &payload_resp);
        drop(req);
        transport.send_response(resp_to_send).unwrap();
        let resp = waiter.recv().unwrap();
        assert_eq!(resp.try_payload().unwrap(), Some(payload_resp.as_slice()));
        drop(resp);

        pub_guard.revoke().unwrap();
        rpc_guard.revoke().unwrap();
    }
    let (peak_standard, end_standard, calls_standard) = ALLOC.disarm();

    ALLOC.reset_and_arm();
    {
        let transport = InMemoryTransport::new(TransportConfig::default());
        let (pub_guard, pub_rx) = transport.register_listener(&topic, None).unwrap();
        assert_eq!(
            transport.register_listener(&topic, None).unwrap_err(),
            TransportError::DuplicateListener
        );
        transport
            .publish(publish_msg(base_wall_ms, 10, &topic, &payload_pub_1))
            .unwrap();
        transport
            .publish(publish_msg(base_wall_ms, 11, &topic, &payload_pub_2))
            .unwrap();

        let (rpc_guard, rpc_rx) = transport
            .register_listener(&any_caller, Some(&service))
            .unwrap();
        let waiter = transport
            .send_request(req_msg(
                base_wall_ms,
                12,
                &caller,
                &service,
                60_000,
                &payload_req,
            ))
            .unwrap();
        let req = rpc_rx.recv().unwrap();
        let resp_to_send = resp_msg(base_wall_ms, 13, req.attributes(), &payload_resp);
        drop(req);
        transport.send_response(resp_to_send).unwrap();
        assert_eq!(
            waiter.recv().unwrap().try_payload().unwrap(),
            Some(payload_resp.as_slice())
        );
        assert_eq!(
            pub_rx.recv().unwrap().try_payload().unwrap(),
            Some(payload_pub_1.as_slice())
        );
        assert_eq!(
            pub_rx.recv().unwrap().try_payload().unwrap(),
            Some(payload_pub_2.as_slice())
        );

        pub_guard.revoke().unwrap();
        rpc_guard.revoke().unwrap();
    }
    let (peak_overlap, end_overlap, calls_overlap) = ALLOC.disarm();

    ALLOC.reset_and_arm();
    let cap_reject_allocs;
    {
        let transport = InMemoryTransport::new(TransportConfig {
            max_listeners: 1,
            ..TransportConfig::default()
        });
        let (_g, _r) = transport.register_listener(&topic, None).unwrap();
        let before = ALLOC.calls();
        assert_eq!(
            transport
                .register_listener(&named_dup_topic, None)
                .unwrap_err(),
            TransportError::ListenerCapacityExceeded
        );
        cap_reject_allocs = ALLOC.calls() - before;
    }
    let (_peak_cap, end_cap, _) = ALLOC.disarm();

    println!(
        "HEAP_METRICS startup_live={startup_live} dup_alloc_delta={dup_alloc_delta} \
         dup_live_delta={dup_live_delta} cap_reject_allocs={cap_reject_allocs} \
         peak_standard={peak_standard} end_standard={end_standard} \
         calls_standard={calls_standard} peak_overlap={peak_overlap} end_overlap={end_overlap} \
         calls_overlap={calls_overlap}"
    );

    assert_eq!(dup_alloc_delta, 0, "duplicate rejection must not allocate");
    assert_eq!(dup_live_delta, 0, "duplicate rejection must not grow heap");
    assert_eq!(cap_reject_allocs, 0, "capacity rejection must not allocate");
    assert_eq!(end_cap, 0, "capacity rejection test leaked {end_cap} B");
    assert!(
        peak_standard <= HEAP_BUDGET_BYTES,
        "standard workload peak {peak_standard} B exceeded {HEAP_BUDGET_BYTES} B"
    );
    assert_eq!(end_standard, 0, "standard workload leaked {end_standard} B");
    assert!(
        peak_overlap <= HEAP_BUDGET_BYTES,
        "overlapping workload peak {peak_overlap} B exceeded {HEAP_BUDGET_BYTES} B"
    );
    assert_eq!(
        end_overlap, 0,
        "overlapping workload leaked {end_overlap} B"
    );

    // Realistic multi-payload (64 B, 256 B, 512 B, 1,024 B), multi-listener, authenticated
    // (`AuthToken` + W3C `traceparent`), overlapping-RPC workloads run sequentially in the same
    // GlobalAlloc harness test so no sibling test thread perturbs global allocation accounting.
    verify_realistic_multi_payload_workloads(base_wall_ms)
        .expect("realistic multi-payload workloads pass");
}

fn verify_realistic_multi_payload_workloads(
    base_wall_ms: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/2/1/1/0");
    let service = uri("/3/1/1/1");
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let token_bytes = [b'T'; 128];

    // (payload_bytes, max_expected_peak_bytes) for 4 listeners + 4 queued publishes + overlapping
    // authenticated RPC request/response held concurrently.
    let tiers: [(usize, usize); 4] = [(64, 16_384), (256, 20_480), (512, 24_576), (1_024, 32_768)];

    for (payload_len, ceiling_bytes) in tiers {
        let payload = vec![0x5Au8; payload_len];
        let topics: [UUri; 3] = [uri("/1/1/1/8001"), uri("/1/1/1/8002"), uri("/1/1/1/8003")];
        let [t0, t1, t2] = &topics;

        ALLOC.reset_and_arm();
        {
            let transport = InMemoryTransport::new(TransportConfig::default());
            let (g1, rx1) = transport.register_listener(t0, None)?;
            let (g2, rx2) = transport.register_listener(t1, None)?;
            let (g3, rx3) = transport.register_listener(t2, None)?;
            let (rpc_guard, rpc_rx) = transport.register_listener(&any_caller, Some(&service))?;

            for i in 0..4u64 {
                let idx = usize::try_from(i % 3).unwrap_or(0);
                let target = topics.get(idx).ok_or("topic index in bounds")?;
                let attrs = UAttributes::publish(id_at(base_wall_ms, 1_000 + i), target.clone())?
                    .with_traceparent(traceparent)?
                    .with_encoding(RAW);
                transport.publish(UMessage::from_parts(attrs, Some(payload.clone()))?)?;
            }

            let tok = AuthToken::try_new(&token_bytes)?;
            let req_attrs = UAttributes::request(
                id_at(base_wall_ms, 2_000),
                caller.clone(),
                service.clone(),
                60_000,
            )?
            .with_token(tok)
            .with_traceparent(traceparent)?
            .with_encoding(RAW);
            let waiter =
                transport.send_request(UMessage::from_parts(req_attrs, Some(payload.clone()))?)?;

            // Hold `req` alive while constructing and sending the response (no premature drop).
            let req = rpc_rx.recv()?;
            assert_eq!(req.try_payload()?, Some(payload.as_slice()));
            let resp_attrs = UAttributes::response(id_at(base_wall_ms, 2_001), req.attributes())?
                .with_traceparent(traceparent)?
                .with_encoding(RAW);
            let resp_msg = UMessage::from_parts(resp_attrs, Some(payload.clone()))?;
            transport.send_response(resp_msg)?;
            let resp = waiter.recv()?;
            assert_eq!(resp.try_payload()?, Some(payload.as_slice()));
            drop(resp);
            drop(req);

            for rx in [&rx1, &rx2, &rx3] {
                while let Some(msg) = rx.try_recv()? {
                    assert_eq!(msg.try_payload()?, Some(payload.as_slice()));
                }
            }
            g1.revoke()?;
            g2.revoke()?;
            g3.revoke()?;
            rpc_guard.revoke()?;
        }
        let (peak, end_live, calls) = ALLOC.disarm();
        println!(
            "REALISTIC_HEAP payload={payload_len} peak={peak} ceiling={ceiling_bytes} \
             end_live={end_live} calls={calls}"
        );
        assert!(
            peak <= ceiling_bytes,
            "payload={payload_len} B peak {peak} B exceeded ceiling {ceiling_bytes} B"
        );
        assert_eq!(
            end_live, 0,
            "payload={payload_len} B workload leaked {end_live} B"
        );
    }
    Ok(())
}
