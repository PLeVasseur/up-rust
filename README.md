<!-- SPDX-License-Identifier: Apache-2.0 -->
# up-rust (proven from scratch)

A Rust implementation of [uProtocol](https://github.com/eclipse-uprotocol), grown slice by
slice with machine-checked evidence. Active slice integration lands on the
`proven-from-scratch` integration branch ahead of upstream `main` cutover; CI runs on both
`main` and `proven-from-scratch`.

**PRODUCTION = NO-GO · SILICON_QUALIFICATION = NO-GO · ASIL-B = NO-GO.** Emulation evidence is
`QEMU_EMULATED_ONLY` and `PRODUCT_QUALIFICATION_PASS = false`. No qualified toolchain build, ECU
silicon or safety case exists yet.

## Layout

| Path | Contents |
|---|---|
| `safety-core/` | Cargo workspace, Rust Edition 2021, MSRV 1.88 (`safety-core/rust-toolchain.toml`, `safety-core/clippy.toml`), `#![no_std]`, `#![forbid(unsafe_code)]`, no external dependencies, its own `Cargo.lock`. Wire-format-agnostic. |
| `safety-bindings/` | (added by later slices) Nested audited-binding `#![no_std]` Cargo workspace (Edition 2021, MSRV 1.88, own `Cargo.lock`) for `up-binding-core`. |
| `qm/` | (added by later slices) `qm/` is the non-safety-critical Rust Edition 2024 `std` workspace with its own `Cargo.lock` and no formal extraction. QM denotes ISO 26262 Quality Management scope and makes no certification claim. Depends on `safety-core` crates directly through Cargo. |
| `proofs/` | Lean 4 (`v4.36.0`) refinement proofs of the Charon/Aeneas extraction of `safety-core` (pinned in `proofs/SPEC_PIN.json`; currently against the vendored `UPProtocol.Spec` snapshot and repinned in `proofs/lakefile.toml` to `up-spec-lean4@v0.11.2` in the next commit). |
| `verification/elf/` | Bare-metal ELF audit probe and QEMU smoke suite (`probe.rs`, `smoke.rs`) for `up elf`; optional standalone `verification/diagnostics/<lane>/` packages (`DIAGNOSTIC_ONLY`). |

## Verification

Each slice is checked by `up-verify-harness` (`v2.0.0`) via `up`, the central
`just -f ../up-verify-harness/justfile`, delta `up git-hook` (`core.hooksPath`), and
`.github/workflows/ci.yml`:

- Fast inner loop (Tier 1): `up verify --fast` (`boundary`, `fmt`, `clippy`, `nextest`, `machete`; `up boundary` auto-resolves the repository profile)
- Full `up verify` stages: `boundary`, `fmt`, `clippy` (`-D warnings`), `doc`, `nextest` (tests + doctests), `deny`, `hack`, `machete`, MSRV `+1.88.0`, smart-gated `miri` and `kani`, `proofs` (Tier 2), and `elf` (plus `check32`, `asan`, `tsan` once `qm/` lands). Today `--elf-targets riscv32imac-unknown-none-elf` passes static ELF + QEMU on `+1.100.1` (ARM static ELF targets `thumbv7em`/`armv7r`/`armv8r`/`aarch64` hit `DYNAMIC_SP_ADJUSTMENT` / `> 4,096 B` stack budget on `probe.rs` and remain open for the `M1` probe rerun), so run `up verify --elf-targets riscv32imac-unknown-none-elf` (on Tier-1 workstations without Lean/QEMU, run `up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri,kani`).
- Formal proofs (Tier 2): `up proofs` (reads `proofs/SPEC_PIN.json`, auto-discovers the cached spec and Aeneas Lean backend; Charon `--cfg charon` → Aeneas `-impl-namespace` → Lake → `up-lean-check` + `nanoda_bin`)
- Bare-metal ELF & QEMU smoke (`riscv32imac-unknown-none-elf` passes static ELF + QEMU on `+1.100.1` today; ARM static ELF targets are open for the `M1` probe rerun): `up elf audit --crate-dir safety-core/crates/up-core --target riscv32imac-unknown-none-elf --qemu` (`QEMU_EMULATED_ONLY`, `PRODUCT_QUALIFICATION_PASS = false`)
- Contributor guide, licensing & recipes: see [`CONTRIBUTING.md`](CONTRIBUTING.md), [`LICENSE`](LICENSE), [`NOTICE`](NOTICE), [`REUSE.toml`](REUSE.toml), and `just -f ../up-verify-harness/justfile --list`
