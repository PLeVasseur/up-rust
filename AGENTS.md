<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-rust` Repository Guide

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` ·
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

## Branches

Active slices integrate on `proven-from-scratch` ahead of upstream `main`; CI runs on both.

## Layout

- `safety-core/`: Edition 2021, MSRV 1.88, `#![no_std]`, `#![forbid(unsafe_code)]`, zero
  external deps, wire-format-agnostic.
- `safety-bindings/`: Audited `#![no_std]` workspace (Edition 2021, MSRV 1.88, zero external
  deps) for `up-binding-core` and `#[cfg(kani)]` harnesses.
- `qm/`: Non-safety-critical Edition 2024 `std` workspace (`up-rust`, zero wire/Protobuf deps,
  no formal extraction; ISO 26262 QM scope, no certification claim).
- `proofs/`: Lean 4.36 Aeneas refinement proofs and `proofs/SPEC_PIN.json`.
- `verification/elf/`: Bare-metal ELF probes and QEMU smoke suites.
- `verification/diagnostics/<lane>/`: Optional standalone diagnostic packages
  (`DIAGNOSTIC_ONLY`, zero wire/Protobuf deps).

## Verification Commands

All 5 bare-metal ISAs (`thumbv7em-none-eabihf`, `armv7r-none-eabihf`, `armv8r-none-eabihf`,
`riscv32imac-unknown-none-elf`, `aarch64-unknown-none-softfloat`) pass `up-elf-check@ad77034`
static ELF analysis within `4,096 B` stack (`0 B .data`, `24,000 B .bss` / `1,744–2,096 B` stack
in `up-core`; `0 B .data`, `9,676–9,680 B .bss` / `800–1,264 B` stack in `up-binding-core`) plus
5-ISA QEMU smoke (`QEMU_EMULATED_ONLY`).

```sh
# Fast inner loop (`boundary`, `fmt`, `clippy`, `nextest`, `machete`) and boundary check:
up verify --fast
up boundary

# Tier 1 Rust + Miri (no Lean/QEMU; `kani` is Tier 3):
up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri

# Full Tier 2 (`proofs` + 5 bare-metal ISAs) and standalone proofs:
up verify
up proofs

# Standalone 5-ISA bare-metal ELF + QEMU smoke:
up elf audit --crate-dir safety-core/crates/up-core --target all --stack-budget 4096 --qemu

# Git hooks:
up git-hook pre-commit
up git-hook commit-msg .git/COMMIT_EDITMSG
```

## CLI, Docs & Trust Boundary

- **Live CLI & recipes**: `up --help` and
  `just -f "${UP_HARNESS_DIR:-../up-verify-harness}/justfile" --list`.
- **Docs**: [`README.md`](README.md), [`CONTRIBUTING.md`](CONTRIBUTING.md), [`NOTICE`](NOTICE),
  [`REUSE.toml`](REUSE.toml), and `../up-verify-harness/.agents/skills/up-dev/SKILL.md`.
- **Zeroization boundary**: `up-core` is `#![forbid(unsafe_code)]` and performs logical clearing
  only; hardware/compiler-barrier volatile erasure (`core::ptr::write_volatile` +
  `compiler_fence(Ordering::SeqCst)`) across all bytes and padding lives in
  `up-binding-core::scrub` (`ZeroizeOnDrop`, `ScrubRef`, `Scrubbing`) and `zeroize` in `qm/`.
