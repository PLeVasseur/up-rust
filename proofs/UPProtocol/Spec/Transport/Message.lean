import UPProtocol.Spec.Prelude
import UPProtocol.Spec.Basics.UAttributes

/-!
# Transport messages and validation

## Main definitions

`Id.valid`, `Uri.render`, `hintUri`, `traceValid`, `decodeRawKindPriority?`,
`Message.valid`, `validate`, `providerReply`.

## Main theorems

See `UPProtocol.Thm.Transport.Classic` for proofs of `validated_body`, `ttl_tie`, `past_ttl`,
`traceValid_eq_basics` and `raw_priority_rejected`.

## up-spec References

* `basics/uattributes.adoc`
  * `def~umessage-send-validation-set~2`
  * `dsn~up-attributes-traceparent~3`
  * `dsn~up-attributes-request-priority~2`
* `basics/uri.adoc`
  * `dsn~uri-path-mapping~4`
* `up-l1/utransport.adoc`
  * `dsn~utransport-send-refusal-order~1`
-/

namespace UPProtocol.Transport

/-- The byte stream includes zero bytes for a present empty payload. -/
abbrev Bytes := List UInt8

/-- Emit a fixed-width unsigned field, least significant byte first. -/
def little (width n : Nat) : Bytes :=
  (List.range width).map fun i => UInt8.ofNat (n / 256 ^ i)

/-- The two protobuf fixed64 words in network significance order. -/
structure Id where
  /-- Timestamp, version and upper random bits. -/
  high : UInt64
  /-- Variant and remaining random bits. -/
  low : UInt64
  deriving DecidableEq

/-- Check both RFC 9562 version and variant. -/
def Id.valid (u : Id) : Bool :=
  u.high.toNat / 4096 % 16 == 7 && u.low.toNat / 2^62 == 2

/-- Unix time in milliseconds from the most significant 48 bits. -/
def Id.unix (u : Id) : Nat := u.high.toNat / 65536

/-- Construct a UUIDv7 from a bounded clock and a 62-bit nonce, rejecting overflow. -/
def makeId (time nonce : Nat) : Option Id :=
  if time < 2^48 ∧ nonce < 2^62 then
    some ⟨UInt64.ofNat (time * 65536 + 0x7000), UInt64.ofNat (2^63 + nonce)⟩
  else none

/-- Hexadecimal segment without leading zeros. -/
def hex (n : Nat) : String := (String.ofList (Nat.toDigits 16 n)).toUpper

/-- One digit in either case. -/
def hexDigit (c : Char) : Bool := c.isDigit || ('a' ≤ c.toLower && c.toLower ≤ 'f')

/-- Bound the width before accumulating a path segment, including leading zeroes. -/
def parseHex (width : Nat) (s : String) : Option Nat :=
  if s.isEmpty || s.length > width || !s.toList.all hexDigit then none
  else some (s.toList.foldl (fun n c =>
    n * 16 + if c.isDigit then c.toNat - 48 else c.toLower.toNat - 87) 0)

/-- RFC 3986 IPv4 tail in a bracketed IPv6 literal. -/
def ipv4Tail (s : String) : Bool :=
  let parts := s.splitOn "."
  parts.length == 4 && parts.all fun p =>
    p.toNat?.any fun n => n ≤ 255 && toString n == p

/-- Count IPv6 groups on one side of the optional double colon. -/
def groups (s : String) (tailAllowed : Bool) : Option Nat := do
  if s.isEmpty then return 0
  let xs := s.splitOn ":"
  if tailAllowed && ipv4Tail (xs.getLast?.getD "") then
    guard (xs.dropLast.all fun p => (parseHex 4 p).isSome)
    return xs.length + 1
  guard (xs.all fun p => (parseHex 4 p).isSome)
  return xs.length

/-- Validate the interior of an IP literal (IPvFuture or IPv6). -/
def literal (s : String) : Bool :=
  if s.toLower.startsWith "v" then
    let v := (s.drop 1).toString.takeWhile (· != '.')
    let rest := (s.drop (v.toString.length + 2)).toString
    !v.isEmpty && v.toString.toList.all hexDigit && !rest.isEmpty &&
      rest.toList.all fun c => c.isAlphanum || "-._~!$&'()*+,;=:".contains c
  else match s.splitOn "::" with
    | [whole] => groups whole true == some 8
    | [l,r] => (groups l false).any fun a => (groups r true).any fun b => a + b < 8
    | _ => false

/-- Local, wildcard, lowercase host, IPv4, or bracketed IP literal. -/
def host (s : String) : Bool :=
  s.length ≤ 128 && (s == "*" ||
    s.toList.all (fun c => c.isLower || c.isDigit || "-._~".contains c) ||
    (s.startsWith "[" && s.endsWith "]" && literal ((s.drop 1).dropEnd 1).toString))

/-- Protobuf numeric values widened without narrowing. A missing source has instance zero. -/
structure Uri where
  /-- Host or local empty string. -/
  authority : String
  /-- Entity type identifier. -/
  service : Nat
  /-- Entity instance identifier. -/
  instanceId : Nat
  /-- Major version. -/
  major : Nat
  /-- Topic, method, reply or wildcard. -/
  resource : Nat
  deriving DecidableEq

/-- The structural domain allows wildcard fields for filters and Publish sinks. -/
def Uri.valid (u : Uri) : Bool :=
  host u.authority && u.service ≤ 65535 && 0 < u.instanceId && u.instanceId ≤ 65535 &&
    u.major ≤ 255 && u.resource ≤ 65535

/-- Ordinary addresses exclude wildcards. -/
def Uri.concrete (u : Uri) : Bool :=
  u.valid && u.authority != "*" && u.service != 65535 && u.instanceId != 65535 &&
    u.major != 255 && u.resource != 65535

/-- Publish destination selecting an entire authority. -/
def authorityOnly (name : String) : Uri := ⟨name, 65535, 65535, 255, 65535⟩

/-- A filter matches each concrete component independently. -/
def Uri.accepts (f u : Uri) : Bool :=
  (f.authority == "*" || f.authority == u.authority) &&
    (f.service == 65535 || f.service == u.service) &&
    (f.instanceId == 65535 || f.instanceId == u.instanceId) &&
    (f.major == 255 || f.major == u.major) &&
    (f.resource == 65535 || f.resource == u.resource)

/-- The four canonical numeric URI segments. -/
def Uri.path (u : Uri) : String :=
  String.intercalate "/" ([u.service, u.instanceId, u.major, u.resource].map hex)

/-- Scheme-less URI used for LoLa hints and URI references. -/
def Uri.render (u : Uri) : String :=
  (if u.authority.isEmpty then "" else "//" ++ u.authority) ++ "/" ++ u.path

/-- Parse UTF-8 directly from the bounded hint slice. An explicit host cannot be empty. -/
def hintUri (bs : Bytes) : Option Uri := do
  let s ← String.fromUTF8? ⟨bs.toArray⟩
  let (name, segments) ← match s.splitOn "/" with
    | "" :: "" :: h :: tail => if h.isEmpty then none else some (h, tail)
    | "" :: tail => some ("", tail)
    | _ => none
  let [t,i,v,r] := segments | none
  let u : Uri := ⟨name, ← parseHex 4 t, ← parseHex 4 i, ← parseHex 2 v, ← parseHex 4 r⟩
  Option.guard Uri.valid u

/-- Single-sourced W3C traceparent validation delegating directly to
`UPProtocol.Basics.traceValueOptional` (`dsn~up-attributes-traceparent~3`, known-prefix
and visible-ASCII character domain check; empty string denotes absent trace). -/
def traceValid (s : String) : Bool :=
  UPProtocol.Basics.traceValueOptional UPProtocol.Basics.knownPrefixPolicy s

/-- Parameterized W3C traceparent validation exposing the explicit future-version extension
policy from `UPProtocol.Basics.traceValueOptional`. -/
def traceValidWith (policy : UPProtocol.Basics.TraceExtensionPolicy) (s : String) : Bool :=
  UPProtocol.Basics.traceValueOptional policy s

/-- Decode a raw signed 32-bit priority at the wire boundary into a typed `UPriority`,
rejecting any out-of-domain numeric tag (such as `8` or `-1`) before a typed `Message` can
be constructed (`def~umessage-send-validation-set~2`). -/
def priorityOfRaw? (n : Int32) : Option UPriority :=
  if n = 0 then some .unspecified
  else if n = 1 then some .cs0
  else if n = 2 then some .cs1
  else if n = 3 then some .cs2
  else if n = 4 then some .cs3
  else if n = 5 then some .cs4
  else if n = 6 then some .cs5
  else if n = 7 then some .cs6
  else none

/-- Raw kind and priority boundary decoder delegating kind decoding to `UPProtocol.Basics.kind?`
and enforcing the all-type `UPriority` domain (`0..7`) before constructing a typed `Message`. -/
def decodeRawKindPriority? (rawKind rawPriority : Int32) : Option (UMessageType × UPriority) := do
  let k ← UPProtocol.Basics.kind? rawKind
  let p ← priorityOfRaw? rawPriority
  some (k, p)

/-- Encode a canonical `UCode` (`0..16`) as its signed 32-bit wire status integer. -/
def statusOfCode (c : UCode) : Int32 := Int32.ofNat c.toNat

/-- Decode a signed 32-bit wire status integer to a canonical `UCode` (`0..16`), if any. -/
def codeOfStatus (n : Int32) : Option UCode :=
  if n < 0 then none else UCode.ofNat? n.toInt.toNat

/-- Raw message after protobuf enum decoding. Missing id is the all-zero UUID. -/
structure Message where
  /-- Message UUID. -/
  id : Id
  /-- Message type. -/
  kind : UMessageType
  /-- Origin address. -/
  source : Uri
  /-- Optional destination. -/
  sink : Option Uri := none
  /-- Explicit priority or unspecified. -/
  priority : UPriority := .unspecified
  /-- Lifetime in milliseconds, retaining presence. -/
  ttl : Option Nat := none
  /-- Optional claimed permission level. -/
  permission : Option Nat := none
  /-- Response communication status, retaining any signed 32-bit wire integer. -/
  status : Option Int32 := none
  /-- Original request UUID. -/
  requestId : Option Id := none
  /-- Optional request token. -/
  token : Option String := none
  /-- Optional traceparent. -/
  trace : Option String := none
  /-- Opaque encoding number before UInt16 validation. -/
  encoding : Option Nat := none
  /-- Presence-aware raw bytes. -/
  payload : Option Bytes := none
  deriving DecidableEq

/-- Canonical `UCode` view of a present status; `none` for absent or unrecognized values. -/
def Message.statusCode (m : Message) : Option UCode := m.status.bind codeOfStatus

/-- Effective `UCode` on receipt: absent defaults to `.ok`; unrecognized values have no code. -/
def Message.effectiveStatus (m : Message) : Option UCode :=
  match m.status with
  | none => some .ok
  | some n => codeOfStatus n

/-- Whether any present status belongs to the 17 canonical `UCode` values (`0..16`). -/
def Message.canonicalStatus (m : Message) : Bool :=
  m.status.all fun n => (codeOfStatus n).isSome

/-- Application bytes, leaving the separate presence bit untouched. -/
def Message.bytes (m : Message) : Bytes := m.payload.getD []

/-- Width and presence checks do not interpret a registry ID. -/
def Message.bodyValid (m : Message) : Bool :=
  m.encoding.isSome == m.payload.isSome && m.encoding.getD 0 ≤ 65535

/-- Apply the per-kind source, sink, priority and field exclusivity rules. -/
def Message.shape (m : Message) : Bool :=
  let topic := m.source.resource ≥ 32768
  let reply := m.sink.any fun u => u.concrete && u.resource == 0
  let noRequest := m.permission.isNone && m.token.isNone
  let noResponse := m.requestId.isNone && m.status.isNone
  match m.kind with
  | .publish =>
    topic && noRequest && noResponse && m.sink.all fun u =>
      u.valid && !u.authority.isEmpty && u.authority != "*" && u == authorityOnly u.authority
  | .notification => topic && reply && noRequest && noResponse
  | .request =>
    m.source.resource == 0 && m.priority.isRpcEligible && m.ttl.getD 0 > 0 && noResponse &&
      m.sink.any fun u => u.concrete && u.resource > 0 && u.resource ≤ 32767
  | .response =>
    m.source.resource > 0 && !topic && reply && noRequest && m.requestId.any Id.valid
  | .unspecified => false

/-- Policy-parameterized single-message validation threading an explicit future-version
traceparent extension policy (`02:T16`, `dsn~up-attributes-traceparent~3`). -/
def Message.validWith (policy : UPProtocol.Basics.TraceExtensionPolicy) (m : Message) : Bool :=
  m.id.valid && m.source.concrete && m.shape && m.trace.all (traceValidWith policy) &&
    m.ttl.getD 0 < 2^32 && m.permission.getD 0 < 2^32 && m.bodyValid

/-- Closed single-message validation. Provider equality and authorization are separate. -/
def Message.valid (m : Message) : Bool :=
  m.id.valid && m.source.concrete && m.shape && m.trace.all traceValid &&
    m.ttl.getD 0 < 2^32 && m.permission.getD 0 < 2^32 && m.bodyValid

/-- A proof-carrying value can only be obtained for a valid input. -/
abbrev ValidMessage := { m : Message // m.valid = true }

/-- No coercion, defaulting or rewriting at the validation boundary. -/
def validate (m : Message) : Option ValidMessage :=
  if h : m.valid = true then some ⟨m, h⟩ else none

/-- Policy-parameterized validation boundary for deployments pinning a later traceparent version. -/
def validateWith (policy : UPProtocol.Basics.TraceExtensionPolicy) (m : Message) :
    Option { x : Message // x.validWith policy = true } :=
  if h : m.validWith policy = true then some ⟨m, h⟩ else none

/-- Both times use the UUID Unix millisecond clock. Zero is unbounded. -/
def Message.fresh (m : Message) (now : Nat) : Bool :=
  m.ttl.getD 0 == 0 || isWithinDeadline now (m.id.unix + m.ttl.getD 0)

/-- Provider-side response duties that cannot be inferred from the response alone.
A provider originates a canonical `UCode` (`0..16`), whereas transport validation retains
unrecognized signed values on forwarded responses. -/
def providerReply (q r : Message) : Bool :=
  q.valid && r.valid && q.kind == .request && r.kind == .response &&
    r.requestId == some q.id && r.priority == q.priority && r.ttl == q.ttl &&
    r.source == q.sink.getD q.source && r.sink == some q.source && r.statusCode.isSome

end UPProtocol.Transport
