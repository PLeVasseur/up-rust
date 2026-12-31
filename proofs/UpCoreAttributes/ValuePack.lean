-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UpCoreStatusHex.ValuePack
import UpCoreUri.Headline
import UpCoreAttributes.Endpoint
import UpCoreAttributes.Scalars
import UpCoreAttributes.Text
import UpCoreAttributes.Trace
import UpCoreAttributes.Validate
import UpCoreAttributes.Header
import UpCoreAttributes.Owned
import UpCoreAttributes.Send
import UpCoreTime

/-!
# Attributes value-pack conversions, local endpoints, typed TTL helpers, and error diagnostics
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes UpCoreTime

namespace UpCoreAttributes.ValuePack

theorem local_endpoints_and_traits_spec (u : uri.UUri) (role : attributes.endpoint.EndpointRole)
    (m : attributes.endpoint.MethodAddress)
    (rep : attributes.endpoint.ReplyAddress) (id : uuid.UUID) (ttl : time.TtlMs) :
    (∃ r, attributes.endpoint.check_local_endpoint u role = ok r) ∧
    (∃ r, attributes.endpoint.TopicAddress.impl.local u = ok r) ∧
    (∃ r, attributes.endpoint.MethodAddress.impl.local u = ok r) ∧
    (∃ r, attributes.endpoint.ReplyAddress.impl.local u = ok r) ∧
    attributes.endpoint.UAttributesRef.impl.request_typed id rep m ttl =
      attributes.endpoint.UAttributesRef.impl.request id rep m ttl := by
  have hchk : ∀ rl, ∃ r, attributes.endpoint.check_local_endpoint u rl = ok r := by
    intro rl
    unfold attributes.endpoint.check_local_endpoint
    obtain ⟨bu, hbu, _⟩ := UpCoreUri.Headline.UUri.has_unnamed_authority_refines u
    obtain ⟨ei, hei, _⟩ := UpCoreUri.Headline.UUri.entity_id_refines u
    obtain ⟨bv, hbv, _⟩ := UpCoreUri.Headline.EntityId.is_valid_refines ei
    obtain ⟨bc, hbc, _⟩ := UpCoreUri.Headline.UUri.is_concrete_refines u
    rw [hbu]; simp only [bind_ok]
    cases bu
    · exact ⟨_, rfl⟩
    · simp only [↓reduceIte, hei, hbv, bind_ok]
      cases bv
      · exact ⟨_, rfl⟩
      · simp only [↓reduceIte, hbc, bind_ok]
        cases bc
        · exact ⟨_, rfl⟩
        · simp only [↓reduceIte, check_role_eq]; exact ⟨_, rfl⟩
  refine ⟨hchk role, ?_, ?_, ?_,
    by simp [attributes.endpoint.UAttributesRef.impl.request_typed, time.TtlMs.impl.as_millis]⟩
  · obtain ⟨r, hr⟩ := hchk .Topic
    unfold attributes.endpoint.TopicAddress.impl.local; rw [hr]; simp only [bind_ok]; cases r <;> exact ⟨_, rfl⟩
  · obtain ⟨r, hr⟩ := hchk .Method
    unfold attributes.endpoint.MethodAddress.impl.local; rw [hr]; simp only [bind_ok]; cases r <;> exact ⟨_, rfl⟩
  · obtain ⟨r, hr⟩ := hchk .Reply
    unfold attributes.endpoint.ReplyAddress.impl.local; rw [hr]; simp only [bind_ok]; cases r <;> exact ⟨_, rfl⟩

theorem header_owned_and_text_helpers_spec {N M : Usize}
    (h : attributes.header.UAttributesRef) (a : attributes.owned.UAttributes N M)
    (sink : uri.UUri) (ttl : time.TtlMs) (now : time.EpochMs)
    (rules : attributes.trace.TraceRules) (hasPayload : Bool)
    (dec : attributes.send.SendDecision)
    (tok : attributes.text.TokenBuf N) (tp : attributes.trace.TraceParent M) (bs : Slice U8) :
    attributes.header.UAttributesRef.impl.with_sink h sink = ok { h with sink := some sink } ∧
    attributes.header.UAttributesRef.impl.with_ttl_ms h ttl = ok { h with ttl := ttl } ∧
    (∃ r, attributes.header.UAttributesRef.impl.ttl_ms h = ok r ∧ (r = none ↔ h.ttl.val = 0)) ∧
    (∃ r, attributes.header.UAttributesRef.impl.remaining_ttl_at h now = ok r) ∧
    (∃ r, attributes.header.UAttributesRef.impl.priority_class h = ok r) ∧
    (∃ r a1, attributes.owned.UAttributes.impl.init_validated a h rules hasPayload = ok (r, a1)) ∧
    (∃ r, attributes.owned.UAttributes.impl.ttl_ms a = ok r ∧ (r = none ↔ a.ttl.val = 0)) ∧
    (∃ r, attributes.owned.UAttributes.impl.remaining_ttl_at a now = ok r) ∧
    (∃ r, attributes.owned.UAttributes.impl.priority_class a = ok r) ∧
    attributes.send.SendDecision.impl.handed dec =
      ok (match dec with | .Handed u => some u | _ => none) ∧
    (∃ r tok1, attributes.text.TokenBuf.impl.copy_from_bytes tok bs = ok (r, tok1)) ∧
    attributes.trace.TraceParent.impl.clear tp = ok { text := attributes.text.BoundedText.impl.ZERO M } ∧
    (∃ r tp1, attributes.trace.TraceParent.impl.copy_from_bytes tp bs = ok (r, tp1)) := by
  refine ⟨rfl,
    by simp [attributes.header.UAttributesRef.impl.with_ttl_ms, time.TtlMs.impl.as_millis],
    ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · obtain ⟨r, hr, hiff, _⟩ := ttl_ms_new_spec h.ttl
    exact ⟨r, hr, hiff⟩
  · unfold attributes.header.UAttributesRef.impl.remaining_ttl_at
      attributes.header.UAttributesRef.impl.expiry_status_at
    obtain ⟨s, hs, _⟩ := evaluate_expiry_spec h.id h.ttl now
    have hrem := (expiry_status_accessors_spec s).2.2.2.1
    rw [hs]; simp only [bind_ok, hrem]; exact ⟨_, rfl⟩
  · unfold attributes.header.UAttributesRef.impl.priority_class
    obtain ⟨r, hr, _⟩ := priority_from_i32_spec h.priority
    exact ⟨r, hr⟩
  · unfold attributes.owned.UAttributes.impl.init_validated
    obtain ⟨rv, hrv, _⟩ := validate_with_spec h rules hasPayload
    rw [hrv]; simp only [bind_ok]
    cases rv with
    | Err ve =>
      dsimp only
      have hsc : ∃ sc, attributes.validate.UAttributesValidationError.impl.to_status_code ve = ok sc := by
        simp only [attributes.validate.UAttributesValidationError.impl.to_status_code,
          attributes.validate.UAttributesValidationError.impl.refusal_code,
          status.RefusalCode.impl.to_status_code,
          status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
          status.RefusalCode.impl.INVALID_ARGUMENT, bind_ok]
        exact ⟨_, rfl⟩
      obtain ⟨sc, hsc⟩ := hsc
      rw [hsc]; simp only [bind_ok]; exact ⟨.Err sc, a, rfl⟩
    | Ok _ =>
      dsimp only
      obtain ⟨rc, a1, hrc, _⟩ := copy_from_raw_ref_spec a h
      rw [hrc]; simp only [bind_ok]
      cases rc with
      | Ok _ => exact ⟨.Ok (), a1, rfl⟩
      | Err ae =>
        have hsc : ∃ sc, attributes.UAttributesError.impl.to_status_code ae = ok sc := by
          cases ae <;> (
            simp only [attributes.UAttributesError.impl.to_status_code,
              attributes.UAttributesError.impl.refusal_code,
              status.RefusalCode.impl.to_status_code,
              status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
              status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.RESOURCE_EXHAUSTED, bind_ok]
            exact ⟨_, rfl⟩)
        obtain ⟨sc, hsc⟩ := hsc
        change ∃ r a1_1, (do
          let uc ← attributes.UAttributesError.impl.to_status_code ae
          ok (core.result.Result.Err uc, a1)) = ok (r, a1_1)
        rw [hsc]; simp only [bind_ok]; exact ⟨.Err sc, a1, rfl⟩
  · obtain ⟨r, hr, hiff, _⟩ := ttl_ms_new_spec a.ttl
    exact ⟨r, hr, hiff⟩
  · unfold attributes.owned.UAttributes.impl.remaining_ttl_at
      attributes.owned.UAttributes.impl.expiry_status_at
    obtain ⟨s, hs, _⟩ := evaluate_expiry_spec a.id a.ttl now
    have hrem := (expiry_status_accessors_spec s).2.2.2.1
    rw [hs]; simp only [bind_ok, hrem]; exact ⟨_, rfl⟩
  · unfold attributes.owned.UAttributes.impl.priority_class
    obtain ⟨r, hr, _⟩ := priority_from_i32_spec a.priority
    exact ⟨r, hr⟩
  · cases dec <;> rfl
  · unfold attributes.text.TokenBuf.impl.copy_from_bytes
    by_cases h1 : Slice.len bs > N
    · exact ⟨.Err .TokenTooLong, tok, by simp [h1]⟩
    · by_cases h2 : Slice.len bs > attributes.text.MAX_TEXT_LEN
      · exact ⟨.Err .TokenTooLong, tok, by simp [h1, h2]⟩
      · have hfit : TextFits N bs := by
          have h1' : ¬ N.val < bs.val.length := fun h =>
            h1 ((UScalar.lt_equiv N (Slice.len bs)).mpr (by simpa [Slice.len_val] using h))
          have h2' : ¬ attributes.text.MAX_TEXT_LEN.val < bs.val.length := fun h =>
            h2 ((UScalar.lt_equiv attributes.text.MAX_TEXT_LEN (Slice.len bs)).mpr (by simpa [Slice.len_val] using h))
          rw [max_text_len_val] at h2'
          simp only [TextFits, Slice.length]; omega
        have hcp := (bounded_copy_from_bytes_spec tok.text bs).1 hfit
        exact ⟨.Ok (), { text := canonBounded bs hfit.1 }, by simp [h1, h2, hcp]⟩
  · unfold attributes.trace.TraceParent.impl.clear
    rw [bounded_clear_spec tp.text]; simp only [bind_ok]
  · unfold attributes.trace.TraceParent.impl.copy_from_bytes
    by_cases h1 : Slice.len bs > M
    · exact ⟨.Err .TraceParentTooLong, tp, by simp [h1]⟩
    · by_cases h2 : Slice.len bs > attributes.text.MAX_TEXT_LEN
      · exact ⟨.Err .TraceParentTooLong, tp, by simp [h1, h2]⟩
      · have hfit : TextFits M bs := by
          have h1' : ¬ M.val < bs.val.length := fun h =>
            h1 ((UScalar.lt_equiv M (Slice.len bs)).mpr (by simpa [Slice.len_val] using h))
          have h2' : ¬ attributes.text.MAX_TEXT_LEN.val < bs.val.length := fun h =>
            h2 ((UScalar.lt_equiv attributes.text.MAX_TEXT_LEN (Slice.len bs)).mpr (by simpa [Slice.len_val] using h))
          rw [max_text_len_val] at h2'
          simp only [TextFits, Slice.length]; omega
        have hcp := (bounded_copy_from_bytes_spec tp.text bs).1 hfit
        exact ⟨.Ok (), { text := canonBounded bs hfit.1 }, by simp [h1, h2, hcp]⟩

theorem attributes_errors_diag_spec (ae : attributes.UAttributesError)
    (ee : attributes.endpoint.EndpointError) (be : attributes.owned.BudgetExceeded)
    (sr : attributes.send.SendRefusal) (te : attributes.trace.TraceParentError)
    (ve : attributes.validate.UAttributesValidationError) :
    (∃ rc, attributes.UAttributesError.impl.refusal_code ae = ok rc ∧ rc.refused_code ≠ .Ok) ∧
    (∃ sc, attributes.UAttributesError.impl.to_status_code ae = ok sc ∧ sc.raw ≠ 0#i32) ∧
    (∃ fc, attributes.UAttributesError.impl.fault_code ae = ok fc ∧ fc ≠ 0#u32) ∧
    attributes.endpoint.EndpointError.impl.refusal_code ee = ok status.RefusalCode.impl.INVALID_ARGUMENT ∧
    (∃ sc, attributes.endpoint.EndpointError.impl.to_status_code ee = ok sc ∧ sc.raw = 3#i32) ∧
    (∃ fc, attributes.endpoint.EndpointError.impl.fault_code ee = ok fc ∧ fc ≠ 0#u32) ∧
    (∃ fc, attributes.owned.BudgetExceeded.impl.fault_code be = ok fc ∧ fc ≠ 0#u32) ∧
    attributes.send.SendRefusal.impl.refusal_code sr = ok sr.code ∧
    (∃ sc, attributes.send.SendRefusal.impl.to_status_code sr = ok sc) ∧
    (∃ fc, attributes.send.SendRefusal.impl.fault_code sr = ok fc) ∧
    attributes.trace.TraceParentError.impl.refusal_code te = ok status.RefusalCode.impl.INVALID_ARGUMENT ∧
    (∃ sc, attributes.trace.TraceParentError.impl.to_status_code te = ok sc ∧ sc.raw = 3#i32) ∧
    (∃ fc, attributes.trace.TraceParentError.impl.fault_code te = ok fc ∧ fc ≠ 0#u32) ∧
    attributes.validate.UAttributesValidationError.impl.refusal_code ve = ok status.RefusalCode.impl.INVALID_ARGUMENT ∧
    (∃ sc, attributes.validate.UAttributesValidationError.impl.to_status_code ve = ok sc ∧ sc.raw = 3#i32) ∧
    (∃ fc, attributes.validate.UAttributesValidationError.impl.fault_code ve = ok fc ∧ fc ≠ 0#u32) := by
  refine ⟨?_, ?_, ?_, rfl, ?_, ?_, ?_, rfl, ?_, ?_, rfl, ?_, ?_, rfl, ?_, ?_⟩
  · cases ae <;> exact ⟨_, rfl, by
      simp [status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.RESOURCE_EXHAUSTED]⟩
  · cases ae <;>
      (simp only [attributes.UAttributesError.impl.to_status_code, attributes.UAttributesError.impl.refusal_code,
        status.RefusalCode.impl.to_status_code,
        status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
        status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.RESOURCE_EXHAUSTED, bind_ok]
       exact ⟨_, rfl, by decide⟩)
  · cases ae <;>
      (simp only [attributes.UAttributesError.impl.fault_code, attributes.UAttributesError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_ATTRIBUTES, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
        diag.FaultCode.impl.FLAG_PROTOCOL, status.RefusalCode.impl.INVALID_ARGUMENT,
        status.RefusalCode.impl.RESOURCE_EXHAUSTED, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)
  · simp only [attributes.endpoint.EndpointError.impl.to_status_code,
      attributes.endpoint.EndpointError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code,
      status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
      status.RefusalCode.impl.INVALID_ARGUMENT, bind_ok]
    exact ⟨_, rfl, rfl⟩
  · cases ee <;>
      (simp only [attributes.endpoint.EndpointError.impl.fault_code,
        attributes.endpoint.EndpointError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_ENDPOINT, diag.FaultCode.impl.FLAG_PROTOCOL,
        status.RefusalCode.impl.INVALID_ARGUMENT, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)
  · cases h : be.field <;>
      (simp only [attributes.owned.BudgetExceeded.impl.fault_code, h,
        attributes.owned.BudgetExceeded.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_ATTRIBUTES, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
        status.RefusalCode.impl.RESOURCE_EXHAUSTED, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)
  · cases h : sr.code.refused_code <;>
      (simp only [attributes.send.SendRefusal.impl.to_status_code,
        status.RefusalCode.impl.to_status_code,
        status.UStatusCode.impl.from_code, status.UCode.impl.to_i32, h, bind_ok]
       exact ⟨_, rfl⟩)
  · cases h : sr.code.refused_code <;>
      (simp only [attributes.send.SendRefusal.impl.fault_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_VALIDATION, diag.DETAIL_SEND_REFUSAL,
        diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
        diag.FaultCode.impl.FLAG_PROTOCOL, diag.FaultCode.impl.FLAG_SECURITY,
        diag.FaultCode.impl.FLAG_INTEGRITY, h, lift, bind_ok]
       obtain ⟨p, hp, _⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp⟩)
  · simp only [attributes.trace.TraceParentError.impl.to_status_code,
      attributes.trace.TraceParentError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code,
      status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
      status.RefusalCode.impl.INVALID_ARGUMENT, bind_ok]
    exact ⟨_, rfl, rfl⟩
  · cases te <;>
      (simp only [attributes.trace.TraceParentError.impl.fault_code,
        attributes.trace.TraceParentError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_TRACE_PARENT, diag.FaultCode.impl.FLAG_PROTOCOL,
        status.RefusalCode.impl.INVALID_ARGUMENT, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)
  · simp only [attributes.validate.UAttributesValidationError.impl.to_status_code,
      attributes.validate.UAttributesValidationError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code,
      status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
      status.RefusalCode.impl.INVALID_ARGUMENT, bind_ok]
    exact ⟨_, rfl, rfl⟩
  · cases ve <;>
      (simp only [attributes.validate.UAttributesValidationError.impl.fault_code,
        attributes.validate.UAttributesValidationError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_VALIDATION, diag.FaultCode.impl.FLAG_PROTOCOL,
        status.RefusalCode.impl.INVALID_ARGUMENT, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)

end UpCoreAttributes.ValuePack
