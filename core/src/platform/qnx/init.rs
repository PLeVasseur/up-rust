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

//! The QNX backend's initialization value, `NativeInit`: entropy, prefault
//! and the runtime face.
//!
//! `NATIVE_INIT` has no visibility qualifier, so only this module and its
//! descendants can name it. Code elsewhere reaches the value only:
//! - inside a new `TransportSetup` that `lending`, `try_lending`, `handoff` or
//!   `try_handoff` builds; the setup keeps it privately and gives runtime
//!   values only its runtime face;
//! - through `Native`'s `PlatformInit` impl below, which delegates to it;
//! - in core's unit-test build, through `native_init_for_tests`.
//!
//! `NativeInit` can be named in the whole crate, but no value of it can be made
//! outside this module: its one field is private here.

use core::ffi::{c_int, c_long, c_void};

use super::{errno, Native};
use crate::platform::{Platform, PlatformError, PlatformInit, PlatformOp};
#[cfg(any(target_os = "nto", target_os = "qnx"))]
use crate::{
    memory::StartupMemory,
    transport::{
        binding::{BindingSetup, HandoffRuntime, LendingRuntime},
        error::{SetupRefused, StartupError},
        TransportSetup,
    },
};

const SC_PAGESIZE: c_int = 11;
const O_RDONLY: c_int = 0;

extern "C" {
    fn open(path: *const u8, flags: c_int, ...) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn mlock(addr: *const c_void, len: usize) -> c_int;
    fn sysconf(name: c_int) -> c_long;
}

/// The QNX backend's initialization-only services. Its one value is private
/// to this module.
pub(crate) struct NativeInit {
    _sealed: (),
}

static NATIVE_INIT: NativeInit = NativeInit { _sealed: () };

impl PlatformInit for NativeInit {
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        let failed = |code| PlatformError {
            op: PlatformOp::Entropy,
            code,
        };
        // SAFETY: the path is a valid NUL-terminated string.
        let fd = unsafe { open(c"/dev/urandom".as_ptr().cast(), O_RDONLY) };
        if fd < 0 {
            return Err(failed(errno()));
        }
        let mut filled = 0_usize;
        while filled < out.len() {
            let rest = out.get_mut(filled..).ok_or(failed(0))?;
            // SAFETY: `rest` is writable for `rest.len()` bytes.
            let got = unsafe { read(fd, rest.as_mut_ptr().cast(), rest.len()) };
            if got <= 0 {
                let code = errno();
                // SAFETY: `fd` is an open descriptor owned here.
                unsafe { close(fd) };
                return Err(failed(code));
            }
            filled = filled.wrapping_add(got.unsigned_abs());
        }
        // SAFETY: `fd` is an open descriptor owned here.
        unsafe { close(fd) };
        Ok(())
    }

    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError> {
        // SAFETY: plain libc call.
        let page = unsafe { sysconf(SC_PAGESIZE) };
        let page = usize::try_from(page).unwrap_or(0);
        let invalid = PlatformError {
            op: PlatformOp::InvalidArgument,
            code: 0,
        };
        if page == 0 || !page.is_power_of_two() {
            return Err(invalid);
        }
        let mask = page.wrapping_sub(1);
        let start = (ptr as usize) & !mask;
        let end = (ptr as usize).checked_add(len).ok_or(invalid)?;
        let aligned_end = end.checked_add(mask).ok_or(invalid)? & !mask;
        let mut cursor = ptr as usize;
        while cursor < end {
            // SAFETY: `cursor` stays in the caller's writable range.
            unsafe { core::ptr::write_volatile(cursor as *mut u8, 0) };
            cursor = cursor.checked_add(page).ok_or(invalid)?;
        }
        if len != 0 {
            // SAFETY: `end - 1` is inside the range because `len != 0`.
            unsafe { core::ptr::write_volatile(end.wrapping_sub(1) as *mut u8, 0) };
        }
        // SAFETY: the range covers pages the caller owns or shares with its static storage.
        if unsafe { mlock(start as *const c_void, aligned_end.wrapping_sub(start)) } != 0 {
            return Err(PlatformError {
                op: PlatformOp::Prefault,
                code: errno(),
            });
        }
        Ok(())
    }

    // The face is a `Native`, the backend's runtime value.
    fn runtime(&'static self) -> &'static dyn Platform {
        &Native
    }
}

// Temporary: `Native` still implements `PlatformInit`, so that code passing
// `&NATIVE` or another `Native` value as an initialization value keeps its
// behaviour. Each initialization-only method delegates to `NATIVE_INIT`, and
// `runtime` returns the `Native` value itself. This impl is to be removed,
// leaving `Native` with the runtime face only.
impl PlatformInit for Native {
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        NATIVE_INIT.entropy(out)
    }

    unsafe fn prefault(&self, ptr: *mut u8, len: usize) -> Result<(), PlatformError> {
        // SAFETY: the callee is `NativeInit`'s `PlatformInit::prefault`, so its
        // contract is that trait method's `# Safety`, every obligation of which
        // concerns `ptr`, `len` and the range they give. This function's own
        // contract is the same `# Safety` (caller precondition). It passes the
        // caller's `ptr` and `len` unchanged and touches neither the range nor
        // anything else before the call, so each obligation holds at the call
        // exactly as the caller supplied it, for the whole call. The result is
        // returned unchanged; nothing is retained.
        unsafe { NATIVE_INIT.prefault(ptr, len) }
    }

    fn runtime(&'static self) -> &'static dyn Platform {
        self
    }
}

/// `TransportSetup::lending_on` on this backend's initialization value.
///
/// # Errors
/// As `TransportSetup::lending_on`.
#[cfg(any(target_os = "nto", target_os = "qnx"))]
#[allow(
    clippy::result_large_err,
    reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
)]
pub(crate) fn lending<S>(memory: &StartupMemory, binding: S) -> Result<TransportSetup, StartupError>
where
    S: BindingSetup,
    S::Running: LendingRuntime,
{
    TransportSetup::lending_on(memory, &NATIVE_INIT, binding)
}

/// `TransportSetup::try_lending_on` on this backend's initialization value.
///
/// # Errors
/// As `TransportSetup::try_lending_on`.
#[cfg(any(target_os = "nto", target_os = "qnx"))]
#[allow(
    clippy::result_large_err,
    reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
)]
pub(crate) fn try_lending<S>(
    memory: &StartupMemory,
    binding: S,
) -> Result<TransportSetup, SetupRefused<S>>
where
    S: BindingSetup,
    S::Running: LendingRuntime,
{
    TransportSetup::try_lending_on(memory, &NATIVE_INIT, binding)
}

/// `TransportSetup::handoff_on` on this backend's initialization value.
///
/// # Errors
/// As `TransportSetup::handoff_on`.
#[cfg(any(target_os = "nto", target_os = "qnx"))]
#[allow(
    clippy::result_large_err,
    reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
)]
pub(crate) fn handoff<S>(memory: &StartupMemory, binding: S) -> Result<TransportSetup, StartupError>
where
    S: BindingSetup,
    S::Running: HandoffRuntime,
{
    TransportSetup::handoff_on(memory, &NATIVE_INIT, binding)
}

/// `TransportSetup::try_handoff_on` on this backend's initialization value.
///
/// # Errors
/// As `TransportSetup::try_handoff_on`.
#[cfg(any(target_os = "nto", target_os = "qnx"))]
#[allow(
    clippy::result_large_err,
    reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
)]
pub(crate) fn try_handoff<S>(
    memory: &StartupMemory,
    binding: S,
) -> Result<TransportSetup, SetupRefused<S>>
where
    S: BindingSetup,
    S::Running: HandoffRuntime,
{
    TransportSetup::try_handoff_on(memory, &NATIVE_INIT, binding)
}

/// The initialization value, for core's own unit tests that hand it to a
/// crate-private function or read its runtime face.
#[cfg(all(test, any(target_os = "nto", target_os = "qnx")))]
pub(crate) fn native_init_for_tests() -> &'static NativeInit {
    &NATIVE_INIT
}
