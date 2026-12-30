// SPDX-License-Identifier: Apache-2.0
//! Shared-memory transport tests for the SDK and slot custody API.
//!
//! Mandatory Release Disclosures:
//! - `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! - `QEMU_EMULATED_ONLY` (`PRODUCT_QUALIFICATION_PASS = false`)
//! - Diagnostic lane only (`diagnostic_only = true`, zero qualification credit).
//!
//! All tests live in `tests/shm_binding_caller.rs`.
#![forbid(unsafe_code)]
