<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-rust` Repository Guide

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` ·
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

## Branches

Active slices integrate on `proven-from-scratch` ahead of upstream `main`; CI runs on both.

## Layout

- `safety-core/`: Edition 2021, MSRV 1.89 (`1.100.1` pinned), `#![no_std]`, `#![forbid(unsafe_code)]`, zero
  external deps, wire-format-agnostic.
- `safety-bindings/`: Audited `#![no_std]` workspace (Edition 2021, MSRV 1.89, `1.100.1` pinned, zero external
  deps) for `up-binding-core` and `#[cfg(kani)]` harnesses.
- `qm/`: Non-safety-critical Edition 2024 `std` workspace (`up-rust`, zero wire/Protobuf deps,
  no formal extraction; ISO 26262 QM scope, no certification claim).
- `proofs/`: Lean 4.36 Aeneas refinement proofs and `proofs/SPEC_PIN.json`.
- `verification/elf/`: Bare-metal ELF probes and QEMU smoke suites.
- `verification/diagnostics/<lane>/`: Optional standalone diagnostic packages
  (`DIAGNOSTIC_ONLY`, zero wire/Protobuf deps).

## Verification Commands

All 5 bare-metal ISAs (`thumbv7em-none-eabihf`, `armv7r-none-eabihf`, `armv8r-none-eabihf`,
`riscv32imac-unknown-none-elf`, `aarch64-unknown-none-softfloat`) pass `up-elf-check@092ed51`
static ELF analysis within `4,096 B` stack (`0 B .data`, `24,000 B .bss` / `1,744–2,096 B` stack
in `up-core`; `0 B .data`, `9,676–9,680 B .bss` / `800–1,264 B` stack in `up-binding-core`) plus
5-ISA QEMU smoke (`QEMU_EMULATED_ONLY`).

```sh
# Stock Rust checks across safety-core, safety-bindings, and qm (+1.100.1):
for ws in safety-core safety-bindings qm; do
  cargo +1.100.1 fmt --manifest-path "${ws}/Cargo.toml" --check
  cargo +1.100.1 clippy --manifest-path "${ws}/Cargo.toml" --locked --offline --all-targets -- -D warnings
  cargo +1.100.1 test --manifest-path "${ws}/Cargo.toml" --locked --offline
  cargo +1.100.1 deny --manifest-path "${ws}/Cargo.toml" --config deny.toml --locked --offline check bans licenses sources
done

# Miri (Stacked Borrows & Tree Borrows):
MIRIFLAGS="-Zmiri-strict-provenance" \
  cargo +nightly-2026-12-01 miri test --manifest-path safety-bindings/Cargo.toml --locked --offline --lib --tests

# Lean proofs (in proofs/):
(cd proofs && lake --no-cache --wfail build)

# Standalone 5-ISA bare-metal ELF + QEMU smoke:
../up-verify-harness/up-elf-check/target/release/up-elf-check audit \
  --crate-dir safety-core/crates/up-core --probe verification/elf/probe.rs \
  --smoke verification/elf/smoke.rs --target all --stack-budget 4096 --qemu
```

## Docs & Trust Boundary

- **Docs**: [`README.md`](README.md), [`CONTRIBUTING.md`](CONTRIBUTING.md), [`NOTICE`](NOTICE),
  [`REUSE.toml`](REUSE.toml), and `../.agents/skills/up-dev/SKILL.md`.
- **Zeroization boundary**: `up-core` is `#![forbid(unsafe_code)]` and performs logical clearing
  only; hardware/compiler-barrier volatile erasure (`core::ptr::write_volatile` +
  `compiler_fence(Ordering::SeqCst)`) across all bytes and padding lives in
  `up-binding-core::scrub` (`ZeroizeOnDrop`, `ScrubRef`, `Scrubbing`) and `zeroize` in `qm/`.
