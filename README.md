<!-- SPDX-License-Identifier: Apache-2.0 -->
# up-rust (proven from scratch)

A Rust implementation of [uProtocol](https://github.com/eclipse-uprotocol), grown slice by
slice with machine-checked evidence. Active slice integration lands on the
`proven-from-scratch` integration branch ahead of upstream `main` cutover; CI runs on both
`main` and `proven-from-scratch`.

**PRODUCTION = NO-GO · SILICON_QUALIFICATION = NO-GO · ASIL-B = NO-GO.** Emulation evidence is
`QEMU_EMULATED_ONLY` and `PRODUCT_QUALIFICATION_PASS = false`. No qualified toolchain build,
ECU silicon, or safety case exists yet.

## Layout

- **`safety-core/`**: Cargo workspace, Rust Edition 2021, MSRV 1.88
  (`safety-core/rust-toolchain.toml`, `safety-core/clippy.toml`), `#![no_std]`,
  `#![forbid(unsafe_code)]`, no external dependencies, and its own `Cargo.lock`.
  Wire-format-agnostic.
- **`safety-bindings/`** *(added by later slices)*: Nested audited-binding `#![no_std]` Cargo
  workspace (Edition 2021, MSRV 1.88, own `Cargo.lock`) for `up-binding-core`.
- **`qm/`** *(added by later slices)*: Depends on `safety-core` crates directly through Cargo.
  `qm/` is the non-safety-critical Rust Edition 2024 `std` workspace with its own `Cargo.lock` and no formal extraction. QM denotes ISO 26262 Quality Management scope and makes no certification claim.
- **`proofs/`**: Lean 4 (`v4.36.0`) refinement proofs of the Charon/Aeneas extraction of
  `safety-core` against the pinned `up-spec-lean4` `v0.11.2` specification
  (`48d926dffa352b774c95b6035fc1cbd4b9ff7722`, recorded in `proofs/SPEC_PIN.json`).
- **`verification/elf/`**: Bare-metal ELF audit probe and QEMU smoke suite (`probe.rs`,
  `smoke.rs`) for `up elf`; optional standalone `verification/diagnostics/<lane>/` packages
  (`DIAGNOSTIC_ONLY`, zero wire/Protobuf dependencies).

## Verification

Each slice is checked by `up-verify-harness` (`v2.0.0`) via `up`, the central
`${UP_HARNESS_DIR:-../up-verify-harness}/justfile`, delta `up git-hook` (`core.hooksPath`),
and [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

### Verification Tiers & Stages

- **Tier 1 fast inner loop**: `boundary`, `fmt`, `clippy`, `nextest`, and `machete`
  (`up boundary` auto-resolves the repository profile).
- **Full `up verify` stages**: `boundary`, `fmt`, `clippy` (`-D warnings`), `doc`, `nextest`
  (tests + doctests), `deny`, `hack`, `machete`, MSRV `+1.88.0`, smart-gated `miri` and
  Tier-3 `kani`, `proofs` (Tier 2), and `elf` (plus `check32` once `qm/` lands; opt-in
  `--stage asan,tsan,diagnostics`).
- **Formal proofs (Tier 2)**: `up proofs` reads `proofs/SPEC_PIN.json` and auto-discovers the
  cached spec and Aeneas Lean backend (Charon `--cfg charon` -> Aeneas `-impl-namespace` ->
  Lake -> `up-lean-check` + `nanoda_bin`).
- **Bare-metal ELF & QEMU smoke (Tier 2)**: On `+1.100.1` today, two ISAs pass static ELF +
  QEMU within the `4,096 B` stack budget (including align-64 slack): `riscv32imac` (`4,000 B`)
  and `thumbv7em` (`4,068 B`). Targets `armv7r`, `armv8r`, and `aarch64` currently exceed
  `4,096 B` across `probe.rs` + `up_core` leaf frames (`exercise_bus`, `reserve_frame`,
  `set_meta`, `validate`) and remain open for the `C10b`/`M1` follow-up
  (`QEMU_EMULATED_ONLY`, `PRODUCT_QUALIFICATION_PASS = false`).

### Common Commands

```sh
# Tier 1 fast inner loop and Rust checks (no Lean/QEMU required):
up verify --fast
up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri

# Full Tier 2 verification on the two passing +1.100.1 bare-metal ISAs:
up verify --elf-targets riscv32imac-unknown-none-elf,thumbv7em-none-eabihf

# Standalone Tier 2 proofs and bare-metal ELF/QEMU smoke:
up proofs
up elf audit \
  --crate-dir safety-core/crates/up-core \
  --target riscv32imac-unknown-none-elf,thumbv7em-none-eabihf \
  --qemu

# Central harness recipes:
just -f "${UP_HARNESS_DIR:-../up-verify-harness}/justfile" --list
```

## Contributing & Licensing

See [`CONTRIBUTING.md`](CONTRIBUTING.md), [`LICENSE`](LICENSE), [`NOTICE`](NOTICE), and
[`REUSE.toml`](REUSE.toml).
