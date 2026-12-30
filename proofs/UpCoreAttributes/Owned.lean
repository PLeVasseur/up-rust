-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Validate

/-!
# Owned headers: a copy is exact or refused, and reads back as the header it was made from

`UAttributes<TOKEN_CAP, TRACE_CAP>` has private fields, built via `from_ref` or `empty_raw` +
`copy_from_raw_ref`. `ownedView` is the borrowed header that an owned one lends. The results
quantify over both explicit capacities.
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

/-- The token of a borrowed header fits a capacity and `u32::MAX`. -/
def TokenFits (N : Usize) (v : attributes.header.UAttributesRef) : Prop :=
  ∀ s ∈ v.token, TextFits N s

/-- The traceparent of a borrowed header fits a capacity and `u32::MAX`. -/
def TraceFits (M : Usize) (v : attributes.header.UAttributesRef) : Prop :=
  ∀ s ∈ v.traceparent, TextFits M s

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

theorem text_too_long_spec (bytes : Option (Slice U8)) (limit : Usize) :
    attributes.owned.text_too_long bytes limit =
      ok (decide (∃ s ∈ bytes, ¬ TextFits limit s)) := by
  unfold attributes.owned.text_too_long
  cases bytes with
  | none => rfl
  | some s =>
    by_cases h1 : Slice.len s > limit
    · have h1' : ¬ TextFits limit s := by unfold TextFits; scalar_tac
      simp only [h1, ↓reduceIte]
      exact congrArg ok (decide_eq_true ⟨s, rfl, h1'⟩).symm
    · by_cases h2 : Slice.len s > attributes.text.MAX_TEXT_LEN
      · have h2' : ¬ TextFits limit s := by have := max_text_len_val; unfold TextFits; scalar_tac
        simp only [h1, h2, ↓reduceIte, decide_true]
        exact congrArg ok (decide_eq_true ⟨s, rfl, h2'⟩).symm
      · have hfit : TextFits limit s := by
          have := max_text_len_val
          unfold TextFits; constructor <;> scalar_tac
        simp only [h1, h2, ↓reduceIte, decide_false]
        exact congrArg ok (decide_eq_false (by rintro ⟨t, ht, hb⟩; cases ht; exact hb hfit)).symm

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
  unfold attributes.owned.UAttributes.impl.from_ref
  rw [text_too_long_spec, text_too_long_spec]
  by_cases ht : TokenFits N v
  · have hnt : ¬ ∃ s ∈ v.token, ¬ TextFits N s := by
      rintro ⟨s, hs, hbad⟩; exact hbad (ht s hs)
    by_cases hp : TraceFits M v
    · have hnp : ¬ ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        rintro ⟨s, hs, hbad⟩; exact hbad (hp s hs)
      simp only [decide_eq_false hnt, decide_eq_false hnp, bind_ok, Bool.false_eq_true, ↓reduceIte]
      rcases v with ⟨kind, id, source, sink, priority, ttl, pl, token, rid, cs, tp, enc⟩
      simp only [TokenFits, TraceFits] at ht hp
      cases token with
      | none =>
        cases tp with
        | none =>
          simp only [copy_uuri_eq, bind_ok]
          exact ⟨_, rfl, fun _ _ => ⟨_, rfl, rfl, rfl⟩,
            fun h => absurd ht h, fun _ h => absurd hp h⟩
        | some pb =>
          obtain ⟨r, hr, hfit, _⟩ := trace_from_bytes_spec M pb
          obtain ⟨t, rfl, _, hb⟩ := hfit (hp pb rfl)
          simp only [hr, copy_uuri_eq, bind_ok]
          exact ⟨_, rfl, fun _ _ => ⟨_, rfl, by simp [ownedView, hb], by simp [ownedView, hb]⟩,
            fun h => absurd ht h, fun _ h => absurd hp h⟩
      | some tb =>
        obtain ⟨r1, hr1, hfit1, _⟩ := token_from_bytes_spec N tb
        obtain ⟨t1, rfl, _, hb1⟩ := hfit1 (ht tb rfl)
        cases tp with
        | none =>
          simp only [hr1, copy_uuri_eq, bind_ok]
          exact ⟨_, rfl, fun _ _ => ⟨_, rfl, by simp [ownedView, hb1], by simp [ownedView, hb1]⟩,
            fun h => absurd ht h, fun _ h => absurd hp h⟩
        | some pb =>
          obtain ⟨r2, hr2, hfit2, _⟩ := trace_from_bytes_spec M pb
          obtain ⟨t2, rfl, _, hb2⟩ := hfit2 (hp pb rfl)
          simp only [hr1, hr2, copy_uuri_eq, bind_ok]
          exact ⟨_, rfl,
            fun _ _ => ⟨_, rfl, by simp [ownedView, hb1, hb2], by simp [ownedView, hb1, hb2]⟩,
            fun h => absurd ht h, fun _ h => absurd hp h⟩
    · have hxp : ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        by_contra hall
        exact hp (fun s hs => by by_contra hbad; exact hall ⟨s, hs, hbad⟩)
      exact ⟨.Err .TraceParentTooLong,
        by simp only [decide_eq_false hnt, decide_eq_true hxp, bind_ok, Bool.false_eq_true,
          ↓reduceIte],
        fun _ h => absurd h hp, fun h => absurd ht h, fun _ _ => rfl⟩
  · have hxt : ∃ s ∈ v.token, ¬ TextFits N s := by
      by_contra hall
      exact ht (fun s hs => by by_contra hbad; exact hall ⟨s, hs, hbad⟩)
    exact ⟨.Err .TokenTooLong,
      by simp only [decide_eq_true hxt, bind_ok, ↓reduceIte],
      fun h _ => absurd h ht, fun _ => rfl, fun h _ => absurd h ht⟩

/-! ## In-place construction and canonical snapshot -/

/-- `empty_raw` produces an owned header whose borrowed view is `UAttributesRef::empty`. -/
theorem empty_raw_spec (N M : Usize) :
    ∃ a, attributes.owned.UAttributes.impl.empty_raw N M = ok a ∧
      ownedView a = ⟨none, none, none, none, 0#i32, 0#u32, none, none, none, none, none, none⟩ ∧
      absView (ownedView a) = { kind := .unspecified } := by
  refine ⟨_, rfl, rfl, ?_⟩
  simp only [absView, absKind]; rfl

/-- Canonical owned representation of any fitting borrowed header (zero-padded text slots). -/
def canonFromView {N M : Usize} (v : attributes.header.UAttributesRef)
    (ht : TokenFits N v) (hp : TraceFits M v) : attributes.owned.UAttributes N M where
  kind := v.kind
  id := v.id
  source := v.source
  sink := v.sink
  priority := v.priority
  ttl := v.ttl
  permission_level := v.permission_level
  token := match h : v.token with
    | none => none
    | some s => some ⟨canonBounded s (ht s h).1⟩
  request_id := v.request_id
  commstatus := v.commstatus
  traceparent := match h : v.traceparent with
    | none => none
    | some s => some ⟨canonBounded s (hp s h).1⟩
  encoding := v.encoding

theorem ownedView_canonFromView {N M : Usize} (v : attributes.header.UAttributesRef)
    (ht : TokenFits N v) (hp : TraceFits M v) :
    ownedView (canonFromView v ht hp) = v := by
  rcases v with ⟨kind, id, source, sink, priority, ttl, pl, token, rid, cs, tp, enc⟩
  cases token <;> cases tp <;>
    simp [canonFromView, ownedView, tokenBytes, traceBytes]
  · exact stored_canonBounded _ (hp _ rfl)
  · exact stored_canonBounded _ (ht _ rfl)
  · exact ⟨stored_canonBounded _ (ht _ rfl), stored_canonBounded _ (hp _ rfl)⟩

theorem copy_fields_from_ref_spec {N M : Usize} (self : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef) (ht : TokenFits N v) (hp : TraceFits M v) :
    attributes.owned.UAttributes.impl.copy_fields_from_ref self v =
      ok (canonFromView v ht hp) := by
  unfold attributes.owned.UAttributes.impl.copy_fields_from_ref
  rcases v with ⟨kind, id, source, sink, priority, ttl, pl, token, rid, cs, tp, enc⟩
  cases token with
  | none =>
    cases tp with
    | none =>
      simp [(token_put_into_spec self.token none).1 rfl,
        (trace_put_into_spec self.traceparent none).1 rfl, copy_uuri_eq, canonFromView]
    | some pb =>
      simp [(token_put_into_spec self.token none).1 rfl,
        (trace_put_into_spec self.traceparent (some pb)).2 pb (hp pb rfl) rfl, copy_uuri_eq,
        canonFromView]
  | some tb =>
    cases tp with
    | none =>
      simp [(token_put_into_spec self.token (some tb)).2 tb (ht tb rfl) rfl,
        (trace_put_into_spec self.traceparent none).1 rfl, copy_uuri_eq, canonFromView]
    | some pb =>
      simp [(token_put_into_spec self.token (some tb)).2 tb (ht tb rfl) rfl,
        (trace_put_into_spec self.traceparent (some pb)).2 pb (hp pb rfl) rfl, copy_uuri_eq,
        canonFromView]

/-- `clear` zeroes stored credential and traceparent bytes in place and resets all fields to empty. -/
theorem clear_spec {N M : Usize} (self : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.clear self =
      attributes.owned.UAttributes.impl.empty_raw N M := by
  unfold attributes.owned.UAttributes.impl.clear attributes.header.UAttributesRef.impl.empty
    attributes.owned.UAttributes.impl.copy_fields_from_ref attributes.owned.UAttributes.impl.empty_raw
  simp [(token_put_into_spec self.token none).1 rfl,
    (trace_put_into_spec self.traceparent none).1 rfl, copy_uuri_eq]

/-- `copy_from_raw_ref` preflights both capacities before mutating `self`. On refusal `self` is
unchanged; on success it holds the canonical zero-padded copy lending `v`. -/
theorem copy_from_raw_ref_spec {N M : Usize} (self : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef) :
    ∃ r out, attributes.owned.UAttributes.impl.copy_from_raw_ref self v = ok (r, out) ∧
      (∀ (ht : TokenFits N v) (hp : TraceFits M v),
        r = .Ok () ∧ out = canonFromView v ht hp ∧ ownedView out = v ∧
          absView (ownedView out) = absView v) ∧
      (¬ TokenFits N v → r = .Err attributes.UAttributesError.TokenTooLong ∧ out = self) ∧
      (TokenFits N v → ¬ TraceFits M v →
        r = .Err attributes.UAttributesError.TraceParentTooLong ∧ out = self) := by
  unfold attributes.owned.UAttributes.impl.copy_from_raw_ref
  rw [text_too_long_spec, text_too_long_spec]
  by_cases ht : TokenFits N v
  · have hnt : ¬ ∃ s ∈ v.token, ¬ TextFits N s := by
      rintro ⟨s, hs, hbad⟩; exact hbad (ht s hs)
    by_cases hp : TraceFits M v
    · have hnp : ¬ ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        rintro ⟨s, hs, hbad⟩; exact hbad (hp s hs)
      refine ⟨.Ok (), canonFromView v ht hp, ?_, ?_, fun h => absurd ht h, fun _ h => absurd hp h⟩
      · simp only [decide_eq_false hnt, decide_eq_false hnp, bind_ok, Bool.false_eq_true,
          ↓reduceIte, copy_fields_from_ref_spec self v ht hp]
      · intro _ _
        refine ⟨rfl, rfl, ownedView_canonFromView v ht hp, ?_⟩
        rw [ownedView_canonFromView v ht hp]
    · have hxp : ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        by_contra hall
        exact hp (fun s hs => by by_contra hbad; exact hall ⟨s, hs, hbad⟩)
      exact ⟨.Err .TraceParentTooLong, self,
        by simp only [decide_eq_false hnt, decide_eq_true hxp, bind_ok, Bool.false_eq_true,
          ↓reduceIte],
        fun _ h => absurd h hp, fun h => absurd ht h, fun _ _ => ⟨rfl, rfl⟩⟩
  · have hxt : ∃ s ∈ v.token, ¬ TextFits N s := by
      by_contra hall
      exact ht (fun s hs => by by_contra hbad; exact hall ⟨s, hs, hbad⟩)
    exact ⟨.Err .TokenTooLong, self,
      by simp only [decide_eq_true hxt, bind_ok, ↓reduceIte],
      fun h _ => absurd h ht, fun _ => ⟨rfl, rfl⟩, fun h _ => absurd h ht⟩

/-- Canonical zero-padded copy of an owned header, independent of any destination buffer. -/
def canonAttrs {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes N M :=
  canonFromView (ownedView a)
    (fun s hs => by
      change a.token.map tokenBytes = some s at hs
      obtain ⟨t, _, rfl⟩ := Option.map_eq_some_iff.mp hs
      exact stored_fits t.text)
    (fun s hs => by
      change a.traceparent.map traceBytes = some s at hs
      obtain ⟨t, _, rfl⟩ := Option.map_eq_some_iff.mp hs
      exact stored_fits t.text)

theorem ownedView_canonAttrs {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ownedView (canonAttrs a) = ownedView a :=
  ownedView_canonFromView (ownedView a) _ _

theorem snapshot_into_spec {N M : Usize} (a dst : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.snapshot_into a dst = ok (canonAttrs a) ∧
      ownedView (canonAttrs a) = ownedView a := by
  refine ⟨?_, ownedView_canonAttrs a⟩
  unfold attributes.owned.UAttributes.impl.snapshot_into
  have ha : attributes.owned.UAttributes.impl.as_attributes_ref a = ok (ownedView a) := by
    unfold attributes.owned.UAttributes.impl.as_attributes_ref
    have hs : attributes.owned.UAttributes.impl.source a = ok a.source := by
      unfold attributes.owned.UAttributes.impl.source; cases a.source <;> rfl
    have hk : attributes.owned.UAttributes.impl.sink a = ok a.sink := by
      unfold attributes.owned.UAttributes.impl.sink; cases a.sink <;> rfl
    have htok : attributes.owned.UAttributes.impl.token a = ok (a.token.map tokenBytes) := by
      unfold attributes.owned.UAttributes.impl.token
      cases a.token with | none => rfl | some t => simp [token_as_bytes_eq]
    have htr : attributes.owned.UAttributes.impl.traceparent a = ok (a.traceparent.map traceBytes) := by
      unfold attributes.owned.UAttributes.impl.traceparent
      cases a.traceparent with | none => rfl | some t => simp [trace_as_bytes_eq]
    simp only [hs, hk, htok, htr, bind_ok]
    rfl
  rw [ha, bind_ok]
  exact copy_fields_from_ref_spec dst (ownedView a) _ _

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
