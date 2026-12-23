-- SPDX-License-Identifier: Apache-2.0
import UPProtocol.Spec.Basics.Status
import UPProtocol.Spec.Basics.Hex
import UPProtocol.Spec.Basics.Proto
import UPProtocol.Spec.Basics.UUID
import UPProtocol.Spec.Basics.UUri
import UPProtocol.Spec.Basics.UAttributes
import UPProtocol.Spec.Basics.Registry
import UPProtocol.Spec.Transport.ZeroCopy

/-! Direct evaluation of the pinned `up-spec-lean4` specification (`695061f`). Neither Aeneas nor any Rust model is
imported. Only the domain `UStatus` structure, `UStatus.ucode?` and `ofUCode` are used from
`Basics/Proto.lean`; no wire function is evaluated. UUIDs use `Basics/UUID.lean` only:
`UUID.{timestamp, version, variant, isV7, key, expired, text, parse?}`, `V7.{pack, next?}`, `issue?`
and `commit`. The spec has `Option` refusals only; the oracle names the refusal the Rust API reports
first and checks that every named refusal is a spec refusal. URIs (`r*` ops, section `OracleUri`)
use `Basics/UUri.lean` only: `UUri.{parse?, canonical?, parts, fromFields?, wellFormed, hostOnly,
hostChar, ipv4Tail, h16, groups, ipv6, rawAccepts, checkedMatch, anyAuthority, anyId, anyVersion,
all}`, the predicates `reply`, `method`, `topic`, `concrete`, and `Hex.read?`/`Hex.short`. Messages
(`a*` ops, section `OracleAttributes`) use `Basics/UAttributes.lean` and `Registry.encodingClass`, and
none of their wire functions. Transport rows (`t*` ops, section `OracleTransport`) run the slot pool of
`Transport/ZeroCopy.lean` (`initial`, `grant`, `edit`, `submit`, `giveBack`, `read`, `close`,
`reconcile`) with the queue of `Transport/Delivery.lean`, and `alignmentOk`, `exactSize` and
`Message.bodyValid`. -/
open UPProtocol UPProtocol.Basics

namespace Oracle

/-- `ucode.proto` enumerator names (not part of the Lean specification). -/
def protoName : UCode → String
  | .ok => "OK" | .cancelled => "CANCELLED" | .unknown => "UNKNOWN"
  | .invalidArgument => "INVALID_ARGUMENT" | .deadlineExceeded => "DEADLINE_EXCEEDED"
  | .notFound => "NOT_FOUND" | .alreadyExists => "ALREADY_EXISTS"
  | .permissionDenied => "PERMISSION_DENIED" | .resourceExhausted => "RESOURCE_EXHAUSTED"
  | .failedPrecondition => "FAILED_PRECONDITION" | .aborted => "ABORTED"
  | .outOfRange => "OUT_OF_RANGE" | .unimplemented => "UNIMPLEMENTED" | .internal => "INTERNAL"
  | .unavailable => "UNAVAILABLE" | .dataLoss => "DATA_LOSS" | .unauthenticated => "UNAUTHENTICATED"

def nybble (c : Char) : Nat := if c.isDigit then c.toNat - 48 else c.toNat - 87

def bytes (s : String) : List UInt8 :=
  let rec parse : List Char → List UInt8
    | a :: b :: tail => UInt8.ofNat (16 * nybble a + nybble b) :: parse tail
    | _ => []
  if s == "-" || s == "_" then [] else parse s.toList

def hexOf (xs : List UInt8) : String :=
  if xs.isEmpty then "-" else String.ofList (xs.flatMap fun b => Hex.digits true 2 b.toNat)

def flag (b : Bool) : String := if b then "1" else "0"

def optional {α} (f : α → String) : Option α → String
  | some v => f v
  | none => "none"

def message (s : String) : Option String :=
  if s == "none" then none else String.fromUTF8? (ByteArray.mk (bytes s).toArray)

def details (s : String) : List Proto.Bytes :=
  if s == "none" then [] else (s.splitOn ",").map bytes

def utf8 (t : String) : List UInt8 := t.toUTF8.data.toList

def describe (s : Proto.UStatus) : String :=
  let ok := decide (s.ucode? = some .ok)
  s!"{s.code.toInt},{optional (fun c => toString c.toNat) s.ucode?},{flag ok}," ++
    s!"{optional (fun m => hexOf (utf8 m)) s.message},{s.details.length}," ++
    s!"{String.intercalate ";" (s.details.map hexOf)},{if ok then "ok" else "err"}"

def statusOf (spec : String) : Proto.UStatus :=
  match spec.splitOn ":" with
  | [n, m, d] => { code := Int32.ofInt n.toInt!, message := message m, details := details d }
  | _ => { code := 0 }

/-- Scenario tables shared with `runner.rs` (same order, same hex). -/
def messages : Array String :=
  #["none", "-", "6869", "c3a9e29c93f09f9a80", "446561646c696e65206578636565646564", "00"]

def detailLists : Array String :=
  #["none", "-", "00", "0102,ff", "ff,0102", "0102,fe", "-,-,-", "68656c6c6f,-,ff00ff,7f"]

def statuses : Array String :=
  #["0:none:none", "0:-:none", "3:6869:none", "3:6869:0102,ff", "3:6869:ff,0102", "3:6869:0102,fe",
    "3:6869:0102", "3:6869:0102,ff,-", "-5:c3a9e29c93:-", "99:none:00,00,00", "3:6870:0102,ff",
    "4:6869:0102,ff", "3:none:0102,ff", "2147483647:-:6869,-,ff00ff", "-2147483648:none:-,-",
    "3:6869:0102,ff,0102,ff,0102,ff,0102,ff", "3:6869:0102,ff,0102,ff,0102,ff,0102,fe",
    "3:-:0102,ff", "-5:c3a9e29c93:00"]

def pick (table : Array String) (i : String) : String := table[i.toNat!]!

def chars (xs : List UInt8) : List Char := xs.map fun b => Char.ofNat b.toNat

/-- The refusal of a bounded field, in the order `decode_u16`/`decode_u32` check. -/
def field (w : Nat) (text : List UInt8) : String :=
  let s := chars text
  if ¬ (0 < s.length ∧ s.length ≤ w) then "InvalidLength"
  else optional toString (Hex.read? w s) |>.replace "none" "InvalidDigit"

def readPairs : List Char → Option (List Nat)
  | [] => some []
  | [_] => none
  | a :: b :: t => (Hex.read? 2 [a, b]).bind fun v => (readPairs t).map (v :: ·)

/-! ## UUID (C5). Vectors carry integers only; both adapters derive the same inputs from them. -/

def uuidOf (m l : Nat) : UUID := ⟨Fin.ofNat _ m, Fin.ofNat _ l⟩

/-- Shape selector (as `shape` in `runner.rs`): 0 raw words, 1 version 7 + variant `10`,
2 version 7 + variant `11`, 3 version 4 + variant `10`. -/
def shape (m l s : Nat) : Nat × Nat :=
  let M := UInt64.ofNat m
  let L := UInt64.ofNat l
  let version (v : UInt64) : Nat := ((M &&& ~~~(0xf000 : UInt64)) ||| (v <<< 12)).toNat
  let rfc : Nat := ((L &&& ~~~((3 : UInt64) <<< 62)) ||| ((2 : UInt64) <<< 62)).toNat
  match s with
  | 0 => (m, l)
  | 1 => (version 7, rfc)
  | 2 => (version 7, (L ||| ((3 : UInt64) <<< 62)).toNat)
  | _ => (version 4, rfc)

/-- The spec's text `UUID.text`, as bytes. -/
def textBytes (id : UUID) : List UInt8 := id.text.toList.map fun c => UInt8.ofNat c.toNat

def upper (b : UInt8) : UInt8 := if 97 ≤ b.toNat ∧ b.toNat ≤ 122 then b - 32 else b

/-- Text mutation (as `mutate` in `runner.rs`). -/
def mutate (t : List UInt8) (kind pos : Nat) (byte : UInt8) : List UInt8 :=
  match kind with
  | 0 => t
  | 1 => t.map upper
  | 2 => if pos < t.length then t.set pos byte else t
  | 3 => if pos < t.length then t.take pos else t
  | 4 => if pos ≤ t.length then t.take pos ++ byte :: t.drop pos else t
  | 5 => if pos < t.length then t.take pos ++ t.drop (pos + 1) else t
  | 6 => if pos < t.length then t.take pos ++ [0xc3, 0xa9] ++ t.drop (pos + 1) else t
  | _ => if pos + 1 < t.length then t.take pos ++ [0xc3, 0xa9] ++ t.drop (pos + 2) else t

def textOf (a : List Nat) : List UInt8 :=
  let (m, l) := shape (a.getD 0 0) (a.getD 1 0) (a.getD 2 0)
  mutate (textBytes (uuidOf m l)) (a.getD 3 0) (a.getD 4 0) (UInt8.ofNat (a.getD 5 0))

/-- The text refusal checked before any digit (the Rust reader's order). -/
def textReason (s : List Char) : Option String :=
  if s.length ≠ 36 then some "InvalidLength"
  else if !(s[8]? == some '-' && s[13]? == some '-' && s[18]? == some '-' && s[23]? == some '-') then
    some "MisplacedHyphen"
  else none

def parseOut (s : List Char) : String :=
  let spec := UUID.parse? (String.ofList s)
  match textReason s, spec with
  | some r, none => r
  | some _, some _ => "invalid-vector"
  | none, some id => s!"ok,{id.msb.val},{id.lsb.val}"
  | none, none => "InvalidDigit"

def parseV7Out (s : List Char) : String :=
  match UUID.parse? (String.ofList s) with
  | some id =>
    if id.version ≠ 7 then "WrongVersion" else if id.variant ≠ 0b10 then "WrongVariant"
    else if (some id).filter UUID.isV7 = some id then s!"ok,{id.msb.val},{id.lsb.val}"
    else "invalid-vector"
  | none => parseOut s

def v7Of (a b c : Nat) : V7 := ⟨Fin.ofNat _ a, Fin.ofNat _ b, Fin.ofNat _ c⟩

def stateOut (x : V7) : String :=
  s!"ok,{x.unixMs.val},{x.randA.val},{x.randB.val},{(V7.pack x).text}"

/-- One issue on a history of length `len` with newest entry `head`. The spec's `issue?` reads
only `log.length` and `log.head?`, so it is evaluated on a one-entry history with the revision
compared against the true length. The Rust revision counter cannot advance past `2^64 - 1`
(the stated representation boundary of `issue`). -/
def issueStep (len : Nat) (head : Option V7) (rev now ent : Nat) : String × Nat × Option V7 :=
  let log : History := match head with | none => [] | some h => [h]
  let rev' := if rev = len then log.length else log.length + 1
  if rev = len ∧ len = 2 ^ 64 - 1 then ("OutOfRange", len, head)
  else match issue? log rev' now ent with
    | some x =>
      if commit log rev' now ent = x :: log then (s!"ok:{(V7.pack x).text}", len + 1, some x)
      else ("invalid-vector", len, head)
    | none =>
      let reason :=
        if rev ≠ len then "StaleRevision"
        else if ¬ (now < 2 ^ 48 ∧ ent < 2 ^ 62) then "OutOfRange"
        else match head with
          | none => "invalid-vector"
          | some p =>
            if p.unixMs.val < now then "invalid-vector"
            else if now ≠ p.unixMs.val then "ClockRollback" else "CounterExhausted"
      if commit log rev' now ent = log then (reason, len, head) else ("invalid-vector", len, head)

/-- Four issuer steps from an empty or resumed issuer (as `issue_seq` in `runner.rs`). -/
def issueSeq (a : Array Nat) : String := Id.run do
  let start := a[0]!
  let sa := a[1]!
  let mut len := 0
  let mut head : Option V7 := none
  if start != 0 then
    if a[4]! = 0 then return "resume:StaleRevision"
    len := a[4]!
    head := some (v7Of sa a[2]! a[3]!)
  let mut out : Array String := #[]
  for k in [0:4] do
    let rsel := a[5 + 3 * k]!
    let d := a[6 + 3 * k]!
    let e := a[7 + 3 * k]!
    let rev := if rsel = 0 then len else if rsel = 1 then (len + 1) % 2 ^ 64 else 0
    let base := match head with | some h => h.unixMs.val | none => sa
    let now := if d = 5 then 2 ^ 48 else base + d - 2
    let (o, len', head') := issueStep len head rev now e
    out := out.push o
    len := len'
    head := head'
  let newest := optional (fun (x : V7) => s!"{x.unixMs.val}:{x.randA.val}:{x.randB.val}") head
  return s!"{String.intercalate ";" out.toList}|rev={len}|newest={newest}"

def orderName : Ordering → String
  | .lt => "lt" | .eq => "eq" | .gt => "gt"

def uuidOps : List String := ["uw", "ub", "up", "uv", "us", "ue", "uc", "vn", "vx", "vq", "is"]

def runUuid (op : String) (args : List String) : String :=
  let a := args.map String.toNat!
  let g (i : Nat) := a.getD i 0
  match op with
  | "uw" =>
    let (m, l) := shape (g 0) (g 1) (g 2)
    let id := uuidOf m l
    let textRt := decide (UUID.parse? id.text = some id)
    let raw := String.ofList (Hex.digits true 32 id.key)
    let bs := bytes raw
    let word := fun (xs : List UInt8) => xs.foldl (fun acc b => acc * 256 + b.toNat) 0
    let bytesRt := decide (uuidOf (word (bs.take 8)) (word (bs.drop 8)) = id)
    -- A UUID is an immutable value in the specification.
    let cloneEq := true
    s!"{id.timestamp},{id.version},{id.variant},{flag id.isV7},{id.key},{id.text}," ++
      s!"{raw},{id.msb.val},{id.lsb.val}," ++
      s!"{flag textRt},{flag bytesRt},{flag cloneEq}"
  | "ub" =>
    let id := uuidOf (g 0) (g 1)
    s!"{id.msb.val},{id.lsb.val},{id.key}"
  | "up" => parseOut (chars (textOf a))
  | "uv" => parseV7Out (chars (textOf a))
  | "us" =>
    let raw := textOf a
    let real := (String.fromUTF8? (ByteArray.mk raw.toArray)).getD ""
    s!"{parseOut (chars raw)}|{flag (UUID.parse? real).isSome}"
  | "ue" =>
    let (m, l) := shape (g 0) (g 1) (g 2)
    let now := if g 5 = 5 then 2 ^ 64 - 1 else m / 65536 + g 4 + g 5 - 2
    let ttl : Option (Fin (2 ^ 32)) := if g 3 = 0 then none else some (Fin.ofNat _ (g 4))
    flag ((uuidOf m l).expired ttl now)
  | "uc" =>
    let (m1, l1) := (g 0, g 1)
    let (m2, l2) := match g 4 with
      | 0 => (g 2, g 3)
      | 1 => (m1, l1)
      | 2 => (m1, l1 ^^^ 1)
      | _ => (m1 ^^^ 1, l1)
    let x := uuidOf m1 l1
    let y := uuidOf m2 l2
    let c := compare x.key y.key
    s!"{orderName c},{orderName c},{flag (decide (x = y))},{flag (decide (x ≠ y))}," ++
      s!"{flag (c == .lt)},{flag (c != .gt)},{flag (c == .gt)},{flag (c != .lt)},{flag (c != .gt)}"
  | "vn" =>
    if g 0 < 2 ^ 48 ∧ g 1 < 4096 ∧ g 2 < 2 ^ 62 then stateOut (v7Of (g 0) (g 1) (g 2)) else "OutOfRange"
  | "vx" =>
    let x := v7Of (g 0) (g 1) (g 2)
    let n := if g 3 = 5 then 2 ^ 48 else g 0 + g 3 - 2
    let en := g 4
    if ¬ (n < 2 ^ 48 ∧ en < 2 ^ 62) then "OutOfRange"
    else match x.next? (Fin.ofNat _ n) (Fin.ofNat _ en) with
      | some y => stateOut y
      | none =>
        if x.unixMs.val < n then "invalid-vector"
        else if n ≠ x.unixMs.val then "ClockRollback" else "CounterExhausted"
  | "vq" =>
    let w := g 3
    let s := v7Of (g 0) (g 1) (g 2)
    let t := v7Of (g 0 ^^^ (if w = 1 then 1 else 0)) (g 1 ^^^ (if w = 2 then 1 else 0))
      (g 2 ^^^ (if w = 3 then 1 else 0))
    s!"{flag (decide (s = t))}{flag (decide (s ≠ t))}"
  | "is" => issueSeq a.toArray
  | _ => "invalid-vector"

/-- Coverage label of a UUID op, computed exactly as `uuid_branch` in `runner.rs`. -/
def uuidBranch (op : String) (args : List String) (out : String) : String :=
  let h1 := (out.splitOn "|").headD ""
  let h2 := (h1.splitOn ",").headD ""
  let head := (h2.splitOn ":").headD ""
  let field (i : Nat) := (out.splitOn ",").getD i ""
  match op with
  | "uw" => if field 3 == "1" then "v7" else "other"
  | "ub" => "value"
  | "ue" => if out == "1" then "expired" else "live"
  | "uc" => head
  | "vq" => if out == "10" then "eq" else "ne"
  | "vx" => if head == "ok" then (if field 2 == "0" then "ok-later" else "ok-same") else head
  | "is" =>
    if out.startsWith "resume:" then "resume-refused" else
    let first := (((out.splitOn "|").headD "").splitOn ";").headD ""
    let tok := if first.startsWith "ok:" then "ok" else first
    let v := args.map String.toNat!
    if v.getD 0 0 = 1 ∧ v.getD 4 0 = 2 ^ 64 - 1 ∧ tok = "OutOfRange" ∧ v.getD 5 0 = 0 ∧
        v.getD 6 0 ≠ 5 ∧ v.getD 7 0 < 2 ^ 62 then "revision-boundary"
    else s!"{if v.getD 0 0 = 0 then "empty" else "resume"}-{tok}"
  | _ => head

def runStatusHex (line : String) : String :=
  match line.splitOn " " with
  | ["ucode", n] =>
    let s : Proto.UStatus := { code := Int32.ofInt n.toInt! }
    optional (fun c =>
      let refusal := optional (fun (r : RefusalCode) => toString r.val.toNat) (refusal? c)
      s!"{c.toNat},{flag (decide (c = .ok))},{protoName c},{refusal},{(Proto.ofUCode c).toInt}")
      s.ucode?
  | ["scode", n] =>
    let s : Proto.UStatus := { code := Int32.ofInt n.toInt! }
    s!"{s.code.toInt},{optional (fun c => toString c.toNat) s.ucode?},{flag (decide (s.code = 0))}"
  | ["refusal", n] =>
    optional (fun c => optional (fun (r : RefusalCode) => toString r.val.toNat) (refusal? c))
      (UCode.ofNat? n.toNat!)
  | ["scodemsg", n, m] =>
    let v := n.toInt!
    optional (fun c => describe { code := Proto.ofUCode c, message := message (pick messages m) })
      (if v < 0 then none else UCode.ofNat? v.toNat)
  | ["ssuccess"] => describe { code := Proto.ofUCode .ok }
  | ["sraw", n, m] => describe { code := Int32.ofInt n.toInt!, message := message (pick messages m) }
  | ["sdet", n, m, d] =>
    describe { code := Int32.ofInt n.toInt!, message := message (pick messages m),
               details := details (pick detailLists d) }
  | ["seq", a, b] =>
    let x := statusOf (pick statuses a)
    let y := statusOf (pick statuses b)
    s!"{flag (decide (x = y))}{flag (decide (x ≠ y))}"
  | ["nib", l, n] =>
    let v := n.toNat!
    if h : v < 16 then toString (Hex.digit (l == "1") ⟨v, h⟩).toNat else "NibbleOutOfRange"
  | ["byte", l, n] => String.ofList (Hex.digits (l == "1") 2 n.toNat!)
  | ["dnib", n] =>
    let c := Char.ofNat n.toNat!
    if c.isHexDigit then toString (Hex.value c) else "InvalidDigit"
  | ["dbyte", hi, lo] =>
    optional toString (Hex.read? 2 [Char.ofNat hi.toNat!, Char.ofNat lo.toNat!])
      |>.replace "none" "InvalidDigit"
  | ["u16", t] => field 4 (bytes t)
  | ["u32", t] => field 8 (bytes t)
  | ["short", n] => s!"{Hex.width n.toNat!} {String.ofList (Hex.short n.toNat!)}"
  | ["enc", d, c] =>
    let data := bytes d
    let cap := c.toNat!
    let blank := List.replicate cap (63 : UInt8)
    if cap / 2 < data.length then s!"OutputTooSmall {hexOf blank}" else
      let text := (data.flatMap fun b => Hex.digits true 2 b.toNat).map fun ch => UInt8.ofNat ch.toNat
      s!"{2 * data.length} {hexOf (text ++ blank.drop text.length)}"
  | ["dec", t, c] =>
    let text := bytes t
    let cap := c.toNat!
    let blank := List.replicate cap (85 : UInt8)
    let s := chars text
    if s.length % 2 = 1 then s!"InvalidLength {hexOf blank}"
    else if cap < s.length / 2 then s!"OutputTooSmall {hexOf blank}"
    else if !(s.all Char.isHexDigit) then s!"InvalidDigit {hexOf blank}"
    else match readPairs s with
      | some vs =>
        let out := vs.map UInt8.ofNat
        s!"{vs.length} {hexOf (out ++ blank.drop out.length)}"
      | none => "invalid-vector"
  | _ => "invalid-vector"

def run (line : String) : String :=
  match line.splitOn " " with
  | op :: args => if uuidOps.contains op then runUuid op args else runStatusHex line
  | [] => runStatusHex line

end Oracle

/-! ## URI (C6). Every address and text is derived from integer arguments exactly as in
`runner.rs`; values come from `UPProtocol.Spec.Basics.UUri`. The refusal names are the reason the
Rust API reports first (the spec has `Option` refusals only); each is checked against the spec. -/
namespace OracleUri
open Oracle

def uriOps : List String := ["rc", "ra", "rp", "rb", "rm", "rq", "rr", "rt", "re", "rx", "rf"]

def auths : List String :=
  ["", "*", "vcu.my_vin", "vehicle-1", "192.168.1.1", "[2001:db8::7]", "[::1]", "[v1.x:y]",
   "[V1F.ab]", "VCU", "a b", "a/b", "é.x", "", "", "", "[1:2:3:4:5:6:7:8]",
   "[1:2:3:4:5:6:7:8:9]", "[::ffff:192.168.1.1]", "[1::2::3]", "[v.x]", "[]", "*x", "1.2.3.256",
   "a~-._", "[2001:db8::]", "x", "[fe80::1%25en0]", "[1:2:3:4:5:6:192.168.1.1]",
   "[1:2:3:4:5:6:7:192.168.1.1]", "[V7.!$&'()*+,;=:]", "my_vin:1516", "2001:db8::7", "::",
   "1:2:3:4:5:6:7:8", "v1.a", "V1A.host:80!$&'()*+,;=", "0.0.0.0", "255.255.255.255", "01.2.3.4",
   "abcd", "12345", "::ffff:1.2.3.4", "1:2:3:4:5:6:7::8", ":::"]

def schemes : List String := ["", "up:", "UP:", "uP:", "xy:", "up", "up::", "u:"]

def alpha : List UInt8 :=
  [47, 58, 46, 42, 45, 95, 126, 91, 93, 118, 86, 120, 88, 97, 65, 102, 70, 48, 57, 103, 71, 63, 35,
   64, 37, 32, 0xff, 0xc3, 0x00]

def authBytes (sel : Nat) (rnd : String) : List UInt8 :=
  if sel == 13 then [0xff] else if sel == 14 then List.replicate 128 97
  else if sel == 15 then List.replicate 129 97
  else if sel == 61 then 118 :: 49 :: 46 :: List.replicate 123 97
  else if sel == 62 then 118 :: 49 :: 46 :: List.replicate 124 97
  else if sel == 63 then 118 :: 49 :: 46 :: List.replicate 125 97
  else if sel < 45 then utf8 (auths.getD sel "") else bytes rnd

def text? (bs : List UInt8) : Option String := String.fromUTF8? (ByteArray.mk bs.toArray)

/-- Minimal uppercase / lowercase hexadecimal, as Rust `{:X}` / `{:x}`. -/
def hexUpper (n : Nat) : List Char := (Nat.toDigits 16 n).map Char.toUpper
def pad (w : Nat) (d : List Char) : List Char := List.replicate (w - d.length) '0' ++ d

def segment (n w fmt : Nat) : List UInt8 :=
  let cs := match fmt with
    | 1 => Nat.toDigits 16 n
    | 2 => pad w (hexUpper n)
    | 3 => pad (w + 1) (hexUpper n)
    | _ => hexUpper n
  cs.map fun c => UInt8.ofNat c.toNat

def upperAscii (b : UInt8) : UInt8 := if 97 ≤ b ∧ b ≤ 122 then b - 32 else b

/-- The URI text of an `rp` row (as `uri_text` in `runner.rs`). -/
def uriText (a : List String) : List UInt8 :=
  let n (i : Nat) := (a.getD i "0").toNat!
  let host := authBytes (n 1) (a.getD 2 "-")
  let pre := utf8 (schemes.getD (n 0 % 8) "")
  let lay : List UInt8 := match n 3 % 4 with
    | 0 => if host.isEmpty then [47] else [47, 47] ++ host ++ [47]
    | 1 => [47, 47] ++ host ++ [47]
    | 2 => [47] ++ host ++ [47]
    | _ => [47]
  let fmt := n 8 % 5
  let t := pre ++ lay ++ segment (n 4) 4 fmt ++ [47] ++ segment (n 5) 4 fmt ++ [47] ++
    segment (n 6) 2 fmt ++ [47] ++ (if fmt == 4 then [] else segment (n 7) 4 fmt)
  let pos := n 10 % (t.length + 1)
  let byte := alpha.getD (n 11 % 29) 0
  match n 9 % 16 with
  | 1 => if pos < t.length then t.set pos byte else t
  | 2 => if pos < t.length then t.eraseIdx pos else t
  | 3 => t.take pos ++ [byte] ++ t.drop pos
  | 4 => t.take pos
  | 5 => t ++ [47]
  | 6 => t ++ [byte]
  | 7 => t.map upperAscii
  | _ => t

/-- Authority validity in checked use (`wellFormed` without the instance clause). -/
def hostValid (s : String) : Bool := s.isEmpty || UUri.hostOnly s

/-- The refusal the Rust API reports first for a non-well-formed address. -/
def refusal (u : UUri) : String :=
  if !hostValid u.authorityName then "InvalidAuthority" else "ZeroInstanceId"

def flag13 (u : UUri) : String :=
  String.intercalate "" [flag u.wellFormed, flag u.authorityName.isEmpty,
    flag (u.authorityName == UUri.anyAuthority), flag (u.typeId == UUri.anyId),
    flag (u.instanceId == UUri.anyId), flag (u.major == UUri.anyVersion),
    flag (u.resourceId == UUri.anyId), flag (decide ¬u.concrete), flag (decide u.concrete),
    flag (decide u.method), flag (decide u.reply), flag (decide u.topic), flag (decide u.reply)]

def fieldsOf (u : UUri) : String :=
  s!"{hexOf (utf8 u.authorityName)},{u.typeId.val},{u.instanceId.val},{u.major.val},{u.resourceId.val}"

/-- `Display`: the `UUri.parts` layout (equal to `canonical?` for a well-formed address). -/
def display (u : UUri) : String := String.ofList (List.intercalate ['/'] u.parts)

/-- The refusal `UUri::parse` reports first, from the slash layout, `Hex.read?` and `UUri.hostOnly`. -/
def parseRefusal (bs : List UInt8) : String :=
  let n := bs.length
  let sl := (List.range n).filter fun k => bs.getD k 0 == 47
  let seg (a b : Nat) : List UInt8 := (bs.drop a).take (b - a)
  let scheme (s : List UInt8) : Bool :=
    s.isEmpty || (s.length == 3 && (s.getD 0 0 == 117 || s.getD 0 0 == 85) &&
      (s.getD 1 0 == 112 || s.getD 1 0 == 80) && s.getD 2 0 == 58)
  let fld (a b w : Nat) : Option Nat := if a < b then Hex.read? w (chars (seg a b)) else none
  let fields (a1 b1 a2 b2 a3 b3 a4 : Nat) : String :=
    match fld a1 b1 4, fld a2 b2 4, fld a3 b3 2, fld a4 n 4 with
    | some _, some i, some _, some _ => if i == 0 then "ZeroInstanceId" else "ok"
    | _, _, _, _ => "InvalidSyntax"
  match sl with
  | [s0, s1, s2, s3] =>
    if !scheme (seg 0 s0) then "InvalidSyntax" else fields (s0 + 1) s1 (s1 + 1) s2 (s2 + 1) s3 (s3 + 1)
  | [s0, s1, s2, s3, s4, s5] =>
    if !scheme (seg 0 s0) || s0 + 1 != s1 then "InvalidSyntax"
    else if s1 + 1 ≥ s2 then "InvalidAuthority"
    else if s2 - (s1 + 1) > 128 then "AuthorityTooLong"
    else if !((text? (seg (s1 + 1) s2)).any UUri.hostOnly) then "InvalidAuthority"
    else fields (s2 + 1) s3 (s3 + 1) s4 (s4 + 1) s5 (s5 + 1)
  | _ => "InvalidSyntax"

/-- `AuthorityName::from_utf8_bytes` then `UUri::try_from_fields`, with the Rust refusal. -/
def build (host : List UInt8) (t i v r : Nat) : Except String UUri :=
  match text? host with
  | none => .error "InvalidUtf8"
  | some s =>
    if host.length > 128 then .error "AuthorityTooLong"
    else match UUri.fromFields? s t i v r with
      | none => .error "FieldOutOfRange"
      | some u => .ok u

def pair (a : List String) : Option (UUri × UUri) :=
  let n (i : Nat) := (a.getD i "0").toNat!
  let bit (k : Nat) : Bool := (n 4 / 2 ^ k) % 2 == 1
  let base := authBytes (n 0) (a.getD 1 "-")
  let (t, i, v, r, d) := (n 5, n 6, n 7, n 8, n 9)
  let p := build (if bit 0 then [42] else base) (if bit 1 then 0xFFFF else t)
    (if bit 2 then 0xFFFF else i) (if bit 3 then 0xFF else v) (if bit 4 then 0xFFFF else r)
  let c := build (if bit 5 then base else authBytes (n 2) (a.getD 3 "-"))
    (if bit 6 then t else (t + d) % 65536) (if bit 7 then i else (i + d) % 65536)
    (if bit 8 then v else (v + d) % 256) (if bit 9 then r else (r + d) % 65536)
  match p, c with
  | .ok p, .ok c => some (p, c)
  | _, _ => none

def textBufBytes (a : List String) : List UInt8 :=
  let n (i : Nat) := (a.getD i "0").toNat!
  let len := n 0
  match n 1 % 4 with
  | 1 => if len == 0 then [] else (List.replicate len (97 : UInt8)).set (n 2 % len) 0xff
  | 2 => ((List.replicate len [(0xc3 : UInt8), 0xa9]).flatten).take len
  | 3 => List.replicate len 47
  | _ => List.replicate len 97

/-- `(out, branch)` of one URI row. -/
def runUri (op : String) (a : List String) : String × String :=
  let n (i : Nat) := (a.getD i "0").toNat!
  let w (s : String) : String × String := (s, s)
  match op with
  | "rc" => w (flag (UUri.hostChar (Char.ofNat (n 0)) || n 0 == 42))
  | "ra" | "rf" =>
    let b := authBytes (n 0) (a.getD 1 "-")
    -- The Rust probes add the brackets and any synthetic prefix/suffix
    -- before applying the authority capacity check.
    let fits (pre post : Nat) := decide (2 + pre + b.length + post ≤ 128)
    let s? := text? b
    let hostOnly := s?.any UUri.hostOnly
    let v4 := fits 12 0 && s?.any UUri.ipv4Tail
    let h16 := fits 0 14 && s?.any UUri.h16
    -- `[0:<text>]` holds exactly eight groups, or fewer beside one `::`.
    let g := fits 2 0 && s?.any (fun s => UUri.ipv6 ("0:" ++ s))
    let v6 := fits 0 0 && s?.any UUri.ipv6
    -- `ipvFuture` is private in the spec; for a text starting with `v`/`V` it is exactly the
    -- bracketed host grammar, because such a text is never an IPv6 literal.
    let fut := fits 0 0 && s?.any (fun s => (s.startsWith "v" || s.startsWith "V") && UUri.hostOnly ("[" ++ s ++ "]"))
    let utf8ok := s?.isSome
    let fromR := match s? with
      | none => "InvalidUtf8"
      | some s => if b.length > 128 then "AuthorityTooLong" else s!"ok:{flag (hostValid s)}:{hexOf b}:{hexOf (utf8 s)}"
    let validR := match s? with
      | none => "InvalidUtf8"
      | some s => if b.length > 128 then "AuthorityTooLong"
        else if !s.isEmpty && !UUri.hostOnly s then "InvalidAuthority" else "ok"
    let out := s!"{fromR},{validR},{flag (validR == "ok" && !b.isEmpty)},{flag v4},{flag h16}," ++
      s!"{flag g},{flag v6},{flag fut},{flag utf8ok},1"
    let branch :=
      if !utf8ok then "InvalidUtf8" else if b.length > 128 then "AuthorityTooLong"
      else if b.isEmpty then "empty" else if v6 then "ipv6" else if fut then "ipvfuture"
      else if hostOnly && b.head? == some 91 then "literal" else if hostOnly then "name" else "invalid"
    (out, branch)
  | "rp" =>
    let bs := uriText a
    let parsed := (text? bs).bind UUri.parse?
    match parsed with
    | some u =>
      let txt := match u.canonical? with
        | some c => hexOf (utf8 c)
        | none => "not-canonical"
      (s!"ok,{fieldsOf u},{txt}", if parseRefusal bs == "ok" then "ok" else "inconsistent-ok")
    | none =>
      let r := parseRefusal bs
      ("none", if r == "ok" then "inconsistent-none" else r)
  | "rb" =>
    match build (authBytes (n 0) (a.getD 1 "-")) (n 2) (n 3) (n 4) (n 5) with
    | .error e => w e
    | .ok u =>
      let (txt, branch) := match u.canonical? with
        | some c => (hexOf (utf8 c), "ok")
        | none => ("none", refusal u)
      let reason := if u.wellFormed then "ok" else refusal u
      (s!"{txt},{flag13 u},{u.instanceId.val * 65536 + u.typeId.val},{hexOf (utf8 (display u))}," ++
        s!"{reason},{reason},{reason}", branch)
  | "rm" =>
    match pair a with
    | none => w "badinput"
    | some (p, c) =>
      let checked := match p.checkedMatch c with
        | some true => "T"
        | some false => "F"
        | none => if !p.wellFormed then refusal p else refusal c
      (s!"{flag (p.rawAccepts c)},{checked},{flag (decide (p = c))}," ++
        s!"{flag (decide (p.authorityName = c.authorityName))}", checked)
  | "rq" =>
    match pair a with
    | none => w "badinput"
    | some (p, c) =>
      (s!"{flag (decide (p = c))},{flag (decide (p.authorityName = c.authorityName))}",
        if decide (p = c) then "eq" else "ne")
  | "rr" =>
    let b := authBytes (n 0) (a.getD 1 "-")
    match text? b with
    | none => w "InvalidUtf8"
    | some s =>
      if b.length > 128 then w "AuthorityTooLong" else
      match UUri.fromFields? s (n 2 % 65536) (n 3 % 65536) (n 4 % 256) (n 5 % 65536) with
      | none => w "FieldOutOfRange"
      | some u =>
        -- Storage preserves all raw fields, including invalid host names.
        let owned : UUri := { u with authorityName := s }
        let ownedBytes := utf8 owned.authorityName
        let sameBytes := flag (ownedBytes == b)
        let sameValue := flag (decide (owned = u))
        let sameEntity := flag (decide (owned.typeId = u.typeId ∧ owned.instanceId = u.instanceId))
        (s!"ok,{flag u.wellFormed},{flag owned.wellFormed},{sameBytes},{sameBytes},{sameValue},1,{sameEntity}," ++
          s!"{u.typeId.val},{u.instanceId.val},{u.major.val},{u.resourceId.val},{hexOf b}," ++
          s!"{owned.typeId.val},{owned.instanceId.val},{owned.major.val},{owned.resourceId.val},{hexOf ownedBytes}",
          if u.wellFormed then "ok-valid" else "ok-invalid")
  | "rt" =>
    let b := textBufBytes a
    match text? b with
    | none => w "InvalidUtf8"
    | some _ =>
      if b.length > 160 then w "TextTooLong"
      else (s!"ok,{b.length},{flag b.isEmpty},{hexOf b}", "ok")
  | "re" =>
    match UUri.fromFields? "" (n 0) (n 1) 1 1 with
    | none => w "FieldOutOfRange"
    | some u =>
      (s!"ok,{u.typeId.val},{u.instanceId.val},{u.instanceId.val * 65536 + u.typeId.val}," ++
        s!"{flag (u.instanceId != 0)},{flag (u.typeId == UUri.anyId)},{flag (u.instanceId == UUri.anyId)}",
        if u.instanceId != 0 then "ok-valid" else "ok-zero")
  | "rx" =>
    let packed := n 0 % 2 ^ 32
    match UUri.fromFields? "" (packed % 65536) (packed / 65536) (n 1 % 256) (n 2 % 65536) with
    | none => w "unreachable"
    | some u =>
      let any := UUri.all
      let checked := match any.checkedMatch u with
        | some b => flag b
        | none => if !any.wellFormed then refusal any else refusal u
      (s!"{fieldsOf u},{flag13 u},{flag (any.rawAccepts u)},{checked},{flag13 any}",
        if u.wellFormed then "valid" else "zero")
  | _ => w "invalid-op"

end OracleUri

/-! ## Messages (C7). Headers and traceparents are derived from integer arguments exactly as in
`runner.rs`. Every accept or refuse comes from `UPProtocol.Spec.Basics.UAttributes`. The specification
gives no reasons, so `reason` finds the first rule that a header breaks from the same definitions, and
`inconsistent` is printed if that disagrees with `validWith`. -/
namespace OracleAttributes
open Oracle OracleUri

def attributeOps : List String := ["ak", "at", "ao", "av", "ac", "aq"]

def traceBase : List Char := "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".toList
def marks : List Char := ['-', 'g', 'A', '0', 'f', ' ', '~', '!', Char.ofNat 127, '1']

/-- As `trace_text`. -/
def traceText (v : Nat) : String :=
  let w := v / 8
  let t := traceBase
  String.ofList <| match v % 8 with
  | 0 => []
  | 2 => t.set (w % 55) (marks.getD (w / 55 % 10) '-')
  | 3 => t.take (w % 56)
  | 4 => t.set 1 '1' ++ ['-'] ++ List.replicate (w % 80) 'x'
  | 5 => (t.set 0 'f').set 1 (if w % 2 == 0 then 'f' else 'e')
  | 6 => t ++ (if w % 2 == 0 then ['-', 'x'] else ['x'])
  | 7 => t.set 1 '1' ++ ['-', 'é']
  | _ => t

/-- As `uuid_of`. -/
def uuidOf (v : Nat) : UUID :=
  ⟨Fin.ofNat _ (0x0190000000000abc + v % 16 * 4096), Fin.ofNat _ (v / 16 % 4 * 2 ^ 62 + v / 64)⟩

def uriOf (host : String) (t i v r : Nat) : UUri :=
  (UUri.fromFields? host t i v r).getD UUri.all

/-- As `address_of`. -/
def hostOf (v : Nat) : String :=
  let k := v % 45
  (text? (authBytes (if k == 13 || k == 15 then 26 else k) "-")).getD ""

def addressOf (v : Nat) : UUri :=
  uriOf (hostOf v) 0xa ([1, 1, 1, 0, 0xffff].getD (v / 360 % 5) 0)
    ([1, 1, 1, 0xff].getD (v / 1800 % 4) 0)
    ([0, 1, 7, 0x7fff, 0x8000, 0x8001, 0xfffe, 0xffff].getD (v / 45 % 8) 0)

/-- As `template`. -/
def template (kind : Nat) : UAttributes :=
  let host (r : Nat) := some (uriOf "vcu.my_vin" 0xa 1 1 r)
  let i := some (uuidOf (7 + 2 * 16))
  match kind with
  | 1 => { kind := .publish, id := i, source := host 0x8001 }
  | 2 => { kind := .request, id := i, source := host 0, sink := host 7, priority := 5, ttl := 1000 }
  | 3 => { kind := .response, id := i, source := host 7, sink := host 0,
           requestId := some (uuidOf (7 + 2 * 16 + 64)) }
  | 4 => { kind := .notification, id := i, source := host 0x8001, sink := host 0 }
  | _ => { kind := .unspecified, id := i, source := host 0x8001 }

/-- As `change`. -/
def change (a : UAttributes) (what v : Nat) : UAttributes :=
  match what with
  | 8 => { a with id := none }
  | 9 => { a with id := some (uuidOf v) }
  | 10 => { a with source := none }
  | 11 => { a with source := some (addressOf v) }
  | 12 => { a with sink := none }
  | 13 => { a with sink := some (addressOf v) }
  | 14 =>
    let k := v / 45 % 5
    { a with sink := some (uriOf (hostOf v) (if k == 1 then 0xa else 0xffff)
        (if k == 2 then 1 else 0xffff) (if k == 3 then 1 else 0xff) (if k == 4 then 1 else 0xffff)) }
  | 15 => { a with priority := Int32.ofInt ((v % 12 : Nat) - 2 : Int) }
  | 16 => { a with ttl := Fin.ofNat _ (v % 3) }
  | 17 => { a with permissionLevel := some (Fin.ofNat _ (v % 2)) }
  | 18 => { a with token := some (String.ofList (List.replicate (v % 80) 't')) }
  | 19 => { a with requestId := none }
  | 20 => { a with requestId := some (uuidOf v) }
  | 21 => { a with commstatus := some (Int32.ofInt ((v % 20 : Nat) - 1 : Int)) }
  | 22 => { a with traceparent := some (traceText v) }
  | 23 => { a with source := a.sink, sink := a.source }
  | _ => a

/-- The first clause of `endpoint` that an address breaks. -/
def endpointReason (u : UUri) (role : UUri → Prop) [DecidablePred role] (name : String) : String :=
  if endpoint (some u) role then "ok"
  else if !u.wellFormed then refusal u
  else if !decide u.concrete then "Wildcard" else name

def topicReason (u : UUri) : String := endpointReason u UUri.topic "NotTopic"
def methodReason (u : UUri) : String := endpointReason u UUri.method "NotMethod"
def replyReason (u : UUri) : String := endpointReason u UUri.reply "NotReply"

/-- The first failing check. -/
def first : List (Bool × String) → String
  | [] => "ok"
  | (true, _) :: rest => first rest
  | (false, name) :: _ => name

def required (side : String) (check : UUri → String) (o : Option UUri) : Bool × String :=
  match o with
  | none => (false, "Missing" ++ side)
  | some u => (check u == "ok", s!"Invalid{side}[{check u}]")

/-- The first rule that a header breaks. -/
def reason (policy : TraceExtensionPolicy) (a : UAttributes) (p : Bool) : String :=
  let noReply := [(a.requestId.isNone, "UnexpectedRequestId"), (a.commstatus.isNone, "UnexpectedCommstatus")]
  let noAuth := [(a.permissionLevel.isNone, "UnexpectedPermissionLevel"), (a.token.isNone, "UnexpectedToken")]
  let publishSinks := match a.sink with
    | some u => [(u.wellFormed, s!"InvalidSink[{refusal u}]"), (publishSink a.sink, "SinkNotAuthorityOnly")]
    | none => []
  let shapes := match a.kind with
    | .unspecified => [(false, "MissingMessageType")]
    | .publish => [required "Source" topicReason a.source] ++ publishSinks ++ noReply ++ noAuth
    | .notification =>
      [required "Source" topicReason a.source, required "Sink" replyReason a.sink] ++ noReply ++ noAuth
    | .request =>
      [required "Source" replyReason a.source, required "Sink" methodReason a.sink] ++ noReply ++
        [(rpcPriority a.priority, "PriorityBelowRpc"), (decide (a.ttl.val > 0), "MissingTtl")]
    | .response =>
      [required "Source" methodReason a.source, required "Sink" replyReason a.sink] ++ noAuth ++
        [(a.requestId.isSome, "MissingRequestId"), (a.requestId.any UUID.isV7, "InvalidRequestId")]
  let r := first ([(priorityInDomain a.priority, "PriorityOutOfRange")] ++ shapes ++
    [(a.id.isSome, "MissingId"), (a.id.any UUID.isV7, "InvalidId"),
     (a.traceparent.all (traceValueOptional policy), "InvalidTraceparent"),
     (a.encoding.isSome || !p, "MissingEncoding"), (!a.encoding.isSome || p, "UnexpectedEncoding")])
  if (r == "ok") == validWith policy a p then r else "inconsistent"

def refusalOf (n cause : Nat) : Option (RefusalCode × Nat) :=
  ((UCode.ofNat? n).bind refusal?).map fun c => (c, cause)

def decision (why : String) (m : UMessage) (d : Decision) : String :=
  let code := d.code.toNat
  match d with
  | .invalid => s!"I:{code}:{why}"
  | .earlier _ n => s!"E:{code}:{n}"
  | .outOfRange => s!"O:{code}"
  | .runtime _ n => s!"R:{code}:{n}"
  | .handed x => s!"H:{code}:{flag (decide (x = m))}"

/-- The capacity rule of the owned Rust header: exact, or the first field that does not fit. This is
the one result here that the specification does not define. -/
def ownedAt (t p : Nat) (a : UAttributes) : String :=
  if a.token.any fun s => t < s.utf8ByteSize then "T"
  else if a.traceparent.any fun s => p < s.utf8ByteSize then "P" else "O"

def ownershipBlock (tag : String) : String :=
  ",".intercalate (tag :: List.replicate 26 (if tag == "O" then "1" else "na"))

def headerFields (a : UAttributes) : String :=
  let uri (o : Option UUri) := (o.map fieldsOf).getD "-"
  let i (o : Option UUID) := optional (fun u => u.text) o
  s!"{(descriptor a.kind).1.toInt}|{i a.id}|{uri a.source}|{uri a.sink}|{a.priority.toInt}|" ++
    s!"{a.ttl.val}|{i a.requestId}"

def priorityOf (n : Nat) : UPriority :=
  [.unspecified, .cs0, .cs1, .cs2, .cs3, .cs4, .cs5, .cs6].getD n .unspecified

/-- `(out, branch)` of one message row. -/
def runAttributes (op : String) (a : List String) : String × String :=
  let n (i : Nat) := (a.getD i "0").toNat!
  match op with
  | "ak" =>
    let raw := Int32.ofInt (a.getD 0 "0").toInt!
    let wide := n 1
    let k := match kind? raw with
      | some k => s!"{(descriptor k).1.toInt}:{(descriptor k).2.getD "-"}"
      | none => "none"
    let known := priorityInDomain raw
    let p := if known then
        let c := priorityOf raw.toInt.toNat
        let o := if c == .unspecified then none else some c
        s!"{c.rank}:{(Int32.ofNat c.rank).toInt}:{flag c.isRpcEligible}:{(originatePriority o).toInt}:" ++
          Oracle.orderName (compare c.rank (priorityOf (wide % 8)).rank)
      else "none"
    let cls := if h : wide < 65536 then
        match Registry.encodingClass ⟨wide, h⟩ with
        | .contract => "contract"
        | .registry => "registry"
        | .reserved => "reserved"
        | .privateUse => "private"
      else "none"
    let e := if wide < 65536 then s!"{wide}:{cls}" else "none"
    (s!"{k},{p},{e},{(effectivePriority raw).toInt}",
      s!"{if (kind? raw).isSome then "kind" else if known then "class" else "none"}-{cls}")
  | "at" =>
    let t := traceText (n 0)
    let known := traceValueWithPolicy knownPrefixPolicy t
    let strict := traceValueWithPolicy nonEmptyExtensionPolicy t
    (s!"{flag known},{flag strict},{flag (traceValueOptional knownPrefixPolicy t)}," ++
        s!"{flag (traceValueOptional nonEmptyExtensionPolicy t)},1,1,1,{flag known},{flag strict}",
      if t.isEmpty then "empty" else if !known then "refused" else if !strict then "bare-extension"
      else if t.length > 55 then "extension" else "plain")
  | "ao" =>
    let text (off len : Nat) : Option String :=
      if n 2 / off % 2 == 0 then some (String.ofList (List.replicate len 'x')) else none
    let h : UAttributes := { kind := .unspecified, token := text 1 (n 0), traceparent := text 2 (n 1) }
    let out := [ownedAt 0 0 h, ownedAt 1 55 h, ownedAt 64 128 h, ownedAt 2048 300 h]
    (",".intercalate (out.map ownershipBlock), if out.contains "T" && out.contains "P" then "both" else if out.contains "T" then "token"
      else if out.contains "P" then "trace" else "fits")
  | "av" =>
    let h := change (change (template (n 0 % 5)) (n 1) (n 2)) (n 3) (n 4)
    let present := n 5 % 2 == 1
    let h := { h with encoding := if present != (n 5 / 2 % 2 == 1) then some (Fin.ofNat _ (n 4)) else none }
    let policy : TraceExtensionPolicy := if n 6 == 1 then nonEmptyExtensionPolicy else knownPrefixPolicy
    let m : UMessage := ⟨if n 5 / 4 % 2 == 0 then some h else none, if present then some [1, 2, 3] else none⟩
    let why (q : TraceExtensionPolicy) := if m.attributes.isSome then reason q h present else "MissingAttributes"
    let (early, inside, failure) := (refusalOf (n 7) (n 4), n 6 != 2, refusalOf (n 8) (n 2))
    let r := reason policy h present
    (s!"{r},{reason knownPrefixPolicy h present},{flag (validWith policy h present)},{flag (valid h present)}," ++
        s!"{why policy},{why knownPrefixPolicy},{flag (canSendWith policy m)},{flag (canSend m)}," ++
        s!"{decision (why policy) m (sendWith policy m early inside failure)}," ++
        s!"{decision (why knownPrefixPolicy) m (send m early inside failure)},{ownershipBlock (ownedAt 64 128 h)}",
      s!"{n 0 % 5}-{r}")
  | "ac" =>
    let (from', to) := (addressOf (n 1), addressOf (n 2))
    let i := uuidOf (n 3)
    let ttl : Scalar32 := Fin.ofNat _ (n 4)
    let role (u : UUri) := s!"{topicReason u}/{methodReason u}/{replyReason u}"
    let request : UAttributes :=
      { kind := (kind? (Int32.ofNat (n 5 % 5))).getD .unspecified, id := some (uuidOf (n 3 / 64)),
        source := some from', sink := some to, priority := Int32.ofNat (4 + n 5 / 5 % 4), ttl := ttl,
        token := some "t", encoding := some 3 }
    let built : Option UAttributes := match n 0 % 4 with
      | 0 => if topicReason from' == "ok" then some { kind := .publish, id := some i, source := some from' } else none
      | 1 => if topicReason from' == "ok" && replyReason to == "ok" then
          some { kind := .notification, id := some i, source := some from', sink := some to } else none
      | 2 => if replyReason from' == "ok" && methodReason to == "ok" then
          some { kind := .request, id := some i, source := some from', sink := some to,
                 priority := originatePriority none, ttl := ttl } else none
      | _ => some { kind := .response, id := some i, source := request.sink, sink := request.source,
                    requestId := request.id, priority := request.priority, ttl := request.ttl }
    let before := if n 0 % 4 != 3 then "ok" else if request.kind != .request then "NotRequest"
      else reason knownPrefixPolicy request true
    let (shown, branch) := match built with
      | none => ("no-role", "no-role")
      | some h =>
        let r := if before == "ok" then reason knownPrefixPolicy h false else before
        if r == "ok" then (headerFields h ++ flag (valid h false), "ok") else (r, r)
    (s!"{role from'},{role to},{shown}", s!"{n 0 % 4}-{branch}")
  | "aq" =>
    let side (k : Nat) : UAttributes :=
      { change (template (n 0 % 5)) (n k) (n (k + 1)) with
        encoding := if n 5 / 2 ^ (k / 3) % 2 == 1 then some (Fin.ofNat _ (n (k + 1) % 2)) else none }
    let same := decide (side 1 = side 3)
    (s!"{flag same},{flag same},{flag same},{flag same},1,1", if same then "eq" else "ne")
  | _ => ("invalid-op", "invalid-op")

end OracleAttributes

namespace OracleTransport
open UPProtocol.Transport UPProtocol.Transport.ZeroCopy

def transportOps : List String := ["tf", "ts", "th", "tx", "tr", "td", "tz", "te", "tg"]
def flag (b : Bool) : String := if b then "1" else "0"
/-- `0` is an absent payload, and `n + 1` one of `n` bytes. -/
def optional (n : Nat) : Option Nat := if n == 0 then none else some (n - 1)
def codeText (c : UCode) : String := toString c.toNat

/-- The header of every frame in a script: a valid Publish. -/
def publication : Message :=
  { id := ⟨0x0190000000007abc, 0x8000000000000001⟩, kind := .publish, source := ⟨"", 0x10AB, 1, 1, 0x8001⟩ }

/-- One zero-copy route of `slots` slots of eight bytes, pulled by one receiver. -/
def handle? (slots : Nat) (fixed : Bool) : Option Handle :=
  admitRoute { number := 0, source := publication.source, storage := .zeroCopy, maxBytes := 8, slots,
               depth := 4, fixed } { storage := .zeroCopy }

def shownPayload : Option Bytes → String × String
  | none => ("absent", "absent")
  | some [] => ("empty", "empty")
  | some bs => (Oracle.hexOf bs, "bytes")

structure State where
  pool : Pool
  /-- Granted keys with the requested length, oldest first. -/
  writers : List (Key × Option Nat) := []
  loans : List Ticket := []
  spent : Option Key := none

/-- A grant whose slot is zeroed, as the binding hands it out. On a bounded route the unused suffix
stays with the binding. -/
def reserve (h : Handle) (p : Pool) (len : Option Nat) (header : Message := publication) :
    Except UCode (Key × Pool) := do
  let requested := len.getD 0
  let (k, p) ← grant h p requested { header with encoding := len.map fun _ => 1 }
  let zeroed := do
    let p ← edit h p k (.write (List.replicate requested 0))
    let p ← if h.route.fixed then some p else edit h p k (.shortenTo requested)
    edit h p k .initializeTail
  match zeroed with
  | some p => return (k, p)
  | none => throw .internal

/-- Record the written length and submit. A refused length gives the slot back, because a commit
consumes its reservation. -/
def commit (h : Handle) (p : Pool) (k : Key) (written : Option Nat) : UCode × Pool :=
  match lookup h p k with
  | some (.writer w) =>
    let (c, _) := record w written
    if p.port.closed || c == .ok then
      submit h ((edit h p k (.length written)).getD p) k h.route.number .normal
    else (c, (giveBack h p k).getD p)
  | _ => (.failedPrecondition, p)

def giveBackLoan (h : Handle) (p : Pool) (t : Ticket) : Option Pool := do
  let port ← drop h p.port t
  let port ← cleanup port t
  return reconcile p port

def keyText (k : Key) : String := s!"{k.index}.{k.generation - 1}"

/-- One step: its outcome and label, or `none` when it does not apply. -/
def step (h : Handle) (s : State) (op arg : Nat) : Option (State × String × String) :=
  let writer (i : Nat) := s.writers[i % s.writers.length]?
  let loan := s.loans[arg % s.loans.length]?
  match op with
  | 0 =>
    let len := optional (arg % 11)
    match reserve h s.pool len with
    | .ok (k, p) => some ({ s with pool := p, writers := s.writers ++ [(k, len)] }, keyText k, "reserve-0")
    | .error c => some (s, codeText c, s!"reserve-{codeText c}")
  | 1 => (writer arg).map fun (k, len) =>
    let n := len.getD 0
    let bs := (List.range n).map fun i => UInt8.ofNat (arg + 1 + i)
    let p := do edit h (← edit h s.pool k (.write bs)) k .initializeTail
    ({ s with pool := p.getD s.pool }, if p.isSome then toString n else "refused", "write")
  | 2 => (writer (arg % 4)).map fun (k, len) =>
    let written := match arg / 4, len with
      | 4, some (n + 1) => some n
      | 5, some n => some (n + 1)
      | 6, some _ => none
      | 7, _ => some 0
      | _, len => len
    let (c, p) := commit h s.pool k written
    ({ s with pool := p, writers := s.writers.erase (k, len), spent := some k }, codeText c,
      s!"commit-{codeText c}")
  | 3 => (writer arg).map fun (k, len) =>
    let p := giveBack h s.pool k
    let c := if p.isSome then "0" else codeText .failedPrecondition
    ({ s with pool := p.getD s.pool, writers := s.writers.erase (k, len), spent := some k }, c, s!"abort-{c}")
  | 4 => match takeNext h s.pool.port 0 false with
    | .ok (some t, port) =>
      some ({ s with pool := { s.pool with port }, loans := s.loans ++ [t] }, keyText t.key, "receive-frame")
    | .ok (none, _) => some (s, "empty", "receive-empty")
    | .error c => some (s, codeText c, s!"receive-{codeText c}")
  | 5 => loan.map fun t => match read h s.pool t with
    | some m => let (text, label) := shownPayload m.payload; (s, text, s!"view-{label}")
    | none => (s, "refused", "view-refused")
  | 6 => loan.map fun t =>
    let p := giveBackLoan h s.pool t
    let c := if p.isSome then "0" else codeText .failedPrecondition
    ({ s with pool := p.getD s.pool, loans := s.loans.erase t }, c, s!"return-{c}")
  | _ =>
    if arg == 31 then
      let p := close s.pool
      some ({ s with pool := p.getD s.pool }, if p.isSome then "0" else "refused", "close")
    else
      -- The last spent key again, and then a live one's numbers from another route.
      let tryKey (k : Key) := if (giveBack h s.pool k).isSome then "0" else codeText .failedPrecondition
      let again := (s.spent.map tryKey).getD "-"
      ((s.writers.head?.map Prod.fst).or s.spent).map fun k =>
        (s, again ++ tryKey { k with route := k.route + 1 }, "stale")

/-- Receive, read and return everything that is still queued. -/
def drainAll (h : Handle) : Nat → Pool → List String → Pool × List String
  | 0, p, acc => (p, acc)
  | n + 1, p, acc => match takeNext h p.port 0 false with
    | .ok (some t, port) =>
      let p := { p with port }
      let text := match read h p t with | some m => (shownPayload m.payload).1 | none => "refused"
      drainAll h n ((giveBackLoan h p t).getD p) (acc ++ [text])
    | .ok (none, _) => (p, acc)
    | .error c => (p, acc ++ [codeText c])

def runScript (h : Handle) (words : List Nat) : String × String :=
  match initial h with
  | none => ("no-pool", "no-pool")
  | some pool =>
    let bytes := words.flatMap fun w => (List.range 8).map fun i => w / 256 ^ (7 - i) % 256
    let (s, out, branch) := bytes.foldl (init := (({ pool } : State), ([] : List String), "none"))
      fun (s, out, branch) b => match step h s (b % 8) (b / 8) with
        | some (s, text, label) => (s, out ++ [text], label)
        | none => (s, out, branch)
    let (p, rest) := drainAll h 8 s.pool []
    let all := out ++ [s!"free{freeCount h s.pool}"] ++ rest ++ [s!"free{freeCount h p}"]
    (";".intercalate all, branch)

/-- `Message.bodyValid` for an encoding and a payload of `len` bytes, at most a few. -/
def bodyOk (encoding len : Option Nat) : Bool :=
  ({ publication with encoding, payload := len.map fun n => List.replicate n 0 } : Message).bodyValid

-- basics/uattributes_uuid_validation.feature SHA-256 6c274bc222a204ffda8085b47744dab7779a67436b0af890cda86b66916c73a9
def headerIds : List String := [
    "00000000-0001-0000-8000-0000000000ab",
    "00000000-0001-1000-8000-0000000000ab",
    "00000000-0001-2000-8000-0000000000ab",
    "00000000-0001-3000-8000-0000000000ab",
    "00000000-0001-4000-8000-0000000000ab",
    "00000000-0001-5000-8000-0000000000ab",
    "00000000-0001-6000-8000-0000000000ab",
    "00000000-0001-8000-8000-0000000000ab",
    "00000000-0001-9000-8000-0000000000ab",
    "00000000-0001-a000-8000-0000000000ab",
    "00000000-0001-b000-8000-0000000000ab",
    "00000000-0001-c000-8000-0000000000ab",
    "00000000-0001-d000-8000-0000000000ab",
    "00000000-0001-e000-8000-0000000000ab",
    "00000000-0001-f000-8000-0000000000ab",
    "00000000-0001-7000-0000-0000000000ab",
    "00000000-0001-7000-4000-0000000000ab",
    "00000000-0001-7000-c000-0000000000ab",
    "00000000-0001-7000-8000-0000000000ab"]

/-- Use the one-slot grant, edit, submit and receive operations. For length-only
owned reservation the slot initially has the corrected header as a placeholder.
No attributes are exposed by that reservation. Credit for the held grant stays
charged while the rejected header is corrected. -/
def transmit (idx path presence : Nat) : String × String := _root_.Id.run do
  let some id := UUID.parse? (headerIds.getD idx "") | return ("bad-uuid", "error")
  let some controlId := UUID.parse? (headerIds.getD 18 "") | return ("bad-control", "error")
  let some h := handle? 1 false | return ("no-route", "error")
  let some base := initial h | return ("no-pool", "error")
  let payload : Option Bytes := if presence == 0 then none else if presence == 1 then some [] else some [65]
  let len := payload.map List.length
  let a : UAttributes := { kind := .publish, source := some ⟨"", 0x10AB, 1, 1, 0x8001⟩, id := some id,
                            encoding := payload.map fun _ => 1 }
  let why := OracleAttributes.reason knownPrefixPolicy a payload.isSome
  let accepted := valid a payload.isSome
  let decision := send ⟨some a, payload⟩ none true none
  let corrected := { a with id := some controlId }
  let retry := send ⟨some corrected, payload⟩ none true none
  if (decision.code == .ok) != accepted || retry.code != .ok then return ("inconsistent", "error")
  let raw := { publication with id := ⟨UInt64.ofNat id.msb.val, UInt64.ofNat id.lsb.val⟩,
                                encoding := payload.map fun _ => 1, payload }
  if raw.valid != accepted then return ("inconsistent", "error")
  let chosen := if accepted then id else controlId
  let msg := { publication with id := ⟨UInt64.ofNat chosen.msb.val, UInt64.ofNat chosen.lsb.val⟩,
                                encoding := payload.map fun _ => 1 }
  let .ok (key, held) := grant h base (len.getD 0) msg | return ("no-grant", "error")
  let prepared := do
    let p ← edit h held key (.write (payload.getD []))
    let p ← edit h p key (.shortenTo (len.getD 0))
    edit h p key .initializeTail
  let some staged := prepared | return ("write-error", "error")
  let (code, published) := commit h staged key len
  if code != .ok then return ("commit-error", "error")
  let (returned, got) := drainAll h 1 published []
  if got != [(shownPayload payload).1] then return ("delivery-error", "error")
  let owned := path == 3
  let before := if owned then held else base
  let after := if accepted then published else before
  let exposure := if accepted || path == 2 then "na" else "N"
  let retryDelivered := if accepted then "na" else flag (got.length == 1)
  let branch := if id.version != 7 then "version" else if !id.isV7 then "variant" else "valid"
  let out := s!"1,{id.version},{id.variant},{flag id.isV7},{flag (bodyOk (len.map fun _ => 1) len)},{why}," ++
    s!"{codeText decision.code},{exposure},{flag (owned && !accepted)},{freeCount h before},{freeCount h after}," ++
    s!"{flag (!accepted)},{(after.port.queue 0).length},{retryDelivered},{freeCount h returned}"
  return (out, s!"{path}-{presence}-{branch}")

/-- A public name carries the caller's capacity claim, never the private grant. -/
inductive WriterOffer where
  | issued (capacity : Nat)
  | granted

def checkedWriter (path : Nat) (offer : WriterOffer) : String × String := _root_.Id.run do
  let some h := handle? 1 false | return ("no-route","error")
  let some initialPool := initial h | return ("no-pool","error")
  let len := if path == 6 then none else if path == 7 then some 0 else some 8
  -- Owned setup has no visible header. Use the eventual handoff header as its placeholder.
  let header := if path == 3 then { publication with id := ⟨0x0190000000007abc, 0x8000000000000002⟩ }
    else publication
  let .ok (k, granted) := reserve h initialPool len header | return ("no-grant","error")
  let bytes : Bytes := if path < 6 then [111,114,105,103,105,110,97,108] else []
  let some written := edit h granted k (.write bytes) | return ("no-write","error")
  let some p := (if path == 4 then close written else some written) | return ("no-close","error")
  let some (.writer w) := lookup h p k | return ("no-writer","error")
  let (hasGrant, cap) := match offer with
    | .issued claim => (false, claim)
    | .granted => (true, w.requested)
  -- Positive controls consume the real grant. Closed submission gives it back.
  if hasGrant && 1 ≤ path && path ≤ 4 then
    let (code, q) := if path == 2 then
        match giveBack h p k with
        | some q => (UCode.ok, q)
        | none => (.failedPrecondition, p)
      else if path == 3 then
        match edit h p k (.write [114,101,112,108,97,99,101,100]) with
        | some filled => commit h filled k (some 8)
        | none => (.internal, p)
      else commit h p k (some 4)
    let (after, got) := drainAll h 1 q []
    return (s!"{codeText code},{freeCount h q},{got.headD "-"},{freeCount h after}",s!"{path}-{cap}")
  let metadataBound := path != 3 && path != 6 && path != 7
  let handoff := path == 3 || path ≥ 5
  let supplied := path != 7
  let code : UCode := if !hasGrant || cap != w.requested || (handoff && metadataBound) then .failedPrecondition
    else if handoff && len.isSome != supplied then .invalidArgument else .ok
  -- The accepted control is a read-only slot lookup. Every other case refuses
  -- before publication, and a refused handoff must return the offered ticket.
  let unexposed := p.port.tickets.isEmpty
  let kept := !handoff || (code != .ok && (lookup h p k).isSome)
  let unchanged := freeCount h p == 0 && w.sample.message.bytes == bytes &&
    w.requested == len.getD 0 && p.port.tickets == written.port.tickets
  let (recovered,after) := if path == 5 then
      let (c,q) := commit h p k (some 8)
      let (r,got) := drainAll h 1 q []
      (c == .ok && got == [Oracle.hexOf bytes] && w.sample.message.id == publication.id,r)
    else
      let returned := giveBack h p k
      (returned.isSome,returned.getD p)
  let out := s!"{codeText code},{flag unexposed},{flag kept},{flag unchanged},{flag recovered},{freeCount h after}"
  return (out,s!"{path}-{cap}")

/-- The signed status is open. Only a canonical success is excluded. -/
def refusalCase (raw : Int32) (uncertain live : Bool) : String × String :=
  let code := if 0 ≤ raw.toInt then UCode.ofNat? raw.toInt.toNat else none
  let success := decide (code = some .ok)
  let commit := if success then "-" else s!"{raw.toInt}:1"
  let handoff := if success || (uncertain && live) then "-:1" else s!"{raw.toInt}:1:1"
  (s!"{commit},{handoff}", flag success ++ flag uncertain ++ flag live)

/-- Keep the ticket in the port until a sufficiently large output is available. -/
def deliveryCase (room : Nat) : String × String := _root_.Id.run do
  let some h := handle? 1 false | return ("no-route","error")
  let some base := initial h | return ("no-pool","error")
  let .ok (k, granted) := reserve h base (some 4) | return ("no-grant","error")
  let some written := edit h granted k (.write [97,98,99,100]) | return ("no-write","error")
  let (.ok, ready) := commit h written k (some 4) | return ("no-commit","error")
  let .ok (some t, port) := takeNext h ready.port 0 false | return ("no-frame","error")
  let held := { ready with port }
  let some m := read h held t | return ("no-view","error")
  let short := decide (room < m.bytes.length)
  let code := if short then codeText .resourceExhausted else "0"
  let intact := !short || (freeCount h held == 0 && (read h held t).isSome)
  let some after := giveBackLoan h held t | return ("no-return","error")
  let delivered := m.id == publication.id && m.bytes.length == 4
  return (s!"{code},{flag intact},{flag delivered},{Oracle.hexOf m.bytes},{freeCount h after}",
    if short then "retry" else "fits")

def fixedCase (written : Nat) : String × String :=
  let route : Route := { number := 0, source := publication.source, storage := .zeroCopy,
                         maxBytes := 64, fixed := true }
  let slot : Slot := { requested := 48, extent := route.maxBytes, length := some written
                       sample := { message := { publication with payload := some (List.replicate 64 0) } } }
  let result := if exactSize route slot then "0,0" else codeText .invalidArgument ++ ",1"
  (s!"{slot.requested},{result}", toString written)

/-- Vary source, sink presence and sink identity independently on a valid,
absent-body Publish. A refused submission must leave its vacancy available. -/
def endpointCase (n : Nat) : String × String := _root_.Id.run do
  let first := authorityOnly "first"
  let bound := if n ≥ 3 then some first else none
  let src := if n == 1 then { publication.source with resource := 0x8002 } else publication.source
  let dst := if n == 2 || n == 3 then some first else if n == 5 then some (authorityOnly "second") else none
  let message := { publication with source := src, sink := dst }
  let some h := admitRoute { number := 0, source := publication.source, sink := bound, storage := .zeroCopy, maxBytes := 8, slots := 1, depth := 4 } { storage := .zeroCopy }
    | return ("no-route","error")
  let some p := initial h | return ("no-pool","error")
  let .ok (k,g) := grant h p 0 message | return ("no-grant","error")
  let some z := edit h g k (.write []) | return ("no-write","error")
  let some z := edit h z k (.shortenTo 0) | return ("no-shorten","error")
  let some z := edit h z k .initializeTail | return ("no-tail","error")
  let (status,after) := commit h z k none
  let delivered := !after.port.tickets.isEmpty
  let (drained,_) := drainAll h 1 after []
  let intact := h.route.accepts message == delivered && (delivered || freeCount h after == 1)
  let row := s!"{codeText status},{freeCount h after},{flag delivered},{flag intact},{freeCount h drained}"
  return (",".intercalate [row,row,row],toString n)

def runTransport (op : String) (args : List String) : String × String :=
  let n (i : Nat) := (args.getD i "0").toNat!
  match op with
  | "tf" =>
    let align := alignmentOk (n 0) && n 0 ≤ 4096
    let (reserved, written) := (optional (n 1), optional (n 2))
    let route : Route := { number := 0, source := publication.source, storage := .zeroCopy,
                           maxBytes := reserved.getD 0, fixed := n 3 == 1 }
    let slot : Slot := { requested := route.maxBytes, extent := route.maxBytes, length := written
                         sample := { message := { publication with
                           payload := some (List.replicate route.maxBytes 0) } } }
    let admits := reserved.isSome == written.isSome && exactSize route slot
    let body := bodyOk (optional (n 4)) reserved
    let described := if body then (match reserved with | none => "absent" | some len => toString len)
      else codeText .invalidArgument ++ "!"
    let finalLen := if admits then written else reserved
    let finalText := (finalLen.map toString).getD "absent"
    let recorded := if body then s!"{flag admits},{finalText}" else "na,na"
    (s!"{flag align},{flag admits},{described},{recorded}", flag align ++ flag admits ++ flag body)
  | "tr" => refusalCase (Int32.ofInt (args.getD 0 "0").toInt!) (n 1 == 1) (n 2 == 1)
  | "td" => deliveryCase (n 0)
  | "te" => endpointCase (n 0)
  | "tz" => fixedCase (n 0)
  | "tx" =>
    let path := n 0
    let offer := if (path == 0 && n 1 == 8) || path ≥ 5 then WriterOffer.granted else .issued (n 1)
    checkedWriter path offer
  | "tg" => checkedWriter (n 0) .granted
  | "th" => transmit (n 0) (n 1) (n 2)
  | "ts" => match handle? (n 0) (n 1 == 1) with
    | some h => runScript h ((args.drop 3).map (·.toNat!))
    | none => ("no-route", "no-route")
  | _ => ("invalid-op", "invalid-op")

end OracleTransport

/-- Coverage label, computed exactly as `uvh_branch` in `runner.rs`. -/
def uvhBranch (op : String) (args : List String) (out : String) : String :=
  let f := out.splitOn ","
  let field (i : Nat) := f.getD i ""
  if Oracle.uuidOps.contains op then Oracle.uuidBranch op args out else
  if out == "none" then "none" else
  match op with
  | "ucode" => field 2
  | "scode" => if field 1 == "none" then "open" else "canonical"
  | "scodemsg" | "ssuccess" | "sraw" | "sdet" =>
    let cls := if field 3 == "none" then "absent" else if field 3 == "-" then "empty" else "text"
    s!"{field 6}-{cls}"
  | "seq" =>
    if out == "10" then "eq" else if out != "01" then "inconsistent" else
    let x := Oracle.statusOf (Oracle.pick Oracle.statuses (args.getD 0 ""))
    let y := Oracle.statusOf (Oracle.pick Oracle.statuses (args.getD 1 ""))
    if x.code != y.code then "ne-code"
    else if x.message.isSome != y.message.isSome then "ne-presence"
    else if x.message != y.message then "ne-message"
    else if x.details.length != y.details.length then "ne-dlen"
    else "ne-dbytes"
  | _ =>
    let head := ((out.splitOn ",").headD "" |>.splitOn " ").headD ""
    if ["InvalidDigit", "InvalidLength", "NibbleOutOfRange", "OutputTooSmall", "none"].contains head
    then head else "value"

partial def uvhLoop (inp : IO.FS.Stream) (out : IO.FS.Stream) : IO Unit := do
  let line ← inp.getLine
  if line.isEmpty then return
  let f : List String := (line.replace "\n" "").splitOn "\t"
  if OracleUri.uriOps.contains f[1]! then
    let (r, b) := OracleUri.runUri f[1]! (f.drop 2)
    out.putStrLn s!"{f[0]!}\t{f[1]!}\tout={r}\tbranch={b}"
  else if OracleAttributes.attributeOps.contains f[1]! then
    let (r, b) := OracleAttributes.runAttributes f[1]! (f.drop 2)
    out.putStrLn s!"{f[0]!}\t{f[1]!}\tout={r}\tbranch={b}"
  else if OracleTransport.transportOps.contains f[1]! then
    let (r, b) := OracleTransport.runTransport f[1]! (f.drop 2)
    out.putStrLn s!"{f[0]!}\t{f[1]!}\tout={r}\tbranch={b}"
  else
    let r := Oracle.run (" ".intercalate (f.drop 1))
    out.putStrLn s!"{f[0]!}\t{f[1]!}\tout={if r.isEmpty then "-" else r}\tbranch={uvhBranch f[1]! (f.drop 2) r}"
  uvhLoop inp out

def main : IO Unit := do uvhLoop (← IO.getStdin) (← IO.getStdout)
