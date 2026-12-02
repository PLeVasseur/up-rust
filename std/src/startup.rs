/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! Automatic, heap-backed startup memory for applications using `std`.
//!
//! The source supplies another region when the SDK needs one during setup.
//! Applications need not guess an arena byte count. Core enforces the existing
//! initialization/runtime boundary; this source does not bypass sealing.

use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};

pub use up_rust_core::memory::{
    FixedVec, FixedVecIter, MemoryAccounting, MemoryObserver, MemoryReport, Refused, RegionSource,
    RetainedUnlinked, StartupError, StartupMemory, StartupRegion,
};

/// Minimum region size: small startup placements share one allocation.
const DEFAULT_REGION_BYTES: usize = 256 * 1024;

/// A startup [`RegionSource`] retaining each supplied allocation for process life.
///
/// Allocation failure reported by the global allocator, or capacity overflow,
/// returns `None`. No backing allocation is reclaimed after a region is issued.
///
/// What each figure measures (`req~ssr-memory-computable~3`):
/// - [`StartupMemory::accounting`] counts the regions linked into one memory:
///   logical capacity, bytes used and SDK bookkeeping. Core links a region
///   obtained by a growth that lost a concurrent linking race after the
///   winner, so such a region is usable, counted capacity, not abandoned.
/// - [`StartupMemory::retained_unlinked_bytes`] counts, per memory, the regions
///   returned to a request still in progress when that memory was sealed and
///   not linked before the seal closed it: retained, never linked or placed
///   from, and not in the linked figures.
/// - [`LeakedHeapRegions::retained`] counts, process-wide, every region this
///   source issued and the allocation capacity it retains for each, which can
///   exceed the slice it returned.
/// - Neither measures the global allocator's own metadata or the physical
///   footprint; those belong to the allocator and platform.
#[derive(Clone, Copy, Debug, Default)]
pub struct LeakedHeapRegions;

/// What [`LeakedHeapRegions`] has issued and retains for the life of the
/// process, counted when each region is issued. Atomic counters read without
/// allocation; each field is an independent observation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct RetainedHeap {
    /// Regions issued.
    pub regions: usize,
    /// Total length of the slices issued: what a startup memory can link.
    pub issued_bytes: usize,
    /// Total capacity of the retained allocations backing them; the
    /// allocator's own metadata is not included. Once every issue has finished
    /// counting, this is at least `issued_bytes`. Fields are sampled
    /// independently, so a read concurrent with an issue can see one figure
    /// updated before the other, and the relation need not hold for that read.
    pub retained_bytes: usize,
}

static ISSUED_REGIONS: AtomicUsize = AtomicUsize::new(0);
static ISSUED_BYTES: AtomicUsize = AtomicUsize::new(0);
static RETAINED_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Saturating add on a monotone counter; a lost update under contention
/// retries, it never wraps or panics.
fn count(counter: &AtomicUsize, amount: usize) {
    // Explicit AcqRel/Acquire CAS loop preserves saturating update semantics
    // across MSRV 1.88 and Rust 1.100+ without deprecated fetch_update.
    let mut prev = counter.load(Ordering::Acquire);
    loop {
        let next = prev.saturating_add(amount);
        match counter.compare_exchange_weak(prev, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(actual) => prev = actual,
        }
    }
}

impl LeakedHeapRegions {
    /// Every region issued so far in this process and the capacity retained for it.
    #[must_use]
    pub fn retained(&self) -> RetainedHeap {
        RetainedHeap {
            regions: ISSUED_REGIONS.load(Ordering::Acquire),
            issued_bytes: ISSUED_BYTES.load(Ordering::Acquire),
            retained_bytes: RETAINED_BYTES.load(Ordering::Acquire),
        }
    }
}

/// The declared policy of [`LeakedHeapRegions`] for setup's requests, as this
/// crate's source states it (`req~ssr-heap-declared~3`). A request reserves
/// through the installed global allocator with `Vec::try_reserve_exact`, which
/// returns a refusal rather than calling the allocation-error handler, and
/// never frees: every region is retained for the process. Whether that global
/// allocator itself waits on a lock, or ends the process on exhaustion as
/// `GlobalAlloc`'s contract permits, depends on which allocator the binary
/// installs, so both stay unknown. A disclosure, not evidence.
pub static LEAKED_HEAP_REGIONS_POLICY: up_rust_core::transport::ResourcePolicy = {
    use up_rust_core::transport::{
        Contexts, Failure, ReleaseWaiting, RequestLimits, Resizing, ResourcePolicy, Retention,
    };
    ResourcePolicy::undeclared(
        "up-rust-std LeakedHeapRegions: the installed global allocator, retained",
        "depends on the global allocator the binary installs, which std does not name",
    )
    .with_requests(RequestLimits::layout_only())
    .with_release(ReleaseWaiting::Never)
    .with_failure(Failure::Never)
    .with_contexts(Contexts::SetupOnly)
    .with_retention(Retention::RetainedForever)
    .with_resizing(Resizing::NotSupported)
    .with_record("std/src/startup.rs: LeakedHeapRegions::region")
};

impl RegionSource for LeakedHeapRegions {
    /// # Safety-usable invariant
    /// Success returns one fresh exclusive static mutable slice of exactly
    /// `max(min_len, 256 KiB)` valid `MaybeUninit<u8>` elements in one allocation.
    /// It does not overlap any previously returned live region. Ownership of
    /// that allocation is permanently relinquished; dropping the reference
    /// cannot deallocate or reissue it. Failure returns no storage capability.
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        let len = min_len.max(DEFAULT_REGION_BYTES);
        let mut bytes = Vec::<MaybeUninit<u8>>::new();
        bytes.try_reserve_exact(len).ok()?;
        // Vec's documented guarantees: successful try_reserve_exact gives
        // capacity >= len, and push cannot reallocate with available capacity.
        // Each iteration pushes a valid MaybeUninit value; no caller callback,
        // destructor or unchecked length/initialization operation is involved.
        for _ in 0..len {
            bytes.push(MaybeUninit::uninit());
        }
        let retained = bytes.capacity();
        // Vec::leak consumes the sole owner and does not shrink or reallocate
        // (documented since Rust 1.57; this crate's MSRV is 1.88). The element
        // type has no borrowed data, so the returned borrow may be static.
        let region = bytes.leak();
        count(&ISSUED_REGIONS, 1);
        count(&ISSUED_BYTES, region.len());
        count(&RETAINED_BYTES, retained);
        Some(region)
    }

    fn policy(&'static self) -> Option<&'static up_rust_core::transport::ResourcePolicy> {
        Some(&LEAKED_HEAP_REGIONS_POLICY)
    }
}

/// Process-wide source for automatic startup regions.
pub static LEAKED_HEAP_REGIONS: LeakedHeapRegions = LeakedHeapRegions;

/// Creates growable startup memory without an application-selected byte count.
///
/// Requests are admitted only while the core memory handle admits setup, and
/// none once sealing of the memory has begun; the memory links a region only
/// before a seal of it completes. A request admitted before sealing began can
/// still run, and allocate from the global allocator, after a seal of the
/// memory on another thread has completed, possibly while transports run. Its
/// region is retained for the process and counted by
/// [`LeakedHeapRegions::retained`], and, when the memory did not link it, by
/// [`StartupMemory::retained_unlinked_bytes`].
/// This is the `std` startup-allocation path, not a static-memory safety profile.
///
/// # Errors
/// Returns [`StartupError::MemoryExhausted`] if the first region cannot be
/// supplied. Later placement failures are returned by the requesting setup API.
pub fn heap_startup_memory() -> Result<StartupMemory, StartupError> {
    StartupMemory::from_source(&LEAKED_HEAP_REGIONS, DEFAULT_REGION_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_counts_every_issued_region_and_core_counts_what_it_linked() {
        let before = LEAKED_HEAP_REGIONS.retained();
        let memory = heap_startup_memory().unwrap();
        let after = LEAKED_HEAP_REGIONS.retained();
        // Process-wide counters: other tests may issue regions concurrently.
        assert!(after.regions > before.regions);
        assert!(after.issued_bytes - before.issued_bytes >= DEFAULT_REGION_BYTES);
        assert!(after.retained_bytes - before.retained_bytes >= DEFAULT_REGION_BYTES);
        let accounting = memory.accounting();
        // The first request adds header/chain alignment slack to the minimum.
        assert_eq!(accounting.regions, 1);
        assert!(
            accounting.capacity >= DEFAULT_REGION_BYTES,
            "{accounting:?}"
        );
        assert!(after.issued_bytes - before.issued_bytes >= accounting.capacity);
        assert!(accounting.overhead > 0);
        assert_eq!(
            accounting.used, accounting.overhead,
            "only SDK bookkeeping so far"
        );
    }

    #[test]
    fn zero_request_returns_the_documented_minimum() {
        let region = LEAKED_HEAP_REGIONS.region(0).unwrap();
        assert_eq!(region.len(), DEFAULT_REGION_BYTES);
    }

    #[test]
    fn capacity_overflow_returns_no_region() {
        assert!(LEAKED_HEAP_REGIONS.region(usize::MAX).is_none());
    }

    #[test]
    fn concurrent_sources_keep_disjoint_initialized_values_alive() {
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| heap_startup_memory().unwrap().place([17_u8; 64]).unwrap());
            let second = scope.spawn(|| heap_startup_memory().unwrap().place([29_u8; 64]).unwrap());
            (first.join().unwrap(), second.join().unwrap())
        });
        // Both references survive the setup handles that supplied their storage.
        assert_eq!(first, &[17; 64]);
        assert_eq!(second, &[29; 64]);
        let first_start = first.as_ptr() as usize;
        let second_start = second.as_ptr() as usize;
        assert!(
            first_start + first.len() <= second_start || second_start + second.len() <= first_start
        );
        first[0] = 41;
        assert_eq!(second, &[29; 64]);
    }

    #[test]
    fn the_heap_source_needs_no_size_up_front() {
        let memory = heap_startup_memory().unwrap();
        // A 48 MB slot just works: the source supplies a region for it.
        const LARGE: usize = 48 * 1024 * 1024;
        let slot = memory.bytes(LARGE).unwrap();
        assert_eq!(slot.len(), LARGE);
        let value = memory.place([9_u8; 32]).unwrap();
        assert_eq!(value[0], 9);
        let table = memory.fixed_vec::<u32>(16).unwrap();
        assert!(table.is_empty());
        let report = memory.seal();
        assert!(report.regions >= 2);
        assert!(report.capacity >= LARGE);
        assert!(report.used <= report.capacity);
    }

    #[test]
    fn each_request_for_more_than_the_default_gets_its_own_region() {
        let memory = heap_startup_memory().unwrap();
        let first = memory.bytes(DEFAULT_REGION_BYTES * 2).unwrap();
        let second = memory.bytes(DEFAULT_REGION_BYTES * 2).unwrap();
        let first_end = first.as_ptr() as usize + first.len();
        let second_start = second.as_ptr() as usize;
        assert!(
            second_start >= first_end || second_start + second.len() <= first.as_ptr() as usize
        );
        assert!(memory.seal().regions >= 3);
    }

    #[test]
    fn count_saturates_without_wrapping_and_preserves_concurrent_increments() {
        let local = AtomicUsize::new(0);
        count(&local, 0);
        assert_eq!(local.load(Ordering::Acquire), 0);
        count(&local, 42);
        assert_eq!(local.load(Ordering::Acquire), 42);

        let near_max = AtomicUsize::new(usize::MAX - 5);
        count(&near_max, 3);
        assert_eq!(near_max.load(Ordering::Acquire), usize::MAX - 2);
        count(&near_max, 10);
        assert_eq!(near_max.load(Ordering::Acquire), usize::MAX);
        count(&near_max, 1);
        assert_eq!(near_max.load(Ordering::Acquire), usize::MAX);

        let contended = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..1_000 {
                        count(&contended, 3);
                    }
                });
            }
        });
        assert_eq!(contended.load(Ordering::Acquire), 12_000);
    }
}
