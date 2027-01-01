// SPDX-License-Identifier: Apache-2.0
//! Standalone compile-fail UI test lane (`DIAGNOSTIC_ONLY`).
//!
//! Exercises compile-time rejections for `up-core`, `up-binding-core`, and `up-rust`
//! via `trybuild` (`tests/ui.rs`) without adding any dependencies to product crates.
#![forbid(unsafe_code)]
