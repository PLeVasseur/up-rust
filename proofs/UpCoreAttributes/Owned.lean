-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Validate

/-!
# Owned headers: a copy is exact or refused, and reads back as the header it was made from

`UAttributes<TOKEN_CAP, TRACE_CAP>` has private fields, and `from_ref` is its only constructor.
`ownedView` is the borrowed header that an owned one lends. The results quantify over both
capacities, so they hold for the defaults of 2048 and 128 bytes and for every other choice.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid
open UpCoreUri (absUUri)

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- The token of a borrowed header fits a capacity. -/
def TokenFits (N : Usize) (v : attributes.header.UAttributesRef) : Prop :=
  ∀ s ∈ v.token, s.length ≤ N.val

/-- The traceparent of a borrowed header fits a capacity. -/
def TraceFits (M : Usize) (v : attributes.header.UAttributesRef) : Prop :=
  ∀ s ∈ v.traceparent, s.length ≤ M.val

/-- The borrowed header that an owned header lends. -/
def ownedView {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.header.UAttributesRef where
  kind := a.kind
  id := a.id
  source := a.source
  sink := a.sink
  priority := a.priority
  ttl := a.ttl
  permission_level := a.permission_level
  token := a.token.map tokenBytes
  request_id := a.request_id
  commstatus := a.commstatus
  traceparent := a.traceparent.map traceBytes
  encoding := a.encoding

theorem copy_uuri_spec (o : Option uri.UUri) :
    ∃ r, attributes.owned.copy_uuri o = ok r ∧ r = o ∧ r.map absUUri = o.map absUUri := by
  refine ⟨o, ?_, rfl, rfl⟩
  unfold attributes.owned.copy_uuri
  cases o with
  | none => rfl
  | some u =>
    obtain ⟨r, hr, rfl⟩ := ok_of_spec (UpCoreUri.uuri_clone_spec u)
    simp only [hr, bind_ok]

theorem copy_uuri_eq (o : Option uri.UUri) : attributes.owned.copy_uuri o = ok o := by
  obtain ⟨r, hr, rfl, _⟩ := copy_uuri_spec o
  exact hr

/-- `from_ref` copies a header whose text fits, and the copy lends that header again. It refuses
a token above `N` bytes with `TokenTooLong`, and otherwise a traceparent above `M` bytes with
`TraceParentTooLong`. No case returns a shortened copy. -/
theorem from_ref_spec (N M : Usize) (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.owned.UAttributes.impl.from_ref N M v = ok r ∧
      (TokenFits N v → TraceFits M v →
        ∃ a, r = .Ok a ∧ ownedView a = v ∧ absView (ownedView a) = absView v) ∧
      (¬ TokenFits N v → r = .Err attributes.UAttributesError.TokenTooLong) ∧
      (TokenFits N v → ¬ TraceFits M v →
        r = .Err attributes.UAttributesError.TraceParentTooLong) := by
  rcases v with ⟨kind, id, source, sink, priority, ttl, pl, token, rid, cs, tp, enc⟩
  unfold attributes.owned.UAttributes.impl.from_ref
  simp only [copy_uuri_eq, TokenFits, TraceFits]
  have tokenCase : ∀ tb : Slice U8, (tb.length ≤ N.val ∧
        ∃ t, attributes.text.TokenBuf.impl.from_bytes N tb = ok (.Ok t) ∧ tokenBytes t = tb) ∨
      (N.val < tb.length ∧
        attributes.text.TokenBuf.impl.from_bytes N tb = ok (.Err .TokenTooLong)) := by
    intro tb
    obtain ⟨r, hr, hfit, hover⟩ := token_from_bytes_spec N tb
    by_cases h : tb.length ≤ N.val
    · obtain ⟨t, rfl, _, ht⟩ := hfit h
      exact Or.inl ⟨h, t, hr, ht⟩
    · rw [hover (by omega)] at hr
      exact Or.inr ⟨by omega, hr⟩
  have traceCase : ∀ tb : Slice U8, (tb.length ≤ M.val ∧
        ∃ t, attributes.trace.TraceParent.impl.from_bytes M tb = ok (.Ok t) ∧ traceBytes t = tb) ∨
      (M.val < tb.length ∧
        attributes.trace.TraceParent.impl.from_bytes M tb = ok (.Err .TraceParentTooLong)) := by
    intro tb
    obtain ⟨r, hr, hfit, hover⟩ := trace_from_bytes_spec M tb
    by_cases h : tb.length ≤ M.val
    · obtain ⟨t, rfl, _, ht⟩ := hfit h
      exact Or.inl ⟨h, t, hr, ht⟩
    · rw [hover (by omega)] at hr
      exact Or.inr ⟨by omega, hr⟩
  rcases token with _ | tb
  · rcases tp with _ | pb
    · simp only [bind_ok]
      exact ⟨_, rfl, fun _ _ => ⟨_, rfl, rfl, rfl⟩, by simp, by simp⟩
    · rcases traceCase pb with ⟨h, t, ht, hb⟩ | ⟨h, ht⟩ <;> simp only [ht, bind_ok]
      · refine ⟨_, rfl, fun _ _ => ⟨_, rfl, ?_, ?_⟩, by simp, by simp [h]⟩ <;>
          simp [ownedView, hb]
      · exact ⟨_, rfl, fun _ h2 => absurd (h2 pb rfl) (by omega), by simp, fun _ _ => rfl⟩
  · rcases tokenCase tb with ⟨h1, t1, ht1, hb1⟩ | ⟨h1, ht1⟩ <;> simp only [ht1, bind_ok]
    · rcases tp with _ | pb
      · refine ⟨_, rfl, fun _ _ => ⟨_, rfl, ?_, ?_⟩, by simp [h1], by simp⟩ <;>
          simp [ownedView, hb1]
      · rcases traceCase pb with ⟨h, t, ht, hb⟩ | ⟨h, ht⟩ <;> simp only [ht, bind_ok]
        · refine ⟨_, rfl, fun _ _ => ⟨_, rfl, ?_, ?_⟩, by simp [h1], by simp [h]⟩ <;>
            simp [ownedView, hb, hb1]
        · exact ⟨_, rfl, fun _ h2 => absurd (h2 pb rfl) (by omega), by simp [h1],
            fun _ _ => rfl⟩
    · exact ⟨_, rfl, fun h2 _ => absurd (h2 tb rfl) (by omega), fun _ => rfl,
        fun h2 _ => absurd (h2 tb rfl) (by omega)⟩

/-! ## Borrowing back -/

theorem source_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.source a = ok a.source := by
  unfold attributes.owned.UAttributes.impl.source; cases a.source <;> rfl

theorem sink_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.sink a = ok a.sink := by
  unfold attributes.owned.UAttributes.impl.sink; cases a.sink <;> rfl

theorem token_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.token a = ok (a.token.map tokenBytes) := by
  unfold attributes.owned.UAttributes.impl.token
  cases a.token with
  | none => rfl
  | some t => simp [token_as_bytes_eq]

theorem traceparent_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.traceparent a = ok (a.traceparent.map traceBytes) := by
  unfold attributes.owned.UAttributes.impl.traceparent
  cases a.traceparent with
  | none => rfl
  | some t => simp [trace_as_bytes_eq]

theorem as_attributes_ref_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.as_attributes_ref a = ok (ownedView a) := by
  unfold attributes.owned.UAttributes.impl.as_attributes_ref
  simp only [source_eq, sink_eq, token_eq, traceparent_eq, bind_ok]
  rfl

/-- `as_attributes_ref` cannot fail, and for a header made by `from_ref` it lends exactly the
header that was copied. -/
theorem as_attributes_ref_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.as_attributes_ref a = ok r ∧ r = ownedView a ∧
      ∀ v, attributes.owned.UAttributes.impl.from_ref N M v = ok (.Ok a) →
        r = v ∧ absView r = absView v := by
  refine ⟨ownedView a, as_attributes_ref_eq a, rfl, ?_⟩
  intro v h
  obtain ⟨r, hr, hfit, hover, htr⟩ := from_ref_spec N M v
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have htf : TokenFits N v := by
    by_contra hh; have := hover hh; cases this
  have hpf : TraceFits M v := by
    by_contra hh; have := htr htf hh; cases this
  obtain ⟨a', ha', hv, hv'⟩ := hfit htf hpf
  cases ha'
  exact ⟨hv, hv'⟩

/-! ## Getters: each reads the field of the header that `as_attributes_ref` lends -/

theorem kind_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.kind a = ok r ∧
      absKind r = (absView (ownedView a)).kind := ⟨_, rfl, rfl⟩
theorem id_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.id a = ok r ∧
      r.map absUuid = (absView (ownedView a)).id := ⟨_, rfl, rfl⟩
theorem source_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.source a = ok r ∧
      r.map absUUri = (absView (ownedView a)).source := ⟨_, source_eq a, rfl⟩
theorem sink_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.sink a = ok r ∧
      r.map absUUri = (absView (ownedView a)).sink := ⟨_, sink_eq a, rfl⟩
theorem priority_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.priority a = ok r ∧
      absI32 r = (absView (ownedView a)).priority := ⟨_, rfl, rfl⟩
theorem ttl_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.ttl a = ok r ∧
      absU32 r = (absView (ownedView a)).ttl := ⟨_, rfl, rfl⟩
theorem permission_level_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.permission_level a = ok r ∧
      r.map absU32 = (absView (ownedView a)).permissionLevel := ⟨_, rfl, rfl⟩
theorem token_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.token a = ok r ∧
      r.map absString = (absView (ownedView a)).token := ⟨_, token_eq a, rfl⟩
theorem request_id_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.request_id a = ok r ∧
      r.map absUuid = (absView (ownedView a)).requestId := ⟨_, rfl, rfl⟩
theorem commstatus_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.commstatus a = ok r ∧
      r.map (fun c => absI32 c.raw) = (absView (ownedView a)).commstatus := ⟨_, rfl, rfl⟩
theorem traceparent_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.traceparent a = ok r ∧
      r.map absString = (absView (ownedView a)).traceparent := ⟨_, traceparent_eq a, rfl⟩
theorem encoding_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.encoding a = ok r ∧
      r.map absU16 = (absView (ownedView a)).encoding := ⟨_, rfl, rfl⟩

/-! ## Validation of an owned header is validation of the header it lends -/

theorem owned_validate_with_spec {N M : Usize} (a : attributes.owned.UAttributes N M)
    (rules : attributes.trace.TraceRules) (hasPayload : Bool) :
    ∃ r, attributes.owned.UAttributes.impl.validate_with a rules hasPayload = ok r ∧
      r = verdict rules (ownedView a) hasPayload ∧
      (r = .Ok () ↔ validWith (absRules rules) (absView (ownedView a)) hasPayload = true) := by
  unfold attributes.owned.UAttributes.impl.validate_with
  rw [as_attributes_ref_eq]
  simp only [bind_ok]
  exact validate_with_spec _ _ _

theorem owned_validate_spec {N M : Usize} (a : attributes.owned.UAttributes N M)
    (hasPayload : Bool) :
    ∃ r, attributes.owned.UAttributes.impl.validate a hasPayload = ok r ∧
      r = verdict .KnownPrefix (ownedView a) hasPayload ∧
      (r = .Ok () ↔ valid (absView (ownedView a)) hasPayload = true) := by
  unfold attributes.owned.UAttributes.impl.validate
  rw [as_attributes_ref_eq]
  simp only [bind_ok]
  exact validate_spec _ _

theorem owned_is_valid_with_eq {N M : Usize} (a : attributes.owned.UAttributes N M)
    (rules : attributes.trace.TraceRules) (hasPayload : Bool) :
    attributes.owned.UAttributes.impl.is_valid_with a rules hasPayload =
      ok (validWith (absRules rules) (absView (ownedView a)) hasPayload) := by
  unfold attributes.owned.UAttributes.impl.is_valid_with
  rw [as_attributes_ref_eq]
  simp only [bind_ok]
  exact is_valid_with_eq _ _ _

theorem owned_is_valid_eq {N M : Usize} (a : attributes.owned.UAttributes N M)
    (hasPayload : Bool) :
    attributes.owned.UAttributes.impl.is_valid a hasPayload =
      ok (valid (absView (ownedView a)) hasPayload) := by
  unfold attributes.owned.UAttributes.impl.is_valid
  rw [as_attributes_ref_eq]
  simp only [bind_ok]
  exact is_valid_eq _ _

/-! ## The empty header -/

theorem empty_eq : attributes.header.UAttributesRef.impl.empty = ok
    { kind := none, id := none, source := none, sink := none, priority := 0#i32, ttl := 0#u32,
      permission_level := none, token := none, request_id := none, commstatus := none,
      traceparent := none, encoding := none } := rfl

/-- `UAttributesRef::empty` denotes the specification header with the unset kind and every
optional field absent or zero, which is never valid. -/
theorem empty_spec :
    ∃ r, attributes.header.UAttributesRef.impl.empty = ok r ∧
      absView r = { kind := .unspecified } ∧
      ∀ policy p, validWith policy (absView r) p = false := by
  refine ⟨_, rfl, ?_, ?_⟩
  · simp only [absView, absKind]; rfl
  · intro policy p
    simp [validWith, shape, absView, absKind]

/-! ## `Clone`: every clone returns its argument -/

theorem attributes_ref_clone_spec (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UAttributesRef.Insts.CoreCloneClone.clone v = ok r ∧ r = v ∧
      absView r = absView v := ⟨_, rfl, rfl, rfl⟩

theorem message_clone_spec (m : attributes.header.UMessage) :
    ∃ r, attributes.header.UMessage.Insts.CoreCloneClone.clone m = ok r ∧ r = m ∧
      absMessage r = absMessage m := by
  refine ⟨m, ?_, rfl, rfl⟩
  unfold attributes.header.UMessage.Insts.CoreCloneClone.clone
  rcases m with ⟨a, p⟩
  cases a with
  | none => rfl
  | some v =>
    obtain ⟨r, hr, rfl, _⟩ := attributes_ref_clone_spec v
    simp only [hr, bind_ok]

theorem trace_rules_clone_spec (x : attributes.trace.TraceRules) :
    ∃ r, attributes.trace.TraceRules.Insts.CoreCloneClone.clone x = ok r ∧ r = x ∧
      ∀ s, traceValueWithPolicy (absRules r) s = traceValueWithPolicy (absRules x) s :=
  ⟨_, rfl, rfl, fun _ => rfl⟩

theorem attributes_error_clone_spec (x : attributes.UAttributesError) :
    ∃ r, attributes.UAttributesError.Insts.CoreCloneClone.clone x = ok r ∧ r = x := ⟨_, rfl, rfl⟩

theorem endpoint_error_clone_spec (x : attributes.endpoint.EndpointError) :
    ∃ r, attributes.endpoint.EndpointError.Insts.CoreCloneClone.clone x = ok r ∧ r = x :=
  ⟨_, rfl, rfl⟩

theorem validation_error_clone_spec (x : attributes.validate.UAttributesValidationError) :
    ∃ r, attributes.validate.UAttributesValidationError.Insts.CoreCloneClone.clone x = ok r ∧
      r = x := ⟨_, rfl, rfl⟩

theorem message_type_clone_spec (x : attributes.kind.UMessageType) :
    ∃ r, attributes.kind.UMessageType.Insts.CoreCloneClone.clone x = ok r ∧ r = x ∧
      descriptor (absKind (some r)) = descriptor (absKind (some x)) := ⟨_, rfl, rfl, rfl⟩

theorem priority_clone_spec (x : attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.Insts.CoreCloneClone.clone x = ok r ∧ r = x ∧
      (absPriority (some r)).rank = (absPriority (some x)).rank := ⟨_, rfl, rfl, rfl⟩

theorem encoding_id_clone_spec (x : attributes.encoding.EncodingId) :
    ∃ r, attributes.encoding.EncodingId.Insts.CoreCloneClone.clone x = ok r ∧ r = x ∧
      absU16 r = absU16 x := ⟨_, rfl, rfl, rfl⟩

theorem encoding_class_clone_spec (x : attributes.encoding.EncodingClass) :
    ∃ r, attributes.encoding.EncodingClass.Insts.CoreCloneClone.clone x = ok r ∧ r = x ∧
      absEncodingClass r = absEncodingClass x := ⟨_, rfl, rfl, rfl⟩

end UpCoreAttributes
