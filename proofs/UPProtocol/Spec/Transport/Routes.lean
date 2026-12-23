import UPProtocol.Spec.Transport.Message

/-!
# Route admission, initialized extents and wire codecs

## Main definitions

`prepare`, `setup`, `admitRoute`, `ready`, `consume`, `readFrame`.

## Main theorems

See `UPProtocol.Thm.Transport.Custody` for proofs of the following results.
`unsupported_first`, `refused_setup`, `consumption_freezes`, `opaque_forward`.

## up-spec References

* `up-l1/bindings/common.adoc`
  * `req~binding-lending-initialized-extent~2`
  * `req~binding-lending-complement-route-refused~2`
  * `req~binding-lending-complement-route-refusal-property-named~1`
  * `req~binding-common-complement-route-refusal-code~2`
  * `req~binding-lending-handoff-waits-binding-fact~2`
* `up-l1/utransport-owned/wire-formats-and-library-duties.adoc`
  * `req~sdk-owned-frame-wire-forward-no-decode~1`
-/

namespace UPProtocol.Transport

/-- Independent selection of storage discipline. -/
inductive Storage where
  /-- Copy into private allocation. -/
  | owned
  /-- Share the granting slot. -/
  | zeroCopy
  deriving DecidableEq

/-- Wire choice includes the size, alignment and layout identity of a native value. -/
inductive Wire where
  /-- Encoded bytes. -/
  | serialized
  /-- Native layout identity, size and alignment. -/
  | native (layout size alignment : Nat)
  deriving DecidableEq

/-- Neutral set of admitted logical payload byte extents for a route, decoupling runtime
length checks from any wire-specific framing convention. -/
inductive Extents where
  /-- Any byte length up to `maxBytes` (subject to `zeroLength`). -/
  | bounded
  /-- Exactly one admitted byte extent. -/
  | single (extent : Nat)
  /-- Two admitted byte extents (`short ≤ long`, e.g. header-only and value frames). -/
  | dual (short long : Nat)
  deriving DecidableEq, Repr

/-- Whether an `Extents` shape is well-formed against `maxBytes` and `zeroLength`. -/
def Extents.validFor (e : Extents) (maxBytes : Nat) (zeroLength : Bool) : Bool :=
  match e with
  | .bounded => true
  | .single n => n ≤ maxBytes && (n != 0 || zeroLength)
  | .dual lo hi => lo ≤ hi && hi ≤ maxBytes && (lo != 0 || zeroLength)

/-- Whether a byte length `n` is admitted by `e` within `maxBytes`. -/
def Extents.admits (e : Extents) (maxBytes n : Nat) : Bool :=
  n ≤ maxBytes && match e with
    | .bounded => true
    | .single exact => n == exact
    | .dual lo hi => n == lo || n == hi

/-- Shortest logical payload byte length admitted by an `Extents` shape. A `.bounded` shape
admits down to `0` bytes (for absent or present-empty payloads), distinct from physical grant
capacity `maxBytes`. -/
def Extents.shortest (e : Extents) : Nat :=
  match e with
  | .bounded => 0
  | .single exact => exact
  | .dual lo _ => lo

/-- A route has one delivery method, with a fixed push lifetime. -/
inductive Delivery where
  /-- Nonblocking receive. -/
  | pull
  /-- Push valid through callback return. -/
  | borrowed
  /-- Push retained until release. -/
  | retained
  deriving DecidableEq

/-- Waiting is a Library retry policy. The binding makes one nonblocking attempt. -/
inductive Overflow where
  /-- Refuse newest on each full queue. -/
  | refuse
  /-- Evict each full queue's oldest ticket. -/
  | evict
  /-- Retry above the binding. -/
  | wait
  /-- All-or-nothing extension. -/
  | atomic
  deriving DecidableEq

/-- Consumers may require different subsets of the physical complement. -/
inductive Path where
  /-- Publication or handoff. -/
  | send
  /-- Enabled tracing operation. -/
  | trace
  /-- Inspection operation. -/
  | inspect
  deriving DecidableEq

/-- Required complement byte indices for one selected path. -/
structure Requirement where
  /-- Consuming operation. -/
  path : Path
  /-- Binding-owned bytes consumed by this operation. -/
  complement : List Nat
  /-- Optional subset of Library indices for tracing or inspection. Send adds the whole grant. -/
  library : Option (List Nat) := none
  deriving DecidableEq

/-- Route settings are fixed before any traffic. Receivers have stable local identities. -/
structure Route where
  /-- Prepared route identity. -/
  number : Nat
  /-- Exact metadata source. -/
  source : Uri
  /-- Exact optional destination. -/
  sink : Option Uri := none
  /-- Required custody discipline. -/
  storage : Storage
  /-- Representation chosen at setup. -/
  wire : Wire := .serialized
  /-- Selected metadata decoder identity. -/
  metadataFormat : Nat := 0
  /-- Permitted metadata layout. -/
  metadataLayout : Nat := 0
  /-- Permitted payload family. -/
  family : Nat := 0
  /-- Encoding expected for a typed read. -/
  encoding : Nat := 0
  /-- Largest logical payload. -/
  maxBytes : Nat := 64
  /-- Required alignment in bytes. -/
  alignment : Nat := 8
  /-- Per-receiver FIFO capacity. -/
  depth : Nat := 1
  /-- Number of physical regions. -/
  slots : Nat := 2
  /-- Distinct receiver identities. -/
  receivers : List Nat := [0]
  /-- Pull or the chosen push lifetime. -/
  delivery : Delivery := .pull
  /-- Overflow treatment on a full queue. -/
  policy : Overflow := .refuse
  /-- Keep the physical extent stable and request exact logical size. -/
  fixed : Bool := false
  /-- Support a present empty value. -/
  zeroLength : Bool := true
  /-- Require nonwaiting return. -/
  nonblockingRelease : Bool := true
  /-- Declared allocation class. -/
  heap : HeapClass := .class1NoHeap
  /-- Selected consumers and their individual requirements. -/
  paths : List Requirement := [⟨.send, [], none⟩]
  /-- Optional explicit admitted byte-extent shape overriding the wire's default extent
  (`.bounded` for serialized, `.single size` for native). -/
  extents : Option Extents := none
  deriving DecidableEq

/-- Provider declarations and currently available storage. -/
structure Capability where
  /-- Provided custody discipline. -/
  storage : Storage
  /-- Implemented delivery methods. -/
  methods : List Delivery := [.pull, .borrowed, .retained]
  /-- Declared overflow policies. -/
  policies : List Overflow := [.refuse, .evict]
  /-- Supported payload ceiling. -/
  maxBytes : Nat := 64
  /-- Guaranteed backing alignment. -/
  alignment : Nat := 8
  /-- Maximum queue depth. -/
  depth : Nat := 4
  /-- Maximum region count. -/
  slots : Nat := 4
  /-- Can commit to all receivers without a partial publication. -/
  atomicFanout : Bool := false
  /-- Supports a present empty value. -/
  zeroLength : Bool := true
  /-- Bytes available in this deployment. -/
  backingBytes : Nat := 256
  /-- Agreed native layout identifiers. -/
  layouts : List Nat := []
  /-- Largest extent the Library can initialize. -/
  writable : Nat := 64
  /-- Indices covered by the binding's initialization code. -/
  complement : List Nat := []
  /-- Serialized codec uses heap storage. -/
  wireAllocates : Bool := false
  /-- Named bounded middleware allocation permit. -/
  middlewarePermit : Option Nat := none
  /-- Release can enqueue pending cleanup. -/
  deferredReturn : Bool := true
  /-- Finite low-word radix. Logical tenures include the epoch above this word. -/
  generationLimit : Nat := 65535
  deriving DecidableEq

/-- A diagnostic names the setting or the exact backing, type or path at issue. -/
inductive Setting where
  /-- Invalid route address. -/
  | address
  /-- Storage mismatch. -/
  | storage
  /-- Unsupported receive method. -/
  | delivery
  /-- Queue depth. -/
  | depth
  /-- Physical capacity. -/
  | slots
  /-- Payload ceiling. -/
  | bound
  /-- Required alignment. -/
  | alignment
  /-- Unsupported overflow semantics. -/
  | overflow
  /-- Duplicate receiver. -/
  | receivers
  /-- Backing unavailable. -/
  | backing
  /-- Release guarantee unavailable. -/
  | release
  /-- Derived class differs. -/
  | heap
  /-- Insufficient Library extent. -/
  | writable
  /-- Encoding outside UInt16. -/
  | encoding
  /-- Unsupported empty payload. -/
  | zeroLength
  /-- Unagreed or incompatible native type. -/
  | layout (id : Nat)
  /-- Unestablishable complement on the named path. -/
  | complement (path : Path)
  /-- The named path requires initialization of a Library index outside every Library-owned
  extent the route can produce, so it could never run. -/
  | requiredExtent (path : Path)
  deriving DecidableEq

/-- Error contains the route identity even when the unsupported setting is shared. -/
structure Diagnosis where
  /-- Refused route identity. -/
  route : Nat
  /-- Binding or setup refusal status. -/
  code : UCode
  /-- Failed check with any related type or path. -/
  setting : Setting
  deriving DecidableEq

/-- Positive power of two, including one. -/
def alignmentOk (n : Nat) : Bool := n != 0 && (n &&& (n - 1)) == 0

/-- Rounded stride supplies a non-null distinct region even for a zero-byte route. -/
def Route.stride (r : Route) : Nat := ((max 1 r.maxBytes + r.alignment - 1) / r.alignment) *
  r.alignment

/-- Actual post-startup allocating actors determine the heap class. -/
def derivedHeap (c : Capability) : HeapClass :=
  if c.wireAllocates then .class3SerializedAllocation
  else if c.middlewarePermit.isSome then .class2PermittedMiddleware
  else .class1NoHeap

/-- Whether an overflow policy evicts the oldest queued entry on a full queue rather than
refusing admission. -/
def Overflow.evictsOnFull : Overflow → Bool
  | .evict => true
  | .refuse | .wait | .atomic => false

/-- Whether an overflow policy requires atomic all-or-nothing fanout across multiple receivers. -/
def Overflow.requiresAtomicFanout : Overflow → Bool
  | .wait | .atomic => true
  | .refuse | .evict => false

/-- Whether `c` supports the route's declared overflow policy and multi-receiver fanout
combination. Multi-receiver `.wait` and `.atomic` require `c.atomicFanout`; `.atomic` is a
distinct all-or-nothing refusal policy and never performs `.evict` eviction. -/
def overflowAdmissible (r : Route) (c : Capability) : Bool :=
  c.policies.contains r.policy &&
    !(r.receivers.length > 1 && r.policy.requiresAtomicFanout && !c.atomicFanout)

/-- Compare transport settings without rejecting a wire by name. -/
def unsupported (r : Route) (c : Capability) : Option Setting :=
  if !r.source.concrete || !r.sink.all Uri.valid then some .address
  else if r.storage != c.storage then some .storage
  else if !c.methods.contains r.delivery then some .delivery
  else if r.depth == 0 || r.depth > c.depth then some .depth
  else if r.slots == 0 || r.slots > c.slots || c.generationLimit == 0 then some .slots
  else if r.maxBytes > c.maxBytes then some .bound
  else if r.encoding > 65535 then some .encoding
  else if r.zeroLength && !c.zeroLength then some .zeroLength
  else if !alignmentOk r.alignment || c.alignment == 0 ||
      c.alignment % r.alignment != 0 then some .alignment
  else if !decide r.receivers.Nodup then some .receivers
  else if !overflowAdmissible r c then some .overflow
  else none

/-- Effective neutral admitted byte-extent shape of a route. -/
def Route.effectiveExtents (r : Route) : Extents :=
  match r.extents with
  | some ext => ext
  | none =>
    match r.wire with
    | .serialized => .bounded
    | .native _ size _ => .single size

/-- Shortest guaranteed Library-owned byte extent that every accepted sample on this route
can initialize. An Owned route provisions each sample's logical bytes, so its guaranteed minimum
across all accepted samples is `r.effectiveExtents.shortest` (`0` for serialized `.bounded`,
`exact` for `.single exact`, `lo` for `.dual lo hi`). A Zero-Copy route grants physical slots
of capacity `r.maxBytes` whose unused tail can be initialized before consumption. -/
def Route.producibleExtent (r : Route) : Nat :=
  match r.storage with
  | .owned => r.effectiveExtents.shortest
  | .zeroCopy => r.maxBytes

/-- A settings refusal has priority over a missing backing property. -/
def prepare (r : Route) (c : Capability) : Option Diagnosis :=
  match unsupported r c with
  | some why => some ⟨r.number, .invalidArgument, why⟩
  | none =>
    if r.stride * r.slots > c.backingBytes then some ⟨r.number, .failedPrecondition, .backing⟩
    else
      let missing := r.paths.find? fun p => !p.complement.all c.complement.contains
      let unproducible := r.paths.find? fun p =>
        !(p.library.getD []).all (· < r.producibleExtent)
      (missing.map fun p => ⟨r.number, .failedPrecondition, .complement p.path⟩).orElse fun _ =>
        unproducible.map fun p => ⟨r.number, .failedPrecondition, .requiredExtent p.path⟩

/-- Library-only checks follow successful binding preparation. -/
def setup (r : Route) (c : Capability) : Option Diagnosis :=
  let reject := fun reason => some (Diagnosis.mk r.number .failedPrecondition reason)
  (prepare r c).orElse fun _ =>
    if c.writable < r.maxBytes || !r.paths.any (·.path == .send) then reject .writable
    else if r.nonblockingRelease && !c.deferredReturn then reject .release
    else if r.heap != derivedHeap c then reject .heap
    else match r.wire with
      | .serialized =>
        match r.extents with
        | none | some .bounded => none
        | some _ => reject .bound
      | .native id size align =>
        let ext := r.effectiveExtents
        let extOk := ext.validFor r.maxBytes r.zeroLength &&
          match ext with
          | .bounded => false
          | .single exact => size ≤ exact
          | .dual _ hi => size ≤ hi
        if !c.layouts.contains id || size > r.maxBytes || !alignmentOk align ||
            r.alignment != align || c.wireAllocates || !extOk then reject (.layout id)
        else none

/-- A route handle carries the result of both checks. No failed setup yields a handle. -/
structure Handle where
  /-- Original declaration. -/
  route : Route
  /-- Selected provider. -/
  capability : Capability
  /-- Evidence of both admission stages. -/
  admitted : setup route capability = none

/-- Issue a handle without changing any setting. -/
def admitRoute (r : Route) (c : Capability) : Option Handle :=
  if h : setup r c = none then some ⟨r,c,h⟩ else none

/-- Metadata and frame bounds, independent of any payload contents. Uses the route's
effective neutral `Extents` shape across plain serialized, plain native, single-extent,
and dual-extent routes. -/
def Route.accepts (r : Route) (m : Message) : Bool :=
  m.valid && r.source == m.source && r.sink == m.sink &&
    r.effectiveExtents.admits r.maxBytes m.bytes.length &&
    (r.zeroLength || m.payload != some []) && match r.wire with
    | .serialized => true
    | .native _ _ _ => m.encoding == some r.encoding

/-- Where a byte was last initialized. Library and binding coordinates are disjoint. -/
inductive Origin where
  /-- In-place native field write. -/
  | fields
  /-- Direct codec write. -/
  | wire
  /-- Other Library-controlled initialization. -/
  | controlled
  /-- Binding-only write. -/
  | binding
  deriving DecidableEq

/-- Initialization records are local to a sample. A consumed sample stays frozen. -/
structure Sample where
  /-- Attributes and logical payload. -/
  message : Message
  /-- Current Library grant. Private copies default to the logical byte length. -/
  owned : Option Nat := none
  /-- Library-owned byte indices paired with their writer. -/
  library : List (Nat × Origin) := []
  /-- Initialized binding-owned byte indices. -/
  complement : List Nat := []
  /-- Consumers that already froze the sample. -/
  consumed : List Path := []
  deriving DecidableEq

/-- A direct write replaces the entire logical extent and its provenance. -/
def Sample.write (s : Sample) (m : Message) (origin : Origin) : Option Sample :=
  if !s.consumed.isEmpty || origin == .binding then none
  else some { s with message := m, library := (List.range m.bytes.length).map (·, origin) }

/-- Initialize only declared binding-owned bytes while writes are permitted. -/
def Sample.fill (s : Sample) (h : Handle) (indices : List Nat) : Option Sample :=
  if !s.consumed.isEmpty || !indices.all h.capability.complement.contains then none
  else some { s with complement := indices ++ s.complement }

/-- Proof records distinguish Library and binding coordinates, even with the same index. -/
def initialized (s : Sample) (i : Nat) : Bool :=
  (s.library.lookup i).any (· != .binding)

/-- Send consumes every writable byte, plus each additional declared requirement. -/
def ready (r : Route) (s : Sample) (p : Path) : Bool :=
  let needs := r.paths.filter (·.path == p)
  let extent := max s.message.bytes.length (s.owned.getD 0)
  let full := (List.range extent).all (initialized s)
  (p != .send || full) && !needs.isEmpty && needs.all fun q =>
    (q.library.getD (List.range extent)).all (initialized s) &&
      q.complement.all s.complement.contains

/-- Trace, inspection and send each check their own required extent, even after freezing. -/
def consume (h : Handle) (s : Sample) (p : Path) : Option Sample :=
  if ready h.route s p then some { s with consumed := p :: s.consumed } else none

/-- The observable operation separates admission, codec calls and retained bytes. -/
structure Read where
  /-- Validation or codec outcome. -/
  code : UCode
  /-- Number of decoder invocations. -/
  calls : Nat
  /-- Forwarded message or decoded view. -/
  value : Option Message
  deriving DecidableEq

/-- Typed codec failure reasons, carried through every wrapper. These are the four
portable serialized-wire refusal causes (decoding-refusals-and-examples.adoc:360–423). -/
inductive CodecFailure where
  /-- Value outside the format. -/
  | unrepresentable
  /-- Codec-reported size overflow or insufficient storage. -/
  | tooLarge
  /-- Not a complete encoding. -/
  | invalidInput
  /-- Declared allocation failed. -/
  | allocationFailed
  deriving DecidableEq, Repr

/-- Library-boundary status per failure. It agrees with the serialized wire status map. -/
def CodecFailure.status : CodecFailure → UCode
  | .unrepresentable | .invalidInput => .invalidArgument
  | .tooLarge => .outOfRange
  | .allocationFailed => .resourceExhausted

/-- An encoder for a requested size, reporting a typed failure. -/
abbrev Encoder := Nat → Except CodecFailure Bytes

/-- A decoder for a received body, reporting a typed failure. -/
abbrev Decoder := Bytes → Except CodecFailure Bytes

/-- An opaque forward preserves bytes and encoding. A typed read invokes only its route codec. -/
def readFrame (h : Handle) (m : Message) (typed : Bool) (decode : Decoder) : Read :=
  if !h.route.accepts m then ⟨.invalidArgument, 0, none⟩
  else if !typed then ⟨.ok, 0, some m⟩
  else if m.encoding != some h.route.encoding || m.payload.isNone then ⟨.invalidArgument, 0, none⟩
  else match decode m.bytes with
    | .error f => ⟨f.status, 1, none⟩
    | .ok b => ⟨.ok, 1, some { m with payload := some b }⟩

end UPProtocol.Transport
