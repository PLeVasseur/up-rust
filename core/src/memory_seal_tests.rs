// Copyright (c) 2026 Contributors to the Eclipse Foundation
// SPDX-License-Identifier: Apache-2.0
//! Source-request admission, sealing, retained bytes and the figures reports
//! of a startup memory.
//!
//! Most tests fix an interleaving with the pause points of `super::hooks`: one
//! thread parks at a point and another runs to a stated step, ordered by
//! channels, not by timing, so the result does not depend on scheduling. A
//! hook run on the same thread reproduces an interleaving of the mechanism's
//! steps, not a stale read; the orderings themselves rest on the model and on
//! review. A wait that does not end within `WAIT` fails the test.
//!
//! A source here is a [`Source`]: it answers each request from a script,
//! counts the requests after the memory's first region, and records the slices
//! it returns.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

extern crate std;
use super::hooks::{self, Point};
use super::*;
use std::boxed::Box;
use std::collections::VecDeque;
use std::format;
use std::string::String;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;
use std::vec;
use std::vec::Vec;

/// The longest any test waits for another thread.
const WAIT: Duration = Duration::from_secs(10);
/// A region header's size on this target.
const HEADER: usize = size_of::<RegionHeader>();
/// The first region's length: it holds the header, the chain record and a few
/// hundred bytes more.
const FIRST: usize = 512;
/// A placement this large never fits the first region, so it grows the memory.
const GROW: usize = 1000;
/// A slice that holds a `GROW` placement with its padding and header.
const SLICE: usize = 2048;
/// A slice that holds a header but not a `GROW` placement: a short region.
const SHORT: usize = 600;

/// What a [`Source`] does for one request, in request order.
enum Answer {
    /// A fresh slice of `len` bytes starting `misalign` bytes after a 64-byte
    /// boundary.
    Slice { len: usize, misalign: usize },
    /// `None`.
    Nothing,
    /// Runs `action` inside the call, on the requesting thread, then answers
    /// as `then` does.
    Run(Box<dyn FnOnce() + Send>, Box<Answer>),
    /// Panics inside the call.
    Panic,
}

fn slice(len: usize) -> Answer {
    Answer::Slice { len, misalign: 0 }
}

fn run(action: impl FnOnce() + Send + 'static, then: Answer) -> Answer {
    Answer::Run(Box::new(action), Box::new(then))
}

/// A scripted region source.
struct Source {
    answers: Mutex<VecDeque<Answer>>,
    /// Requests after the first region's.
    calls: AtomicUsize,
    /// `(start address, length)` of every slice returned after the first.
    returned: Mutex<Vec<(usize, usize)>>,
    first_done: AtomicBool,
}

impl Source {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn returned(&self) -> Vec<(usize, usize)> {
        self.returned.lock().unwrap().clone()
    }

    fn answer(&self, answer: Option<Answer>) -> Option<&'static mut [MaybeUninit<u8>]> {
        match answer {
            Some(Answer::Slice { len, misalign }) => {
                let backing: &'static mut [MaybeUninit<u8>] =
                    Box::leak(vec![MaybeUninit::uninit(); len + 128].into_boxed_slice());
                let base = backing.as_ptr() as usize;
                let start = (64 - base % 64) % 64 + misalign;
                let slice = backing.get_mut(start..start + len).unwrap();
                if self.first_done.load(Ordering::SeqCst) {
                    self.returned
                        .lock()
                        .unwrap()
                        .push((slice.as_ptr() as usize, len));
                }
                Some(slice)
            }
            Some(Answer::Run(action, then)) => {
                action();
                self.answer(Some(*then))
            }
            Some(Answer::Panic) => panic!("the source's callback panics, as the test asks"),
            Some(Answer::Nothing) | None => None,
        }
    }
}

impl RegionSource for Source {
    fn region(&'static self, _: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        if self.first_done.load(Ordering::SeqCst) {
            self.calls.fetch_add(1, Ordering::SeqCst);
        }
        // The lock is released before the answer runs any action.
        let answer = self.answers.lock().unwrap().pop_front();
        self.answer(answer)
    }
}

/// A source-backed memory whose first region is `FIRST` bytes, and whose
/// later requests are answered by `answers`, in order (then `None`).
fn grown(answers: Vec<Answer>) -> (StartupMemory, &'static Source) {
    let mut script = VecDeque::from([slice(FIRST)]);
    script.extend(answers);
    let source: &'static Source = Box::leak(Box::new(Source {
        answers: Mutex::new(script),
        calls: AtomicUsize::new(0),
        returned: Mutex::new(Vec::new()),
        first_done: AtomicBool::new(false),
    }));
    let memory = StartupMemory::from_source(source, 0).unwrap();
    source.first_done.store(true, Ordering::SeqCst);
    (memory, source)
}

/// A fixed memory of 4096 bytes.
fn fixed() -> StartupMemory {
    Box::leak(Box::new(StartupRegion::<4096>::new()))
        .claim()
        .unwrap()
}

/// The source requests in progress on `memory`: `Chain.state`'s count.
fn requests(memory: &StartupMemory) -> usize {
    memory.chain.state.load(Ordering::SeqCst) >> 2
}

fn sealed(memory: &StartupMemory) -> bool {
    memory.chain.state.load(Ordering::SeqCst) & SEALED != 0
}

/// Whether some cursor of `memory` is frozen or its tail is closed: a plain
/// walk meets a sign of the seal's sweep.
fn swept(memory: &StartupMemory) -> bool {
    memory.chain.walk().is_none()
}

fn report_of(figures: MemoryAccounting) -> MemoryReport {
    MemoryReport {
        used: figures.used,
        capacity: figures.capacity,
        regions: figures.regions,
    }
}

fn retained(bytes: usize, settled: bool) -> RetainedUnlinked {
    RetainedUnlinked { bytes, settled }
}

/// One parked thread's side of a rendezvous: in a hook it reports that it
/// arrived, then waits to be released.
struct Park {
    arrived: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

/// The other side: waits until the parked thread arrived, then releases it.
struct Parked {
    arrived: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

fn rendezvous() -> (Park, Parked) {
    let (arrived_tx, arrived_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    (
        Park {
            arrived: arrived_tx,
            release: release_rx,
        },
        Parked {
            arrived: arrived_rx,
            release: release_tx,
        },
    )
}

impl Park {
    /// Parks the calling thread here until released.
    fn park(self) {
        self.arrived.send(()).expect("the other thread waits");
        self.release.recv_timeout(WAIT).expect("released in time");
    }

    /// A hook that parks the thread that runs it.
    fn hook(self) -> impl FnMut() + 'static {
        let mut park = Some(self);
        move || park.take().expect("a hook runs once").park()
    }
}

impl Parked {
    fn wait(&self) {
        self.arrived
            .recv_timeout(WAIT)
            .expect("the other thread reached its pause point");
    }

    fn release(&self) {
        self.release.send(()).expect("the parked thread waits");
    }
}

/// A one-shot signal that a thread finished a step.
fn done() -> (mpsc::Sender<()>, mpsc::Receiver<()>) {
    mpsc::channel()
}

fn wait_done(done: &mpsc::Receiver<()>) {
    done.recv_timeout(WAIT)
        .expect("the other thread finished its step");
}

/// The three ways a memory is sealed: the caller's `seal`, a group return and
/// the last claim after a runtime entry. Each calls `Chain::seal`.
#[derive(Clone, Copy, Debug)]
enum Path {
    Explicit,
    Group,
    LastClaim,
}

/// `admit_step` for each flag combination of `Chain.state`, both handle kinds
/// and the counts 0, 1, `COUNT_MAX - 1` and `COUNT_MAX`: `SEALED` refuses both
/// kinds and `RUNTIME` the caller's handle, with `RegionSealed`, before the
/// width is checked; a full count gives the error passed in; otherwise the
/// step adds one unit and keeps both flags.
#[test]
fn admit_step_refuses_by_flag_then_width_and_keeps_both_flags() {
    let exhausted = StartupError::MemoryExhausted {
        requested: 7,
        remaining: 3,
    };
    for sealed in [false, true] {
        for runtime in [false, true] {
            for count in [0, 1, COUNT_MAX - 1, COUNT_MAX] {
                let flags = if sealed { SEALED } else { 0 } | if runtime { RUNTIME } else { 0 };
                let s = (count << 2) | flags;
                for setup in [false, true] {
                    let expected = if sealed || (!setup && runtime) {
                        Err(StartupError::RegionSealed)
                    } else if count == COUNT_MAX {
                        Err(exhausted)
                    } else {
                        Ok(((count + 1) << 2) | flags)
                    };
                    assert_eq!(
                        admit_step(s, setup, exhausted),
                        expected,
                        "sealed={sealed} runtime={runtime} count={count} setup={setup}"
                    );
                }
            }
        }
    }
}

/// A closed `next` word holds its retained figure clamped at `MAX_RETAINED`:
/// it is odd, decodes as closed with `min(k, MAX_RETAINED)` at 0, 1,
/// `MAX_RETAINED - 1`, `MAX_RETAINED`, `MAX_RETAINED + 1` and `usize::MAX`.
/// `retain` on a real closed tail adds and saturates: adding 0 changes
/// nothing; adding up to the cap reaches it exactly; a sum that would overflow
/// `usize` stays at the cap; and further adds at the cap leave it there. A
/// figure at the cap reads as `isize::MAX` bytes.
#[test]
fn a_closed_word_clamps_at_max_retained_and_retain_saturates_without_wrapping() {
    for k in [
        0,
        1,
        MAX_RETAINED - 1,
        MAX_RETAINED,
        MAX_RETAINED + 1,
        usize::MAX,
    ] {
        let word = encode_closed(k);
        assert_eq!(word.addr() & 1, 1, "a closed word is odd: k={k}");
        match decode_next(word) {
            Next::Closed { retained } => assert_eq!(retained, k.min(MAX_RETAINED), "k={k}"),
            Next::Open | Next::Region(_) => panic!("k={k} did not decode as closed"),
        }
    }
    assert!(matches!(decode_next(ptr::null_mut()), Next::Open));

    let memory = fixed();
    let _ = memory.chain.seal();
    let read = |memory: &StartupMemory| memory.retained_unlinked_bytes().bytes;
    let (_, tail, payload) = memory.chain.sweep_to_tail();
    assert_eq!(payload, 0, "a fresh close holds 0");
    tail.retain(payload, 0);
    assert_eq!(read(&memory), 0, "adding 0 changes nothing");
    tail.retain(0, MAX_RETAINED - 1);
    assert_eq!(read(&memory), MAX_RETAINED - 1);
    tail.retain(MAX_RETAINED - 1, 1);
    assert_eq!(read(&memory), MAX_RETAINED, "reaches the cap exactly");
    tail.retain(MAX_RETAINED, 5);
    tail.retain(MAX_RETAINED, usize::MAX);
    assert_eq!(read(&memory), MAX_RETAINED, "stays at the cap");
    assert_eq!(read(&memory), isize::MAX as usize);

    let memory = fixed();
    let _ = memory.chain.seal();
    let (_, tail, _) = memory.chain.sweep_to_tail();
    tail.retain(0, MAX_RETAINED - 1);
    // A stale payload: the add re-reads the word and adds to what it holds.
    tail.retain(0, usize::MAX);
    assert_eq!(
        read(&memory),
        MAX_RETAINED,
        "an addend sum past usize::MAX saturates at the cap"
    );
}

/// Every exit of a placement that made a source request releases its request
/// exactly once, so the count of requests in progress is 0 after each: a
/// growth that lands, a `None`, a short region (linked and refused), a slice
/// too small for a header before and after a seal, a slice returned after a
/// reentrant seal (retained), an empty slice, and, where panics unwind, a
/// panicking source. Inside the retained add (pause point H8), the request is
/// still counted and the figure not settled.
#[test]
fn every_exit_of_an_admitted_request_releases_it_exactly_once() {
    let cases: Vec<(&str, Answer, bool)> = vec![
        ("lands", slice(SLICE), false),
        ("None", Answer::Nothing, false),
        ("short region", slice(SHORT), false),
        ("sub-header, unsealed", slice(8), false),
        ("empty slice", slice(0), false),
        ("sub-header, sealed", slice(8), true),
        ("retained after a seal", slice(SLICE), true),
    ];
    for (name, answer, seal_in_callback) in cases {
        let (memory, source) = grown(Vec::new());
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let observer = memory.observer();
        let answer = if seal_in_callback {
            let chain = memory.chain;
            run(
                move || {
                    let _ = chain.seal();
                },
                answer,
            )
        } else {
            answer
        };
        source.answers.lock().unwrap().push_back(answer);
        if seal_in_callback {
            hooks::set(Point::H8, move || {
                assert_eq!(
                    observer.chain.state.load(Ordering::SeqCst) >> 2,
                    1,
                    "the request is in progress during its retained add"
                );
                assert!(
                    !observer.retained_unlinked_bytes().settled,
                    "not settled before the retained add and the release"
                );
            });
        }
        let _ = setup.bytes(GROW);
        hooks::clear();
        assert_eq!(source.calls(), 1, "{name}: one request");
        assert_eq!(requests(&memory), 0, "{name}: released exactly once");
        if seal_in_callback {
            assert!(observer.retained_unlinked_bytes().settled, "{name}");
        }
    }
    #[cfg(panic = "unwind")]
    {
        let (memory, _) = grown(vec![Answer::Panic]);
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| setup.bytes(GROW)));
        assert!(unwound.is_err(), "the source panicked");
        assert_eq!(requests(&memory), 0, "panic: released during unwinding");
        assert!(setup.bytes(8).is_ok(), "the memory still places");
    }
}

/// A slice too small for a region header, 8 bytes or one that fails the
/// header's alignment, is refused with `MemoryExhausted { header, len }`
/// either way. Returned while the memory is unsealed, it is reported only in
/// that refusal: the retained figure stays 0. Returned to a request in
/// progress when a reentrant seal began, it is retained: the figure grows by
/// its length and is settled once the request ends.
#[test]
fn a_slice_too_small_for_a_header_is_retained_only_when_sealing_began_during_its_request() {
    let misaligned = HEADER + 3;
    for (len, misalign) in [(8, 0), (misaligned, 1)] {
        let refused = Err(StartupError::MemoryExhausted {
            requested: HEADER,
            remaining: len,
        });
        let (memory, _) = grown(vec![Answer::Slice { len, misalign }]);
        let (setup, _claim) = memory.share_for_setup().unwrap();
        assert_eq!(
            setup.bytes(GROW).map(|_| ()),
            refused,
            "unsealed, len={len}"
        );
        assert_eq!(
            memory.retained_unlinked_bytes(),
            retained(0, false),
            "unsealed: reported only in the refusal, len={len}"
        );

        let (memory, source) = grown(Vec::new());
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let chain = memory.chain;
        source.answers.lock().unwrap().push_back(run(
            move || {
                let _ = chain.seal();
            },
            Answer::Slice { len, misalign },
        ));
        assert_eq!(setup.bytes(GROW).map(|_| ()), refused, "sealed, len={len}");
        assert_eq!(
            memory.retained_unlinked_bytes(),
            retained(len, true),
            "sealed during the request: retained, len={len}"
        );
    }
}

/// A growth through a setup handle whose source callback samples
/// `accounting()` and then seals the memory by `path`: the growth is refused
/// with `RegionSealed` after one request; the slice is retained, not linked;
/// and `accounting()` afterwards equals the sample (and, for the explicit
/// path, so does the seal's report). The last-claim case grows through the
/// caller's handle, so the only setup's claim is the last. A path that only
/// set the flags, without sweeping the memory closed, would let the growth
/// link its region; the sample is taken before the seal, so that no report
/// completes the sweep for the path.
fn a_growth_whose_callback_seals_by(path: Path) {
    let (memory, source) = grown(Vec::new());
    let (setup, claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let (sample_tx, sample_rx) = mpsc::channel::<(MemoryAccounting, Option<MemoryReport>)>();
    let (placer, kept) = match path {
        Path::LastClaim => {
            let action = move || {
                let sample = observer.accounting();
                setup.note_runtime_started();
                drop(claim);
                sample_tx.send((sample, None)).unwrap();
            };
            source
                .answers
                .lock()
                .unwrap()
                .push_back(run(action, slice(SLICE)));
            (memory, None)
        }
        Path::Explicit => {
            let mut caller = Some(memory);
            let action = move || {
                let sample = observer.accounting();
                let report = caller.take().unwrap().seal();
                sample_tx.send((sample, Some(report))).unwrap();
            };
            source
                .answers
                .lock()
                .unwrap()
                .push_back(run(action, slice(SLICE)));
            (setup, Some(claim))
        }
        Path::Group => {
            let mut link = Some(setup.reserve_group_link().unwrap());
            let action = move || {
                let sample = observer.accounting();
                let mut group = GroupSeal::new();
                group.add(link.take().unwrap());
                drop(group);
                sample_tx.send((sample, None)).unwrap();
            };
            source
                .answers
                .lock()
                .unwrap()
                .push_back(run(action, slice(SLICE)));
            (setup, Some(claim))
        }
    };
    assert_eq!(
        placer.bytes(GROW).map(|_| ()),
        Err(StartupError::RegionSealed),
        "{path:?}: refused"
    );
    drop(kept);
    let (sample, report) = sample_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(source.calls(), 1, "{path:?}: one request");
    assert_eq!(observer.accounting(), sample, "{path:?}: figures fixed");
    if let Some(report) = report {
        assert_eq!(report, report_of(sample), "{path:?}: the report");
    }
    assert_eq!(
        observer.retained_unlinked_bytes(),
        retained(SLICE, true),
        "{path:?}: the slice is retained"
    );
}

/// TB1: the caller's `seal`, from inside a growth's source callback.
#[test]
fn a_growth_whose_callback_seals_the_memory_explicitly_is_refused_and_retains_its_slice() {
    a_growth_whose_callback_seals_by(Path::Explicit);
}

/// TB2: a group return's seal, from inside a growth's source callback.
#[test]
fn a_growth_whose_callback_runs_a_group_seal_is_refused_and_retains_its_slice() {
    a_growth_whose_callback_seals_by(Path::Group);
}

/// TB3: the last claim's seal after a runtime entry, from inside a growth's
/// source callback.
#[test]
fn a_growth_whose_callback_ends_the_last_setup_is_refused_and_retains_its_slice() {
    a_growth_whose_callback_seals_by(Path::LastClaim);
}

/// After a runtime entry on the same thread, a caller-handle placement that
/// fits the current region is refused with `RegionSealed`, and a setup handle
/// still places. This is the ordered case only: nothing here orders a fitting
/// caller-handle placement with a runtime entry on another thread.
#[test]
fn a_runtime_entry_on_the_same_thread_refuses_a_fitting_caller_placement() {
    let memory = fixed();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    setup.note_runtime_started();
    assert_eq!(memory.bytes(8).err(), Some(StartupError::RegionSealed));
    assert!(setup.bytes(8).is_ok());
    assert!(!sealed(&memory));
}

/// An observer taken before `seal(self)` stays usable after it: its
/// `accounting()` equals the report, its retained figure is the slice a
/// reentrant seal left unlinked, settled, and its `Debug` shows `sealed: true`
/// with the report's figures. It is `Copy`, `Send` and `Sync`.
#[test]
fn an_observer_taken_before_seal_reports_the_final_figures_and_retained_bytes_after_it() {
    fn shareable<T: Copy + Send + Sync>() {}
    shareable::<MemoryObserver>();
    let (memory, source) = grown(Vec::new());
    let observer = memory.observer();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let (report_tx, report_rx) = mpsc::channel();
    let mut caller = Some(memory);
    source.answers.lock().unwrap().push_back(run(
        move || report_tx.send(caller.take().unwrap().seal()).unwrap(),
        slice(SLICE),
    ));
    assert_eq!(setup.bytes(GROW).err(), Some(StartupError::RegionSealed));
    let report = report_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(report_of(observer.accounting()), report);
    assert_eq!(observer.retained_unlinked_bytes(), retained(SLICE, true));
    assert_eq!(
        format!("{observer:?}"),
        format!(
            "MemoryObserver {{ regions: {}, capacity: {}, used: {}, sealed: true }}",
            report.regions, report.capacity, report.used
        )
    );
}

/// A growth whose callback makes a nested growth on the same memory, whose
/// own callback seals it: both are refused with `RegionSealed`, and the
/// retained figure is the sum of both slices, settled.
#[test]
fn nested_growths_across_a_reentrant_seal_are_both_refused_and_both_retained() {
    let (memory, source) = grown(Vec::new());
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let (inner_tx, inner_rx) = mpsc::channel();
    let (nested, nested_claim) = memory.share_for_setup().unwrap();
    let mut caller = Some(memory);
    let inner = move || {
        let result = nested.bytes(GROW).map(|_| ());
        drop(nested_claim);
        inner_tx.send(result).unwrap();
    };
    source.answers.lock().unwrap().extend([
        run(inner, slice(SLICE + 64)),
        run(
            move || {
                let _ = caller.take().unwrap().seal();
            },
            slice(SLICE),
        ),
    ]);
    assert_eq!(setup.bytes(GROW).err(), Some(StartupError::RegionSealed));
    assert_eq!(
        inner_rx.recv_timeout(WAIT).unwrap(),
        Err(StartupError::RegionSealed)
    );
    assert_eq!(source.calls(), 2);
    assert_eq!(
        observer.retained_unlinked_bytes(),
        retained(2 * SLICE + 64, true)
    );
}

/// A seal that completes between a growth's walk and its admission (pause
/// point H2) refuses the growth with `RegionSealed` before any request: the
/// admission reads the sealed state.
#[test]
fn a_seal_between_the_walk_and_the_admission_refuses_with_no_request() {
    let (memory, source) = grown(vec![slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let chain = memory.chain;
    hooks::set(Point::H2, move || {
        let _ = chain.seal();
    });
    assert_eq!(setup.bytes(GROW).err(), Some(StartupError::RegionSealed));
    assert!(!hooks::pending(Point::H2), "the hook ran");
    assert_eq!(source.calls(), 0, "no request after the seal");
    assert_eq!(requests(&memory), 0);
}

/// A runtime entry between a caller-handle growth's walk and its admission
/// (H2), with another setup still alive, refuses the growth with
/// `RegionSealed` and no request, and seals nothing: the setup's own handle
/// then grows the memory, and the figures change.
#[test]
fn a_runtime_entry_before_the_admission_refuses_the_caller_handle_with_no_request() {
    let (memory, source) = grown(vec![slice(SLICE), slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let (entering, _entering_claim) = memory.share_for_setup().unwrap();
    hooks::set(Point::H2, move || entering.note_runtime_started());
    assert_eq!(memory.bytes(GROW).err(), Some(StartupError::RegionSealed));
    assert_eq!(source.calls(), 0, "no request after the runtime entry");
    let before = memory.accounting();
    assert!(setup.bytes(GROW).is_ok(), "a setup handle still grows");
    assert_eq!(source.calls(), 1);
    assert_ne!(memory.accounting(), before, "no seal was observed");
    assert!(!sealed(&memory));
}

/// A seal that completes after a placement's early check (H1) refuses a
/// zero-size placement and over-aligned ones through the frozen cursor, and
/// changes no figure.
#[test]
fn zero_size_and_over_aligned_placements_against_a_frozen_cursor_are_refused() {
    for (count, alignment) in [(0, 1), (0, 64), (8, 64)] {
        let memory = fixed();
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let chain = memory.chain;
        let (report_tx, report_rx) = mpsc::channel();
        hooks::set(Point::H1, move || report_tx.send(chain.seal()).unwrap());
        assert_eq!(
            setup.aligned_bytes(count, alignment).err(),
            Some(StartupError::RegionSealed),
            "count={count} alignment={alignment}"
        );
        let report = report_rx.recv_timeout(WAIT).unwrap();
        assert_eq!(
            memory.accounting(),
            report,
            "count={count} alignment={alignment}"
        );
    }
}

/// `Debug` taken while a seal call is between its `SEALED` write and its
/// sweep (H5) prints `sealed: true` with the final figures: those the seal
/// call returns.
#[test]
fn debug_during_a_seal_prints_sealed_only_with_the_final_figures() {
    let memory = fixed();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let _ = setup.bytes(40).unwrap();
    let (text_tx, text_rx) = mpsc::channel();
    let observer = memory.observer();
    hooks::set(Point::H5, move || {
        text_tx.send(format!("{observer:?}")).unwrap();
    });
    let figures = memory.chain.seal();
    let text: String = text_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(
        text,
        format!(
            "MemoryObserver {{ regions: {}, capacity: {}, used: {}, sealed: true }}",
            figures.regions, figures.capacity, figures.used
        )
    );
}

/// The retained add comes before its request's release, so `settled` never
/// precedes the figure: inside the add (H8) the request is still counted and
/// the observer reads `{0, settled: false}`; afterwards it reads the slice's
/// length, settled.
#[test]
fn a_retained_add_precedes_its_release_so_settled_never_precedes_the_figure() {
    let (memory, source) = grown(Vec::new());
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let chain = memory.chain;
    source.answers.lock().unwrap().push_back(run(
        move || {
            let _ = chain.seal();
        },
        slice(SLICE),
    ));
    let (seen_tx, seen_rx) = mpsc::channel();
    hooks::set(Point::H8, move || {
        seen_tx.send(observer.retained_unlinked_bytes()).unwrap();
    });
    assert_eq!(setup.bytes(GROW).err(), Some(StartupError::RegionSealed));
    assert_eq!(seen_rx.recv_timeout(WAIT).unwrap(), retained(0, false));
    assert_eq!(observer.retained_unlinked_bytes(), retained(SLICE, true));
}

/// A source callback that seals the memory and then panics, under `catch_unwind`:
/// the seal completes and reports, the request is released during unwinding,
/// nothing is linked or retained for it, the figures stay the seal's report,
/// and the memory refuses later placements.
#[cfg(panic = "unwind")]
#[test]
fn a_callback_that_seals_and_then_panics_leaves_the_seals_figures() {
    let (memory, source) = grown(Vec::new());
    let observer = memory.observer();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let (report_tx, report_rx) = mpsc::channel();
    let mut caller = Some(memory);
    source.answers.lock().unwrap().push_back(run(
        move || report_tx.send(caller.take().unwrap().seal()).unwrap(),
        Answer::Panic,
    ));
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| setup.bytes(GROW)));
    assert!(unwound.is_err());
    let report = report_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(observer.chain.state.load(Ordering::SeqCst) >> 2, 0);
    assert_eq!(report_of(observer.accounting()), report);
    assert_eq!(observer.retained_unlinked_bytes(), retained(0, true));
    assert_eq!(setup.bytes(8).err(), Some(StartupError::RegionSealed));
}

/// A source callback that seals the memory three times, by each path, before
/// it returns a slice: the growth is refused with `RegionSealed`, every later
/// figure equals the first seal's report, and the slice is retained once.
#[test]
fn a_callback_that_reseals_by_every_path_leaves_the_first_seals_figures() {
    let (memory, source) = grown(Vec::new());
    let observer = memory.observer();
    let (setup, setup_claim) = memory.share_for_setup().unwrap();
    let (other, other_claim) = memory.share_for_setup().unwrap();
    let link = other.reserve_group_link().unwrap();
    // The placing setup's claim ends first, so `other`'s is the last.
    drop(setup_claim);
    let (report_tx, report_rx) = mpsc::channel();
    let mut caller = Some(memory);
    let mut parts = Some((other, other_claim, link));
    source.answers.lock().unwrap().push_back(run(
        move || {
            let report = caller.take().unwrap().seal();
            let (other, other_claim, link) = parts.take().unwrap();
            let mut group = GroupSeal::new();
            group.add(link);
            drop(group);
            other.note_runtime_started();
            drop(other_claim);
            report_tx.send(report).unwrap();
        },
        slice(SLICE),
    ));
    assert_eq!(setup.bytes(GROW).err(), Some(StartupError::RegionSealed));
    let report = report_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(report_of(observer.accounting()), report);
    assert_eq!(observer.retained_unlinked_bytes(), retained(SLICE, true));
}

/// Q's growth is admitted and parks before its source call (H3); the caller
/// seals to completion. Before any seal the retained figure is `{0, settled:
/// false}`, and while Q is parked after the seal it is still `{0, false}`.
/// Released, Q calls the source once (a late start), its link meets the
/// closed tail and it is refused with `RegionSealed`; the figure is then the
/// slice's length, settled, and `accounting()` equals the seal's report.
#[test]
fn a_request_admitted_before_a_seal_starts_late_and_its_slice_is_retained() {
    let (memory, source) = grown(vec![slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    assert_eq!(observer.retained_unlinked_bytes(), retained(0, false));
    let (park, parked) = rendezvous();
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H3, park.hook());
            setup.bytes(GROW).map(|_| ())
        });
        parked.wait();
        let report = memory.seal();
        assert_eq!(observer.retained_unlinked_bytes(), retained(0, false));
        assert_eq!(source.calls(), 0, "Q has not called yet");
        parked.release();
        assert_eq!(q.join().unwrap(), Err(StartupError::RegionSealed));
        assert_eq!(source.calls(), 1, "a late start");
        assert_eq!(observer.retained_unlinked_bytes(), retained(SLICE, true));
        assert_eq!(report_of(observer.accounting()), report);
    });
}

/// Q's placement parks after its deciding compare-exchange (H4): the bump on
/// the first region, or, growing, the link of its region before the advance.
/// The caller seals to completion; the report counts Q's bytes. Q then
/// returns `Ok`, and `accounting()` still equals the report.
#[test]
fn a_placement_decided_before_a_seal_returns_after_it_and_is_counted() {
    for grow in [false, true] {
        let (memory, _) = grown(vec![slice(SLICE)]);
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let observer = memory.observer();
        let size = if grow { GROW } else { 16 };
        let before = observer.accounting();
        let (park, parked) = rendezvous();
        let setup = &setup;
        std::thread::scope(|scope| {
            let q = scope.spawn(move || {
                hooks::set(Point::H4, park.hook());
                setup.bytes(size).map(|bytes| bytes.len())
            });
            parked.wait();
            let report = memory.seal();
            assert!(
                report.used >= before.used + size,
                "grow={grow}: the report counts Q's bytes"
            );
            parked.release();
            assert_eq!(q.join().unwrap(), Ok(size), "grow={grow}");
            assert_eq!(report_of(observer.accounting()), report, "grow={grow}");
            assert_eq!(observer.retained_unlinked_bytes(), retained(0, true));
        });
    }
}

/// Q's growth parks right after linking its region (H4), before it returns.
/// Another placement that no earlier region can hold then lands in Q's region
/// after Q's own range: Q's bytes were reserved before the region was linked,
/// at the first offset after the header. A region linked before its
/// placement's bytes were reserved would give those bytes to the other
/// placement instead.
#[test]
fn a_growth_reserves_its_bytes_before_another_thread_can_reach_its_region() {
    let (memory, source) = grown(vec![slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    // Fill the first region exactly, so the other placement must use Q's.
    let left = FIRST - memory.accounting().used;
    let _ = setup.bytes(left).unwrap();
    assert_eq!(memory.accounting().used, FIRST);
    let (park, parked) = rendezvous();
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H4, park.hook());
            setup.bytes(GROW).map(|bytes| bytes.as_ptr() as usize)
        });
        parked.wait();
        let other = setup.bytes(64).map(|bytes| bytes.as_ptr() as usize);
        parked.release();
        let q_at = q.join().unwrap().unwrap();
        let (start, _) = *source.returned().first().unwrap();
        assert_eq!(q_at, start + HEADER, "Q lands first in its own region");
        assert_eq!(other, Ok(q_at + GROW), "the other placement lands after Q");
    });
}

/// Q's growth is admitted and parks before its call (H3). The sealer parks
/// after its `SEALED` write (H5) and, from there, releases Q, whose source
/// returns a short region: Q links it, since the tail is not closed yet, and
/// is refused with `MemoryExhausted`. The seal's report then counts that
/// region, which a refused placement linked before sealing completed.
#[test]
fn a_short_region_linked_while_a_seal_is_in_progress_is_counted_and_its_placement_refused() {
    let (memory, _) = grown(vec![slice(SHORT)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let before = observer.accounting();
    let (park, parked) = rendezvous();
    let (done_tx, done_rx) = done();
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H3, park.hook());
            let result = setup.bytes(GROW).map(|_| ());
            done_tx.send(()).unwrap();
            result
        });
        parked.wait();
        hooks::set(Point::H5, move || {
            parked.release();
            wait_done(&done_rx);
        });
        let figures = memory.chain.seal();
        assert!(matches!(
            q.join().unwrap(),
            Err(StartupError::MemoryExhausted {
                requested: GROW,
                ..
            })
        ));
        assert_eq!(
            figures.regions,
            before.regions + 1,
            "the short region is linked"
        );
        assert_eq!(figures.capacity, before.capacity + SHORT);
        assert_eq!(observer.accounting(), figures);
        assert_eq!(observer.retained_unlinked_bytes(), retained(0, true));
    });
}

/// The sealer parks after its `SEALED` write (H5), before its sweep, while Q's
/// growth has read the unsealed state and parks before its admission
/// compare-exchange (`Admit`). Released from the sealer's hook, Q's exchange
/// fails, it re-reads the sealed state and is refused with `RegionSealed`
/// before any request, although the tail is still open.
#[test]
fn an_admission_that_read_the_state_before_a_seal_is_refused_by_its_exchange() {
    let (memory, source) = grown(vec![slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let (park, parked) = rendezvous();
    let (done_tx, done_rx) = done();
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::Admit, park.hook());
            let result = setup.bytes(GROW).map(|_| ());
            done_tx.send(()).unwrap();
            result
        });
        parked.wait();
        let chain = memory.chain;
        hooks::set(Point::H5, move || {
            assert!(chain.walk().is_some(), "the tail is still open here");
            parked.release();
            wait_done(&done_rx);
        });
        let _ = memory.chain.seal();
        assert_eq!(q.join().unwrap(), Err(StartupError::RegionSealed));
        assert_eq!(source.calls(), 0, "no request");
    });
}

/// Q's growth parks after its source call returned (H9), before the returned
/// slice is handled; the caller seals to completion, and the retained figure
/// reads `{0, settled: false}`. Released, Q is refused (`RegionSealed` for a
/// usable slice, `MemoryExhausted` for one too small for a header), the slice
/// is retained, the figure settles at its length, and `accounting()` equals
/// the report.
#[test]
fn a_slice_returned_before_a_seal_and_handled_after_it_is_retained() {
    for len in [SLICE, 8] {
        let (memory, _) = grown(vec![slice(len)]);
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let observer = memory.observer();
        let (park, parked) = rendezvous();
        let setup = &setup;
        std::thread::scope(|scope| {
            let q = scope.spawn(move || {
                hooks::set(Point::H9, park.hook());
                setup.bytes(GROW).map(|_| ())
            });
            parked.wait();
            let report = memory.seal();
            assert_eq!(observer.retained_unlinked_bytes(), retained(0, false));
            parked.release();
            let expected = if len == SLICE {
                StartupError::RegionSealed
            } else {
                StartupError::MemoryExhausted {
                    requested: HEADER,
                    remaining: len,
                }
            };
            assert_eq!(q.join().unwrap(), Err(expected), "len={len}");
            assert_eq!(observer.retained_unlinked_bytes(), retained(len, true));
            assert_eq!(report_of(observer.accounting()), report, "len={len}");
        });
    }
}

/// How a report is taken, for the walk-restart tests.
#[derive(Clone, Copy, Debug)]
enum Report {
    Accounting,
    Observer,
    Debug,
}

/// A report's text, so the three kinds compare alike.
fn take_report(memory: &StartupMemory, kind: Report) -> String {
    let figures = match kind {
        Report::Accounting => memory.accounting(),
        Report::Observer => memory.observer().accounting(),
        Report::Debug => return format!("{memory:?}"),
    };
    format!(
        "regions: {}, capacity: {}, used: {}",
        figures.regions, figures.capacity, figures.used
    )
}

/// A report walks the first region and parks there (H10), before reading its
/// `next`. Another thread places 16 bytes in that first region and seals to
/// completion. The report resumes and meets the seal: a closed tail (one
/// region) or a frozen cursor (a short region linked after the first, which
/// stays current). It restarts as the seal's sweep and gives the final
/// figures, with `sealed: true` in `Debug`; returning its partial walk would
/// give the first region's figures from before the 16 bytes. In the frozen
/// variant the tail is closed too, so a walk that went past the frozen cursor
/// would still restart at the tail; the next test has the frozen cursor alone.
#[test]
fn a_report_that_meets_a_seal_while_walking_restarts_and_gives_the_final_figures() {
    for frozen in [false, true] {
        for kind in [Report::Accounting, Report::Observer, Report::Debug] {
            let (memory, _) = grown(vec![slice(SHORT)]);
            let (setup, _claim) = memory.share_for_setup().unwrap();
            if frozen {
                assert!(matches!(
                    setup.bytes(GROW),
                    Err(StartupError::MemoryExhausted { .. })
                ));
                assert_eq!(memory.accounting().regions, 2);
            }
            let (park, parked) = rendezvous();
            let reporter = &memory;
            std::thread::scope(|scope| {
                let a = scope.spawn(move || {
                    hooks::set(Point::H10, park.hook());
                    take_report(reporter, kind)
                });
                parked.wait();
                let _ = setup.bytes(16).unwrap();
                let _ = setup.chain.seal();
                parked.release();
                let seen = a.join().unwrap();
                assert_eq!(
                    seen,
                    take_report(&memory, kind),
                    "frozen={frozen} {kind:?}: the final figures"
                );
                if let Report::Debug = kind {
                    assert!(seen.ends_with("sealed: true }"), "{seen}");
                }
            });
        }
    }
}

/// The frozen-cursor trigger alone. As in the frozen variant above, a report
/// walks the first of two regions and parks there (H10), and 16 bytes are
/// then placed in that first region. A sealer thread then seals and parks
/// at the open tail before its close (H7): every cursor is frozen and the
/// tail is still open. The report resumes and meets only the frozen second
/// cursor. It restarts as the seal's sweep, closes the tail itself and gives
/// the final figures, with `sealed: true` in `Debug`; a walk that went past
/// the frozen cursor would end at the open tail with the first region's
/// figures from before the 16 bytes. Released, the sealer's close fails and
/// it reports the same figures.
#[test]
fn a_report_that_meets_a_frozen_cursor_at_an_open_tail_restarts_and_gives_the_final_figures() {
    for kind in [Report::Accounting, Report::Observer, Report::Debug] {
        let (memory, source) = grown(vec![slice(SHORT)]);
        let (setup, _claim) = memory.share_for_setup().unwrap();
        assert!(matches!(
            setup.bytes(GROW),
            Err(StartupError::MemoryExhausted { .. })
        ));
        assert_eq!(memory.accounting().regions, 2);
        let (short_start, short_len) = *source.returned().first().unwrap();
        let (report_park, report_parked) = rendezvous();
        let (seal_park, seal_parked) = rendezvous();
        let chain = memory.chain;
        let reporter = &memory;
        std::thread::scope(|scope| {
            let a = scope.spawn(move || {
                hooks::set(Point::H10, report_park.hook());
                take_report(reporter, kind)
            });
            report_parked.wait();
            let placed = setup.bytes(16).unwrap().as_ptr() as usize;
            assert!(
                !(short_start..short_start + short_len).contains(&placed),
                "the 16 bytes land in the first region"
            );
            let s = scope.spawn(move || {
                hooks::set(Point::H7, seal_park.hook());
                chain.seal()
            });
            seal_parked.wait();
            report_parked.release();
            let seen = a.join().unwrap();
            seal_parked.release();
            let sealer = report_of(s.join().unwrap());
            assert_eq!(
                seen,
                take_report(&memory, kind),
                "{kind:?}: the final figures"
            );
            if let Report::Debug = kind {
                assert!(seen.ends_with("sealed: true }"), "{seen}");
            }
            assert_eq!(
                sealer,
                report_of(memory.accounting()),
                "{kind:?}: the sealer's report"
            );
        });
    }
}

/// Two seal calls on one memory: S parks after its `SEALED` write (H5), and
/// meanwhile `second` seals to completion by another path and gives its
/// figures. Q, through `q_handle`, had passed its early check (H1) before
/// both; released, it is refused through the frozen cursor. S then completes,
/// and both calls report the same figures.
fn a_second_seal_while_a_first_is_in_progress(
    q_handle: &StartupMemory,
    chain: &'static Chain,
    second: impl FnOnce() -> MemoryReport,
) {
    let (q_park, q_parked) = rendezvous();
    let (s_park, s_parked) = rendezvous();
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H1, q_park.hook());
            q_handle.bytes(8).map(|_| ())
        });
        q_parked.wait();
        let s = scope.spawn(move || {
            hooks::set(Point::H5, s_park.hook());
            chain.seal()
        });
        s_parked.wait();
        let second = second();
        q_parked.release();
        assert_eq!(q.join().unwrap(), Err(StartupError::RegionSealed));
        s_parked.release();
        assert_eq!(report_of(s.join().unwrap()), second);
    });
}

/// The second path is the caller's `seal`, compared by its own report alone
/// (a report taken by `accounting()` here would complete the sweep itself);
/// Q places through a setup handle.
#[test]
fn an_explicit_seal_completes_while_another_is_in_progress_and_both_report_alike() {
    let memory = fixed();
    let (q_setup, _q_claim) = memory.share_for_setup().unwrap();
    let _ = q_setup.bytes(24).unwrap();
    let chain = memory.chain;
    a_second_seal_while_a_first_is_in_progress(&q_setup, chain, move || memory.seal());
}

/// The second path is the last claim after a runtime entry; Q places through
/// the caller's handle, whose early check passed before that entry.
#[test]
fn a_last_claim_seal_completes_while_another_is_in_progress_and_both_report_alike() {
    let memory = fixed();
    let (last, last_claim) = memory.share_for_setup().unwrap();
    let _ = last.bytes(24).unwrap();
    let observer = memory.observer();
    a_second_seal_while_a_first_is_in_progress(&memory, memory.chain, move || {
        last.note_runtime_started();
        drop(last_claim);
        report_of(observer.accounting())
    });
}

/// Each seal path fixes the figures when it returns: Q's growth is admitted
/// and parks before its call (H3); the memory is sealed by `path`, and right
/// after that returns the figures are read by a report that must find every
/// cursor frozen and the tail closed, so that it only loads them
/// (`hooks::loads_only`). A path that returned before its sweep finished
/// fails there; a report that helps would finish the sweep itself. Released,
/// Q is refused with `RegionSealed`, its slice is retained, and the figures
/// are unchanged. For the last claim, Q grows through the caller's handle,
/// admitted before the runtime entry.
#[test]
fn every_seal_path_fixes_the_figures_when_it_returns() {
    for path in [Path::Explicit, Path::Group, Path::LastClaim] {
        let (memory, _) = grown(vec![slice(SLICE)]);
        let observer = memory.observer();
        let (setup, claim) = memory.share_for_setup().unwrap();
        let link = setup.reserve_group_link().unwrap();
        let (park, parked) = rendezvous();
        let (q_handle, seal): (&StartupMemory, Box<dyn FnOnce() + '_>) = match path {
            Path::Explicit => (
                &setup,
                Box::new(move || {
                    let _ = memory.seal();
                }),
            ),
            Path::Group => (
                &setup,
                Box::new(move || {
                    let mut group = GroupSeal::new();
                    group.add(link);
                    drop(group);
                }),
            ),
            Path::LastClaim => {
                let leaked: &'static StartupMemory = Box::leak(Box::new(memory));
                let entering = &setup;
                (
                    leaked,
                    Box::new(move || {
                        entering.note_runtime_started();
                        drop(claim);
                    }),
                )
            }
        };
        std::thread::scope(|scope| {
            let q = scope.spawn(move || {
                hooks::set(Point::H3, park.hook());
                q_handle.bytes(GROW).map(|_| ())
            });
            parked.wait();
            seal();
            let (fixed, loads_only) = hooks::loads_only(|| observer.accounting());
            assert!(
                loads_only,
                "{path:?}: every cursor is frozen and the tail closed when the path returns"
            );
            parked.release();
            assert_eq!(
                q.join().unwrap(),
                Err(StartupError::RegionSealed),
                "{path:?}"
            );
            assert_eq!(observer.accounting(), fixed, "{path:?}: unchanged");
            assert_eq!(
                observer.retained_unlinked_bytes(),
                retained(SLICE, true),
                "{path:?}"
            );
        });
    }
}

/// A request released while a seal is in progress: Q's growth is admitted and
/// parks before its call (H3); the sealer parks after its `SEALED` write (H5)
/// and releases Q, whose source returns `None`. Q is refused with
/// `MemoryExhausted`, its request ends with nothing retained, and once the
/// seal completes the retained figure is `{0, settled: true}`.
#[test]
fn a_request_released_while_a_seal_is_in_progress_leaves_nothing_retained() {
    let (memory, _) = grown(vec![Answer::Nothing]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let (park, parked) = rendezvous();
    let (done_tx, done_rx) = done();
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H3, park.hook());
            let result = setup.bytes(GROW).map(|_| ());
            done_tx.send(()).unwrap();
            result
        });
        parked.wait();
        hooks::set(Point::H5, move || {
            parked.release();
            wait_done(&done_rx);
        });
        let figures = memory.chain.seal();
        assert!(matches!(
            q.join().unwrap(),
            Err(StartupError::MemoryExhausted {
                requested: GROW,
                ..
            })
        ));
        assert_eq!(observer.accounting(), figures);
        assert_eq!(observer.retained_unlinked_bytes(), retained(0, true));
    });
}

/// Q's source callback is running when another thread seals the memory to
/// completion; the seal does not wait for it. Q's callback then panics: its
/// request is released during unwinding, nothing is linked or retained, the
/// figures stay the seal's report, and the retained figure settles at 0.
#[cfg(panic = "unwind")]
#[test]
fn a_callback_running_across_a_seal_that_then_panics_changes_no_figure() {
    let (memory, source) = grown(Vec::new());
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let (park, parked) = rendezvous();
    source
        .answers
        .lock()
        .unwrap()
        .push_back(run(move || park.park(), Answer::Panic));
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| setup.bytes(GROW))).is_err()
        });
        parked.wait();
        let report = memory.seal();
        assert_eq!(observer.retained_unlinked_bytes(), retained(0, false));
        parked.release();
        assert!(q.join().unwrap(), "Q's callback panicked");
        assert_eq!(report_of(observer.accounting()), report);
        assert_eq!(observer.retained_unlinked_bytes(), retained(0, true));
    });
}

/// The run-time refusal of placements in progress at sealing keeps their
/// in-progress duties (`req~ssr-mode-backstop~1`, as the seal's in-progress
/// rules change its "change nothing"). Two growths are admitted and park
/// before their calls (H3). The sealer parks after its `SEALED` write (H5)
/// and releases the first, whose short region is linked before the close: it
/// is refused with `MemoryExhausted`, and the region is in the seal's figures.
/// After the seal returns, the second is released: its slice meets the
/// closed tail, it is refused with `RegionSealed`, and the slice is retained
/// and reported apart from the linked figures. Both refusals are named errors.
#[test]
fn refused_placements_in_progress_at_sealing_keep_their_linked_regions_and_retained_slices() {
    let (memory, _) = grown(vec![slice(SHORT), slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let observer = memory.observer();
    let before = observer.accounting();
    let (park1, parked1) = rendezvous();
    let (park2, parked2) = rendezvous();
    let (done_tx, done_rx) = done();
    let setup = &setup;
    std::thread::scope(|scope| {
        let first = scope.spawn(move || {
            hooks::set(Point::H3, park1.hook());
            let result = setup.bytes(GROW).map(|_| ());
            done_tx.send(()).unwrap();
            result
        });
        parked1.wait();
        let second = scope.spawn(move || {
            hooks::set(Point::H3, park2.hook());
            setup.bytes(GROW).map(|_| ())
        });
        parked2.wait();
        hooks::set(Point::H5, move || {
            parked1.release();
            wait_done(&done_rx);
        });
        let figures = memory.chain.seal();
        assert!(matches!(
            first.join().unwrap(),
            Err(StartupError::MemoryExhausted {
                requested: GROW,
                ..
            })
        ));
        assert_eq!(
            figures.regions,
            before.regions + 1,
            "linked before completion"
        );
        assert_eq!(observer.retained_unlinked_bytes(), retained(0, false));
        parked2.release();
        assert_eq!(second.join().unwrap(), Err(StartupError::RegionSealed));
        assert_eq!(
            observer.accounting(),
            figures,
            "the linked figures stay fixed"
        );
        assert_eq!(observer.retained_unlinked_bytes(), retained(SLICE, true));
    });
}

/// A thread refused because the seal had begun reads the sealed state at its
/// next check. Q passed its early check (H1), the caller sealed, and Q is
/// refused through the frozen cursor; or Q's growth was admitted and parked
/// (H3), the caller sealed, and Q is refused at the closed tail. Either way
/// Q's next `past_initialization()` is true, a new placement is refused, and
/// Q's `Debug` shows `sealed: true`.
#[test]
fn a_thread_refused_by_a_frozen_cursor_or_a_closed_tail_then_reads_the_memory_sealed() {
    for point in [Point::H1, Point::H3] {
        let (memory, _) = grown(vec![slice(SLICE)]);
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let size = if point == Point::H1 { 8 } else { GROW };
        let (park, parked) = rendezvous();
        let setup = &setup;
        std::thread::scope(|scope| {
            let q = scope.spawn(move || {
                hooks::set(point, park.hook());
                let refused = setup.bytes(size).err();
                (
                    refused,
                    setup.past_initialization(),
                    setup.bytes(1).err(),
                    format!("{setup:?}"),
                )
            });
            parked.wait();
            let _ = memory.seal();
            parked.release();
            let (refused, past, next, text) = q.join().unwrap();
            assert_eq!(refused, Some(StartupError::RegionSealed), "{point:?}");
            assert!(past, "{point:?}: the next state read sees the seal");
            assert_eq!(next, Some(StartupError::RegionSealed), "{point:?}");
            assert!(text.ends_with("sealed: true }"), "{point:?}: {text}");
        });
    }
}

/// TR-after-seal: a seal that completes between a setup's early check and
/// its recording (HS1) refuses the setup with `RegionSealed`, and records
/// nothing.
#[test]
fn a_seal_between_a_setups_check_and_its_recording_refuses_it() {
    let memory = fixed();
    let chain = memory.chain;
    hooks::set(Point::HS1, move || {
        let _ = chain.seal();
    });
    assert_eq!(
        memory.share_for_setup().err(),
        Some(StartupError::RegionSealed)
    );
    assert_eq!(memory.chain.setups.load(Ordering::SeqCst) >> 2, 0);
}

/// TR-mid-seal: inside a seal call, between its `S_CLOSED` and `SEALED`
/// writes (HS3), the caller's handle starts a setup and is refused with
/// `RegionSealed`; the refusal has written `SEALED` already; a caller-handle
/// placement is refused; and `accounting()` there already gives the final
/// figures. After the seal returns, `accounting()` equals its figures.
#[test]
fn a_setup_refused_inside_a_seal_call_seals_the_memory_and_reports_its_final_figures() {
    let memory = fixed();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let _ = setup.bytes(40).unwrap();
    let caller: &'static StartupMemory = Box::leak(Box::new(memory));
    let (seen_tx, seen_rx) = mpsc::channel();
    hooks::set(Point::HS3, move || {
        let refused = caller.share_for_setup().err();
        let sealed_now = sealed(caller);
        let placement = caller.bytes(1).err();
        seen_tx
            .send((refused, sealed_now, placement, caller.accounting()))
            .unwrap();
    });
    let figures = setup.chain.seal();
    let (refused, sealed_now, placement, inside) = seen_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(refused, Some(StartupError::RegionSealed));
    assert!(sealed_now, "the refusal wrote SEALED");
    assert_eq!(placement, Some(StartupError::RegionSealed));
    assert_eq!(inside, figures, "final figures inside the seal call");
    assert_eq!(caller.accounting(), figures);
}

/// A setup that passed its early check parks (HS1) while a seal call parks
/// between its `S_CLOSED` and `SEALED` writes (HS3). From the sealer's hook:
/// in order (i), the setup resumes and is refused with `RegionSealed`, its
/// refusal writing `SEALED`; then `accounting()` completes the seal's sweep,
/// and the seal call later reports those same figures. In order (ii),
/// `accounting()` runs first, then the setup resumes and is refused.
#[test]
fn a_setup_between_a_seals_two_writes_is_refused_in_either_order() {
    for accounting_first in [false, true] {
        let memory = fixed();
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let _ = setup.bytes(40).unwrap();
        let (park, parked) = rendezvous();
        let (done_tx, done_rx) = done();
        let (figures_tx, figures_rx) = mpsc::channel();
        let caller = &memory;
        std::thread::scope(|scope| {
            let q = scope.spawn(move || {
                hooks::set(Point::HS1, park.hook());
                let result = caller.share_for_setup().err();
                done_tx.send(()).unwrap();
                result
            });
            parked.wait();
            let observer = memory.observer();
            hooks::set(Point::HS3, move || {
                if accounting_first {
                    figures_tx.send(observer.accounting()).unwrap();
                }
                parked.release();
                wait_done(&done_rx);
                if !accounting_first {
                    figures_tx.send(observer.accounting()).unwrap();
                }
            });
            let figures = setup.chain.seal();
            assert_eq!(
                q.join().unwrap(),
                Some(StartupError::RegionSealed),
                "accounting_first={accounting_first}"
            );
            let in_hook = figures_rx.recv_timeout(WAIT).unwrap();
            if !accounting_first {
                assert_eq!(in_hook, figures, "the helper-completed seal's figures");
            }
            assert_eq!(memory.accounting(), figures);
        });
    }
}

/// A seal started by a refused setup's helping `SEALED` write is completed
/// only by a sweep: the helper writes `SEALED` and sweeps nothing. A setup
/// parks after its early check (HS1); a seal call parks between its two
/// writes (HS3) and lets the setup resume: it is refused and writes
/// `SEALED`, while no cursor is frozen and the tail is open. The seal call's
/// own sweep then freezes and closes the memory.
#[test]
fn a_seal_a_refused_setup_started_is_completed_by_the_sealers_own_sweep() {
    let memory = fixed();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let (park, parked) = rendezvous();
    let (done_tx, done_rx) = done();
    let (seen_tx, seen_rx) = mpsc::channel();
    let caller = &memory;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::HS1, park.hook());
            let result = caller.share_for_setup().err();
            done_tx.send(()).unwrap();
            result
        });
        parked.wait();
        let chain = memory.chain;
        hooks::set(Point::HS3, move || {
            parked.release();
            wait_done(&done_rx);
            let state = chain.state.load(Ordering::SeqCst);
            seen_tx
                .send((state & SEALED != 0, chain.walk().is_some()))
                .unwrap();
        });
        let _ = setup.chain.seal();
        assert_eq!(q.join().unwrap(), Some(StartupError::RegionSealed));
        let (sealed_by_helper, unswept) = seen_rx.recv_timeout(WAIT).unwrap();
        assert!(sealed_by_helper, "the refusal wrote SEALED");
        assert!(unswept, "the helper swept nothing");
        assert!(swept(&memory), "the sealer's sweep completed the seal");
    });
}

/// TR-retry. (a) Another setup is recorded, and kept, between this setup's
/// read of `setups` and its recording (HS2): the recording's exchange fails,
/// re-reads and records, so two setups are recorded, then one when the other
/// ends. (b) A seal there instead: the exchange fails, reads `S_CLOSED`, and
/// the setup is refused with `RegionSealed`, with `SEALED` set.
#[test]
fn a_recording_that_loses_its_exchange_retries_or_is_refused_by_the_seal() {
    let memory: &'static StartupMemory = Box::leak(Box::new(fixed()));
    let kept = std::rc::Rc::new(core::cell::RefCell::new(None));
    let slot = kept.clone();
    hooks::set(Point::HS2, move || {
        *slot.borrow_mut() = Some(memory.share_for_setup().unwrap());
    });
    let (_setup, _claim) = memory.share_for_setup().unwrap();
    assert!(kept.borrow().is_some(), "the hook recorded a setup");
    assert_eq!(memory.chain.setups.load(Ordering::SeqCst) >> 2, 2);
    drop(kept.borrow_mut().take());
    assert_eq!(memory.chain.setups.load(Ordering::SeqCst) >> 2, 1);

    let memory = fixed();
    let chain = memory.chain;
    hooks::set(Point::HS2, move || {
        let _ = chain.seal();
    });
    assert_eq!(
        memory.share_for_setup().err(),
        Some(StartupError::RegionSealed)
    );
    assert!(sealed(&memory));
    assert_eq!(memory.chain.setups.load(Ordering::SeqCst) >> 2, 0);
}

/// TR-rt. Two threads: a caller-handle setup parks after its early check
/// (HS1) while a runtime entry completes; it is then refused with
/// `RegionSealed`. One thread: inside a runtime entry, between its two writes
/// (HS4), a caller-handle setup is refused, its refusal has written `RUNTIME`,
/// a caller-handle placement is refused, and a setup handle still places.
#[test]
fn a_caller_setup_after_a_runtime_entry_is_refused_and_writes_runtime() {
    let memory = fixed();
    let (entering, _entering_claim) = memory.share_for_setup().unwrap();
    let (park, parked) = rendezvous();
    let caller = &memory;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::HS1, park.hook());
            caller.share_for_setup().err()
        });
        parked.wait();
        entering.note_runtime_started();
        parked.release();
        assert_eq!(q.join().unwrap(), Some(StartupError::RegionSealed));
    });

    let memory: &'static StartupMemory = Box::leak(Box::new(fixed()));
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let (seen_tx, seen_rx) = mpsc::channel();
    hooks::set(Point::HS4, move || {
        let refused = memory.share_for_setup().err();
        let runtime = memory.chain.state.load(Ordering::SeqCst) & RUNTIME != 0;
        seen_tx
            .send((refused, runtime, memory.bytes(1).err()))
            .unwrap();
    });
    setup.note_runtime_started();
    let (refused, runtime, placement) = seen_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(refused, Some(StartupError::RegionSealed));
    assert!(runtime, "the refusal wrote RUNTIME");
    assert_eq!(placement, Some(StartupError::RegionSealed));
    assert!(setup.bytes(8).is_ok(), "a setup handle still places");
    assert!(!sealed(memory));
}

/// TR-rt-order: a caller-handle setup parks after its early check (HS1); a
/// runtime entry parks between its `S_RUNTIME` and `RUNTIME` writes (HS4).
/// The setup resumes and is refused with `RegionSealed`, and `RUNTIME` is set
/// by its refusal while the entry is still parked; then the entry finishes.
#[test]
fn a_caller_setup_between_a_runtime_entrys_two_writes_is_refused_and_writes_runtime() {
    let memory = fixed();
    let (entering, _entering_claim) = memory.share_for_setup().unwrap();
    let (q_park, q_parked) = rendezvous();
    let (e_park, e_parked) = rendezvous();
    let caller = &memory;
    let entering = &entering;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::HS1, q_park.hook());
            caller.share_for_setup().err()
        });
        q_parked.wait();
        let e = scope.spawn(move || {
            hooks::set(Point::HS4, e_park.hook());
            entering.note_runtime_started();
        });
        e_parked.wait();
        q_parked.release();
        assert_eq!(q.join().unwrap(), Some(StartupError::RegionSealed));
        assert!(
            memory.chain.state.load(Ordering::SeqCst) & RUNTIME != 0,
            "RUNTIME written by the refusal"
        );
        e_parked.release();
        e.join().unwrap();
    });
}

/// The last claim decides by its own `setups` read whether a runtime entry
/// came first: a runtime entry is parked between its `S_RUNTIME` and `RUNTIME`
/// writes (HS4) when the only setup's claim ends there, and that last claim
/// seals the memory at once, although `RUNTIME` is not yet in `state`.
#[test]
fn a_last_claim_between_a_runtime_entrys_two_writes_seals_from_its_own_read() {
    let memory = fixed();
    let (setup, claim) = memory.share_for_setup().unwrap();
    let chain = memory.chain;
    let (seen_tx, seen_rx) = mpsc::channel();
    let mut claim = Some(claim);
    hooks::set(Point::HS4, move || {
        drop(claim.take());
        let state = chain.state.load(Ordering::SeqCst);
        seen_tx
            .send((state & SEALED != 0, state & RUNTIME != 0))
            .unwrap();
    });
    setup.note_runtime_started();
    let (sealed_in_hook, runtime_in_hook) = seen_rx.recv_timeout(WAIT).unwrap();
    assert!(!runtime_in_hook, "state's RUNTIME was not yet written");
    assert!(sealed_in_hook, "the last claim sealed from its own read");
    assert!(swept(&memory));
}

/// TS1, stress on a growing memory: four threads place through the caller's
/// handle while another seals the memory through a group return and then
/// sets a "returned" flag (Release). Every placement that read the flag set
/// (Acquire) before it started is refused with `RegionSealed`. After all
/// threads end: `accounting()` equals the sample taken right after the group
/// return; the caller's report equals it field by field; and the retained
/// figure is settled and equals the sum of the slices returned to placements
/// that were refused with `RegionSealed` after a request. This samples
/// interleavings; it can miss a defect that needs a rarer one.
#[test]
fn concurrent_placements_across_a_group_seal_settle_on_the_figures_at_its_return() {
    const THREADS: usize = 4;
    let rounds = if cfg!(miri) { 2 } else { 40 };
    for _ in 0..rounds {
        let source: &'static Fresh = Box::leak(Box::new(Fresh));
        let memory = StartupMemory::from_source(source, 0).unwrap();
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let link = setup.reserve_group_link().unwrap();
        let returned = AtomicBool::new(false);
        let start = std::sync::Barrier::new(THREADS + 1);
        let caller = &memory;
        let (sample, refused_late, straddled) = std::thread::scope(|scope| {
            let placers: Vec<_> = (0..THREADS)
                .map(|_| {
                    let (returned, start) = (&returned, &start);
                    scope.spawn(move || {
                        start.wait();
                        let (mut refused_late, mut straddled) = (true, 0);
                        for _ in 0..200 {
                            let after = returned.load(Ordering::Acquire);
                            FRESH.with(|got| got.set(0));
                            let result = caller.bytes(96);
                            let got = FRESH.with(core::cell::Cell::get);
                            let sealed = matches!(result, Err(StartupError::RegionSealed));
                            if after && !sealed {
                                refused_late = false;
                            }
                            if sealed {
                                straddled += got;
                            }
                            if after {
                                break;
                            }
                        }
                        (refused_late, straddled)
                    })
                })
                .collect();
            start.wait();
            let mut group = GroupSeal::new();
            group.add(link);
            drop(group);
            returned.store(true, Ordering::Release);
            let sample = caller.accounting();
            let mut ok = true;
            let mut straddled = 0;
            for placer in placers {
                let (late, bytes) = placer.join().unwrap();
                ok &= late;
                straddled += bytes;
            }
            (sample, ok, straddled)
        });
        assert!(
            refused_late,
            "a placement begun after the return was not refused"
        );
        assert_eq!(memory.accounting(), sample);
        assert_eq!(memory.retained_unlinked_bytes(), retained(straddled, true));
        assert_eq!(memory.seal(), report_of(sample));
    }
}

std::thread_local! {
    /// Bytes [`Fresh`] returned to this thread's current placement.
    static FRESH: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// Returns a fresh slice of exactly the length asked for, and records it for
/// the requesting thread.
struct Fresh;

impl RegionSource for Fresh {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        FRESH.with(|got| got.set(got.get() + min_len));
        Some(Box::leak(
            vec![MaybeUninit::uninit(); min_len].into_boxed_slice(),
        ))
    }
}

/// A freeze racing a bump: Q's placement passed its early check before the
/// seal began and parks (H1); the sealer pre-loads the first region's cursor
/// and parks before freezing it (H6); Q then resumes and its 16-byte bump
/// succeeds on the unfrozen cursor. The freeze reads the cursor with Q's
/// bytes, so the seal's figures count them, and `accounting()` equals them.
#[test]
fn a_bump_between_the_sweeps_pre_load_and_its_freeze_is_counted() {
    let memory = fixed();
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let before = memory.accounting();
    let (q_park, q_parked) = rendezvous();
    let (s_park, s_parked) = rendezvous();
    let chain = memory.chain;
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H1, q_park.hook());
            setup.bytes(16).map(|bytes| bytes.len())
        });
        q_parked.wait();
        let s = scope.spawn(move || {
            hooks::set(Point::H6, s_park.hook());
            chain.seal()
        });
        s_parked.wait();
        q_parked.release();
        assert_eq!(q.join().unwrap(), Ok(16), "the cursor is not frozen yet");
        s_parked.release();
        let figures = s.join().unwrap();
        assert_eq!(figures.used, before.used + 16, "the freeze counts the bump");
        assert_eq!(memory.accounting(), figures);
    });
}

/// A link racing the close: Q's growth is admitted and parks before its call
/// (H3); the sealer parks at the open tail, before its close (H7), and lets Q
/// resume. Q links its region and lands there, so the close fails on Q's
/// link, and the sweep then freezes and closes after Q's region: the figures
/// count it, and Q's placement succeeds.
#[test]
fn a_link_before_the_close_is_counted_and_its_placement_succeeds() {
    let (memory, _) = grown(vec![slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let before = memory.accounting();
    let (park, parked) = rendezvous();
    let (done_tx, done_rx) = done();
    let setup = &setup;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::H3, park.hook());
            let result = setup.bytes(GROW).map(|bytes| bytes.len());
            done_tx.send(()).unwrap();
            result
        });
        parked.wait();
        hooks::set(Point::H7, move || {
            parked.release();
            wait_done(&done_rx);
        });
        let figures = memory.chain.seal();
        assert_eq!(q.join().unwrap(), Ok(GROW));
        assert_eq!(figures.regions, before.regions + 1);
        assert_eq!(figures.capacity, before.capacity + SLICE);
        assert_eq!(memory.accounting(), figures);
        assert_eq!(memory.retained_unlinked_bytes(), retained(0, true));
    });
}

/// A memory of three regions whose current region has advanced past the
/// first: `seal` reports exactly the figures of the last `accounting()`
/// before it, every region included.
#[test]
fn the_seal_of_a_memory_whose_current_region_advanced_reports_every_region() {
    let (memory, _) = grown(vec![slice(SLICE), slice(SLICE)]);
    let (setup, _claim) = memory.share_for_setup().unwrap();
    let _ = setup.bytes(GROW).unwrap();
    let _ = setup.bytes(GROW + 100).unwrap();
    let before = memory.accounting();
    assert_eq!(before.regions, 3);
    assert_eq!(memory.seal(), report_of(before));
}
