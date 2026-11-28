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

//! The QNX backend. **Source only: it has never been compiled for a QNX target
//! or run on one**, because no QNX toolchain exists in this project's
//! environment. It is type-checked on the development host with
//! `--cfg check_qnx_backend`. Treat it as a design sketch until an SDP build and
//! a run on a real target exist.
//!
//! QNX has no futex. `wait` and `wake` use a static table of pinned
//! `pthread_mutex_t` and `pthread_cond_t` buckets keyed by word address,
//! `const`-initialized, so there is no heap and no first-use state. Mutexes and
//! condition variables use the platform's default priority-inheritance protocol.
//! A condition variable is initialized with `CLOCK_MONOTONIC`, so a deadline is
//! a monotonic time and a wall-clock step cannot move it.
//!
//! Each bucket lock is held only while reading the word or waking, never while a
//! waiter sleeps (the condition variable releases it), so waiters on one address
//! cannot block wakes on another.

use crate::platform::atomic::{AtomicU32, Ordering};
use core::cell::UnsafeCell;
use core::ffi::c_int;

use super::{ClockError, Monotonic, MonotonicGuard, Platform, WaitResult};

mod init;
#[cfg(any(target_os = "nto", target_os = "qnx"))]
pub(crate) use self::init::{handoff, lending, try_handoff, try_lending};

const CLOCK_REALTIME: c_int = 0;
const CLOCK_MONOTONIC: c_int = 2;
const ETIMEDOUT: c_int = 260;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

/// QNX `sync_t`, the storage of both `pthread_mutex_t` and `pthread_cond_t`.
#[repr(C)]
struct SyncT {
    count: u32,
    owner: u32,
}

/// `_NTO_SYNC_NONRECURSIVE`, `_NTO_SYNC_INITIALIZER` on SDP 7.1 and later `nto`.
#[cfg(not(any(target_env = "nto71", target_env = "nto71_iosock", target_os = "qnx")))]
const MUTEX_INIT: SyncT = SyncT {
    count: 0x8000_0000,
    owner: 0xffff_ffff,
};
#[cfg(any(target_env = "nto71", target_env = "nto71_iosock"))]
const MUTEX_INIT: SyncT = SyncT {
    count: 0x8200_0000,
    owner: 0,
};
#[cfg(target_os = "qnx")]
const MUTEX_INIT: SyncT = SyncT {
    count: 0x8000_0000,
    owner: 0,
};

/// A condition variable initialized with `CLOCK_MONOTONIC` in its clock field.
const COND_INIT: SyncT = SyncT {
    count: CLOCK_MONOTONIC as u32,
    owner: 0xffff_fffb,
};

extern "C" {
    fn clock_gettime(clock_id: c_int, tp: *mut Timespec) -> c_int;
    fn pthread_mutex_lock(mutex: *mut SyncT) -> c_int;
    fn pthread_mutex_unlock(mutex: *mut SyncT) -> c_int;
    fn pthread_cond_timedwait(
        cond: *mut SyncT,
        mutex: *mut SyncT,
        abstime: *const Timespec,
    ) -> c_int;
    fn pthread_cond_signal(cond: *mut SyncT) -> c_int;
    fn pthread_cond_broadcast(cond: *mut SyncT) -> c_int;
    fn __get_errno_ptr() -> *mut c_int;
}

struct Bucket {
    mutex: UnsafeCell<SyncT>,
    cond: UnsafeCell<SyncT>,
}

// SAFETY: the pthread objects are only touched by pthread functions, which are
// thread-safe; the cells give them stable addresses.
unsafe impl Sync for Bucket {}

const BUCKET: Bucket = Bucket {
    mutex: UnsafeCell::new(MUTEX_INIT),
    cond: UnsafeCell::new(COND_INIT),
};
static BUCKETS: [Bucket; 64] = [BUCKET; 64];

fn bucket_for(word: &AtomicU32) -> &'static Bucket {
    // Words are at least 4-aligned; drop the low bits, then fold the address.
    let index = (word.as_ptr() as usize >> 2).wrapping_mul(2654435761) % BUCKETS.len();
    // `index` is reduced modulo the table length, so `get` always succeeds.
    match BUCKETS.get(index) {
        Some(bucket) => bucket,
        None => &BUCKET_FALLBACK,
    }
}

// Reached only if the modulo above were ever wrong; keeps this path panic-free.
static BUCKET_FALLBACK: Bucket = BUCKET;

/// The native platform. Stateless beyond the `const`-initialized bucket table.
#[derive(Clone, Copy, Debug, Default)]
pub struct Native;

const _: () = assert!(!core::mem::needs_drop::<Native>());

// The one guard over this backend's CLOCK_MONOTONIC. `const`-initialized: no
// first-use state. Every Native value returns it, so every native read in the
// process shares one mark.
static GUARD: MonotonicGuard = MonotonicGuard::new();

fn errno() -> c_int {
    // SAFETY: QNX's errno location for this thread, always valid.
    unsafe { *__get_errno_ptr() }
}

impl Platform for Native {
    fn now(&self) -> Monotonic {
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is valid writable storage; a failure leaves zero, which
        // only shortens a wait.
        unsafe { clock_gettime(CLOCK_MONOTONIC, &mut ts) };
        let seconds = u64::try_from(ts.tv_sec).unwrap_or(0);
        let nanos = u64::try_from(ts.tv_nsec).unwrap_or(0);
        Monotonic(seconds.wrapping_mul(NANOS_PER_SECOND).wrapping_add(nanos))
    }

    /// Reads `CLOCK_MONOTONIC`. A failed call gives [`ClockError::Os`] with its
    /// `errno`; a reading that does not fit [`Monotonic`] gives
    /// [`ClockError::OutOfRange`]. Never a substitute time.
    fn try_now(&self) -> Result<Monotonic, ClockError> {
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `clock_gettime` requires a valid clock id and a pointer to
        // writable storage for one `timespec`, which it fills on success.
        // This relies on the call not using the pointer after it returns; no
        // QNX document available here states that. `CLOCK_MONOTONIC` is QNX's
        // id for its monotonic clock. This relies on QNX declaring
        // `int clock_gettime(clockid_t, struct timespec *)` with `clockid_t`
        // an `int`, as this file's `extern` declaration does, and
        // `struct timespec { time_t tv_sec; long tv_nsec; }` with both fields
        // 64-bit on the 64-bit targets this backend is written for. The libc
        // crate declares QNX's ABI so, in 0.2.189 (the version this
        // workspace's Cargo.lock pins) and in 0.2.191; no QNX header is
        // available here to confirm it. `Timespec` is this file's `#[repr(C)]`
        // `{ i64, i64 }`, so `&mut ts` points to a live, aligned, writable
        // `timespec` that outlives the call. On 32-bit i686, where `long` is
        // 32 bits, QNX's struct is no larger than `Timespec`, and the call's
        // write still stays inside `ts`. The result is checked: on failure
        // `ts` is never used and the call's `errno` is reported.
        if unsafe { clock_gettime(CLOCK_MONOTONIC, &mut ts) } != 0 {
            return Err(ClockError::Os { code: errno() });
        }
        super::monotonic_from_timespec(ts.tv_sec, ts.tv_nsec)
    }

    fn unix_time_ms(&self) -> Option<u64> {
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is valid writable storage.
        if unsafe { clock_gettime(CLOCK_REALTIME, &mut ts) } != 0 {
            return None;
        }
        let seconds = u64::try_from(ts.tv_sec).ok()?;
        let millis = u64::try_from(ts.tv_nsec).ok()? / 1_000_000;
        seconds.checked_mul(1000)?.checked_add(millis)
    }

    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        let bucket = bucket_for(word);
        let deadline_spec = deadline.map(|deadline| Timespec {
            tv_sec: (deadline.0 / NANOS_PER_SECOND) as i64,
            tv_nsec: (deadline.0 % NANOS_PER_SECOND) as i64,
        });
        // The lock pairs with the wake path: a wake that stores the new value
        // before locking the bucket cannot slip between this check and the wait.
        // SAFETY: the bucket's objects live forever and are pthread-initialized statically.
        unsafe {
            pthread_mutex_lock(bucket.mutex.get());
        }
        let result = if word.load(Ordering::Acquire) != expected {
            WaitResult::Returned
        } else {
            let abstime = deadline_spec
                .as_ref()
                .map_or(core::ptr::null(), |t| t as *const Timespec);
            // SAFETY: as above; the timespec outlives the call.
            let rc =
                unsafe { pthread_cond_timedwait(bucket.cond.get(), bucket.mutex.get(), abstime) };
            if rc == ETIMEDOUT {
                WaitResult::TimedOut
            } else {
                WaitResult::Returned
            }
        };
        // SAFETY: the bucket mutex is held by this thread here.
        unsafe {
            pthread_mutex_unlock(bucket.mutex.get());
        }
        result
    }

    fn wake_one(&self, word: &AtomicU32) {
        let bucket = bucket_for(word);
        // SAFETY: statically initialized pthread objects; lock held only around the signal.
        unsafe {
            pthread_mutex_lock(bucket.mutex.get());
            pthread_cond_signal(bucket.cond.get());
            pthread_mutex_unlock(bucket.mutex.get());
        }
    }

    fn wake_all(&self, word: &AtomicU32) {
        let bucket = bucket_for(word);
        // SAFETY: statically initialized pthread objects; lock held only around the broadcast.
        unsafe {
            pthread_mutex_lock(bucket.mutex.get());
            pthread_cond_broadcast(bucket.cond.get());
            pthread_mutex_unlock(bucket.mutex.get());
        }
    }

    /// This backend's one static guard: every native read in the process shares its mark.
    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        Some(&GUARD)
    }
}

// The core gate's init-reach probe (see `init_reach_probe.rs`).
#[cfg(up_rust_init_reach_probe = "platform::qnx")]
#[path = "../init_reach_probe.rs"]
mod init_reach_probe;
