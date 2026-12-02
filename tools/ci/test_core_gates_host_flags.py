#!/usr/bin/env python3
# Copyright (c) 2026 Contributors to the Eclipse Foundation
# See the NOTICE file(s) distributed with this work for copyright ownership.
# Licensed under the Apache License, Version 2.0.
# SPDX-License-Identifier: Apache-2.0
"""Host-scoped RUSTFLAGS propagation and bare-metal isolation for check_core_gates."""
import pathlib
import subprocess
import tempfile
import unittest
from unittest import mock

import check_core_gates


LINUX_X64 = "x86_64-unknown-linux-gnu"
LINUX_X64_VAR = "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS"


class HostTargetFlagsTests(unittest.TestCase):
    def test_host_rustflags_var_matches_cargo_convention(self):
        self.assertEqual(check_core_gates.host_rustflags_var(LINUX_X64), LINUX_X64_VAR)
        self.assertEqual(
            check_core_gates.host_rustflags_var("aarch64-apple-darwin"),
            "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS",
        )

    def test_host_cargo_env_qnx_preserves_cx16_and_clears_global_rustflags(self):
        base = {
            "RUSTFLAGS": "-Dwarnings",
            "CARGO_ENCODED_RUSTFLAGS": "-Dwarnings",
            LINUX_X64_VAR: "-Dwarnings -C target-feature=+cmpxchg16b",
        }
        env = check_core_gates.host_cargo_env(
            LINUX_X64, base, extra_flags=("--cfg", "check_qnx_backend"), codegen_only=True
        )
        self.assertNotIn("RUSTFLAGS", env)
        self.assertNotIn("CARGO_ENCODED_RUSTFLAGS", env)
        self.assertEqual(
            env[LINUX_X64_VAR],
            "-C target-feature=+cmpxchg16b --cfg check_qnx_backend",
        )

    def test_host_cargo_env_consumer_keeps_cx16_and_strips_test_hooks(self):
        base = {
            "RUSTFLAGS": "-Dwarnings --cfg up_rust_test_hooks",
            "CARGO_ENCODED_RUSTFLAGS": "-Dwarnings\x1f--cfg\x1fup_rust_test_hooks",
            LINUX_X64_VAR: "-C target-feature=+cmpxchg16b --cfg up_rust_test_hooks --cfg=up_rust_test_hooks",
        }
        env = check_core_gates.host_cargo_env(LINUX_X64, base, strip_test_hooks=True)
        self.assertNotIn("RUSTFLAGS", env)
        self.assertNotIn("CARGO_ENCODED_RUSTFLAGS", env)
        self.assertEqual(env[LINUX_X64_VAR], "-C target-feature=+cmpxchg16b")

    def test_host_cargo_env_contract_merges_global_flags_without_shadowing(self):
        base = {
            "RUSTFLAGS": "-Dwarnings",
            LINUX_X64_VAR: "-C target-feature=+cmpxchg16b",
        }
        env = check_core_gates.host_cargo_env(LINUX_X64, base, inherit_global=True)
        self.assertNotIn("RUSTFLAGS", env)
        self.assertEqual(env[LINUX_X64_VAR], "-Dwarnings -C target-feature=+cmpxchg16b")

    def test_build_fixture_forwards_host_flags_and_bare_metal_never_receives_cx16(self):
        with tempfile.TemporaryDirectory(prefix="core-gates-host-") as tmp:
            target_dir = pathlib.Path(tmp)
            saved = (check_core_gates.COMMAND_LOG, check_core_gates.COMMAND_INDEX)
            self.addCleanup(
                lambda: (
                    setattr(check_core_gates, "COMMAND_LOG", saved[0]),
                    setattr(check_core_gates, "COMMAND_INDEX", saved[1]),
                )
            )
            with mock.patch.object(check_core_gates.Gates, "_print", return_value=LINUX_X64):
                gates = check_core_gates.Gates("1.88.0", target_dir)

            recorded: list[tuple[list[str], dict[str, str] | None]] = []

            def fake_run(cmd, **kwargs):
                recorded.append((list(cmd), kwargs.get("env")))
                if cmd[:3] == ["rustup", "target", "list"]:
                    return subprocess.CompletedProcess(
                        cmd,
                        0,
                        "thumbv7em-none-eabihf\nriscv32imac-unknown-none-elf\n",
                        "",
                    )
                return subprocess.CompletedProcess(cmd, 0, "", "")

            env_patch = {LINUX_X64_VAR: "-Dwarnings -C target-feature=+cmpxchg16b -C overflow-checks=off --cfg up_rust_test_hooks"}
            with (
                mock.patch.dict(check_core_gates.os.environ, env_patch, clear=True),
                mock.patch.object(
                    gates, "_build_contract", return_value=(["--cfg", 'up_rust_native32_model="host"'], "")
                ),
                mock.patch.object(check_core_gates, "run", side_effect=fake_run),
            ):
                gates._build_fixture(inject=False, fixture="panic_free")
                gates.bare_metal()

            rustc_calls = [cmd for cmd, _ in recorded if cmd and cmd[0] == "rustc"]
            self.assertEqual(len(rustc_calls), 2)
            for cmd in rustc_calls:
                self.assertIn("target-feature=+cmpxchg16b", cmd)
                self.assertIn("-Dwarnings", cmd)
                self.assertNotIn("up_rust_test_hooks", cmd)
                self.assertGreater(cmd.index("overflow-checks=on"), cmd.index("overflow-checks=off"))

            cargo_calls = [(cmd, env) for cmd, env in recorded if cmd and cmd[0] == "cargo"]
            self.assertEqual(len(cargo_calls), 2)
            for cmd, env in cargo_calls:
                self.assertIn("--target", cmd)
                self.assertNotIn("target-feature=+cmpxchg16b", " ".join(cmd))
                self.assertIsNotNone(env)
                self.assertIn("-Dwarnings", env.get("RUSTFLAGS", "") + env.get("CARGO_ENCODED_RUSTFLAGS", ""))
                self.assertNotIn("cmpxchg16b", env.get("RUSTFLAGS", ""))
                self.assertNotIn("cmpxchg16b", env.get("CARGO_ENCODED_RUSTFLAGS", ""))

    def test_direct_host_flags_strip_both_test_hook_cfg_spellings(self):
        flags = check_core_gates.host_target_flags(LINUX_X64, {
            LINUX_X64_VAR: "-Dwarnings --cfg up_rust_test_hooks --cfg=up_rust_test_hooks -C target-feature=+cmpxchg16b",
        })
        self.assertEqual(flags, ["-Dwarnings", "-C", "target-feature=+cmpxchg16b"])

    def test_reach_and_qnx_value_probes_keep_isa_without_host_warning_or_hook_flags(self):
        with tempfile.TemporaryDirectory(prefix="core-gates-qnx-flags-") as tmp:
            saved = check_core_gates.COMMAND_LOG
            self.addCleanup(setattr, check_core_gates, "COMMAND_LOG", saved)
            with mock.patch.object(check_core_gates.Gates, "_print", return_value=LINUX_X64):
                gates = check_core_gates.Gates("1.88.0", pathlib.Path(tmp))
            builds = []
            commands = []

            def fake_probe(name, flags, selection):
                builds.append((name, flags))
                return subprocess.CompletedProcess([], 0, "", "")

            def fake_run(cmd, **kwargs):
                commands.append(cmd)
                output = "thumbv7em-none-eabihf\n" if cmd[:3] == ["rustup", "target", "list"] else ""
                return subprocess.CompletedProcess(cmd, 0, output, "")

            with (
                mock.patch.dict(check_core_gates.os.environ, {
                    LINUX_X64_VAR: "-Dwarnings --cfg up_rust_test_hooks -C target-feature=+cmpxchg16b",
                }, clear=True),
                mock.patch.object(gates, "_build_contract", return_value=([], "")),
                mock.patch.object(gates, "_probe_build", side_effect=fake_probe),
                mock.patch.object(gates, "fail"),
                mock.patch.object(check_core_gates, "run", side_effect=fake_run),
            ):
                gates.init_reach_probe()
                gates.native_value_probe()
            qnx_reach = [flags for name, flags in builds if name.startswith("qnx-")]
            qnx_value = [cmd for cmd in commands if cmd[0] == "rustc" and any("/qnx/" in token for token in cmd)]
            self.assertEqual(len(qnx_reach), 4)
            self.assertEqual(len(qnx_value), 2)
            for flags in qnx_reach + qnx_value:
                self.assertIn("target-feature=+cmpxchg16b", flags)
                self.assertNotIn("-Dwarnings", flags)
                self.assertNotIn("up_rust_test_hooks", flags)
            for name, flags in builds:
                if name.startswith("host-"):
                    self.assertNotIn("-Dwarnings", flags)
                    self.assertIn("target-feature=+cmpxchg16b", flags)
                if name.startswith("mcu-"):
                    self.assertNotIn("target-feature=+cmpxchg16b", flags)

    def test_artifact_dep_dirs_supports_cargo_1_100_per_unit_layout_and_1_88_deps(self):
        with tempfile.TemporaryDirectory(prefix="core-gates-deps-") as tmp:
            target_dir = pathlib.Path(tmp)
            deps_dir = target_dir / "debug" / "deps"
            deps_dir.mkdir(parents=True)
            unit_a = target_dir / "debug" / "build" / "up-rust-core" / "06ce0e4e4a742e6a" / "out"
            unit_b = target_dir / "debug" / "build" / "up-rust" / "aabbccddeeff0011" / "out"
            stdout = "\n".join([
                '{"reason":"compiler-artifact","target":{"name":"up_rust_core"},"filenames":["'
                + str(unit_a / "libup_rust_core-06ce0e4e4a742e6a.rlib")
                + '"]}',
                '{"reason":"compiler-artifact","target":{"name":"up_rust"},"filenames":["'
                + str(unit_b / "libup_rust-aabbccddeeff0011.rlib")
                + '"]}',
            ])
            libs, dirs = check_core_gates.cargo_artifact_libraries_and_dep_dirs(stdout, target_dir)
            self.assertEqual(libs["up_rust_core"], str(unit_a / "libup_rust_core-06ce0e4e4a742e6a.rlib"))
            self.assertEqual(libs["up_rust"], str(unit_b / "libup_rust-aabbccddeeff0011.rlib"))
            self.assertEqual(dirs, [str(deps_dir), str(unit_a), str(unit_b)])


if __name__ == "__main__":
    unittest.main()
