-- SPDX-License-Identifier: Apache-2.0
import UPProtocol.Spec.Basics.Status
import UPProtocol.Spec.Basics.Hex
import UPProtocol.Spec.Basics.Proto

/-! Direct evaluation of the pinned `up-spec-lean4` specification (`695061f`). Neither Aeneas nor any Rust model is
imported. Only the domain `UStatus` structure, `UStatus.ucode?` and `ofUCode` are used from
`Basics/Proto.lean`; no wire function is evaluated. -/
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

def run (line : String) : String :=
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

end Oracle

/-- Coverage label, computed exactly as `uvh_branch` in `runner.rs`. -/
def uvhBranch (op : String) (args : List String) (out : String) : String :=
  let f := out.splitOn ","
  let field (i : Nat) := f.getD i ""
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
