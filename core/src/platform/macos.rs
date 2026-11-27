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

//! The macOS development backend.
//!
//! Wait and wake use the public `os_sync_wait_on_address` family (macOS 14.4 or
//! later), the platform's documented futex-style call. Its header notes it gives
//! no priority-inversion avoidance, which matters only for the safety path;
//! macOS is development only, with no safety claim.
//!
//! No `pthread_mutex_t`, no lazily boxed object, no static needing first-use setup.

use crate::platform::atomic::AtomicU32;
use core::ffi::{c_int, c_void};
use core::num::NonZeroU64;

use super::{
    ClockError, Monotonic, MonotonicGuard, Platform, PlatformError, PlatformInit, PlatformOp,
    WaitResult,
};

/// `OS_SYNC_WAIT_ON_ADDRESS_NONE` / `OS_SYNC_WAKE_BY_ADDRESS_NONE`: process-private.
const SYNC_FLAGS_NONE: u32 = 0;
/// `OS_CLOCK_MACH_ABSOLUTE_TIME` from `<os/clock.h>`, the only clock id these calls accept.
const OS_CLOCK_MACH_ABSOLUTE_TIME: u32 = 32;
/// `CLOCK_UPTIME_RAW` from `<time.h>`: what Rust `Instant` uses on macOS.
const CLOCK_UPTIME_RAW: u32 = 8;
/// `CLOCK_REALTIME` from `<time.h>`.
const CLOCK_REALTIME: u32 = 0;
/// `ETIMEDOUT` on Darwin.
const ETIMEDOUT: c_int = 60;
/// `getentropy` refuses requests larger than this.
const GETENTROPY_MAX: usize = 256;

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

extern "C" {
    fn os_sync_wait_on_address(addr: *mut c_void, value: u64, size: usize, flags: u32) -> c_int;
    fn os_sync_wait_on_address_with_timeout(
        addr: *mut c_void,
        value: u64,
        size: usize,
        flags: u32,
        clockid: u32,
        timeout_ns: u64,
    ) -> c_int;
    fn os_sync_wake_by_address_any(addr: *mut c_void, size: usize, flags: u32) -> c_int;
    fn os_sync_wake_by_address_all(addr: *mut c_void, size: usize, flags: u32) -> c_int;
    fn clock_gettime_nsec_np(clock_id: u32) -> u64;
    fn clock_gettime(clock_id: u32, tp: *mut Timespec) -> c_int;
    fn __error() -> *mut c_int;
    fn getentropy(buf: *mut c_void, buflen: usize) -> c_int;
    fn mlock(addr: *const c_void, len: usize) -> c_int;
    fn getpagesize() -> c_int;
}

/// The native platform. Stateless: nothing to initialize, nothing to tear down.
#[derive(Clone, Copy, Debug, Default)]
pub struct Native;

// One stored trait-object value, reused by setup, preparation and worker control.
// Copying this reference preserves its data and metadata; independently coercing
// Native at each call site would not guarantee equal vtable addresses. Native is
// stateless, so every Native value uses this canonical runtime value. Equality is
// request correlation only, never type/artifact/deployment authentication.
static RUNTIME: &dyn Platform = &Native;

// The one guard over this backend's CLOCK_UPTIME_RAW. `const`-initialized: no
// first-use state. Every Native value returns it, so every native read in the
// process shares one mark.
static GUARD: MonotonicGuard = MonotonicGuard::new();

const _: () = assert!(!core::mem::needs_drop::<Native>());

fn word_ptr(word: &AtomicU32) -> *mut c_void {
    word.as_ptr().cast()
}

fn errno() -> c_int {
    // SAFETY: `__error` returns this thread's errno location, always valid.
    unsafe { *__error() }
}

/// Reads `clock` with `clock_gettime`, or `None` if the call fails.
///
/// The call's status is checked: a failed call's storage is never used. The
/// caller reads `errno` for the failure right after this returns.
fn read_clock(clock: u32) -> Option<Timespec> {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `clock_gettime` requires a clock id and a pointer to writable
    // storage for one `timespec`, which it fills on success.
    // - The clock id: `try_now` passes `CLOCK_UPTIME_RAW`, `<time.h>`'s id 8.
    //   The test passes an id no clock has; for that, POSIX and Darwin define
    //   a failed call (EINVAL) that writes nothing: a reported error, not
    //   undefined behaviour.
    // - The storage: `&mut ts` points to a live, aligned, writable `Timespec`
    //   that outlives the call, and no other reference to it exists while the
    //   call runs. `Timespec` is this file's `#[repr(C)]` declaration of
    //   `struct timespec`: two 64-bit signed fields, Darwin's layout on its
    //   64-bit targets, where `time_t` and `long` are both 64 bits. The
    //   wall-clock read passes the same declaration.
    // The status is checked before `ts` is used; nothing is retained.
    if unsafe { clock_gettime(clock, &mut ts) } != 0 {
        return None;
    }
    Some(ts)
}

/// Reads `clock` as a [`Monotonic`], reporting a failure instead of substituting a time.
///
/// A failed call gives [`ClockError::Os`] with the call's `errno`, read right
/// after the call. A reading that does not fit gives [`ClockError::OutOfRange`].
fn read_monotonic(clock: u32) -> Result<Monotonic, ClockError> {
    let ts = read_clock(clock).ok_or_else(|| ClockError::Os { code: errno() })?;
    super::monotonic_from_timespec(ts.tv_sec, ts.tv_nsec)
}

/// What a timed wait does after its own clock read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimedWait {
    /// Sleep for at most this many nanoseconds, never zero.
    Sleep(NonZeroU64),
    /// End at once with this result, without sleeping.
    End(WaitResult),
}

/// Decides a timed wait from its deadline and its own clock read.
///
/// A good read gives the decision of before: sleep for the time left until
/// `deadline`, or end as [`WaitResult::TimedOut`] when none is left. A failed
/// read ends the wait as [`WaitResult::Returned`]: no sleep on an unknown time,
/// and the caller, which re-checks after every return, reads again.
fn timed_wait(deadline: Monotonic, read: Result<Monotonic, ClockError>) -> TimedWait {
    match read {
        Ok(now) => match NonZeroU64::new(deadline.saturating_since(now)) {
            Some(remaining) => TimedWait::Sleep(remaining),
            None => TimedWait::End(WaitResult::TimedOut),
        },
        Err(_) => TimedWait::End(WaitResult::Returned),
    }
}

impl Native {
    /// Exercise the named worker-thread entrypoints during initialization.
    /// This calls both wait symbols and this thread's errno accessor; it does
    /// not establish that every OS error, loader or TLS path is allocation-free.
    pub(crate) fn prepare_worker_thread(&self) {
        let word = AtomicU32::new(0);
        let _ = self.now();
        let _ = self.unix_time_ms();
        let _ = self.wait(&word, 1, None);
        // SAFETY: word owns one initialized, four-byte-aligned AtomicU32 for
        // the entire synchronous call. Its as_ptr permits the documented atomic
        // comparison, and no reference to its interior is created. The private
        // word remains zero, so expected=1 cannot match or enter a blocking wait.
        // The Apple os_sync_wait_on_address.h contract accepts size=4, private
        // flags, OS_CLOCK_MACH_ABSOLUTE_TIME and a nonzero relative timeout.
        // No pointer is retained after return. Call directly so an elapsed Rust
        // deadline cannot skip the timed entrypoint during initialization.
        let _ = unsafe {
            os_sync_wait_on_address_with_timeout(
                word.as_ptr().cast(),
                1,
                4,
                SYNC_FLAGS_NONE,
                OS_CLOCK_MACH_ABSOLUTE_TIME,
                1,
            )
        };
        // A mismatch can succeed without reading errno in wait(), so touch the
        // actual worker's errno explicitly regardless of the native return code.
        let _ = errno();
        self.wake_one(&word);
        self.wake_all(&word);
    }
}

impl Platform for Native {
    fn now(&self) -> Monotonic {
        // SAFETY: plain libSystem call with a valid clock id; returns a value.
        Monotonic(unsafe { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) })
    }

    /// Reads `CLOCK_UPTIME_RAW` with `clock_gettime`. A failed call gives
    /// [`ClockError::Os`] with its `errno`; a reading that does not fit
    /// [`Monotonic`] gives [`ClockError::OutOfRange`]. Never a substitute time.
    fn try_now(&self) -> Result<Monotonic, ClockError> {
        read_monotonic(CLOCK_UPTIME_RAW)
    }

    fn unix_time_ms(&self) -> Option<u64> {
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is valid writable storage for one timespec.
        if unsafe { clock_gettime(CLOCK_REALTIME, &mut ts) } != 0 {
            return None;
        }
        let seconds = u64::try_from(ts.tv_sec).ok()?;
        let millis = u64::try_from(ts.tv_nsec).ok()? / 1_000_000;
        seconds.checked_mul(1000)?.checked_add(millis)
    }

    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        let addr = word_ptr(word);
        let rc = match deadline {
            None => {
                // SAFETY: `addr` is a live, 4-aligned u32; size matches.
                unsafe { os_sync_wait_on_address(addr, u64::from(expected), 4, SYNC_FLAGS_NONE) }
            }
            Some(deadline) => {
                let remaining = match timed_wait(deadline, self.try_now()) {
                    TimedWait::Sleep(remaining) => remaining.get(),
                    TimedWait::End(result) => return result,
                };
                // SAFETY: as above; the clock id and non-zero timeout satisfy the contract.
                unsafe {
                    os_sync_wait_on_address_with_timeout(
                        addr,
                        u64::from(expected),
                        4,
                        SYNC_FLAGS_NONE,
                        OS_CLOCK_MACH_ABSOLUTE_TIME,
                        remaining,
                    )
                }
            }
        };
        if rc < 0 && errno() == ETIMEDOUT {
            return WaitResult::TimedOut;
        }
        // EINTR, EFAULT, ENOMEM and EINVAL fall through: re-check and retry. The
        // kernel may run short of its own memory here and return early.
        WaitResult::Returned
    }

    fn wake_one(&self, word: &AtomicU32) {
        // SAFETY: `addr` is a live u32; ENOENT (no waiters) is fine to ignore.
        unsafe { os_sync_wake_by_address_any(word_ptr(word), 4, SYNC_FLAGS_NONE) };
    }

    fn wake_all(&self, word: &AtomicU32) {
        // SAFETY: as in `wake_one`.
        unsafe { os_sync_wake_by_address_all(word_ptr(word), 4, SYNC_FLAGS_NONE) };
    }

    /// This backend's one static guard: every native read in the process shares its mark.
    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        Some(&GUARD)
    }
}

impl PlatformInit for Native {
    #[cfg(target_pointer_width = "64")]
    fn prepare_deadline_service(
        &'static self,
        memory: &crate::memory::StartupMemory,
        request: crate::transport::DeadlineServiceRequest,
    ) -> Result<crate::transport::PreparedDeadlineService, crate::transport::error::StartupError>
    {
        crate::transport::PreparedDeadlineService::prepare_native(memory, self, request)
    }

    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        for chunk in out.chunks_mut(GETENTROPY_MAX) {
            // SAFETY: `chunk` is writable and at most GETENTROPY_MAX bytes.
            if unsafe { getentropy(chunk.as_mut_ptr().cast(), chunk.len()) } != 0 {
                return Err(PlatformError {
                    op: PlatformOp::Entropy,
                    code: errno(),
                });
            }
        }
        Ok(())
    }

    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError> {
        // SAFETY: plain libSystem call.
        let page = unsafe { getpagesize() };
        let mask = super::page_mask(usize::try_from(page).unwrap_or(0))?;
        let (start, end, aligned_end) = super::aligned_bounds(ptr, len, mask)?;
        // SAFETY: the caller promised the range is writable and owned.
        unsafe { super::touch_pages(ptr as usize, end, mask.wrapping_add(1))? };
        // SAFETY: `start..aligned_end` covers only pages the caller owns or shares
        // with its own static storage; `mlock` does not write to it.
        if unsafe { mlock(start as *const c_void, aligned_end.wrapping_sub(start)) } != 0 {
            return Err(PlatformError {
                op: PlatformOp::Prefault,
                code: errno(),
            });
        }
        Ok(())
    }

    fn runtime(&'static self) -> &'static dyn Platform {
        RUNTIME
    }
}

#[cfg(test)]
mod tests {
    use super::{read_clock, read_monotonic, timed_wait, Native, TimedWait, CLOCK_UPTIME_RAW};
    use crate::platform::atomic::AtomicU32;
    use crate::platform::{
        monotonic_from_timespec, ClockError, Monotonic, MonotonicGuard, Platform, PlatformInit,
        WaitResult, NATIVE,
    };
    use core::ffi::c_int;

    // No clock has this id: Darwin's `clock_gettime` knows a small set of
    // `clockid_t` values (CLOCK_REALTIME 0 to CLOCK_THREAD_CPUTIME_ID 16).
    const INVALID_CLOCK: u32 = u32::MAX;
    // Darwin's EINVAL. That clock_gettime fails with EINVAL for an unknown
    // clock id is a fact of libSystem, not of this crate.
    const EINVAL: c_int = 22;

    #[test]
    fn read_clock_with_an_invalid_clock_id_returns_none() {
        assert!(read_clock(INVALID_CLOCK).is_none());
    }

    #[test]
    fn a_failed_clock_call_maps_to_an_os_error_with_its_code() {
        assert_eq!(
            read_monotonic(INVALID_CLOCK),
            Err(ClockError::Os { code: EINVAL })
        );
    }

    #[test]
    fn a_valid_read_converts_exactly() {
        let read = read_clock(CLOCK_UPTIME_RAW);
        assert!(read.is_some(), "CLOCK_UPTIME_RAW could not be read");
        if let Some(ts) = read {
            assert!(ts.tv_sec >= 0 && (0..1_000_000_000).contains(&ts.tv_nsec));
            // The same reading in wider arithmetic, which cannot overflow.
            let exact = i128::from(ts.tv_sec) * 1_000_000_000 + i128::from(ts.tv_nsec);
            assert_eq!(
                monotonic_from_timespec(ts.tv_sec, ts.tv_nsec).map(|m| i128::from(m.0)),
                Ok(exact)
            );
        }
    }

    #[test]
    fn try_now_reads_the_clock_that_now_reads() {
        // `now()` reads CLOCK_UPTIME_RAW with clock_gettime_nsec_np, try_now
        // with clock_gettime: one clock in one unit, so a reading taken
        // between two of `now()` lies between them.
        for _ in 0..1000 {
            let before = NATIVE.now();
            let read = NATIVE.try_now();
            let after = NATIVE.now();
            assert!(
                matches!(read, Ok(r) if before <= r && r <= after),
                "{before:?} <= {read:?} <= {after:?}"
            );
        }
        assert!(read_monotonic(CLOCK_UPTIME_RAW).is_ok());
    }

    #[test]
    fn every_native_read_shares_the_one_static_guard() {
        let first = NATIVE.monotonic_guard();
        assert!(first.is_some(), "the macOS backend returned no guard");
        let same = |other: Option<&MonotonicGuard>| match (first, other) {
            (Some(a), Some(b)) => core::ptr::eq(a, b),
            _ => false,
        };
        assert!(same(NATIVE.monotonic_guard()));
        // Another Native value, and the runtime face handed to runtime code.
        assert!(same(Native.monotonic_guard()));
        assert!(same(NATIVE.runtime().monotonic_guard()));
    }

    /// The timed wait's decision before this change, from a reading:
    /// `Some(remaining)` to sleep, `None` for `TimedOut`.
    fn timed_wait_before(deadline: Monotonic, now: Monotonic) -> Option<u64> {
        let remaining = deadline.saturating_since(now);
        if remaining == 0 {
            return None;
        }
        Some(remaining)
    }

    #[test]
    fn a_good_read_keeps_the_timed_wait_decisions_of_before() {
        const TIMES: [u64; 9] = [
            0,
            1,
            2,
            999_999_999,
            1_000_000_000,
            u64::MAX / 2,
            u64::MAX - 2,
            u64::MAX - 1,
            u64::MAX,
        ];
        for deadline in TIMES.map(Monotonic) {
            for now in TIMES.map(Monotonic) {
                let decision = match timed_wait(deadline, Ok(now)) {
                    TimedWait::Sleep(remaining) => Ok(Some(remaining.get())),
                    TimedWait::End(WaitResult::TimedOut) => Ok(None),
                    TimedWait::End(other) => Err(other),
                };
                assert_eq!(
                    decision,
                    Ok(timed_wait_before(deadline, now)),
                    "deadline {deadline:?}, read {now:?}"
                );
            }
        }
    }

    #[test]
    fn a_failed_read_ends_the_timed_wait_at_once_as_returned() {
        let failures = [
            ClockError::Os { code: 22 },
            ClockError::NotReady,
            ClockError::SteppedBack,
            ClockError::OutOfRange,
        ];
        for deadline in [0, 1, u64::MAX].map(Monotonic) {
            for failure in failures {
                assert_eq!(
                    timed_wait(deadline, Err(failure)),
                    TimedWait::End(WaitResult::Returned)
                );
            }
        }
    }

    #[test]
    fn with_a_clock_that_reads_an_elapsed_deadline_times_out_without_sleeping() {
        // The word holds the expected value, so a sleep with no deadline left
        // would block this test: the read and the decision end it first.
        let word = AtomicU32::new(0);
        assert_eq!(
            Native.wait(&word, 0, Some(Monotonic(0))),
            WaitResult::TimedOut
        );
        let elapsed = NATIVE.now();
        assert_eq!(Native.wait(&word, 0, Some(elapsed)), WaitResult::TimedOut);
    }
}
