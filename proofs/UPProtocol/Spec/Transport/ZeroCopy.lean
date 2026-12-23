import UPProtocol.Spec.Transport.Delivery

/-!
# Zero-Copy slots, generations and receiver tickets

## Main definitions

`Pool`, `grant`, `edit`, `submit`, `readHeld`, `encode`, `advance`, `drain`.

## Main theorems

See `UPProtocol.Thm.Transport.ZeroCopy` for proofs of the following results.
`ticket_pins`, `history_consistent`, `never_publish`, `cooperative_schedule`,
`set_length_over_capacity_refused`, `set_length_after_consume_refused`,
`clear_after_consume_preserved`, `close_waits_outside`.

## up-spec References

* `up-l1/utransport-zerocopy/overview-slots-and-send.adoc`
  * `req~utransport-zerocopy-loan-at-least-requested~1`
  * `req~utransport-zerocopy-loan-set-length-refusal-no-change~1`
  * `req~utransport-zerocopy-loan-set-length-over-capacity-refused~1`
  * `req~utransport-zerocopy-loan-set-length-after-consume-refused~1`
  * `req~utransport-zerocopy-loan-clear-after-consume-preserved~1`
* `up-l1/utransport-zerocopy/receive-and-teardown.adoc`
  * `req~utransport-zerocopy-teardown-held-loan-send-not-found~1`
  * `req~utransport-zerocopy-teardown-waits-running~3`
  * `req~utransport-zerocopy-teardown-repeat-noop~3`
* `up-l1/bindings/zerocopy.adoc`
  * `req~binding-zerocopy-fixed-slot-present-length~1`
  * `def~p1-deferred-return~1`
  * `req~binding-lending-loan-surrendered-zeroed~1`
* `up-l1/utransport-zerocopy/wire-formats-and-library-duties.adoc`
  * `req~sdk-lending-wire-encodes-in-loan~1`
  * `req~sdk-lending-loan-requested-size~2`
  * `req~sdk-lending-encoder-region-bound~1`
-/

namespace UPProtocol.Transport.ZeroCopy

/-- Relative logical offset within the arena of one prepared route. Logical offsets start one
stride in, so that no slot has logical offset zero. They are not zero-based byte offsets. -/
def offset (r : Route) (i : Nat) : Nat := (i + 1) * r.stride

/-- Logical-to-physical translation: subtract the leading stride and add the backing
base. Byte `byte` of slot `i` lives at `base + i * stride + byte` in the admitted backing. -/
def physicalByte (base : Nat) (r : Route) (i byte : Nat) : Nat :=
  base + (offset r i - r.stride) + byte

/-- Logical addresses include an arena identity. Embeddings must allocate distinct arenas. -/
def address (r : Route) (i : Nat) : Nat × Nat := (r.number,offset r i)

/-- The identity of any byte in a slot, also used by readers of a shared frame. -/
def location (r : Route) (i byte : Nat) : Nat × Nat := (r.number,offset r i + byte)

/-- A writer owns a fixed start and a possibly shortenable suffix. -/
structure Slot where
  /-- Original requested byte count. -/
  requested : Nat
  /-- Current writable bytes. -/
  extent : Nat
  /-- Recorded logical length, absent until set. -/
  length : Option Nat := none
  /-- Attributes, bytes and writer evidence. -/
  sample : Sample
  /-- Binding-owned suffix, always initialized to zero in this realization. -/
  surrendered : Bytes := []
  /-- Whether the single permitted in-place native field write has already occurred in this
  writer tenure (`req~wire-native-in-place~1`). Reset only on a fresh grant. -/
  nativeWritten : Bool := false
  deriving DecidableEq

/-- A setter changes logical presence only. An error returns the original slot verbatim. A length
beyond the writable region is refused with InvalidArgument
(`req~utransport-zerocopy-loan-set-length-over-capacity-refused~1`); an in-range update or a
clear (`none`) after the earliest consuming operation is refused with FailedPrecondition
(`req~utransport-zerocopy-loan-set-length-after-consume-refused~1`), so the frozen logical payload
state is preserved (`req~utransport-zerocopy-loan-clear-after-consume-preserved~1`). -/
def record (w : Slot) (n : Option Nat) : UCode × Slot :=
  if n.getD 0 > w.extent then (.invalidArgument,w)
  else if !w.sample.consumed.isEmpty then (.failedPrecondition,w)
  else (.ok,{ w with length := n })

/-- Shortening transfers the tail to binding custody and invalidates its old evidence. -/
def shorten (r : Route) (w : Slot) (n : Nat) : Option Slot :=
  if r.fixed || w.extent < n || w.length.getD 0 > n || !w.sample.consumed.isEmpty then none
  else
    let s := w.sample
    let m := { s.message with payload := s.message.payload.map (·.take n) }
    let tail := List.replicate (w.extent - n) (0 : UInt8) ++ w.surrendered
    some { w with extent := n, surrendered := tail
                  sample := { s with message := m, library := s.library.filter (·.1 < n)
                                     owned := some n } }

/-- Apply the recorded logical length without manufacturing unwritten bytes. -/
def materialize (w : Slot) : Message :=
  let m := w.sample.message
  { m with payload := w.length.map fun n => m.bytes.take n }

/-- Bind the physical obligation before any consumption, independently of logical length. -/
def physical (w : Slot) : Sample :=
  { w.sample with owned := some w.extent, message := materialize w }

/-- The fixed-size rule constrains the requested length, independently of slot rounding. -/
def exactSize (r : Route) (w : Slot) : Bool :=
  w.requested ≤ r.maxBytes && w.extent + w.surrendered.length == r.maxBytes &&
    w.surrendered.all (· == 0) &&
    w.length.getD 0 ≤ w.extent && w.length.getD 0 ≤ w.sample.message.bytes.length &&
    (!r.fixed || (w.extent ≥ w.requested && w.length.all (· == w.requested)))

/-- There is one exclusive writer or one immutable publication per occupied region. -/
inductive Custody where
  /-- No active owner. -/
  | free
  /-- One writable grant. -/
  | writer (slot : Slot)
  /-- Immutable sample pinned by receiver tickets. -/
  | shared (message : Message)
  deriving DecidableEq

/-- Unbounded logical generation. A finite tag alone is never an identity. -/
structure Cell where
  /-- Fresh tenure, including the high epoch across low-word rollover. -/
  generation : Nat := 0
  /-- Exclusive or shared access state. -/
  owner : Custody := .free
  deriving DecidableEq

/-- Physical cells and the route's ticket ledger are advanced together. -/
structure Pool where
  /-- The declaration that owns these physical regions. -/
  bound : Route × Capability
  /-- Physical regions in index order. -/
  cells : List Cell
  /-- Delivery and lease state. -/
  port : Port := {}
  /-- Cumulative releases of physical slots. -/
  returns : Nat := 0
  deriving DecidableEq

/-- Allocate a fixed pool at setup, only for a Zero-Copy route. -/
def initial (h : Handle) : Option Pool :=
  if h.route.storage != .zeroCopy then none
  else some { bound := (h.route,h.capability), cells := List.replicate h.route.slots {} }

/-- No exposed ticket can reference an older generation or another route. -/
def lookup (h : Handle) (p : Pool) (k : Key) : Option Custody := do
  guard (p.bound == (h.route,h.capability) && k.route == h.route.number)
  let c ← p.cells[k.index]?
  guard (c.generation == k.generation)
  return c.owner

/-- Low-word exhaustion increments the epoch without retiring reusable backing. -/
def tenure (h : Handle) (c : Cell) : Nat × Nat :=
  (c.generation / h.capability.generationLimit, c.generation % h.capability.generationLimit)

/-- A physical vacancy is reusable regardless of the previous generation. -/
def available (c : Cell) : Bool := c.owner == .free

/-- A handle for another pool cannot spend these vacancies. -/
def freeCount (h : Handle) (p : Pool) : Nat :=
  if p.bound == (h.route,h.capability) then (p.cells.filter available).length else 0

/-- Grant always starts absent, including a request for zero. -/
def grant (h : Handle) (p : Pool) (requested : Nat) (attrs : Message) :
    Except UCode (Key × Pool) := do
  if p.port.closed || h.route.storage != .zeroCopy || p.bound != (h.route,h.capability) then
    throw .notFound
  if requested > h.route.maxBytes then throw .invalidArgument
  let some (c,i) := p.cells.zipIdx.find? (fun x => available x.1) | throw .resourceExhausted
  let k : Key := ⟨h.route.number, i, c.generation + 1⟩
  let extent := h.route.maxBytes
  let w : Slot := { requested, extent
                    sample := { message := { attrs with payload := none }, owned := some extent } }
  return (k, { p with cells := p.cells.set i ⟨k.generation, .writer w⟩ })

/-- Only these operations can touch an outstanding writer. -/
inductive Edit where
  /-- Write directly into the slot. -/
  | write (bytes : Bytes)
  /-- Initialize all unused writable bytes before recording a shorter logical body. -/
  | initializeTail
  /-- Record presence or clear payload. -/
  | length (n : Option Nat)
  /-- Relinquish an unused suffix. -/
  | shortenTo (n : Nat)
  /-- Initialize binding complement. -/
  | fill (indices : List Nat)
  /-- Consume for a named operation. -/
  | observe (path : Path)
  deriving DecidableEq

/-- Once any consuming path runs, no edit can change storage. -/
def editSlot (h : Handle) (w : Slot) (op : Edit) : Option Slot := do
  match op with
  | .length n =>
    let (code, result) := record w n
    guard (code == .ok)
    return result
  | .shortenTo n => shorten h.route w n
  | .write bs =>
    guard (bs.length ≤ w.extent)
    let isNative := h.route.wire != .serialized
    guard (!isNative || !w.nativeWritten)
    let m := { w.sample.message with payload := some bs }
    let origin := if isNative then Origin.fields else .wire
    let s ← w.sample.write m origin
    return { w with sample := s, nativeWritten := w.nativeWritten || isNative }
  | .initializeTail =>
    guard w.sample.consumed.isEmpty
    let used := w.sample.message.bytes.length
    let tail := (List.range w.extent).drop used
    let evidence := tail.map (·,Origin.controlled)
    return { w with sample := { w.sample with library := w.sample.library ++ evidence } }
  | .fill indices =>
    let s ← w.sample.fill h indices
    return { w with sample := s }
  | .observe path =>
    let s ← consume h (physical w) path
    return { w with sample := { w.sample with consumed := s.consumed } }

/-- A held writer remains writable after a local sweep until send or return. -/
def edit (h : Handle) (p : Pool) (k : Key) (op : Edit) : Option Pool := do
  guard (p.bound == (h.route,h.capability))
  let some (.writer w) := lookup h p k | none
  let w' ← editSlot h w op
  return { p with cells := p.cells.set k.index ⟨k.generation,.writer w'⟩ }

/-- Consume a private grant exactly once without exposing the sample. -/
def giveBack (h : Handle) (p : Pool) (k : Key) : Option Pool := do
  let some (.writer _) := lookup h p k | none
  return { p with cells := p.cells.set k.index ⟨k.generation,.free⟩, returns := p.returns + 1 }

/-- A shared slot cannot be reclaimed while even a deferred return names its tenure. -/
def reclaim (port : Port) (entry : Cell × Nat) : Cell :=
  let (c,i) := entry
  match c.owner with
  | .shared _ =>
    if port.tickets.any (·.key.index == i) then c else { c with owner := .free }
  | _ => c

/-- Return each newly unpinned slot and charge exactly that many returns. -/
def reconcile (p : Pool) (port : Port) : Pool :=
  let cells := p.cells.zipIdx.map (reclaim port)
  let vacancies := fun (xs : List Cell) => (xs.filter (·.owner == .free)).length
  { p with cells, port, returns := p.returns + (vacancies cells - vacancies p.cells) }

/-- Submit checks the actual writer, route, sample provenance and final length. -/
def submit (h : Handle) (p : Pool) (k : Key) (route : Nat) (event : Signal) :
    UCode × Pool :=
  if p.port.closed then (.notFound, (giveBack h p k).getD p)
  else if p.bound != (h.route,h.capability) then (.notFound,p)
  else match lookup h p k with
    | some (.writer w) =>
      let m := materialize w
      let s := physical w
      if route != k.route || !exactSize h.route w || !h.route.accepts m ||
          (consume h s .send).isNone then (.invalidArgument, (giveBack h p k).getD p)
      else
        let result := publish h.route p.port k event
        if result.exposed.isEmpty then (result.code, (giveBack h p k).getD p)
        else
          let cells := p.cells.set k.index ⟨k.generation,.shared m⟩
          (result.code, reconcile { p with cells } result.port)
    | _ => (.failedPrecondition,p)

/-- Read permission depends jointly on receiver, route, slot, generation and held phase. -/
def read (h : Handle) (p : Pool) (t : Ticket) : Option Message := do
  guard (p.bound == (h.route,h.capability) && p.port.held.contains t)
  let some (.shared m) := lookup h p t.key | none
  return m

/-- A local sweep is available only at quiescence or to the callback itself: an outside sweep
waits (`none`) while another callback runs, even on an already closed pool
(`req~utransport-zerocopy-teardown-waits-running~3`,
`req~utransport-zerocopy-teardown-repeat-noop~3`). -/
def close (p : Pool) (caller : Option Callback := none) : Option Pool :=
  if p.port.running.isSome && p.port.running != caller then none
  else some (reconcile p p.port.close)

/-- Pool lookup precedes any size precheck or codec call. -/
def routeKnown (h : Handle) (p : Pool) : Bool :=
  !p.port.closed && h.route.storage == .zeroCopy && p.bound == (h.route,h.capability)

/-- Typed operations resolve the pool, then request the known exact size. A codec failure
returns the unsent slot and reports its typed reason. -/
def encode (h : Handle) (p : Pool) (m : Message) (size : Nat) (codec : Encoder) : UCode × Pool :=
  if !routeKnown h p then (.notFound,p)
  else if size > h.route.maxBytes then (.outOfRange,p)
  else match grant h p size { m with encoding := some h.route.encoding } with
    | .error e => (e,p)
    | .ok (k,q) =>
      match codec size with
      | .error f => (f.status,(giveBack h q k).getD q)
      | .ok bs =>
        let written := do
          guard (bs.length == size)
          let a ← edit h q k (.write bs)
          let full ← edit h a k .initializeTail
          let b ← edit h full k (.length (some size))
          edit h b k (.fill h.capability.complement)
        match written with
        | none => (.invalidArgument,(giveBack h q k).getD q)
        | some full => submit h full k h.route.number .normal

/-- Bounded attempt on a serialized route whose wire reports no size before it encodes, outside
fixed-size exact-target sizing (`req~sdk-lending-loan-requested-size~2`). The encoder sees a span
of exactly `requested` bytes, never the larger physical grant
(`req~sdk-lending-encoder-region-bound~1`).
An encoding that does not fit is refused with OutOfRange, the unsent slot is returned once and
nothing is published. The binding's raw setter keeps its whole-grant semantics. -/
def encodeAttempt (h : Handle) (p : Pool) (m : Message) (requested : Nat) (codec : Encoder) :
    UCode × Pool :=
  if !routeKnown h p then (.notFound,p)
  else if h.route.wire != .serialized || h.route.fixed then (.invalidArgument,p)
  else if requested > h.route.maxBytes then (.outOfRange,p)
  else match grant h p requested { m with encoding := some h.route.encoding } with
    | .error e => (e,p)
    | .ok (k,q) =>
      match codec requested with
      | .error f => (f.status,(giveBack h q k).getD q)
      | .ok bs =>
        if bs.length > requested then (.outOfRange,(giveBack h q k).getD q)
        else
          let written := do
            let a ← edit h q k (.write bs)
            let full ← edit h a k .initializeTail
            let b ← edit h full k (.length (some bs.length))
            edit h b k (.fill h.capability.complement)
          match written with
          | none => (.invalidArgument,(giveBack h q k).getD q)
          | some full => submit h full k h.route.number .normal

/-- Each external event has a single checked custody transition. -/
inductive Event where
  /-- Request an initially absent slot. -/
  | grant (size : Nat) (attrs : Message)
  /-- Operate on a private grant. -/
  | edit (key : Key) (op : Edit)
  /-- Consume a grant in a send attempt. -/
  | send (key : Key) (route : Nat) (event : Signal)
  /-- Return without sending. -/
  | giveBack (key : Key)
  /-- Take a receiver's oldest ticket. -/
  | receive (receiver : Nat) (push : Bool) (event : Signal)
  /-- End read authority. -/
  | drop (ticket : Ticket)
  /-- Complete deferred return. -/
  | complete (ticket : Ticket)
  /-- Operate on the route or sink. -/
  | control (cmd : Control) (caller : Option Callback)
  /-- Return from the active callback. -/
  | returned
  deriving DecidableEq

/-- Faults preserve the state except where the operation consumes a grant or exposes a sample. -/
def step (h : Handle) (p : Pool) : Event → Pool
  | .grant n m => ((grant h p n m).toOption.map Prod.snd).getD p
  | .edit k op => (edit h p k op).getD p
  | .send k route event => (submit h p k route event).2
  | .giveBack k => (giveBack h p k).getD p
  | .receive i push event =>
    let result := takeNext h p.port i push event
    { p with port := (result.toOption.map Prod.snd).getD p.port }
  | .drop t => { p with port := (drop h p.port t).getD p.port }
  | .complete t => reconcile p ((cleanup p.port t).getD p.port)
  | .control cmd caller => reconcile p (control h p.port .library cmd caller).2
  | .returned => { p with port := finishCall h p.port }

/-- A borrowed callback owns exactly its held ticket through return, even after detach. -/
def callbacks (r : Route) (s : Port) : Bool :=
  match r.delivery with
  | .pull => s.running.isNone
  | .borrowed => s.held == s.running.toList.map Callback.ticket
  | .retained => true

/-- Check distinct read authorities and the reverse obligation for every shared cell. -/
def consistent (h : Handle) (p : Pool) : Bool :=
  let ts := p.port.tickets
  (p.bound == (h.route,h.capability) && p.cells.length == h.route.slots) &&
    callbacks h.route p.port && decide ts.Nodup &&
    h.route.receivers.all (fun i => (p.port.queue i).length ≤ h.route.depth) &&
    ts.all (fun t => h.route.receivers.contains t.receiver &&
      match lookup h p t.key with
      | some (.shared _) => true
      | _ => false) &&
    p.cells.zipIdx.all fun (c,i) =>
      (c.owner == .free || 0 < c.generation) && match c.owner with
      | .shared _ => ts.any (·.key.index == i)
      | _ => true

/-- Local linearization check: no regression, no revival, no tenure mutation in place. -/
def evolves (p q : Pool) : Bool :=
  (!p.port.closed || q.port.closed) && (p.cells.zip q.cells).all fun (a,b) =>
    a.generation < b.generation || (a.generation == b.generation &&
      match a.owner, b.owner with
      | .free, .free | .shared _, .free => true
      | .writer w₁, .writer w₂ => !w₁.nativeWritten || w₂.nativeWritten
      | .writer _, _ => true
      | .shared x, .shared y => x == y
      | _, _ => false)

/-- Distinguish refusal, invariant rejection and an applied transition. -/
inductive Outcome where
  /-- No operation could run. -/
  | unchanged
  /-- A proposed successor violated the ledger. -/
  | rejected
  /-- The update passed the ledger and changed state. -/
  | applied
  deriving DecidableEq

/-- The diagnostic uses exactly the predicates of the commit boundary. -/
def outcome (h : Handle) (p : Pool) (e : Event) : Outcome :=
  let q := step h p e
  if !(consistent h q && evolves p q) then .rejected
  else if q == p then .unchanged else .applied

/-- Fail closed at the ledger commit boundary, including a failed external completion. -/
def advance (h : Handle) (p : Pool) (e : Event) : Pool :=
  let q := step h p e
  if consistent h q && evolves p q then q else p

/-- A cooperative cleanup schedule visits held and pending tickets separately. -/
def drain (p : Pool) : List Event :=
  p.port.held.flatMap (fun t => [.drop t,.complete t]) ++ p.port.pending.map Event.complete

/-- Atomically refuse an in-callback transport stop or sweep every quiescent route. -/
def stop (xs : List Pool) (caller : Option Callback) : Option UCode × List Pool :=
  let code := (teardown (xs.map Pool.port) caller).1
  if code == some .ok then (code,xs.map (fun p => reconcile p p.port.close))
  else (code,xs)

/-- Resolve the receiver ticket before checking the type or touching its codec. -/
def readHeld (h : Handle) (p : Pool) (t : Ticket) (typed : Bool) (decode : Decoder) : Read :=
  match read h p t with
  | some m => readFrame h m typed decode
  | none => ⟨.failedPrecondition,0,none⟩

end UPProtocol.Transport.ZeroCopy
