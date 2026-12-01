# Common encoded publisher migration

The bounded publisher now lives in the no_std SDK package `up-rust-application`;
`communication::application::Publisher<T>` re-exports the same implementation
on hosts. Its schema profile is chosen with `PublisherDeployment`; preparation,
`enter_runtime`, and activation are separate phases. Publish remains `.await`
but executes synchronous bounded core work per poll, with fixed `PublishError`.
The actual migrated service and host fixture are `examples/support/independent_apps/
multiple_publishers.rs` and `tests/independent_roles_proof.rs`. See the
[common publisher guide](src/guide/applications.md) for exact setup and errors.

Existing `Event::publisher` and `Deployment::publisher` factories return
`LegacyPublisher<T>`; their older examples below are compatibility paths, not
heap-free migrations. Native ownership may legitimately use a separate family.
Neither this rename nor source line counts establish application acceptance.

# Dispatchers can set the routing sink of a Publish message

Code that forwards Publish messages between devices as a dispatcher, such as a
uStreamer, can opt into the default-off `dispatcher-api` Cargo feature to set a
validated Publish routing sink on an existing `UMessage`.

* `UMessage::with_publish_routing_sink(authority)` (feature `dispatcher-api`)
  returns a Publish message with its sink set to `//authority/FFFF/FF/FFFF`,
  replacing any routing sink that it carries, and keeps every other attribute
  and the payload. It refuses another message kind, and an empty, wildcard, or
  invalid authority, with `UMessageError::AttributesValidationError`, consuming
  the message on error.
* It checks the message kind and the form of the sink only. It does not
  establish that the caller is a dispatcher or may route the message, that
  subscribers exist at `authority` or can be reached, or that any transport will
  deliver the message.
* `dispatcher-api` is off by default and expresses intended API audience only.
  Because Cargo unifies features across a build, enabling it in any dependency
  makes the method available build-wide; the feature is neither access control
  nor caller-role authentication.

Unchanged: `UMessageBuilder::publish` sets no sink; `TxTemplate::route` refuses
a Publish `RouteDefinition` whose `sink` is present with
`SetupError::InvalidRoute("publish route sink")`; and the local native Publish
route refuses a received frame with a sink with
`LocalError::Refused("native route/type identity mismatch")`. How a transport
uses a Publish routing sink, or whether it refuses a message that carries one,
is stated by that transport.

# LocalTransport refuses Publish messages carrying a sink

`LocalTransport` (feature `util`) is an in-process fan-out transport with no
authority-to-remote-endpoint routing contract. `LocalTransport::send` refuses
any Publish message carrying a sink before dispatch with `UCode::Unimplemented`
and exact message `"LocalTransport does not support a Publish routing sink"`,
even when a registered listener's sink filter would match.

* This deliberately ends previously possible in-process callback delivery of a
  Publish carrying a sink to a registered listener whose sink filter matched.
* `ClassicCarriage<LocalTransport>` propagates that returned send error to its
  caller without counting it in `ClassicCarriageStats::rejected`.

Unchanged: ordinary Publish messages without a sink, `Request`, `Response`, and
`Notification` messages, and listener registration, unregistration, and filter
matching behavior are unchanged.

# Two-mode RPC server responses carry the request priority

A two-mode `RpcServer` sends each response—from `Request::respond`,
`Request::respond_failure`, or `Request::respond_in_place`—with the priority of
the request it answers, rather than always sending the response route's `CS4`
default. `up-rust-tokio` adapts `up_rust::two_mode::RpcServer` and yields
`up_rust::two_mode::Request` directly, so async servers using `up-rust-tokio`
inherit this behavior.

Callers constructing response messages directly through
`UMessageBuilder::response` or `UFrameMetadata::response` keep the existing
`CS4` initial value and `with_priority` setter; answering a request above `CS4`
requires copying the request's priority (with `with_priority` or
`UMessageBuilder::response_for_request`).

# Two-mode RPC client setup refuses explicit priority below CS4

`RpcClientBuilder::build` and `RpcClientBuilder::try_build` refuse an explicit
priority below `UPriority::CS4` with
`StartupError::InvalidConfig("RPC request priority below CS4")`, before
describing or placing the wire and without consuming setup resources. On
`try_build`, the refusal returns the builder and leaves the `TransportSetup`
usable so a caller can set a priority of at least `CS4` and retry. Omitted
priority keeps the existing `UPriority::CS4` default.

# Native frames may carry the Publish routing sink

This concerns code that builds, validates, encodes, decodes or converts native
frame metadata or native headers, code that matches the text of the error that a
Publish frame sink produces, and deployments that mix peers built before and after
this change.

Changed:

* `UFrameMetadata::validate` and `up_rust_core::frame::header::validate_parts`
  accept a Publish frame without a sink, or with a sink for which
  `is_publish_routing_sink` returns `true`. Before, both refused every Publish
  sink. Every conversion that validates frame metadata or a header follows:
  `UAttributes::try_project_to_frame_metadata`,
  `try_project_umessage_to_frame_metadata`, `try_project_frame_to_umessage`, the
  field-block codec, the in-place header writers and parser, the fixed ABI
  profile, `UOwnedFrame` construction and both whole-frame envelopes. Each keeps
  the sink unchanged; none removes it or supplies one.
* Every other Publish frame sink is refused by `UFrameMetadata::validate` with the
  text "publish frame sink must have a non-empty, non-wildcard authority name and
  wildcards in all other fields", which replaces "publish frame must not have a
  sink". The native header error stays `UFrameHeaderError::Invalid("sink for
  message kind")`. A Notification still needs a concrete notification destination
  as its sink, and the routing sink is not one.
* `ClassicCarriage` now delivers a received Publish with the routing sink to an
  owned listener whose sink filter matches it, as a frame that keeps the sink, and
  a receive call through it returns such a frame instead of an error. An omitted
  sink filter still matches only a message without a sink. `MessageContext::sink`
  can therefore hold the routing sink of a delivered publication.
* `TxTemplate::route` refuses a Publish `RouteDefinition` whose `sink` is present,
  including the routing sink, with `SetupError::InvalidRoute("publish route
  sink")`. Before, such a definition was refused with
  `SetupError::InvalidRoute("metadata invariants")`. A native producer still has
  no way to set a Publish sink.

Unchanged:

* The local native Publish route refuses a received frame with any sink, the
  routing sink included, with `LocalError::Refused("native route/type identity
  mismatch")`. It has no use for a remote routing hint.
* The encoding: the sink is the existing optional field of the field block, the
  in-place header, both whole-frame envelopes and the ABI profile, within the
  existing capacities. The frame-fields format version, envelope version 1 and ABI
  version 1 are unchanged.
* Carrier routes and the opaque zero-copy route apply their own filters and
  restrictions to a frame that header validation accepts. A carrier lending leg
  names one physical service, so a routing-sink filter on it needs an exact
  physical sink, and an exact sink filter does not match a routing sink. The opaque
  route still requires an exact sink.

Peers built before this change refuse a Publish frame with a sink wherever they
validate frame metadata or a header, with the errors they had for any Publish
sink. A call that can return the error returns it; their listener paths drop the
frame, some with a warning only and some silently. That the bytes decode gives no
operational compatibility: emit the routing sink only where every peer on the
path accepts it.

# Owned listeners count the frames and messages they cannot convert

This concerns code that receives through `ClassicCarriage`, through the owned-frame
`Subscriber`, `Notifier` or `RpcServer` in `up_rust::communication::owned`, or
through the owned listeners of a selected-wire `UWireTransport` or a configured
`OwnedWireTransport`, and code that watches received traffic for loss.

Changed:

* A message that a `ClassicCarriage` listener receives, that matches the listener's
  filters and that cannot be projected to an owned frame is counted in
  `ClassicCarriage::stats().rejected`, once for each listener it is delivered to,
  and a warning naming the listener's filters is logged through `tracing`. The
  listener is not called for it.
* A frame delivered to an owned `Subscriber` or `Notifier` handler that cannot be
  projected to a `UMessage` is counted in that role's `stats().rejected`
  (`ListenerStats`), and a warning naming the registration's filters is logged.
  The handler is not called for it.
* An owned `RpcServer` counts in `stats()` (`ServerStats`) a request frame that it
  cannot project to a message (`rejected`: no handler is called and no reply is
  sent), a reply that it cannot build or project to a frame (`reply_rejected`: no
  reply is sent) and a reply whose send the transport returns an error for
  (`send_failed`). `send_failed` includes an error from a conversion that the
  transport performs while sending, such as the projection of the reply to a
  `UMessage` in `ClassicCarriage`. Each delivered request increments at most one
  of them; a reply that is sent increments none. Each is also logged as a warning
  naming the endpoint's resource ID.
* An encoded frame delivered to an owned listener of a `UWireTransport` or an
  `OwnedWireTransport` whose metadata cannot be decoded is counted in
  `UWireTransport::owned_listener_stats().rejected` or
  `OwnedWireTransport::stats().rejected` (`OwnedWireStats`), once for each
  listener it is delivered to, and a warning naming the listener's filters is
  logged. Before, the first logged a warning only and the second dropped the frame
  silently. The listener is not called for it.
* New public items: `ClassicCarriageStats`, `communication::owned::ListenerStats`,
  `communication::owned::ServerStats` and `OwnedWireStats`, the `stats` methods of
  `ClassicCarriage`, `OwnedWireTransport` and the owned `Subscriber`, `Notifier`
  and `RpcServer`, and `UWireTransport::owned_listener_stats`. Constructors and
  other signatures are unchanged.

Unchanged: an error that a call can return is returned and not counted, including
a pull receive through `ClassicCarriage`, `UWireTransport` or `OwnedWireTransport`
and `RpcClient::invoke_method`. A message or frame outside a listener's filters is
not counted. A request that arrives after the server's transport is dropped is not
handled and not counted. Each counter belongs to one carriage, transport or role
value and aggregates all its listeners; it counts deliveries, so a message
rejected by N matching listeners counts N. A frame rejected at one layer is not
passed to the layer above, so it is counted once. Counters from different layers,
including a transport's own count of a send it refused, are not a total of lost
messages. The warnings are diagnostics and are not a delivery guarantee.

# A seal closes a startup memory to new requests and fixes its figures

This concerns code that places into a source-backed startup memory on one thread
while another thread seals that memory or enters runtime on it, a `RegionSource`
callback that seals or places into the memory it is supplying, code that reads
`accounting()` or the `Debug` text of a memory while or after it is sealed, and code
that matches every error a placement returns.

Changed:

* A request to the memory's source is admitted by one atomic read-modify-write on
  the memory's state, the last step before the source is called. No request is
  admitted once sealing of the memory has begun, or, through the caller's handle,
  once a transport using the memory has entered runtime; such a placement is refused
  with `RegionSealed` and asks the source nothing. Before, a placement whose check
  passed just before a seal could ask the source after that seal had returned. A
  placement that fits a region already linked makes no request and is not newly
  ordered by this.
* A seal now freezes every region of the memory and closes its last region, so once
  a seal call returns no placement takes effect, no region is linked and no linked
  figure changes. A placement that finds a frozen region or a closed memory is
  refused with `RegionSealed`, zero-size placements included.
* A request admitted before sealing began can still start, run or return after a
  seal call has returned. When the region it returns was not linked before the seal
  closed the memory, its placement is refused with `RegionSealed` after it asked the
  source, and the region is retained for the process: never linked, never placed
  from, and counted by the new `retained_unlinked_bytes`. A region too small for its
  header returned to such a request is refused with `MemoryExhausted`, as before,
  and counted there too; handling it first completes the seal's sweep where no seal
  call has yet. A short region linked before the close is linked and
  counted, and its placement refused with `MemoryExhausted`, as before. This changes
  the run-time refusal of a placement from a sealed memory (`req~ssr-mode-backstop~1`,
  under the locally accepted, not yet adopted, revision 5 of
  `req~ssr-memory-sealed`): such a refused placement can leave regions linked before
  the close and memory retained, instead of changing nothing; it is still refused
  with a named error.
* A `RegionSource` callback that seals the memory it is supplying now makes its own
  placement fail with `RegionSealed`, and the region it returns is retained, not
  linked. Before, that region was linked and the placement could succeed after the
  seal.
* `seal(self)` reports the memory's final linked figures, the same as every other
  seal of that memory. `accounting()` and the `Debug` text, of a memory or of its
  `MemoryObserver`, give those figures whenever they find that sealing has begun,
  and whenever they are ordered after a seal call's return. Finding the seal, they
  complete its sweep themselves where no seal call has yet, so they may write
  atomics, where before they only read them, until they are ordered after a seal
  call's return; from then on they only read. `Debug` prints `sealed: true` only
  together with the final figures.
* New: `StartupMemory::retained_unlinked_bytes` returns `RetainedUnlinked { bytes,
  settled }` (`non_exhaustive`). `bytes` saturates at `isize::MAX`, where it is a
  lower bound. `settled` is true once the memory is sealed and no request admitted
  before sealing began is still in progress; the figure is then final.
  `StartupMemory::observer` returns a `MemoryObserver`, `Copy`, `Send` and `Sync`,
  whose `accounting()` and `retained_unlinked_bytes()` stay usable after
  `seal(self)`. Both types are re-exported from `up_rust_std::startup`,
  `up_rust::startup` and `up_rust::two_mode`.
* A placement that grows the memory makes two more atomic read-modify-writes on the
  memory's state. A seal call, including the one the last setup's `enter_runtime`
  makes, costs atomic operations in proportion to the regions linked and the
  requests in progress; it never waits for a request.
* The number of requests in progress at once has a width, `usize::MAX >> 2`. At it,
  a placement is refused with `MemoryExhausted` without asking the source. No
  memory reaches this in practice.

Unchanged: non-reentrant single-threaded behaviour, whose callbacks neither seal nor
place into the same memory, including where each placement lands, its outcome, the
size of each request and the `accounting()` figures; a region too small for its
header returned while the memory is unsealed, which is refused with
`MemoryExhausted` and not counted; which operations seal a memory; `MemoryReport`
and `MemoryAccounting`; every existing signature and error variant; and the size of
a startup memory's bookkeeping.

What each configuration does with a request in progress when a memory is sealed,
how it reports that none is still in progress, the cap on the retained figure and
the memory models under which these orderings are stated are in
`docs/component-guidance/memory-and-providers.md`.

# A setup is refused once a seal of its memory has begun

This concerns code that starts setups (`TransportSetup::lending_on`, `handoff_on`
and their `try_` forms, or `LocalTransportSetup::new_in` and `try_new_in`) on a
startup memory while another thread seals that memory or enters runtime on it, and
code that matches every error a setup constructor returns.

Changed:

* A setup is refused with `RegionSealed` once a seal call on its memory has begun
  and is ordered before the setup's start, including while that seal call has not
  yet returned. A setup that is not refused is recorded before sealing of the
  memory begins, so it is ordered before every seal of that memory completes. Before,
  a setup whose check passed just before a seal could be recorded after the seal
  had completed; it was then refused at its first placement, after the binding's
  `recover_predecessor` had run. Now it is refused at its start, before
  `recover_predecessor`, and the `try_` forms return the binding untouched.
* A setup refused because a seal has begun leaves the memory sealed: a placement or
  setup through any handle that is ordered after that refusal, such as a later one
  on the same thread, is refused too.
* Through the caller's handle, a setup is likewise refused once a transport using
  the memory has entered runtime and that entry is ordered before the setup's start,
  even when the setup's first check ran earlier. Such a refusal seals nothing.
* The setup constructors can return `TableFull`, as
  `StartupError::Memory(TableFull)` from a mode setup and
  `LocalError::Memory(TableFull)` from a local setup, when the memory already
  records `usize::MAX >> 2` setups that have not ended. No memory reaches this in
  practice. Before, the count was not checked.
* Each seal call, whether by `StartupMemory::seal`, by the last setup ending after a
  runtime entry or by the return of `enter_runtime_all`, and each runtime entry
  makes one more atomic read-modify-write. A setup's start records with a
  compare-exchange loop instead of one atomic add; it retries only when another
  thread changed the memory's setup count or flags meanwhile. The last setup to end
  no longer loads the memory's state word.

Unchanged: single-threaded behaviour, apart from the unreachable `TableFull`;
which operations seal a memory; the order of a setup constructor's checks (a local
setup's zero-capacity check first, then the memory's refusal, before a mode setup's
`recover_predecessor` and before any reservation); a setup recorded before a seal of
its memory began, which is still refused at its first placement, after the
binding's `recover_predecessor` has run, when that seal completes first; every
signature and error variant; and the size of a startup memory's bookkeeping.

# A growing placement lands in the region returned for its request

This concerns code whose `RegionSource` callback places into the startup memory it
is supplying before it returns, and code that grows one source-backed memory from
several threads at once and relies on where placements land or how many requests
they make.

Changed:

* A placement that makes a `StartupMemory` grow now reserves its bytes in the
  region the source returned for it before that region is linked into the memory,
  and then returns. Before, the region was linked first, and the placement was
  retried from the memory's current region. A placement therefore asks its source
  at most once.
* When the callback grows the same memory before it returns, the outer placement
  now lands in the region returned for its own request, which is linked after the
  nested one. Before, it landed wherever the retry first found room, for example
  after the nested placement in the nested request's region. Such a callback can
  therefore change where later placements land, how many requests they make, and,
  with a source that runs out, whether a later placement succeeds, in either
  direction. For example, with a first region of 512 bytes, 1024 bytes returned for
  an outer `bytes(600)` and 2048 for a `bytes(700)` that its callback places first,
  followed by two more `bytes(700)`: before, all four succeeded with three requests; now the last
  asks a fourth time and is refused `MemoryExhausted` when the source returns
  `None`.
* When several threads grow one memory, a placement keeps the room it reserved in
  the region returned for it; another placement can use only the rest of that
  region.

Unchanged: single-threaded placement whose callbacks do not place into the same
memory, including where each placement lands, its outcome, the size of each
request and the `accounting()` figures; a region shorter than requested, which is
still linked as capacity while its placement is refused; a region too small for its
header, which is refused and not linked; every signature and error variant; and
when a memory is sealed and what a sealed memory refuses.

# `enter_runtime_all` seals the startup memories of the setups it pulls

This concerns code that calls `enter_runtime_all` (`up_rust::two_mode::enter_runtime_all`,
from `up-rust-core`) and keeps using a startup memory after it returns: through a
setup that stayed outside the call, a local setup, the caller's own handle after a
refused call, or a retry on the same memory. It also concerns code that sizes a
startup memory to hold an exact number of setups.

Changed:

* When `enter_runtime_all` returns, with `Ok` or with `Err`, the `StartupMemory` of
  every setup it pulled from its input is sealed for every handle. From then on a
  placement, a route build, a new setup and a runtime entry on that memory are
  refused with `RegionSealed`. Before, such a memory was sealed only by
  `StartupMemory::seal` or once the last setup sharing it had entered runtime, so a
  setup kept alive outside the call kept initialization open for itself.
* A pulled setup that refused counts. After a refused call the memory is sealed even
  when no transport on it entered runtime, so the caller's handle no longer places
  there. A new initialization needs a fresh memory; startup failure is still a
  restart.
* Only pulled setups decide. A setup left in a borrowed iterator
  (`setups.by_ref().take(n)`), never produced by a lazy input, or not reached because a
  refusal or the collector stopped first, seals nothing itself. It is refused only
  when it shares a memory with a pulled setup. A setup kept alive or forgotten does
  not hold a sealed memory open. A collector that stops early, such as
  one that keeps the first runtime, seals only the memories of the setups it pulled.
  The call pulls no more setups than before and drains nothing.
* The seal happens after `collect` returns, so every setup of one call on one memory
  still enters. Calls on other threads, and calls nested in caller code that the call
  runs (the input's `next`, the collector's `from_iter`, a binding's `start`, a
  `RegionSource`), each seal the memories of their own pulled setups when they
  return. A setup pulled after a nested call sealed its memory is refused by its own
  entry.
* A local setup on a sealed memory: `LocalTransportSetup::enter_runtime` and
  `LocalTransportSetup::try_new_in` are refused with `LocalError::Memory(RegionSealed)`,
  and `LocalTransportSetup::native` with `LocalError::Refused("native envelope
  preparation")`.
* If a panic unwinds out of the call, the memories of the setups pulled so far are
  sealed as its frame unwinds, after the input, the collector and their values have
  been dropped, as far as their ordinary destruction runs. A value that caller code
  forgets is not dropped, and a destructor that never returns prevents the seal. An
  abort, a `panic = "abort"` build or a destructor that panics during the unwind ends
  the process with no seal made.
* Each `TransportSetup` reserves one more slot from its own startup memory, its group
  link, after its four other slots and before it takes the binding. On a
  source-backed memory this reservation can grow the memory, so the source's
  `region` (caller code, which may reenter the memory or panic) can run at one more
  point of construction, and growth can come earlier with other request sizes. The
  first request of `from_source` is unchanged. A construction with room for the four
  slots but not the link is refused there with `MemoryExhausted`, and `try_*_on`
  returns the binding.

Cost of the link, measured except where a row says planned:

| | before | after |
|---|---|---|
| link | none | 16 bytes, alignment 8, on 64-bit targets (macOS and Linux arm64); 8 bytes, alignment 4, on the Cortex-M7 and RV32 models |
| `accounting().used` of one `handoff_on` or `lending_on` setup, macOS arm64 | 320 bytes | 336 bytes |
| fixed memory that holds exactly three handoff setups, macOS arm64, 64-byte aligned | 1040 bytes | 1088 bytes; at 1040 the third setup is refused `MemoryExhausted` |
| source requests of `from_source(1024)` and six setups, macOS arm64 | `[1040, 168, 128, 160, 168, 128, 160, 168, 128, 160]` | `[1040, 160, 168, 128, 160, 168, 128, 160, 168, 128, 160]` |
| MCU worker-control fixture, planned (exact 32-bit plan, not measured on the targets) | Cortex-M7 6987, RV32 7035 bytes | Cortex-M7 7003, RV32 7035 bytes |
| `size_of::<TransportSetup>()`, macOS arm64 | 560 bytes | 560 bytes |

Alignment padding decides the per-target figures, so measure on the target rather
than adding the link's size.

The MCU row is a plan, not a measurement: it replays the fixture's host placement
trace with the 32-bit layouts that the target compiler reports. Its "before"
figures replay the code before this change. The constants then recorded in
`core/src/transport/mcu_service_control.rs`, Cortex-M7 6963 and RV32 6995 bytes,
had been planned for an earlier version of the flow.

Unchanged: the signature and bounds of `enter_runtime_all`, every error variant, the
order of construction refusals, the ordinary destruction of inputs, collectors and
setups, `StartupMemory::seal`, and the seal when the last setup on a memory has
entered runtime. A transport that entered keeps its startup storage.

Build every route on every setup that shares a memory before the call that enters
any of them, and enter them in one call:

```diff
 let a = TransportSetup::handoff_on(&memory, init, binding_a)?;
 let b = TransportSetup::handoff_on(&memory, init, binding_b)?;
-let mut runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![a])?;
-let sub = Subscriber::<u32>::on(&b, topic).wire(wire).build()?; // served before
-runtimes.push(b.enter_runtime()?);
+let sub = Subscriber::<u32>::on(&b, topic).wire(wire).build()?;
+let runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![a, b])?; // seals `memory`
```

After a refused call, do not retry on the same memory:

```diff
 match enter_runtime_all::<Vec<TransportRuntime>, _>(setups) {
     Ok(runtimes) => run(runtimes),
-    Err(error) => retry_on(&memory, error), // placed and built setups again
+    Err(error) => restart(error), // `memory` is sealed; a new attempt needs a fresh one
 }
```

A borrowed input seals only what it pulled, and what shares a memory with it:

```diff
 let mut setups = vec![a_on_m1, b_on_m1, c_on_m2].into_iter();
 let first: Vec<TransportRuntime> = enter_runtime_all(setups.by_ref().take(1))?;
-// `b_on_m1` and `c_on_m2` are still served here.
+// `b_on_m1` shares M1 with the pulled `a_on_m1`: refused `RegionSealed`.
+// `c_on_m2` is still served; enter it in a later call.
```

Enter a local setup that shares the memory before the call:

```diff
 let local = LocalTransportSetup::new_in(&memory, local_binding)?;
-let runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![setup])?;
-let local_runtime = local.enter_runtime()?;
+let local_runtime = local.enter_runtime()?;
+let runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![setup])?;
```

Size a memory that must hold an exact number of setups from `accounting()` measured
on the target:

```diff
-let memory = StartupMemory::new(three_setups_of_1040_bytes)?;
+let memory = StartupMemory::new(three_setups_of_1088_bytes)?; // each setup's link included
```

A lazy input and an early-stopping collector behave as before for every setup the
call does not pull; only the pulled setup's memory is sealed:

```rust,ignore
// `First` keeps the first runtime and stops pulling.
let setups = memories.iter().map(|m| TransportSetup::handoff_on(m, init, make()).unwrap());
let First(runtime) = enter_runtime_all(setups)?;
// One setup was constructed and entered; only `memories[0]` is sealed.
```

A caught panic leaves the pulled setups' memories sealed too (`panic = "unwind"`):

```rust,ignore
let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
    enter_runtime_all::<Vec<TransportRuntime>, _>(setups)
}));
// Returned or unwound: every memory a pulled setup used is sealed.
```

# The platform clock read reports failure

This concerns code that implements `Platform` (`up_rust::two_mode::Platform`,
from `up-rust-core`). The platform contract asks a backend to report a failed
clock read instead of panicking or substituting another time, and the SDK to
treat a monotonic reading earlier than one it already holds as a failed read.
`Platform::now` returns a plain `Monotonic` and cannot report a failure, so the
contract changes in steps. The first step only added items: existing
implementations and callers compile unchanged. Later steps, described below and
in the entries that follow, change what a caller observes, mostly when a clock
read fails.

Added:

* `Platform::try_now(&self) -> Result<Monotonic, ClockError>`, a provided method
  that returns `Ok(self.now())`. It is a bridge: the final step of this migration
  changes `Platform::now` itself to return `Result<Monotonic, ClockError>` and
  removes `try_now`.
* `ClockError`, what a backend reports: `Os { code }`, `NotReady`, `SteppedBack`
  and `OutOfRange`. It is `#[non_exhaustive]`.
* `ClockFailure`, why the SDK cannot use a monotonic reading: `Read(ClockError)`,
  or `SteppedBack { held, read }` for a reading below one already held. It is
  `#[non_exhaustive]`.
* `MonotonicGuard`, an opaque high-water mark (`MonotonicGuard::new()`, a `const
  fn`, and `Default`; no public method), and `Platform::monotonic_guard(&self) ->
  Option<&MonotonicGuard>`, a provided method that returns `None`. A backend whose
  values all read one clock may return one `static` guard, so that every reader
  of that clock shares one mark.
* `up_rust::two_mode` re-exports `ClockError`, `ClockFailure` and `MonotonicGuard`
  beside `Monotonic`, `Platform` and `PlatformInit`.

An implementer whose clock read can fail overrides `try_now` now and returns
`Err` for a failed read, never a substitute time:

```diff
-use up_rust::two_mode::{Monotonic, Platform};
+use up_rust::two_mode::{ClockError, Monotonic, MonotonicGuard, Platform};
+
+static GUARD: MonotonicGuard = MonotonicGuard::new();

 impl Platform for MyBackend {
     fn now(&self) -> Monotonic {
         // Today a failed read has nowhere to go but a substitute.
         self.read_clock().unwrap_or(Monotonic(0))
     }
+
+    fn try_now(&self) -> Result<Monotonic, ClockError> {
+        self.read_clock().ok_or(ClockError::Os { code: self.last_error() })
+    }
+
+    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
+        Some(&GUARD)
+    }

     // unix_time_ms, wait, wake_one and wake_all are unchanged.
 }
```

The shipped Linux and QNX backends override both methods. Their `try_now`
reads `CLOCK_MONOTONIC` and returns `Err(ClockError::Os { code })`, with the
call's `errno`, when the call fails, and `Err(ClockError::OutOfRange)` when the
reading does not fit `Monotonic` (a negative field, nanoseconds of one second
or more, or more nanoseconds than `u64` holds). Their `monotonic_guard` returns
the backend's one `static` guard, so every native read in a process shares one
mark. Their `now()` is unchanged. The QNX backend remains source only: it is
type-checked, never compiled for or run on a QNX target.

The macOS backend overrides both methods too. Its `try_now` reads
`CLOCK_UPTIME_RAW` with `clock_gettime` and checks the call's status; `now()`
still reads the same clock with `clock_gettime_nsec_np`, unchanged. A failed
call gives `Err(ClockError::Os { code })` with the call's `errno`, and a reading
that does not fit `Monotonic` gives `Err(ClockError::OutOfRange)`, as on Linux.
Its `monotonic_guard` returns the backend's one `static` guard. One observable
result changes, on a failed read only: the backend's timed `wait` now takes its
remaining time from `try_now`, and when that read fails it returns
`WaitResult::Returned` at once, without sleeping. Before, the read could not
report a failure and the wait slept for the time left until the deadline from
whatever value the call returned. With a clock that reads, every decision of
the wait is the one it made before. While the clock keeps failing, a public
`Signal::wait_on` with a deadline on this backend therefore loops without
sleeping until the read succeeds or the signal is notified. Handling that
depends on the cause of the failure comes with the later steps that move the
waits onto the checked read.

The MCU backend (`cortex-m7-an500` and `riscv32-sifive-e`) overrides both
methods too. Its `try_now` returns `Err(ClockError::NotReady)` before the boot
entry, where `now()` returns 0; `Err(ClockError::SteppedBack)` for a device
reading below the highest one it has accepted, where `now()` returns that
latched maximum; and `Err(ClockError::OutOfRange)` when a device reading's
nanoseconds do not fit `u64`, where `now()` saturates. Every
reading it returns is the value `now()` returns for the same device reading.
Its `monotonic_guard` returns the backend's one `static` guard. Its `now()` is
unchanged. Two observable results change, on a failed read only:
`unix_time_ms()` returns `None` when the monotonic read fails, instead of a time
derived from the latched value; and the backend's thread-mode `wait` returns
`WaitResult::Returned` at once, without sleeping, when its own clock read
fails. While the clock keeps failing, a public `Signal::wait_on` with a
deadline on this backend therefore loops without sleeping, and can end later
than before. Handling that depends on the cause of the failure comes with the
later steps that move the waits onto the checked read. Inside the backend, the
alarm it re-arms after each dispatch also reads `try_now`; on a failed read it
still pends the dispatch when a request is recorded, and arms a bounded retry
otherwise. The MCU builds are compiled, not run, by this crate's checks.

Which SDK code reads the clock through `try_now` so far, and so acts on a
failure it reports:

* inside the backends: the macOS and MCU backends' timed waits, the MCU
  backend's `unix_time_ms`, and the alarm the MCU backend re-arms (above);
* through a `MonotonicGuard`: a transport's runtime wait
  (`TransportRuntime::wait` and `TransportRuntime::wait_checked`), its
  deadline worker, the read with which each route is serviced in a pass of the
  deadline service, and every read with which the deadline service plans its
  next wait (on the worker, in the runtime wait and in the MCU backend's
  dispatch), with the transport's guard, and the POSIX deadline worker's park
  loop, with the backend's guard (see "Waits recheck the time and can report a
  failed clock" below);
* in setup, through a `MonotonicGuard`: the read that starts each monitored
  route's first deadline gap, with the transport's guard, and the POSIX deadline
  worker's readiness wait, with the backend's guard (see "Setup is refused when
  a clock read it needs fails" below);
* for an RPC call, through the transport's guard: the read that sets the call's
  deadline when it starts, a poll's read, and the read when a response to it is
  accepted (see "RPC calls end when their deadline clock cannot be read"
  below);
* for arrivals and receives, through the transport's guard: the deadline check
  made when a route is received from, the sample of a direct push arrival
  (`RuntimePort::deliver` and `RuntimePort::deliver_frame`),
  `RuntimePort::try_arrival_now`, and the fresh read with which
  `RuntimePort::arrived` checks a binding's sample (see "Arrival samples report
  a failed clock" below).

A route whose read fails or steps back in a pass of the deadline service is
not serviced in that pass: no deadline check is made for it on an unknown
time. Its `DeadlineReport::missing_sample` is set (it now also means that the
deadline service could not read the clock for a check of the route). When the
read is the one that sets it, the transport's signal is notified, so a
`TransportRuntime::wait` that is running that pass returns
`SignalWait::Notified`. A route without a monitor, or one whose
`missing_sample` is already set, notifies nothing. The deadline service is not
notified, so a clock that keeps failing does not make it run again. The other routes of
the pass are serviced with their own readings. The calls of an RPC client
whose response route is skipped this way, and that are still waiting for a
response, end in that pass as when their deadline passes (see "RPC calls end
when their deadline clock cannot be read" below). Planning a wait on a failed
or stepped-back read gives no service time, never an immediate pass.

A pass of the deadline service takes no start reading, and its completion
reading, which decides nothing, is taken through the transport's guard too,
only when no route's read failed in the pass. Outside the backends, two reads
of the monotonic clock that a caller reaches still call `now()`, so a failure
there is not acted on: `RuntimePort::arrival_now`, which changes at the final
step, and the read with which `Signal::wait` sets its deadline (see "Waits
recheck the time and can report a failed clock" below). A route's setup reads no monotonic clock: a send route starts its message
IDs from the wall clock, and is refused when that read fails (see "Arrival
samples report a failed clock" below). At the final step, move the body of
`try_now` into `now`, delete `try_now`, and handle the `Result` wherever you
call `now()`.

# Setup is refused when a clock read it needs fails

This concerns code that matches on `StartupError` (from `up_rust::two_mode`, or
`up-rust-core`'s `transport` module) or that enters runtime mode on a platform
whose monotonic clock read can fail. The platform contract makes a failed
clock read fail closed, and says that an operation whose contract requires no
clock reading is not refused for an unreadable clock. This step applies that
to the reads setup takes.

Added:

* `StartupError::ClockUnavailable { operation: &'static str, failure:
  Option<ClockFailure> }`: setup needed a clock reading and the read failed, so
  setup is refused. `operation` names the read. `failure` is why the monotonic
  clock could not be used (`ClockFailure::Read` for a failed read,
  `ClockFailure::SteppedBack` for a reading earlier than one already held); it
  is `None` when the clock that could not be read is the wall clock. Its
  `code()` is `UCode::Unavailable`. `StartupError` is `#[non_exhaustive]`, so a
  match that compiled before still compiles; its wildcard arm now also receives
  this refusal. A caller that reports refusals by kind can name it:

```diff
 use up_rust::two_mode::StartupError;

 fn kind(error: &StartupError) -> &'static str {
     match error {
         StartupError::Memory(_) => "startup memory",
         StartupError::DeadlineTiming { .. } | StartupError::DeadlineWorker { .. } => {
             "deadline service"
         }
+        // A clock read that setup needed failed: the platform, not the
+        // configuration.
+        StartupError::ClockUnavailable { .. } => "clock",
         _ => "configuration",
     }
 }
```

When setup is now refused with it, on a failed or stepped-back read only:

* Arming a monitored route's deadline monitor at runtime entry
  (`TransportSetup::enter_runtime`). The read that starts each monitored
  route's first deadline gap is taken through the transport's guard, one per
  monitored route, and all of them are taken before any monitor is published.
  If one fails, entry is refused, no route of the refused setup has a published
  monitor, and the prepared deadline worker is cancelled, as on the other
  refusals of entry. With a clock that reads, each monitored route's first gap
  starts from its own reading, as before. A native setup with a monitored route
  is still refused earlier, for its missing timing qualification.
* Preparing the POSIX deadline worker. The wait for the created worker to
  report itself ready times each wait from a reading through the backend's
  guard. If that read fails, the worker is cancelled and joined, as when its
  initialization fails, and preparation is refused.
* Building a send route, on a failed wall-clock read: see "Arrival samples
  report a failed clock" below. `failure` is then `None`.

A transport with no monitored route is not refused for an unreadable monotonic
clock: it has no deadline gap to start, so deadline arming at runtime entry
reads no monotonic clock for it, neither `try_now` nor `now()`, and entry makes
no read through `try_now`. The wall clock check at entry is
unchanged: it still refuses with `StartupError::InvalidConfig`.

# Waits recheck the time and can report a failed clock

This concerns code that calls `TransportRuntime::wait` (from
`up_rust::two_mode`, or `up-rust-core`'s `transport` module). The platform
contract asks the SDK, after a platform wait returns early, spuriously or late,
to recheck the awaited condition and the time itself before it waits again or
returns, and not to let an operation that depends on a clock reading succeed on
an unknown time. This step applies that to a transport's runtime wait. The
signature of `TransportRuntime::wait` and the exhaustive `SignalWait` it returns
are unchanged; one method is added. The waits on a `Signal` itself
(`Signal::wait_on` and `Signal::wait`) are not changed by this step; a later
step changes them the same way and extends this entry.

Added:

* `TransportRuntime::wait_checked(&self, token: WaitToken, timeout: Duration)
  -> Result<SignalWait, ClockFailure>`: `TransportRuntime::wait` with the cause
  of a failed clock read. `Ok(SignalWait::TimedOut)` means the wait's own read
  of the monotonic clock is at or past its deadline. `Err(failure)` means a
  read the wait needs failed or read earlier than a reading the transport
  already holds, so it cannot tell whether the deadline passed; it returns at
  once when the first read, which fixes the deadline, fails. A notification
  seen at that point still gives `Ok(SignalWait::Notified)`.

What `TransportRuntime::wait` does now:

* It reads the monotonic clock through the transport's guard (the platform's
  `monotonic_guard()`, else one the transport holds) to fix its deadline, after
  each of its service passes, and after every return of the platform's wait.
* With a clock that reads, every decision it makes is the one it made before,
  except for a platform wait that returns early: one that reports `TimedOut`
  before the deadline is waited again (before, the wait ran another service
  pass and planned again), and one that keeps returning `Returned` without a
  notification past the deadline no longer keeps it waiting. Each inner wait
  ends at its own deadline, by the SDK's own reading. A platform wait that
  returns late ends it after that one return.
* On a failed or stepped-back read it returns `SignalWait::TimedOut` (a
  notification it sees then still gives `SignalWait::Notified`). Before, a read
  could not fail.

A caller loop that retries `TimedOut` blindly spins while the clock fails: each
call's first read fails, so it returns at once. A caller that must tell a
failed clock from a timeout uses `wait_checked`, which gives the cause:

```diff
 use core::time::Duration;
-use up_rust::two_mode::{SignalWait, TransportRuntime};
+use up_rust::two_mode::{ClockFailure, SignalWait, TransportRuntime};

-fn serve(runtime: &TransportRuntime) {
+fn serve(runtime: &TransportRuntime) -> Result<(), ClockFailure> {
     loop {
         let token = runtime.wait_token();
         poll_routes(runtime);
-        match runtime.wait(token, Duration::from_millis(10)) {
-            // While the clock fails this returns at once, and the loop spins.
-            SignalWait::Notified | SignalWait::TimedOut => continue,
-            SignalWait::WrongSignal => unreachable!("token from this runtime"),
+        match runtime.wait_checked(token, Duration::from_millis(10)) {
+            Ok(SignalWait::Notified | SignalWait::TimedOut) => continue,
+            Ok(SignalWait::WrongSignal) => unreachable!("token from this runtime"),
+            // The clock failed: end the bounded work or report; do not retry at once.
+            Err(failure) => return Err(failure),
         }
     }
 }
```

Any notification after the token gives `Ok(SignalWait::Notified)`, including
one that `poll_routes` itself caused. While the clock fails, its receives
notify the transport's signal at most once for each monitored route whose
`DeadlineReport::missing_sample` they set, so this loop can go round once more
for each such route before it reaches `Err`, and keeps going while frames keep
arriving: see "Arrival samples report a failed clock" below.

Inside the SDK, the transport's deadline worker waits through the same checked
logic with the transport's guard. It does not retry a timed wait on a failed
read. A clock failure that its wait reports, or a failed or stepped-back read
with which a cycle plans its next wait, decides the next wait, even when work
is already due: if the failure carries a reading (a read earlier than one the
transport already holds), the worker waits until that reading plus a retry
interval of 10 ms; otherwise it waits without a deadline, until a notification
of the deadline service or a return of the platform's wait. The cycle after
that wait plans afresh. The 10 ms interval is a placeholder: whether a worker
must retry on a finite deadline while its clock fails, and how often, is not
decided yet. What remains is a recovery and liveness difference: a worker whose
clock read failed without a reading is not woken by the clock's recovery alone,
and one with a stepped-back reading notices recovery only at its retry. With a
clock that reads, the worker waits on its plan as before, except that it too
ends a wait at its own deadline. The MCU backend's dispatch, which runs the same
cycle, schedules no service time for a failed cycle without a reading and the
same retry time for one with a reading, and does not request another dispatch
for it. On that backend a failed cycle carries no reading in practice, because
its `try_now` reports a reading below the highest it has accepted as a failed
read. So a node whose cycle failed gets no service time and is next serviced
on a notification or a later dispatch, even when the read with which the
backend then re-arms its alarm succeeds: a recovery and liveness difference,
as for the worker. The POSIX worker's park loop reads the clock through the backend's
guard after every return of its wait; a parked worker serves no route, so the
reading decides nothing.

# RPC calls end when their deadline clock cannot be read

This concerns code that starts and polls RPC calls (`RpcClient::invoke`,
`RpcClient::invoke_in_place` and `Call::try_response`, from `up_rust::two_mode`
or `up-rust-core`'s `transport` module), and bindings that deliver responses
to them (`RuntimePort::deliver`, `deliver_frame`, `deliver_after_arrival` and
`deliver_frame_after_arrival`). The platform contract asks the SDK to end a
still-pending bounded operation as expired when a read of the clock it depends
on fails, to keep a result committed before, and not to refuse an operation
whose contract requires no clock reading. This step applies that to an RPC
call's deadline. No signature changes, and every outcome below is an existing
value. With a clock that reads, every outcome is the one it was before.

A call's deadline clock is the transport's monotonic clock, read through the
transport's guard. Before, each of the reads below called `now()`, which cannot
fail. On a failed read, or a reading earlier than one the transport's guard
already holds:

* Starting a call: `invoke` and `invoke_in_place` return
  `Err(CallError::NotSent(SendError::ClockUnavailable))`. No call slot is
  claimed, nothing is encoded or sent, and no counter of the client's routes
  changes. `SendError::ClockUnavailable` here means that the call's deadline
  clock could not be read; its own documentation and message still name the
  wall clock.
* Polling a call: `try_response`, on either form, still returns a response that
  was complete before the read. Otherwise a call still waiting for a response
  ends: `Err(CallError::TimedOut)`, then and on every later poll. A call whose
  response is being delivered when the read fails does not end: the poll
  returns `Ok(None)`, and the delivery completes it.
* A pass of the deadline service: the pass takes one reading for the client's
  response route, and every call of the client that is still waiting for a
  response depends on it. When that read fails, each of those calls ends in the
  pass, as when its deadline passes, and its next poll returns
  `Err(CallError::TimedOut)`. A pass counts each call it ends this way once,
  as it counts a call whose deadline passed, so such calls are included in
  the count that `TransportRuntime::service()` returns.
* A response: its delivery reads the call's deadline clock when it accepts the
  response. If that read fails, the response is refused with
  `ReceiveError::NoMatchingCall` and counted under the response route's
  `refused`, as an unmatched response is, and the one call it would have
  completed ends: that call's poll returns `Err(CallError::TimedOut)`. Other
  calls are not changed. On a good read nothing else changes: the reading is
  not compared with the call's deadline.

A call ended this way stays ended when the clock reads again: a later response
to it is refused with `ReceiveError::NoMatchingCall`. Nothing else that reads
no clock is refused for it; for example, a frame whose time-to-live is 0 is
still received while both clocks fail.

A caller that matches on the refusal to start a call can name the new case:

```diff
 use up_rust::two_mode::{CallError, SendError};

 match client.invoke(&request) {
     Ok(call) => pending.push(call),
     Err(CallError::SlotsExhausted) => retry_later(),
+    // The call's deadline clock could not be read: nothing was sent.
+    Err(CallError::NotSent(SendError::ClockUnavailable)) => report_clock(),
     Err(error) => return Err(error),
 }
```

`CallError::TimedOut` from a poll now also covers a call whose deadline clock
could not be read; a caller cannot tell the two apart from the error. A caller
that starts a new call on `TimedOut` gets `NotSent(SendError::ClockUnavailable)`
while the clock still fails, and should not retry that at once.

# Arrival samples report a failed clock

This concerns bindings that report arrivals through `RuntimePort` (from
`up_rust::two_mode`, or `up-rust-core`'s `transport` module): `arrival_now`,
`arrived`, `deliver` and `deliver_frame`. It also concerns code that receives
from a route whose deadline is monitored, and code that builds send roles on a
platform whose wall-clock read can fail. The platform contract makes a failed
clock read fail closed, so that no arrival time, deadline decision or
identifier seed comes from an unknown time, and makes a monotonic reading
earlier than one already held a failed read. This step applies that to arrival
samples, to the deadline check made when a route is received from, and to a
send route's message-ID seed. One method is added; no signature changes.

Added:

* `RuntimePort::try_arrival_now(&self) -> Result<Monotonic, ClockFailure>`:
  `arrival_now` as a read that reports failure. It reads the transport's
  monotonic clock through the transport's clock guard, the read the SDK uses
  for its own arrival samples, and returns `Err(ClockFailure::Read(_))` for a
  failed read and `Err(ClockFailure::SteppedBack { held, read })` for a reading
  earlier than one the guard holds. It is a bridge: the final step of this
  migration changes `arrival_now` itself to return
  `Result<Monotonic, ClockFailure>` and removes `try_arrival_now`. Until then
  `arrival_now` is unchanged and not deprecated: it still calls
  `Platform::now` and cannot report a failure.

A binding that samples arrivals with `arrival_now` can move to the bridge now,
and report a missing sample when the read fails, never a substitute time:

```diff
 use up_rust::two_mode::{InboundRoute, ReceiveError, RuntimePort};

 fn on_queue_ingress(port: &RuntimePort, route: InboundRoute) -> Result<(), ReceiveError> {
-    port.arrived(route, port.arrival_now())
+    match port.try_arrival_now() {
+        Ok(sampled) => port.arrived(route, sampled),
+        // No arrival time is known: record the arrival as a missing sample.
+        Err(_) => port.arrival_sample_missing(route),
+    }
 }
```

At the final step, `try_arrival_now` is removed: call `arrival_now`, which then
returns the same `Result`.

What changes:

* `RuntimePort::arrived(route, sampled)` checks the sample before it holds it.
  A sample no later than the latest reading obtained through the transport's
  clock guard is admitted. A later sample is compared with one fresh read of
  the clock through that guard, and admitted if it is not later than that
  reading. Otherwise the sample is not a reading of this clock: the arrival is
  recorded as a missing sample (the route's `DeadlineReport::missing_sample`
  is set) and no arrival time is recorded. A sample checked against a fresh
  read that fails or steps back is recorded as missing too. The guard's mark
  is never raised to a sample. `arrived` still returns `Ok(())` for a known
  route. This applies when every clock read succeeds as well: before, any
  sample was recorded. A binding that samples the transport's platform clock at
  the arrival boundary, as `arrived` asks, sees no change, since its sample is
  never later than a fresh read; one that passes times from another time base
  gets missing samples.
* `RuntimePort::deliver` and `deliver_frame` take a direct push arrival's sample
  through the transport's clock guard. When that read fails or steps back, the
  arrival is recorded as a missing sample instead of an arrival time. The frame
  itself is delivered or refused as it would be with a good read: the sample
  does not decide it.
* The deadline check made when a route is received from (a subscriber's or
  notification listener's `try_recv`, an RPC server's `try_recv` of a request,
  and a carrier's `TransportRuntime::receive`) reads the clock through the
  transport's guard. When that read fails or steps back, no check is made: no
  missed gap is counted on an unknown time, and the route's `missing_sample`
  is set. The receive returns what it took, as with a good read. Which
  receives notify the transport's signal is described below.
* Building a send route (a publisher's, a notifier's, an RPC client's request
  route or an RPC server's response route) reads the wall clock to start the
  route's message IDs. When that read fails, the build is refused with
  `StartupError::ClockUnavailable { operation, failure: None }`; before, the
  IDs started from 0. The read comes before the route's admission claims
  startup memory and before the binding prepares the route. For an RPC
  server, whose request route is prepared before its response routes, the
  refusal leaves the setup to discard (`SetupUsability::MustDiscard`).

A frame whose time-to-live is 0 is still delivered and received while both
clocks fail; only its arrival sample is missing.

While the monotonic clock fails, a receive from a route whose deadline is
monitored sets that route's `DeadlineReport::missing_sample` and, when it is
the receive that sets it, notifies the transport's signal (not the deadline
service), so that other waiters wake and can read it. A receive from a route
without a monitor, or from one whose `missing_sample` is already set, notifies
nothing; a pass of the deadline service whose read for a route fails follows
the same rule. `missing_sample` stays set, so each route notifies this way at
most once. A caller that takes a wait token, receives, then waits on the
transport sees the notification its own receive made, if it made one:
`TransportRuntime::wait_checked` returns `Ok(SignalWait::Notified)` rather
than `Err(failure)`, and `TransportRuntime::wait` returns
`SignalWait::Notified`. A loop like the one in "Waits recheck the time and can
report a failed clock" above, which takes a fresh token on each round,
therefore sees `Ok(SignalWait::Notified)` from its own receives at most once
for each monitored route whose `missing_sample` they set, and then reaches its
`Err` arm, unless other notifications keep coming: frames that keep arriving,
completions or freed capacity. It serves those as usual, so it is not promised
to reach `Err` while they come. The notification does not carry the failure;
on a monitored route it shows in `DeadlineReport::missing_sample`.

# The native platform value offers only the runtime face

This concerns code that uses the native platform value as an initialization
value: `up_rust_core::platform::NATIVE`, or any other `Native` value, on Linux,
macOS, QNX and the MCU backends. The platform contract requires that runtime
code hold a platform value that offers neither initialization-only service,
entropy nor prefault. While a public value implements `PlatformInit`, any code
that holds it can call both, so the native value no longer implements it.

Removed:

* `impl PlatformInit for Native` on Linux, macOS, QNX and the MCU. `NATIVE` keeps
  its name and type, and `Native` keeps `Platform` and its derives; neither
  offers `entropy`, `prefault`, `prepare_deadline_service` or `runtime` any
  longer. Passing either where a `&'static dyn PlatformInit` or a `PlatformInit`
  bound is expected no longer compiles.

A setup on the native platform is built with the `*_in` constructors, which take
no platform argument and exist on the native targets. They perform the same
initialization on the backend's own initialization value:

```diff
 use up_rust::two_mode::TransportSetup;
-use up_rust_core::platform::NATIVE;

-let lending = TransportSetup::lending_on(&memory, &NATIVE, lending_binding)?;
-let handoff = TransportSetup::handoff_on(&memory, &NATIVE, handoff_binding)?;
+let lending = TransportSetup::lending_in(&memory, lending_binding)?;
+let handoff = TransportSetup::handoff_in(&memory, handoff_binding)?;
```

The `try_` forms move the same way: `try_lending_on(&memory, &NATIVE, binding)`
becomes `try_lending_in(&memory, binding)`, and `try_handoff_on` becomes
`try_handoff_in`. Each `*_in` constructor refuses exactly as its `*_on`
counterpart did with `&NATIVE`, with the same `StartupError` or `SetupRefused`.
`*_on` itself is unchanged and still takes an integrator's own initialization
value, on every target.

Direct calls of `Native.entropy(..)` and `Native.prefault(..)` (on `NATIVE` or any
`Native` value) have no public replacement: entropy and prefault are setup's,
and the `*_in` constructors and the setup they return use them. Runtime code is
unaffected: `&NATIVE` still serves as a `&'static dyn Platform`.

A public custom or test initialization value is not forbidden: `TestClock`
(`test-util`) and the hook-only fault-injected backend still implement
`PlatformInit`, and so may an integrator's own platform. The runtime face handed
to runtime values must still offer neither service.

Nothing changes at run time. In this repository, the tests and the link-time
verification fixture that passed `&NATIVE` to `lending_on` or `handoff_on` use
the `*_in` constructors, and the native backends' entropy and prefault tests
moved into the core crate's own unit tests.

# A Publish message may carry a routing sink

This concerns code that validates, decodes or receives classic Publish messages
with `PublishValidator`, `UAttributesValidators::Publish`, `UMessage` protobuf or
CloudEvent decoding, and code that matches the text of the error that a Publish
sink produces.

The uProtocol attributes specification lets a uStreamer set the sink of a Publish
message to indicate to an underlying transport the authority of remote uEntities
that have subscribed to the topic. The sink then has a non-empty authority name
and the wildcard value in all its other fields.

Changed:

* `PublishValidator::validate_sink` accepts a Publish message without a sink, or
  with a sink for which the new `up_rust_core::frame::header::is_publish_routing_sink`
  returns `true`: a non-empty authority name that is not the wildcard `*`, and the
  wildcard value in the entity type, entity instance, major version and resource
  ID. Before, it refused every sink. A message with this sink passes `validate` and
  the decoding and construction paths that call it.
* Every other Publish sink is refused with the validation error text "The sink URI
  of a publish message must have a non-empty, non-wildcard authority name and
  wildcards in all other fields". It replaces "Attributes for a publish message
  must not contain a sink URI". Refused forms include an empty authority, the
  wildcard authority `*`, any concrete entity type, entity instance, major version
  or resource ID, and a concrete destination.
* `is_publish_routing_sink` is a new public function. It checks the form of a URI
  only: it does not authenticate who set the sink, authorize a route to that
  authority, check that an endpoint is available or guarantee delivery.
  `PublishValidator` does not check who set the sink either.

Native frame metadata and native headers accept the same sink; see "Native frames
may carry the Publish routing sink". `UMessageBuilder` offers no way to set a
Publish sink.

# Migrating from 0.9 to 0.10

Version 0.9 provides the classic message API (`UMessage`, `UMessageBuilder`,
`UTransport`), the Communication Layer traits with their default
implementations, and the generated core-service protobuf API. All of them remain
supported. The first sections below list the changes that affect existing 0.9
code. The final section summarizes opt-in capabilities that have no 0.9
predecessor; their guides hold the complete contracts.

## The heap-free core and `up_rust::prelude`

`UUri`, `UUID`, `UCode`, `UPriority`, `UMessageType`, `PayloadEncoding`, the native
frame header and the `Frame` and `PreparedTxStorage` contracts now live in the
`up-rust-core` crate, which `up-rust` re-exports at the same paths. That crate has no
heap, so the owned-string conveniences moved to extension traits. Add
`use up_rust::prelude::*;` wherever you call them.

The classic names and error types stay on those traits (`UUID::build()`,
`UUri::try_from_parts`, `uri.to_uri(..)`, `verify_no_wildcards`, `UCode::try_from_i32`,
`PayloadEncoding::from_id`), so existing `matches!` on `UUriError` still compile.

Rust's orphan rule removes some conversions. Replace them as follows. `to_string()` is
not the same as the old `String::from(&uri)`, because `Display` includes the `up:` scheme.

* `String::from(&uri)` becomes `uri.to_uri(false)`.
* `UUri::try_from(text)` with an owned `String` becomes `UUri::try_from(text.as_str())`.
* `uri == text` with an owned `String` becomes `uri == text.as_str()`.
* `String::from(&uuid)` becomes `uuid.to_hyphenated_string()`.
* `Vec::<u8>::from(&uuid)` becomes `uuid.to_byte_vec()`, and `UUID::try_from(bytes)`
  becomes `UUID::from_byte_vec(bytes)`.
* `ProtobufMappable` for `UUri` and `UUID` is replaced by extension methods with the
  same names, available through the prelude. They cannot be used through a
  `T: ProtobufMappable` bound, which would overlap the blanket implementation.

`UUri::from_str`, `UUri::try_from(&str)`, `ExactUUri::try_from` and `UUID::from_str` now
return the fixed-size `UUriRefusal` and `UuidRefusal` errors from `up-rust-core`. `?` still
converts them into `UUriError` and `UuidConversionError`.

## Feature and accessor names

Update direct feature selections in Cargo.toml and dependent-crate feature
forwarding. The old feature names are removed without aliases:

| Previous feature | Replacement | Capability |
| --- | --- | --- |
| `up-core-types` | `up-core-api` | Generated core-service protobuf APIs and conversions; implies `protobuf-support`. |
| `up-l2-api` | `communication-api` | Communication Layer traits, independently of the default role implementations. |

`util`, which provides `LocalTransport`, now also enables
`transport-implementer-api` (listener admission and bounded registrations). That
feature enables native descriptor support and therefore the `sha2` dependency;
message-only builds without `util` do not need it. The `simple_notify` example
additionally declares `protobuf-support`.

The hand-written public types use accessor names without `get_`. Generated
protobuf APIs retain their own generator-defined naming conventions.

| Previous accessor | Replacement |
| --- | --- |
| `UStatus::get_code` | `UStatus::code` |
| `UStatus::get_message` | `UStatus::message` |
| `UStatus::get_message_or_default` | `UStatus::message_or_default` |
| `UStatus::get_details` | `UStatus::details` |
| `UAny::get_type_url` | `UAny::type_url` |
| `UAny::get_value` | `UAny::value` |
| `UUID::get_time` | `UUID::time` |
| `UAttributesValidators::get_validator(message_type)` | `UAttributesValidators::validator_for(message_type)` |
| `UAttributesValidators::get_validator_for_attributes` | `UAttributesValidators::validator_for_attributes` |

The returned values and serialization are unchanged by these source-level renames.
For example:

```rust
# use up_rust::prelude::*;
use up_rust::{UAny, UCode, UStatus, UUID};

let detail = UAny::new("example.com/error".to_owned(), b"opaque".as_ref());
let status = UStatus::new(UCode::DataLoss, Some("invalid response"), Some(vec![detail]));
assert_eq!(status.code(), UCode::DataLoss);
assert_eq!(status.message(), Some("invalid response"));
assert_eq!(status.message_or_default("fallback"), "invalid response");
let detail = status.details().first().expect("one detail");
assert_eq!(detail.type_url(), "example.com/error");
assert_eq!(detail.value(), b"opaque");
let _creation_time_millis = UUID::build().time();
```

## URI text and entity identifiers

URI strings use four hexadecimal path segments, `/type/instance/version/resource`,
for example `up://vehicle/1234/ABCD/1/8001`. The 0.9 three-segment form with a
packed entity ID is rejected rather than reinterpreted, so migrate stored URI
strings and configuration values. Entity instances must be in `1..=0xFFFF`:
constructors reject a zero instance with `UUriPartsError::ZeroEntityInstance`, so
change packed default-instance IDs from `0x0000_TYPE` to `0x0001_TYPE`.
`try_from_parts` keeps its packed `u32` argument (type in the low 16 bits,
instance in the high 16 bits) and serializes to the four-segment form. The pinned
protobuf `UUri` carries separate `ue_type_id` and `ue_instance_id` fields, so its
wire schema differs from the 0.9 `ue_id` field.

Every build rejects IPvFuture authorities and authority arguments followed by a
path, query or fragment. `UUri::try_from_wire_parts` and its Copy `UUriPartsError`
reject received parts without allocating; `try_from_parts` retains its owned
validation errors. `UCode::from_i32` and `UUID::is_valid_u64_pair` are
allocation-free checks beside the error-returning `UCode::try_from_i32` and
`UUID::from_u64_pair`. With `zero-copy-transport`, `UUri` stores its authority
inline; other builds keep `String` storage. The [URI guide](src/guide/uris.md)
contains examples.

`ExactUUri` is available at the crate root for APIs requiring a URI with no
wildcard components. Convert an owned or borrowed `UUri` with `TryFrom` and handle
`UUriError::ValidationError` for wildcard input. Existing `UUri` filter APIs keep
their matching semantics; no implicit conversion narrows a wildcard filter.

## Extensible errors and UUID representation

`UUriError`, `UAttributesError`, `ServiceInvocationError` and `PubSubError` are
non-exhaustive. Downstream matches must retain a fallback arm for future variants
rather than assuming the current list is closed. Named variants keep their meaning.
Converting `ServiceInvocationError::RpcError` into `UStatus` returns the carried
status rather than a generic `UCode::Unknown` status.

`UUID::as_u64_pair` returns the most- and least-significant 64-bit words, the inverse
of `UUID::from_u64_pair`, without changing the UUID representation:

```rust
# use up_rust::prelude::*;
use up_rust::{UUriError, UUID};

fn classify(error: &UUriError) -> &'static str {
    match error {
        UUriError::SerializationError(_) => "syntax",
        UUriError::ValidationError(_) => "validation",
        _ => "other URI error",
    }
}
assert_eq!(classify(&UUriError::ValidationError("wildcard".into())), "validation");
let uuid = UUID::build();
let (most, least) = uuid.as_u64_pair();
assert_eq!(UUID::from_u64_pair(most, least).unwrap(), uuid);
```

## Payload identity and opaque carriage

`UPayloadFormat` is removed. Use the numeric `PayloadEncoding` identity without
equating structural validity with registry assignment or decoder support:

| Previous API | Replacement |
| --- | --- |
| `UPayloadFormat::{ProtobufWrappedInAny, Protobuf, Json, Someip, SomeipTlv, Raw, Text}` | `PayloadEncoding::{PROTOBUF_WRAPPED_IN_ANY, PROTOBUF, JSON, SOMEIP, SOMEIP_TLV, RAW, TEXT}` |
| `UPayloadFormat::Shm` | No constant: ID 8 is unassigned in the pinned registry. `PayloadEncoding::from_id(8)` still carries it opaquely. |
| `UPayloadFormat::Unspecified` for a present contract-defined payload | `PayloadEncoding::CONTRACT_DEFINED`, explicit ID 0; no payload uses `None` instead. |
| `UPayloadFormat::as_i32`, `UPayloadFormat::try_from_i32` | `PayloadEncoding::id`, `PayloadEncoding::from_id` |
| `UPayloadFormat::to_media_type`, `UPayloadFormat::from_media_type`, `UPayloadError` | `PayloadEncoding::media_type` and `PayloadEncoding::from_media_type`, which returns `UAttributesError` and rejects the ambiguous protobuf media type and unregistered media types rather than guessing |
| `UAttributes::payload_format`, `UMessage::payload_format` | `payload_encoding`, returning `Option<PayloadEncoding>` |
| `payload_format_unchecked` on a message | Prefer checked `payload_encoding`; `payload_encoding_unchecked` still requires presence. |
| `UAttributes::payload_format_unchecked` | Use `payload_encoding` and handle the optional identity explicitly. |
| `UPayload::new(bytes, format)`, `UPayload::payload_format` | `UPayload::new(bytes, encoding)`, `UPayload::payload_encoding` |
| `UMessageBuilder::build_with_payload(bytes, format)` | `build_with_payload(bytes, encoding)` |
| Generated protobuf field `payload_format` | Optional `payload_encoding_id`, field 12, with uint32 wire storage and a 16-bit accepted range |

ID 0 displays as `0 (contract-defined)` and requires an applicable contract; it
is not absence or an instruction to guess an encoding. `from_id` preserves every
structurally valid 16-bit value, including unknown, unassigned, reserved and
private identifiers. `from_registry_entry` checks the assignment range;
`private_use` checks the private range `0xF000..=0xFFFE`. Neither constructor
establishes an allocation or decoding agreement.

Builders reject origination of reserved IDs (`0xE000..=0xEFFF` and `0xFFFF`) with
`UMessageError::AttributesValidationError`. Received/forwarded reserved identities
remain valid opaque carriage. `with_declared_payload_encoding` is the explicit
carrier/decorator operation for existing payload bytes; it does not turn an
absent payload into a present one. Payload and identifier must both be present
or both absent. A zero-length present payload is still present; mismatched
presence produces `UMessageError::PayloadError`.

```rust
# use up_rust::prelude::*;
use up_rust::{PayloadEncoding, UAttributesError, UMessageBuilder, UMessageError, UUri};

let topic = UUri::try_from_parts("vehicle", 0x0001_1234, 1, 0x8001)?;
let present = UMessageBuilder::publish(topic.clone())
    .build_with_payload(Vec::new(), PayloadEncoding::CONTRACT_DEFINED)?;
assert_eq!(present.payload_encoding(), Some(PayloadEncoding::CONTRACT_DEFINED));
assert!(present.payload().unwrap().is_empty());
let reserved = PayloadEncoding::from_id(0xE000)?;
assert!(matches!(
    UMessageBuilder::publish(topic).build_with_payload("new payload", reserved),
    Err(UMessageError::AttributesValidationError(UAttributesError::ValidationError(_)))
));
let carried = present.with_declared_payload_encoding(reserved)?;
assert_eq!(carried.payload_encoding(), Some(reserved));
carried.validate()?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

CloudEvents output carries payload octets opaquely: binary data in Protobuf Event
Format, and `data_base64` rather than parsed `data` in JSON Event Format. `pformat`
preserves the identifier and the carriage media type is `application/octet-stream`.
JSON consumers must decode `data_base64` before parsing the application JSON, or
apply an explicit application-aware projection. Any present data property without
`pformat` is rejected regardless of its type. Consumers reject `text_data` and
`proto_data`, including empty values with otherwise valid metadata; producers use
opaque `binary_data` or structured JSON `data_base64` with an explicit `pformat`.
`CloudEventAttributeValue` and the nested `cloud_event` module (`Data` and
`cloud_event_attribute_value::Attr`) are exported beside `CloudEvent`, so
consumer signatures can name the event's attribute and data field types.

TTL zero means no expiration (`None`); positive `u32` millisecond values are
preserved without clamping, where 0.9 capped `with_ttl` at `i32::MAX`. The pinned
protobuf `ttl` field is a plain `uint32`, so zero and absence are the same
no-expiry value on the wire. Requests still require a positive TTL. Bindings with
a smaller carrier range must report unrepresentability.

## Message kinds and priorities

`UMessageType` and `UPriority` implement `Eq` and `Hash`; `UPriority` also
implements `Ord`, preserving its CS0-through-CS6 ordering. `wire_code()` and
`from_wire_code()` give the explicit encoded codes used by frame metadata and the
fixed ABI; never use Rust discriminants as wire codes. Absent priority is `None`,
encoded as zero, and reserved kind/priority codes are invalid. The existing
priority-code and CloudEvent type conversions remain available.

## Classic communication roles and transports

The Communication Layer traits and `SimplePublisher`, `SimpleNotifier`,
`InMemorySubscriber`, `InMemoryRpcClient` and `InMemoryRpcServer` remain supported.
Apart from the payload, accessor and error changes above, their signatures are
unchanged; the recipes are in the
[compatibility communication guide](src/guide/compatibility_communication.md).
Existing `UTransport` implementations keep working with them.

The application roles described below reach an existing binding through
`ClassicCarriage::new(transport)`. Sending roles need nothing more. Receive roles,
including RPC clients waiting for responses, also need `UTransport::attach_listener`
(with `owned-frame-transport`): return an `OwnedAttachment` whose synchronous
release removes exactly that registration, and leave no registration behind on
failure or cancellation. The default implementation refuses, so receive-role
setup fails explicitly instead of leaking a listener. Classic carriage never
carries native type tokens.

## Moving classic roles to the application roles

`SimplePublisher`, `InMemoryRpcClient` and the other classic roles above keep working.
To move a program to the domain-only handles of `communication::application`
(feature `typed-communication`), keep your binding and change the code that creates
and calls roles. `ClassicCarriage::new(transport)` adapts an existing `UTransport`,
so the roles can reach it without a new binding. The programs below are
`examples/simple_publish.rs` and `examples/simple_rpc.rs` next to
`examples/hello_publisher.rs` and `examples/hello_rpc.rs`.

### `SimplePublisher` to a stored publisher

```diff
+up_rust::declare_operations! {
+    event DOOR_STATUS: StringValue = 0xb4c1;
+}
+
 let uri_provider = Arc::new(StaticUriProvider::for_entity(
     "my-vehicle",
     UEntityId::first_instance(0xA34B),
     1,
 )?);
 let transport = Arc::new(LocalTransport::default());
-let publisher = SimplePublisher::new(transport, uri_provider);
-let payload = UPayload::try_from_protobuf(message)?;
-publisher
-    .publish(0xb4c1, CallOptions::for_publish(None, None, None), Some(payload))
-    .await?;
+let carriage = Arc::new(ClassicCarriage::new(transport));
+let local = Deployment::with_defaults(carriage, uri_provider)?.protobuf();
+let status = DOOR_STATUS.publisher(&local, PublishOptions::default())?;
+status.publish(&message).await?;
```

`LegacyPublisher<StringValue>` is the only type you store; the codec, route and carriage
are bound at setup. Sending needs nothing more from an existing binding.

### `InMemorySubscriber` to a subscription

```diff
-let subscriber = InMemorySubscriber::new(transport, uri_provider).await?;
-subscriber.subscribe(&topic, Arc::new(listener), None).await?;
+let service = Arc::new(RpcClientUSubscription::new(usubscription_rpc_client));
+let mut subscription = DOOR_STATUS
+    .subscription(&local, publisher_address, service, handler)
+    .await?;
+subscription.activate().await?;
```

The classic subscriber builds its own uSubscription client; the role takes
the service explicitly (`core::usubscription::RpcClientUSubscription` wraps an
`RpcClient`). `publisher_address` is the publisher's `LocalUriProvider`, not its
deployment. `activate` makes the remote change; retain the ticket through
`unsubscribe`, and read the [application guide](src/guide/applications.md) for
reconciling a failed activation.

### `InMemoryRpcClient` and `InMemoryRpcServer` to RPC roles

Client side:

```diff
+up_rust::declare_operations! {
+    rpc SAY_HELLO: StringValue => StringValue = 0x00a0;
+}
+
-let client = InMemoryRpcClient::new(transport, uri_provider.clone()).await?;
-let response = client
-    .invoke_method(
-        uri_provider.get_resource_uri(0x00a0),
-        CallOptions::for_rpc_request(1_000, None, None, None),
-        Some(UPayload::try_from_protobuf(request)?),
-    )
-    .await?;
-let reply = response.expect("a reply payload").extract_protobuf::<StringValue>()?;
+let carriage = Arc::new(ClassicCarriage::new(transport));
+let local = Deployment::with_defaults(carriage, uri_provider.clone())?.protobuf();
+let options = RpcOptions {
+    ttl: Duration::from_secs(1),
+    ..OperationOptions::default().rpc
+};
+let client = SAY_HELLO.client(&local, server_address, options).await?;
+let pending = client.invoke(&request).await?;
+let reply = pending.response().await?;
+let reply: &StringValue = reply.payload()?;
```

Server side, with a method-specific handler:

```diff
-#[async_trait::async_trait]
-impl RequestHandler for EchoOperation {
-    async fn handle_request(
-        &self,
-        _resource_id: u16,
-        _message_attributes: &UAttributes,
-        request_payload: Option<UPayload>,
-    ) -> Result<Option<UPayload>, ServiceInvocationError> {
-        let name = request_payload
-            .ok_or_else(|| ServiceInvocationError::InvalidArgument("no payload".to_string()))?
-            .extract_protobuf::<StringValue>()
-            .map_err(|_| ServiceInvocationError::InvalidArgument("not a StringValue".to_string()))?;
-        Ok(Some(UPayload::try_from_protobuf(text(format!("hello, {}", name.value)))?))
-    }
-}
-
-let rpc_server = InMemoryRpcServer::new(transport, uri_provider);
-rpc_server.register_endpoint(None, 0x00a0, echo_op.clone()).await?;
-// ... serve ...
-rpc_server.unregister_endpoint(None, 0x00a0, echo_op).await?;
+impl RequestHandler<StringValue> for Greeter {
+    type Reply = String;
+
+    async fn handle<D: Delivery<StringValue>>(&mut self, request: D) -> Result<String, UCode> {
+        let name = request.payload().map_err(|_| UCode::InvalidArgument)?;
+        Ok(format!("hello, {}", name.value))
+    }
+}
+
+let options = OperationOptions::default();
+let mut server = SAY_HELLO.server(&local, Greeter, text, options.server).await?;
+// ... serve ...
+server.stop().await?;
```

Here `text` builds a `StringValue` from the reply; the handler decides and the
writer builds, which is the same split the native roles use.

What actually changes besides the calls:

* **Options move to setup.** Per-call `CallOptions` become role options: `PublishOptions`
  on publishers and notifiers, `RpcOptions` (including the response deadline, `ttl`) on an
  RPC client. Call `set_token` on the client to change its credential.
* **Errors are typed per role.** `PubSubError` and `ServiceInvocationError` become
  `SerializedError` and `CallError`; `CallError` separates `TimedOut`, `Closed`,
  `Status(code)` and `Response(error)`, and the application guide says what to do with each.
* **A handler's error is a `UCode`.** Its message text does not reach the caller.
* **Lifecycle is explicit.** `stop` borrows the role and reports whether retrying can
  finish; retain the owner until it does, or use `role_set!` to own several roles.
* **Receive roles need scoped attachment.** Sending works on any `UTransport` through
  `ClassicCarriage`; receive roles, including RPC clients waiting for responses, also need
  `UTransport::attach_listener` (the local transport has it; other bindings may refuse).

## Changing codec, envelope, transport or representation

Each diff below shows the exact source change. Unless noted, stored handles, operations
and handlers stay the same, and what changes is setup that a schema or deployment
owner performs once. Keep both peers in step: a schema mapping does not prove the
peer agrees.

### Protobuf to JSON

For an application with its own domain types and both mappings declared, the
deployment owner selects another profile on every peer:

```diff
 // Schema owner, once per domain type (examples/support/user_first_door.rs).
 up_rust::schema_mapping!(Encoding, DoorState {
     Encoding::Protobuf => (schema::DoorProtobuf, schema::DoorProtobuf),
+    Encoding::Json => (schema::DoorJson, schema::DoorJson),
 });

 // Deployment owner, on every peer.
-let door = door::deployment(transport, door::Encoding::Protobuf)?;
+let door = door::deployment(transport, door::Encoding::Json)?;
```

A generated protobuf type used directly has no JSON form, so it first needs a domain
type and codec declaration:

```diff
-use protobuf::well_known_types::wrappers::StringValue;
+#[derive(serde::Serialize, serde::Deserialize)]
+#[serde(deny_unknown_fields)]
+struct DoorStatus {
+    text: String,
+}
+up_rust::json_codec!(struct StatusJson = ("example.status.json-v1", 0xF101) for DoorStatus);
+up_rust::schema_mapping!(struct Schema { DoorStatus => StatusJson });

 up_rust::declare_operations! {
-    event DOOR_STATUS: StringValue = 0x8001;
+    event DOOR_STATUS: DoorStatus = 0x8001;
 }

-let local = Deployment::with_defaults(transport, Arc::new(address))?.protobuf();
+let local = Deployment::with_defaults(transport, Arc::new(address))?.bind(Schema);
```

The family literal and compact ID are the deployment's private declaration: every peer
must declare exactly the same pair, and a selected envelope (next section) also needs a
full-wire declaration naming the new family. The SDK has no serde dependency; the macro
calls `serde_json` in your crate.

### Envelope

The envelope belongs to the carriage. Application setup does not change; the deployment
owner replaces the wire declarations it agrees with its peer:

```diff
 // Deployment owner, on each peer; peer declarations are provisioned separately.
-let context = OwnedWireContext::agree::<UFrameFieldsMetadataCodec>(local_wire, &peer_wire)?;
+let context = OwnedWireContext::agree::<UFrameFieldsMetadataCodec>(new_local_wire, &new_peer_wire)?;
 let carriage = Arc::new(OwnedWireTransport::new(core, UFrameFieldsMetadataCodec, context)?);
 let local = Deployment::with_defaults(carriage, address)?.bind(schema);
```

`OwnedWireDeclaration` names the full wire, the actual payload family, the metadata layout
and a format version; `OwnedWireContext::agree` checks the two declarations, and
`up-native-profile verify-owned-context` validates independently provisioned declaration
files. The declaration must name the mapping's payload family, so a codec change that
alters the family also needs a new declaration. Both whole-frame envelopes have been
exercised with both codecs on in-process fixtures only (`tests/user_first_application.rs`);
no external binding has run this path.

### Transport

Replace the carriage object; the rest of setup and the application stay the same:

```diff
-let transport: Arc<dyn UOwnedTransport> = Arc::new(InMemoryOwnedTransport::default());
+let transport: Arc<dyn UOwnedTransport> = connect_my_binding(config).await?;
 let local = Deployment::with_defaults(transport, Arc::new(address))?.bind(schema);
```

Keeping a binding built on the classic API is the same line with
`Arc::new(ClassicCarriage::new(existing_utransport))`. What changes around this line is
the binding's own configuration (discovery, peers, QoS) and what the binding refuses at
setup: a receive role needs the binding's scoped listener attachment, a payload encoding
it cannot carry is refused through `admit_payload_contract` or, for one-way roles,
`admit_carriage_payload_contract`, and a binding whose middleware owns RPC correlation
answers `UOwnedTransportImpl::owned_rpc`. Bindings are not interchangeable beyond what
their documentation states; SOME/IP is not yet admitted as a supported binding and other
bindings have not been rebuilt against this API.

### Native instead of serialized

This is the one change that is not a setup swap: the stored handle types, setup, sends,
server reply construction and error types all change, and only declarations, handlers and
the response wait stay the same. Native code also has to choose stable representations.
The native path has only been exercised on `FixtureCore` over the heap-backed `PoolCore`;
no real middleware has run it.

```diff
 up_rust::role_set! {
-    pub(crate) mod roles {
-        state: LegacyPublisher<DoorState>,
-        changed: Notifier<DoorState>,
-        subscription: Subscription,
-        set: RpcClient<SetDoor, DoorState>,
-        notifications: Receiver,
-        server: RpcServer,
+    pub(crate) mod roles<C: NativeLoanCore> {
+        state: native::Publisher<C, DoorState>,
+        changed: native::Notifier<C, DoorState>,
+        subscription: native::Subscription<C>,
+        set: native::RpcClient<C, SetDoor, DoorState>,
+        notifications: native::Receiver<C>,
+        server: native::RpcServer<C, DoorState>,
     }
 }

-let local = Deployment::with_defaults(transport, address)?.bind(encoding);
-slots.state.store(STATE.publisher(&local, options.publish)?);
-slots.set.acquire(SET.client(&local, device, options.rpc)).await?;
+let local = native::Deployment::with_defaults(core, agreement, address)?;
+slots.state.store(STATE.native_publisher(&local, options.publish)?);
+slots.set.acquire(SET.native_client(&local, device, options.rpc)).await?;

-state.publish(&DoorState { open: false }).await?;
-let pending = set.invoke(&SetDoor { open: true }).await?;
+state.publish_in_place(|loan| loan.into_initializer().open(false).finish())?;
+let pending = set.invoke_in_place(|loan| loan.into_initializer().open(true).finish())?;
 let response = pending.response().await?;

-SET.server(&local, DoorController, |open| DoorState { open }, options.server)
+SET.native_server(&local, DoorController, |open, loan| loan.into_initializer().open(open).finish(), options.server)
```

| Part | Serialized | Native |
| --- | --- | --- |
| Declarations (`declare_operations!`) | Same | Same |
| Handlers (`Handler`, `RequestHandler`) | Same | Same |
| Response wait | `pending.response().await` | Same |
| Stored handle types | `LegacyPublisher<P>` | `native::Publisher<C, P>`, or concrete aliases from `native_roles!` |
| Deployment | `Deployment::with_defaults(transport, address)` | `native::Deployment::with_defaults(core, agreement, address)`, with a real `NativeProfileAgreement` |
| Factories | `publisher`, `client`, `server`, and so on | `native_publisher`, `native_client`, `native_server`, and so on |
| Send | `publish(&value).await`, a borrowed value | `publish_in_place(initializer)`, synchronous, in middleware storage |
| Payload types | Any type with a codec, including `String` and `Vec` | Stable representations only: `repr(C)` plus the `StablePayload` and `StablePayloadInit` derives |
| Errors | `SerializedError`, `CallError` | `SetupError`, `SendError`, `NativeCallError`, `TokenError`, `AdmissionError` |
| Cleanup primitives | `SerializedCleanup` | `native::NativeCleanup`, or `role_set!` |

`native::Deployment::with_defaults` takes the binding's core and its `NativeProfileAgreement`;
a binding constructs that core. No native binding is built against this source, so
treat native setup as a design that has only run on fixtures.

## Renamed and removed during 0.10 development

These replace names introduced and removed during 0.10 development; 0.9 did not have them.

| Before | After |
| --- | --- |
| `up_rust::CallError` (native) | `up_rust::NativeCallError` |
| `up_rust::RequestHandler` (native engine) | `up_rust::NativeRequestHandler` |
| `application::Call` | `application::PendingCall` |
| `application::native::Call` | `application::native::Invoke` (`close` moved to `native::ClientClose`) |
| `application::native_binding::*` | `application::native::*` |
| `schema_bindings!`, `native_schema_bindings!` | `declare_operations!` plus role factories on `Event`/`Notification`/`Rpc` |
| Hand-written `Option` slots, `started` flag, `acquire()` per await, `SerializedCleanup` | `role_set!` |
| `communication::typed::...` | `communication::advanced::typed::...` (old path retained, undocumented) |
| Packed IDs such as `0x1234` | `UEntityId::first_instance(0x1234)` or `UEntityId::new(type, instance)` |
| `NativeCleanup::close::<Req, Resp, _, _, _, _>` | `NativeCleanup::close(...)` (no turbofish) |

`role_set!` field names are public field names of the generated `Roles` and `Slots`;
`cleanup` is reserved.

## New opt-in capabilities

These capabilities have no 0.9 predecessor. Frame APIs, metadata codecs, the
fixed ABI and native profile formats are provisional: they carry explicit
versions, require peer agreement and fail closed on a mismatch.

**Application roles (`typed-communication`).** Start with `examples/hello_publisher.rs`
and `examples/hello_rpc.rs`. Ordinary applications use
`communication::application`. A schema package declares each event, notification
and RPC method once (`declare_operations!`, `Event`, `Notification`, `Rpc`)
together with its payload mappings (`MappingProfile`, for example through
`schema_mapping!`). Setup binds them to a `Deployment` that owns the carriage,
local address and bounded limits (`Deployment::with_defaults` or
`Deployment::configured`). Applications store domain-only handles:
`LegacyPublisher<P>`, `Notifier<P>`, `Subscription`, `Receiver`, `RpcClient<Req, Resp>`
and `RpcServer`, usually through one `role_set!` that owns partial setup and cleanup.
Any subset of roles can be deployed without an opposite peer;
`examples/user_first_door.rs` is the advanced lifecycle example. RPC clients
reserve bounded correlation before sending. A subscription ticket prepares local
state before remote side effects; retain it through activation, reconciliation
and unsubscribe. Stop failures report whether a retry can complete through
`completion()` on `SerializedStopError`, `ReceiverStopError` and
`RpcServerStopError`, built on `RegistrationStopError::is_terminal`.
`communication::advanced::typed::Endpoint` with `Serialized<T, K>` or `Native<C>` exposes the
underlying static engines for advanced and reusable code; see the
[typed guide](src/guide/typed.md) and `examples/typed_door.rs`.

**Native loans (`up-l2-zero-copy`).** Native application roles require an explicit
`NativeLoanCore` implementation for a configured middleware binding; generic
prepared pools do not satisfy it. Sends initialize the payload synchronously in
the binding's loan (`publish_in_place`, `notify_in_place`, and `invoke_in_place`
followed by `.response().await`); no TX loan crosses an await. Receive handlers
share the serialized `Delivery` contract, with checked `payload()` and borrowed
`context()` over retained RX storage. A deployment binding selects one core once,
for example with `native_roles!`. The SDK's own native tests use the in-process
`PoolCore`; they exercise SDK ownership mechanics, not physical middleware.

**Owned frames and transport implementation (`owned-frame-transport`,
`transport-implementer-api`, or the umbrella `transport-implementer`).** `UOwnedFrame` carries validated metadata and owned
payload storage; unchecked frames carry `Unvalidated` and must pass `validate`
before they can be sent. Bindings implement `UOwnedTransportImpl` (applications
call `UOwnedTransport`), admit payload contracts at setup and provide scoped
receive through an `OwnedAttachment`. The
[implementing a transport guide](src/guide/transports.md) says which trait to implement. New implementations can instead implement
`serialized_dispatch::StaticOwnedTransport` (semantic frames) or
`StaticOwnedCore` (encoded frames) with plain `async fn` methods and no
`#[async_trait]`, wrapped in `InlineOwnedTransport` or `InlineOwnedCore`: the SDK
then stores each send future inline instead of boxing it. Setup and receive
futures remain boxed at the object-safe boundary, and existing `#[async_trait]`
implementations keep their boxed send. A binding whose middleware owns RPC
correlation, such as SOME/IP sessions, returns it from
`UOwnedTransportImpl::owned_rpc`; serialized RPC roles then use that authority
exclusively. `ListenerAdmission` separates
callback admission from bounded native quiescence, and `RegistrationInbox` with
`Registration` provides bounded receive queues with one generic worker. See the
[UTransport guide](src/guide/utransport.md) and the
[registration guide](src/guide/registrations.md).
`InMemoryOwnedTransport` is public only with `test-util`.

**Frame metadata, codecs and selected wires (`wire-implementer-api`,
`selected-wire-*`).** `UFrameMetadata` validates semantic metadata independently
of any envelope; carriers implement `UFrameView::has_payload` explicitly, because
an empty byte slice does not mean absence. `PayloadCodec`, `PayloadLayout` and
`ReadDecodePayload` separate encoding identity, byte layout and bounded decoding,
and `UWireError` distinguishes missing, unsupported, malformed, short-output and
schema-mismatch failures. `frame::metadata::try_project_umessage_to_frame_metadata`
and `try_project_frame_to_umessage`, plus `UAttributes::try_project_to_frame_metadata`
and `UFrameMetadata::try_project_to_attributes`, convert between frames and classic
messages; they reject fractional or overflowing TTLs and native-token-bearing
frames rather than truncate values or drop identity. Wire contracts use crate-root
imports. `UWireTransport` composes an encoded core with a selected `UWire` marker
and `UWireMetadataCodec`; `OwnedWireTransport` admits an independently provisioned
`OwnedWireContext`. See the [frame metadata guide](src/guide/frame_metadata.md)
and the [wire guide](src/guide/wires.md).

**Native identity and stable payloads (`native-identity`, `zero-copy-transport`,
`native-inventory`).** `NativeRepresentation`, `NativeTypeToken` and
`NativeProfileAgreement` bind target, layout and field semantics to a deployment.
`NativeProfile::new(domain, generation, encoding, representations)` agrees one
native encoding for a set of complete representations; independent 32-bit tokens
distinguish them and allocate no payload IDs. Frame metadata carries
`Option<NativeTypeToken>` in every build. `zero-copy-transport` provides the
`StablePayload` and `StablePayloadInit` derives (`repr(C)` or `repr(transparent)`,
explicit padding, no drop glue; `revision` for descriptor revisions and
`crate = "path"` when the SDK dependency is renamed), checked borrowing,
`TokenBuffer`, `RxAdmission`/`RxLease`, prepared routes, prepared RPC
(`PreparedRpcClient`, `PreparedRpcServer`) and opaque forwarding
(`HeaderAdmission`, `OpaqueRoute`). Manual unsafe stable-payload implementations
must exclude interior mutability. `StableContainerWire` adapters require
`UWireTransport::with_native_agreement` or `into_stable_container_transport`. The
`up-native-profile` tool generates and verifies deployment artifacts; the
[native identity guide](src/guide/native_identity.md) covers descriptors,
generations and agreement.
