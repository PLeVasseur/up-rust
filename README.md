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

- **`safety-core/`**: Cargo workspace, Rust Edition 2021, MSRV 1.89
  (`safety-core/rust-toolchain.toml`, `safety-core/clippy.toml`), `#![no_std]`,
  `#![forbid(unsafe_code)]`, zero external dependencies, and its own `Cargo.lock` (`up-core`).
  Wire-format-agnostic.
- **`safety-bindings/`**: Nested audited-binding `#![no_std]` Cargo workspace
  (Edition 2021, MSRV 1.89, `safety-bindings/rust-toolchain.toml`,
  `safety-bindings/clippy.toml`, zero external dependencies, own `Cargo.lock`) for
  `up-binding-core`.
- **`qm/`**: Non-safety-critical Rust Edition 2024 `std` workspace (`up-rust`,
  `up-transport-inmemory`) with its own `Cargo.lock` and no formal extraction (`zeroize` for
  hosted volatile credential erasure). QM denotes ISO 26262 Quality Management scope and makes
  no certification claim.
- **`proofs/`**: Lean 4 (`v4.36.0`) refinement proofs of the Charon/Aeneas extraction of
  `safety-core` (`up-core`) against the pinned `up-spec-lean4` `v0.12.1` specification
  (`ef16835a8a83b422f54e35fefe436079d826e693`, recorded in `proofs/SPEC_PIN.json`), plus the
  standalone executable Lean 4 DRT oracle (`proofs/drt/Drt.lean`, Lake target `up-core-drt`,
  outside `UpCoreAllProofs`).
- **`verification/elf/`**: Bare-metal ELF audit probes and QEMU smoke suites (`probe.rs`,
  `smoke.rs` for `up-core`; `binding_probe.rs`, `binding_smoke.rs` for `up-binding-core`) for
  `up-elf-check`.
- **`verification/diagnostics/<lane>/`**: Standalone `DIAGNOSTIC_ONLY` Edition 2024 packages
  (`binding-loom/`, `drt/`, `shm-caller/`, `walking-skeleton/`).

## Architecture Highlights

- **Explicit `#![no_std]` capacity profiles (`up_core::profiles`)**: `UAttributes`, `TraceParent`,
  `FrameMeta`, and `Loopback` carry no implicit const-generic defaults. Callers choose an
  explicit profile (`compact` `(0, 0)`, `traced` `(0, 55)`, `narrow` `(256, 128)`, `ecu`
  `(512, 128)`, `standard` `(2048, 128)`, `large_token` `(4096, 128)`) with compile-time
  monotonic widening via `WidensTo`. Place large profiles and buses in `.bss` static storage via
  `EMPTY` rather than on a `4 KiB` stack, and populate in place with `init_validated`,
  `copy_from_raw_ref`, or `WireCodec::decode_into`.
- **Clean-v2 transport and wire boundary (`up-core`)**: Synchronous zero-copy `Tx` and `Rx`
  traits (`prepare_tx`/`prepare_rx`, `reserve`, `slot_mut`, `commit`, `abort`, `send`,
  `send_with`, `poll`, `meta`, `payload`, `release`, `message`, `recv`) over linear custody
  tokens (`TxReservation`, `RxLease`, `LeaseError`, `LeaseTable`), first-class `UMessage`,
  `60 B` `Copy` `RxHeader`, and wire-format hooks (`WireCodec`, `WireEnvelope`, `NoEnvelope`,
  `encode_framed`, `decode_framed`).
- **Audited physical custody and volatile scrubbing (`up-binding-core`)**: Wait-free `.bss`
  `SpscSlotPool` (`SlotWrite: TxBacking`, `TxEnvelope`, `SlotRead: RxBacking`, `RxPin`),
  `SlotWriter`, `CustodyRefused`, `SettledCommitError`, provenance-separated `MappedArena` and
  `AtomicMappedArena`, ISH-only lock-free primitives (`SpscRing`, `SeqLockCopy`,
  `PortableCounter64`, `RevokeFence`, `PinnedForeignOwner`, `StaticOnce`), and zero-stack-copy
  word-wide volatile erasure (`Clearable`, `ZeroizeOnDrop`, `ScrubRef`, `Scrubbing`).
- **Formatting and zeroization boundaries**: `Display` and redacted `Debug` implementations in
  `up-core` live in `#[cfg(not(charon))] mod cold` modules excluded from Charon/Lean extraction
  and bare-metal ELF probe roots (`verification/elf/probe.rs`); they are verified by host tests
  rather than formally extracted. Because `up-core` is `#![forbid(unsafe_code)]`, `up-core`
  `clear()` methods perform logical clearing only, while hardware/compiler-barrier volatile
  erasure (`core::ptr::write_volatile` + `compiler_fence(Ordering::SeqCst)`) across all bytes
  and padding lives in `up-binding-core::scrub` (`#![no_std]`) and `zeroize` (`qm/`).

## Verification

CI runs directly via stock toolchains and pinned standalone tools in
[`.github/workflows/ci.yml`](.github/workflows/ci.yml):

- **Stock Rust (`+1.89.0` for `safety-core`/`safety-bindings`, `+1.100.1` for `qm` and
  diagnostics)**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (enforcing
  `dead_code`, `unreachable_pub`, `clippy::ignore_without_reason`, and numeric `cast_*` lints),
  `cargo test`, `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps`, `cargo-deny`, and
  `cargo-mutants` (on PR/schedule/dispatch).
- **Concurrency, aliasing, and bounded model checking**: Miri under both Stacked Borrows
  (`-Zmiri-strict-provenance`) and Tree Borrows (`-Zmiri-tree-borrows -Zmiri-strict-provenance`),
  31 exhaustive Loom 0.7.3 models in `verification/diagnostics/binding-loom/`, 27 Kani 0.69.0
  CBMC harnesses in `safety-bindings/crates/up-binding-core`, and offline pinned-nightly
  `rustdoc` JSON API parity diffs (`default` vs `cfg(test)` vs `cfg(loom)`).
- **Formal proofs and Rust-vs-Lean DRT (Lean 4.36.0)**: Charon (`--cfg charon`) -> Aeneas
  (`-impl-namespace`) -> `lake --no-cache --wfail build UpCoreAllProofs` ->
  `UpLeanCheck@092ed51 --gen-prefix UpCore` -> module-wide `nanoda_bin` replay ->
  theorem-scoped `lake check --paranoid`, plus standalone executable Rust-vs-Lean DRT
  (`proofs/drt/Drt.lean` `up-core-drt` vs `verification/diagnostics/drt/`: 800 deterministic
  vectors, 0 divergences, comparator mutation and 5 perturbed live-oracle negative controls).
- **5-ISA bare-metal ELF and QEMU smoke (`up-elf-check@092ed51`)**: All 5 bare-metal ISAs
  (`thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`, `aarch64-unknown-none-softfloat`,
  `armv7r-none-eabihf`, `armv8r-none-eabihf`) pass static ELF stack analysis within the
  `4,096 B` stack budget (call graph + IRQ reserve) with `0 B .data`, plus QEMU smoke on all 5
  ISAs (`QEMU_EMULATED_ONLY`, `PRODUCT_QUALIFICATION_PASS = false`):
  - **`up-core`** (`verification/elf/{probe,smoke}.rs`): `0 B .data`, `25,024 B .bss`
    (`AUDIT_BSS` static probe storage covering `EcuBus`, `CompactBus`, and all 6 profiles),
    stack `1,744–2,096 B / 4,096 B` (`riscv32imac` `1,744 B`, `thumbv7em` `1,820 B`,
    `armv7r`/`armv8r` `1,864 B`, `aarch64` `2,096 B`), `50/50` QEMU checks passing per ISA.
  - **`up-binding-core`** (`verification/elf/binding_{probe,smoke}.rs`): `0 B .data`,
    `9,676–9,680 B .bss` (static `SpscSlotPool`, `PinnedForeignOwner`, `StaticOnce` including
    in-place volatile-scrubbed `LargeTokenAttributes`/`LargeTokenFrame`), stack
    `800–1,264 B / 4,096 B` (`riscv32imac` `800 B`, `thumbv7em` `860 B`, `armv7r`/`armv8r`
    `920 B`, `aarch64` `1,264 B`), `22/22` QEMU checks passing per ISA.

### Common Commands

```sh
# Safety-core & safety-bindings stock checks (+1.100.1):
for ws in safety-core safety-bindings; do
  cargo +1.100.1 fmt --manifest-path "${ws}/Cargo.toml" --check
  cargo +1.100.1 clippy --manifest-path "${ws}/Cargo.toml" --locked --all-targets -- -D warnings
  cargo +1.100.1 test --manifest-path "${ws}/Cargo.toml" --locked
done

# Miri (Stacked Borrows & Tree Borrows) on safety-bindings:
MIRIFLAGS="-Zmiri-strict-provenance" \
  cargo +nightly-2026-12-01 miri test --manifest-path safety-bindings/Cargo.toml --locked --lib --tests
MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" \
  cargo +nightly-2026-12-01 miri test --manifest-path safety-bindings/Cargo.toml --locked --lib --tests

# Exhaustive Loom models (31 models):
cargo +1.100.1 test --manifest-path verification/diagnostics/binding-loom/Cargo.toml --locked -- --nocapture

# Kani CBMC harnesses (27 harnesses in up-binding-core):
cargo kani --manifest-path safety-bindings/Cargo.toml -p up-binding-core -j 2 --output-format terse

# Rust-vs-Lean DRT cross-check (800 vectors + negative controls):
(cd proofs && lake --no-cache --wfail build up-core-drt)
UP_CORE_DRT_REQUIRE=1 cargo +1.100.1 test --manifest-path verification/diagnostics/drt/Cargo.toml --locked -- --include-ignored --nocapture

# 5-ISA bare-metal ELF & QEMU smoke (up-elf-check from up-verify-harness):
../up-verify-harness/up-elf-check/target/release/up-elf-check audit \
  --crate-dir safety-core/crates/up-core \
  --probe verification/elf/probe.rs --smoke verification/elf/smoke.rs \
  --target all --stack-budget 4096 --qemu
../up-verify-harness/up-elf-check/target/release/up-elf-check audit \
  --crate-dir safety-bindings/crates/up-binding-core \
  --probe verification/elf/binding_probe.rs --smoke verification/elf/binding_smoke.rs \
  --target all --stack-budget 4096 --qemu
```

## Contributing & Licensing

See [`CONTRIBUTING.md`](CONTRIBUTING.md), [`LICENSE`](LICENSE), [`NOTICE`](NOTICE), and
[`REUSE.toml`](REUSE.toml).
