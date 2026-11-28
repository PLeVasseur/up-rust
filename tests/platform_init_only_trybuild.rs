/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! Which public paths reach the native platform's initialization-only
//! services, entropy and prefault.
//!
//! Each case tries one public path from a caller's crate to those services
//! through the native platform value: `NATIVE`, a `Native` value, `Native`'s
//! paths, the trait as `up_rust::two_mode` re-exports it, the runtime face
//! (`&dyn Platform`) and the crate-private `NativeInit`. A case that calls a
//! method imports `PlatformInit` first, so the trait being out of scope is not
//! what stops it. rustc gives those cases the same `E0599` output with or
//! without the import, so the run checks the import in each of them
//! ([`IMPORTING`]) before it runs the cases. [`CASES`] gives each case's
//! expected result. The positive
//! case builds a setup with the public `*_in` constructors and uses `NATIVE` as
//! a `&'static dyn Platform`.
//!
//! `Native` does not implement `PlatformInit`, so every case except the
//! positive one fails to compile: a method call with `E0599`, a `PlatformInit`
//! bound or coercion with `E0277`, and the `NativeInit` name with `E0603`.
//!
//! Cases are recorded per compiler role: `tests/ui/platform_init_only` on the
//! current compiler and `tests/ui/platform_init_only_msrv` on the MSRV, as the
//! two-mode harness does. Each role directory's `linux/` and `macos/` cases
//! are added on that platform alone, by directory, so that no case holds a
//! `#[cfg]`: `platform::linux` exists on Linux only, and rustc's note for the
//! `NativeInit` case names the re-export of the backend compiled in.
//! The `.stderr` files are recorded under the policy entry's command,
//! `cargo test --locked --all-features --test platform_init_only_trybuild`,
//! without test hooks: an `E0277` note can list `PlatformInit`'s other
//! implementors, and `test-util` adds `TestClock` to them. Re-record with
//! `TRYBUILD=overwrite` on the matching toolchain and platform. The `.rs` cases
//! in the MSRV directory are copies; a test pins them.
#![cfg(all(feature = "test-util", any(target_os = "linux", target_os = "macos")))]

use std::path::Path;

const CURRENT: &str = "tests/ui/platform_init_only";
const MSRV: &str = "tests/ui/platform_init_only_msrv";
/// The platform-specific subdirectories of each role directory.
const PLATFORMS: [&str; 2] = ["linux", "macos"];

/// How a case is expected to build.
#[derive(Clone, Copy)]
enum Expect {
    /// Compiles and runs.
    Pass,
    /// Does not compile, with the recorded `.stderr`.
    Fail,
}

/// Every case of a role directory, by its path there, with its expected result.
const CASES: &[(&str, Expect)] = &[
    ("native_static_entropy.rs", Expect::Fail),
    ("native_prefault_fn.rs", Expect::Fail),
    ("native_unit_entropy.rs", Expect::Fail),
    ("native_value_bound.rs", Expect::Fail),
    ("native_static_as_dyn_init.rs", Expect::Fail),
    ("linux/linux_native_entropy.rs", Expect::Fail),
    ("runtime_face_entropy.rs", Expect::Fail),
    ("two_mode_trait_bound.rs", Expect::Fail),
    ("linux/native_init_type.rs", Expect::Fail),
    ("macos/native_init_type.rs", Expect::Fail),
    ("positive_in_constructors_and_runtime_face.rs", Expect::Pass),
];

/// The cases, in each role directory, that call a method with `PlatformInit`
/// imported, and stop with `E0599`.
const IMPORTING: [&str; 4] = [
    "native_static_entropy.rs",
    "native_unit_entropy.rs",
    "linux/linux_native_entropy.rs",
    "runtime_face_entropy.rs",
];
/// The import line each [`IMPORTING`] case must hold.
const IMPORT: &str = "use up_rust_core::platform::PlatformInit as _;";

/// Each [`IMPORTING`] case, in both role directories, holds [`IMPORT`] as a
/// line of its own.
fn assert_trait_imports() {
    for dir in [CURRENT, MSRV] {
        for name in IMPORTING {
            let path = Path::new(dir).join(name);
            let text = std::fs::read_to_string(&path).expect("case");
            assert!(
                text.lines().any(|line| line.trim() == IMPORT),
                "{} must hold `{IMPORT}`",
                path.display()
            );
        }
    }
}

fn rustc_version() -> String {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .expect("rustc --version");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn platform_init_only_cases() {
    let dir = if rustc_version().starts_with("rustc 1.88.0") {
        MSRV
    } else {
        CURRENT
    };
    assert_trait_imports();
    let cases = trybuild::TestCases::new();
    for (name, expect) in CASES {
        if (name.starts_with("linux/") && !cfg!(target_os = "linux"))
            || (name.starts_with("macos/") && !cfg!(target_os = "macos"))
        {
            continue;
        }
        let path = format!("{dir}/{name}");
        match expect {
            Expect::Pass => cases.pass(path),
            Expect::Fail => cases.compile_fail(path),
        }
    }
}

/// The table lists every case of each role directory, and the MSRV copies do
/// not drift from the cases they mirror.
#[test]
fn cases_are_listed_and_msrv_cases_are_exact_copies() {
    let names = |dir: &str| -> Vec<String> {
        let mut names = Vec::new();
        for sub in [""].into_iter().chain(PLATFORMS) {
            let path = Path::new(dir).join(sub);
            for entry in std::fs::read_dir(&path).expect("case directory") {
                let path = entry.expect("entry").path();
                if path.extension().is_some_and(|ext| ext == "rs") {
                    let file = path.file_name().expect("file name").to_string_lossy();
                    names.push(if sub.is_empty() {
                        file.into_owned()
                    } else {
                        format!("{sub}/{file}")
                    });
                }
            }
        }
        names.sort();
        names
    };
    let mut listed: Vec<String> = CASES.iter().map(|(name, _)| (*name).to_owned()).collect();
    listed.sort();
    let cases = names(CURRENT);
    assert_eq!(cases, listed, "the table must list exactly the cases");
    assert_eq!(cases, names(MSRV), "the case lists must match");
    for name in cases {
        let current = std::fs::read(Path::new(CURRENT).join(&name)).expect("case");
        let copy = std::fs::read(Path::new(MSRV).join(&name)).expect("copy");
        assert_eq!(current, copy, "{name:?} differs from its MSRV copy");
    }
}
