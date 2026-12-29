<!-- SPDX-License-Identifier: Apache-2.0 -->
# Contributing to `up-rust`

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` ·
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

## Licensing, Eclipse ECA & DCO

- Licensed under the Apache License, Version 2.0 ([`LICENSE`](LICENSE) · [`NOTICE`](NOTICE) ·
  [`REUSE.toml`](REUSE.toml)).
  Add <!-- REUSE-IgnoreStart -->`SPDX-License-Identifier: Apache-2.0`<!-- REUSE-IgnoreEnd --> to
  every new source, Lean, config, workflow, and doc file.
- Contributors must have a signed [Eclipse Contributor Agreement (ECA)](https://www.eclipse.org/legal/eca/)
  and sign off every commit with a DCO (`git commit -s` -> `Signed-off-by: Name <email>`).
- Use [Conventional Commits](https://www.conventionalcommits.org/) (`type(scope): subject`,
  `<= 72` chars).
- Active proven-from-scratch slices land on the `proven-from-scratch` integration branch before
  upstream `main` promotion; target PRs to `proven-from-scratch` unless targeting an existing
  `main` maintenance fix. Code owners are declared in [`.github/CODEOWNERS`](.github/CODEOWNERS).

## Architecture & Pre-PR Verification

- Keep `up-rust` wire-format-agnostic (zero wire or Protobuf dependencies, including in
  `verification/diagnostics/<lane>/`) and `safety-core/` `#![no_std]` + `#![forbid(unsafe_code)]`
  with zero external dependencies.
- `up verify` covers `boundary`, `fmt`, `clippy`, `doc`, `nextest` (tests + doctests), `deny`,
  `hack`, `machete`, `miri`, `kani` (Tier 3), `proofs` (Tier 2), and `elf`. On `+1.100.1`
  today, `--elf-targets riscv32imac-unknown-none-elf,thumbv7em-none-eabihf` passes static ELF +
  QEMU within the `4,096 B` stack budget (`riscv32imac` `4,000 B`, `thumbv7em` `4,068 B`,
  including align-64 slack). Targets `armv7r`, `armv8r`, and `aarch64` currently exceed
  `4,096 B` across `probe.rs` + `up_core` leaf frames (`exercise_bus`, `reserve_frame`,
  `set_meta`, `validate`) and remain open for the `C10b`/`M1` follow-up (or run explicit Tier-1
  stages locally):
  ```sh
  # Tier 1 fast inner loop and Rust checks (no Lean/QEMU required):
  up verify --fast
  up verify --stage boundary,fmt,clippy,doc,nextest,deny,hack,machete,miri

  # Full Tier 2 verification on the two passing +1.100.1 bare-metal ISAs (QEMU_EMULATED_ONLY):
  up verify --elf-targets riscv32imac-unknown-none-elf,thumbv7em-none-eabihf

  # Standalone Tier 2 proofs and bare-metal ELF/QEMU:
  up proofs
  up elf audit \
    --crate-dir safety-core/crates/up-core \
    --target riscv32imac-unknown-none-elf,thumbv7em-none-eabihf \
    --qemu
  ```

See [`README.md`](README.md) and `up --help` for full layout and verification details.
