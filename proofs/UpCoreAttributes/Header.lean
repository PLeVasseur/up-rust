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
  | none => exact ⟨false, rfl, by simp⟩
  | some bytes =>
    obtain ⟨r, hr, hiff⟩ := ct_eq_bytes_spec bytes expected
    exact ⟨r, hr, by simpa using hiff⟩

end UpCoreAttributes
