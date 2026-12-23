<!-- SPDX-License-Identifier: Apache-2.0 -->
# up-rust (proven from scratch)

A Rust implementation of [uProtocol](https://github.com/eclipse-uprotocol), grown slice by
slice with machine-checked evidence.

**PRODUCTION = NO-GO · SILICON_QUALIFICATION = NO-GO · ASIL-B = NO-GO.** No qualified
toolchain build, ECU silicon or safety case exists yet.

## Layout

| Path | Contents |
|---|---|
| `safety-core/` | Cargo workspace, Rust Edition 2021, MSRV 1.88, `#![no_std]`, `#![forbid(unsafe_code)]`, no external dependencies, its own `Cargo.lock`. Wire-format-agnostic. |
| `qm/` | (added by later slices) `qm/` is the non-safety-critical Rust Edition 2024 `std` workspace with its own `Cargo.lock` and no formal extraction. QM denotes ISO 26262 Quality Management scope and makes no certification claim. Depends on `safety-core` crates directly through Cargo. |
| `proofs/` | Lean 4 refinement proofs of the Charon/Aeneas extraction of `safety-core` against the pinned `up-spec-lean4` specification. |
| `verification/` | Slice manifests and adapters for the shared `up-verify-harness` toolbox. |

## Verification

Each slice is checked by `up-verify-harness` `verify_slice.sh`: workspace boundaries, `cargo fmt`,
Clippy with `-D warnings`, tests and doctests, MSRV 1.88, Miri on four targets, the Charon →
Aeneas → Lean proof gate with `leanchecker --fresh` and a kernel axiom sweep, a differential
oracle against the Lean specification with a production mutant, and a target ELF audit with
QEMU smoke runs.
