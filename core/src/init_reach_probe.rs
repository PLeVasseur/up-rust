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

//! A compile probe: no runtime-path module can reach a backend's
//! initialization value. Only the core gate's init-reach step
//! (`tools/ci/check_core_gates.py`) builds it.
//!
//! Each listed runtime-path module declares this file as its child module
//! `init_reach_probe`, under `cfg(up_rust_init_reach_probe = "<its path>")`. A
//! child module can name everything its parent can, the parent's private items
//! included. Each item below, selected by one more value of the same cfg, tries
//! from there to name a backend's private static `NATIVE_INIT` by its path, to
//! build a `NativeInit` outside the backend's `init` module, or to use the
//! backend's runtime value `Native` as a `&'static dyn PlatformInit`. The step
//! builds core once for each module and item. For the first two kinds it
//! expects that build to fail with exactly one error, of the expected code, at
//! the item's lines here: if the module could reach the value, the item would
//! compile and the step would fail. While `Native` implements `PlatformInit`,
//! the step expects the third kind to compile.
//!
//! Without that cfg nothing of this file is compiled.

#[cfg(up_rust_init_reach_probe = "value:linux")]
fn names_the_linux_value() {
    let _ = &crate::platform::linux::init::NATIVE_INIT;
}

#[cfg(up_rust_init_reach_probe = "value:macos")]
fn names_the_macos_value() {
    let _ = &crate::platform::macos::init::NATIVE_INIT;
}

#[cfg(up_rust_init_reach_probe = "value:qnx")]
fn names_the_qnx_value() {
    let _ = &crate::platform::qnx::init::NATIVE_INIT;
}

#[cfg(up_rust_init_reach_probe = "value:mcu")]
fn names_the_mcu_value() {
    let _ = &crate::platform::mcu::init::NATIVE_INIT;
}

// The type as `crate::platform` re-exports it for the backend compiled in.
#[cfg(up_rust_init_reach_probe = "type")]
fn builds_the_type() {
    let _ = crate::platform::NativeInit { _sealed: () };
}

// QNX's type, where only the QNX backend's own probe can name it: the
// type-check build re-exports no QNX initialization item.
#[cfg(up_rust_init_reach_probe = "type:qnx")]
fn builds_the_qnx_type() {
    let _ = crate::platform::qnx::init::NativeInit { _sealed: () };
}

// `NATIVE`, the runtime value of the backend compiled in, as an initialization
// value.
#[cfg(up_rust_init_reach_probe = "coerce")]
fn coerces_the_runtime_value() {
    let _: &'static dyn crate::platform::PlatformInit = &crate::platform::NATIVE;
}

// QNX's runtime value, for the QNX type-check build, where
// `crate::platform::NATIVE` is the host backend's value.
#[cfg(up_rust_init_reach_probe = "coerce:qnx")]
fn coerces_the_qnx_runtime_value() {
    let _: &'static dyn crate::platform::PlatformInit = &crate::platform::qnx::Native;
}
