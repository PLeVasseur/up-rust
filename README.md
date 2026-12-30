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
- **`safety-bindings/`**: Nested audited-binding `#![no_std]` Cargo workspace
  (Edition 2021, MSRV 1.88, `safety-bindings/rust-toolchain.toml`,
  `safety-bindings/clippy.toml`, zero external dependencies, own `Cargo.lock`) for
  `up-binding-core`.
- **`qm/`**: Depends on `safety-core` crates directly through Cargo (`qm/clippy.toml`, zero wire/Protobuf dependencies, `zeroize` for volatile credential erasure).
  `qm/` is the non-safety-critical Rust Edition 2024 `std` workspace with its own `Cargo.lock` and no formal extraction. QM denotes ISO 26262 Quality Management scope and makes no certification claim.
- **`proofs/`**: Lean 4 (`v4.36.0`) refinement proofs of the Charon/Aeneas extraction of
  `safety-core` against the pinned `up-spec-lean4` `v0.11.2` specification
  (`48d926dffa352b774c95b6035fc1cbd4b9ff7722`, recorded in `proofs/SPEC_PIN.json`).
- **`verification/elf/`**: Bare-metal ELF audit probes and QEMU smoke suites (`probe.rs`,
  `smoke.rs` for `up-core`; `binding_probe.rs`, `binding_smoke.rs` for `up-binding-core`) for
  `up elf`; standalone `verification/diagnostics/<lane>/` packages (`binding-loom/`,
  `shm-caller/`, `DIAGNOSTIC_ONLY`, zero wire/Protobuf dependencies).

## Safety Core Design Highlights

- **Explicit `#![no_std]` capacity profiles (`up_core::profiles`)**: `UAttributes`, `TraceParent`,
  `FrameMeta`, `Loopback`, and the transport traits carry no implicit const-generic defaults.
  Callers choose an explicit profile alias (`Compact*` `(0, 0)`, `Traced*` `(0, 55)`, `Narrow*`
  `(256, 128)`, `Ecu*` `(512, 128)`, `Standard*` `(2048, 128)`, `LargeToken*` `(4096, 128)`,
  plus `EcuEthernetBus<S>` and `StandardEthernetBus<S>`). Place large buses (`EcuBus`, `StandardBus`, `LargeTokenBus`) in
  static or caller-managed storage rather than on a `4 KiB` stack, and prefer `empty_raw` +
  `copy_from_raw_ref` or `USerializedWireInPlace::decode_into` when reusing owned headers.
- **Scoped zero-copy & binary custody**: `publish_with`, `receive_with`, `transform_with`,
  `SlotCursor`, `SliceWriter`, and `UZeroCopyTransformCore` manage loan lifetimes without heap
  allocation. Live-custody refusal types (`CommitRefused`, `HandoffRefused`, `ReturnRefused`,
  `DeliveryError`, `PublishFailure`, `ReceiveFailure`, `TransformFailure`) are move-only and do not
  implement `core::error::Error`; settled and non-custodial faults (`SettledCommitError`,
  `WriteFault`, `ReceiveFault`) implement `core::error::Error`.
- **Formatting boundary**: `Display` and redacted panic-free `Debug` implementations live in
  cold formatting modules kept off bare-metal audit roots (`verification/elf/probe.rs`), never
  exposing token bytes or lengths.

## Verification

Each slice is checked by `up-verify-harness` (`v2.0.1`) via `up`, the central
`${UP_HARNESS_DIR:-../up-verify-harness}/justfile`, delta `up git-hook` (`core.hooksPath`),
and [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

### Verification Tiers & Stages

- **Tier 1 fast inner loop**: `boundary`, `fmt`, `clippy`, `nextest`, and `machete`
  (`up boundary` auto-resolves the repository profile).
- **Full `up verify` stages**: `boundary`, `fmt`, `clippy` (`-D warnings`), `doc`, `nextest`
  (tests + doctests), `deny`, `hack`, `machete`, MSRV `+1.88.0`, 32-bit `check32` (`i686` and
  `powerpc`), smart-gated `miri` and Tier-3 `kani`, `proofs` (Tier 2), and `elf` (plus opt-in
  `--stage asan,tsan,diagnostics`).
- **Formal proofs (Tier 2)**: `up proofs` reads `proofs/SPEC_PIN.json` and auto-discovers the
  cached spec and Aeneas Lean backend (Charon `--cfg charon` -> Aeneas `-impl-namespace` ->
  Lake -> `up-lean-check` + `nanoda_bin`).
- **Bare-metal ELF & QEMU smoke (Tier 2)**: All 5 bare-metal ISAs pass static ELF stack analysis
  within the `4,096 B` budget (including IRQ reserve and align-64 slack) with `0 B .data` (`0 B .bss`
  in `up-core`; static slot pool in `.bss` for `up-binding-core`), plus 3-ISA QEMU smoke
  (`thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`, `aarch64-unknown-none-softfloat`, plus
  static-only `armv7r-none-eabihf` and `armv8r-none-eabihf`; `QEMU_EMULATED_ONLY`,
  `PRODUCT_QUALIFICATION_PASS = false`).

### Common Commands

```sh
# Tier 1 fast inner loop and Rust checks (no Lean/QEMU required):
up verify --fast
up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri

# Full Tier 2 verification across proofs and all 5 bare-metal ISAs:
up verify

# Standalone Tier 2 proofs and 5-ISA bare-metal ELF/QEMU smoke:
up proofs
up elf audit \
  --crate-dir safety-core/crates/up-core \
  --target all \
  --stack-budget 4096 \
  --qemu

# Central harness recipes:
just -f "${UP_HARNESS_DIR:-../up-verify-harness}/justfile" --list
```

## Contributing & Licensing

See [`CONTRIBUTING.md`](CONTRIBUTING.md), [`LICENSE`](LICENSE), [`NOTICE`](NOTICE), and
[`REUSE.toml`](REUSE.toml).
