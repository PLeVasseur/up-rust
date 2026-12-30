<!-- SPDX-License-Identifier: Apache-2.0 -->
# `qm/` — Hosted `up-rust` SDK Workspace

`qm/` is the non-safety-critical Rust Edition 2024 `std` workspace with its own `Cargo.lock` and no formal extraction. QM denotes ISO 26262 Quality Management scope and makes no certification claim.

**Mandatory Release Disclosures:**
`PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO` · `QEMU_EMULATED_ONLY` (`PRODUCT_QUALIFICATION_PASS = false`)

From this directory run `cargo run -p up-rust --example quickstart` to send a message through each transport API.

## Contents

- `crates/up-rust`: Edition 2024 `#![forbid(unsafe_code)]` uProtocol SDK facade depending on `../../../safety-core/crates/up-core` (`default-features = false`) and `zeroize` (`default-features = false, features = ["alloc"]`, zero transitive dependencies, volatile credential erasure). Zero wire/Protobuf crates, zero async runtime dependencies, and zero `[dev-dependencies]`.
- [Async cancellation tests](crates/up-rust/tests/async_cancel_safety.rs) exercise cancellation cuts by dropping futures at successive polls. The [suspension inventory](crates/up-rust/tests/ASYNC_SUSPENSION_POINTS.md) lists each suspension point by function name along with held resources and cleanup guarantees.

## Transport callers

- A classic send and a send through `TransportHandle` both expose a live snapshot. Call `cancel()` or keep a `witness()` and read it after dropping the send. A transport with a separate issuer must serialize cancellation with issue to prevent a later handoff.
- An owned reservation transfers custody synchronously. Await the receipt returned by `commit` before counting success. `Ready` is already committed and has no cancellation exposure. `Pending` tracks asynchronous acknowledgement and exposure. Only a synchronous refusal gives the original frame back. A filled loan also transfers custody synchronously and returns a receipt. Use `filled.commit()?.await?`. Keep the transport alive while waiting. A pending receipt exposes a `witness()` across drop. Never blindly retry `Exposure::Uncertain`, including a lost acknowledgement. Forwarding releases source credit before awaiting destination completion.
- Listener dispatch first calls `try_on_receive` outside the mailbox lock. Accept synchronously with `Ok(())` or give the unchanged message back for `on_receive`. A middleware thread should use bounded handoff to a worker for slow callbacks.
- Retain the `ListenerGuard` returned by registration. A duplicate acquires another guard for the same generation. Dropping the last one closes admission. A callback or helper can call `guard.revoke()` immediately. Await `guard.drain()` from an independent task and retry if cancelled. Exact self-unregistration through `guard.unregister()` can return before callback completion; foreign in-callback calls abort immediately. A separate middleware return barrier is needed before reclaiming foreign storage.
- Use `InMemoryTransport::with_limits` with `InMemoryConfig` to choose queue depth, listener slots and observer limits independently. Use `try_configured` to supply a pool and clocks as well.
- Adapters retrieve unmatched traffic with `ServiceOwner::receive`, publish synchronously via `ServiceOwner::publish`, and schedule bounded `ServiceOwner::service` ticks even when idle. Keep an independent owner servicing the endpoint, use `deliver_pending` to drive orphaned deliveries, and yield before retrying if `service_once` returns `false`.
- `UuidGenerator::new()` and `Default` have no entropy source. Configure `with_providers` or `from_issuer_with_providers` with a wall clock and a vetted source of full 64-bit draws. A missing wall sample refuses positive TTL traffic; zero TTL needs no clock.
- The owned methods of `TransportHandle` capture the selected `Arc`. `UOwnedTransportExt::send_owned` fuses reservation, handoff and completion. Hold the witness across cancellation and inspect it after dropping the operation. Only `OwnedSendFailure::Returned` gives a frame back.
- Prepare a typed in-memory route with `TypedRoute::prepare`. Rebinding through `try_from_binding` checks the live contract before receiving. Bind an ABI with `LayoutIdentity::of::<T>().with_native_abi(tag)`. Pointer width, byte order, layout and route generation must agree. Close idle local loan routes with `close_route`.
- `write_all` uses the optional uninitialized fill operation and falls back on `UNIMPLEMENTED` only before the writer runs. The adapter passes its reservation to `UninitWriteCursor::initialize`.

## Reading shared payloads

A zero-length payload is valid. A changed backing extent returns `FailedPrecondition`. Keep the bytes from the checked read (`try_as_slice`, `try_into_vec`, `try_chunks`, `try_io_slices`, `checked_contiguous`, `try_to_bytes`, `try_into_bytes`, `try_into_chunks`, `try_into_message`, `try_payload`, `try_into_parts`, `try_len`, `try_payload_len`) through the operation. A refusal from a consuming conversion retains the original input via `PayloadConversionError::into_parts()`. Only use an external `StableByteOwner` with frozen storage and contents.
