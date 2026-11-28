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

//! The platform layer: the only part of this crate that talks to an operating system.
//!
//! It sits below L1 (R45) and stays out of user code. Two traits, one per mode,
//! mirror the transport modes (R1, R2): a value of [`PlatformInit`] exists only
//! in initialization, and [`PlatformInit::runtime`] hands runtime code a value
//! that cannot reach back. Implementations must not allocate, panic or create
//! threads, and must not need any global state that requires first-use setup.
//!
//! Backends are chosen by `cfg` at build time. macOS is development only, with
//! no safety claim. QNX is source only until a toolchain exists; it has never
//! been compiled for or run on a real target (see `qnx.rs`).

pub(crate) mod atomic;
mod clock;
pub mod context;
pub(crate) mod exclusion;
pub(crate) mod prepared;
pub(crate) mod progress;

pub use clock::{ClockError, ClockFailure, MonotonicGuard};

// The fault-injected test backend. It exists only for tests and only where the
// target has 64-bit atomics; it is never part of a shipping build.
#[cfg(all(any(test, up_rust_test_hooks), target_has_atomic = "64"))]
#[doc(hidden)]
pub mod fault;

#[cfg(any(
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
#[doc(hidden)]
pub mod mcu;
#[cfg(any(
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
pub use mcu::Native;
#[cfg(any(
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
pub(crate) use mcu::{handoff, lending, try_handoff, try_lending, NativeInit};
// The MCU backend's decisions are pure functions; host test builds compile
// them on their own, so that their unit tests run (lib-all).
#[cfg(all(
    test,
    not(any(
        up_rust_native32_model = "cortex-m7-an500",
        up_rust_native32_model = "riscv32-sifive-e"
    ))
))]
#[path = "mcu/decision.rs"]
pub(crate) mod mcu_decision;

use crate::platform::atomic::AtomicU32;

#[cfg(any(target_os = "linux", check_linux_backend))]
pub mod linux;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use linux::native_init_for_tests;
#[cfg(target_os = "linux")]
pub use linux::Native;
#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    target_pointer_width = "64",
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
pub(crate) use linux::NativeInit;
#[cfg(target_os = "linux")]
pub(crate) use linux::{handoff, lending, try_handoff, try_lending};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::native_init_for_tests;
#[cfg(target_os = "macos")]
pub use macos::Native;
#[cfg(all(target_os = "macos", target_pointer_width = "64"))]
pub(crate) use macos::NativeInit;
#[cfg(target_os = "macos")]
pub(crate) use macos::{handoff, lending, try_handoff, try_lending};

#[cfg(any(target_os = "nto", target_os = "qnx", check_qnx_backend))]
pub mod qnx;
#[cfg(any(target_os = "nto", target_os = "qnx"))]
pub use qnx::Native;
#[cfg(any(target_os = "nto", target_os = "qnx"))]
pub(crate) use qnx::{handoff, lending, try_handoff, try_lending};

/// A monotonic instant, in nanoseconds since an unspecified origin.
///
/// Only differences are meaningful. This clock is never the wall clock: a step
/// of the system time must not move a deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Monotonic(pub u64);

impl Monotonic {
    /// `self + nanos`, saturating. A saturated deadline means "effectively never".
    #[must_use]
    pub const fn saturating_add(self, nanos: u64) -> Self {
        Self(self.0.saturating_add(nanos))
    }

    /// Nanoseconds from `earlier` to `self`, or zero if `earlier` is later.
    #[must_use]
    pub const fn saturating_since(self, earlier: Self) -> u64 {
        self.0.saturating_sub(earlier.0)
    }
}

/// How a [`Platform::wait`] ended.
///
/// A waiter must always re-check its condition afterwards: spurious returns are
/// allowed on every platform (interrupts, kernel memory pressure, racing wakes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitResult {
    /// Woken, or returned early for a reason that only requires a re-check.
    Returned,
    /// The deadline passed.
    TimedOut,
}

/// An initialization-time platform failure, as a plain value (no heap, no panic).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformError {
    /// The operation that failed.
    pub op: PlatformOp,
    /// The operating system error code, or zero if there is none.
    pub code: i32,
}

impl core::fmt::Display for PlatformError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let what = match self.op {
            PlatformOp::Entropy => "reading OS entropy failed",
            PlatformOp::Prefault => "making startup memory resident failed",
            PlatformOp::InvalidArgument => "invalid platform argument",
        };
        write!(f, "{what} (error code {})", self.code)
    }
}

impl core::error::Error for PlatformError {}

/// Which initialization operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlatformOp {
    /// Reading entropy for a seed.
    Entropy,
    /// Making a memory range resident and locked.
    Prefault,
    /// The requested range or size is invalid.
    InvalidArgument,
}

/// The native platform's runtime value as a static, for code that needs a
/// `&'static dyn Platform`.
///
/// It offers the runtime face only: [`Native`] does not implement
/// [`PlatformInit`]. A setup on the native platform is built with
/// [`TransportSetup::lending_in`](crate::transport::TransportSetup::lending_in)
/// or one of its siblings.
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "nto",
    target_os = "qnx",
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
pub static NATIVE: Native = Native;

/// Everything runtime code may ask of the platform.
///
/// Rules every implementation must keep: no heap, no panic, no thread creation,
/// no global state that needs first-use setup, and `wait` must not lose a wake
/// that happens after the caller observed `expected` (the classic futex contract).
pub trait Platform: Sync {
    /// The monotonic clock. Infallible by contract.
    fn now(&self) -> Monotonic;

    /// The monotonic clock, as a read that reports failure.
    ///
    /// A backend returns `Err` for a failed read instead of panicking or
    /// substituting another time. The provided body returns `Ok(self.now())`,
    /// so it never reports a failure. Of the backends shipped with this crate,
    /// Linux, macOS and QNX override it: a failed call gives [`ClockError::Os`]
    /// and a reading that does not fit [`Monotonic`] gives
    /// [`ClockError::OutOfRange`]. The MCU backend overrides it too:
    /// [`ClockError::NotReady`] before its boot entry, [`ClockError::SteppedBack`]
    /// for a reading below the highest it has accepted, and
    /// [`ClockError::OutOfRange`] when a device reading does not fit.
    ///
    /// This is a migration bridge: at the final migration `now` itself returns
    /// this `Result` and `try_now` is removed. A backend whose clock can fail
    /// overrides `try_now` now.
    ///
    /// # Errors
    /// Returns the backend's [`ClockError`] when the clock cannot be read.
    fn try_now(&self) -> Result<Monotonic, ClockError> {
        Ok(self.now())
    }

    /// The wall clock, in milliseconds since the Unix epoch, or `None` if it cannot be read.
    ///
    /// UUIDv7 timestamps and message TTLs are defined in wall time, so this clock
    /// is read at runtime. A failed read must not panic. This crate's callers
    /// substitute no time for it: a send route's setup refuses with
    /// [`StartupError::ClockUnavailable`](crate::transport::error::StartupError::ClockUnavailable)
    /// when the read that starts the route's message IDs fails;
    /// [`TransportSetup::enter_runtime`](crate::transport::TransportSetup::enter_runtime)
    /// refuses with
    /// [`StartupError::InvalidConfig`](crate::transport::error::StartupError::InvalidConfig)
    /// when its read fails; a later message ID reuses the last good reading; a
    /// message-TTL check refuses the message, since its expiry is unknown, and
    /// the receive path counts that refusal.
    fn unix_time_ms(&self) -> Option<u64>;

    /// Blocks the caller while `word` still holds `expected`, until a wake or `deadline`.
    ///
    /// May return early; callers re-check their condition. `None` waits
    /// indefinitely, so anything built on this should pass a deadline (R40).
    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult;

    /// Wakes at most one waiter blocked on `word`.
    fn wake_one(&self, word: &AtomicU32);

    /// Wakes all waiters blocked on `word`.
    fn wake_all(&self, word: &AtomicU32);

    /// The guard that every element read of this backend's monotonic clock shares.
    ///
    /// A backend whose values all read one clock can return one `static`
    /// [`MonotonicGuard`] here, so that every reader of that clock checks its
    /// readings against one high-water mark. The provided body returns `None`:
    /// no shared guard. Of the backends shipped with this crate, Linux, macOS,
    /// QNX and the MCU backend return their own static guard.
    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        None
    }
}

/// What only initialization may ask of the platform.
///
/// Nothing in runtime mode holds one of these.
pub trait PlatformInit: Sync {
    /// Initialization-only SDK-owned worker preparation, using the setup's own
    /// permanent storage. The opaque result cannot be implemented or constructed
    /// by a safe caller. It is correlated again with this exact setup before arm.
    /// Platform implementations without a worker remain explicitly incomplete.
    #[allow(
        clippy::result_large_err,
        reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
    )]
    fn prepare_deadline_service(
        &'static self,
        _memory: &crate::memory::StartupMemory,
        _request: crate::transport::DeadlineServiceRequest,
    ) -> Result<crate::transport::PreparedDeadlineService, crate::transport::error::StartupError>
    {
        Err(crate::transport::error::StartupError::DeadlineTiming {
            gap: crate::transport::TimingGap::BackendMissing,
            cleanup_code: None,
        })
    }

    /// Fills `out` with OS entropy. Used once, to seed message-ID generators.
    ///
    /// # Errors
    /// Returns a [`PlatformError`] with the operating system's error code.
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError>;

    /// Makes `[ptr, ptr + len)` resident: touches every page, then locks it where the
    /// platform can. After this, the first write in runtime mode takes no page fault.
    ///
    /// # Errors
    /// Returns a [`PlatformError`] when the range is invalid or cannot be locked.
    ///
    /// # Safety
    /// For nonzero `len`, the caller must supply a non-null `ptr` with provenance
    /// permitting writes to all `len` bytes within one live allocation. That
    /// entire extent must remain writable and exclusively available to this call
    /// until it returns, with no competing references or accesses and no placed
    /// values whose contents or destruction must be preserved. Alignment is that
    /// of `u8`; the range must not wrap the address space. For zero `len`, no
    /// pointee storage is required. The call may overwrite the supplied bytes;
    /// it does not take ownership of or deallocate the allocation.
    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError>;

    /// The runtime face of this platform, handed to runtime values at the mode change.
    fn runtime(&'static self) -> &'static dyn Platform;
}

/// Converts a `timespec`-shaped monotonic reading to [`Monotonic`], refusing a
/// reading that does not fit.
///
/// Shared by the backends whose clock call fills a `timespec` (Linux, macOS,
/// QNX).
/// A negative field, nanoseconds of one second or more, or a total that
/// overflows `u64` nanoseconds gives [`ClockError::OutOfRange`]. Checked
/// arithmetic only: no wrap, no saturation, no panic.
#[cfg(any(
    test,
    target_os = "linux",
    check_linux_backend,
    target_os = "macos",
    target_os = "nto",
    target_os = "qnx",
    check_qnx_backend
))]
pub(crate) fn monotonic_from_timespec(tv_sec: i64, tv_nsec: i64) -> Result<Monotonic, ClockError> {
    const NANOS_PER_SECOND: u64 = 1_000_000_000;
    let seconds = u64::try_from(tv_sec).map_err(|_| ClockError::OutOfRange)?;
    let nanos = u64::try_from(tv_nsec).map_err(|_| ClockError::OutOfRange)?;
    if nanos >= NANOS_PER_SECOND {
        return Err(ClockError::OutOfRange);
    }
    seconds
        .checked_mul(NANOS_PER_SECOND)
        .and_then(|whole| whole.checked_add(nanos))
        .map(Monotonic)
        .ok_or(ClockError::OutOfRange)
}

/// Page size is checked in one place so backends stay small.
#[cfg(any(target_os = "linux", target_os = "macos", check_linux_backend))]
pub(crate) fn page_mask(page: usize) -> Result<usize, PlatformError> {
    if page == 0 || !page.is_power_of_two() {
        return Err(PlatformError {
            op: PlatformOp::InvalidArgument,
            code: 0,
        });
    }
    Ok(page.wrapping_sub(1))
}

/// Touches every page of `[start, end)`. Shared by the backends.
///
/// # Safety
/// The range must be writable memory owned by the caller.
#[cfg(any(target_os = "linux", target_os = "macos", check_linux_backend))]
pub(crate) unsafe fn touch_pages(
    start: usize,
    end: usize,
    page: usize,
) -> Result<(), PlatformError> {
    let mut cursor = start;
    while cursor < end {
        // SAFETY: `cursor` stays in the caller's writable range.
        unsafe { core::ptr::write_volatile(cursor as *mut u8, 0) };
        cursor = cursor.checked_add(page).ok_or(PlatformError {
            op: PlatformOp::InvalidArgument,
            code: 0,
        })?;
    }
    if start < end {
        // SAFETY: `end - 1` is inside the caller's range because the range is non-empty.
        // Touching the last byte covers a range that ends just past a page start.
        unsafe { core::ptr::write_volatile(end.wrapping_sub(1) as *mut u8, 0) };
    }
    Ok(())
}

/// Page-aligned bounds of `[ptr, ptr + len)`, for `mlock`.
#[cfg(any(target_os = "linux", target_os = "macos", check_linux_backend))]
pub(crate) fn aligned_bounds(
    ptr: *mut u8,
    len: usize,
    mask: usize,
) -> Result<(usize, usize, usize), PlatformError> {
    let invalid = PlatformError {
        op: PlatformOp::InvalidArgument,
        code: 0,
    };
    let start = ptr as usize;
    let end = start.checked_add(len).ok_or(invalid)?;
    let aligned_end = end.checked_add(mask).ok_or(invalid)? & !mask;
    Ok((start & !mask, end, aligned_end))
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(target_os = "windows", target_env = "msvc", target_arch = "x86_64")
))]
pub(crate) mod deadline_atomic128;

#[cfg(test)]
mod tests {
    use super::{monotonic_from_timespec, ClockError, Monotonic};

    #[test]
    fn a_valid_timespec_reading_converts_to_nanoseconds() {
        assert_eq!(monotonic_from_timespec(0, 0), Ok(Monotonic(0)));
        assert_eq!(
            monotonic_from_timespec(12, 345_678_901),
            Ok(Monotonic(12_345_678_901))
        );
        assert_eq!(
            monotonic_from_timespec(0, 999_999_999),
            Ok(Monotonic(999_999_999))
        );
        // The largest reading that fits: u64::MAX nanoseconds.
        assert_eq!(
            monotonic_from_timespec(18_446_744_073, 709_551_615),
            Ok(Monotonic(u64::MAX))
        );
    }

    #[test]
    fn a_negative_timespec_field_is_out_of_range() {
        assert_eq!(monotonic_from_timespec(-1, 0), Err(ClockError::OutOfRange));
        assert_eq!(monotonic_from_timespec(0, -1), Err(ClockError::OutOfRange));
        assert_eq!(
            monotonic_from_timespec(i64::MIN, i64::MIN),
            Err(ClockError::OutOfRange)
        );
    }

    #[test]
    fn timespec_nanoseconds_of_one_second_or_more_are_out_of_range() {
        assert_eq!(
            monotonic_from_timespec(0, 1_000_000_000),
            Err(ClockError::OutOfRange)
        );
        assert_eq!(
            monotonic_from_timespec(1, i64::MAX),
            Err(ClockError::OutOfRange)
        );
    }

    #[test]
    fn a_timespec_reading_that_overflows_is_out_of_range() {
        // The seconds alone overflow u64 nanoseconds.
        assert_eq!(
            monotonic_from_timespec(18_446_744_074, 0),
            Err(ClockError::OutOfRange)
        );
        assert_eq!(
            monotonic_from_timespec(i64::MAX, 0),
            Err(ClockError::OutOfRange)
        );
        // The seconds fit; adding the nanoseconds overflows.
        assert_eq!(
            monotonic_from_timespec(18_446_744_073, 709_551_616),
            Err(ClockError::OutOfRange)
        );
    }
}
