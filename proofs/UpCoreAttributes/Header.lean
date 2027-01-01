-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Validate

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol UPProtocol.Basics

namespace UpCoreAttributes

/-- A typed priority sets the corresponding rank. No other header field changes. -/
theorem with_priority_spec (v : attributes.header.UAttributesRef) (p : attributes.kind.UPriority) :
    ∃ i r, attributes.kind.UPriority.impl.to_i32 p = ok i ∧
      attributes.header.UAttributesRef.impl.with_priority v p = ok r ∧
      r = { v with priority := i } ∧
      absView r = ({ absView v with priority := Int32.ofNat (absPriority (some p)).rank } : UAttributes) := by
  obtain ⟨i, hi, hp⟩ := priority_to_i32_spec p
  refine ⟨i, {v with priority := i}, hi, ?_, rfl, ?_⟩
  · simp only [attributes.header.UAttributesRef.impl.with_priority, hi, bind_ok]
  · rw [← hp]; rfl

theorem with_ttl_spec (v : attributes.header.UAttributesRef) (x : U32) :
    ∃ r, attributes.header.UAttributesRef.impl.with_ttl v x = ok r ∧
      r = { v with ttl := x } ∧
      absView r = ({ absView v with ttl := absU32 x } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem with_encoding_spec (v : attributes.header.UAttributesRef) (x : attributes.encoding.EncodingId) :
    ∃ r, attributes.header.UAttributesRef.impl.with_encoding v x = ok r ∧
      r = { v with encoding := some x } ∧
      absView r = ({ absView v with encoding := some (absU16 x) } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem with_traceparent_spec (v : attributes.header.UAttributesRef) (x : Slice U8) :
    ∃ r, attributes.header.UAttributesRef.impl.with_traceparent v x = ok r ∧
      r = { v with traceparent := some x } ∧
      absView r = ({ absView v with traceparent := some (absString x) } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem with_token_spec (v : attributes.header.UAttributesRef) (x : Slice U8) :
    ∃ r, attributes.header.UAttributesRef.impl.with_token v x = ok r ∧
      r = { v with token := some x } ∧
      absView r = ({ absView v with token := some (absString x) } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem with_permission_level_spec (v : attributes.header.UAttributesRef) (x : U32) :
    ∃ r, attributes.header.UAttributesRef.impl.with_permission_level v x = ok r ∧
      r = { v with permission_level := some x } ∧
      absView r = ({ absView v with permissionLevel := some (absU32 x) } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem with_commstatus_spec (v : attributes.header.UAttributesRef) (x : status.UStatusCode) :
    ∃ r, attributes.header.UAttributesRef.impl.with_commstatus v x = ok r ∧
      r = { v with commstatus := some x } ∧
      absView r = ({ absView v with commstatus := some (absI32 x.raw) } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem header_expose_token_spec (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UAttributesRef.impl.expose_token v = ok r ∧
      r = v.token ∧ r.map absString = (absView v).token :=
  ⟨v.token, rfl, rfl, rfl⟩

theorem header_token_ct_eq_spec (v : attributes.header.UAttributesRef) (expected : Slice U8) :
    ∃ r, attributes.header.UAttributesRef.impl.token_ct_eq v expected = ok r ∧
      (r = true ↔ v.token = some expected) := by
  unfold attributes.header.UAttributesRef.impl.token_ct_eq
  cases ht : v.token with
  | none =>
    obtain ⟨r, hr, -⟩ := ct_eq_bytes_spec expected expected
    exact ⟨false, by simp [hr], by simp⟩
  | some bytes =>
    obtain ⟨r, hr, hiff⟩ := ct_eq_bytes_spec bytes expected
    exact ⟨r, hr, by simpa using hiff⟩

theorem with_sink_spec (v : attributes.header.UAttributesRef) (x : uri.UUri) :
    ∃ r, attributes.header.UAttributesRef.impl.with_sink v x = ok r ∧
      r = { v with sink := some x } ∧
      absView r = ({ absView v with sink := some (UpCoreUri.absUUri x) } : UAttributes) :=
  ⟨_, rfl, rfl, rfl⟩

theorem with_ttl_ms_spec (v : attributes.header.UAttributesRef) (x : time.TtlMs) :
    ∃ r, attributes.header.UAttributesRef.impl.with_ttl_ms v x = ok r ∧
      r = { v with ttl := x } ∧
      absView r = ({ absView v with ttl := absU32 x } : UAttributes) :=
  ⟨_, by simp [attributes.header.UAttributesRef.impl.with_ttl_ms, time.TtlMs.impl.as_millis],
    rfl, rfl⟩

/-! ## `UMessage` builders and accessors -/

theorem optional_payload_len_spec (p : Option (Slice U8)) :
    attributes.header.optional_payload_len p = ok (p.map Slice.len) := by
  cases p <;> rfl

theorem umessage_empty_spec :
    attributes.header.UMessage.impl.empty = ok { attributes := none, payload := none } := rfl

theorem umessage_new_spec (h : attributes.header.UAttributesRef) (p : Option (Slice U8)) :
    attributes.header.UMessage.impl.new h p = ok { attributes := some h, payload := p } := rfl

theorem umessage_with_payload_spec (m : attributes.header.UMessage)
    (enc : attributes.encoding.EncodingId) (p : Slice U8) :
    attributes.header.UMessage.impl.with_payload m enc p =
      ok { attributes := m.attributes.map (fun h => { h with encoding := some enc }),
           payload := some p } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_payload,
    attributes.header.UAttributesRef.impl.with_encoding]

theorem umessage_with_sink_spec (m : attributes.header.UMessage) (x : uri.UUri) :
    attributes.header.UMessage.impl.with_sink m x =
      ok { m with attributes := m.attributes.map (fun h => { h with sink := some x }) } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_sink,
    attributes.header.UAttributesRef.impl.with_sink]

theorem umessage_with_priority_spec (m : attributes.header.UMessage)
    (p : attributes.kind.UPriority) :
    ∃ i, attributes.kind.UPriority.impl.to_i32 p = ok i ∧
      attributes.header.UMessage.impl.with_priority m p =
        ok { m with attributes := m.attributes.map (fun h => { h with priority := i }) } := by
  obtain ⟨i, hi, -⟩ := priority_to_i32_spec p
  refine ⟨i, hi, ?_⟩
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_priority,
    attributes.header.UAttributesRef.impl.with_priority, hi]

theorem umessage_with_ttl_spec (m : attributes.header.UMessage) (x : time.TtlMs) :
    attributes.header.UMessage.impl.with_ttl m x =
      ok { m with attributes := m.attributes.map (fun h => { h with ttl := x }) } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_ttl,
    attributes.header.UAttributesRef.impl.with_ttl_ms, time.TtlMs.impl.as_millis]

theorem umessage_with_token_spec (m : attributes.header.UMessage) (x : Slice U8) :
    attributes.header.UMessage.impl.with_token m x =
      ok { m with attributes := m.attributes.map (fun h => { h with token := some x }) } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_token,
    attributes.header.UAttributesRef.impl.with_token]

theorem umessage_with_permission_level_spec (m : attributes.header.UMessage) (x : U32) :
    attributes.header.UMessage.impl.with_permission_level m x =
      ok { m with attributes := m.attributes.map (fun h => { h with permission_level := some x }) } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_permission_level,
    attributes.header.UAttributesRef.impl.with_permission_level]

theorem umessage_with_commstatus_spec (m : attributes.header.UMessage) (x : status.UStatusCode) :
    attributes.header.UMessage.impl.with_commstatus m x =
      ok { m with attributes := m.attributes.map (fun h => { h with commstatus := some x }) } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_commstatus,
    attributes.header.UAttributesRef.impl.with_commstatus]

theorem umessage_with_traceparent_spec (m : attributes.header.UMessage) (x : Slice U8) :
    attributes.header.UMessage.impl.with_traceparent m x =
      ok { m with attributes := m.attributes.map (fun h => { h with traceparent := some x }) } := by
  rcases m with ⟨a, pay⟩
  cases a <;> simp [attributes.header.UMessage.impl.with_traceparent,
    attributes.header.UAttributesRef.impl.with_traceparent]

theorem umessage_attributes_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.attributes m = ok m.attributes := by
  unfold attributes.header.UMessage.impl.attributes
  cases m.attributes <;> rfl

theorem umessage_payload_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.payload m = ok m.payload := rfl

theorem umessage_payload_len_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.payload_len m = ok (m.payload.map Slice.len) :=
  optional_payload_len_spec m.payload

theorem umessage_kind_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.kind m = ok (m.attributes.bind (·.kind)) := by
  unfold attributes.header.UMessage.impl.kind
  cases m.attributes <;> rfl

theorem umessage_id_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.id m = ok (m.attributes.bind (·.id)) := by
  unfold attributes.header.UMessage.impl.id
  cases m.attributes <;> rfl

theorem umessage_source_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.source m = ok (m.attributes.bind (·.source)) := by
  unfold attributes.header.UMessage.impl.source
  cases m.attributes <;> rfl

theorem umessage_sink_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.sink m = ok (m.attributes.bind (·.sink)) := by
  unfold attributes.header.UMessage.impl.sink
  cases m.attributes <;> rfl

theorem umessage_encoding_spec (m : attributes.header.UMessage) :
    attributes.header.UMessage.impl.encoding m = ok (m.attributes.bind (·.encoding)) := by
  unfold attributes.header.UMessage.impl.encoding
  cases m.attributes <;> rfl

theorem same_uuid_const_spec (a b : uuid.UUID) :
    attributes.header.same_uuid_const a b = ok (decide (UpCoreUuid.absUuid a = UpCoreUuid.absUuid b)) := by
  unfold attributes.header.same_uuid_const
  obtain ⟨ma, hma, hmv⟩ := ok_of_spec (UpCoreUuid.msb_spec a)
  obtain ⟨mb, hmb, hmbv⟩ := ok_of_spec (UpCoreUuid.msb_spec b)
  obtain ⟨la, hla, hlav⟩ := ok_of_spec (UpCoreUuid.lsb_spec a)
  obtain ⟨lb, hlb, hlbv⟩ := ok_of_spec (UpCoreUuid.lsb_spec b)
  rw [hma, bind_ok, hmb, bind_ok]
  have hm_iff : ma = mb ↔ (UpCoreUuid.absUuid a).msb = (UpCoreUuid.absUuid b).msb := by
    constructor
    · intro h; apply Fin.ext; rw [← hmv, ← hmbv, h]
    · intro h; apply UScalar.eq_of_val_eq; rw [hmv, hmbv, h]
  have hl_iff : la = lb ↔ (UpCoreUuid.absUuid a).lsb = (UpCoreUuid.absUuid b).lsb := by
    constructor
    · intro h; apply Fin.ext; rw [← hlav, ← hlbv, h]
    · intro h; apply UScalar.eq_of_val_eq; rw [hlav, hlbv, h]
  have hu_iff : UpCoreUuid.absUuid a = UpCoreUuid.absUuid b ↔
      (UpCoreUuid.absUuid a).msb = (UpCoreUuid.absUuid b).msb ∧
      (UpCoreUuid.absUuid a).lsb = (UpCoreUuid.absUuid b).lsb := by
    cases UpCoreUuid.absUuid a; cases UpCoreUuid.absUuid b; simp
  by_cases hm : ma = mb
  · rw [ite_eq_left hm, hla, bind_ok, hlb, bind_ok]
    congr 1
    rw [Bool.eq_iff_iff, decide_eq_true_iff, decide_eq_true_iff, hu_iff, ← hm_iff, ← hl_iff]
    exact ⟨fun h => ⟨hm, h⟩, fun h => h.2⟩
  · rw [ite_eq_right hm]
    congr 1
    symm
    rw [decide_eq_false_iff_not, hu_iff, ← hm_iff]
    exact fun h => hm h.1

theorem header_priority_class_spec (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UAttributesRef.impl.priority_class v = ok r ∧
      (okValue r).isSome = priorityInDomain (absI32 v.priority) ∧
      (∀ p, r = .Ok p → Int32.ofNat (absPriority p).rank = absI32 v.priority) ∧
      ∀ e, r = .Err e → e = attributes.UAttributesError.UnknownPriority :=
  priority_from_i32_spec v.priority

theorem with_ucode_spec (v : attributes.header.UAttributesRef) (code : status.UCode) :
    ∃ sc r, status.UStatusCode.impl.from_code code = ok sc ∧
      attributes.header.UAttributesRef.impl.with_ucode v code = ok r ∧
      r = { v with commstatus := some sc } ∧
      absI32 sc.raw = ofUCode (absUCode code) ∧
      absView r = ({ absView v with commstatus := some (absI32 sc.raw) } : UAttributes) := by
  cases code <;>
    simp only [attributes.header.UAttributesRef.impl.with_ucode, status.UStatusCode.impl.from_code,
      status.UCode.impl.to_i32, bind_ok] <;>
    exact ⟨_, _, rfl, rfl, rfl, by decide, rfl⟩

end UpCoreAttributes
