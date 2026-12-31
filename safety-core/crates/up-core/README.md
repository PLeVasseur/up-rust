<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-core`

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

Allocation-free, wire-format-agnostic `#![no_std]` safety core of `up-rust`.

- `#![no_std]` · `#![forbid(unsafe_code)]` · `0` external dependencies · `0` heap allocations
- Wire-format agnostic: Protobuf, XCDR2, SOME/IP, and E2E codecs live in separate one-way wire crates implementing [`wire::USerializedWireCore`] / [`wire::UNativeWire`] / [`wire::WireEnvelope`].
- Explicit `#![no_std]` capacity profiles (`profiles::compact`, `traced`, `narrow`, `ecu`, `standard`, `large_token`) with compile-time widening proofs (`profiles::WidensTo`).
- Curated 31-item crate root plus 17 cohesive public modules (`attributes`, `diag`, `frame`, `hex`, `lease`, `loan`, `loopback`, `messaging`, `platform`, `prelude`, `profiles`, `status`, `time`, `transport`, `uri`, `uuid`, `wire`).

## Quick Start (`#![no_std]` ECU Loopback)

```rust
use up_core::prelude::*;
use up_core::profiles::ecu::*;
```

Run the three self-contained `#![no_std]`-clean examples on host:

```bash
cargo run --manifest-path safety-core/Cargo.toml --example ecu_loopback
cargo run --manifest-path safety-core/Cargo.toml --example mcu_rpc
cargo run --manifest-path safety-core/Cargo.toml --example custom_wire_codec
```

## Verification

- **Formal proofs:** Lean 4 (`v4.36.0`) refinement proofs in `proofs/UpCoreAllProofs.lean` against pinned `up-spec-lean4` `v0.11.5`, replayed via `up proofs` + `nanoda_bin`.
- **Bare-metal ELF:** Static 5-ISA stack, ROM, `.data == 0`, symbol hygiene, and QEMU smoke audits (`thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`, `aarch64-unknown-none-softfloat`, `armv7r-none-eabihf`, `armv8r-none-eabihf`) via `up elf audit`.
