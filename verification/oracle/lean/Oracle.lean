-- SPDX-License-Identifier: Apache-2.0
import UPProtocol.Spec.Basics.Status
import UPProtocol.Spec.Basics.Hex
import UPProtocol.Spec.Basics.Proto
import UPProtocol.Spec.Basics.UUID

/-! Direct evaluation of the pinned `up-spec-lean4` specification (`695061f`). Neither Aeneas nor any Rust model is
imported. Only the domain `UStatus` structure, `UStatus.ucode?` and `ofUCode` are used from
`Basics/Proto.lean`; no wire function is evaluated. UUIDs use `Basics/UUID.lean` only:
`UUID.{timestamp, version, variant, isV7, key, expired, text, parse?}`, `V7.{pack, next?}`, `issue?`
and `commit`. The spec has `Option` refusals only; the oracle names the refusal the Rust API reports
first and checks that every named refusal is a spec refusal. -/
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
    s!"{id.timestamp},{id.version},{id.variant},{flag id.isV7},{id.key},{id.text}," ++
      s!"{String.ofList (Hex.digits true 32 id.key)},{id.msb.val},{id.lsb.val}," ++
      s!"{flag (UUID.parse? id.text == some id)}"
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
  let r := Oracle.run (" ".intercalate (f.drop 1))
  out.putStrLn s!"{f[0]!}\t{f[1]!}\tout={if r.isEmpty then "-" else r}\tbranch={uvhBranch f[1]! (f.drop 2) r}"
  uvhLoop inp out

def main : IO Unit := do uvhLoop (← IO.getStdin) (← IO.getStdout)
