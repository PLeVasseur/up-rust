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

use up_transport_inmemory::{
    EncodingId, InMemoryTransport, TransportConfig, TransportError, UAttributes, UMessage, UUID,
    UUri,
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
            let prev = self
                .live_bytes
                .fetch_add(layout.size() as isize, Ordering::SeqCst);
            let now = (prev + layout.size() as isize).max(0) as usize;
            self.peak_bytes.fetch_max(now, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() && self.tracking.load(Ordering::SeqCst) {
            self.alloc_calls.fetch_add(1, Ordering::SeqCst);
            let prev = self
                .live_bytes
                .fetch_add(layout.size() as isize, Ordering::SeqCst);
            let now = (prev + layout.size() as isize).max(0) as usize;
            self.peak_bytes.fetch_max(now, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if self.tracking.load(Ordering::SeqCst) {
            self.live_bytes
                .fetch_sub(layout.size() as isize, Ordering::SeqCst);
        }
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() && self.tracking.load(Ordering::SeqCst) {
            self.alloc_calls.fetch_add(1, Ordering::SeqCst);
            // Conservative peak: count new buffer before releasing old buffer.
            let prev = self
                .live_bytes
                .fetch_add(new_size as isize, Ordering::SeqCst);
            let high = (prev + new_size as isize).max(0) as usize;
            self.peak_bytes.fetch_max(high, Ordering::SeqCst);
            self.live_bytes
                .fetch_sub(layout.size() as isize, Ordering::SeqCst);
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc::new();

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

/// Verifies on-demand allocation stays `<= 4,096 B` live heap on the standard
/// startup + duplicate + 2-publish + RPC workload, with zero alloc on duplicate or
/// capacity rejection and `0 B` live heap after teardown.
#[test]
fn standard_workload_stays_within_4096b_live_heap_budget() {
    const HEAP_BUDGET_BYTES: usize = 4_096;

    let topic = uri("/1/1/1/8001");
    let named_dup_topic = uri("//ecu.local/5/1/1/8005");
    let any_caller = uri("//*/FFFF/FFFF/FF/0");
    let caller = uri("/2/1/1/0");
    let service = uri("/3/1/1/1");
    let payload_pub_1 = [0xA1u8; 64];
    let payload_pub_2 = [0xB2u8; 64];
    let payload_req = [0xC3u8; 64];
    let payload_resp = [0xD4u8; 64];

    // Standard workload (sequential single-thread, pure transport + message heap).
    ALLOC.reset_and_arm();
    let (startup_live, dup_alloc_delta, dup_live_delta);
    {
        let transport = InMemoryTransport::new(TransportConfig::default());
        startup_live = ALLOC.live();

        // Register publish listeners + duplicate rejection before alloc.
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

        // 2 publishes buffered simultaneously, then consumed.
        assert_eq!(
            transport
                .publish(publish_msg(1, &topic, &payload_pub_1))
                .unwrap(),
            1
        );
        assert_eq!(
            transport
                .publish(publish_msg(2, &topic, &payload_pub_2))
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

        // RPC request/response round-trip.
        let (rpc_guard, rpc_rx) = transport
            .register_listener(&any_caller, Some(&service))
            .unwrap();
        let waiter = transport
            .send_request(req_msg(3, &caller, &service, 2_000, &payload_req))
            .unwrap();
        let req = rpc_rx.recv().unwrap();
        assert_eq!(req.try_payload().unwrap(), Some(payload_req.as_slice()));
        let resp_to_send = resp_msg(4, req.attributes(), &payload_resp);
        drop(req);
        transport.send_response(resp_to_send).unwrap();
        let resp = waiter.recv().unwrap();
        assert_eq!(resp.try_payload().unwrap(), Some(payload_resp.as_slice()));
        drop(resp);

        pub_guard.revoke().unwrap();
        rpc_guard.revoke().unwrap();
    }
    let (peak_standard, end_standard, calls_standard) = ALLOC.disarm();

    // Overlapping peak workload: keep both publishes queued while RPC is in-flight.
    ALLOC.reset_and_arm();
    {
        let transport = InMemoryTransport::new(TransportConfig::default());
        let (pub_guard, pub_rx) = transport.register_listener(&topic, None).unwrap();
        assert_eq!(
            transport.register_listener(&topic, None).unwrap_err(),
            TransportError::DuplicateListener
        );
        transport
            .publish(publish_msg(10, &topic, &payload_pub_1))
            .unwrap();
        transport
            .publish(publish_msg(11, &topic, &payload_pub_2))
            .unwrap();

        let (rpc_guard, rpc_rx) = transport
            .register_listener(&any_caller, Some(&service))
            .unwrap();
        let waiter = transport
            .send_request(req_msg(12, &caller, &service, 2_000, &payload_req))
            .unwrap();
        let req = rpc_rx.recv().unwrap();
        let resp_to_send = resp_msg(13, req.attributes(), &payload_resp);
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

    // Verify capacity overflow rejection also performs zero allocations.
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
}
