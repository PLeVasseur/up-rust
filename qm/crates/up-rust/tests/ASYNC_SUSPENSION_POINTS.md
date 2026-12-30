<!-- SPDX-License-Identifier: Apache-2.0 -->
# Async Suspension Points Inventory

Paths are relative to `qm/crates/up-rust/src/`. Suspension points are indexed by
module and function/type name rather than line numbers; `await_holding_lock = "deny"`
enforces lock discipline at compile time, and `async_cancel_safety.rs` /
`cancel_safety.rs` exercise live `Poll::Pending` cancellation cuts.

A ready local reserve, receive, or registration has no suspension after the
synchronous grant. Unpolled futures have no effect except for values already moved
in (such as explicit source/target loans returned on drop).

| Module & Symbol | Continuation | Held at Suspension | Cancellation / Recovery |
|---|---|---|---|
| `local/mod.rs` — `InMemoryTransport::deliver_pending` | `deliver_pending` | accepted callbacks | detach observers, resume by owner |
| `local/mod.rs` — `InMemoryTransport::service_once` | `service_once` | service waiter or running delivery | cancel observer, retain published work |
| `local/mod.rs` — `InMemoryTransport::send_message` | `send_message` | sender and exposed delivery | detach driver, consult exposure |
| `rt.rs` — `block_on` (`test-util`) | `block_on` | caller future only | park thread until signaled; unwind drops future |
| `typed.rs` — `TypedRoute::{inspect_frame, inspect}` | `inspect_frame` / `inspect` | empty receive waiter | cancel wait, leave frame queued |
| `typed.rs` — `TypedRoute::{loan_uninit, loan_uninit_owned}` | `loan_uninit` | slot waiter before grant | cancel wait, no write credit |
| `transport/classic.rs` — `SendFuture::poll` | `SendFuture` | backend operation and exposure | cancel inner first, read witness |
| `transport/handle.rs` — `TransportHandle::reserve_owned_static` | `reserve_owned_static` | capacity waiter | cancel without grant |
| `transport/handle.rs` — `TransportHandle::reserve_loan_owned` | `reserve_loan_owned` | capacity waiter | cancel without grant |
| `transport/handle.rs` — `TransportHandle::receive_loan_owned` | `receive_loan_owned` | read waiter | cancel without dequeuing |
| `transport/handle.rs` — `HandleSendFuture::poll` | `HandleSendFuture` | delegated classic send | detach, retain witness |
| `transport/owned.rs` — `CommitReceipt::poll` | `CommitReceipt` | pending backend handoff | cancel receipt, keep witness |
| `transport/owned.rs` — `OwnedSendFuture::poll` | `OwnedSendFuture` | inner future and witness | cancel inner before checking exposure |
| `transport/owned.rs` — `UOwnedTransportExt::send_owned` | fused `reserve_owned` / receipt | caller frame or committed receipt | drop frame pre-commit; preserve witness post-commit |
| `transport/zero_copy.rs` — `forward_received`, `forward_loan_into`, `forward_loan`, `forward_route` | destination receipt / source receive | source waiter or destination receipt after source return | remove waiter pre-transfer; cancel handoff with no live source loan |
| `transport/spi/listener.rs` — `ListenerMailbox::poll_step` | callback poll / contender | mailbox owns parked callback or contender slot | detach driver, keep callback for service |
| `transport/spi/listener.rs` — `ListenerDelivery::poll` | `ListenerDelivery` | observer per active work item / poll quota | self-wake at quota; drop removes observers, keeps mailbox work |
| `transport/spi/listener.rs` — `DrainUntilQuiet::poll` | `DrainUntilQuiet` | driver on closed generation | cancel observer, retry join |
| `transport/spi/listener.rs` — `ListenerGuard::{drain, join, unregister}` | `drain` / `unregister` | closed generation before acknowledgement | drop observation, retry without reopening |
| `transport/spi/listener.rs` — `ServiceOwner::join` | retirement barrier | waiter while destructor runs | drop observer, recheck retirement on retry |
| `transport/spi/listener.rs` — `ServiceOwner::{deliver_pending, drive_pending, service, service_once}` | owner progress | accepted deliveries or idle service waiter | detach observer, later pass resumes |
