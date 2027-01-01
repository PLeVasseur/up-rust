-- SPDX-License-Identifier: Apache-2.0
import UPProtocol.Spec.Basics.Hex
import UPProtocol.Spec.Basics.Status
import UPProtocol.Spec.Basics.UUID
import UPProtocol.Spec.Basics.UUri
import UPProtocol.Spec.Basics.UAttributes
import UPProtocol.Spec.Basics.Registry
import UPProtocol.Spec.Safety.Deadlines

/-!
# Executable Lean 4 DRT Oracle (`up-core-drt`)

Standalone `lake exe` target outside `UpCoreAllProofs` (zero `IO` in proof modules).
Reads deterministic test vectors on stdin and emits one verdict line per vector computed directly
from live `UPProtocol.Spec.Basics.{Hex,Status,UUID,UUri,UAttributes,Registry}` and
`UPProtocol.Spec.Safety.Deadlines` (`up-spec-lean4` `v0.12.1`).
-/

open UPProtocol UPProtocol.Basics UPProtocol.Platform

namespace UpCoreDrt

private def u64Max : Nat := 18446744073709551615
private def unixMsLimit : Nat := 2 ^ 48
private def entropyLimit : Nat := 2 ^ 62

private def bStr (b : Bool) : String := if b then "1" else "0"

private def parseNat (tok : String) : Except String Nat :=
  match tok.toNat? with
  | some n => .ok n
  | none => .error s!"invalid nat: {tok}"

private def parseBool (tok : String) : Except String Bool :=
  match tok with
  | "0" => .ok false
  | "1" => .ok true
  | _ => .error s!"invalid bool: {tok}"

private def parseOptNat (tok : String) : Except String (Option Nat) :=
  if tok == "-" then .ok none else (parseNat tok).map some

private def parseInt32 (tok : String) : Except String Int32 :=
  match tok.toInt? with
  | some n =>
    if -2147483648 ≤ n ∧ n ≤ 2147483647 then .ok (Int32.ofInt n)
    else .error s!"i32 out of range: {tok}"
  | none => .error s!"invalid i32: {tok}"

private def parseOptInt32 (tok : String) : Except String (Option Int32) :=
  if tok == "-" then .ok none else (parseInt32 tok).map some

private def hexDigitVal (c : Char) : Option Nat :=
  if '0' ≤ c && c ≤ '9' then some (c.toNat - '0'.toNat)
  else if 'a' ≤ c && c ≤ 'f' then some (c.toNat - 'a'.toNat + 10)
  else if 'A' ≤ c && c ≤ 'F' then some (c.toNat - 'A'.toNat + 10)
  else none

private def parseHexBytes (tok : String) : Except String (List UInt8) := do
  if tok == "-" then return []
  let cs := tok.toList
  if cs.length % 2 != 0 then throw s!"odd hex byte string length: {tok}"
  let rec go : List Char → Except String (List UInt8)
    | [] => .ok []
    | hi :: lo :: rest => do
      let h ← match hexDigitVal hi with
        | some v => .ok v
        | none => .error s!"invalid hex char: {hi}"
      let l ← match hexDigitVal lo with
        | some v => .ok v
        | none => .error s!"invalid hex char: {lo}"
      let tail ← go rest
      .ok (UInt8.ofNat (h * 16 + l) :: tail)
    | _ => .error s!"odd hex byte string length: {tok}"
  go cs

private def bytesToUtf8? (bs : List UInt8) : Option String :=
  String.fromUTF8? (ByteArray.mk bs.toArray)

private def parseOptPriority (tok : String) : Except String (Option UPriority) := do
  if tok == "-" then return none
  match ← parseNat tok with
  | 1 => .ok (some .cs0)
  | 2 => .ok (some .cs1)
  | 3 => .ok (some .cs2)
  | 4 => .ok (some .cs3)
  | 5 => .ok (some .cs4)
  | 6 => .ok (some .cs5)
  | 7 => .ok (some .cs6)
  | n => .error s!"invalid priority class: {n}"

private def evalHex (tokens : Array String) : Except String String := do
  if tokens.size != 9 then throw s!"hex: expected 9 tokens, got {tokens.size}"
  let id := tokens[1]!
  let nib ← parseNat tokens[2]!
  let byte ← parseNat tokens[3]!
  let u16Val ← parseNat tokens[4]!
  let b0 ← parseNat tokens[5]!
  let b1 ← parseNat tokens[6]!
  let u16Bytes ← parseHexBytes tokens[7]!
  let u32Bytes ← parseHexBytes tokens[8]!
  let nibRes : String :=
    if h : nib < 16 then
      let nl := Hex.digit true ⟨nib, h⟩
      let nu := Hex.digit false ⟨nib, h⟩
      s!"{nl.toNat}:{nu.toNat}"
    else "err"
  let bl := String.ofList (Hex.digits true 2 byte)
  let bu := String.ofList (Hex.digits false 2 byte)
  let sh := String.ofList (Hex.short u16Val)
  let sw := Hex.width u16Val
  let c0 := Char.ofNat b0
  let c1 := Char.ofNat b1
  let dn := if c0.isHexDigit then toString (Hex.value c0) else "err"
  let db := match Hex.read? 2 [c0, c1] with
    | some v => toString v
    | none => "err"
  let du16 := match Hex.read? 4 (u16Bytes.map fun b => Char.ofNat b.toNat) with
    | some v => toString v
    | none => "err"
  let du32 := match Hex.read? 8 (u32Bytes.map fun b => Char.ofNat b.toNat) with
    | some v => toString v
    | none => "err"
  return s!"hex {id} {nibRes} {bl} {bu} {sh}:{sw} {dn} {db} {du16} {du32}"

private def evalStatus (tokens : Array String) : Except String String := do
  if tokens.size != 7 then throw s!"status: expected 7 tokens, got {tokens.size}"
  let id := tokens[1]!
  let rawCode ← parseInt32 tokens[2]!
  let prioRaw ← parseInt32 tokens[3]!
  let optPrio ← parseOptPriority tokens[4]!
  let kindRaw ← parseInt32 tokens[5]!
  let encU32 ← parseNat tokens[6]!
  let st : UStatus := ⟨rawCode, none, []⟩
  let stOk := bStr (st.code == 0)
  let ucodeStr := match st.ucode? with
    | none => "none"
    | some c => s!"{c.toNat}:{bStr (ofUCode c == st.code)}"
  let refStr := match st.ucode?.bind refusal? with
    | none => "none"
    | some r => toString r.val.toNat
  let nzStr := if st.code == 0 then "none" else toString st.code.toInt
  let pDom := bStr (priorityInDomain prioRaw)
  let pRpc := bStr (rpcPriority prioRaw)
  let pEff := toString (effectivePriority prioRaw).toInt
  let pOrig := toString (originatePriority optPrio).toInt
  let pGuide := match optPrio with
    | none => "na"
    | some p => s!"{bStr (priorityGuide p).isSome}:{bStr p.isRpcEligible}"
  let kStr := match kind? kindRaw with
    | none => "none"
    | some k =>
      let (tag, ce) := descriptor k
      s!"{tag.toInt}:{ce.getD "none"}"
  let encStr := match mergeEncoding? [Fin.ofNat _ encU32] with
    | none => "none"
    | some id16 =>
      let cls := match Registry.encodingClass id16 with
        | .contract => "contract"
        | .registry => "registry"
        | .reserved => "reserved"
        | .privateUse => "private_use"
      s!"{id16.val}:{cls}"
  return s!"status {id} {stOk} {ucodeStr} {refStr} {nzStr} {pDom} {pRpc} {pEff} {pOrig} {pGuide} {kStr} {encStr}"

private def evalUuid (tokens : Array String) : Except String String := do
  if tokens.size != 9 then throw s!"uuid: expected 9 tokens, got {tokens.size}"
  let id := tokens[1]!
  let msb1 ← parseNat tokens[2]!
  let lsb1 ← parseNat tokens[3]!
  let msb2 ← parseNat tokens[4]!
  let lsb2 ← parseNat tokens[5]!
  let parseBytes ← parseHexBytes tokens[6]!
  let ttlOpt ← parseOptNat tokens[7]!
  let nowMs ← parseNat tokens[8]!
  let u1 : UUID := ⟨Fin.ofNat _ msb1, Fin.ofNat _ lsb1⟩
  let u2 : UUID := ⟨Fin.ofNat _ msb2, Fin.ofNat _ lsb2⟩
  let ord := if u1.key < u2.key then "lt" else if u1.key == u2.key then "eq" else "gt"
  let exp := bStr (u1.expired (ttlOpt.map (Fin.ofNat _)) nowMs)
  let parsed := (bytesToUtf8? parseBytes).bind UUID.parse?
  let pAny := match parsed with
    | none => "none"
    | some u => s!"{u.msb.val}:{u.lsb.val}"
  let pV7 := match parsed.filter UUID.isV7 with
    | none => "none"
    | some u => s!"{u.msb.val}:{u.lsb.val}"
  return s!"uuid {id} {u1.timestamp} {u1.version} {u1.variant} {bStr u1.isV7} {u1.text} {ord} {exp} {pAny} {pV7}"

private def evalIssuer (tokens : Array String) : Except String String := do
  if tokens.size != 19 then throw s!"issuer: expected 19 tokens, got {tokens.size}"
  let id := tokens[1]!
  let hasInit ← parseBool tokens[2]!
  let initMs ← parseNat tokens[3]!
  let initCnt ← parseNat tokens[4]!
  let initEnt ← parseNat tokens[5]!
  let initRev ← parseNat tokens[6]!
  let mut log : History := []
  if hasInit then
    if h : initMs < unixMsLimit ∧ initCnt < 4096 ∧ initEnt < entropyLimit ∧ 0 < initRev then
      let st : V7 := ⟨⟨initMs, h.1⟩, ⟨initCnt, h.2.1⟩, ⟨initEnt, h.2.2.1⟩⟩
      log := List.replicate initRev st
    else
      throw s!"issuer {id}: invalid resumed initial state"
  let mut stepOut : Array String := #[]
  for i in [:4] do
    let base := 7 + 3 * i
    let rev ← parseNat tokens[base]!
    let now ← parseNat tokens[base + 1]!
    let ent ← parseNat tokens[base + 2]!
    let issued := issue? log rev now ent
    log := commit log rev now ent
    let tok := match issued with
      | none => "none"
      | some v => s!"{v.pack.text}:{log.length}"
    stepOut := stepOut.push tok
  let headStr := match log with
    | [] => "none"
    | h :: _ => h.pack.text
  return s!"issuer {id} {stepOut[0]!} {stepOut[1]!} {stepOut[2]!} {stepOut[3]!} {log.length} {headStr}"

private def evalUuriParse (tokens : Array String) : Except String String := do
  if tokens.size != 3 then throw s!"uuri_parse: expected 3 tokens, got {tokens.size}"
  let id := tokens[1]!
  let rawBytes ← parseHexBytes tokens[2]!
  match (bytesToUtf8? rawBytes).bind UUri.parse? with
  | none => return s!"uuri_parse {id} err"
  | some u =>
    let canon := u.canonical?.getD "BUG_NO_CANON"
    let conc := bStr (decide u.concrete)
    let rep := bStr (decide u.reply)
    let meth := bStr (decide u.method)
    let top := bStr (decide u.topic)
    return s!"uuri_parse {id} ok {u.typeId.val} {u.instanceId.val} {u.major.val} {u.resourceId.val} {conc} {rep} {meth} {top} {canon}"

private def evalUuriMatch (tokens : Array String) : Except String String := do
  if tokens.size != 12 then throw s!"uuri_match: expected 12 tokens, got {tokens.size}"
  let id := tokens[1]!
  let pAuthBs ← parseHexBytes tokens[2]!
  let pt ← parseNat tokens[3]!
  let pi ← parseNat tokens[4]!
  let pv ← parseNat tokens[5]!
  let pr ← parseNat tokens[6]!
  let cAuthBs ← parseHexBytes tokens[7]!
  let ct ← parseNat tokens[8]!
  let ci ← parseNat tokens[9]!
  let cv ← parseNat tokens[10]!
  let cr ← parseNat tokens[11]!
  let pAuth ← match bytesToUtf8? pAuthBs with
    | some s => .ok s
    | none => .error s!"uuri_match {id}: invalid UTF-8 in pattern authority"
  let cAuth ← match bytesToUtf8? cAuthBs with
    | some s => .ok s
    | none => .error s!"uuri_match {id}: invalid UTF-8 in candidate authority"
  let pu? := UUri.fromFields? pAuth pt pi pv pr
  let cu? := UUri.fromFields? cAuth ct ci cv cr
  match pu?, cu? with
  | some pu, some cu =>
    let pwf := bStr pu.wellFormed
    let cwf := bStr cu.wellFormed
    let raw := bStr (pu.rawAccepts cu)
    let chk := match pu.checkedMatch cu with
      | none => "err"
      | some b => bStr b
    let pcan := pu.canonical?.getD "none"
    let ccan := cu.canonical?.getD "none"
    return s!"uuri_match {id} ok {pwf} {cwf} {raw} {chk} {pcan} {ccan}"
  | _, _ =>
    return s!"uuri_match {id} out_of_range {bStr pu?.isSome} {bStr cu?.isSome}"

private def evalTrace (tokens : Array String) : Except String String := do
  if tokens.size != 3 then throw s!"trace: expected 3 tokens, got {tokens.size}"
  let id := tokens[1]!
  let rawBytes ← parseHexBytes tokens[2]!
  let (kp, kpOpt, ne, neOpt) := match bytesToUtf8? rawBytes with
    | none => (false, false, false, false)
    | some s =>
      (traceValueWithPolicy knownPrefixPolicy s,
       traceValueOptional knownPrefixPolicy s,
       traceValueWithPolicy nonEmptyExtensionPolicy s,
       traceValueOptional nonEmptyExtensionPolicy s)
  return s!"trace {id} {bStr kp} {bStr kpOpt} {bStr ne} {bStr neOpt}"

private def parseRawUUri (tokens : Array String) (off : Nat) : Except String (Option UUri) := do
  let present ← parseBool tokens[off]!
  if !present then return none
  let authBs ← parseHexBytes tokens[off + 1]!
  let t ← parseNat tokens[off + 2]!
  let i ← parseNat tokens[off + 3]!
  let v ← parseNat tokens[off + 4]!
  let r ← parseNat tokens[off + 5]!
  let auth ← match bytesToUtf8? authBs with
    | some s => .ok s
    | none => .error "invalid UTF-8 in UAttributes UUri authority"
  match UUri.fromFields? auth t i v r with
  | some u => .ok (some u)
  | none => .error "UAttributes UUri field out of range"

private def evalAttrs (tokens : Array String) : Except String String := do
  if tokens.size != 34 then throw s!"attrs: expected 34 tokens, got {tokens.size}"
  let id := tokens[1]!
  let hasAttrs ← parseBool tokens[2]!
  let kindRaw ← parseInt32 tokens[3]!
  let hasId ← parseBool tokens[4]!
  let idMsb ← parseNat tokens[5]!
  let idLsb ← parseNat tokens[6]!
  let srcOpt ← parseRawUUri tokens 7
  let sinkOpt ← parseRawUUri tokens 13
  let prio ← parseInt32 tokens[19]!
  let ttl ← parseNat tokens[20]!
  let permOpt ← parseOptNat tokens[21]!
  let hasTok ← parseBool tokens[22]!
  let hasReqId ← parseBool tokens[23]!
  let reqMsb ← parseNat tokens[24]!
  let reqLsb ← parseNat tokens[25]!
  let commOpt ← parseOptInt32 tokens[26]!
  let hasTrace ← parseBool tokens[27]!
  let traceBs ← parseHexBytes tokens[28]!
  let encOpt ← parseOptNat tokens[29]!
  let hasPayload ← parseBool tokens[30]!
  let nowMs ← parseNat tokens[31]!
  let bootNow ← parseNat tokens[32]!
  let skew ← parseNat tokens[33]!

  let idOpt : Option UUID :=
    if hasId then some ⟨Fin.ofNat _ idMsb, Fin.ofNat _ idLsb⟩ else none
  let reqIdOpt : Option UUID :=
    if hasReqId then some ⟨Fin.ofNat _ reqMsb, Fin.ofNat _ reqLsb⟩ else none
  let traceOpt : Option String :=
    if hasTrace then
      -- Invalid UTF-8 bytes contain `>= 0x80`, which fail `headerChars` identically to NUL.
      some ((bytesToUtf8? traceBs).getD (String.ofList [Char.ofNat 0]))
    else none
  let raw : Raw := {
    kind := kindRaw,
    id := idOpt,
    source := srcOpt,
    sink := sinkOpt,
    priority := prio,
    ttl := Fin.ofNat _ ttl,
    permissionLevel := permOpt.map (Fin.ofNat _),
    token := if hasTok then some "tok" else none,
    requestId := reqIdOpt,
    commstatus := commOpt,
    traceparent := traceOpt,
    encoding := encOpt.map (fun e => [Fin.ofNat _ e])
  }
  let payload : Option Bytes := if hasPayload then some [0] else none
  let decoded? : Option UAttributes := if hasAttrs then decode? raw else none
  let msg : UMessage := ⟨decoded?, payload⟩
  let decOk := bStr decoded?.isSome
  let csKp := canSendWith knownPrefixPolicy msg
  let csNe := canSendWith nonEmptyExtensionPolicy msg
  -- Cross-check `sendRawWith` agrees with `canSendWith` when attributes are present.
  if hasAttrs then
    let srKp := match sendRawWith knownPrefixPolicy raw payload none true none with
      | .handed _ => true
      | _ => false
    if srKp != csKp then
      throw s!"attrs {id}: sendRawWith disagreed with canSendWith"
  let expStr : String :=
    if !hasAttrs then "na"
    else if ttl == 0 then "0"
    else match idOpt with
      | none => "1"
      | some u => bStr (u.expired (some (Fin.ofNat _ ttl)) nowMs)
  let ancStr : String :=
    if !hasAttrs || ttl == 0 then "na"
    else match idOpt with
      | none => "na"
      | some u =>
        let clkSrc : ClockSource := ⟨1, 1, ⟨1000000, u64Max⟩, u64Max⟩
        match Platform.anchor clkSrc clkSrc
            ⟨.unixMs, 1, 1, some nowMs⟩ ⟨.bootMs, 1, 1, some bootNow⟩
            u.timestamp ttl skew with
        | none => "none"
        | some d => toString d.expires
  return s!"attrs {id} {decOk} {bStr csKp} {bStr csNe} {expStr} {ancStr}"

private def evalLine (line : String) : Except String String := do
  let tokens := (line.splitOn " ").filter (!·.isEmpty) |>.toArray
  if tokens.isEmpty then throw "empty line"
  match tokens[0]! with
  | "hex" => evalHex tokens
  | "status" => evalStatus tokens
  | "uuid" => evalUuid tokens
  | "issuer" => evalIssuer tokens
  | "uuri_parse" => evalUuriParse tokens
  | "uuri_match" => evalUuriMatch tokens
  | "trace" => evalTrace tokens
  | "attrs" => evalAttrs tokens
  | tag => throw s!"unknown vector kind: {tag}"

end UpCoreDrt

def main : IO UInt32 := do
  let stdin ← IO.getStdin
  let input ← stdin.readToEnd
  let mut lineNo : Nat := 0
  for raw in input.splitOn "\n" do
    lineNo := lineNo + 1
    let trimmed := raw.trimAscii.toString
    if !trimmed.isEmpty then
      match UpCoreDrt.evalLine trimmed with
      | .ok out => IO.println out
      | .error msg =>
        IO.eprintln s!"DRT_ORACLE_ERROR line {lineNo}: {msg}"
        return 1
  return 0
