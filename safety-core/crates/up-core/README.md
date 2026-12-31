<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-core`

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

Allocation-free, wire-format-agnostic `#![no_std]` safety core of `up-rust`.

- `#![no_std]` · `#![forbid(unsafe_code)]` · `0` external dependencies · `0` heap allocations
- Wire-format agnostic: Protobuf, XCDR2, SOME/IP, and E2E codecs live in separate one-way wire crates implementing `wire::USerializedWireCore` / `wire::UNativeWire` / `wire::WireEnvelope`.
- Explicit `#![no_std]` capacity profiles (`profiles::compact`, `traced`, `narrow`, `ecu`, `standard`, `large_token`) with compile-time widening proofs (`profiles::WidensTo`).
- Curated 31-item crate root plus 17 cohesive public modules (`attributes`, `diag`, `frame`, `hex`, `lease`, `loan`, `loopback`, `messaging`, `platform`, `prelude`, `profiles`, `status`, `time`, `transport`, `uri`, `uuid`, `wire`).

## Quick Start (`#![no_std]` Compact MCU Loopback)

```rust
use up_core::prelude::*;
use up_core::profiles::compact::*;

const TOPIC_URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
const TOPIC: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);

let mut ep = McuEndpoint { transport: Loopback::<2, 32>::new(TransportOrigin(1)), issuer: UuidIssuer::EMPTY };
let pub_h = ep.open_publisher(TOPIC, EncodingId(1), WireFormatId(1), SETUP)?;
let sub_h = Subscriber::from_route(pub_h.route(), Some(EncodingId(1)), WireFormatId(1));
ep.send_bytes(pub_h, (EpochMs::from_millis(1_700_000_000_000), Entropy62::from_u64_masked(1)), b"hi").abandon_err()?;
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
