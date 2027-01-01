<!-- SPDX-License-Identifier: Apache-2.0 -->
# `qm/` — Hosted `up-rust` SDK Workspace

`qm/` is the non-safety-critical Rust Edition 2024 `std` workspace with its own `Cargo.lock` and no formal extraction. QM denotes ISO 26262 Quality Management scope and makes no certification claim.

**Mandatory Release Disclosures:**
`PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` · `QEMU_EMULATED_ONLY` (`PRODUCT_QUALIFICATION_PASS = false`)

From this directory run `cargo run -p up-rust --example quickstart --features test-util` to send a message through `up-core` v2 `Tx`/`Rx` and each SDK transport capability.

## Contents

- `crates/up-rust`: Edition 2024 `#![forbid(unsafe_code)]` uProtocol SDK facade depending on `../../../safety-core/crates/up-core` (`default-features = false`) and `zeroize` (`default-features = false, features = ["alloc"]`, zero transitive dependencies, volatile credential erasure). Re-exports `up-core` v2 `Tx`, `Rx`, `WireCodec`, `WireEnvelope`, `NoEnvelope`, and `LeaseError`, and bridges owned `UMessage` with first-class `up_core::UMessage`. Zero wire/Protobuf crates, zero transport implementations, zero cooperative async scheduler, zero async runtime dependencies, and zero `[dev-dependencies]`.
- `crates/up-transport-inmemory`: Standalone clean-room Edition 2024 `#![forbid(unsafe_code)]` bounded in-memory loopback transport (`std` only, zero external crates beyond workspace `up-core` and `up-rust`) with single `Arc<Shared>` `Mutex<State>` + `Condvar`s, duplicate/overflow rejection before allocation, RAII `ListenerGuard` drop/revoke wakeups, bounded per-listener queues, single-response RPC correlation checking TTL freshness before dequeue, and fail-closed poisoned-mutex refusal.
- `[profile.release]` in `qm/Cargo.toml` enables `overflow-checks = true` and `panic = "abort"`.
- The [suspension inventory](crates/up-rust/tests/ASYNC_SUSPENSION_POINTS.md) lists each async suspension point in `up-rust` along with held resources and cleanup guarantees.

## Reading shared payloads

A zero-length payload is valid. A changed backing extent returns `FailedPrecondition`. Keep the bytes from the checked read (`try_as_slice`, `try_into_vec`, `try_chunks`, `try_io_slices`, `checked_contiguous`, `try_to_bytes`, `try_into_bytes`, `try_into_chunks`, `try_into_message`, `try_payload`, `try_into_parts`, `try_len`, `try_payload_len`) through the operation. A refusal from a consuming conversion retains the original input via `PayloadConversionError::into_parts()`. Only use an external `StableByteOwner` with frozen storage and contents.
