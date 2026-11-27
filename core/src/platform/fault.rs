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

//! A fault-injected platform backend, for tests only.
//!
//! [`FaultPlatform`] implements [`Platform`] and [`PlatformInit`] over a
//! simulated clock that moves only when a test or a wait moves it. A test
//! injects failed and stepped-back clock reads, wall-clock failures and
//! adjustments, scripted wait outcomes and prefault failures. All state is
//! atomics inside the value, so a `static` of it allocates nothing.
//!
//! This module exists only under `cfg(test)` or `cfg(up_rust_test_hooks)`, and
//! only on targets with 64-bit atomics. It is never part of a shipping build.
//! Each test uses its own `static`, because tests run in parallel.

use crate::platform::atomic::{AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use crate::platform::{
    ClockError, Monotonic, MonotonicGuard, Platform, PlatformError, PlatformInit, PlatformOp,
    WaitResult,
};

/// How many wait steps a script holds.
pub const SCRIPT_CAPACITY: usize = 16;

/// How many prefault ranges are recorded.
pub const PREFAULT_RECORDS: usize = 8;

/// `fail_monotonic` and `fail_wall` with this count fail until cleared.
pub const UNTIL_CLEARED: u32 = u32::MAX;

/// One scripted outcome of a [`Platform::wait`] call on a [`FaultPlatform`].
///
/// A step decides the backend's result only. It reports exactly that result
/// and moves the clock or the waited word only as stated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitStep {
    /// Returns [`WaitResult::Returned`] at once; the clock and the word are unchanged.
    Spurious,
    /// The clock advances by `elapsed_ns`, staying before the deadline if there
    /// is one, then [`WaitResult::Returned`].
    Interrupted {
        /// How far the clock advances.
        elapsed_ns: u64,
    },
    /// The clock goes to the deadline plus `overshoot_ns`, then
    /// [`WaitResult::Returned`]. Without a deadline the clock advances by
    /// `overshoot_ns`. The clock never moves back.
    Late {
        /// How far past the deadline the clock goes.
        overshoot_ns: u64,
    },
    /// As [`WaitStep::Late`], then [`WaitResult::TimedOut`].
    LateTimedOut {
        /// How far past the deadline the clock goes.
        overshoot_ns: u64,
    },
    /// Returns [`WaitResult::TimedOut`] at once, with the clock still where it
    /// was (before the deadline, if there is one). It also serves a wait
    /// without a deadline: it then returns `TimedOut` too, and moves neither
    /// the clock nor the waited word.
    EarlyTimedOut,
    /// Bumps the waited word, as a notifier would, then [`WaitResult::Returned`].
    Notify,
    /// Makes the next monotonic read fail, then [`WaitResult::Returned`].
    FailClock,
    /// Moves the clock back by `ns`, so the next monotonic read sees the step,
    /// then [`WaitResult::Returned`].
    StepBack {
        /// How far the clock moves back.
        ns: u64,
    },
}

const STEP_SPURIOUS: u8 = 1;
const STEP_INTERRUPTED: u8 = 2;
const STEP_LATE: u8 = 3;
const STEP_LATE_TIMED_OUT: u8 = 4;
const STEP_EARLY_TIMED_OUT: u8 = 5;
const STEP_NOTIFY: u8 = 6;
const STEP_FAIL_CLOCK: u8 = 7;
const STEP_STEP_BACK: u8 = 8;

impl WaitStep {
    const fn encode(self) -> (u8, u64) {
        match self {
            Self::Spurious => (STEP_SPURIOUS, 0),
            Self::Interrupted { elapsed_ns } => (STEP_INTERRUPTED, elapsed_ns),
            Self::Late { overshoot_ns } => (STEP_LATE, overshoot_ns),
            Self::LateTimedOut { overshoot_ns } => (STEP_LATE_TIMED_OUT, overshoot_ns),
            Self::EarlyTimedOut => (STEP_EARLY_TIMED_OUT, 0),
            Self::Notify => (STEP_NOTIFY, 0),
            Self::FailClock => (STEP_FAIL_CLOCK, 0),
            Self::StepBack { ns } => (STEP_STEP_BACK, ns),
        }
    }

    const fn decode(kind: u8, value: u64) -> Option<Self> {
        match kind {
            STEP_SPURIOUS => Some(Self::Spurious),
            STEP_INTERRUPTED => Some(Self::Interrupted { elapsed_ns: value }),
            STEP_LATE => Some(Self::Late {
                overshoot_ns: value,
            }),
            STEP_LATE_TIMED_OUT => Some(Self::LateTimedOut {
                overshoot_ns: value,
            }),
            STEP_EARLY_TIMED_OUT => Some(Self::EarlyTimedOut),
            STEP_NOTIFY => Some(Self::Notify),
            STEP_FAIL_CLOCK => Some(Self::FailClock),
            STEP_STEP_BACK => Some(Self::StepBack { ns: value }),
            _ => None,
        }
    }
}

/// The prefault calls a [`FaultPlatform`] has recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefaulted {
    /// `(start address, length)` of the first `recorded` successful calls, in order.
    pub ranges: [(usize, usize); PREFAULT_RECORDS],
    /// For each recorded range: `Some(all bytes were zero)` when the zero check
    /// was on for that call, else `None`.
    pub was_zero: [Option<bool>; PREFAULT_RECORDS],
    /// How many entries of `ranges` and `was_zero` are filled.
    pub recorded: usize,
    /// How many calls succeeded, including those beyond [`PREFAULT_RECORDS`].
    pub calls: usize,
    /// How many calls returned an injected failure.
    pub failures: usize,
}

const ZERO_UNCHECKED: u8 = 0;
const ZERO_FALSE: u8 = 1;
const ZERO_TRUE: u8 = 2;

/// A platform backend with injected faults, for tests only.
///
/// The monotonic clock is a counter that moves only through [`advance`],
/// [`step_back`] and the wait steps; the wall clock likewise. When the wait
/// script is empty the backend behaves as a correct one:
///
/// * a word that no longer holds the expected value: `Returned`;
/// * a deadline: the clock goes to the deadline, then `TimedOut`;
/// * no deadline: the waited word is bumped, as [`WaitStep::Notify`] does, and
///   the wait is counted by [`unscripted`]. Every test asserts that count is 0,
///   so a forgotten step fails the test instead of blocking it.
///
/// So no wait blocks. [`Platform::monotonic_guard`] returns `None` unless the
/// value was built with [`with_shared_guard`].
///
/// [`advance`]: FaultPlatform::advance
/// [`step_back`]: FaultPlatform::step_back
/// [`unscripted`]: FaultPlatform::unscripted
/// [`with_shared_guard`]: FaultPlatform::with_shared_guard
pub struct FaultPlatform {
    clock_ns: AtomicU64,
    wall_ms: AtomicU64,
    monotonic_failures: AtomicU32,
    wall_failures: AtomicU32,
    script_kind: [AtomicU8; SCRIPT_CAPACITY],
    script_value: [AtomicU64; SCRIPT_CAPACITY],
    script_len: AtomicUsize,
    script_next: AtomicUsize,
    waits: AtomicU32,
    unscripted: AtomicU32,
    prefault_failures: AtomicU32,
    check_zeroed: AtomicU8,
    prefault_start: [AtomicUsize; PREFAULT_RECORDS],
    prefault_len: [AtomicUsize; PREFAULT_RECORDS],
    prefault_zero: [AtomicU8; PREFAULT_RECORDS],
    prefault_calls: AtomicUsize,
    prefault_failed: AtomicUsize,
    shared_guard: Option<&'static MonotonicGuard>,
}

impl core::fmt::Debug for FaultPlatform {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FaultPlatform")
            .field("clock_ns", &self.clock_ns.load(Ordering::SeqCst))
            .field("wall_ms", &self.wall_ms.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

/// Decrements a failure counter that is not [`UNTIL_CLEARED`]; true if a failure was due.
fn take_failure(counter: &AtomicU32) -> bool {
    counter
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| match left {
            0 => None,
            UNTIL_CLEARED => Some(UNTIL_CLEARED),
            more => Some(more.saturating_sub(1)),
        })
        .is_ok()
}

/// Adds one to a count, saturating.
fn count(counter: &AtomicU32) {
    let _ = counter.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1));
}

/// Adds one to a count, saturating; returns the count before.
fn count_usize(counter: &AtomicUsize) -> usize {
    match counter.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1)) {
        Ok(before) | Err(before) => before,
    }
}

impl FaultPlatform {
    /// A backend whose monotonic clock reads `start_ns` and whose wall clock
    /// reads `wall_ms`, with no fault armed, an empty script and no shared guard.
    #[must_use]
    pub const fn new(start_ns: u64, wall_ms: u64) -> Self {
        Self {
            clock_ns: AtomicU64::new(start_ns),
            wall_ms: AtomicU64::new(wall_ms),
            monotonic_failures: AtomicU32::new(0),
            wall_failures: AtomicU32::new(0),
            script_kind: [const { AtomicU8::new(0) }; SCRIPT_CAPACITY],
            script_value: [const { AtomicU64::new(0) }; SCRIPT_CAPACITY],
            script_len: AtomicUsize::new(0),
            script_next: AtomicUsize::new(0),
            waits: AtomicU32::new(0),
            unscripted: AtomicU32::new(0),
            prefault_failures: AtomicU32::new(0),
            check_zeroed: AtomicU8::new(0),
            prefault_start: [const { AtomicUsize::new(0) }; PREFAULT_RECORDS],
            prefault_len: [const { AtomicUsize::new(0) }; PREFAULT_RECORDS],
            prefault_zero: [const { AtomicU8::new(ZERO_UNCHECKED) }; PREFAULT_RECORDS],
            prefault_calls: AtomicUsize::new(0),
            prefault_failed: AtomicUsize::new(0),
            shared_guard: None,
        }
    }

    /// This backend, with [`Platform::monotonic_guard`] returning `guard`.
    ///
    /// Several values built with the same guard share one high-water mark.
    #[must_use]
    pub const fn with_shared_guard(mut self, guard: &'static MonotonicGuard) -> Self {
        self.shared_guard = Some(guard);
        self
    }

    /// The next `reads` calls of [`Platform::try_now`] return
    /// `Err(ClockError::Os { code: -1 })`. [`UNTIL_CLEARED`] fails until this
    /// is called again; 0 clears.
    pub fn fail_monotonic(&self, reads: u32) {
        self.monotonic_failures.store(reads, Ordering::SeqCst);
    }

    /// Moves the monotonic clock back by `ns` (saturating at zero). Later reads
    /// continue from there.
    pub fn step_back(&self, ns: u64) {
        let _ = self
            .clock_ns
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                Some(now.saturating_sub(ns))
            });
    }

    /// Moves the monotonic clock forward by `ns` (saturating).
    pub fn advance(&self, ns: u64) {
        let _ = self
            .clock_ns
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                Some(now.saturating_add(ns))
            });
    }

    /// The next `reads` calls of [`Platform::unix_time_ms`] return `None`.
    /// [`UNTIL_CLEARED`] fails until this is called again; 0 clears.
    pub fn fail_wall(&self, reads: u32) {
        self.wall_failures.store(reads, Ordering::SeqCst);
    }

    /// Moves the wall clock by `delta_ms`, either way (saturating). The
    /// monotonic clock is untouched.
    pub fn adjust_wall(&self, delta_ms: i64) {
        let _ = self
            .wall_ms
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |wall| {
                Some(wall.saturating_add_signed(delta_ms))
            });
    }

    /// Replaces the wait script with `steps`, consumed one per
    /// [`Platform::wait`] call, in order.
    ///
    /// Returns `false`, and leaves the script unchanged, if `steps` holds more
    /// than [`SCRIPT_CAPACITY`] steps.
    #[must_use]
    pub fn script_waits(&self, steps: &[WaitStep]) -> bool {
        if steps.len() > SCRIPT_CAPACITY {
            return false;
        }
        self.script_len.store(0, Ordering::SeqCst);
        self.script_next.store(0, Ordering::SeqCst);
        for ((kind, value), step) in self
            .script_kind
            .iter()
            .zip(self.script_value.iter())
            .zip(steps)
        {
            let (code, argument) = step.encode();
            kind.store(code, Ordering::SeqCst);
            value.store(argument, Ordering::SeqCst);
        }
        self.script_len.store(steps.len(), Ordering::SeqCst);
        true
    }

    /// How many [`Platform::wait`] calls this backend has served (saturating).
    pub fn waits(&self) -> u32 {
        self.waits.load(Ordering::SeqCst)
    }

    /// How many waits without a deadline found the script empty (saturating).
    pub fn unscripted(&self) -> u32 {
        self.unscripted.load(Ordering::SeqCst)
    }

    /// How many scripted steps have not been consumed yet.
    pub fn steps_left(&self) -> usize {
        self.script_len
            .load(Ordering::SeqCst)
            .saturating_sub(self.script_next.load(Ordering::SeqCst))
    }

    /// The next `calls` calls of [`PlatformInit::prefault`] fail with
    /// `PlatformError { op: Prefault, code: -1 }` and record nothing.
    /// [`UNTIL_CLEARED`] fails until this is called again; 0 clears.
    pub fn fail_prefault(&self, calls: u32) {
        self.prefault_failures.store(calls, Ordering::SeqCst);
    }

    /// Turns the prefault zero check on or off.
    ///
    /// Prefault records ranges and reads nothing, unless this check is on. With
    /// it on, each call also reads its range and records whether every byte was
    /// zero. Only a test whose every range given to [`PlatformInit::prefault`]
    /// while the check is on is fully initialized memory may turn it on: reading
    /// uninitialized memory is undefined behaviour.
    pub fn check_zeroed(&self, on: bool) {
        self.check_zeroed.store(u8::from(on), Ordering::SeqCst);
    }

    /// The prefault calls recorded so far.
    pub fn prefaulted(&self) -> Prefaulted {
        let mut out = Prefaulted {
            ranges: [(0, 0); PREFAULT_RECORDS],
            was_zero: [None; PREFAULT_RECORDS],
            recorded: 0,
            calls: self.prefault_calls.load(Ordering::SeqCst),
            failures: self.prefault_failed.load(Ordering::SeqCst),
        };
        out.recorded = out.calls.min(PREFAULT_RECORDS);
        for ((((range, zero), start), len), checked) in out
            .ranges
            .iter_mut()
            .zip(out.was_zero.iter_mut())
            .zip(&self.prefault_start)
            .zip(&self.prefault_len)
            .zip(&self.prefault_zero)
            .take(out.recorded)
        {
            *range = (start.load(Ordering::SeqCst), len.load(Ordering::SeqCst));
            *zero = match checked.load(Ordering::SeqCst) {
                ZERO_TRUE => Some(true),
                ZERO_FALSE => Some(false),
                _ => None,
            };
        }
        out
    }

    /// Takes the next scripted step, if any.
    fn next_step(&self) -> Option<Option<WaitStep>> {
        let len = self.script_len.load(Ordering::SeqCst);
        let index = self
            .script_next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |next| {
                (next < len).then_some(next.saturating_add(1))
            })
            .ok()?;
        let kind = self.script_kind.get(index)?.load(Ordering::SeqCst);
        let value = self.script_value.get(index)?.load(Ordering::SeqCst);
        Some(WaitStep::decode(kind, value))
    }

    /// Moves the clock to `max(clock, target)`.
    fn advance_to(&self, target: u64) {
        let _ = self
            .clock_ns
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                Some(now.max(target))
            });
    }

    /// The clock after a late wake: the deadline plus `overshoot`, or the clock
    /// plus `overshoot` without a deadline; never earlier than now.
    fn late(&self, deadline: Option<Monotonic>, overshoot: u64) {
        match deadline {
            Some(deadline) => self.advance_to(deadline.0.saturating_add(overshoot)),
            None => self.advance(overshoot),
        }
    }

    fn arm_one_monotonic_failure(&self) {
        let _ = self
            .monotonic_failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                (left == 0).then_some(1)
            });
    }
}

impl Platform for FaultPlatform {
    /// The simulated clock. Injected failures affect only [`Platform::try_now`].
    fn now(&self) -> Monotonic {
        Monotonic(self.clock_ns.load(Ordering::SeqCst))
    }

    fn try_now(&self) -> Result<Monotonic, ClockError> {
        if take_failure(&self.monotonic_failures) {
            return Err(ClockError::Os { code: -1 });
        }
        Ok(self.now())
    }

    fn unix_time_ms(&self) -> Option<u64> {
        if take_failure(&self.wall_failures) {
            return None;
        }
        Some(self.wall_ms.load(Ordering::SeqCst))
    }

    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        count(&self.waits);
        match self.next_step() {
            Some(Some(WaitStep::Spurious)) => WaitResult::Returned,
            Some(Some(WaitStep::Interrupted { elapsed_ns })) => {
                let _ = self
                    .clock_ns
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                        let moved = now.saturating_add(elapsed_ns);
                        Some(match deadline {
                            Some(deadline) if deadline.0 > now => {
                                moved.min(deadline.0.saturating_sub(1))
                            }
                            Some(_) => now,
                            None => moved,
                        })
                    });
                WaitResult::Returned
            }
            Some(Some(WaitStep::Late { overshoot_ns })) => {
                self.late(deadline, overshoot_ns);
                WaitResult::Returned
            }
            Some(Some(WaitStep::LateTimedOut { overshoot_ns })) => {
                self.late(deadline, overshoot_ns);
                WaitResult::TimedOut
            }
            Some(Some(WaitStep::EarlyTimedOut)) => WaitResult::TimedOut,
            Some(Some(WaitStep::Notify)) => {
                word.fetch_add(1, Ordering::SeqCst);
                WaitResult::Returned
            }
            Some(Some(WaitStep::FailClock)) => {
                self.arm_one_monotonic_failure();
                WaitResult::Returned
            }
            Some(Some(WaitStep::StepBack { ns })) => {
                self.step_back(ns);
                WaitResult::Returned
            }
            // An undecodable step cannot be stored by `script_waits`; if one
            // were found, it is served as unscripted, so the test sees it.
            Some(None) | None => {
                if word.load(Ordering::SeqCst) != expected {
                    return WaitResult::Returned;
                }
                match deadline {
                    Some(deadline) => {
                        self.advance_to(deadline.0);
                        WaitResult::TimedOut
                    }
                    None => {
                        count(&self.unscripted);
                        word.fetch_add(1, Ordering::SeqCst);
                        WaitResult::Returned
                    }
                }
            }
        }
    }

    fn wake_one(&self, _word: &AtomicU32) {}

    fn wake_all(&self, _word: &AtomicU32) {}

    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        self.shared_guard
    }
}

impl PlatformInit for FaultPlatform {
    /// Fills `out` with a fixed, non-random pattern. Never fails.
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        let mut byte = 0x5a_u8;
        for slot in out.iter_mut() {
            byte = byte.wrapping_mul(31).wrapping_add(17);
            *slot = byte;
        }
        Ok(())
    }

    /// Records `(ptr, len)` and reads nothing, unless the zero check is on.
    ///
    /// # Safety
    /// As [`PlatformInit::prefault`]. In addition, while the zero check of
    /// [`FaultPlatform::check_zeroed`] is on, all `len` bytes must be
    /// initialized, because the check reads them.
    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError> {
        if take_failure(&self.prefault_failures) {
            count_usize(&self.prefault_failed);
            return Err(PlatformError {
                op: PlatformOp::Prefault,
                code: -1,
            });
        }
        let zero = if self.check_zeroed.load(Ordering::SeqCst) == 0 {
            ZERO_UNCHECKED
        } else if len == 0 {
            ZERO_TRUE
        } else {
            // SAFETY: the caller's prefault contract gives, for nonzero `len`,
            // a non-null `ptr` with provenance for all `len` bytes inside one
            // live allocation (so `len` is at most isize::MAX), not wrapping the
            // address space, exclusively available to this call with no
            // competing access until it returns; u8 needs no alignment. The
            // zero check is on, so by check_zeroed's contract the test supplied
            // fully initialized bytes. The shared slice is dropped before this
            // call returns and nothing is written through it.
            let bytes = unsafe { core::slice::from_raw_parts(ptr.cast_const(), len) };
            if bytes.iter().all(|byte| *byte == 0) {
                ZERO_TRUE
            } else {
                ZERO_FALSE
            }
        };
        let index = count_usize(&self.prefault_calls);
        if let (Some(start), Some(length), Some(checked)) = (
            self.prefault_start.get(index),
            self.prefault_len.get(index),
            self.prefault_zero.get(index),
        ) {
            start.store(ptr as usize, Ordering::SeqCst);
            length.store(len, Ordering::SeqCst);
            checked.store(zero, Ordering::SeqCst);
        }
        Ok(())
    }

    fn runtime(&'static self) -> &'static dyn Platform {
        self
    }
}

#[cfg(test)]
#[allow(clippy::panic, reason = "a failed test fails with its observation")]
mod tests {
    use super::{FaultPlatform, WaitStep, SCRIPT_CAPACITY, UNTIL_CLEARED};
    use crate::communication::two_mode::retirement_integration_tests::{
        measure_native_worker_heap, prime_native_worker_heap,
    };
    use crate::platform::atomic::{AtomicU32, Ordering};
    use crate::platform::{
        ClockError, ClockFailure, Monotonic, MonotonicGuard, Platform, PlatformInit, WaitResult,
    };

    const WALL_MS: u64 = 1_700_000_000_000;

    #[test]
    fn monotonic_failures_count_down_and_until_cleared_holds() {
        static P: FaultPlatform = FaultPlatform::new(100, WALL_MS);
        assert_eq!(P.try_now(), Ok(Monotonic(100)));
        P.fail_monotonic(2);
        assert_eq!(P.try_now(), Err(ClockError::Os { code: -1 }));
        assert_eq!(P.now(), Monotonic(100), "now is not affected by injection");
        assert_eq!(P.try_now(), Err(ClockError::Os { code: -1 }));
        assert_eq!(P.try_now(), Ok(Monotonic(100)));
        P.fail_monotonic(UNTIL_CLEARED);
        for _ in 0..1_000 {
            assert_eq!(P.try_now(), Err(ClockError::Os { code: -1 }));
        }
        P.fail_monotonic(0);
        assert_eq!(P.try_now(), Ok(Monotonic(100)));
    }

    #[test]
    fn the_monotonic_clock_steps_back_and_advances_and_the_wall_clock_is_separate() {
        static P: FaultPlatform = FaultPlatform::new(1_000, WALL_MS);
        P.step_back(300);
        assert_eq!(P.try_now(), Ok(Monotonic(700)));
        P.step_back(u64::MAX);
        assert_eq!(P.try_now(), Ok(Monotonic(0)));
        P.advance(u64::MAX);
        assert_eq!(P.try_now(), Ok(Monotonic(u64::MAX)));
        assert_eq!(P.unix_time_ms(), Some(WALL_MS));
        P.fail_wall(1);
        assert_eq!(P.unix_time_ms(), None);
        assert_eq!(P.unix_time_ms(), Some(WALL_MS));
        P.adjust_wall(-5);
        assert_eq!(P.unix_time_ms(), Some(WALL_MS - 5));
        P.adjust_wall(i64::MIN);
        assert_eq!(P.unix_time_ms(), Some(0));
        assert_eq!(
            P.try_now(),
            Ok(Monotonic(u64::MAX)),
            "wall moves leave the monotonic clock"
        );
    }

    #[test]
    fn an_empty_script_behaves_as_a_correct_backend() {
        static P: FaultPlatform = FaultPlatform::new(1_000, WALL_MS);
        let word = AtomicU32::new(3);
        assert_eq!(
            P.wait(&word, 2, Some(Monotonic(9_000))),
            WaitResult::Returned
        );
        assert_eq!(P.now(), Monotonic(1_000), "a changed word moves no clock");
        assert_eq!(
            P.wait(&word, 3, Some(Monotonic(9_000))),
            WaitResult::TimedOut
        );
        assert_eq!(
            P.now(),
            Monotonic(9_000),
            "a timed wait goes to its deadline"
        );
        assert_eq!(
            P.wait(&word, 3, Some(Monotonic(5_000))),
            WaitResult::TimedOut
        );
        assert_eq!(
            P.now(),
            Monotonic(9_000),
            "an elapsed deadline moves the clock back never"
        );
        assert_eq!(P.unscripted(), 0);
        assert_eq!(P.wait(&word, 3, None), WaitResult::Returned);
        assert_eq!(
            word.load(Ordering::SeqCst),
            4,
            "an unscripted untimed wait bumps the word"
        );
        assert_eq!(P.unscripted(), 1, "and is counted");
        assert_eq!(P.waits(), 4);
    }

    #[test]
    fn each_scripted_step_reports_exactly_its_result() {
        static P: FaultPlatform = FaultPlatform::new(1_000, WALL_MS);
        let word = AtomicU32::new(0);
        let deadline = Some(Monotonic(5_000));
        assert!(P.script_waits(&[
            WaitStep::Spurious,
            WaitStep::Interrupted { elapsed_ns: 500 },
            WaitStep::Interrupted {
                elapsed_ns: 1_000_000
            },
            WaitStep::EarlyTimedOut,
            WaitStep::Notify,
            WaitStep::FailClock,
            WaitStep::StepBack { ns: 1_000 },
            WaitStep::Late { overshoot_ns: 7 },
            WaitStep::LateTimedOut { overshoot_ns: 3 },
        ]));
        assert_eq!(P.steps_left(), 9);
        assert_eq!(P.wait(&word, 0, deadline), WaitResult::Returned);
        assert_eq!(
            (P.now(), word.load(Ordering::SeqCst)),
            (Monotonic(1_000), 0)
        );
        assert_eq!(P.wait(&word, 0, deadline), WaitResult::Returned);
        assert_eq!(P.now(), Monotonic(1_500));
        assert_eq!(P.wait(&word, 0, deadline), WaitResult::Returned);
        assert_eq!(
            P.now(),
            Monotonic(4_999),
            "an interrupted wake stays before the deadline"
        );
        assert_eq!(P.wait(&word, 0, deadline), WaitResult::TimedOut);
        assert_eq!(
            P.now(),
            Monotonic(4_999),
            "an early timeout leaves the clock before the deadline"
        );
        assert_eq!(P.wait(&word, 0, deadline), WaitResult::Returned);
        assert_eq!(
            word.load(Ordering::SeqCst),
            1,
            "a notification bumps the word"
        );
        assert_eq!(P.wait(&word, 1, deadline), WaitResult::Returned);
        assert_eq!(
            P.try_now(),
            Err(ClockError::Os { code: -1 }),
            "FailClock fails the next read"
        );
        assert_eq!(P.try_now(), Ok(Monotonic(4_999)), "and only that one");
        assert_eq!(P.wait(&word, 1, deadline), WaitResult::Returned);
        assert_eq!(
            P.try_now(),
            Ok(Monotonic(3_999)),
            "StepBack moves the clock back"
        );
        assert_eq!(P.wait(&word, 1, deadline), WaitResult::Returned);
        assert_eq!(
            P.now(),
            Monotonic(5_007),
            "a late wake goes past the deadline"
        );
        assert_eq!(
            P.wait(&word, 1, Some(Monotonic(6_000))),
            WaitResult::TimedOut
        );
        assert_eq!(P.now(), Monotonic(6_003));
        assert_eq!(P.steps_left(), 0);
        assert_eq!(P.waits(), 9);
        assert_eq!(P.unscripted(), 0);
    }

    #[test]
    fn an_early_timeout_also_serves_a_wait_without_a_deadline() {
        static P: FaultPlatform = FaultPlatform::new(2_000, WALL_MS);
        let word = AtomicU32::new(8);
        assert!(P.script_waits(&[WaitStep::EarlyTimedOut]));
        assert_eq!(P.wait(&word, 8, None), WaitResult::TimedOut);
        assert_eq!(P.now(), Monotonic(2_000), "the clock does not move");
        assert_eq!(word.load(Ordering::SeqCst), 8, "the word does not move");
        assert_eq!(P.unscripted(), 0);
    }

    #[test]
    fn an_oversized_script_is_refused_and_leaves_the_script() {
        static P: FaultPlatform = FaultPlatform::new(0, WALL_MS);
        assert!(P.script_waits(&[WaitStep::Spurious]));
        assert!(!P.script_waits(&[WaitStep::Notify; SCRIPT_CAPACITY + 1]));
        assert_eq!(P.steps_left(), 1);
        assert!(P.script_waits(&[WaitStep::Notify; SCRIPT_CAPACITY]));
        assert_eq!(P.steps_left(), SCRIPT_CAPACITY);
    }

    #[test]
    fn a_shared_guard_is_returned_only_when_set() {
        static GUARD: MonotonicGuard = MonotonicGuard::new();
        static UNSHARED: FaultPlatform = FaultPlatform::new(10, WALL_MS);
        static A: FaultPlatform = FaultPlatform::new(10, WALL_MS).with_shared_guard(&GUARD);
        static B: FaultPlatform = FaultPlatform::new(10, WALL_MS).with_shared_guard(&GUARD);
        assert!(UNSHARED.monotonic_guard().is_none());
        let (Some(a), Some(b)) = (A.monotonic_guard(), B.monotonic_guard()) else {
            panic!("a backend built with a shared guard returns it");
        };
        assert!(core::ptr::eq(a, b) && core::ptr::eq(a, &GUARD));
        B.advance(90);
        assert_eq!(b.read(&B), Ok(Monotonic(100)));
        assert_eq!(
            a.read(&A),
            Err(ClockFailure::SteppedBack {
                held: Monotonic(100),
                read: Monotonic(10),
            }),
            "two backends on one guard share its mark"
        );
    }

    #[test]
    fn prefault_failures_entropy_and_the_runtime_face() {
        static P: FaultPlatform = FaultPlatform::new(0, WALL_MS);
        let mut seed = [0_u8; 16];
        assert_eq!(P.entropy(&mut seed), Ok(()));
        assert!(seed.iter().any(|byte| *byte != 0));
        let runtime = P.runtime();
        assert_eq!(runtime.try_now(), Ok(Monotonic(0)));
        P.fail_prefault(1);
        let record = P.prefaulted();
        assert_eq!((record.calls, record.failures, record.recorded), (0, 0, 0));
    }

    // SL-01's shows_after: the backend allocates nothing. The window is the
    // in-crate counting allocator's; its positive control shows that it sees
    // a real allocation on this thread first.
    #[test]
    fn the_fault_backend_allocates_nothing_inside_a_heap_window() {
        static P: FaultPlatform = FaultPlatform::new(1_000, WALL_MS);
        static GUARD: MonotonicGuard = MonotonicGuard::new();
        static SHARED: FaultPlatform = FaultPlatform::new(1_000, WALL_MS).with_shared_guard(&GUARD);
        assert!(
            prime_native_worker_heap(),
            "the heap window sees an allocation"
        );
        let word = AtomicU32::new(0);
        let mut seed = [0_u8; 32];
        let ([allocs, frees], valid) = measure_native_worker_heap(|| {
            let guard = MonotonicGuard::new();
            let _ = guard.read(&P);
            P.fail_monotonic(1);
            let _ = guard.read(&P);
            P.step_back(10);
            let _ = guard.read(&P);
            P.advance(20);
            let _ = P.now();
            P.fail_wall(1);
            let _ = P.unix_time_ms();
            P.adjust_wall(-1);
            let _ = P.unix_time_ms();
            let _ = P.script_waits(&[
                WaitStep::Spurious,
                WaitStep::Interrupted { elapsed_ns: 1 },
                WaitStep::Late { overshoot_ns: 1 },
                WaitStep::LateTimedOut { overshoot_ns: 1 },
                WaitStep::EarlyTimedOut,
                WaitStep::Notify,
                WaitStep::FailClock,
                WaitStep::StepBack { ns: 1 },
            ]);
            for _ in 0..8 {
                let _ = P.wait(&word, word.load(Ordering::SeqCst), Some(Monotonic(5_000)));
            }
            let _ = P.wait(&word, word.load(Ordering::SeqCst), Some(Monotonic(9_000)));
            let _ = P.waits();
            let _ = P.steps_left();
            P.wake_one(&word);
            P.wake_all(&word);
            let _ = SHARED.monotonic_guard().map(|shared| shared.read(&SHARED));
            let _ = P.entropy(&mut seed);
            P.fail_prefault(1);
            P.check_zeroed(false);
            let _ = P.prefaulted();
            let _ = P.runtime().try_now();
        });
        assert!(valid, "the heap measurement was valid");
        assert_eq!(
            (allocs, frees),
            (0, 0),
            "the fault backend touched the heap"
        );
        assert_eq!(P.unscripted(), 0);
    }
}
