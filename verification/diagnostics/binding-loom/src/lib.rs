// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Standalone diagnostic Loom 0.7.3 runner linked directly against real `up-binding-core`
//! compiled under `--cfg loom` (zero shadow-model clones; zero external dependencies in
//! `safety-bindings/Cargo.toml` or `safety-bindings/Cargo.lock`).
//!
//! The runner uses `jq` to select the libraries emitted by Cargo.
//!
//! Covers 30 exhaustive Loom models across all 7 concurrent primitives of `up-binding-core`:
//! * `counter` (5 models): `PortableCounter64`
//! * `ring` (3 models): `SpscRing`
//! * `slot_pool` (4 models): `SpscSlotPool`, `SlotTx`, `SlotRx`, `SlotWrite`, `SlotRead`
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

    #[test]
    fn exhaustive_loom_models_against_real_up_binding_core() {
        let _ = (
            core::any::type_name::<loom::model::Builder>(),
            core::any::type_name::<up_core::RefusalCode>(),
            core::any::type_name::<up_binding_core::platform::RevokeFence>(),
        );

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let binding_lib =
            manifest_dir.join("../../../safety-bindings/crates/up-binding-core/src/lib.rs");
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
        assert_eq!(metric_count, 30);
        assert_eq!(passed, metric_count);
    }
}
