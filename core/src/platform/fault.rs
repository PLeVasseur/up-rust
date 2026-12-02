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
    /// For each recorded range: `Some(all bytes were zero)` when recorded
    /// through [`FaultPlatform::prefault_initialized`], else `None` (for
    /// generic [`PlatformInit::prefault`] calls, which never read memory).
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

// Explicit SeqCst/SeqCst CAS loops preserve Atomic*::fetch_update semantics
// across MSRV 1.88 and Rust 1.100+ (where fetch_update is deprecated and
// try_update is unavailable on MSRV).
fn cas_update_u32(
    atomic: &AtomicU32,
    mut update: impl FnMut(u32) -> Option<u32>,
) -> Result<u32, u32> {
    let mut prev = atomic.load(Ordering::SeqCst);
    while let Some(next) = update(prev) {
        match atomic.compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(old) => return Ok(old),
            Err(actual) => prev = actual,
        }
    }
    Err(prev)
}

fn cas_update_u64(
    atomic: &AtomicU64,
    mut update: impl FnMut(u64) -> Option<u64>,
) -> Result<u64, u64> {
    let mut prev = atomic.load(Ordering::SeqCst);
    while let Some(next) = update(prev) {
        match atomic.compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(old) => return Ok(old),
            Err(actual) => prev = actual,
        }
    }
    Err(prev)
}

fn cas_update_usize(
    atomic: &AtomicUsize,
    mut update: impl FnMut(usize) -> Option<usize>,
) -> Result<usize, usize> {
    let mut prev = atomic.load(Ordering::SeqCst);
    while let Some(next) = update(prev) {
        match atomic.compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(old) => return Ok(old),
            Err(actual) => prev = actual,
        }
    }
    Err(prev)
}

/// Decrements a failure counter that is not [`UNTIL_CLEARED`]; true if a failure was due.
fn take_failure(counter: &AtomicU32) -> bool {
    cas_update_u32(counter, |left| match left {
        0 => None,
        UNTIL_CLEARED => Some(UNTIL_CLEARED),
        more => Some(more.saturating_sub(1)),
    })
    .is_ok()
}

/// Adds one to a count, saturating.
fn count(counter: &AtomicU32) {
    let _ = cas_update_u32(counter, |n| n.checked_add(1));
}

/// Adds one to a count, saturating; returns the count before.
fn count_usize(counter: &AtomicUsize) -> usize {
    match cas_update_usize(counter, |n| n.checked_add(1)) {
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
        let _ = cas_update_u64(&self.clock_ns, |now| Some(now.saturating_sub(ns)));
    }

    /// Moves the monotonic clock forward by `ns` (saturating).
    pub fn advance(&self, ns: u64) {
        let _ = cas_update_u64(&self.clock_ns, |now| Some(now.saturating_add(ns)));
    }

    /// The next `reads` calls of [`Platform::unix_time_ms`] return `None`.
    /// [`UNTIL_CLEARED`] fails until this is called again; 0 clears.
    pub fn fail_wall(&self, reads: u32) {
        self.wall_failures.store(reads, Ordering::SeqCst);
    }

    /// Moves the wall clock by `delta_ms`, either way (saturating). The
    /// monotonic clock is untouched.
    pub fn adjust_wall(&self, delta_ms: i64) {
        let _ = cas_update_u64(&self.wall_ms, |wall| {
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

    /// The next `calls` calls of [`PlatformInit::prefault`] or
    /// [`Self::prefault_initialized`] fail with
    /// `PlatformError { op: Prefault, code: -1 }` and record nothing.
    /// [`UNTIL_CLEARED`] fails until this is called again; 0 clears.
    pub fn fail_prefault(&self, calls: u32) {
        self.prefault_failures.store(calls, Ordering::SeqCst);
    }

    /// Records `(bytes.as_ptr().addr(), bytes.len())` and whether every byte
    /// in `bytes` is zero, honoring [`Self::fail_prefault`].
    ///
    /// Unlike [`PlatformInit::prefault`], this entrypoint requires an
    /// initialized shared byte slice `&[u8]`, so the type system enforces
    /// initialization and read validity for the duration of the call without
    /// strengthening the [`PlatformInit::prefault`] trait contract. An empty
    /// slice records `Some(true)` in [`Prefaulted::was_zero`].
    ///
    /// # Errors
    /// Returns `PlatformError { op: PlatformOp::Prefault, code: -1 }` and
    /// records no range when an injected prefault failure is armed via
    /// [`Self::fail_prefault`].
    pub fn prefault_initialized(&self, bytes: &[u8]) -> Result<(), PlatformError> {
        self.record_prefault(bytes.as_ptr().addr(), bytes.len(), Some(bytes))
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
        let index = cas_update_usize(&self.script_next, |next| {
            (next < len).then_some(next.saturating_add(1))
        })
        .ok()?;
        let kind = self.script_kind.get(index)?.load(Ordering::SeqCst);
        let value = self.script_value.get(index)?.load(Ordering::SeqCst);
        Some(WaitStep::decode(kind, value))
    }

    /// Moves the clock to `max(clock, target)`.
    fn advance_to(&self, target: u64) {
        let _ = cas_update_u64(&self.clock_ns, |now| Some(now.max(target)));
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
        let _ = cas_update_u32(&self.monotonic_failures, |left| (left == 0).then_some(1));
    }

    fn record_prefault(
        &self,
        start_addr: usize,
        len: usize,
        initialized_bytes: Option<&[u8]>,
    ) -> Result<(), PlatformError> {
        if take_failure(&self.prefault_failures) {
            count_usize(&self.prefault_failed);
            return Err(PlatformError {
                op: PlatformOp::Prefault,
                code: -1,
            });
        }
        let zero = match initialized_bytes {
            None => ZERO_UNCHECKED,
            Some(bytes) if bytes.iter().all(|byte| *byte == 0) => ZERO_TRUE,
            Some(_) => ZERO_FALSE,
        };
        let index = count_usize(&self.prefault_calls);
        if let (Some(start), Some(length), Some(checked)) = (
            self.prefault_start.get(index),
            self.prefault_len.get(index),
            self.prefault_zero.get(index),
        ) {
            start.store(start_addr, Ordering::SeqCst);
            length.store(len, Ordering::SeqCst);
            checked.store(zero, Ordering::SeqCst);
        }
        Ok(())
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
                let _ = cas_update_u64(&self.clock_ns, |now| {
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

    /// Records `(ptr.addr(), len)` without reading or writing pointee memory.
    ///
    /// Zero-byte observation is never performed on this generic trait path;
    /// [`Prefaulted::was_zero`] records `None` for calls made here. Use
    /// [`FaultPlatform::prefault_initialized`] to observe initialized bytes.
    ///
    /// # Errors
    /// Returns `PlatformError { op: PlatformOp::Prefault, code: -1 }` and
    /// records no range when an injected prefault failure is armed via
    /// [`FaultPlatform::fail_prefault`].
    ///
    /// # Safety
    /// As [`PlatformInit::prefault`]. This implementation adds no
    /// preconditions beyond the trait contract and never dereferences `ptr`;
    /// writable uninitialized memory and zero-length ranges without pointee
    /// storage are valid.
    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError> {
        self.record_prefault(ptr.addr(), len, None)
    }

    fn runtime(&'static self) -> &'static dyn Platform {
        self
    }
}

#[cfg(test)]
#[allow(clippy::panic, reason = "a failed test fails with its observation")]
mod tests {
    use core::mem::MaybeUninit;
    use core::ptr::{self, NonNull};

    use super::{
        cas_update_u32, cas_update_u64, cas_update_usize, count, count_usize, FaultPlatform,
        WaitStep, PREFAULT_RECORDS, SCRIPT_CAPACITY, UNTIL_CLEARED,
    };
    use crate::communication::two_mode::retirement_integration_tests::{
        measure_native_worker_heap, prime_native_worker_heap,
    };
    use crate::platform::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
    use crate::platform::{
        ClockError, ClockFailure, Monotonic, MonotonicGuard, Platform, PlatformError, PlatformInit,
        PlatformOp, WaitResult,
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
        let mut uninit_buf = [MaybeUninit::<u8>::uninit(); 8];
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
            let _ = P.prefault_initialized(&seed);
            let _ = P.prefault_initialized(&seed);
            let _ = prefault_uninit_via_trait(&P, &mut uninit_buf);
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

    #[test]
    fn cas_update_helpers_preserve_option_abort_saturation_and_fail_clock_guard() {
        let a32 = AtomicU32::new(7);
        assert_eq!(cas_update_u32(&a32, |v| (v == 0).then_some(1)), Err(7));
        assert_eq!(a32.load(Ordering::SeqCst), 7);
        assert_eq!(cas_update_u32(&a32, |v| Some(v + 5)), Ok(7));
        assert_eq!(a32.load(Ordering::SeqCst), 12);

        let a64 = AtomicU64::new(100);
        assert_eq!(cas_update_u64(&a64, |_| None), Err(100));
        assert_eq!(a64.load(Ordering::SeqCst), 100);
        assert_eq!(
            cas_update_u64(&a64, |v| Some(v.saturating_add(50))),
            Ok(100)
        );
        assert_eq!(a64.load(Ordering::SeqCst), 150);

        let asize = AtomicUsize::new(3);
        assert_eq!(cas_update_usize(&asize, |_| None), Err(3));
        assert_eq!(asize.load(Ordering::SeqCst), 3);
        assert_eq!(cas_update_usize(&asize, |v| v.checked_add(2)), Ok(3));
        assert_eq!(asize.load(Ordering::SeqCst), 5);

        let sat32 = AtomicU32::new(u32::MAX - 1);
        count(&sat32);
        assert_eq!(sat32.load(Ordering::SeqCst), u32::MAX);
        count(&sat32);
        assert_eq!(sat32.load(Ordering::SeqCst), u32::MAX);

        let sat_usize = AtomicUsize::new(usize::MAX - 1);
        assert_eq!(count_usize(&sat_usize), usize::MAX - 1);
        assert_eq!(sat_usize.load(Ordering::SeqCst), usize::MAX);
        assert_eq!(count_usize(&sat_usize), usize::MAX);
        assert_eq!(sat_usize.load(Ordering::SeqCst), usize::MAX);

        // WaitStep::FailClock arms a single failure only when no failures are already armed.
        static P: FaultPlatform = FaultPlatform::new(1_000, WALL_MS);
        let word = AtomicU32::new(0);
        P.fail_monotonic(3);
        assert!(P.script_waits(&[
            WaitStep::FailClock,
            WaitStep::Interrupted { elapsed_ns: 250 },
            WaitStep::Interrupted { elapsed_ns: 250 },
        ]));
        assert_eq!(P.wait(&word, 0, None), WaitResult::Returned);
        for _ in 0..3 {
            assert_eq!(P.try_now(), Err(ClockError::Os { code: -1 }));
        }
        assert_eq!(P.try_now(), Ok(Monotonic(1_000)));

        // Interrupted with elapsed deadline leaves clock at now; without deadline advances.
        assert_eq!(
            P.wait(&word, 0, Some(Monotonic(1_000))),
            WaitResult::Returned
        );
        assert_eq!(P.now(), Monotonic(1_000));
        assert_eq!(P.wait(&word, 0, None), WaitResult::Returned);
        assert_eq!(P.now(), Monotonic(1_250));
    }

    fn prefault_uninit_via_trait<P: PlatformInit + ?Sized>(
        platform: &P,
        storage: &mut [MaybeUninit<u8>],
    ) -> Result<(), PlatformError> {
        // SAFETY: `storage` is exclusively borrowed for this call. For nonzero
        // `len`, `storage.as_mut_ptr().cast::<u8>()` is non-null with write
        // provenance for all `storage.len()` bytes inside one live allocation,
        // aligned for `u8`, without wrapping the address space, and contains no
        // values whose contents or drop glue must be preserved. For zero `len`,
        // `PlatformInit::prefault` requires no pointee storage. `prefault` may
        // overwrite bytes and does not take ownership or deallocate `storage`.
        unsafe { platform.prefault(storage.as_mut_ptr().cast::<u8>(), storage.len()) }
    }

    fn prefault_empty_via_trait<P: PlatformInit + ?Sized>(
        platform: &P,
        ptr: *mut u8,
    ) -> Result<(), PlatformError> {
        // SAFETY: `len` is 0; `PlatformInit::prefault` states that for zero
        // `len` no pointee storage is required, so `ptr` (including null or
        // dangling addresses) is never dereferenced.
        unsafe { platform.prefault(ptr, 0) }
    }

    // Regression oracle for the `PlatformInit::prefault` initialization boundary:
    // `PlatformInit::prefault` allows uninitialized writable storage and
    // zero-length ranges without pointee storage. Reading pointee bytes through
    // `&[u8]` (as a stateful zero-check mode on `PlatformInit::prefault` would)
    // triggers UB on `MaybeUninit<u8>` input. This test exercises valid trait
    // calls without executing UB; because ordinary `cargo test` does not trap
    // reads of uninitialized stack bytes, Miri is required to dynamically verify
    // the absence of uninitialized reads and provenance misuse.
    #[test]
    fn generic_prefault_accepts_uninitialized_and_empty_ranges_without_reading() {
        static P: FaultPlatform = FaultPlatform::new(0, WALL_MS);
        let dyn_init: &dyn PlatformInit = &P;

        let mut uninit = [MaybeUninit::<u8>::uninit(); 64];
        let uninit_addr = uninit.as_mut_ptr().addr();
        assert_eq!(prefault_uninit_via_trait(&P, &mut uninit), Ok(()));

        let mut partial = [MaybeUninit::<u8>::uninit(); 16];
        if let Some(first) = partial.first_mut() {
            first.write(0);
        }
        let partial_addr = partial.as_mut_ptr().addr();
        assert_eq!(prefault_uninit_via_trait(dyn_init, &mut partial), Ok(()));

        let dangling = NonNull::<u8>::dangling().as_ptr();
        let dangling_addr = dangling.addr();
        assert_eq!(prefault_empty_via_trait(&P, ptr::null_mut()), Ok(()));
        assert_eq!(prefault_empty_via_trait(dyn_init, dangling), Ok(()));

        let record = P.prefaulted();
        assert_eq!((record.calls, record.recorded, record.failures), (4, 4, 0));
        assert_eq!(
            record.ranges,
            [
                (uninit_addr, 64),
                (partial_addr, 16),
                (0, 0),
                (dangling_addr, 0),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
            ]
        );
        assert_eq!(record.was_zero, [None; PREFAULT_RECORDS]);
    }

    // Verifies the typed initialized-slice observation boundary for all-zero,
    // interior-nonzero, and empty slices, and confirms it leaves no sticky
    // state affecting subsequent generic `PlatformInit::prefault` calls.
    #[test]
    fn prefault_initialized_observes_zero_nonzero_and_empty_slices() {
        static P: FaultPlatform = FaultPlatform::new(0, WALL_MS);
        let zeros = [0_u8; 32];
        let nonzero = [0_u8, 0, 1, 0];
        let empty: [u8; 0] = [];
        let mut uninit = [MaybeUninit::<u8>::uninit(); 8];
        let uninit_addr = uninit.as_mut_ptr().addr();

        assert_eq!(P.prefault_initialized(&zeros), Ok(()));
        assert_eq!(P.prefault_initialized(&nonzero), Ok(()));
        assert_eq!(P.prefault_initialized(&empty), Ok(()));
        assert_eq!(prefault_uninit_via_trait(&P, &mut uninit), Ok(()));

        let record = P.prefaulted();
        assert_eq!((record.calls, record.recorded, record.failures), (4, 4, 0));
        assert_eq!(
            record.ranges,
            [
                (zeros.as_ptr().addr(), 32),
                (nonzero.as_ptr().addr(), 4),
                (empty.as_ptr().addr(), 0),
                (uninit_addr, 8),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
            ]
        );
        assert_eq!(
            record.was_zero,
            [
                Some(true),
                Some(false),
                Some(true),
                None,
                None,
                None,
                None,
                None
            ]
        );
    }

    // Verifies `fail_prefault` (finite and `UNTIL_CLEARED`) across both
    // `PlatformInit::prefault` and `prefault_initialized`, plus non-overwriting
    // capacity bounds past `PREFAULT_RECORDS`.
    #[test]
    fn prefault_fault_injection_and_record_capacity_bounds() {
        static P: FaultPlatform = FaultPlatform::new(0, WALL_MS);
        let mut uninit = [MaybeUninit::<u8>::uninit(); 12];
        let uninit_addr = uninit.as_mut_ptr().addr();
        let zeros = [0_u8; 4];
        let nonzero = [0_u8, 0x7f];
        let expected_err = Err(PlatformError {
            op: PlatformOp::Prefault,
            code: -1,
        });

        P.fail_prefault(2);
        assert_eq!(prefault_uninit_via_trait(&P, &mut uninit), expected_err);
        assert_eq!(P.prefault_initialized(&zeros), expected_err);
        let after_finite = P.prefaulted();
        assert_eq!(
            (
                after_finite.calls,
                after_finite.recorded,
                after_finite.failures
            ),
            (0, 0, 2)
        );
        assert_eq!(after_finite.ranges, [(0, 0); PREFAULT_RECORDS]);
        assert_eq!(after_finite.was_zero, [None; PREFAULT_RECORDS]);

        P.fail_prefault(UNTIL_CLEARED);
        assert_eq!(P.prefault_initialized(&zeros), expected_err);
        assert_eq!(prefault_uninit_via_trait(&P, &mut uninit), expected_err);
        assert_eq!(P.prefault_initialized(&nonzero), expected_err);
        P.fail_prefault(0);

        let mut expected_ranges = [(0, 0); PREFAULT_RECORDS];
        let mut expected_was_zero = [None; PREFAULT_RECORDS];
        for step in 0..(PREFAULT_RECORDS + 3) {
            let (range, observed) = match step % 3 {
                0 => {
                    assert_eq!(P.prefault_initialized(&zeros), Ok(()));
                    ((zeros.as_ptr().addr(), zeros.len()), Some(true))
                }
                1 => {
                    assert_eq!(P.prefault_initialized(&nonzero), Ok(()));
                    ((nonzero.as_ptr().addr(), nonzero.len()), Some(false))
                }
                _ => {
                    assert_eq!(prefault_uninit_via_trait(&P, &mut uninit), Ok(()));
                    ((uninit_addr, uninit.len()), None)
                }
            };
            if let (Some(range_slot), Some(zero_slot)) = (
                expected_ranges.get_mut(step),
                expected_was_zero.get_mut(step),
            ) {
                *range_slot = range;
                *zero_slot = observed;
            }
        }

        let record = P.prefaulted();
        assert_eq!(record.calls, PREFAULT_RECORDS + 3);
        assert_eq!(record.recorded, PREFAULT_RECORDS);
        assert_eq!(record.failures, 5);
        assert_eq!(record.ranges, expected_ranges);
        assert_eq!(record.was_zero, expected_was_zero);
    }
}
