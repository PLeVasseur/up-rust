-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UpCoreStatusHex.ValuePack
import UpCoreUuid.Uuid
import UpCoreUuid.SafetyIssuer
import UpCoreTime

/-!
# UUID value-pack conversions, const-array parsers, safety accessors, and error diagnostics
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid UpCoreTime

namespace UpCoreUuid.ValuePack

private theorem arr_idx {α : Type _} {N : Usize} (a : Array α N) (k : Usize) (n : Nat)
    (hkn : k.val = n) (hn : n < N.val) :
    Array.index_usize a k = ok (a.val[n]'(by simp [hn])) := by
  have hlt : n < a.val.length := by simp [hn]
  unfold Array.index_usize
  simp [hkn, List.getElem?_eq_getElem hlt]

theorem uuid_nil_and_accessors_spec (u : uuid.UUID) (raw : U128) :
    (uuid.UUID.impl.NIL.bytes.val.all (· = 0#u8) = true) ∧
    uuid.UUID.impl.as_bytes u = ok u.bytes ∧
    (∃ r, uuid.UUID.impl.from_u128 raw = ok r ∧ r.bytes = core.num.U128.to_be_bytes raw) ∧
    (∃ c, uuid.UUID.impl.created_at u = ok c ∧
      c.map UScalar.val = if (absUuid u).isV7 then some (absUuid u).timestamp else none) := by
  refine ⟨by simp [uuid.UUID.impl.NIL, Array.repeat], rfl,
    ⟨{ bytes := core.num.U128.to_be_bytes raw }, by simp [uuid.UUID.impl.from_u128, lift], rfl⟩, ?_⟩
  unfold uuid.UUID.impl.created_at
  obtain ⟨b, hb, hbeq⟩ := ok_of_spec (is_uprotocol_spec u)
  rw [hb]; simp only [bind_ok]
  cases hv : (absUuid u).isV7 with
  | false =>
    rw [hv] at hbeq; subst hbeq
    exact ⟨none, by simp, rfl⟩
  | true =>
    rw [hv] at hbeq; subst hbeq
    obtain ⟨ts, hts, htseq⟩ := ok_of_spec (timestamp_ms_spec u)
    rw [hts]
    exact ⟨some ts, by simp [time.EpochMs.impl.from_millis], by simp [htseq]⟩

private def remOf : time.ExpiryStatus → Option time.DurationMs
  | .Live _ r => some r
  | _ => none

theorem uuid_remaining_ttl_at_spec (u : uuid.UUID) (ttl : Option time.TtlMs) (now : time.EpochMs) :
    ∃ r, uuid.UUID.impl.remaining_ttl_at u ttl now = ok r ∧
      (ttl = none → r = none) ∧
      (∀ t, ttl = some t → 0 < t.val → (absUuid u).isV7 = true →
        r.map UScalar.val =
          if (absUuid u).timestamp + t.val < now.val then none
          else some ((absUuid u).timestamp + t.val - now.val)) := by
  unfold uuid.UUID.impl.remaining_ttl_at uuid.UUID.impl.expiry_status_at
  cases ttl with
  | none =>
    exact ⟨none, by simp [time.evaluate_expiry, time.ExpiryStatus.impl.remaining],
      (fun _ => rfl), (fun _ h => by cases h)⟩
  | some t =>
    obtain ⟨s, hs, _, _, _, hlive, _⟩ := UpCoreTime.evaluate_expiry_spec (some u) t now
    have hrem : time.ExpiryStatus.impl.remaining s = ok (remOf s) := by cases s <;> rfl
    refine ⟨remOf s, ?_, (fun h => by cases h), ?_⟩
    · simp only [time.TtlMs.impl.as_millis, bind_ok, hs, hrem]
    · intro t' ht hpos hv7
      cases ht
      have hl := hlive u hpos rfl hv7
      split_ifs at hl with hexp
      · rw [hl]; simp [remOf, hexp]
      · obtain ⟨dl, rem, hs_eq, _, hrem_eq⟩ := hl
        simp only [remOf, hs_eq, hexp, ↓reduceIte, Option.map_some, hrem_eq]

theorem uuid_encode_hyphenated_into_spec (u : uuid.UUID) (out : Slice U8) :
    ∃ r, uuid.UUID.impl.encode_hyphenated_into u out = ok r ∧
      (out.length < 36 → r = (.Err .OutputTooSmall, out)) ∧
      (36 ≤ out.length → r.1 = .Ok uuid.TEXT_LEN ∧
        absChars (r.2.val.take 36) = (absUuid u).text.toList ∧
        r.2.val.drop 36 = out.val.drop 36) := by
  unfold uuid.UUID.impl.encode_hyphenated_into
  obtain ⟨txt, htxt, hchars⟩ := ok_of_spec (to_hyphenated_spec u)
  by_cases hlt : Slice.len out < uuid.TEXT_LEN
  · have hltv : out.length < 36 := by
      have := (UScalar.lt_equiv (Slice.len out) uuid.TEXT_LEN).mp hlt
      simp only [Slice.len_val, uuid.TEXT_LEN] at this; exact this
    refine ⟨(.Err .OutputTooSmall, out), by simp [hlt], fun _ => rfl, fun hge => by omega⟩
  · have hgev : 36 ≤ out.length := by
      have hnot : ¬ out.length < 36 := fun h => hlt ((UScalar.lt_equiv _ _).mpr (by
        simp only [Slice.len_val, uuid.TEXT_LEN]; exact h))
      omega
    obtain ⟨⟨b, out1⟩, hcopy, hpost⟩ := copy_into_spec out 0#usize (Array.to_slice txt)
    have hlen_txt : (Array.to_slice txt).val.length = 36 := by simp [Array.to_slice]
    have h0z : (0#usize).val = 0 := rfl
    have hfit : (0#usize).val + (Array.to_slice txt).val.length ≤ out.val.length := by
      simp only [Slice.length] at hgev; omega
    simp only [hfit, ↓reduceIte] at hpost
    obtain ⟨hb_true, hout1⟩ := hpost
    refine ⟨(.Ok uuid.TEXT_LEN, out1), by simp [hlt, htxt, lift, hcopy, hb_true],
      (fun h => by omega), (fun _ => ?_)⟩
    refine ⟨rfl, ?_, ?_⟩
    · have htake : out1.val.take 36 = txt.val := by
        rw [hout1]; unfold overwrite
        simp [Array.to_slice]
      rw [htake, ← hchars]; simp
    · rw [hout1]; unfold overwrite
      simp [Array.to_slice]

theorem uuid_decode_hex_quad_spec (digits : Array U8 8#usize) :
    ∃ r, uuid.decode_hex_quad digits = ok r ∧
      (∀ out, r = .Ok out →
        ∃ b0 b1 b2 b3, out = Array.make 4#usize [b0, b1, b2, b3] ∧
          Hex.read? 2 (absChars [digits.val[0], digits.val[1]]) = some b0.val ∧
          Hex.read? 2 (absChars [digits.val[2], digits.val[3]]) = some b1.val ∧
          Hex.read? 2 (absChars [digits.val[4], digits.val[5]]) = some b2.val ∧
          Hex.read? 2 (absChars [digits.val[6], digits.val[7]]) = some b3.val) ∧
      (∀ e, r = .Err e → e = .InvalidDigit) := by
  unfold uuid.decode_hex_quad
  rw [arr_idx digits 0#usize 0 rfl (by decide), arr_idx digits 1#usize 1 rfl (by decide),
    arr_idx digits 2#usize 2 rfl (by decide), arr_idx digits 3#usize 3 rfl (by decide),
    arr_idx digits 4#usize 4 rfl (by decide), arr_idx digits 5#usize 5 rfl (by decide),
    arr_idx digits 6#usize 6 rfl (by decide), arr_idx digits 7#usize 7 rfl (by decide)]
  simp only [bind_ok]
  obtain ⟨r0, hr0, hp0, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [digits.val[0], digits.val[1]]))
  obtain ⟨r1, hr1, hp1, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [digits.val[2], digits.val[3]]))
  obtain ⟨r2, hr2, hp2, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [digits.val[4], digits.val[5]]))
  obtain ⟨r3, hr3, hp3, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [digits.val[6], digits.val[7]]))
  rw [hr0]; simp only [bind_ok]
  cases r0 with
  | Err _ => exact ⟨.Err .InvalidDigit, rfl, (fun _ h => by cases h), (fun _ h => by cases h; rfl)⟩
  | Ok b0 =>
    rw [hr1]; simp only [bind_ok]
    cases r1 with
    | Err _ => exact ⟨.Err .InvalidDigit, rfl, (fun _ h => by cases h), (fun _ h => by cases h; rfl)⟩
    | Ok b1 =>
      rw [hr2]; simp only [bind_ok]
      cases r2 with
      | Err _ => exact ⟨.Err .InvalidDigit, rfl, (fun _ h => by cases h), (fun _ h => by cases h; rfl)⟩
      | Ok b2 =>
        rw [hr3]; simp only [bind_ok]
        cases r3 with
        | Err _ => exact ⟨.Err .InvalidDigit, rfl, (fun _ h => by cases h), (fun _ h => by cases h; rfl)⟩
        | Ok b3 =>
          refine ⟨.Ok (Array.make 4#usize [b0, b1, b2, b3]), rfl, ?_, (fun _ h => by cases h)⟩
          intro out hout; cases hout
          exact ⟨b0, b1, b2, b3, rfl,
            by simpa [okValue] using hp0.symm,
            by simpa [okValue] using hp1.symm,
            by simpa [okValue] using hp2.symm,
            by simpa [okValue] using hp3.symm⟩

theorem uuid_parse_hyphenated_array_spec (text : Array U8 36#usize) :
    ∃ r, uuid.UUID.impl.parse_hyphenated_array text = ok r ∧
      (∀ e, r = .Err e → e = .MisplacedHyphen ∨ e = .InvalidDigit) := by
  have hwp : uuid.UUID.impl.parse_hyphenated_array text ⦃ r =>
      ∀ e, r = .Err e → e = .MisplacedHyphen ∨ e = .InvalidDigit ⦄ := by
    have hq : ∀ d : Array U8 8#usize, uuid.decode_hex_quad d ⦃ _ => True ⦄ := fun d => by
      obtain ⟨r, hr, _, _⟩ := uuid_decode_hex_quad_spec d
      rw [hr]; simp [WP.spec_ok]
    have hfb : ∀ b : Array U8 16#usize, uuid.UUID.impl.from_be_bytes b ⦃ _ => True ⦄ := fun b => by
      simp [uuid.UUID.impl.from_be_bytes, WP.spec_ok]
    unfold uuid.UUID.impl.parse_hyphenated_array
    repeat' (first | step | step with hq | step with hfb | split)
    all_goals simp [WP.spec_ok]
  exact ok_of_spec hwp

theorem uuid_parse_uprotocol_array_spec (text : Array U8 36#usize) :
    ∃ r, uuid.UUID.impl.parse_uprotocol_array text = ok r ∧
      (∀ u, r = .Ok u → (absUuid u).isV7 = true) := by
  unfold uuid.UUID.impl.parse_uprotocol_array
  obtain ⟨r, hr, _⟩ := uuid_parse_hyphenated_array_spec text
  rw [hr]; simp only [bind_ok]
  cases r with
  | Err e => exact ⟨.Err e, rfl, fun _ h => by cases h⟩
  | Ok id =>
    dsimp only
    obtain ⟨v, hv, hveq⟩ := ok_of_spec (version_spec id)
    obtain ⟨va, hva, hvaeq⟩ := ok_of_spec (variant_spec id)
    rw [hv]; simp only [bind_ok]
    by_cases hvne : v != 7#u8
    · exact ⟨.Err .WrongVersion, by simp [hvne], fun _ h => by cases h⟩
    · simp only [hvne, hva, bind_ok]
      by_cases hvane : va != 2#u8
      · exact ⟨.Err .WrongVariant, by simp [hvane], fun _ h => by cases h⟩
      · refine ⟨.Ok id, by simp [hvane], fun u hu => ?_⟩
        cases hu
        have hv7 : v.val = 7 := by simpa using hvne
        have hva2 : va.val = 2 := by simpa using hvane
        simp only [UUID.isV7, Bool.and_eq_true, beq_iff_eq]
        exact ⟨by omega, by omega⟩

theorem uuid_issuer_and_safety_accessors_spec (iss : uuid.issuer.UuidIssuer)
    (s : uuid.safety.SafetySeed74) (si : uuid.safety.SafetyIdIssuer) :
    uuid.issuer.UuidIssuer.impl.last_issued_at iss =
      ok (iss.last_issued.map fun st => st.unix_time_ms) ∧
    uuid.safety.SafetySeed74.impl.high_bits s = ok s.high_bits ∧
    uuid.safety.SafetySeed74.impl.low_bits s = ok s.low_bits ∧
    (∃ bs, uuid.safety.SafetySeed74.impl.to_be_bytes s = ok bs ∧
      bs.val = (core.num.U16.to_be_bytes s.high_bits).val ++ (core.num.U64.to_be_bytes s.low_bits).val) ∧
    uuid.safety.SafetyIdIssuer.impl.route si = ok si.route ∧
    uuid.safety.SafetyIdIssuer.impl.last_good_time si = ok si.last_good_time ∧
    uuid.safety.SafetyIdIssuer.impl.sequence si = ok si.seq64 ∧
    uuid.safety.SafetyIdIssuer.impl.is_exhausted si = ok si.exhausted ∧
    uuid.safety.SafetyIdIssuer.impl.refusals si = ok si.refusals := by
  refine ⟨?_, rfl, rfl, ?_, rfl, rfl, rfl, rfl, rfl⟩
  · unfold uuid.issuer.UuidIssuer.impl.last_issued_at
    cases iss.last_issued <;> simp [time.EpochMs.impl.from_millis]
  · unfold uuid.safety.SafetySeed74.impl.to_be_bytes
    simp only [lift, bind_ok]
    rw [arr_idx _ 0#usize 0 rfl (by decide), arr_idx _ 1#usize 1 rfl (by decide),
      arr_idx _ 0#usize 0 rfl (by decide), arr_idx _ 1#usize 1 rfl (by decide),
      arr_idx _ 2#usize 2 rfl (by decide), arr_idx _ 3#usize 3 rfl (by decide),
      arr_idx _ 4#usize 4 rfl (by decide), arr_idx _ 5#usize 5 rfl (by decide),
      arr_idx _ 6#usize 6 rfl (by decide), arr_idx _ 7#usize 7 rfl (by decide)]
    simp only [bind_ok]
    refine ⟨_, rfl, ?_⟩
    have h2 : (core.num.U16.to_be_bytes s.high_bits).val.length = 2 := by simp
    have h8 : (core.num.U64.to_be_bytes s.low_bits).val.length = 8 := by simp
    apply List.ext_getElem?
    intro j
    match j with
    | 0 | 1 => simp [h2]
    | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 => simp [h2, h8]
    | n + 10 =>
      rw [List.getElem?_eq_none (by simp), List.getElem?_eq_none (by simp [h2, h8])]

theorem uuid_errors_diag_spec (e : uuid.UuidError) (r : uuid.safety.SafetyIdRefusal) :
    (∃ rc, uuid.UuidError.impl.refusal_code e = ok rc ∧ rc.refused_code ≠ .Ok) ∧
    (∃ sc, uuid.UuidError.impl.to_status_code e = ok sc ∧ sc.raw ≠ 0#i32) ∧
    (∃ fc, uuid.UuidError.impl.fault_code e = ok fc ∧ fc ≠ 0#u32) ∧
    uuid.safety.SafetyIdRefusal.impl.refusal_code r = ok status.RefusalCode.impl.RESOURCE_EXHAUSTED ∧
    (∃ sc, uuid.safety.SafetyIdRefusal.impl.to_status_code r = ok sc ∧ sc.raw = 8#i32) ∧
    (∃ fc, uuid.safety.SafetyIdRefusal.impl.fault_code r = ok fc ∧ fc ≠ 0#u32) := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · cases e <;>
      exact ⟨_, rfl, by
        simp [status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.OUT_OF_RANGE,
          status.RefusalCode.impl.ABORTED, status.RefusalCode.impl.FAILED_PRECONDITION,
          status.RefusalCode.impl.RESOURCE_EXHAUSTED]⟩
  · cases e <;>
      (simp only [uuid.UuidError.impl.to_status_code, uuid.UuidError.impl.refusal_code,
        status.RefusalCode.impl.to_status_code,
        status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
        status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.OUT_OF_RANGE,
        status.RefusalCode.impl.ABORTED, status.RefusalCode.impl.FAILED_PRECONDITION,
        status.RefusalCode.impl.RESOURCE_EXHAUSTED, bind_ok]
       exact ⟨_, rfl, by decide⟩)
  · cases e <;>
      (simp only [uuid.UuidError.impl.fault_code, uuid.UuidError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_UUID, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
        diag.FaultCode.impl.FLAG_PROTOCOL, diag.FaultCode.impl.FLAG_SECURITY,
        diag.FaultCode.impl.FLAG_INTEGRITY, status.RefusalCode.impl.INVALID_ARGUMENT,
        status.RefusalCode.impl.OUT_OF_RANGE, status.RefusalCode.impl.ABORTED,
        status.RefusalCode.impl.FAILED_PRECONDITION, status.RefusalCode.impl.RESOURCE_EXHAUSTED,
        lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)
  · cases r; rfl
  · cases r
    simp only [uuid.safety.SafetyIdRefusal.impl.to_status_code,
      uuid.safety.SafetyIdRefusal.impl.refusal_code,
      status.RefusalCode.impl.to_status_code,
      status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
      status.RefusalCode.impl.RESOURCE_EXHAUSTED, bind_ok]
    exact ⟨_, rfl, rfl⟩
  · cases r
    simp only [uuid.safety.SafetyIdRefusal.impl.fault_code,
      uuid.safety.SafetyIdRefusal.impl.refusal_code,
      diag.FaultCode.impl.for_domain_refusal,
      status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
      status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
      diag.DOMAIN_UUID, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
      status.RefusalCode.impl.RESOURCE_EXHAUSTED, lift, bind_ok]
    obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
    exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩

end UpCoreUuid.ValuePack
