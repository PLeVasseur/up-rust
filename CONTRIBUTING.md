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
- Run stock Cargo checks (`fmt`, `clippy`, `doc`, `test`, `deny`), Miri, Kani (Tier 3),
  Lean proofs (`lake --no-cache --wfail build`), and `up-elf-check` directly. All 5 bare-metal
  ISAs pass static ELF analysis within the `4,096 B` stack budget (including IRQ reserve and
  align-64 slack) with `0 B .data` (`0 B .bss` in `up-core`; `192 B .bss` static pool in
  `up-binding-core`), plus 3-ISA QEMU smoke
  (`thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`, `aarch64-unknown-none-softfloat`,
  plus static-only `armv7r-none-eabihf` and `armv8r-none-eabihf`; `QEMU_EMULATED_ONLY`):
  ```sh
  # Stock Rust checks across safety-core, safety-bindings, and qm (+1.100.1):
  for ws in safety-core safety-bindings qm; do
    cargo +1.100.1 fmt --manifest-path "${ws}/Cargo.toml" --check
    cargo +1.100.1 clippy --manifest-path "${ws}/Cargo.toml" --locked --offline --all-targets -- -D warnings
    cargo +1.100.1 test --manifest-path "${ws}/Cargo.toml" --locked --offline
    cargo +1.100.1 deny --manifest-path "${ws}/Cargo.toml" --config deny.toml --locked --offline check bans licenses sources
  done

  # Standalone Lean proofs and 5-ISA bare-metal ELF/QEMU (QEMU_EMULATED_ONLY):
  (cd proofs && lake --no-cache --wfail build)
  ../up-verify-harness/up-elf-check/target/release/up-elf-check audit \
    --crate-dir safety-core/crates/up-core \
    --probe verification/elf/probe.rs \
    --smoke verification/elf/smoke.rs \
    --target all \
    --stack-budget 4096 \
    --qemu
  ```

See [`README.md`](README.md) for full layout and verification details.
