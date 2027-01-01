// SPDX-License-Identifier: Apache-2.0
//! Isolated counting `GlobalAlloc` peak live heap budget tests for the `#![forbid(unsafe_code)]`
//! cross-crate walking skeleton, covering both the minimal baseline (`<= 4,096 B`) and realistic
//! multi-payload (`64 B`..`1,024 B`) authenticated multi-listener workloads.

#![allow(
    unsafe_code,
    reason = "isolated integration test binary installs a counting GlobalAlloc delegating to System"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};

use up_rust_diag_walking_skeleton::{run_multi_payload_workload, run_walking_skeleton};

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
}

// SAFETY: Delegates directly to `std::alloc::System` and records byte deltas atomically.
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

#[test]
fn walking_skeleton_baseline_and_realistic_multi_payload_heap_bounds() -> Result<(), Box<dyn Error>>
{
    const BASELINE_BUDGET_BYTES: usize = 4_096;

    // 1. Minimal baseline walking skeleton (including UTransport trait round-trip) <= 4,096 B.
    ALLOC.reset_and_arm();
    let report = run_walking_skeleton()?;
    let (peak_bytes, end_live_bytes, alloc_calls) = ALLOC.disarm();

    println!(
        "WALKING_SKELETON_HEAP peak_bytes={peak_bytes} end_live_bytes={end_live_bytes} \
         alloc_calls={alloc_calls}"
    );

    assert_eq!(report.tx_base_addr, report.rx_base_addr);
    assert!(report.slot_wiped_on_drop);
    assert_eq!(report.publish_deliveries, 1);
    assert!(report.rpc_round_trip_ok);
    assert!(report.utransport_trait_round_trip_ok);
    assert!(report.raii_drop_closed_listener);
    assert!(report.secrets_zeroized);
    assert!(report.early_error_zeroized);
    assert!(
        peak_bytes <= BASELINE_BUDGET_BYTES,
        "walking skeleton peak live heap {peak_bytes} B exceeded {BASELINE_BUDGET_BYTES} B"
    );
    assert_eq!(
        end_live_bytes, 0,
        "walking skeleton leaked {end_live_bytes} B live heap at teardown"
    );

    // 2. Realistic multi-payload, multi-listener, authenticated + UTransport + overlapping-RPC
    //    workloads (64 B, 256 B, 512 B, 1,024 B default max).
    let tiers: [(usize, usize); 4] = [(64, 16_384), (256, 20_480), (512, 24_576), (1_024, 32_768)];

    for (payload_len, ceiling_bytes) in tiers {
        ALLOC.reset_and_arm();
        let multi = run_multi_payload_workload(payload_len)?;
        let (tier_peak, tier_end_live, tier_calls) = ALLOC.disarm();

        println!(
            "WALKING_SKELETON_MULTI_PAYLOAD payload={payload_len} peak_bytes={tier_peak} \
             ceiling={ceiling_bytes} end_live_bytes={tier_end_live} alloc_calls={tier_calls}"
        );

        assert_eq!(multi.payload_len, payload_len);
        assert_eq!(multi.verified_publishes, 4);
        assert!(multi.zero_copy_and_wiped);
        assert!(multi.rpc_verified);
        assert!(multi.utransport_verified);
        assert!(
            tier_peak <= ceiling_bytes,
            "multi-payload ({payload_len} B) peak {tier_peak} B exceeded ceiling {ceiling_bytes} B"
        );
        assert_eq!(
            tier_end_live, 0,
            "multi-payload ({payload_len} B) leaked {tier_end_live} B at teardown"
        );
    }

    Ok(())
}
