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
  token := tokenSlotBytes a.token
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

theorem authority_copy_from_eq (self src : uri.AuthorityName) :
    uri.authority.AuthorityName.impl.copy_from self src = ok src := by
  unfold uri.authority.AuthorityName.impl.copy_from
  obtain ⟨⟨rb, rs⟩, hr, hspec⟩ := copy_into_spec (Array.to_slice self.octets) 0#usize (Array.to_slice src.octets)
  have hfit : (0#usize).val + (Array.to_slice src.octets).val.length ≤ (Array.to_slice self.octets).val.length := by
    simp [Array.to_slice]
  simp only [hfit, ↓reduceIte] at hspec
  simp only [lift, bind_ok, Array.to_slice_mut, uncurry_apply_pair, hr]
  have hlen : rs.val.length = (128#usize).val := by
    rw [hspec.2, overwrite_length _ _ _ hfit]; simp [Array.to_slice]
  have hoct : Array.from_slice self.octets rs = src.octets := by
    apply Std.Array.ext
    rw [Array.from_slice_val _ _ hlen, hspec.2]
    unfold overwrite
    simp [Array.to_slice]
  cases src
  simp only [hoct]

theorem uuri_copy_from_eq (self src : uri.UUri) :
    uri.UUri.impl.copy_from self src = ok src := by
  unfold uri.UUri.impl.copy_from
  rw [authority_copy_from_eq, bind_ok]

theorem copy_uuri_into_eq (dst address : Option uri.UUri) :
    attributes.owned.copy_uuri_into dst address = ok address := by
  unfold attributes.owned.copy_uuri_into
  cases address with
  | none => rfl
  | some src =>
    cases dst with
    | none =>
      simp only [core.option.Option.is_none, Option.isNone_none, ↓reduceIte,
        uri.authority.AuthorityName.impl.empty, uri.EntityId.impl.from_packed,
        uri.UUri.impl.from_packed_fields, bind_ok, uuri_copy_from_eq]
    | some target =>
      simp only [core.option.Option.is_none, Option.isNone_some, Bool.false_eq_true, ↓reduceIte,
        bind_ok, uuri_copy_from_eq]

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
          exact ⟨_, rfl, fun _ _ => ⟨_, rfl, by simp [ownedView, token_slot_empty_eq, emptyTokenSlot, tokenSlotBytes],
            by simp [ownedView, token_slot_empty_eq, emptyTokenSlot, tokenSlotBytes]⟩,
            fun h => absurd ht h, fun _ h => absurd hp h⟩
        | some pb =>
          obtain ⟨r, hr, hfit, _⟩ := trace_from_bytes_spec M pb
          obtain ⟨t, rfl, _, hb⟩ := hfit (hp pb rfl)
          simp only [hr, copy_uuri_eq, bind_ok]
          exact ⟨_, rfl, fun _ _ => ⟨_, rfl, by simp [ownedView, hb, token_slot_empty_eq, emptyTokenSlot, tokenSlotBytes],
            by simp [ownedView, hb, token_slot_empty_eq, emptyTokenSlot, tokenSlotBytes]⟩,
            fun h => absurd ht h, fun _ h => absurd hp h⟩
      | some tb =>
        obtain ⟨r1, hr1, hfit1, _⟩ := token_slot_from_bytes_spec N tb
        obtain ⟨t1, rfl, _, _, hb1⟩ := hfit1 (ht tb rfl)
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
  refine ⟨_, rfl, by simp [ownedView, token_slot_empty_eq, emptyTokenSlot, tokenSlotBytes], ?_⟩
  simp only [ownedView, token_slot_empty_eq, emptyTokenSlot, tokenSlotBytes, absView, absKind]; rfl

/-- Canonical owned representation of any fitting borrowed header written into `dst`. -/
def canonFromView {N M : Usize} (dst : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef)
    (ht : TokenFits N v) (hp : TraceFits M v) : attributes.owned.UAttributes N M where
  kind := v.kind
  id := v.id
  source := v.source
  sink := v.sink
  priority := v.priority
  ttl := v.ttl
  permission_level := v.permission_level
  token := putTokenSlot dst.token v.token ht
  request_id := v.request_id
  commstatus := v.commstatus
  traceparent := match h : v.traceparent with
    | none => none
    | some s => some ⟨canonBounded s (hp s h).1⟩
  encoding := v.encoding

theorem ownedView_canonFromView {N M : Usize} (dst : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef)
    (ht : TokenFits N v) (hp : TraceFits M v) :
    ownedView (canonFromView dst v ht hp) = v := by
  rcases v with ⟨kind, id, source, sink, priority, ttl, pl, token, rid, cs, tp, enc⟩
  cases tp with
  | none =>
    simp only [canonFromView, ownedView, Option.map_none]
    rw [tokenSlotBytes_putTokenSlot dst.token token ht]
  | some pb =>
    simp only [canonFromView, ownedView, traceBytes, Option.map_some]
    rw [tokenSlotBytes_putTokenSlot dst.token token ht, stored_canonBounded _ (hp pb rfl)]

theorem copy_fields_from_ref_spec {N M : Usize} (self : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef) (ht : TokenFits N v) (hp : TraceFits M v) :
    attributes.owned.UAttributes.impl.copy_fields_from_ref self v =
      ok (canonFromView self v ht hp) := by
  unfold attributes.owned.UAttributes.impl.copy_fields_from_ref
  rcases v with ⟨kind, id, source, sink, priority, ttl, pl, token, rid, cs, tp, enc⟩
  cases tp with
  | none =>
    simp [token_slot_put_into_spec self.token token ht,
      (trace_put_into_spec self.traceparent none).1 rfl, copy_uuri_into_eq, canonFromView]
  | some pb =>
    simp [token_slot_put_into_spec self.token token ht,
      (trace_put_into_spec self.traceparent (some pb)).2 pb (hp pb rfl) rfl, copy_uuri_into_eq,
      canonFromView]

/-- Result of clearing `self` in place. -/
def clearedAttrs {N M : Usize} (self : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes N M where
  kind := none
  id := none
  source := none
  sink := none
  priority := 0#i32
  ttl := 0#u32
  permission_level := none
  token := if self.token.present then emptyTokenSlot N else self.token
  request_id := none
  commstatus := none
  traceparent := none
  encoding := none

/-- `clear` zeroes stored credential and traceparent bytes in place and resets all fields to empty. -/
theorem clear_spec {N M : Usize} (self : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.clear self = ok (clearedAttrs self) := by
  unfold attributes.owned.UAttributes.impl.clear clearedAttrs
  have hht : ∀ s ∈ (none : Option (Slice U8)), TextFits N s := by intro _ hs; cases hs
  simp [token_slot_put_into_spec self.token none hht, putTokenSlot,
    (trace_put_into_spec self.traceparent none).1 rfl]

/-- `copy_from_raw_ref` preflights both capacities before mutating `self`. On refusal `self` is
unchanged; on success it holds the canonical zero-padded copy lending `v`. -/
theorem copy_from_raw_ref_spec {N M : Usize} (self : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef) :
    ∃ r out, attributes.owned.UAttributes.impl.copy_from_raw_ref self v = ok (r, out) ∧
      (∀ (ht : TokenFits N v) (hp : TraceFits M v),
        r = .Ok () ∧ out = canonFromView self v ht hp ∧ ownedView out = v ∧
          absView (ownedView out) = absView v) ∧
      (¬ TokenFits N v → r = .Err attributes.UAttributesError.TokenTooLong ∧ out = self) ∧
      (TokenFits N v → ¬ TraceFits M v →
        r = .Err attributes.UAttributesError.TraceParentTooLong ∧ out = self) := by
  unfold attributes.owned.UAttributes.impl.copy_from_raw_ref attributes.owned.UAttributes.impl.fits_ref
  rw [text_too_long_spec, text_too_long_spec]
  by_cases ht : TokenFits N v
  · have hnt : ¬ ∃ s ∈ v.token, ¬ TextFits N s := by
      rintro ⟨s, hs, hbad⟩; exact hbad (ht s hs)
    by_cases hp : TraceFits M v
    · have hnp : ¬ ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        rintro ⟨s, hs, hbad⟩; exact hbad (hp s hs)
      refine ⟨.Ok (), canonFromView self v ht hp, ?_, ?_, fun h => absurd ht h, fun _ h => absurd hp h⟩
      · simp only [decide_eq_false hnt, decide_eq_false hnp, bind_ok, Bool.false_eq_true,
          ↓reduceIte, copy_fields_from_ref_spec self v ht hp]
      · intro _ _
        refine ⟨rfl, rfl, ownedView_canonFromView self v ht hp, ?_⟩
        rw [ownedView_canonFromView self v ht hp]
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

/-- Canonical zero-padded copy of an owned header written into `dst`. -/
def canonAttrs {N M : Usize} (dst a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes N M :=
  canonFromView dst (ownedView a)
    (fun s hs => by
      change tokenSlotBytes a.token = some s at hs
      unfold tokenSlotBytes at hs
      cases hp : a.token.present with
      | false => simp [hp] at hs
      | true =>
        simp only [hp, ↓reduceIte, Option.some.injEq] at hs
        subst hs
        exact stored_fits a.token.text)
    (fun s hs => by
      change a.traceparent.map traceBytes = some s at hs
      obtain ⟨t, _, rfl⟩ := Option.map_eq_some_iff.mp hs
      exact stored_fits t.text)

theorem ownedView_canonAttrs {N M : Usize} (dst a : attributes.owned.UAttributes N M) :
    ownedView (canonAttrs dst a) = ownedView a :=
  ownedView_canonFromView dst (ownedView a) _ _

/-! ## Borrowing back -/

theorem source_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.source a = ok a.source := by
  unfold attributes.owned.UAttributes.impl.source; cases a.source <;> rfl

theorem sink_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.sink a = ok a.sink := by
  unfold attributes.owned.UAttributes.impl.sink; cases a.sink <;> rfl

theorem expose_token_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.expose_token a = ok (tokenSlotBytes a.token) := by
  unfold attributes.owned.UAttributes.impl.expose_token
  exact token_slot_as_bytes_eq a.token

theorem token_eq {N M : Usize} (a : attributes.owned.UAttributes N M) :
    attributes.owned.UAttributes.impl.token a = ok (tokenSlotBytes a.token) :=
  expose_token_eq a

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
theorem expose_token_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.expose_token a = ok r ∧
      r.map absString = (absView (ownedView a)).token := ⟨_, expose_token_eq a, rfl⟩
theorem owned_token_ct_eq_spec {N M : Usize} (a : attributes.owned.UAttributes N M)
    (expected : Slice U8) :
    ∃ r, attributes.owned.UAttributes.impl.token_ct_eq a expected = ok r ∧
      (r = true ↔ tokenSlotBytes a.token = some expected) :=
  token_slot_ct_eq_bytes_spec a.token expected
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

theorem authority_sink_clone_spec (x : attributes.endpoint.AuthoritySink) :
    attributes.endpoint.AuthoritySink.Insts.CoreCloneClone.clone x = ok x := rfl

theorem rpc_priority_clone_spec (x : attributes.endpoint.RpcPriority) :
    attributes.endpoint.RpcPriority.Insts.CoreCloneClone.clone x = ok x := rfl

theorem header_text_field_clone_spec (x : attributes.owned.HeaderTextField) :
    attributes.owned.HeaderTextField.Insts.CoreCloneClone.clone x = ok x := rfl

theorem budget_exceeded_clone_spec (x : attributes.owned.BudgetExceeded) :
    attributes.owned.BudgetExceeded.Insts.CoreCloneClone.clone x = ok x := rfl

theorem owned_empty_const_spec (N M : Usize) :
    attributes.owned.UAttributes.impl.EMPTY N M =
      attributes.owned.UAttributes.impl.empty_raw N M := by
  simp [attributes.owned.UAttributes.impl.EMPTY]

/-! ## Budgets, sizing constants, and cross-profile copying -/

theorem cap_u32_spec (cap : Usize) :
    ∃ r, attributes.owned.cap_u32 cap = ok r ∧
      r.val = min cap.val 4294967295 := by
  unfold attributes.owned.cap_u32
  by_cases h : cap.val ≤ 4294967295
  · refine ⟨UScalar.cast .U32 cap, by simp [usize_to_u32_of_le cap h], ?_⟩
    rw [cast_usize_u32 cap h]; omega
  · have hgt : 4294967295 < cap.val := by omega
    refine ⟨4294967295#u32, by simp [usize_to_u32_of_gt cap hgt], ?_⟩
    simp only [show (4294967295#u32).val = 4294967295 from rfl]; omega

theorem budget_exceeded_refusal_code_spec (b : attributes.owned.BudgetExceeded) :
    attributes.owned.BudgetExceeded.impl.refusal_code b =
      ok status.RefusalCode.impl.RESOURCE_EXHAUSTED := rfl

theorem budget_exceeded_to_status_code_spec (b : attributes.owned.BudgetExceeded) :
    attributes.owned.BudgetExceeded.impl.to_status_code b = ok { raw := 8#i32 } := by
  simp [attributes.owned.BudgetExceeded.impl.to_status_code,
    attributes.owned.BudgetExceeded.impl.refusal_code,
    status.RefusalCode.impl.to_status_code, status.RefusalCode.impl.RESOURCE_EXHAUSTED,
    status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]

theorem budget_exceeded_to_attributes_error_spec (b : attributes.owned.BudgetExceeded) :
    attributes.owned.BudgetExceeded.impl.to_attributes_error b =
      ok (match b.field with
          | .Token => attributes.UAttributesError.TokenTooLong
          | .TraceParent => attributes.UAttributesError.TraceParentTooLong) := by
  unfold attributes.owned.BudgetExceeded.impl.to_attributes_error
  cases b.field <;> rfl

theorem owned_max_attributes_bytes_spec (N M : Usize) :
    attributes.owned.UAttributes.impl.MAX_ATTRIBUTES_BYTES N M =
      profiles.max_attributes_bytes N M := by
  simp [attributes.owned.UAttributes.impl.MAX_ATTRIBUTES_BYTES]

theorem owned_stack_safe_by_value_spec (N M : Usize) :
    attributes.owned.UAttributes.impl.STACK_SAFE_BY_VALUE N M =
      (do let n ← profiles.max_attributes_bytes N M
          ok (n <= profiles.STACK_VALUE_LIMIT)) := by
  simp [attributes.owned.UAttributes.impl.STACK_SAFE_BY_VALUE,
    attributes.owned.UAttributes.impl.MAX_ATTRIBUTES_BYTES]

theorem owned_token_fits_of_le {ST SR N : Usize} (src : attributes.owned.UAttributes ST SR)
    (hle : ST.val ≤ N.val) : TokenFits N (ownedView src) := by
  intro s hs
  unfold ownedView tokenSlotBytes at hs
  cases hp : src.token.present <;> simp only [hp, ↓reduceIte, Bool.false_eq_true] at hs
  · cases hs
  · cases Option.some.inj hs
    have hf := stored_fits src.token.text
    exact ⟨le_trans hf.1 hle, hf.2⟩

theorem owned_trace_fits_of_le {ST SR M : Usize} (src : attributes.owned.UAttributes ST SR)
    (hle : SR.val ≤ M.val) : TraceFits M (ownedView src) := by
  intro s hs
  unfold ownedView at hs
  cases ht : src.traceparent <;> simp only [ht, Option.map_none, Option.map_some] at hs
  · cases hs
  · cases Option.some.inj hs
    have hf := stored_fits (by assumption : attributes.trace.TraceParent SR).text
    exact ⟨le_trans hf.1 hle, hf.2⟩

/-- `copy_from_ref_budget` mirrors `copy_from_raw_ref` while reporting the overflowing field and its
saturated `u32` capacity on refusal. -/
theorem copy_from_ref_budget_spec {N M : Usize} (self : attributes.owned.UAttributes N M)
    (v : attributes.header.UAttributesRef) :
    ∃ r out, attributes.owned.UAttributes.impl.copy_from_ref_budget self v = ok (r, out) ∧
      (∀ (ht : TokenFits N v) (hp : TraceFits M v),
        r = .Ok () ∧ out = canonFromView self v ht hp ∧ ownedView out = v) ∧
      (¬ TokenFits N v →
        ∃ cap, attributes.owned.cap_u32 N = ok cap ∧
          r = .Err { field := .Token, capacity := cap } ∧ out = self) ∧
      (TokenFits N v → ¬ TraceFits M v →
        ∃ cap, attributes.owned.cap_u32 M = ok cap ∧
          r = .Err { field := .TraceParent, capacity := cap } ∧ out = self) := by
  unfold attributes.owned.UAttributes.impl.copy_from_ref_budget
  obtain ⟨r0, out0, hraw, hok, htok, htr⟩ := copy_from_raw_ref_spec self v
  simp only [hraw, bind_ok]
  by_cases ht : TokenFits N v
  · by_cases hp : TraceFits M v
    · obtain ⟨hr, hout, hview, -⟩ := hok ht hp
      subst hr; subst hout
      exact ⟨.Ok (), canonFromView self v ht hp, rfl,
        fun _ _ => ⟨rfl, rfl, hview⟩,
        fun h => absurd ht h, fun _ h => absurd hp h⟩
    · obtain ⟨hr, hout⟩ := htr ht hp
      subst hr; rw [hout]
      obtain ⟨cap, hcap, -⟩ := cap_u32_spec M
      exact ⟨.Err { field := .TraceParent, capacity := cap }, self,
        by simp [hcap],
        fun _ h => absurd h hp, fun h => absurd ht h, fun _ _ => ⟨cap, hcap, rfl, rfl⟩⟩
  · obtain ⟨hr, hout⟩ := htok ht
    subst hr; rw [hout]
    obtain ⟨cap, hcap, -⟩ := cap_u32_spec N
    exact ⟨.Err { field := .Token, capacity := cap }, self,
      by simp [hcap],
      fun h _ => absurd h ht, fun _ => ⟨cap, hcap, rfl, rfl⟩, fun h _ => absurd h ht⟩

theorem copy_from_profile_spec {N M ST SR : Usize}
    (self : attributes.owned.UAttributes N M) (src : attributes.owned.UAttributes ST SR) :
    ∃ r out, attributes.owned.UAttributes.impl.copy_from_profile self src = ok (r, out) ∧
      (∀ (ht : TokenFits N (ownedView src)) (hp : TraceFits M (ownedView src)),
        r = .Ok () ∧ out = canonFromView self (ownedView src) ht hp ∧
          ownedView out = ownedView src) ∧
      (¬ TokenFits N (ownedView src) →
        ∃ cap, attributes.owned.cap_u32 N = ok cap ∧
          r = .Err { field := .Token, capacity := cap } ∧ out = self) ∧
      (TokenFits N (ownedView src) → ¬ TraceFits M (ownedView src) →
        ∃ cap, attributes.owned.cap_u32 M = ok cap ∧
          r = .Err { field := .TraceParent, capacity := cap } ∧ out = self) := by
  unfold attributes.owned.UAttributes.impl.copy_from_profile
  rw [as_attributes_ref_eq, bind_ok]
  exact copy_from_ref_budget_spec self (ownedView src)

/-- Widening from a narrower profile into a wider profile always preserves the borrowed view. -/
theorem owned_widen_from_spec {N M ST SR : Usize}
    (inst : profiles.WidensTo (profiles.Custom ST SR) (profiles.Custom N M))
    (self : attributes.owned.UAttributes N M) (src : attributes.owned.UAttributes ST SR)
    (ht : ST.val ≤ N.val) (hr : SR.val ≤ M.val) :
    ∃ out, attributes.owned.UAttributes.impl.widen_from inst self src = ok out ∧
      ownedView out = ownedView src := by
  unfold attributes.owned.UAttributes.impl.widen_from
  obtain ⟨r, out, hcp, hok, -⟩ := copy_from_profile_spec self src
  obtain ⟨rfl, -, hview⟩ := hok (owned_token_fits_of_le src ht) (owned_trace_fits_of_le src hr)
  exact ⟨out, by simp [hcp], hview⟩

theorem owned_init_validated_spec {N M : Usize}
    (self : attributes.owned.UAttributes N M) (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) (has_payload : Bool) :
    ∃ r out, attributes.owned.UAttributes.impl.init_validated self v rules has_payload = ok (r, out) ∧
      (verdict rules v has_payload = .Ok () → ∀ (ht : TokenFits N v) (hp : TraceFits M v),
        r = .Ok () ∧ out = canonFromView self v ht hp ∧ ownedView out = v ∧
          validWith (absRules rules) (absView (ownedView out)) has_payload = true) ∧
      (verdict rules v has_payload ≠ .Ok () →
        r = .Err ⟨3#i32⟩ ∧ out = self) ∧
      (verdict rules v has_payload = .Ok () → ¬ (TokenFits N v ∧ TraceFits M v) →
        r = .Err ⟨8#i32⟩ ∧ out = self) := by
  unfold attributes.owned.UAttributes.impl.init_validated
  rw [validate_with_eq, bind_ok]
  cases hv : verdict rules v has_payload with
  | Err err =>
    refine ⟨.Err ⟨3#i32⟩, self,
      by simp [uattributes_validation_error_to_status_code_spec],
      (fun h => by cases h), fun _ => ⟨rfl, rfl⟩, fun h => by cases h⟩
  | Ok _ =>
    obtain ⟨r1, out1, hcp, hok, hnt, hnp⟩ := copy_from_raw_ref_spec self v
    rw [hcp, bind_ok]
    by_cases ht : TokenFits N v
    · by_cases hp : TraceFits M v
      · obtain ⟨rfl, rfl, hview, -⟩ := hok ht hp
        refine ⟨.Ok (), canonFromView self v ht hp, rfl, ?_,
          fun h => absurd rfl h, fun _ h => absurd ⟨ht, hp⟩ h⟩
        intro _ _ _
        refine ⟨rfl, rfl, hview, ?_⟩
        rw [hview]
        exact (verdict_ok_iff rules v has_payload).mp hv
      · obtain ⟨rfl, hout1⟩ := hnp ht hp
        rw [hout1]
        exact ⟨.Err ⟨8#i32⟩, self,
          by simp [uattributes_error_to_status_code_spec],
          fun _ _ h => absurd h hp, fun h => absurd rfl h, fun _ _ => ⟨rfl, rfl⟩⟩
    · obtain ⟨rfl, hout1⟩ := hnt ht
      rw [hout1]
      exact ⟨.Err ⟨8#i32⟩, self,
        by simp [uattributes_error_to_status_code_spec],
        fun _ h _ => absurd h ht, fun h => absurd rfl h, fun _ _ => ⟨rfl, rfl⟩⟩

theorem owned_priority_class_spec {N M : Usize} (self : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.priority_class self = ok r ∧
      (okValue r).isSome = priorityInDomain (absI32 self.priority) ∧
      (∀ p, r = .Ok p → Int32.ofNat (absPriority p).rank = absI32 self.priority) ∧
      ∀ e, r = .Err e → e = attributes.UAttributesError.UnknownPriority :=
  priority_from_i32_spec self.priority

end UpCoreAttributes
