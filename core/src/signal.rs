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
