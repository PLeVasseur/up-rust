<!-- SPDX-License-Identifier: Apache-2.0 -->
# Async Suspension Points Inventory

Paths are relative to `qm/crates/up-rust/src/`. Suspension points are indexed by
module and function/type name rather than line numbers; `await_holding_lock = "deny"`
enforces lock discipline at compile time.

`up-rust` contains no cooperative async scheduler; in-memory loopback transport lives
in the separate `qm/crates/up-transport-inmemory` crate.

| Module & Symbol | Continuation | Held at Suspension | Cancellation / Recovery |
|---|---|---|---|
| `rt.rs` — `block_on` (`test-util`) | `block_on` | caller future only | park thread until signaled; unwind drops future |
| `typed.rs` — `TypedRoute::{inspect_frame_into, inspect_frame, inspect}` | `inspect_frame*` | empty receive waiter | cancel wait, leave frame queued |
| `typed.rs` — `TypedRoute::{loan_uninit, loan_uninit_owned}` | `loan_uninit` | slot waiter before grant | cancel wait, no write credit |
| `transport/classic.rs` — `SendFuture::poll` | `SendFuture` | backend operation and exposure | cancel inner first, read witness |
| `transport/handle.rs` — `TransportHandle::reserve_owned_static` | `reserve_owned_static` | capacity waiter | cancel without grant |
| `transport/handle.rs` — `TransportHandle::reserve_loan_owned` | `reserve_loan_owned` | capacity waiter | cancel without grant |
| `transport/handle.rs` — `TransportHandle::receive_loan_owned` | `receive_loan_owned` | read waiter | cancel without dequeuing |
| `transport/handle.rs` — `HandleSendFuture::poll` | `HandleSendFuture` | delegated classic send | detach, retain witness |
| `transport/owned.rs` — `CommitReceipt::poll` | `CommitReceipt` | pending backend handoff | cancel receipt, keep witness |
| `transport/owned.rs` — `OwnedSendFuture::poll` | `OwnedSendFuture` | inner future and witness | cancel inner before checking exposure |
| `transport/owned.rs` — `UOwnedTransportExt::send_owned` | fused `reserve_owned` / receipt | caller frame or committed receipt | drop frame pre-commit; preserve witness post-commit |
| `transport/spi.rs` — `ListenerGuard::unregister` | `ListenerHandle::unregister` | transport teardown future | rollback guard restores active state on cancel or non-`NOT_FOUND` refusal so retries and `Drop` still revoke |
| `transport/zero_copy.rs` — `forward_received`, `forward_loan_into`, `forward_loan`, `forward_route` | destination receipt / source receive | source waiter or destination receipt after source return | remove waiter pre-transfer; cancel handoff with no live source loan |
