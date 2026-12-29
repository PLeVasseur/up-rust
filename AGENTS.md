<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-rust` Repository Guide

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` ·
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

## Branches

Active proven-from-scratch slices integrate on `proven-from-scratch` ahead of upstream `main`
promotion; CI runs on both `main` and `proven-from-scratch`.

## Layout

- `safety-core/`: Edition 2021, MSRV 1.88, `#![no_std]`, `#![forbid(unsafe_code)]`, zero
  external dependencies, wire-format-agnostic.
- `safety-bindings/`: Future audited `#![no_std]` workspace.
- `qm/`: Future Edition 2024 `std` workspace.
- `proofs/`: Lean 4.36 Aeneas refinement proofs and `proofs/SPEC_PIN.json`.
- `verification/elf/`: Bare-metal ELF probe and QEMU smoke suite.
- `verification/diagnostics/<lane>/`: Optional standalone diagnostic packages
  (`DIAGNOSTIC_ONLY`, zero wire/Protobuf dependencies).

## Verification Commands

On `+1.100.1` today, two bare-metal ISAs pass static ELF + QEMU within the `4,096 B` stack
budget (including align-64 slack): `riscv32imac` (`4,000 B`) and `thumbv7em` (`4,068 B`).
Targets `armv7r`, `armv8r`, and `aarch64` currently exceed `4,096 B` across `probe.rs` +
`up_core` leaf frames (`exercise_bus`, `reserve_frame`, `set_meta`, `validate`) and remain open
for the `C10b`/`M1` follow-up.

```sh
# Fast inner loop (`boundary`, `fmt`, `clippy`, `nextest`, `machete`) and boundary check:
up verify --fast
up boundary

# Tier 1 Rust + Miri (no Lean/QEMU required; `kani` is Tier 3):
up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri

# Full Tier 2 (`proofs` + the two passing +1.100.1 bare-metal ISAs):
up verify --elf-targets riscv32imac-unknown-none-elf,thumbv7em-none-eabihf

# Standalone Tier 2 proofs (auto-discovers pinned spec cache and Aeneas Lean backend):
up proofs

# Standalone bare-metal ELF/QEMU smoke:
up elf audit \
  --crate-dir safety-core/crates/up-core \
  --target riscv32imac-unknown-none-elf,thumbv7em-none-eabihf \
  --qemu

# Git hooks:
up git-hook pre-commit
up git-hook commit-msg .git/COMMIT_EDITMSG
```

## CLI, Recipes & Docs

- **Live CLI & recipes**: `up --help` and
  `just -f "${UP_HARNESS_DIR:-../up-verify-harness}/justfile" --list`.
- **Repository docs**: [`README.md`](README.md), [`CONTRIBUTING.md`](CONTRIBUTING.md),
  [`NOTICE`](NOTICE), and [`REUSE.toml`](REUSE.toml).
- **Developer skill**: `${UP_HARNESS_DIR:-../up-verify-harness}/.agents/skills/up-dev/SKILL.md`.
