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

//! The MCU backend's initialization value, `NativeInit`: entropy, prefault
//! and the runtime face.
//!
//! `NATIVE_INIT` has no visibility qualifier, so only this module and its
//! descendants can name it. Code elsewhere reaches the value only:
//! - inside a new `TransportSetup` that `lending`, `try_lending`, `handoff` or
//!   `try_handoff` builds; the setup keeps it privately and gives runtime
//!   values only its runtime face;
//! - as the `self` that `prepare_deadline_service` hands down the
//!   deadline-worker preparation chain;
//! - with `cfg(up_rust_mcu_service_control)`, inside the worker that
//!   `prepare_control_worker` prepares for the image control;
//! - through `Native`'s `PlatformInit` impl below, which delegates to it.
//!
//! `NativeInit` can be named in the whole crate, but no value of it can be made
//! outside this module: its one field is private here.

use super::{ready, Native, BOOT, RUNTIME};
use crate::platform::{Platform, PlatformError, PlatformInit, PlatformOp};
use crate::{
    memory::StartupMemory,
    transport::{
        binding::{BindingSetup, HandoffRuntime, LendingRuntime},
        error::{SetupRefused, StartupError},
        TransportSetup,
    },
};

/// The MCU backend's initialization-only services. Its one value is private
/// to this module.
pub(crate) struct NativeInit {
    _sealed: (),
}

static NATIVE_INIT: NativeInit = NativeInit { _sealed: () };

impl PlatformInit for NativeInit {
    fn runtime(&'static self) -> &'static dyn Platform {
        RUNTIME
    }
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        let error = PlatformError {
            op: PlatformOp::Entropy,
            code: 0,
        };
        // SAFETY: bounded slice copying and checked cursor arithmetic only;
        // caller's exclusive slice cannot alias this private BOOT storage.
        // No reference to the private state or seed cursor escapes the interval.
        unsafe {
            BOOT.with(|s| {
                let bytes = s.resources.ok_or(error)?.entropy;
                let end = s.entropy_used.checked_add(out.len()).ok_or(error)?;
                let source = bytes.get(s.entropy_used..end).ok_or(error)?;
                out.copy_from_slice(source);
                s.entropy_used = end;
                Ok(())
            })
        }
    }
    /// Resident-RAM images require no OS prefault operation. The trait's caller
    /// extent/provenance contract is retained; this backend dereferences nothing.
    unsafe fn prefault(&self, _: *mut u8, _: usize) -> Result<(), PlatformError> {
        if ready() {
            Ok(())
        } else {
            Err(PlatformError {
                op: PlatformOp::Prefault,
                code: 0,
            })
        }
    }
    fn prepare_deadline_service(
        &'static self,
        memory: &crate::memory::StartupMemory,
        request: crate::transport::DeadlineServiceRequest,
    ) -> Result<crate::transport::PreparedDeadlineService, crate::transport::error::StartupError>
    {
        crate::transport::PreparedDeadlineService::prepare_native(memory, self, request)
    }
}

// Temporary: `Native` still implements `PlatformInit`, so that code passing
// `&NATIVE` or another `Native` value as an initialization value keeps its
// behaviour. Each initialization-only method delegates to `NATIVE_INIT`, and
// `runtime` returns the same canonical value. This impl is to be removed,
// leaving `Native` with the runtime face only.
impl PlatformInit for Native {
    fn runtime(&'static self) -> &'static dyn Platform {
        RUNTIME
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
    fn prepare_deadline_service(
        &'static self,
        memory: &crate::memory::StartupMemory,
        request: crate::transport::DeadlineServiceRequest,
    ) -> Result<crate::transport::PreparedDeadlineService, crate::transport::error::StartupError>
    {
        NATIVE_INIT.prepare_deadline_service(memory, request)
    }
}

/// `TransportSetup::lending_on` on this backend's initialization value.
///
/// # Errors
/// As `TransportSetup::lending_on`.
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

/// The image control's deadline worker, prepared on this backend's
/// initialization value.
///
/// # Errors
/// As `service::prepare`.
#[cfg(up_rust_mcu_service_control)]
#[allow(
    clippy::result_large_err,
    reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
)]
pub(crate) fn prepare_control_worker(
    memory: &StartupMemory,
    signal: &'static crate::signal::Signal,
) -> Result<super::service::Worker, StartupError> {
    super::service::prepare(memory, &NATIVE_INIT, signal)
}
