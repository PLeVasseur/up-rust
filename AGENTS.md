<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-rust` Repository Guide

- **Branches:** Active proven-from-scratch slices integrate on `proven-from-scratch` ahead of upstream `main` promotion; CI runs on both `main` and `proven-from-scratch`.
- **Layout:** `safety-core/` (Edition 2021, MSRV 1.88, `#![no_std]`, `#![forbid(unsafe_code)]`, 0 external deps, wire-agnostic), `safety-bindings/` (future audited `#![no_std]` workspace), `qm/` (future Edition 2024 `std` workspace), `proofs/` (Lean 4.36 Aeneas refinements + `proofs/SPEC_PIN.json`), `verification/elf/` (bare-metal probe/smoke), optional `verification/diagnostics/<lane>/` (`DIAGNOSTIC_ONLY`, 0 wire/Protobuf deps).
- **Commands:**
  - `up verify --fast` (`boundary`, `fmt`, `clippy`, `nextest`, `machete`) · `up boundary`
  - Tier 1 Rust + Miri/Kani (`boundary`, `fmt`, `clippy`, `doc`, `nextest`, `deny`, `hack`, `machete`, `miri`, `kani`): `up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri,kani`
  - Full Tier 2 (`proofs` + `riscv32imac-unknown-none-elf`, which passes static ELF + QEMU on `+1.100.1` today; ARM static ELF targets `thumbv7em`/`armv7r`/`armv8r`/`aarch64` remain open for the `M1` probe rerun): `up verify --elf-targets riscv32imac-unknown-none-elf`
  - Standalone `up proofs` (auto-discovers pinned spec cache and Aeneas Lean backend) · Bare-metal ELF/QEMU: `up elf audit --crate-dir safety-core/crates/up-core --target riscv32imac-unknown-none-elf --qemu`
  - `up git-hook pre-commit` · `up git-hook commit-msg .git/COMMIT_EDITMSG`
- **Live CLI & recipes:** `up --help` · `just -f ../up-verify-harness/justfile --list`.
- **Docs & skill:** [`README.md`](README.md) · [`CONTRIBUTING.md`](CONTRIBUTING.md) · [`NOTICE`](NOTICE) · [`REUSE.toml`](REUSE.toml) · `../up-verify-harness/.agents/skills/up-dev/SKILL.md`.
- **Disclosures:** `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` · `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`.
