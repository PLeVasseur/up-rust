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

//! `StartupMemory`, `StartupRegion`, `FixedVec` and the region source (R42, R15).
#![allow(missing_docs)]

mod support;

use std::mem::{align_of, size_of, MaybeUninit};
use std::sync::atomic::{AtomicUsize, Ordering};

use support::{assert_no_heap, CountingAllocator};
use up_rust_core::memory::{RegionSource, StartupError, StartupMemory, StartupRegion};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Leaked bytes that are never initialized here: `Box::new_uninit_slice` writes
/// nothing. `vec![MaybeUninit::uninit(); len]` stores every element one at a time,
/// which under Miri is over ten million interpreted stores for the 10 MiB region
/// below, and more than an hour.
fn leaked_bytes(len: usize) -> &'static mut [MaybeUninit<u8>] {
    Box::leak(Box::new_uninit_slice(len))
}

#[test]
fn placement_is_aligned_in_bounds_and_disjoint() {
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    let first = memory.place(1_u64).unwrap() as *mut u64 as usize;
    let second = memory.place(2_u8).unwrap() as *mut u8 as usize;
    let third = memory.place(3_u128).unwrap() as *mut u128 as usize;
    assert_eq!(first % align_of::<u64>(), 0);
    assert_eq!(third % align_of::<u128>(), 0);
    assert!(second >= first + size_of::<u64>());
    assert!(third > second);
}

#[test]
fn placement_keeps_the_written_value() {
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    let value = memory.place([7_u32; 4]).unwrap();
    assert_eq!(*value, [7; 4]);
    value[0] = 9;
    assert_eq!(value[0], 9);
}

#[test]
fn exhaustion_is_an_error_and_never_a_panic() {
    let memory = StartupMemory::new(leaked_bytes(512)).unwrap();
    let error = memory.bytes(1 << 30).unwrap_err();
    assert!(matches!(error, StartupError::MemoryExhausted { .. }));
    // A later request that does fit still succeeds.
    assert!(memory.bytes(16).is_ok());
    assert!(matches!(
        memory.fixed_vec::<u64>(usize::MAX),
        Err(StartupError::MemoryExhausted { .. })
    ));
}

#[test]
fn seal_reports_consumption() {
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    let _ = memory.bytes(100).unwrap();
    let report = memory.seal();
    assert!(report.used > 100 && report.used <= 4096);
    assert_eq!(report.capacity, 4096);
    assert_eq!(report.regions, 1);
}

#[test]
fn a_static_region_can_be_claimed_only_once() {
    static REGION: StartupRegion<4096> = StartupRegion::new();
    let memory = REGION.claim().unwrap();
    assert!(memory.bytes(16).is_ok());
    assert_eq!(
        REGION.claim().unwrap_err(),
        StartupError::RegionAlreadyClaimed
    );
}

#[test]
fn a_static_region_too_small_for_its_header_is_refused() {
    static REGION: StartupRegion<8> = StartupRegion::new();
    assert!(matches!(
        REGION.claim(),
        Err(StartupError::MemoryExhausted { .. })
    ));
}

#[test]
fn fixed_vec_refuses_at_capacity() {
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    let mut vec = memory.fixed_vec::<u32>(2).unwrap();
    vec.push(1).unwrap();
    vec.push(2).unwrap();
    assert_eq!(vec.push(3).unwrap_err(), StartupError::TableFull);
    assert_eq!(vec.as_slice(), [1, 2]);
    assert_eq!(vec.len(), 2);
}

#[test]
fn fixed_vec_is_consumed_by_value_exactly_once_each() {
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    let mut vec = memory.fixed_vec::<String>(3).unwrap();
    vec.push("a".to_string()).unwrap();
    vec.push("b".to_string()).unwrap();
    let values: Vec<String> = vec.into_iter().collect();
    assert_eq!(values, ["a", "b"]);
}

#[test]
fn fixed_vec_becomes_a_static_slice() {
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    let mut vec = memory.fixed_vec::<u16>(2).unwrap();
    vec.push(7).unwrap();
    let slice: &'static [u16] = vec.into_static_slice();
    assert_eq!(slice, [7]);
}

#[test]
fn placement_after_seal_refuses_through_a_surviving_handle() {
    // `seal` consumes the caller's handle. Copy the bytes of the handle to show
    // the backstop for a setup that kept internal access: it is still refused.
    let memory = StartupMemory::new(leaked_bytes(4096)).unwrap();
    // SAFETY: the handle has no `Drop`, and it only refers to shared `'static`
    // state, so a bitwise copy creates no second owner of anything.
    let survivor: StartupMemory = unsafe { std::ptr::read(&memory) };
    let _ = memory.seal();
    assert_eq!(survivor.bytes(16).unwrap_err(), StartupError::RegionSealed);
}

#[test]
fn placement_and_refusal_touch_no_heap() {
    let bytes = leaked_bytes(4096);
    assert_no_heap("placement", || {
        let memory = StartupMemory::new(bytes).unwrap();
        let _ = memory.place(1_u64).unwrap();
        let mut vec = memory.fixed_vec::<u64>(1).unwrap();
        vec.push(1).unwrap();
        assert!(vec.push(2).is_err());
        assert!(memory.bytes(1 << 30).is_err());
        let report = memory.seal();
        assert!(report.used <= report.capacity);
    });
}

// The region source (R4): a `std` path needs no size up front.

struct LeakingSource(AtomicUsize);

impl RegionSource for LeakingSource {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Some(leaked_bytes(min_len.max(1024)))
    }
}

static LEAKING: LeakingSource = LeakingSource(AtomicUsize::new(0));
static COUNTED: LeakingSource = LeakingSource(AtomicUsize::new(0));

#[test]
fn a_source_supplies_more_regions_as_requests_arrive() {
    let memory = StartupMemory::from_source(&COUNTED, 256).unwrap();
    assert_eq!(COUNTED.0.load(Ordering::SeqCst), 1);
    // Far larger than the first region: a fresh one is requested.
    let huge = memory.bytes(10 * 1024 * 1024).unwrap();
    assert_eq!(huge.len(), 10 * 1024 * 1024);
    assert_eq!(COUNTED.0.load(Ordering::SeqCst), 2);
    let small = memory.bytes(64).unwrap();
    assert_eq!(small.len(), 64);
    let report = memory.seal();
    assert!(report.regions >= 2);
    assert!(report.capacity >= 10 * 1024 * 1024);
    assert!(report.used <= report.capacity);
}

#[test]
fn memory_stays_writable_across_regions() {
    let memory = StartupMemory::from_source(&LEAKING, 64).unwrap();
    let mut held: Vec<(*mut u8, usize)> = Vec::new();
    for len in [8_usize, 1, 4096, 3, 123, 8192, 7] {
        let bytes = memory.bytes(len).unwrap();
        for (index, slot) in bytes.iter_mut().enumerate() {
            slot.write(index as u8);
        }
        held.push((bytes.as_mut_ptr().cast::<u8>(), len));
    }
    for (ptr, len) in held {
        // SAFETY: each region stays allocated forever; the bytes were written above.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        for (index, byte) in bytes.iter().enumerate() {
            assert_eq!(*byte, index as u8);
        }
    }
}

#[test]
fn a_static_region_is_a_one_shot_source() {
    static REGION: StartupRegion<4096> = StartupRegion::new();
    let memory = StartupMemory::from_source(&REGION, 128).unwrap();
    assert!(memory.bytes(64).is_ok());
    // The source is spent, so a request that does not fit is refused.
    assert!(matches!(
        memory.bytes(1 << 20),
        Err(StartupError::MemoryExhausted { .. })
    ));
}

#[test]
fn a_source_that_returns_none_is_refused_cleanly() {
    struct Refusing;
    impl RegionSource for Refusing {
        fn region(&'static self, _min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
            None
        }
    }
    static REFUSING: Refusing = Refusing;
    assert!(matches!(
        StartupMemory::from_source(&REFUSING, 64),
        Err(StartupError::MemoryExhausted { .. })
    ));
}

#[test]
fn concurrent_placement_never_shares_a_byte() {
    use std::collections::BTreeSet;
    let memory = StartupMemory::from_source(&LEAKING, 64).unwrap();
    let memory: &'static StartupMemory = Box::leak(Box::new(memory));
    let ranges: Vec<(usize, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(move || {
                    let mut out = Vec::new();
                    for len in [8_usize, 16, 32, 64].iter().cycle().take(200) {
                        let bytes = memory.bytes(*len).unwrap();
                        out.push((bytes.as_ptr() as usize, *len));
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect()
    });
    let mut seen = BTreeSet::new();
    for (start, len) in ranges {
        for byte in start..start + len {
            assert!(seen.insert(byte), "byte {byte:#x} was handed out twice");
        }
    }
}

// Placement checks on caller-provided regions of known geometry.

const PAGE: usize = 4096;

/// The address range of `bytes`, as `(start, end)`.
fn bounds(bytes: &[MaybeUninit<u8>]) -> (usize, usize) {
    let start = bytes.as_ptr() as usize;
    (start, start + bytes.len())
}

/// Whether `len` bytes at `at` lie inside `(start, end)`.
fn inside((start, end): (usize, usize), at: usize, len: usize) -> bool {
    start <= at && at + len <= end
}

/// `len` bytes starting one byte past a 4096-byte boundary, carved from a larger
/// leaked buffer. No address in them is a multiple of 4096, so no request
/// aligned to 4096 fits, however much of the region is free.
fn region_one_past_a_page(len: usize) -> &'static mut [MaybeUninit<u8>] {
    assert!(len < PAGE - 1);
    let buffer = leaked_bytes(2 * PAGE + len);
    let start = buffer.as_ptr() as usize;
    let offset = (PAGE - start % PAGE) % PAGE + 1;
    let (_, rest) = buffer.split_at_mut(offset);
    let (region, _) = rest.split_at_mut(len);
    region
}

/// A zero-sized type aligned to a page; it has no drop glue.
#[derive(Debug, PartialEq)]
#[repr(align(4096))]
struct PageAligned;

/// 512 bytes aligned to 512; no drop glue.
#[repr(C, align(512))]
struct Wide([u8; 512]);

#[test]
fn a_zero_length_request_is_granted_an_empty_slice_inside_its_region() {
    let region = leaked_bytes(PAGE);
    let range = bounds(region);
    let memory = StartupMemory::new(region).unwrap();
    let before = memory.accounting();
    let empty = memory.bytes(0).unwrap();
    assert_eq!(empty.len(), 0);
    assert!(inside(range, empty.as_ptr() as usize, 0));
    assert_eq!(
        memory.accounting(),
        before,
        "a zero-length request at alignment 1 consumes no byte"
    );
    let aligned = memory.aligned_bytes(0, 64).unwrap();
    assert_eq!(aligned.len(), 0);
    assert_eq!(aligned.as_ptr() as usize % 64, 0);
    assert!(inside(range, aligned.as_ptr() as usize, 0));
    let mut vec = memory.fixed_vec::<u64>(0).unwrap();
    assert_eq!(vec.len(), 0);
    assert_eq!(vec.push(1), Err(StartupError::TableFull));
}

#[test]
fn a_zero_length_request_whose_alignment_padding_does_not_fit_is_refused_and_changes_nothing() {
    let memory = StartupMemory::new(region_one_past_a_page(256)).unwrap();
    let before = memory.accounting();
    assert!(matches!(
        memory.aligned_bytes(0, PAGE),
        Err(StartupError::MemoryExhausted { requested: 0, .. })
    ));
    let refused = memory.try_place(PageAligned).unwrap_err();
    assert!(matches!(
        refused.error(),
        StartupError::MemoryExhausted { requested: 0, .. }
    ));
    assert_eq!(refused.into_value(), PageAligned);
    assert!(matches!(
        memory.place(PageAligned),
        Err(StartupError::MemoryExhausted { requested: 0, .. })
    ));
    assert_eq!(memory.accounting(), before, "the refusals consumed nothing");
    assert!(
        memory.bytes(16).is_ok(),
        "the region still serves a request that fits"
    );
}

#[test]
fn an_over_aligned_request_is_aligned_and_lies_inside_its_region() {
    let region = leaked_bytes(3 * PAGE);
    let range = bounds(region);
    let memory = StartupMemory::new(region).unwrap();
    let page = memory.aligned_bytes(100, PAGE).unwrap();
    let page_at = page.as_ptr() as usize;
    assert_eq!(page_at % PAGE, 0);
    assert_eq!(page.len(), 100);
    assert!(inside(range, page_at, 100));
    let wide = memory.place(Wide([3; 512])).unwrap();
    let wide_at = core::ptr::from_ref(wide) as usize;
    assert_eq!(wide_at % 512, 0);
    assert!(inside(range, wide_at, size_of::<Wide>()));
    assert!(wide_at >= page_at + 100, "placed after the earlier range");
    assert!(wide.0.iter().all(|byte| *byte == 3));
}

#[test]
fn an_over_aligned_request_that_cannot_fit_its_padding_is_refused_and_changes_nothing() {
    let memory = StartupMemory::new(region_one_past_a_page(1024)).unwrap();
    let before = memory.accounting();
    for alignment in [PAGE, 2 * PAGE, 1 << 20] {
        assert!(
            matches!(
                memory.aligned_bytes(1, alignment),
                Err(StartupError::MemoryExhausted { requested: 1, .. })
            ),
            "alignment {alignment}"
        );
    }
    assert_eq!(memory.accounting(), before, "the refusals consumed nothing");
    assert!(
        memory.bytes(16).is_ok(),
        "the region still serves a request that fits"
    );
}

#[test]
fn an_alignment_that_is_not_a_power_of_two_is_refused_before_any_reservation() {
    let memory = StartupMemory::new(leaked_bytes(PAGE)).unwrap();
    let before = memory.accounting();
    for alignment in [0, 3, 6, 100, usize::MAX] {
        assert_eq!(
            memory.aligned_bytes(8, alignment).map(|_| ()),
            Err(StartupError::InvalidAlignment { alignment })
        );
    }
    assert_eq!(memory.accounting(), before, "the refusals consumed nothing");
    assert!(memory.aligned_bytes(8, 8).is_ok());
}

/// Counts its requests and supplies regions up to 16 MiB; it refuses larger ones.
struct BoundedSource(AtomicUsize);

impl RegionSource for BoundedSource {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        self.0.fetch_add(1, Ordering::SeqCst);
        (min_len <= 16 << 20).then(|| leaked_bytes(min_len.max(1024)))
    }
}

#[test]
fn size_arithmetic_that_overflows_is_refused_without_asking_the_source() {
    static SOURCE: BoundedSource = BoundedSource(AtomicUsize::new(0));
    let memory = StartupMemory::from_source(&SOURCE, PAGE).unwrap();
    let asked = SOURCE.0.load(Ordering::SeqCst);
    let before = memory.accounting();
    assert!(matches!(
        memory.bytes(usize::MAX),
        Err(StartupError::MemoryExhausted { .. })
    ));
    assert!(matches!(
        memory.aligned_bytes(usize::MAX - 8, 16),
        Err(StartupError::MemoryExhausted { .. })
    ));
    assert!(matches!(
        memory.fixed_vec::<u64>(usize::MAX / 4),
        Err(StartupError::MemoryExhausted { .. })
    ));
    assert_eq!(
        SOURCE.0.load(Ordering::SeqCst),
        asked,
        "a request whose size arithmetic overflows asks the source for nothing"
    );
    assert_eq!(memory.accounting(), before, "the refusals consumed nothing");
}

#[test]
fn every_placement_lies_inside_the_region_it_came_from() {
    // The region sits inside a larger buffer, so bytes on either side of it exist
    // and a range that strayed past its ends would still be addressable here.
    let (_, rest) = leaked_bytes(3 * PAGE).split_at_mut(PAGE);
    let (region, _) = rest.split_at_mut(PAGE);
    let range = bounds(region);
    let memory = StartupMemory::new(region).unwrap();
    let one = memory.place(1_u8).unwrap();
    assert!(inside(range, core::ptr::from_ref(one) as usize, 1));
    let two = memory.place(2_u64).unwrap();
    assert!(inside(range, core::ptr::from_ref(two) as usize, 8));
    let three = memory.place(3_u128).unwrap();
    assert!(inside(range, core::ptr::from_ref(three) as usize, 16));
    let wide = memory.place(Wide([0; 512])).unwrap();
    assert!(inside(range, core::ptr::from_ref(wide) as usize, 512));
    let bytes = memory.bytes(37).unwrap();
    assert!(inside(range, bytes.as_ptr() as usize, 37));
    let aligned = memory.aligned_bytes(10, 256).unwrap();
    assert!(inside(range, aligned.as_ptr() as usize, 10));
    let mut vec = memory.fixed_vec::<u32>(5).unwrap();
    for value in 0..5 {
        vec.push(value).unwrap();
    }
    assert!(inside(range, vec.as_slice().as_ptr() as usize, 20));
    // Use up the region one byte at a time: every byte handed out is inside it.
    let mut granted = 0_usize;
    loop {
        match memory.bytes(1) {
            Ok(byte) => {
                assert!(inside(range, byte.as_ptr() as usize, 1));
                granted += 1;
            }
            Err(error) => {
                assert!(matches!(error, StartupError::MemoryExhausted { .. }));
                break;
            }
        }
        assert!(
            granted <= PAGE,
            "more single bytes granted than the region holds"
        );
    }
    assert!(granted > 0);
}

#[test]
fn a_static_region_is_handed_out_once_whether_claimed_or_used_as_a_source() {
    static CLAIMED_FIRST: StartupRegion<1024> = StartupRegion::new();
    static SOURCE_FIRST: StartupRegion<1024> = StartupRegion::new();
    let _claimed = CLAIMED_FIRST.claim().unwrap();
    assert!(matches!(
        StartupMemory::from_source(&CLAIMED_FIRST, 64),
        Err(StartupError::MemoryExhausted { .. })
    ));
    let _sourced = StartupMemory::from_source(&SOURCE_FIRST, 64).unwrap();
    assert_eq!(
        SOURCE_FIRST.claim().unwrap_err(),
        StartupError::RegionAlreadyClaimed
    );
}

#[test]
fn only_one_of_several_concurrent_claims_of_a_static_region_succeeds() {
    static REGION: StartupRegion<1024> = StartupRegion::new();
    let start = std::sync::Barrier::new(8);
    let outcomes: Vec<Result<(), StartupError>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    REGION.claim().map(|memory| {
                        // Keep the claimed memory for the rest of the process.
                        Box::leak(Box::new(memory));
                    })
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    assert!(outcomes
        .iter()
        .filter_map(|outcome| outcome.err())
        .all(|error| error == StartupError::RegionAlreadyClaimed));
}

/// Supplies a usable first region, then only four-byte regions, too small for
/// a region header. Counts its requests.
struct ShortGrowthSource(AtomicUsize);

impl RegionSource for ShortGrowthSource {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            return Some(leaked_bytes(min_len.max(1024)));
        }
        let (short, _) = leaked_bytes(64).split_at_mut(4);
        Some(short)
    }
}

/// Supplies a first region too small for a region header.
struct ShortFirstSource(AtomicUsize);

impl RegionSource for ShortFirstSource {
    fn region(&'static self, _: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let (short, _) = leaked_bytes(64).split_at_mut(4);
        Some(short)
    }
}

/// A region too small for its header is refused with `MemoryExhausted` by
/// `StartupMemory::new` (empty and four bytes), as the first region of
/// `from_source`, and as a growth region, which is not linked. A static
/// region too small for its header is checked separately, above.
#[test]
fn a_region_too_small_for_its_header_is_refused_by_new_from_source_and_as_a_growth_region() {
    let (empty, _) = leaked_bytes(64).split_at_mut(0);
    assert!(matches!(
        StartupMemory::new(empty),
        Err(StartupError::MemoryExhausted { .. })
    ));
    let (short, _) = leaked_bytes(64).split_at_mut(4);
    assert!(matches!(
        StartupMemory::new(short),
        Err(StartupError::MemoryExhausted { .. })
    ));
    static FIRST: ShortFirstSource = ShortFirstSource(AtomicUsize::new(0));
    assert!(matches!(
        StartupMemory::from_source(&FIRST, 1024),
        Err(StartupError::MemoryExhausted { .. })
    ));
    assert_eq!(
        FIRST.0.load(Ordering::SeqCst),
        1,
        "from_source asked for one first region"
    );
    // A growth region is checked before anything is placed from it.
    static SOURCE: ShortGrowthSource = ShortGrowthSource(AtomicUsize::new(0));
    let memory = StartupMemory::from_source(&SOURCE, 1024).unwrap();
    let before = memory.accounting();
    assert!(matches!(
        memory.bytes(1 << 16),
        Err(StartupError::MemoryExhausted { .. })
    ));
    assert_eq!(
        SOURCE.0.load(Ordering::SeqCst),
        2,
        "one growth request was made"
    );
    assert_eq!(
        memory.accounting(),
        before,
        "the short growth region was not linked and nothing was placed"
    );
    assert!(memory.bytes(16).is_ok(), "the first region still serves");
}

// Growth scripts. A scripted source answers each request from a list and
// records it; every slice it returns is cut from a parent memory at a 64-byte
// boundary, so a placement's offset inside its slice does not depend on where
// the parent's bytes lie.

/// One answer of a [`Scripted`] source, in request order.
#[derive(Clone, Copy)]
enum Answer {
    /// A slice of this many bytes.
    Slice(usize),
    /// First a nested `bytes(nested)` through the same memory, then a slice of
    /// `then` bytes.
    GrowFirst { nested: usize, then: usize },
    /// `None`.
    Nothing,
}

/// A region source that follows a script and records, per request in the
/// order the requests began, the `min_len` asked for and the slice returned.
struct Scripted {
    answers: std::sync::Mutex<std::collections::VecDeque<Answer>>,
    requests: std::sync::Mutex<Vec<usize>>,
    /// `(start address, length)` of the slice returned to each request.
    slices: std::sync::Mutex<Vec<Option<(usize, usize)>>>,
    parent: &'static StartupMemory,
    /// The memory this source backs, for `Answer::GrowFirst`.
    memory: std::sync::OnceLock<&'static StartupMemory>,
}

impl Scripted {
    fn leak(answers: &[Answer]) -> &'static Self {
        Box::leak(Box::new(Self {
            answers: std::sync::Mutex::new(answers.iter().copied().collect()),
            requests: std::sync::Mutex::new(Vec::new()),
            slices: std::sync::Mutex::new(Vec::new()),
            parent: Box::leak(Box::new(StartupMemory::new(leaked_bytes(1 << 16)).unwrap())),
            memory: std::sync::OnceLock::new(),
        }))
    }

    fn requests(&self) -> Vec<usize> {
        self.requests.lock().unwrap().clone()
    }

    /// Where `bytes` starts: the request whose slice holds it, and its offset
    /// from that slice's start.
    fn landed(&self, result: Result<&mut [MaybeUninit<u8>], StartupError>) -> Landed {
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => return Landed::Refused(error),
        };
        let at = bytes.as_ptr() as usize;
        let slices = self.slices.lock().unwrap();
        for (request, slice) in slices.iter().enumerate() {
            if let Some((start, len)) = *slice {
                if at >= start && at + bytes.len() <= start + len {
                    return Landed::At {
                        request,
                        offset: at - start,
                    };
                }
            }
        }
        panic!("a placement outside every slice this source returned");
    }
}

impl RegionSource for Scripted {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        let request = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(min_len);
            self.slices.lock().unwrap().push(None);
            requests.len() - 1
        };
        let answer = self.answers.lock().unwrap().pop_front();
        let len = match answer {
            Some(Answer::Slice(len)) => len,
            Some(Answer::GrowFirst { nested, then }) => {
                // No lock is held here: the nested growth asks this source again.
                let _ = self.memory.get().unwrap().bytes(nested).unwrap();
                then
            }
            Some(Answer::Nothing) | None => return None,
        };
        let slice = self.parent.aligned_bytes(len, 64).unwrap();
        let mut slices = self.slices.lock().unwrap();
        *slices.get_mut(request).unwrap() = Some((slice.as_ptr() as usize, len));
        Some(slice)
    }
}

/// Where a placement landed, or its refusal.
#[derive(Debug, PartialEq)]
enum Landed {
    /// In the slice returned to request `request`, at `offset` bytes from its start.
    At {
        request: usize,
        offset: usize,
    },
    Refused(StartupError),
}

/// `(regions, capacity, used, overhead)` of `memory.accounting()`.
fn figures(memory: &StartupMemory) -> (usize, usize, usize, usize) {
    let a = memory.accounting();
    (a.regions, a.capacity, a.used, a.overhead)
}

/// A single-threaded growth script on one memory, with no reentry, records
/// for every step where the placement landed (the request whose slice holds
/// it, and the offset there) or its refusal with `requested` and `remaining`,
/// then `accounting()`; and, at the end, the size of every source request.
/// The expected values are exact. The script covers a small placement after a
/// growth that the old region's remainder could still hold; a short region
/// (one byte below the request's size, though the placement would fit in it)
/// and placements after it, before and after the old region is full; a region
/// too small for its header; `None`; and alignments 1, 8 and 16.
///
/// The figures are those of a 64-bit target, where a region header takes 32
/// bytes and the chain record 48, so the test is compiled only there.
#[cfg(target_pointer_width = "64")]
#[test]
fn a_single_threaded_growth_script_lands_refuses_and_requests_as_recorded() {
    use Answer::{Nothing, Slice};
    use Landed::{At, Refused};
    use StartupError::MemoryExhausted;

    let source = Scripted::leak(&[
        Slice(256),
        Slice(200),
        Slice(140),
        Slice(16),
        Nothing,
        Slice(256),
    ]);
    let memory = StartupMemory::from_source(source, 200).unwrap();
    let mut steps = Vec::new();
    let mut step = |name: &'static str, result, memory: &StartupMemory| {
        steps.push((name, source.landed(result), figures(memory)));
    };
    step("bytes(100)", memory.bytes(100), &memory);
    step(
        "aligned(100, 16) grows",
        memory.aligned_bytes(100, 16),
        &memory,
    );
    step("bytes(8)", memory.bytes(8), &memory);
    step("aligned(24, 8)", memory.aligned_bytes(24, 8), &memory);
    step("bytes(100), short region", memory.bytes(100), &memory);
    step("bytes(8) after the short region", memory.bytes(8), &memory);
    step("bytes(64)", memory.bytes(64), &memory);
    step("bytes(100), headerless region", memory.bytes(100), &memory);
    step("bytes(100), None", memory.bytes(100), &memory);
    step("aligned(40, 16)", memory.aligned_bytes(40, 16), &memory);
    step(
        "aligned(200, 16) grows",
        memory.aligned_bytes(200, 16),
        &memory,
    );
    step("bytes(1)", memory.bytes(1), &memory);
    let exhausted = |requested, remaining| {
        Refused(MemoryExhausted {
            requested,
            remaining,
        })
    };
    let at = |request, offset| At { request, offset };
    assert_eq!(
        steps,
        vec![
            ("bytes(100)", at(0, 80), (1, 256, 180, 80)),
            ("aligned(100, 16) grows", at(1, 32), (2, 456, 312, 112)),
            ("bytes(8)", at(1, 132), (2, 456, 320, 112)),
            ("aligned(24, 8)", at(1, 144), (2, 456, 348, 112)),
            (
                "bytes(100), short region",
                exhausted(100, 32),
                (3, 596, 380, 144)
            ),
            (
                "bytes(8) after the short region",
                at(1, 168),
                (3, 596, 388, 144)
            ),
            ("bytes(64)", at(2, 32), (3, 596, 452, 144)),
            (
                "bytes(100), headerless region",
                exhausted(32, 16),
                (3, 596, 452, 144)
            ),
            ("bytes(100), None", exhausted(100, 44), (3, 596, 452, 144)),
            ("aligned(40, 16)", at(2, 96), (3, 596, 492, 144)),
            ("aligned(200, 16) grows", at(5, 32), (4, 852, 724, 176)),
            ("bytes(1)", at(5, 232), (4, 852, 725, 176)),
        ]
    );
    assert_eq!(source.requests(), [216, 156, 141, 141, 141, 256]);
}

/// A growing placement whose source first grows the same memory itself: the
/// outer `bytes(600)` asks the source, whose callback places `bytes(700)`
/// through the same handle, which asks again and links its region first. The
/// outer placement lands at the start of the region returned for its own
/// request, linked after the nested one. Of two later `bytes(700)`, the first
/// lands after the nested placement and the second, which neither region can
/// hold, asks the source again and is refused with the room left in the outer
/// placement's region. The figures are those of a 64-bit target.
#[cfg(target_pointer_width = "64")]
#[test]
fn a_growth_whose_source_grows_the_same_memory_first_places_in_its_own_region() {
    use Answer::{GrowFirst, Nothing, Slice};

    let source = Scripted::leak(&[
        Slice(512),
        GrowFirst {
            nested: 700,
            then: 1024,
        },
        Slice(2048),
        Nothing,
    ]);
    let memory: &'static StartupMemory =
        Box::leak(Box::new(StartupMemory::from_source(source, 256).unwrap()));
    let _ = source.memory.set(memory);
    let outer = source.landed(memory.bytes(600));
    assert_eq!(
        outer,
        Landed::At {
            request: 1,
            offset: 32
        },
        "the outer placement lands in the region returned for its own request"
    );
    let later = [
        source.landed(memory.bytes(700)),
        source.landed(memory.bytes(700)),
    ];
    assert_eq!(
        later,
        [
            Landed::At {
                request: 2,
                offset: 732
            },
            Landed::Refused(StartupError::MemoryExhausted {
                requested: 700,
                remaining: 392
            })
        ]
    );
    assert_eq!(source.requests(), [272, 641, 741, 741]);
    assert_eq!(figures(memory), (3, 3584, 2144, 144));
}

thread_local! {
    /// `(start address, length)` of each slice [`Exact`] returned to this thread.
    static RETURNED: std::cell::RefCell<Vec<(usize, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Returns a fresh slice of exactly `min_len` bytes to every request, and
/// records it for the requesting thread.
struct Exact;

impl RegionSource for Exact {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        let slice = leaked_bytes(min_len);
        RETURNED.with(|returned| {
            returned
                .borrow_mut()
                .push((slice.as_ptr() as usize, slice.len()))
        });
        Some(slice)
    }
}

/// Four threads each make many `bytes(64)` placements on one memory whose
/// source returns exactly the length requested, so no placement fits in
/// another's region after that region's own placement. Oracle, per
/// placement: it succeeds, its thread's source was asked exactly once during
/// it, and it lies inside the slice returned to that request. A placement
/// whose bytes another thread could take between its region's linking and
/// its own reservation fails this oracle when that happens. This is stress,
/// not a fixed interleaving, so it can miss a defect that needs a rarer one.
#[test]
fn concurrent_growths_each_ask_once_and_land_in_the_region_returned_for_them() {
    const THREADS: usize = 4;
    let rounds = if cfg!(miri) { 20 } else { 20_000 };
    static SOURCE: Exact = Exact;
    let memory: &'static StartupMemory =
        Box::leak(Box::new(StartupMemory::from_source(&SOURCE, 0).unwrap()));
    let start = std::sync::Barrier::new(THREADS);
    let failures: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let mut failures = Vec::new();
                    for round in 0..rounds {
                        RETURNED.with(|returned| returned.borrow_mut().clear());
                        let placed = memory.bytes(64);
                        let returned = RETURNED.with(|returned| returned.borrow().clone());
                        let inside = match (&placed, returned.as_slice()) {
                            (Ok(bytes), [(start, len)]) => {
                                let at = bytes.as_ptr() as usize;
                                at >= *start && at + bytes.len() <= start + len
                            }
                            _ => false,
                        };
                        if !inside {
                            failures.push(format!(
                                "round {round}: {:?}, {} requests",
                                placed.map(|bytes| bytes.as_ptr()),
                                returned.len()
                            ));
                        }
                    }
                    failures
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    assert!(
        failures.is_empty(),
        "{} placements did not land, after one request, in the region returned for it; first: {:?}",
        failures.len(),
        failures.first()
    );
}
