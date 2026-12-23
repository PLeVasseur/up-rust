-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Anchors

/-! These headlines state the postconditions for extracted status and hexadecimal operations.
Formatting and Error traits are exercised in the Rust contract tests.

Every statement is anchored to a definition from a pinned `UPProtocol.Spec.Basics.*` module
(`Hex.digit`, `Hex.digits`, `Hex.value`, `Hex.read?`, `Hex.short`, `Hex.width`, `RefusalCode`,
`refusal?`, `Proto.ofUCode`, `Proto.UStatus`, `UStatus.ucode?`, `Proto.Bytes`); the A01 gate of
`check-proofs` checks the anchor, and `UpCoreStatusHex.Witness` instantiates every theorem on
concrete arguments. The bridge lemmas are in `UpCoreStatusHex.Anchors`. -/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics

namespace UpCoreStatusHex.Headline

/-- `hex::HexError::clone` -/
theorem hex_error_clone_refines (e : hex.HexError) :
    ∃ r, hex.HexError.Insts.CoreCloneClone.clone e = ok r ∧ (r = e ∧
      ∀ w s, fieldError w s = some e → fieldError w s = some r ∧ Hex.read? w s = none) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (hex_error_clone_spec e)
  subst hp
  exact ⟨r, h, rfl, fun w s hf => ⟨hf, fieldError_read? hf⟩⟩

/-- `hex::HexError::eq` -/
theorem hex_error_eq_refines (a b : hex.HexError) :
    ∃ r, hex.HexError.Insts.CoreCmpPartialEqHexError.eq a b = ok r ∧ ((r = true ↔ a = b) ∧
      ∀ w s, r = true → fieldError w s = some a → fieldError w s = some b ∧ Hex.read? w s = none) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (hex_error_eq_spec a b)
  refine ⟨r, h, hp, fun w s hr hf => ?_⟩
  have hab := hp.mp hr
  subst hab
  exact ⟨hf, fieldError_read? hf⟩

/-- `hex::digit` -/
theorem digit_refines (lower : Bool) (nibble : U8) (h : nibble.val < 16) :
    ∃ r, hex.digit lower nibble = ok r ∧ (r.val = (Hex.digit lower (Fin.ofNat 16 nibble.val)).toNat) :=
  ok_of_spec (digit_spec lower nibble h)

/-- `hex::encode_nibble_lower` -/
theorem encode_nibble_lower_refines (nibble : U8) :
    ∃ r, hex.encode_nibble_lower nibble = ok r ∧ ((okValue r).map (·.val) = (if h : nibble.val < 16 then
        some (Hex.digit true ⟨nibble.val, h⟩).toNat else none) ∧
      errValue r = (if nibble.val < 16 then none else some .NibbleOutOfRange)) :=
  ok_of_spec (encode_nibble_lower_spec nibble)

/-- `hex::encode_nibble_upper` -/
theorem encode_nibble_upper_refines (nibble : U8) :
    ∃ r, hex.encode_nibble_upper nibble = ok r ∧ ((okValue r).map (·.val) = (if h : nibble.val < 16 then
        some (Hex.digit false ⟨nibble.val, h⟩).toNat else none) ∧
      errValue r = (if nibble.val < 16 then none else some .NibbleOutOfRange)) :=
  ok_of_spec (encode_nibble_upper_spec nibble)

/-- `hex::encode_byte_lower` -/
theorem encode_byte_lower_refines (b : U8) :
    ∃ r, hex.encode_byte_lower b = ok r ∧ (absChars r.val = Hex.digits true 2 b.val) :=
  ok_of_spec (encode_byte_lower_spec b)

/-- `hex::encode_byte_upper` -/
theorem encode_byte_upper_refines (b : U8) :
    ∃ r, hex.encode_byte_upper b = ok r ∧ (absChars r.val = Hex.digits false 2 b.val) :=
  ok_of_spec (encode_byte_upper_spec b)

/-- `hex::decode_nibble` -/
theorem decode_nibble_refines (c : U8) :
    ∃ r, hex.decode_nibble c = ok r ∧ ((okValue r).map (·.val) =
      (if (Char.ofNat c.val).isHexDigit then some (Hex.value (Char.ofNat c.val)) else none) ∧
      errValue r = (if (Char.ofNat c.val).isHexDigit then none else some .InvalidDigit)) :=
  ok_of_spec (decode_nibble_spec c)

/-- `hex::decode_byte` -/
theorem decode_byte_refines (pair : Array U8 2#usize) :
    ∃ r, hex.decode_byte pair = ok r ∧ ((okValue r).map (·.val) = Hex.read? 2 (absChars pair.val) ∧
      errValue r = (if (absChars pair.val).all Char.isHexDigit then none else some .InvalidDigit)) :=
  ok_of_spec (decode_byte_spec pair)

/-- `hex::encode_lower_into` -/
theorem encode_lower_into_refines (bytes out : Slice U8) :
    ∃ r, hex.encode_lower_into bytes out = ok r ∧ (errValue r.1 = (if out.length / 2 < bytes.length then some .OutputTooSmall else none) ∧
      (out.length / 2 < bytes.length → r.2 = out) ∧
      (bytes.length ≤ out.length / 2 →
        (okValue r.1).map (·.val) = some (2 * bytes.length) ∧
        absChars (r.2.val.take (2 * bytes.length)) = bytes.val.flatMap (fun b => Hex.digits true 2 b.val) ∧
        r.2.val.drop (2 * bytes.length) = out.val.drop (2 * bytes.length))) :=
  ok_of_spec (encode_lower_into_spec bytes out)

/-- `hex::pair_at` -/
theorem pair_at_refines (text : Slice U8) (p : Usize) (hp : 2 * p.val + 1 < text.length) (hall : (absChars text.val).all Char.isHexDigit = true) :
    ∃ r, hex.pair_at text p = ok r ∧ (Hex.read? 2 [Char.ofNat (text.val[2 * p.val]'(by simp [Slice.length] at hp; omega)).val,
        Char.ofNat (text.val[2 * p.val + 1]'(by simpa [Slice.length] using hp)).val] =
        some r.val) :=
  ok_of_spec (pair_at_spec text p hp hall)

/-- `hex::check_digits` -/
theorem check_digits_refines (text : Slice U8) :
    ∃ r, hex.check_digits text = ok r ∧ (r =
      if (absChars text.val).all (fun c => (Hex.read? 1 [c]).isSome) then .Ok () else .Err .InvalidDigit) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (check_digits_spec text)
  exact ⟨r, h, by rw [all_read?_one]; exact hp⟩

/-- `hex::decode_into` -/
theorem decode_into_refines (text out : Slice U8) :
    ∃ r, hex.decode_into text out = ok r ∧ (errValue r.1 = decodeError (absChars text.val) out.length ∧
      (decodeError (absChars text.val) out.length ≠ none → r.2 = out) ∧
      (decodeError (absChars text.val) out.length = none →
        (okValue r.1).map (·.val) = some (text.length / 2) ∧
        readPairs (absChars text.val) = some ((r.2.val.take (text.length / 2)).map (·.val)) ∧
        (∀ i, i < text.length / 2 →
          Hex.read? 2 (((absChars text.val).drop (2 * i)).take 2) = (r.2.val[i]?).map (·.val)) ∧
        r.2.val.drop (text.length / 2) = out.val.drop (text.length / 2))) := by
  obtain ⟨r, h, he, hr, hok⟩ := ok_of_spec (decode_into_spec text out)
  refine ⟨r, h, he, hr, fun hn => ?_⟩
  obtain ⟨hv, hrp, hd⟩ := hok hn
  refine ⟨hv, hrp, fun i hi => ?_, hd⟩
  obtain ⟨hlen, hget⟩ := readPairs_getElem? _ _ hrp
  have hlc : (absChars text.val).length = text.length := by simp [absChars, Slice.length]
  rw [hget i (by rw [hlen, hlc]; exact hi)]
  simp [hi]

/-- `hex::decode_bounded` -/
theorem decode_bounded_refines (text : Slice U8) (mx : Usize) (hmx : mx.val ≤ 16) :
    ∃ r, hex.decode_bounded text mx = ok r ∧ ((okValue r).map (·.val) = Hex.read? mx.val (absChars text.val) ∧
      errValue r = fieldError mx.val (absChars text.val) ∧
      ∀ v ∈ okValue r, v.val < 16 ^ text.length ∧ text.length ≤ mx.val) :=
  ok_of_spec (decode_bounded_spec text mx hmx)

/-- `hex::decode_u16` -/
theorem decode_u16_refines (text : Slice U8) :
    ∃ r, hex.decode_u16 text = ok r ∧ ((okValue r).map (·.val) = Hex.read? 4 (absChars text.val) ∧
      errValue r = fieldError 4 (absChars text.val)) :=
  ok_of_spec (decode_u16_spec text)

/-- `hex::decode_u32` -/
theorem decode_u32_refines (text : Slice U8) :
    ∃ r, hex.decode_u32 text = ok r ∧ ((okValue r).map (·.val) = Hex.read? 8 (absChars text.val) ∧
      errValue r = fieldError 8 (absChars text.val)) :=
  ok_of_spec (decode_u32_spec text)

/-- `hex::encode_u16_short_upper` -/
theorem encode_u16_short_upper_refines (v : U16) :
    ∃ r, hex.encode_u16_short_upper v = ok r ∧ (absChars (r.1.val.take r.2.val) = Hex.short v.val ∧
      r.2.val = Hex.width v.val ∧ ∀ x ∈ r.1.val.drop r.2.val, x.val = 0) :=
  ok_of_spec (encode_u16_short_upper_spec v)

/-- `status::UCode::clone` -/
theorem ucode_clone_refines (c : status.UCode) :
    ∃ r, status.UCode.Insts.CoreCloneClone.clone c = ok r ∧ (r = c ∧
      Proto.ofUCode (absUCode r) = Proto.ofUCode (absUCode c)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (ucode_clone_spec c)
  subst hp
  exact ⟨r, h, rfl, rfl⟩

/-- `status::UCode::to_i32` -/
theorem to_i32_refines (c : status.UCode) :
    ∃ r, status.UCode.impl.to_i32 c = ok r ∧ (r.val = ((absUCode c).toNat : Int) ∧
      absI32 r = Proto.ofUCode (absUCode c)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (to_i32_spec c)
  exact ⟨r, h, hp, to_i32_absI32 hp⟩

/-- `status::UCode::from_i32` -/
theorem from_i32_refines (raw : I32) :
    ∃ r, status.UCode.impl.from_i32 raw = ok r ∧ (r.map absUCode =
      ({ code := absI32 raw } : Proto.UStatus).ucode?) :=
  ok_of_spec (from_i32_spec raw)

/-- `status::UCode::is_ok` -/
theorem is_ok_refines (c : status.UCode) :
    ∃ r, status.UCode.impl.is_ok c = ok r ∧ (r = decide (absUCode c = .ok) ∧
      r = (refusal? (absUCode c)).isNone) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (is_ok_spec c)
  exact ⟨r, h, hp, by rw [refusal?_isNone]; exact hp⟩

/-- `status::UCode::as_str` -/
theorem as_str_refines (c : status.UCode) :
    ∃ r, status.UCode.impl.as_str c = ok r ∧
      (absChars r.val = (protoNameOf (Proto.ofUCode (absUCode c))).toList) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (as_str_spec c)
  exact ⟨r, h, by rw [protoNameOf_ofUCode]; exact hp⟩

/-- `status::UCode::eq` -/
theorem ucode_eq_refines (a b : status.UCode) :
    ∃ r, status.UCode.Insts.CoreCmpPartialEqUCode.eq a b = ok r ∧ (r = decide (absUCode a = absUCode b) ∧
      r = decide (Proto.ofUCode (absUCode a) = Proto.ofUCode (absUCode b))) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (ucode_eq_spec a b)
  exact ⟨r, h, hp, by simp only [ofUCode_inj]; exact hp⟩

/-- `status::UStatusCode::clone` -/
theorem status_code_clone_refines (s : status.UStatusCode) :
    ∃ r, status.UStatusCode.Insts.CoreCloneClone.clone s = ok r ∧ (r = s ∧
      @Eq Proto.UStatus (codeStatus r) (codeStatus s)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (status_code_clone_spec s)
  subst hp
  exact ⟨r, h, rfl, rfl⟩

/-- `status::UStatusCode::from_raw` -/
theorem status_code_from_raw_refines (raw : I32) :
    ∃ r, status.UStatusCode.impl.from_raw raw = ok r ∧ (r.raw = raw ∧
      codeStatus r = ({ code := absI32 raw } : Proto.UStatus)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (status_code_from_raw_spec raw)
  exact ⟨r, h, hp, by simp [codeStatus, hp]⟩

/-- `status::UStatusCode::from_code` -/
theorem status_code_from_code_refines (c : status.UCode) :
    ∃ r, status.UStatusCode.impl.from_code c = ok r ∧ (absI32 r.raw = Proto.ofUCode (absUCode c)) :=
  ok_of_spec (status_code_from_code_spec c)

/-- `status::UStatusCode::raw_code` -/
theorem status_code_raw_code_refines (s : status.UStatusCode) :
    ∃ r, status.UStatusCode.impl.raw_code s = ok r ∧ (r = s.raw ∧
      absI32 r = (codeStatus s).code) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (status_code_raw_code_spec s)
  subst hp
  exact ⟨_, h, rfl, rfl⟩

/-- `status::UStatusCode::canonical_code` -/
theorem status_code_canonical_code_refines (s : status.UStatusCode) :
    ∃ r, status.UStatusCode.impl.canonical_code s = ok r ∧ (r.map absUCode =
      ({ code := absI32 s.raw } : Proto.UStatus).ucode?) :=
  ok_of_spec (status_code_canonical_code_spec s)

/-- `status::UStatusCode::is_ok` -/
theorem status_code_is_ok_refines (s : status.UStatusCode) :
    ∃ r, status.UStatusCode.impl.is_ok s = ok r ∧ (r = decide (absI32 s.raw = 0) ∧
      r = decide ((codeStatus s).ucode? = some .ok)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (status_code_is_ok_spec s)
  exact ⟨r, h, hp, by simp only [codeStatus, ucode?_eq_ok_iff]; exact hp⟩

/-- `status::UStatusCode::from` -/
theorem status_code_from_refines (c : status.UCode) :
    ∃ r, status.UStatusCode.Insts.CoreConvertFromUCode.from c = ok r ∧ (absI32 r.raw = Proto.ofUCode (absUCode c)) :=
  ok_of_spec (status_code_from_spec c)

/-- `status::UStatusCode::eq` -/
theorem status_code_eq_refines (a b : status.UStatusCode) :
    ∃ r, status.UStatusCode.Insts.CoreCmpPartialEqUStatusCode.eq a b = ok r ∧
      (r = decide (@Eq Proto.UStatus (codeStatus a) (codeStatus b))) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (status_code_eq_spec a b)
  exact ⟨r, h, by simp only [codeStatus_eq_iff]; exact hp⟩

/-- `status::RefusalCode::clone` -/
theorem refusal_clone_refines (x : status.RefusalCode) :
    ∃ r, status.RefusalCode.Insts.CoreCloneClone.clone x = ok r ∧ (r = x ∧
      ∀ R : RefusalCode, R.val = absUCode x.refused_code → R.val = absUCode r.refused_code) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (refusal_clone_spec x)
  subst hp
  exact ⟨r, h, rfl, fun _ hR => hR⟩

/-- `status::RefusalCode::from_code` -/
theorem refusal_from_code_refines (c : status.UCode) :
    ∃ r, status.RefusalCode.impl.from_code c = ok r ∧ (r.map (fun x => absUCode x.refused_code) =
      (refusal? (absUCode c)).map Subtype.val) :=
  ok_of_spec (refusal_from_code_spec c)

/-- `status::RefusalCode::code` -/
theorem refusal_code_refines (x : status.RefusalCode) :
    ∃ r, status.RefusalCode.impl.code x = ok r ∧ (r = x.refused_code ∧
      ∀ R : RefusalCode, R.val = absUCode x.refused_code → R.val = absUCode r) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (refusal_code_spec x)
  subst hp
  exact ⟨_, h, rfl, fun _ hR => hR⟩

/-- `status::RefusalCode::eq` -/
theorem refusal_eq_refines (a b : status.RefusalCode) :
    ∃ r, status.RefusalCode.Insts.CoreCmpPartialEqRefusalCode.eq a b = ok r ∧
      (r = decide (absUCode a.refused_code = absUCode b.refused_code) ∧
      ∀ A B : RefusalCode, A.val = absUCode a.refused_code → B.val = absUCode b.refused_code →
        r = decide (A = B)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (refusal_eq_spec a b)
  refine ⟨r, h, hp, fun A B hA hB => ?_⟩
  rw [hp, ← hA, ← hB]
  simp only [Subtype.ext_iff]

/-- `status::UStatus::clone` -/
theorem ustatus_clone_refines (s : status.UStatus) :
    ∃ r, status.UStatus.Insts.CoreCloneClone.clone s = ok r ∧ (r = s ∧
      ∀ S : Proto.UStatus, Rel s S → Rel r S) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (ustatus_clone_spec s)
  subst hp
  exact ⟨r, h, rfl, fun _ hS => hS⟩

/-- `status::UStatus::from_code` -/
theorem ustatus_from_code_refines (c : status.UCode) :
    ∃ r, status.UStatus.impl.from_code c = ok r ∧ (Rel r { code := Proto.ofUCode (absUCode c) } ∧
      r.developer_message = none ∧ r.detail_payloads.val = []) :=
  ok_of_spec (ustatus_from_code_spec c)

/-- `status::UStatus::success` -/
theorem ustatus_success_refines  :
    ∃ r, status.UStatus.impl.success = ok r ∧ (Rel r { code := Proto.ofUCode .ok } ∧
      r.developer_message = none ∧ r.detail_payloads.val = []) :=
  ok_of_spec (ustatus_success_spec )

/-- `status::UStatus::with_message` -/
theorem ustatus_with_message_refines (c : status.UCode) (message : Str) :
    ∃ r, status.UStatus.impl.with_message c message = ok r ∧ ((∀ m : String, absBytes message = utf8 m →
        Rel r { code := Proto.ofUCode (absUCode c), message := some m }) ∧
      r.developer_message = some message ∧ r.detail_payloads.val = []) :=
  ok_of_spec (ustatus_with_message_spec c message)

/-- `status::UStatus::from_raw` -/
theorem ustatus_from_raw_refines (raw : I32) (message : Option Str) :
    ∃ r, status.UStatus.impl.from_raw raw message = ok r ∧ ((∀ m : Option String, MsgRel message m → Rel r { code := absI32 raw, message := m }) ∧
      r.status_code.raw = raw ∧ r.developer_message = message ∧ r.detail_payloads.val = []) :=
  ok_of_spec (ustatus_from_raw_spec raw message)

/-- `status::UStatus::with_details` -/
theorem ustatus_with_details_refines (code : status.UStatusCode) (message : Option Str) (details : Slice (Slice U8)) :
    ∃ r, status.UStatus.impl.with_details code message details = ok r ∧ ((∀ m : Option String, MsgRel message m →
        Rel r { code := absI32 code.raw, message := m, details := details.val.map absBytes }) ∧
      r.status_code = code ∧ r.developer_message = message ∧ r.detail_payloads = details) :=
  ok_of_spec (ustatus_with_details_spec code message details)

/-- `status::UStatus::code` -/
theorem ustatus_code_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.code s = ok r ∧ (r = s.status_code ∧
      ∀ S : Proto.UStatus, Rel s S → (codeStatus r).code = S.code) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (ustatus_code_spec s)
  subst hp
  exact ⟨_, h, rfl, fun _ hS => hS.1⟩

/-- `status::UStatus::raw_code` -/
theorem ustatus_raw_code_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.raw_code s = ok r ∧ (∀ S, Rel s S → absI32 r = S.code) :=
  ok_of_spec (ustatus_raw_code_spec s)

/-- `status::UStatus::canonical_code` -/
theorem ustatus_canonical_code_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.canonical_code s = ok r ∧ (∀ S, Rel s S → r.map absUCode = S.ucode?) :=
  ok_of_spec (ustatus_canonical_code_spec s)

/-- `status::UStatus::is_ok` -/
theorem ustatus_is_ok_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.is_ok s = ok r ∧ (∀ S, Rel s S → r = decide (S.ucode? = some .ok)) :=
  ok_of_spec (ustatus_is_ok_spec s)

/-- `status::UStatus::message` -/
theorem ustatus_message_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.message s = ok r ∧ (r = s.developer_message ∧ ∀ S, Rel s S → MsgRel r S.message) :=
  ok_of_spec (ustatus_message_spec s)

/-- `status::UStatus::details` -/
theorem ustatus_details_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.details s = ok r ∧ (r = s.detail_payloads ∧
      ∀ S, Rel s S → r.val.map absBytes = S.details) :=
  ok_of_spec (ustatus_details_spec s)

/-- `status::UStatus::into_result` -/
theorem ustatus_into_result_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.into_result s = ok r ∧ (∀ S, Rel s S →
      (S.ucode? = some .ok → r = .Ok ()) ∧ (S.ucode? ≠ some .ok → r = .Err s)) :=
  ok_of_spec (ustatus_into_result_spec s)

/-- `status::bytes_eq` -/
theorem bytes_eq_refines (a b : Slice U8) :
    ∃ r, status.bytes_eq a b = ok r ∧ (r = decide (a = b) ∧
      r = decide (@Eq Proto.Bytes (absBytes a) (absBytes b))) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (bytes_eq_spec a b)
  refine ⟨r, h, hp, ?_⟩
  rw [hp]
  exact decide_eq_decide.mpr ⟨fun h => h ▸ rfl, absBytes_inj⟩

/-- `status::details_eq` -/
theorem details_eq_refines (a b : Slice (Slice U8)) :
    ∃ r, status.details_eq a b = ok r ∧ (r = decide (a.val = b.val) ∧
      r = decide (@Eq (List Proto.Bytes) (a.val.map absBytes) (b.val.map absBytes))) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (details_eq_spec a b)
  refine ⟨r, h, hp, ?_⟩
  rw [hp]
  exact decide_eq_decide.mpr ⟨fun h => h ▸ rfl, map_absBytes_inj⟩

/-- `status::message_eq` -/
theorem message_eq_refines (a b : Option Str) :
    ∃ r, status.message_eq a b = ok r ∧ (r = decide (a = b) ∧
      ∀ A B : Proto.UStatus, MsgRel a A.message → MsgRel b B.message →
        r = decide (A.message = B.message)) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (message_eq_spec a b)
  refine ⟨r, h, hp, fun A B hA hB => ?_⟩
  rw [hp]
  exact decide_eq_decide.mpr (msgRel_eq hA hB)

/-- `status::UStatus::eq` -/
theorem ustatus_eq_refines (a b : status.UStatus) :
    ∃ r, status.UStatus.Insts.CoreCmpPartialEqUStatus.eq a b = ok r ∧ (r = decide (a.status_code.raw = b.status_code.raw ∧
        a.developer_message = b.developer_message ∧ a.detail_payloads.val = b.detail_payloads.val) ∧
      ∀ A B, Rel a A → Rel b B → r = decide (A = B)) :=
  ok_of_spec (ustatus_eq_spec a b)

/-- `core::str::as_bytes` -/
theorem as_bytes_refines (s : Str) :
    ∃ r, core.str.Str.impl.as_bytes s = ok r ∧ (r = s ∧
      ∀ S : Proto.UStatus, MsgRel (some s) S.message → MsgRel (some r) S.message) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (as_bytes_spec s)
  subst hp
  exact ⟨_, h, rfl, fun _ hS => hS⟩

end UpCoreStatusHex.Headline
