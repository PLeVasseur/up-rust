-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UpCoreStatusHex.Status
import UpCoreStatusHex.ValuePack
import UpCoreUri.Common
import UpCoreUri.Headline

/-!
# URI value-pack conversions, `UUriRef` predicates, filter & render-into helpers, and error diagnostics
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreUri UpCoreUri.Headline

namespace UpCoreUri.ValuePack

theorem uuri_local_and_for_authority_spec (tid iid res : U16) (ver : U8) (auth : uri.AuthorityName) :
    (∃ r, uri.UUri.impl.local tid iid ver res = ok r ∧
      (iid = 0#u16 → r = .Err .ZeroInstanceId) ∧
      (iid ≠ 0#u16 → ∃ u, r = .Ok u ∧ u.major_field = ver ∧ u.resource_field = res)) ∧
    (∃ r, uri.UUri.impl.for_authority auth = ok r ∧
      (∀ u, r = .Ok u → u.authority_field = auth ∧
        u.major_field = uri.WILDCARD_VERSION_MAJOR ∧ u.resource_field = uri.WILDCARD_RESOURCE_ID)) := by
  refine ⟨?_, ?_⟩
  · unfold uri.UUri.impl.local
    by_cases h0 : iid = 0#u16
    · exact ⟨.Err .ZeroInstanceId, by simp [h0], fun _ => rfl, fun h => absurd h0 h⟩
    · simp only [h0, ↓reduceIte]
      obtain ⟨an, han, _⟩ := AuthorityName.empty_refines
      obtain ⟨ei, hei, _⟩ := EntityId.from_parts_refines tid iid
      obtain ⟨u, hu, hu_auth, _, hu_ver, hu_res⟩ := UUri.from_packed_fields_refines an ei ver res
      rw [han]; simp only [bind_ok]
      rw [hei]; simp only [bind_ok]
      rw [hu]; simp only [bind_ok]
      subst hu_auth
      exact ⟨.Ok _, rfl, fun h => False.elim h, fun _ => ⟨_, rfl, rfl, rfl⟩⟩
  · unfold uri.UUri.impl.for_authority
    simp only [lift, bind_ok]
    split_ifs
    · exact ⟨.Err .AuthorityTooLong, rfl, fun _ h => by cases h⟩
    · obtain ⟨be, hbe, _⟩ := AuthorityName.is_empty_refines auth
      rw [hbe]; simp only [bind_ok]
      by_cases h1 : be = true
      · exact ⟨.Err .InvalidAuthority, by simp [h1], fun _ h => by cases h⟩
      · simp only [h1]
        obtain ⟨bw, hbw, _⟩ := AuthorityName.is_wildcard_refines auth
        rw [hbw]; simp only [bind_ok]
        by_cases h2 : bw = true
        · exact ⟨.Err .InvalidAuthority, by simp [h2], fun _ h => by cases h⟩
        · simp only [h2]
          obtain ⟨ei, hei, _⟩ := EntityId.any_refines
          obtain ⟨u, hu, hu_auth, _, hu_ver, hu_res⟩ :=
            UUri.from_packed_fields_refines auth ei uri.WILDCARD_VERSION_MAJOR uri.WILDCARD_RESOURCE_ID
          rw [hei]; simp only [bind_ok]
          rw [hu]; simp only [bind_ok]
          subst hu_auth
          exact ⟨.Ok _, rfl, fun u' h => by cases h; exact ⟨rfl, rfl, rfl⟩⟩

theorem uuri_ref_constructors_and_predicates_spec (tid iid res : U16) (ver : U8)
    (authStr : Str) (eid : uri.EntityId) (u : uri.UUriRef) :
    (∃ r, uri.UUriRef.impl.local tid iid ver res = ok r ∧
      (iid = 0#u16 → r = .Err .ZeroInstanceId) ∧
      (iid ≠ 0#u16 → ∃ v, r = .Ok v ∧ v.major_field = ver ∧ v.resource_field = res)) ∧
    (∃ r, uri.UUriRef.impl.from_str_parts authStr eid ver res = ok r ∧
      (authStr.length > uri.MAX_AUTHORITY_LEN.val → r = .Err .AuthorityTooLong) ∧
      (authStr.length ≤ uri.MAX_AUTHORITY_LEN.val →
        r = .Ok { authority_slice := authStr, entity_field := eid, major_field := ver, resource_field := res })) ∧
    (∃ s, uri.UUriRef.impl.authority_str u = ok s) ∧
    (∃ w, uri.UUriRef.impl.uentity_id u = ok w) ∧
    (∃ b, uri.UUriRef.impl.has_unnamed_authority u = ok b ∧ b = decide (u.authority_slice.length = 0)) ∧
    (∃ b, uri.UUriRef.impl.has_wildcard_authority u = ok b) ∧
    (∃ b, uri.UUriRef.impl.has_wildcard_entity_type u = ok b) ∧
    (∃ b, uri.UUriRef.impl.has_wildcard_entity_instance u = ok b) ∧
    uri.UUriRef.impl.has_wildcard_version u = ok (decide (u.major_field = uri.WILDCARD_VERSION_MAJOR)) ∧
    uri.UUriRef.impl.has_wildcard_resource_id u = ok (decide (u.resource_field = uri.WILDCARD_RESOURCE_ID)) ∧
    (∃ b, uri.UUriRef.impl.is_wildcard u = ok b ∧
      uri.UUriRef.impl.is_concrete u = ok (!b)) ∧
    (∃ b, uri.UUriRef.impl.is_rpc_method u = ok b ∧
      b = decide (1 ≤ u.resource_field.val ∧ u.resource_field.val ≤ 32767)) ∧
    uri.UUriRef.impl.is_rpc_response u = ok (decide (u.resource_field = 0#u16)) ∧
    (∃ b, uri.UUriRef.impl.is_event u = ok b ∧
      b = decide (32768 ≤ u.resource_field.val ∧ u.resource_field.val ≤ 65534)) ∧
    uri.UUriRef.impl.is_notification_destination u = ok (decide (u.resource_field = 0#u16)) := by
  have hwa : ∃ b, uri.UUriRef.impl.has_wildcard_authority u = ok b := by
    unfold uri.UUriRef.impl.has_wildcard_authority
    dsimp only
    split_ifs
    · obtain ⟨v, hv, _⟩ := byte_or_refines u.authority_slice 0#usize 0#u8
      rw [hv]; simp only [bind_ok]; exact ⟨_, rfl⟩
    · exact ⟨false, rfl⟩
  have hwt : ∃ b, uri.UUriRef.impl.has_wildcard_entity_type u = ok b := by
    unfold uri.UUriRef.impl.has_wildcard_entity_type
    obtain ⟨b, hb, _⟩ := EntityId.has_wildcard_type_refines u.entity_field
    exact ⟨b, hb⟩
  have hwi : ∃ b, uri.UUriRef.impl.has_wildcard_entity_instance u = ok b := by
    unfold uri.UUriRef.impl.has_wildcard_entity_instance
    obtain ⟨b, hb, _⟩ := EntityId.has_wildcard_instance_refines u.entity_field
    exact ⟨b, hb⟩
  refine ⟨?_, ?_, ?_, ?_, ?_, hwa, hwt, hwi, rfl, rfl, ?_, ?_, rfl, ?_, rfl⟩
  · unfold uri.UUriRef.impl.local
    by_cases h0 : iid = 0#u16
    · exact ⟨.Err .ZeroInstanceId, by simp [h0], fun _ => rfl, fun h => absurd h0 h⟩
    · obtain ⟨ei, hei, _⟩ := EntityId.from_parts_refines tid iid
      simp only [h0, ↓reduceIte, lift, bind_ok, hei]
      exact ⟨_, rfl, fun h => False.elim h, fun _ => ⟨_, rfl, rfl, rfl⟩⟩
  · unfold uri.UUriRef.impl.from_str_parts
    obtain ⟨s, hs, hs_eq⟩ := ok_of_spec (as_bytes_spec authStr)
    rw [hs]; simp only [bind_ok]
    have hslen : (Slice.len s).val = authStr.length := by
      rw [Slice.len_val, hs_eq]
    by_cases hgt : Slice.len s > uri.MAX_AUTHORITY_LEN
    · have hgtv : authStr.length > uri.MAX_AUTHORITY_LEN.val := by
        have := (UScalar.lt_equiv uri.MAX_AUTHORITY_LEN (Slice.len s)).mp hgt
        omega
      simp only [hgt, ↓reduceIte]
      exact ⟨.Err .AuthorityTooLong, rfl, fun _ => rfl, fun h => by omega⟩
    · have hlev : authStr.length ≤ uri.MAX_AUTHORITY_LEN.val := by
        have hnot : ¬ uri.MAX_AUTHORITY_LEN.val < authStr.length := fun h =>
          hgt ((UScalar.lt_equiv uri.MAX_AUTHORITY_LEN (Slice.len s)).mpr (by omega))
        omega
      simp only [hgt, ↓reduceIte]
      exact ⟨_, rfl, fun h => by omega, fun _ => by rw [hs_eq]⟩
  · unfold uri.UUriRef.impl.authority_str
    obtain ⟨r, hr, _⟩ := ok_of_spec (UpCoreUri.from_utf8_spec u.authority_slice)
    rw [hr]; simp only [bind_ok]; cases r <;> exact ⟨_, rfl⟩
  · unfold uri.UUriRef.impl.uentity_id
    obtain ⟨w, hw, _⟩ := EntityId.as_u32_refines u.entity_field
    exact ⟨w, hw⟩
  · unfold uri.UUriRef.impl.has_unnamed_authority
    refine ⟨decide (u.authority_slice.length = 0), ?_, rfl⟩
    unfold core.slice.Slice.is_empty; congr 1
  · obtain ⟨ba, hba⟩ := hwa
    obtain ⟨bt, hbt⟩ := hwt
    obtain ⟨bi, hbi⟩ := hwi
    have hwc : ∃ b, uri.UUriRef.impl.is_wildcard u = ok b := by
      unfold uri.UUriRef.impl.is_wildcard
      rw [hba]; simp only [bind_ok]
      cases ba
      · rw [hbt]; simp only [bind_ok]
        cases bt
        · rw [hbi]; simp only [bind_ok]
          cases bi
          · simp only [uri.UUriRef.impl.has_wildcard_version, uri.UUriRef.impl.has_wildcard_resource_id, bind_ok]
            split_ifs <;> exact ⟨_, rfl⟩
          · exact ⟨true, rfl⟩
        · exact ⟨true, rfl⟩
      · exact ⟨true, rfl⟩
    obtain ⟨b, hb⟩ := hwc
    refine ⟨b, hb, ?_⟩
    unfold uri.UUriRef.impl.is_concrete
    rw [hb]; simp only [bind_ok]; cases b <;> rfl
  · unfold uri.UUriRef.impl.is_rpc_method
    split_ifs with h1 h2
    · have h1v : 1 ≤ u.resource_field.val := (UScalar.le_equiv 1#u16 u.resource_field).mp h1
      have h2v : u.resource_field.val ≤ 32767 := (UScalar.le_equiv u.resource_field 32767#u16).mp h2
      exact ⟨true, rfl, by simp [h1v, h2v]⟩
    · have h2v : ¬ u.resource_field.val ≤ 32767 := fun h => h2 ((UScalar.le_equiv u.resource_field 32767#u16).mpr h)
      exact ⟨false, rfl, by simp [h2v]⟩
    · have h1v : ¬ 1 ≤ u.resource_field.val := fun h => h1 ((UScalar.le_equiv 1#u16 u.resource_field).mpr h)
      exact ⟨false, rfl, by simp [h1v]⟩
  · unfold uri.UUriRef.impl.is_event
    split_ifs with h1 h2
    · have h1v : 32768 ≤ u.resource_field.val := (UScalar.le_equiv 32768#u16 u.resource_field).mp h1
      have h2v : u.resource_field.val ≤ 65534 := (UScalar.le_equiv u.resource_field 65534#u16).mp h2
      exact ⟨true, rfl, by simp [h1v, h2v]⟩
    · have h2v : ¬ u.resource_field.val ≤ 65534 := fun h => h2 ((UScalar.le_equiv u.resource_field 65534#u16).mpr h)
      exact ⟨false, rfl, by simp [h2v]⟩
    · have h1v : ¬ 32768 ≤ u.resource_field.val := fun h => h1 ((UScalar.le_equiv 32768#u16 u.resource_field).mpr h)
      exact ⟨false, rfl, by simp [h1v]⟩

theorem uuri_ref_filter_spec (p c : uri.UUriRef) :
    (∃ b, uri.filter.UUriRef.impl.matches p c = ok b) ∧
    (∃ r, uri.filter.UUriRef.impl.checked_match p c = ok r) := by
  obtain ⟨b, hb, _⟩ := UUriRef.matches_refines p c
  refine ⟨⟨b, hb⟩, ?_⟩
  unfold uri.filter.UUriRef.impl.checked_match
  obtain ⟨r1, hr1, _⟩ := UUriRef.validate_refines p
  obtain ⟨r2, hr2, _⟩ := UUriRef.validate_refines c
  rw [hr1]; simp only [bind_ok]
  cases r1 with
  | Err e => exact ⟨.Err e, rfl⟩
  | Ok _ =>
    rw [hr2]; simp only [bind_ok]
    cases r2 with
    | Err e => exact ⟨.Err e, rfl⟩
    | Ok _ => dsimp only; rw [hb]; simp only [bind_ok]; exact ⟨.Ok b, rfl⟩

theorem uuri_error_diag_spec (e : uri.UUriError) :
    uri.UUriError.impl.refusal_code e = ok status.RefusalCode.impl.INVALID_ARGUMENT ∧
    (∃ sc, uri.UUriError.impl.to_status_code e = ok sc ∧ sc.raw = 3#i32) ∧
    (∃ fc, uri.UUriError.impl.fault_code e = ok fc ∧ fc ≠ 0#u32) := by
  refine ⟨rfl, ?_, ?_⟩
  · simp only [uri.UUriError.impl.to_status_code, uri.UUriError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code,
      status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
      status.RefusalCode.impl.INVALID_ARGUMENT, bind_ok]
    exact ⟨_, rfl, rfl⟩
  · cases e <;>
      (simp only [uri.UUriError.impl.fault_code, uri.UUriError.impl.code, uri.UUriError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_URI, diag.FaultCode.impl.FLAG_PROTOCOL,
        status.RefusalCode.impl.INVALID_ARGUMENT, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)

end UpCoreUri.ValuePack
