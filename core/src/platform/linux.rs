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

//! The Linux backend.
//!
//! Wait uses `FUTEX_WAIT_BITSET` with `FUTEX_BITSET_MATCH_ANY`, which measures
//! an absolute deadline against `CLOCK_MONOTONIC` unless `FUTEX_CLOCK_REALTIME`
//! is set. A wall-clock step therefore cannot move a deadline.
//!
//! Everything is process-private (`FUTEX_PRIVATE_FLAG`). There is deliberately
//! no shared-memory futex and no robust list: R40 forbids cross-process locks.

use crate::platform::atomic::AtomicU32;
use core::ffi::{c_int, c_long, c_uint, c_void};

use super::{
    ClockError, Monotonic, MonotonicGuard, Platform, PlatformError, PlatformInit, PlatformOp,
    WaitResult,
};

#[cfg(target_arch = "x86_64")]
const SYS_FUTEX: c_long = 202;
#[cfg(any(target_arch = "aarch64", target_arch = "riscv64"))]
const SYS_FUTEX: c_long = 98;

const FUTEX_WAIT_BITSET: c_int = 9;
const FUTEX_WAKE: c_int = 1;
const FUTEX_PRIVATE_FLAG: c_int = 128;
const FUTEX_BITSET_MATCH_ANY: u32 = 0xffff_ffff;

const CLOCK_REALTIME: c_int = 0;
const CLOCK_MONOTONIC: c_int = 1;
const ETIMEDOUT: c_int = 110;
const NANOS_PER_SECOND: u64 = 1_000_000_000;
const MAX_GETRANDOM: usize = 256;
const SC_PAGESIZE: c_int = 30;

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

extern "C" {
    fn syscall(num: c_long, ...) -> c_long;
    fn clock_gettime(clock_id: c_int, tp: *mut Timespec) -> c_int;
    fn __errno_location() -> *mut c_int;
    fn getrandom(buf: *mut c_void, buflen: usize, flags: c_uint) -> isize;
    fn mlock(addr: *const c_void, len: usize) -> c_int;
    fn sysconf(name: c_int) -> c_long;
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

// The one guard over this backend's CLOCK_MONOTONIC. `const`-initialized: no
// first-use state. Every Native value returns it, so every native read in the
// process shares one mark.
static GUARD: MonotonicGuard = MonotonicGuard::new();

const _: () = assert!(!core::mem::needs_drop::<Native>());

fn word_ptr(word: &AtomicU32) -> *mut u32 {
    word.as_ptr()
}

fn read_clock(clock: c_int) -> Option<Timespec> {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is valid writable storage for one timespec.
    if unsafe { clock_gettime(clock, &mut ts) } != 0 {
        return None;
    }
    Some(ts)
}

fn errno() -> c_int {
    // SAFETY: `__errno_location` returns this thread's errno location, always valid.
    unsafe { *__errno_location() }
}

/// Reads `clock` as a [`Monotonic`], reporting a failure instead of substituting a time.
///
/// A failed call gives [`ClockError::Os`] with the call's `errno`, read right
/// after the call. A reading that does not fit gives [`ClockError::OutOfRange`].
fn read_monotonic(clock: c_int) -> Result<Monotonic, ClockError> {
    let ts = read_clock(clock).ok_or_else(|| ClockError::Os { code: errno() })?;
    super::monotonic_from_timespec(ts.tv_sec, ts.tv_nsec)
}

impl Native {
    /// Exercise worker clock, untimed/timed futex, wake and errno entrypoints
    /// during initialization. This is not an exhaustive OS/loader/TLS proof.
    pub(crate) fn prepare_worker_thread(&self) {
        let word = AtomicU32::new(0);
        let _ = self.now();
        let _ = self.unix_time_ms();
        let _ = self.wait(&word, 1, None);
        // Linux wait passes every Some deadline to FUTEX_WAIT_BITSET, even an
        // elapsed one. The valid absolute timespec and mismatching private word
        // cannot block. No concurrent code can change the local word to one.
        let _ = self.wait(&word, 1, Some(Monotonic(1)));
        let _ = errno();
        self.wake_one(&word);
        self.wake_all(&word);
    }
}

impl Platform for Native {
    fn now(&self) -> Monotonic {
        // CLOCK_MONOTONIC cannot fail with a valid pointer on Linux. If it ever
        // did, zero ("arbitrary origin") only shortens a wait.
        let ts = read_clock(CLOCK_MONOTONIC).unwrap_or(Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        });
        let seconds = u64::try_from(ts.tv_sec).unwrap_or(0);
        let nanos = u64::try_from(ts.tv_nsec).unwrap_or(0);
        Monotonic(seconds.wrapping_mul(NANOS_PER_SECOND).wrapping_add(nanos))
    }

    /// Reads `CLOCK_MONOTONIC`. A failed call gives [`ClockError::Os`] with its
    /// `errno`; a reading that does not fit [`Monotonic`] gives
    /// [`ClockError::OutOfRange`]. Never a substitute time.
    fn try_now(&self) -> Result<Monotonic, ClockError> {
        read_monotonic(CLOCK_MONOTONIC)
    }

    fn unix_time_ms(&self) -> Option<u64> {
        let ts = read_clock(CLOCK_REALTIME)?;
        let seconds = u64::try_from(ts.tv_sec).ok()?;
        let millis = u64::try_from(ts.tv_nsec).ok()? / 1_000_000;
        seconds.checked_mul(1000)?.checked_add(millis)
    }

    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        let timeout = deadline.map(|deadline| Timespec {
            tv_sec: (deadline.0 / NANOS_PER_SECOND) as i64,
            tv_nsec: (deadline.0 % NANOS_PER_SECOND) as i64,
        });
        let timeout_ptr = timeout
            .as_ref()
            .map_or(core::ptr::null(), |t| t as *const Timespec);
        // SAFETY: `word` is a live, aligned u32; the timespec outlives the syscall;
        // with WAIT_BITSET the timeout is an absolute CLOCK_MONOTONIC value.
        let rc = unsafe {
            syscall(
                SYS_FUTEX,
                word_ptr(word),
                FUTEX_WAIT_BITSET | FUTEX_PRIVATE_FLAG,
                expected,
                timeout_ptr,
                core::ptr::null::<u32>(),
                FUTEX_BITSET_MATCH_ANY,
            )
        };
        if rc == -1 && errno() == ETIMEDOUT {
            return WaitResult::TimedOut;
        }
        // EAGAIN (the value changed) and EINTR need only a re-check by the caller.
        WaitResult::Returned
    }

    fn wake_one(&self, word: &AtomicU32) {
        // SAFETY: `word` is a live u32.
        unsafe {
            syscall(
                SYS_FUTEX,
                word_ptr(word),
                FUTEX_WAKE | FUTEX_PRIVATE_FLAG,
                1_i32,
            )
        };
    }

    fn wake_all(&self, word: &AtomicU32) {
        // SAFETY: `word` is a live u32.
        unsafe {
            syscall(
                SYS_FUTEX,
                word_ptr(word),
                FUTEX_WAKE | FUTEX_PRIVATE_FLAG,
                i32::MAX,
            )
        };
    }

    /// This backend's one static guard: every native read in the process shares its mark.
    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        Some(&GUARD)
    }
}

impl PlatformInit for Native {
    #[cfg(all(
        target_env = "gnu",
        target_pointer_width = "64",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    ))]
    fn prepare_deadline_service(
        &'static self,
        memory: &crate::memory::StartupMemory,
        request: crate::transport::DeadlineServiceRequest,
    ) -> Result<crate::transport::PreparedDeadlineService, crate::transport::error::StartupError>
    {
        crate::transport::PreparedDeadlineService::prepare_native(memory, self, request)
    }

    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        for chunk in out.chunks_mut(MAX_GETRANDOM) {
            // SAFETY: `chunk` is writable. Flag 0: block only until the pool is ready.
            let got = unsafe { getrandom(chunk.as_mut_ptr().cast(), chunk.len(), 0) };
            if got < 0 || got.unsigned_abs() != chunk.len() {
                return Err(PlatformError {
                    op: PlatformOp::Entropy,
                    code: errno(),
                });
            }
        }
        Ok(())
    }

    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError> {
        // SAFETY: plain libc call.
        let page = unsafe { sysconf(SC_PAGESIZE) };
        let mask = super::page_mask(usize::try_from(page).unwrap_or(0))?;
        let (start, end, aligned_end) = super::aligned_bounds(ptr, len, mask)?;
        // SAFETY: the caller promised the range is writable and owned.
        unsafe { super::touch_pages(ptr as usize, end, mask.wrapping_add(1))? };
        // SAFETY: the range covers pages the caller owns or shares with its static storage.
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{read_clock, read_monotonic, Native, CLOCK_MONOTONIC};
    use crate::platform::{ClockError, MonotonicGuard, Platform, PlatformInit, NATIVE};
    use core::ffi::c_int;

    // No clock has this id: the kernel knows ids below MAX_CLOCKS (16) and
    // negative CPU-time and file-descriptor clock ids only.
    const INVALID_CLOCK: c_int = c_int::MAX;
    // Linux's EINVAL. That clock_gettime fails with EINVAL for an unknown
    // clock id is a fact of the kernel and libc, not of this crate.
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
    fn try_now_reads_the_monotonic_clock() {
        let first = NATIVE.try_now();
        let second = NATIVE.try_now();
        assert!(
            matches!((first, second), (Ok(a), Ok(b)) if b >= a),
            "two CLOCK_MONOTONIC reads: {first:?}, then {second:?}"
        );
        assert!(read_monotonic(CLOCK_MONOTONIC).is_ok());
    }

    #[test]
    fn every_native_read_shares_the_one_static_guard() {
        let first = NATIVE.monotonic_guard();
        assert!(first.is_some(), "the Linux backend returned no guard");
        let same = |other: Option<&MonotonicGuard>| match (first, other) {
            (Some(a), Some(b)) => core::ptr::eq(a, b),
            _ => false,
        };
        assert!(same(NATIVE.monotonic_guard()));
        // Another Native value, and the runtime face handed to runtime code.
        assert!(same(Native.monotonic_guard()));
        assert!(same(NATIVE.runtime().monotonic_guard()));
    }
}
