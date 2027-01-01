// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Standalone diagnostic Loom 0.7.3 runner linked directly against real `up-binding-core`
//! compiled under `--cfg loom` (zero shadow-model clones; zero `#[cfg(loom)] pub` items;
//! zero external dependencies in `safety-bindings/Cargo.toml` or `safety-bindings/Cargo.lock`).
//!
//! The runner uses `jq` to select the libraries emitted by Cargo and runs `clippy-driver`
//! against `up-binding-core` under `--cfg loom` with the workspace lint table before running
//! the Loom test binary.
//!
//! Covers 31 exhaustive Loom models across all 7 concurrent primitives of `up-binding-core`:
//! * `counter` (5 models): `PortableCounter64`
//! * `ring` (3 models): `SpscRing`
//! * `slot_pool` (5 models): `SpscSlotPool`, `SlotTx`, `SlotRx`, `SlotWrite`, `SlotRead`
//! * `snapshot` (5 models): `SeqLockCopy`, `SeqLockWriter`, `SeqLockReader`, `SeqStamp`
//! * `teardown` (10 models): `RevokeFence`, `Active`, `PinnedForeignOwner`, `ActiveRef`, `TeardownBarriers`
//! * `static_once` (3 models): `StaticOnce<T>`, `StaticOnce<MaybeUninit<T>>`

#[cfg(test)]
mod driver {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    fn resolve_rustc() -> PathBuf {
        std::env::var_os("RUSTC")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("CARGO")
                    .map(|c| PathBuf::from(c).with_file_name("rustc"))
                    .filter(|p| p.exists())
            })
            .unwrap_or_else(|| PathBuf::from("rustc"))
    }

    fn locate_profile_dir(exe: &Path) -> PathBuf {
        exe.ancestors()
            .skip(1)
            .find_map(|a| {
                matches!(a.file_name()?.to_str()?, "deps" | "build").then(|| a.parent())?
            })
            .or_else(|| exe.parent().and_then(Path::parent))
            .unwrap_or_else(|| panic!("cannot infer target profile dir from {}", exe.display()))
            .to_path_buf()
    }

    fn resolve_cargo_artifacts(
        manifest_path: &Path,
        profile_dir: &Path,
    ) -> (BTreeSet<PathBuf>, PathBuf, PathBuf) {
        let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        cmd.args(
            "test --lib --no-run --locked --offline --message-format=json --manifest-path"
                .split_whitespace(),
        )
        .arg(manifest_path);
        if std::env::var_os("CARGO_TARGET_DIR").is_none()
            && let Some(target_dir) = profile_dir.parent()
        {
            cmd.arg("--target-dir").arg(target_dir);
        }
        match profile_dir.file_name().and_then(|n| n.to_str()) {
            Some("release") => cmd.arg("--release"),
            Some("debug") | None => &mut cmd,
            Some(other) => cmd.args(["--profile", other]),
        };
        let mut cargo = cmd
            .stdout(Stdio::piped())
            .spawn()
            .expect("query Cargo artifacts");
        let artifacts = Command::new("jq")
            .args([
                "-j",
                r#"
                select(.reason == "compiler-artifact")
                | .target.name as $name
                | .filenames[]
                | select(endswith(".rlib") or endswith(".so") or endswith(".dylib"))
                | $name, "\u0000", ., "\u0000"
            "#,
            ])
            .stdin(cargo.stdout.take().expect("piped Cargo output"))
            .output()
            .expect("run jq on Cargo artifact messages");
        assert!(cargo.wait().expect("wait for Cargo").success());
        assert!(
            artifacts.status.success(),
            "{}",
            String::from_utf8_lossy(&artifacts.stderr)
        );

        let mut dep_dirs = BTreeSet::new();
        let mut loom_rlib = None;
        let mut core_rlib = None;
        let output = String::from_utf8(artifacts.stdout).expect("UTF-8 artifact paths");
        let mut fields = output.split_terminator('\0');
        while let Some(name) = fields.next() {
            let path = PathBuf::from(fields.next().expect("Cargo artifact path"));
            dep_dirs.insert(path.parent().expect("artifact directory").to_path_buf());
            if !path.extension().is_some_and(|ext| ext == "rlib") {
                continue;
            }
            let slot = match name {
                "loom" => &mut loom_rlib,
                "up_core" => &mut core_rlib,
                _ => continue,
            };
            assert!(
                slot.replace(path.clone())
                    .is_none_or(|previous| previous == path),
                "ambiguous {name} .rlib"
            );
        }
        (
            dep_dirs,
            loom_rlib.expect("missing libloom .rlib"),
            core_rlib.expect("missing libup_core .rlib"),
        )
    }

    fn resolve_clippy_driver(rustc: &Path) -> PathBuf {
        let out = Command::new(rustc)
            .args(["--print", "sysroot"])
            .output()
            .expect("query rustc sysroot");
        assert!(out.status.success(), "rustc --print sysroot failed");
        let sysroot = String::from_utf8(out.stdout).expect("UTF-8 sysroot path");
        let bin = if cfg!(windows) {
            "clippy-driver.exe"
        } else {
            "clippy-driver"
        };
        let driver = PathBuf::from(sysroot.trim()).join("bin").join(bin);
        assert!(
            driver.is_file(),
            "missing clippy-driver at {}",
            driver.display()
        );
        driver
    }

    const LOOM_CLIPPY_LINTS: &[&str] = &[
        "-Dunsafe_code",
        "-Dunsafe_op_in_unsafe_fn",
        "-Ddead_code",
        "-Dmissing_docs",
        "-Dmissing_debug_implementations",
        "-Dunused_must_use",
        "-Dunreachable_pub",
        "-Delided_lifetimes_in_paths",
        "-Dunexpected_cfgs",
        "-Fclippy::disallowed_methods",
        "-Fclippy::disallowed_types",
        "-Fclippy::disallowed_macros",
        "-Dclippy::ignore_without_reason",
        "-Dclippy::undocumented_unsafe_blocks",
        "-Dclippy::multiple_unsafe_ops_per_block",
        "-Dclippy::missing_safety_doc",
        "-Dclippy::arithmetic_side_effects",
        "-Dclippy::indexing_slicing",
        "-Dclippy::cast_possible_truncation",
        "-Dclippy::cast_sign_loss",
        "-Dclippy::cast_possible_wrap",
        "-Dclippy::unwrap_used",
        "-Dclippy::expect_used",
        "-Dclippy::panic",
        "-Dclippy::todo",
        "-Dclippy::unimplemented",
        "-Dclippy::unreachable",
        "-Dclippy::std_instead_of_core",
        "-Dclippy::alloc_instead_of_core",
        "-Dclippy::must_use_candidate",
        "-Dclippy::missing_errors_doc",
        "-Dclippy::return_self_not_must_use",
        "-Dclippy::should_implement_trait",
        "-Dclippy::wrong_self_convention",
        "-Dclippy::new_ret_no_self",
        "-Dclippy::self_named_constructors",
        "-Dclippy::unnecessary_wraps",
        "-Dclippy::fn_params_excessive_bools",
        "-Dclippy::struct_excessive_bools",
        "-Dclippy::too_many_arguments",
        "-Dclippy::large_types_passed_by_value",
        "-Dclippy::result_large_err",
        "-Dclippy::large_enum_variant",
        "-Dwarnings",
    ];

    fn run_clippy_cfg_loom(
        rustc: &Path,
        clippy_conf_dir: &Path,
        dep_dirs: &BTreeSet<PathBuf>,
        loom_rlib: &Path,
        core_rlib: &Path,
        out_dir: &Path,
        binding_lib: &Path,
    ) {
        let clippy_driver = resolve_clippy_driver(rustc);
        let rmeta = out_dir.join("libup_binding_core.rmeta");
        let mut cmd = Command::new(&clippy_driver);
        cmd.env("CLIPPY_CONF_DIR", clippy_conf_dir);
        for dir in dep_dirs {
            cmd.arg(format!("-Ldependency={}", dir.display()));
        }
        let output = cmd
            .args([
                "--emit=metadata",
                "--crate-name=up_binding_core",
                "--crate-type=rlib",
                "--edition=2021",
                "--cfg=loom",
                "--check-cfg=cfg(docsrs,test)",
                "--check-cfg=cfg(kani)",
                "--check-cfg=cfg(charon)",
                "--check-cfg=cfg(loom)",
                &format!("--extern=loom={}", loom_rlib.display()),
                &format!("--extern=up_core={}", core_rlib.display()),
            ])
            .args(LOOM_CLIPPY_LINTS)
            .arg("-o")
            .arg(&rmeta)
            .arg(binding_lib)
            .output()
            .unwrap_or_else(|e| panic!("invoke {}: {e}", clippy_driver.display()));
        if !output.status.success() {
            let _ = fs::remove_dir_all(out_dir);
            panic!(
                "clippy-driver --cfg=loom failed for {}:\n{}\n{}",
                binding_lib.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
    }

    #[test]
    fn exhaustive_loom_models_against_real_up_binding_core() {
        let _ = (
            core::any::type_name::<loom::model::Builder>(),
            core::any::type_name::<up_core::RefusalCode>(),
            core::any::type_name::<up_binding_core::platform::RevokeFence>(),
        );

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let safety_bindings_dir = manifest_dir.join("../../../safety-bindings");
        let binding_lib = safety_bindings_dir.join("crates/up-binding-core/src/lib.rs");
        let suite_lib = manifest_dir.join("loom_suite/lib.rs");
        assert!(binding_lib.is_file());
        assert!(suite_lib.is_file());

        let profile_dir = locate_profile_dir(&std::env::current_exe().expect("current_exe"));
        let (mut dep_dirs, loom_rlib, core_rlib) =
            resolve_cargo_artifacts(&manifest_dir.join("Cargo.toml"), &profile_dir);

        let out_dir = profile_dir.join(format!("binding-loom-rustc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("create binding-loom rustc scratch dir");

        let rustc = resolve_rustc();
        run_clippy_cfg_loom(
            &rustc,
            &safety_bindings_dir,
            &dep_dirs,
            &loom_rlib,
            &core_rlib,
            &out_dir,
            &binding_lib,
        );

        let compile =
            |dirs: &BTreeSet<PathBuf>, extra: &[String], flags: &str, out: &Path, src: &Path| {
                let mut cmd = Command::new(&rustc);
                for dir in dirs {
                    cmd.arg(format!("-Ldependency={}", dir.display()));
                }
                let output = cmd
                    .args([
                        "-Copt-level=2",
                        "-Cdebug-assertions=on",
                        "-Dwarnings",
                        &format!("--extern=loom={}", loom_rlib.display()),
                        &format!("--extern=up_core={}", core_rlib.display()),
                    ])
                    .args(extra)
                    .args(flags.split_whitespace())
                    .arg("-o")
                    .arg(out)
                    .arg(src)
                    .output()
                    .unwrap_or_else(|e| panic!("invoke rustc for {}: {e}", src.display()));
                if !output.status.success() {
                    let _ = fs::remove_dir_all(&out_dir);
                    panic!(
                        "failed to compile {}:\n{}\n{}",
                        src.display(),
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr),
                    );
                }
            };

        let binding_rlib = out_dir.join("libup_binding_core.rlib");
        compile(
            &dep_dirs,
            &[],
            "--crate-name=up_binding_core --crate-type=rlib --edition=2021 --cfg=loom \
             --check-cfg=cfg(docsrs,test) --check-cfg=cfg(kani) \
             --check-cfg=cfg(charon) --check-cfg=cfg(loom)",
            &binding_rlib,
            &binding_lib,
        );

        dep_dirs.insert(out_dir.clone());
        let suite_bin = out_dir.join("binding_loom_suite");
        compile(
            &dep_dirs,
            &[format!(
                "--extern=up_binding_core={}",
                binding_rlib.display()
            )],
            "--crate-name=binding_loom_suite --test --edition=2024 -Funsafe_code",
            &suite_bin,
            &suite_lib,
        );

        let run = Command::new(&suite_bin)
            .arg("--nocapture")
            .output()
            .expect("execute binding_loom_suite");
        let _ = fs::remove_dir_all(&out_dir);

        let stdout = String::from_utf8_lossy(&run.stdout);
        let stderr = String::from_utf8_lossy(&run.stderr);
        print!("{stdout}");
        eprint!("{stderr}");
        assert!(
            run.status.success(),
            "Loom suite failed ({:?})",
            run.status.code()
        );
        let metric_count = stdout
            .lines()
            .filter(|l| l.contains("LOOM_METRIC name="))
            .count();
        let passed: usize = stdout
            .lines()
            .find_map(|l| {
                let (n, rest) = l
                    .strip_prefix("test result: ok. ")?
                    .split_once(" passed; ")?;
                assert!(rest.starts_with("0 failed; 0 ignored;"), "bad summary: {l}");
                n.parse().ok()
            })
            .expect("missing test result summary");
        assert_eq!(metric_count, 31);
        assert_eq!(passed, metric_count);
    }
}
