<!-- SPDX-License-Identifier: Apache-2.0 -->
# `up-core`

> `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
> `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

Allocation-free, wire-format-agnostic `#![no_std]` safety core of `up-rust`.

- `#![no_std]` · `#![forbid(unsafe_code)]` · `0` external dependencies · `0` heap allocations
- Wire-format agnostic: Protobuf, XCDR2, SOME/IP, and E2E codecs live in separate one-way wire crates implementing `wire::WireCodec` and `wire::WireEnvelope`.
- Explicit `#![no_std]` capacity profiles (`profiles::compact`, `traced`, `narrow`, `ecu`, `standard`, `large_token`) with compile-time widening proofs (`profiles::WidensTo`).
- Curated 35 re-exported items + 7 `macro_export` macros = 42 root items across 14 public modules (`attributes`, `frame`, `hex`, `lease`, `loopback`, `platform`, `prelude`, `profiles`, `status`, `time`, `transport`, `uri`, `uuid`, `wire`).

## Quick Start (`#![no_std]` Compact Loopback)

```rust
use up_core::prelude::*;
use up_core::profiles::compact::*;

const TOPIC_URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
const TOPIC: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const MSG_ID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
const SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);

let mut bus = Loopback::<2, 32>::new(TransportOrigin(1));
let route = bus.prepare_tx(RouteSpec::new(&TOPIC_URI, None, WireFormatId(1)), SETUP)?;
let msg = UMessage::publish(MSG_ID, TOPIC)?.with_payload(EncodingId(1), b"hi");
bus.send(route, &msg, WireFormatId(1))?;

let mark = bus.drain_mark();
let received = bus.recv(route, mark, |rx| Ok(rx.payload_len()))?;
assert_eq!(received, Some(Some(2)));
```

## Verification

- **Library & docs checks:** `cargo +1.88.0 fmt --check`, `cargo +1.88.0 clippy --manifest-path safety-core/Cargo.toml --all-targets -- -D warnings`, `RUSTFLAGS="--cfg charon" cargo +1.88.0 check --manifest-path safety-core/Cargo.toml --lib`, `RUSTDOCFLAGS="-D warnings" cargo +1.88.0 doc --manifest-path safety-core/Cargo.toml --no-deps`, `cargo +1.88.0 test --manifest-path safety-core/Cargo.toml`, and `cargo +1.88.0 check --manifest-path safety-core/Cargo.toml --target thumbv7em-none-eabihf --lib`.
