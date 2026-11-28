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

//! Clock reads that can fail, and the element's guard over the monotonic clock.
//!
//! A backend reports a failed read as a [`ClockError`] through
//! [`Platform::try_now`]. The element reads the monotonic clock through a
//! [`MonotonicGuard`], which also turns a reading earlier than one the guard
//! already holds into a [`ClockFailure`].

#[cfg(all(up_rust_native32_model = "host", target_has_atomic = "64"))]
use crate::platform::atomic::{AtomicU64, Ordering};
use crate::platform::{Monotonic, Platform};
#[cfg(not(all(up_rust_native32_model = "host", target_has_atomic = "64")))]
use crate::transport::Leaf;

/// A failed clock read, as a backend reports it.
///
/// A backend returns this instead of panicking or substituting another time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClockError {
    /// The operating system call failed.
    Os {
        /// The operating system's error code.
        code: i32,
    },
    /// The clock is not available yet, for example before a device clock has started.
    NotReady,
    /// The backend saw its device clock read earlier than its previous reading.
    SteppedBack,
    /// The reading does not fit [`Monotonic`] (negative fields, overflow).
    OutOfRange,
}

/// Why the element could not use a monotonic reading.
///
/// Returned by the element's [`MonotonicGuard`]. An operation that depends on
/// the reading does not succeed on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClockFailure {
    /// The backend reported the read as failed.
    Read(ClockError),
    /// The reading was earlier than a reading the guard already held.
    SteppedBack {
        /// The guard's high-water mark when the read was made.
        held: Monotonic,
        /// The reading the backend returned.
        read: Monotonic,
    },
}

/// The element's high-water mark of the monotonic readings it has obtained.
///
/// The element reads the monotonic clock through a guard. A reading below the
/// guard's mark is a failed read ([`ClockFailure::SteppedBack`]); any other
/// successful reading raises the mark to itself. The mark is never lowered, so
/// after a step back every reading fails until the clock reaches the mark again.
///
/// A backend can return one `static` guard from [`Platform::monotonic_guard`],
/// so that every reader of that clock shares one mark. The type has no public
/// method: only the element reads through it.
pub struct MonotonicGuard {
    // Only `read` reads the mark. Neither the field nor `read` carries a
    // dead_code expectation: `read` has product callers, because the
    // element's reads of the monotonic clock go through a guard. The
    // exceptions are reads that still call `Platform::now`, such as
    // `RuntimePort::arrival_now`. `RuntimePort::arrived` also calls `read` to
    // load the mark, with a platform that reads no clock. No list of the
    // callers is kept here.
    #[cfg(all(up_rust_native32_model = "host", target_has_atomic = "64"))]
    mark: AtomicU64,
    #[cfg(not(all(up_rust_native32_model = "host", target_has_atomic = "64")))]
    mark: Leaf<u64>,
}

impl MonotonicGuard {
    /// A guard that holds no reading yet (its mark is zero).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            #[cfg(all(up_rust_native32_model = "host", target_has_atomic = "64"))]
            mark: AtomicU64::new(0),
            #[cfg(not(all(up_rust_native32_model = "host", target_has_atomic = "64")))]
            mark: Leaf::new(0),
        }
    }

    /// Reads `platform`'s monotonic clock through this guard.
    ///
    /// Loads the mark, then reads [`Platform::try_now`]. A failed read gives
    /// [`ClockFailure::Read`]; a reading below the loaded mark gives
    /// [`ClockFailure::SteppedBack`]. Otherwise the mark is raised to the
    /// reading (it is never lowered) and the reading is returned.
    ///
    /// The mark is loaded before the read, so a reading that another thread
    /// takes concurrently and publishes later cannot make this one look stepped
    /// back.
    pub(crate) fn read(&self, platform: &dyn Platform) -> Result<Monotonic, ClockFailure> {
        #[cfg(all(up_rust_native32_model = "host", target_has_atomic = "64"))]
        {
            // Acquire pairs with the Release of a raise below: a thread that
            // loads a mark raised by another thread's reading makes its own
            // clock read after that reading, as far as the memory model can
            // order a clock read (the per-backend part of this argument is an
            // open item of the design).
            let held = self.mark.load(Ordering::Acquire);
            let read = platform.try_now().map_err(ClockFailure::Read)?;
            if read.0 < held {
                return Err(ClockFailure::SteppedBack {
                    held: Monotonic(held),
                    read,
                });
            }
            // Raise the mark to `read`, never lowering it. This is a lock-free
            // retry loop on a strong compare_exchange. Progress: a strong
            // compare_exchange fails only when the mark is no longer `current`,
            // and the only write to the mark is this loop's, which always
            // raises it. So each repeat follows another thread's raise of the
            // mark, never a spurious failure or a peer's data. The loop ends as
            // soon as the mark is at or above `read`, whoever raised it.
            let mut current = held;
            while current < read.0 {
                // Success: Release publishes this reading with the mark (see
                // the Acquire load above); Acquire keeps the read-modify-write
                // ordered after the loads of this call. Failure: Relaxed, as
                // the observed mark is only compared with `read` and nothing
                // else is read on its basis.
                match self.mark.compare_exchange(
                    current,
                    read.0,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(observed) => current = observed,
                }
            }
            Ok(read)
        }
        #[cfg(not(all(up_rust_native32_model = "host", target_has_atomic = "64")))]
        {
            // SAFETY: Leaf::apply requires a crate-controlled closure that cannot
            // reenter any Leaf operation, invokes no caller-controlled code,
            // returns only owned copied data and exposes no alias. This closure
            // copies one initialized u64 out of the guard's own Leaf and does
            // nothing else: no callback, nested Leaf, destructor, reference
            // escape or handoff. The platform read happens outside it.
            let held = unsafe { self.mark.apply(|mark| *mark) };
            let read = platform.try_now().map_err(ClockFailure::Read)?;
            if read.0 < held {
                return Err(ClockFailure::SteppedBack {
                    held: Monotonic(held),
                    read,
                });
            }
            // SAFETY: as above, the closure is crate-controlled and does one
            // scalar comparison and at most one scalar assignment on the
            // guard's own initialized u64; it calls nothing, reenters no Leaf,
            // returns nothing borrowed and exposes no alias. The exclusive
            // region makes the raise a single step, so no retry loop exists.
            unsafe {
                self.mark.apply(|mark| {
                    if *mark < read.0 {
                        *mark = read.0;
                    }
                });
            }
            Ok(read)
        }
    }
}

impl Default for MonotonicGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for MonotonicGuard {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MonotonicGuard").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[cfg(all(up_rust_native32_model = "host", target_has_atomic = "64"))]
mod tests {
    extern crate std;

    use super::{ClockError, ClockFailure, MonotonicGuard};
    use crate::platform::fault::FaultPlatform;
    use crate::platform::{Monotonic, Platform};

    const WALL_MS: u64 = 1_700_000_000_000;

    #[test]
    fn a_step_back_is_a_stepped_back_failure_and_the_mark_is_not_lowered() {
        static P: FaultPlatform = FaultPlatform::new(10_000, WALL_MS);
        let guard = MonotonicGuard::new();
        assert_eq!(guard.read(&P), Ok(Monotonic(10_000)));
        P.step_back(4_000);
        assert_eq!(
            guard.read(&P),
            Err(ClockFailure::SteppedBack {
                held: Monotonic(10_000),
                read: Monotonic(6_000),
            })
        );
        // Recovery: still below the mark fails; at the mark or above succeeds.
        P.advance(3_999);
        assert_eq!(
            guard.read(&P),
            Err(ClockFailure::SteppedBack {
                held: Monotonic(10_000),
                read: Monotonic(9_999),
            })
        );
        P.advance(1);
        assert_eq!(guard.read(&P), Ok(Monotonic(10_000)));
        P.advance(5);
        assert_eq!(guard.read(&P), Ok(Monotonic(10_005)));
        assert_eq!(P.unscripted(), 0);
    }

    #[test]
    fn an_equal_reading_is_ok() {
        static P: FaultPlatform = FaultPlatform::new(7_000, WALL_MS);
        let guard = MonotonicGuard::default();
        assert_eq!(guard.read(&P), Ok(Monotonic(7_000)));
        assert_eq!(guard.read(&P), Ok(Monotonic(7_000)));
        assert_eq!(guard.read(&P), Ok(Monotonic(7_000)));
    }

    #[test]
    fn a_failed_backend_read_is_reported_and_leaves_the_mark() {
        static P: FaultPlatform = FaultPlatform::new(5_000, WALL_MS);
        let guard = MonotonicGuard::new();
        assert_eq!(guard.read(&P), Ok(Monotonic(5_000)));
        P.fail_monotonic(2);
        P.advance(1_000);
        assert_eq!(
            guard.read(&P),
            Err(ClockFailure::Read(ClockError::Os { code: -1 }))
        );
        assert_eq!(
            guard.read(&P),
            Err(ClockFailure::Read(ClockError::Os { code: -1 }))
        );
        assert_eq!(guard.read(&P), Ok(Monotonic(6_000)));
    }

    #[test]
    fn a_wall_clock_step_back_is_no_monotonic_failure() {
        static P: FaultPlatform = FaultPlatform::new(1_000, WALL_MS);
        let guard = MonotonicGuard::new();
        assert_eq!(guard.read(&P), Ok(Monotonic(1_000)));
        P.adjust_wall(-60_000);
        assert_eq!(P.unix_time_ms(), Some(WALL_MS - 60_000));
        assert_eq!(guard.read(&P), Ok(Monotonic(1_000)));
        P.adjust_wall(120_000);
        assert_eq!(P.unix_time_ms(), Some(WALL_MS + 60_000));
        assert_eq!(guard.read(&P), Ok(Monotonic(1_000)));
    }

    #[test]
    fn the_default_platform_guard_source_is_none_and_try_now_bridges_now() {
        struct OnlyNow;
        impl Platform for OnlyNow {
            fn now(&self) -> Monotonic {
                Monotonic(42)
            }
            fn unix_time_ms(&self) -> Option<u64> {
                None
            }
            fn wait(
                &self,
                _word: &crate::platform::atomic::AtomicU32,
                _expected: u32,
                _deadline: Option<Monotonic>,
            ) -> crate::platform::WaitResult {
                crate::platform::WaitResult::Returned
            }
            fn wake_one(&self, _word: &crate::platform::atomic::AtomicU32) {}
            fn wake_all(&self, _word: &crate::platform::atomic::AtomicU32) {}
        }
        assert_eq!(OnlyNow.try_now(), Ok(Monotonic(42)));
        assert!(OnlyNow.monotonic_guard().is_none());
        let guard = MonotonicGuard::new();
        assert_eq!(guard.read(&OnlyNow), Ok(Monotonic(42)));
    }

    // The concurrent-readers test of DESIGN.md section 2.e: readers share one
    // guard over the real native clock, so no reading may be flagged as a step
    // back. Each reader makes READS_PER_THREAD reads.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn concurrent_native_readers_show_no_false_step_back() {
        const THREADS: usize = 4;
        const READS_PER_THREAD: usize = 250_000;
        static GUARD: MonotonicGuard = MonotonicGuard::new();
        let failures = std::thread::scope(|scope| {
            let workers: [_; THREADS] = core::array::from_fn(|_| {
                scope.spawn(|| {
                    let mut failures = 0_usize;
                    let mut last = Monotonic(0);
                    for _ in 0..READS_PER_THREAD {
                        match GUARD.read(&crate::platform::NATIVE) {
                            Ok(reading) => {
                                assert!(reading >= last, "one thread's readings went back");
                                last = reading;
                            }
                            Err(_) => failures = failures.saturating_add(1),
                        }
                    }
                    failures
                })
            });
            workers
                // A reader that panicked counts as failing every read.
                .map(|worker| worker.join().unwrap_or(READS_PER_THREAD))
                .iter()
                .sum::<usize>()
        });
        assert_eq!(
            failures,
            0,
            "false step backs over {} reads",
            THREADS * READS_PER_THREAD
        );
    }
}
