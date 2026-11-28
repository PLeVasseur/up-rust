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

//! The Linux backend's initialization value, `NativeInit`: entropy, prefault
//! and the runtime face.
//!
//! `NATIVE_INIT` has no visibility qualifier, so only this module and its
//! descendants can name it. Code elsewhere reaches the value only:
//! - inside a new `TransportSetup` that `lending`, `try_lending`, `handoff` or
//!   `try_handoff` builds; the setup keeps it privately and gives runtime
//!   values only its runtime face;
//! - as the `self` that `prepare_deadline_service` hands down the
//!   deadline-worker preparation chain;
//! - through `Native`'s `PlatformInit` impl below, which delegates to it;
//! - in core's unit-test build, through `native_init_for_tests`.
//!
//! `NativeInit` can be named in the whole crate, but no value of it can be made
//! outside this module: its one field is private here.

use core::ffi::{c_int, c_long, c_uint, c_void};

use super::{errno, Native, RUNTIME};
use crate::platform::{Platform, PlatformError, PlatformInit, PlatformOp};
#[cfg(target_os = "linux")]
use crate::{
    memory::StartupMemory,
    transport::{
        binding::{BindingSetup, HandoffRuntime, LendingRuntime},
        error::{SetupRefused, StartupError},
        TransportSetup,
    },
};

const MAX_GETRANDOM: usize = 256;
const SC_PAGESIZE: c_int = 30;

extern "C" {
    fn getrandom(buf: *mut c_void, buflen: usize, flags: c_uint) -> isize;
    fn mlock(addr: *const c_void, len: usize) -> c_int;
    fn sysconf(name: c_int) -> c_long;
}

/// The Linux backend's initialization-only services. Its one value is private
/// to this module.
pub(crate) struct NativeInit {
    _sealed: (),
}

static NATIVE_INIT: NativeInit = NativeInit { _sealed: () };

impl PlatformInit for NativeInit {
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

// Temporary: `Native` still implements `PlatformInit`, so that code passing
// `&NATIVE` or another `Native` value as an initialization value keeps its
// behaviour. Each initialization-only method delegates to `NATIVE_INIT`, and
// `runtime` returns the same canonical value. This impl is to be removed,
// leaving `Native` with the runtime face only.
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
        NATIVE_INIT.prepare_deadline_service(memory, request)
    }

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
        RUNTIME
    }
}

/// `TransportSetup::lending_on` on this backend's initialization value.
///
/// # Errors
/// As `TransportSetup::lending_on`.
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn native_init_for_tests() -> &'static NativeInit {
    &NATIVE_INIT
}
