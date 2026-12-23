import UPProtocol.Spec.Transport.Routes

/-!
# Per-receiver publication, callbacks and teardown

## Main definitions

`Port`, `plan`, `publish`, `Port.barrier`, `control`, `teardown`, `takeNext`, `drop`, `cleanup`,
`methodSupported`, `takeNextChecked`, `controlChecked`.

## Main theorems

See `UPProtocol.Thm.Transport.Custody` for proofs of the following results.
`library_lookup_first`, `in_sink_refused`, `closed_receive`, `outside_close_waits`,
`closed_outside_close_waits`, `self_close_never_waits`.

## up-spec References

* `up-l1/utransport-owned/receive-and-teardown.adoc`
  * `req~utransport-owned-pull-least-recent~1`
  * `req~utransport-owned-teardown-waits-running~2`
  * `req~utransport-owned-teardown-from-sink~2`
  * `req~utransport-owned-teardown-repeat-noop~2`
  * `req~utransport-owned-push-activate-repeat-refused~1`
  * `req~utransport-owned-unknown-route-activate-not-found~1`
  * `req~utransport-owned-unknown-route-detach-not-found~1`
  * `req~utransport-owned-pull-activate-refused~1`
  * `req~utransport-owned-pull-detach-refused~1`
* `up-l1/utransport-zerocopy/overview-slots-and-send.adoc`
  * `req~utransport-zerocopy-send-multi-receiver-overflow~1`
* `up-l1/utransport-zerocopy/receive-and-teardown.adoc`
  * `req~utransport-zerocopy-teardown-waits-running~3`
  * `req~utransport-zerocopy-teardown-repeat-noop~3`
-/

namespace UPProtocol.Transport

/-- Middleware faults occur before handoff or after a real exposure. -/
inductive Signal where
  /-- No fault. -/
  | normal
  /-- Unavailable before exposure. -/
  | linkDown
  /-- Queue data loss. -/
  | overrun
  /-- Transfer acknowledgement lost. -/
  | ackLost
  deriving DecidableEq

/-- Preserve specific failure causes. -/
def Signal.code : Signal → UCode
  | .normal => .ok
  | .linkDown => .unavailable
  | .overrun => .dataLoss
  | .ackLost => .unknown

/-- A key identifies one tenure, shared by a publication's distinct receiver tickets. -/
structure Key where
  /-- Route that issued the handle. -/
  route : Nat
  /-- Backing region or private arena index. -/
  index : Nat
  /-- Tenure of this index. -/
  generation : Nat
  deriving DecidableEq

/-- An individual receiver's capability. -/
structure Ticket where
  /-- Publication being delivered. -/
  key : Key
  /-- One stable target identity. -/
  receiver : Nat
  deriving DecidableEq

/-- Keep callback identity and its frame even after self-detach. -/
structure Callback where
  /-- Identity retained through self-detach. -/
  sink : Nat
  /-- Frame held by this invocation. -/
  ticket : Ticket
  deriving DecidableEq

/-- The same FIFO and callback discipline governs copies and shared leases. -/
structure Port where
  /-- Terminal admission cutoff. -/
  closed : Bool := false
  /-- Attachment still permitted. -/
  startup : Bool := true
  /-- Attached sink identity. -/
  sink : Option Nat := none
  /-- Activation completed. -/
  active : Bool := false
  /-- Current callback including retained sink state. -/
  running : Option Callback := none
  /-- Undelivered FIFO tickets. -/
  queued : List Ticket := []
  /-- Tickets with read access. -/
  held : List Ticket := []
  /-- Returned tickets waiting for cleanup. -/
  pending : List Ticket := []
  deriving DecidableEq

/-- Occupancy counts only undelivered entries of this receiver. -/
def Port.queue (s : Port) (receiver : Nat) : List Ticket :=
  s.queued.filter (·.receiver == receiver)

/-- Commit set computed from one capacity snapshot, before any exposure. -/
def plan (r : Route) (s : Port) : List Nat :=
  let room := r.receivers.filter fun i => (s.queue i).length < r.depth
  match r.policy with
  | .evict => r.receivers
  | .refuse => room
  | .wait | .atomic => if room.length == r.receivers.length then room else []

/-- Oldest queued tickets evicted by `enqueue` for full target queues under `.evict`. -/
def droppedOnEnqueue (r : Route) (s : Port) (targets : List Nat) : List Ticket :=
  targets.filterMap fun i =>
    if r.policy == .evict && (s.queue i).length ≥ r.depth then (s.queue i).head? else none

/-- Each full queue evicts only its own oldest ticket under evict-oldest. -/
def enqueue (r : Route) (s : Port) (k : Key) (targets : List Nat) : Port :=
  let dropped := droppedOnEnqueue r s targets
  let keep := s.queued.filter (!dropped.contains ·)
  { s with queued := keep ++ targets.map (⟨k, ·⟩) }

/-- The status and the actually exposed receiver identities travel together. -/
structure Publication where
  /-- Transfer or refusal result. -/
  code : UCode
  /-- Queue state after the attempt. -/
  port : Port
  /-- Recipients actually committed. -/
  exposed : List Nat := []
  deriving DecidableEq

/-- Failure before exposure creates no tickets. Loss of acknowledgement preserves the commit. -/
def publish (r : Route) (s : Port) (k : Key) (event : Signal) : Publication :=
  let targets := plan r s
  if s.closed || k.route != r.number then ⟨.notFound,s,[]⟩
  else if event == .linkDown || event == .overrun then ⟨event.code,s,[]⟩
  else if targets.isEmpty && !r.receivers.isEmpty then ⟨.resourceExhausted,s,[]⟩
  else ⟨event.code, enqueue r s k targets, targets⟩

/-- Distinguish a direct binding call from a call resolved by the Library. -/
inductive Boundary where
  /-- Application-facing Library. -/
  | library
  /-- Direct binding operation. -/
  | binding
  deriving DecidableEq

/-- Supported control operations. -/
inductive Control where
  /-- Install the named sink during initialization. -/
  | attach (sink : Nat)
  /-- Start delivery. -/
  | activate
  /-- Cancel unhanded work and remove sink. -/
  | detach
  /-- End route admission. -/
  | close
  deriving DecidableEq

/-- Unknown-route control result: `close` returns `Ok`; unsupported direct-binding sink
operations when push is unavailable return `Unimplemented`; Library calls and supported push
bindings return `NotFound`. -/
def unknown (b : Boundary) (push : Bool) (cmd : Control) : UCode :=
  if cmd == .close then .ok
  else if b == .library || push then .notFound else .unimplemented

/-- Closing removes admission and only unhanded tickets. -/
def Port.close (s : Port) : Port :=
  { s with closed := true, sink := none, active := false, queued := [] }

/-- An outside call meets the route's callback barrier while a callback other than the caller
is still running, including after an earlier in-sink self-close. -/
def Port.barrier (s : Port) (caller : Option Callback) : Bool :=
  s.running.isSome && s.running != caller

/-- None denotes waiting for another invocation, never a completed refusal. The outside callback
barrier is checked BEFORE the closed-route no-op: an outside repeat close of an already closed
route still waits while a callback dispatched for that route is running
(`req~utransport-owned-teardown-repeat-noop~2`, `req~utransport-zerocopy-teardown-repeat-noop~3`),
whereas a close from within that callback never waits for itself
(`req~utransport-owned-teardown-from-sink~2`). -/
def control (h : Handle) (s : Port) (b : Boundary) (cmd : Control)
    (caller : Option Callback := none) : Option UCode × Port :=
  let push := h.capability.methods.any (· != .pull)
  let wait := s.barrier caller
  if cmd == .close && wait then (none, s)
  else if s.closed then (some (unknown b push cmd), s)
  else match cmd with
    | .close => if wait then (none,s) else (some .ok, s.close)
    | .attach id =>
      if !push then (some .unimplemented,s)
      else if h.route.delivery == .pull then (some .failedPrecondition,s)
      else if s.sink.isSome then (some .alreadyExists,s)
      else if !s.startup then (some .failedPrecondition,s)
      else (some .ok, { s with sink := some id })
    | .activate =>
      if !push || h.route.delivery == .pull || s.sink.isNone || s.active then
        (some .failedPrecondition,s)
      else (some .ok, { s with active := true, startup := false })
    | .detach =>
      if h.route.delivery == .pull || s.sink.isNone then (some .failedPrecondition,s)
      else if wait then (none,s)
      else (some .ok, { s with sink := none, active := false, queued := [] })

/-- Before transport teardown, check the caller and quiescence of every route. -/
def teardown (ports : List Port) (caller : Option Callback) : Option UCode × List Port :=
  if caller.isSome then (some .failedPrecondition,ports)
  else if ports.any (·.running.isSome) then (none,ports)
  else (some .ok, ports.map Port.close)

/-- Push and pull both take only the oldest entry for this receiver. -/
def takeNext (h : Handle) (s : Port) (receiver : Nat) (push : Bool)
    (event := Signal.normal) (b := Boundary.library) : Except UCode (Option Ticket × Port) :=
  let supported := push || h.capability.methods.contains .pull
  if b == .binding && !supported then .error .unimplemented
  else if s.closed then .error .notFound
  else if !h.route.receivers.contains receiver then .error .invalidArgument
  else if !supported then .error .unimplemented
  else if push == (h.route.delivery == .pull) then .error .failedPrecondition
  else if push && (!s.active || s.running.isSome || s.sink.isNone) then .error .failedPrecondition
  else if event != .normal then .error event.code
  else
    match (s.queue receiver).head? with
    | none => .ok (none,s)
    | some t =>
      let call := if push then s.sink.map (⟨·, t⟩) else none
      .ok (some t, { s with queued := s.queued.erase t, held := t :: s.held, running := call })

/-- Borrowed frames end with the callback. Retained frames await explicit drop. -/
def finishCall (h : Handle) (s : Port) : Port :=
  match s.running with
  | none => s
  | some c =>
    if h.route.delivery == .borrowed then
      { s with running := none, held := s.held.erase c.ticket, pending := c.ticket :: s.pending }
    else { s with running := none }

/-- A deferred return loses read authority immediately and remains charged. -/
def drop (h : Handle) (s : Port) (t : Ticket) : Option Port :=
  if !s.held.contains t || (h.route.delivery == .borrowed &&
      s.running.any (·.ticket == t)) then none
  else some { s with held := s.held.erase t, pending := t :: s.pending }

/-- Only a pending return can complete, once. -/
def cleanup (s : Port) (t : Ticket) : Option Port :=
  if s.pending.contains t then some { s with pending := s.pending.erase t } else none

/-- All outstanding charges, including deferred middleware work. -/
def Port.tickets (s : Port) : List Ticket := s.queued ++ s.held ++ s.pending

/-- Exact support of the requested delivery mode: push needs a non-pull method and pull needs
`.pull`. Support is never computed as `push || pullSupported`. -/
def methodSupported (h : Handle) (push : Bool) : Bool :=
  if push then h.capability.methods.any (· != .pull) else h.capability.methods.contains .pull

/-- Checked take over the held `takeNext`. When the binding implements the requested mode this
is `takeNext` itself. Otherwise no state changes and the result is what `takeNext` gives an
unsupported mode: `Unimplemented` first at the binding boundary, and at the Library boundary
after route lookup (`NotFound`) and receiver validation (`InvalidArgument`). A push take on a
pull-only binding therefore never starts a callback. -/
def takeNextChecked (h : Handle) (s : Port) (receiver : Nat) (push : Bool)
    (event := Signal.normal) (b := Boundary.library) : Except UCode (Option Ticket × Port) :=
  if methodSupported h push then takeNext h s receiver push event b
  else if b == .binding then .error .unimplemented
  else if s.closed then .error .notFound
  else if !h.route.receivers.contains receiver then .error .invalidArgument
  else .error .unimplemented

/-- Checked control over the held `control`. On a known route, `activate` and `detachSink` on a
route served by pull keep their mandatory `FailedPrecondition`; on a route that is not served by
pull, a binding without a push method answers `Unimplemented` with no state change, as
`attachSink` does. Every other case, including a closed route, is the held `control`. -/
def controlChecked (h : Handle) (s : Port) (b : Boundary) (cmd : Control)
    (caller : Option Callback := none) : Option UCode × Port :=
  if s.closed || !(cmd == .activate || cmd == .detach) then control h s b cmd caller
  else if h.route.delivery == .pull then (some .failedPrecondition, s)
  else if !methodSupported h true then (some .unimplemented, s)
  else control h s b cmd caller

end UPProtocol.Transport
