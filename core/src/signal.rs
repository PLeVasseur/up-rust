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

//! A wake signal: the piece of a condition variable the SDK actually needs.
//!
//! One epoch word and one waiter count. `notify` bumps the epoch and makes the
//! wake call only when someone is waiting, so a delivery with no waiter costs no
//! system call. A waiter takes a [`WaitToken`] *before* checking its condition, so
//! a wake between "check the queue" and "go to sleep" is never lost. A token
//! remembers which signal issued it. `const`, no `Drop`, no heap, usable from a
//! `static`, and shareable across transports (R5).

use crate::platform::atomic::{AtomicU32, Ordering};
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "nto",
    target_os = "qnx",
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
use core::time::Duration;

use crate::platform::{ClockFailure, Monotonic, MonotonicGuard, Platform, WaitResult};

// Of the helper's items, only `Signal::wait_until` carries a dead_code
// expectation. While it does, neither rustc 1.88.0 nor 1.98.1 warns that
// `TimeVerdict`, `WaitOutcome` or the field `backend` is dead (1.88.0 counts
// what an expected-dead item uses as used), and on 1.88.0 an expectation on
// any of them is unfulfilled. Once the helper has a product caller, its own
// expectation is unfulfilled and check-all fails until it is removed.

/// What [`Signal::wait_until`] found when it read the monotonic clock through
/// its guard, after the wait it reports on.
///
/// Crate-private. Until a later change gives the helper a product caller, only
/// this module's tests use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimeVerdict {
    /// An untimed wait: the guarded read succeeded, and this is the time.
    Untimed(Monotonic),
    /// A timed wait: the guarded read succeeded and is before the deadline.
    Before(Monotonic),
    /// A timed wait: the guarded read succeeded and is at or past the deadline.
    Expired(Monotonic),
    /// The guarded read failed or stepped back; this is the cause.
    Unknown(ClockFailure),
}

/// The outcome of [`Signal::wait_until`].
///
/// Crate-private. It keeps apart what the platform's wait returned and what the
/// element's own guarded read found, and maps neither into the other. Until a
/// later change gives the helper a product caller, only this module's tests
/// use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaitOutcome {
    /// The epoch moved past the token. The verdict is the guarded read taken
    /// after the move was seen.
    Notified(TimeVerdict),
    /// Untimed waits only: the epoch is unchanged after one return of the
    /// platform's wait.
    Returned {
        /// What that call of [`Platform::wait`] returned.
        backend: WaitResult,
        /// The guarded read after that return: [`TimeVerdict::Untimed`] or
        /// [`TimeVerdict::Unknown`].
        verdict: TimeVerdict,
    },
    /// Timed waits only: the epoch is unchanged and the guarded read is at or
    /// past the deadline.
    TimedOut,
    /// Timed waits only: the epoch is unchanged and the guarded read failed or
    /// stepped back; this is the cause.
    ClockFailed(ClockFailure),
    /// The token came from another signal; nothing was waited for and nothing
    /// was read.
    WrongSignal,
}

/// The outcome of a wait on a [`Signal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalWait {
    /// The epoch moved. The caller should re-check its condition.
    Notified,
    /// The deadline passed with no notification.
    TimedOut,
    /// The token came from a different [`Signal`], so there is no epoch to compare
    /// and nothing was waited for. Take a token from this signal.
    WrongSignal,
}

/// A snapshot of a [`Signal`]'s epoch, taken before polling for work.
///
/// It is tied to the signal that issued it. Waiting on another signal returns
/// [`SignalWait::WrongSignal`] at once, instead of sleeping on the wrong word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitToken {
    epoch: u32,
    signal: usize,
}

/// A wake signal for one route, waiter or set of waiters.
#[derive(Debug)]
pub struct Signal {
    epoch: AtomicU32,
    waiters: AtomicU32,
}

impl Signal {
    /// A new signal. Usable in a `static`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            epoch: AtomicU32::new(0),
            waiters: AtomicU32::new(0),
        }
    }

    /// The identity a token is tied to.
    fn address(&self) -> usize {
        core::ptr::from_ref(self) as usize
    }

    /// Takes a token. Take this *before* checking the condition.
    #[must_use]
    pub fn token(&self) -> WaitToken {
        WaitToken {
            epoch: self.epoch.load(Ordering::Acquire),
            signal: self.address(),
        }
    }

    /// Nonblocking identity/epoch observation, including service-now and zero
    /// caller-budget paths. None means pending, not permission to sleep without
    /// wait_on's registration/compare handshake. No waiter counter is changed.
    pub(crate) fn inspect(&self, token: WaitToken) -> Option<SignalWait> {
        if token.signal != self.address() {
            return Some(SignalWait::WrongSignal);
        }
        if self.epoch.load(Ordering::Acquire) != token.epoch {
            Some(SignalWait::Notified)
        } else {
            None
        }
    }

    /// Blocks until the epoch moves past `token` or `deadline` passes.
    ///
    /// Returns immediately when a notification already happened after `token`,
    /// and with [`SignalWait::WrongSignal`] when `token` came from another signal.
    pub fn wait_on(
        &self,
        platform: &dyn Platform,
        token: WaitToken,
        deadline: Option<Monotonic>,
    ) -> SignalWait {
        if token.signal != self.address() {
            return SignalWait::WrongSignal;
        }
        loop {
            // This pair and the pair in `notify_on` are all `SeqCst`. Either the
            // notifier sees this waiter and wakes it, or this waiter sees the new
            // epoch. The platform wait compares the word again before sleeping.
            self.waiters.fetch_add(1, Ordering::SeqCst);
            let result = if self.epoch.load(Ordering::SeqCst) == token.epoch {
                Some(platform.wait(&self.epoch, token.epoch, deadline))
            } else {
                None
            };
            self.waiters.fetch_sub(1, Ordering::SeqCst);
            match result {
                None => return SignalWait::Notified,
                Some(WaitResult::TimedOut) if self.epoch.load(Ordering::Acquire) == token.epoch => {
                    return SignalWait::TimedOut;
                }
                Some(WaitResult::Returned | WaitResult::TimedOut) => {}
            }
        }
    }

    /// Waits until the epoch moves past `token` or, with `Some(deadline)`,
    /// until a reading of the monotonic clock through `guard` is at or past
    /// `deadline`. After every return of `platform`'s wait, whatever it
    /// returned, this rechecks the epoch first and then reads the clock through
    /// `guard`.
    ///
    /// - A token from another signal: [`WaitOutcome::WrongSignal`]. Nothing is
    ///   waited for and nothing is read.
    /// - The epoch moved past `token`, seen before a wait or after any return:
    ///   [`WaitOutcome::Notified`], with the verdict of a guarded read taken
    ///   after the move was seen. A notification takes precedence over what the
    ///   platform's wait returned and over what that read finds.
    /// - With `Some(deadline)` and the epoch unchanged after a return: a read
    ///   that failed or stepped back gives [`WaitOutcome::ClockFailed`] with its
    ///   cause; a reading at or past `deadline` gives [`WaitOutcome::TimedOut`];
    ///   a reading before `deadline` waits again. What the platform's wait
    ///   returned is not used: an early [`WaitResult::TimedOut`] does not end
    ///   the wait, and a late return ends it after that one return.
    /// - With `None` and the epoch unchanged after a return:
    ///   [`WaitOutcome::Returned`] after that one return, carrying what the
    ///   platform's wait returned and the verdict of the read
    ///   ([`TimeVerdict::Untimed`] or [`TimeVerdict::Unknown`]). It never waits
    ///   again by itself, and maps neither value.
    ///
    /// Crate-private. Until a later change gives it a product caller, only this
    /// module's tests call it; every public wait still goes through
    /// [`Signal::wait_on`].
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "first product callers land in SL-06a or SL-02b; until then only in-crate tests use it"
        )
    )]
    pub(crate) fn wait_until(
        &self,
        platform: &dyn Platform,
        guard: &MonotonicGuard,
        token: WaitToken,
        deadline: Option<Monotonic>,
    ) -> WaitOutcome {
        // The outcome once the epoch is seen to have moved: the guarded read
        // taken now, judged against the deadline if there is one.
        let notified = || {
            WaitOutcome::Notified(match (guard.read(platform), deadline) {
                (Err(failure), _) => TimeVerdict::Unknown(failure),
                (Ok(now), None) => TimeVerdict::Untimed(now),
                (Ok(now), Some(deadline)) if now >= deadline => TimeVerdict::Expired(now),
                (Ok(now), Some(_)) => TimeVerdict::Before(now),
            })
        };
        if token.signal != self.address() {
            return WaitOutcome::WrongSignal;
        }
        loop {
            // Registration and comparison as in `wait_on`: this pair and the
            // pair in `notify_on` are all `SeqCst`. Either the notifier sees
            // this waiter and wakes it, or this waiter sees the new epoch. The
            // platform wait compares the word again before sleeping.
            self.waiters.fetch_add(1, Ordering::SeqCst);
            if self.epoch.load(Ordering::SeqCst) != token.epoch {
                self.waiters.fetch_sub(1, Ordering::SeqCst);
                return notified();
            }
            let backend = platform.wait(&self.epoch, token.epoch, deadline);
            self.waiters.fetch_sub(1, Ordering::SeqCst);
            // The epoch recheck comes first, after every return. `Acquire`, as
            // `wait_on`'s recheck: it pairs with the notifier's `SeqCst`
            // increment, so what the notifier published before notifying is
            // visible to the caller once this sees the move. No lost-wake
            // argument rests on this load; that is the registration pair above.
            if self.epoch.load(Ordering::Acquire) != token.epoch {
                return notified();
            }
            // The epoch is unchanged: read the time, after every return.
            match (deadline, guard.read(platform)) {
                (Some(_), Err(failure)) => return WaitOutcome::ClockFailed(failure),
                (Some(deadline), Ok(now)) if now >= deadline => return WaitOutcome::TimedOut,
                // Before the deadline: wait again. `backend` is the platform's
                // advice only, and is dropped.
                (Some(_), Ok(_)) => {}
                (None, read) => {
                    return WaitOutcome::Returned {
                        backend,
                        verdict: match read {
                            Ok(now) => TimeVerdict::Untimed(now),
                            Err(failure) => TimeVerdict::Unknown(failure),
                        },
                    };
                }
            }
        }
    }

    /// Private service notification. An interrupt worker never registers as a
    /// blocking waiter, so its platform kick cannot use the public optimization.
    pub(crate) fn notify_service_on(&self, platform: &dyn Platform) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        platform.wake_all(&self.epoch);
    }

    /// Stable word identity for a worker whose enclosing Signal is permanent.
    /// No new lifetime is manufactured: the returned borrow follows `self`.
    #[cfg(any(
        up_rust_native32_model = "cortex-m7-an500",
        up_rust_native32_model = "riscv32-sifive-e"
    ))]
    pub(crate) fn service_word(&self) -> &AtomicU32 {
        &self.epoch
    }

    /// Bumps the epoch and wakes every waiter, making no wake call when there is
    /// none. No heap on any path.
    pub fn notify_on(&self, platform: &dyn Platform) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if self.waiters.load(Ordering::SeqCst) != 0 {
            platform.wake_all(&self.epoch);
        }
    }
}

impl Default for Signal {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = assert!(!core::mem::needs_drop::<Signal>());

/// The native-platform spelling used by ordinary code. Waits are always bounded
/// (R40), and the platform never appears in the signature (R29, R45).
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "nto",
    target_os = "qnx",
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
impl Signal {
    /// Blocks until the epoch moves past `token` or `timeout` elapses.
    pub fn wait(&self, token: WaitToken, timeout: Duration) -> SignalWait {
        let platform = crate::platform::Native;
        let nanos = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
        let deadline = Platform::now(&platform).saturating_add(nanos);
        self.wait_on(&platform, token, Some(deadline))
    }

    /// Bumps the epoch and wakes every waiter.
    pub fn notify(&self) {
        self.notify_on(&crate::platform::Native);
    }
}

// The helper's tests (DESIGN.md 3.e and 3.c revision 4), driven by the
// fault-injected backend. Each test uses its own statics, because tests run in
// parallel, and asserts the outcome and what the backend saw: its number of
// waits, the steps left in its script, no unscripted wait, the epoch, and no
// waiter left registered.
#[cfg(all(test, target_has_atomic = "64"))]
mod tests {
    use super::{Signal, TimeVerdict, WaitOutcome};
    use crate::platform::atomic::{AtomicU32, Ordering};
    use crate::platform::fault::{FaultPlatform, WaitStep};
    use crate::platform::{
        ClockError, ClockFailure, Monotonic, MonotonicGuard, Platform, WaitResult,
    };

    const START_NS: u64 = 1_000;
    const DEADLINE: Monotonic = Monotonic(5_000);
    const WALL_MS: u64 = 1_700_000_000_000;
    const READ_FAILED: ClockFailure = ClockFailure::Read(ClockError::Os { code: -1 });

    /// What the backend and the signal show after a wait: `waits` backend waits,
    /// `left` scripted steps not consumed, no unscripted wait, the epoch at
    /// `epoch`, and no waiter left registered.
    fn assert_saw(platform: &FaultPlatform, signal: &Signal, waits: u32, left: usize, epoch: u32) {
        assert_eq!(platform.waits(), waits, "backend waits");
        assert_eq!(platform.steps_left(), left, "scripted steps left");
        assert_eq!(platform.unscripted(), 0, "unscripted waits");
        assert_eq!(signal.epoch.load(Ordering::SeqCst), epoch, "epoch");
        assert_eq!(
            signal.waiters.load(Ordering::SeqCst),
            0,
            "waiters registered"
        );
    }

    /// A notifier racing the backend's return. The fault backend's `Notify`
    /// step bumps the word and returns `Returned`; it has no step that returns
    /// `TimedOut`, or arms a failed read, with the word bumped. This wrapper
    /// serves each wait from the inner backend's script, then notifies the
    /// signal through `Signal::notify_on`, as a notifier would between the
    /// backend's return and the helper's recheck. Everything else is the inner
    /// backend's, so the script, the clock and the counters stay the inner
    /// backend's.
    struct NotifyOnReturn {
        inner: &'static FaultPlatform,
        signal: &'static Signal,
    }

    impl Platform for NotifyOnReturn {
        fn now(&self) -> Monotonic {
            self.inner.now()
        }
        fn try_now(&self) -> Result<Monotonic, ClockError> {
            self.inner.try_now()
        }
        fn unix_time_ms(&self) -> Option<u64> {
            self.inner.unix_time_ms()
        }
        fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
            let result = self.inner.wait(word, expected, deadline);
            self.signal.notify_on(self.inner);
            result
        }
        fn wake_one(&self, word: &AtomicU32) {
            self.inner.wake_one(word);
        }
        fn wake_all(&self, word: &AtomicU32) {
            self.inner.wake_all(word);
        }
        fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
            self.inner.monotonic_guard()
        }
    }

    #[test]
    fn a_token_from_another_signal_waits_for_nothing_and_reads_nothing() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        static OTHER: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[WaitStep::Spurious]));
        // An armed failure that a read would consume.
        P.fail_monotonic(1);
        for deadline in [Some(DEADLINE), None] {
            assert_eq!(
                SIG.wait_until(&P, &guard, OTHER.token(), deadline),
                WaitOutcome::WrongSignal
            );
        }
        assert_saw(&P, &SIG, 0, 1, 0);
        assert_eq!(
            P.try_now(),
            Err(ClockError::Os { code: -1 }),
            "nothing was read"
        );
    }

    #[test]
    fn a_notification_before_the_wait_is_notified_without_a_backend_wait() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        let token = SIG.token();
        SIG.notify_on(&P);
        assert_eq!(
            SIG.wait_until(&P, &guard, token, Some(DEADLINE)),
            WaitOutcome::Notified(TimeVerdict::Before(Monotonic(START_NS)))
        );
        assert_eq!(
            SIG.wait_until(&P, &guard, token, None),
            WaitOutcome::Notified(TimeVerdict::Untimed(Monotonic(START_NS)))
        );
        assert_eq!(
            SIG.wait_until(&P, &guard, token, Some(Monotonic(START_NS))),
            WaitOutcome::Notified(TimeVerdict::Expired(Monotonic(START_NS)))
        );
        P.fail_monotonic(1);
        assert_eq!(
            SIG.wait_until(&P, &guard, token, Some(DEADLINE)),
            WaitOutcome::Notified(TimeVerdict::Unknown(READ_FAILED))
        );
        assert_saw(&P, &SIG, 0, 0, 1);
    }

    #[test]
    fn a_spurious_return_with_time_left_waits_again() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[
            WaitStep::Spurious,
            WaitStep::Spurious,
            WaitStep::Late { overshoot_ns: 0 },
        ]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::TimedOut
        );
        assert_saw(&P, &SIG, 3, 0, 0);
        assert_eq!(P.now(), DEADLINE);
    }

    #[test]
    fn an_interrupted_return_with_time_left_waits_again() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[
            WaitStep::Interrupted { elapsed_ns: 1_500 },
            WaitStep::Interrupted { elapsed_ns: 1_500 },
            WaitStep::Late { overshoot_ns: 0 },
        ]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::TimedOut
        );
        assert_saw(&P, &SIG, 3, 0, 0);
        assert_eq!(P.now(), DEADLINE);
    }

    #[test]
    fn a_late_return_ends_timed_out_after_exactly_one_backend_wait() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static Q: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        // Late with `Returned`, then late with `TimedOut`. The second step of
        // each script is left over: no second backend wait was made.
        assert!(P.script_waits(&[WaitStep::Late { overshoot_ns: 700 }, WaitStep::Spurious]));
        assert!(Q.script_waits(&[
            WaitStep::LateTimedOut { overshoot_ns: 700 },
            WaitStep::Spurious,
        ]));
        for platform in [&P, &Q] {
            let guard = MonotonicGuard::new();
            assert_eq!(
                SIG.wait_until(platform, &guard, SIG.token(), Some(DEADLINE)),
                WaitOutcome::TimedOut
            );
            assert_saw(platform, &SIG, 1, 1, 0);
            assert_eq!(platform.now(), Monotonic(5_700));
        }
    }

    #[test]
    fn an_early_backend_timed_out_with_time_left_waits_again() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static Q: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        static SIG_Q: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[
            WaitStep::EarlyTimedOut,
            WaitStep::EarlyTimedOut,
            WaitStep::Late { overshoot_ns: 0 },
        ]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::TimedOut
        );
        assert_saw(&P, &SIG, 3, 0, 0);
        // An early `TimedOut` did not end the wait: a later notification does.
        let guard = MonotonicGuard::new();
        assert!(Q.script_waits(&[WaitStep::EarlyTimedOut, WaitStep::Notify]));
        assert_eq!(
            SIG_Q.wait_until(&Q, &guard, SIG_Q.token(), Some(DEADLINE)),
            WaitOutcome::Notified(TimeVerdict::Before(Monotonic(START_NS)))
        );
        assert_saw(&Q, &SIG_Q, 2, 0, 1);
    }

    #[test]
    fn a_notification_during_the_wait_is_notified() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static Q: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        static SIG_Q: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[
            WaitStep::Interrupted { elapsed_ns: 1_000 },
            WaitStep::Notify,
        ]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::Notified(TimeVerdict::Before(Monotonic(2_000)))
        );
        assert_saw(&P, &SIG, 2, 0, 1);
        // Untimed: the verdict is the time.
        let guard = MonotonicGuard::new();
        assert!(Q.script_waits(&[WaitStep::Notify]));
        assert_eq!(
            SIG_Q.wait_until(&Q, &guard, SIG_Q.token(), None),
            WaitOutcome::Notified(TimeVerdict::Untimed(Monotonic(START_NS)))
        );
        assert_saw(&Q, &SIG_Q, 1, 0, 1);
    }

    #[test]
    fn a_notification_racing_a_late_timed_out_return_is_notified_with_the_expired_time() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        static R: NotifyOnReturn = NotifyOnReturn {
            inner: &P,
            signal: &SIG,
        };
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[WaitStep::LateTimedOut { overshoot_ns: 700 }]));
        assert_eq!(
            SIG.wait_until(&R, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::Notified(TimeVerdict::Expired(Monotonic(5_700)))
        );
        assert_saw(&P, &SIG, 1, 0, 1);
    }

    #[test]
    fn a_notification_racing_an_untimed_timed_out_return_is_notified() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        static R: NotifyOnReturn = NotifyOnReturn {
            inner: &P,
            signal: &SIG,
        };
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[WaitStep::EarlyTimedOut]));
        assert_eq!(
            SIG.wait_until(&R, &guard, SIG.token(), None),
            WaitOutcome::Notified(TimeVerdict::Untimed(Monotonic(START_NS)))
        );
        assert_saw(&P, &SIG, 1, 0, 1);
    }

    #[test]
    fn a_notification_racing_a_return_wins_over_a_failed_read() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        static R: NotifyOnReturn = NotifyOnReturn {
            inner: &P,
            signal: &SIG,
        };
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[WaitStep::FailClock]));
        assert_eq!(
            SIG.wait_until(&R, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::Notified(TimeVerdict::Unknown(READ_FAILED))
        );
        assert_saw(&P, &SIG, 1, 0, 1);
    }

    #[test]
    fn a_failed_read_after_a_return_is_clock_failed_with_its_cause() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static Q: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        // The read after the return fails, whatever the backend returned:
        // `FailClock` returns `Returned`, `EarlyTimedOut` returns `TimedOut`.
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[WaitStep::Spurious, WaitStep::FailClock]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::ClockFailed(READ_FAILED)
        );
        assert_saw(&P, &SIG, 2, 0, 0);
        let guard = MonotonicGuard::new();
        assert!(Q.script_waits(&[WaitStep::EarlyTimedOut]));
        Q.fail_monotonic(1);
        assert_eq!(
            SIG.wait_until(&Q, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::ClockFailed(READ_FAILED)
        );
        assert_saw(&Q, &SIG, 1, 0, 0);
    }

    #[test]
    fn a_stepped_back_read_after_a_return_is_clock_failed_with_its_cause() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        // The first return's read raises the guard's mark to 2_000; the second
        // return's read is 500 below it.
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[
            WaitStep::Interrupted { elapsed_ns: 1_000 },
            WaitStep::StepBack { ns: 500 },
        ]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), Some(DEADLINE)),
            WaitOutcome::ClockFailed(ClockFailure::SteppedBack {
                held: Monotonic(2_000),
                read: Monotonic(1_500),
            })
        );
        assert_saw(&P, &SIG, 2, 0, 0);
    }

    #[test]
    fn an_untimed_backend_timed_out_is_returned_with_the_read_succeeding_then_failing() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        // Each call makes one backend wait and returns; the second step is
        // still in the script after the first call.
        assert!(P.script_waits(&[WaitStep::EarlyTimedOut, WaitStep::EarlyTimedOut]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), None),
            WaitOutcome::Returned {
                backend: WaitResult::TimedOut,
                verdict: TimeVerdict::Untimed(Monotonic(START_NS)),
            }
        );
        assert_saw(&P, &SIG, 1, 1, 0);
        P.fail_monotonic(1);
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), None),
            WaitOutcome::Returned {
                backend: WaitResult::TimedOut,
                verdict: TimeVerdict::Unknown(READ_FAILED),
            }
        );
        assert_saw(&P, &SIG, 2, 0, 0);
        assert_eq!(P.now(), Monotonic(START_NS));
    }

    #[test]
    fn an_untimed_backend_returned_is_returned_with_the_read_failing_or_stepped_back() {
        static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
        static SIG: Signal = Signal::new();
        let guard = MonotonicGuard::new();
        assert!(P.script_waits(&[
            WaitStep::FailClock,
            WaitStep::Spurious,
            WaitStep::StepBack { ns: 400 },
        ]));
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), None),
            WaitOutcome::Returned {
                backend: WaitResult::Returned,
                verdict: TimeVerdict::Unknown(READ_FAILED),
            }
        );
        assert_saw(&P, &SIG, 1, 2, 0);
        // A good read raises the mark; the step back below it is the cause.
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), None),
            WaitOutcome::Returned {
                backend: WaitResult::Returned,
                verdict: TimeVerdict::Untimed(Monotonic(START_NS)),
            }
        );
        assert_saw(&P, &SIG, 2, 1, 0);
        assert_eq!(
            SIG.wait_until(&P, &guard, SIG.token(), None),
            WaitOutcome::Returned {
                backend: WaitResult::Returned,
                verdict: TimeVerdict::Unknown(ClockFailure::SteppedBack {
                    held: Monotonic(START_NS),
                    read: Monotonic(600),
                }),
            }
        );
        assert_saw(&P, &SIG, 3, 0, 0);
    }
}
