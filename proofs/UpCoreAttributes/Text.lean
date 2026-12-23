-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Scalars

/-!
# Fixed-capacity text: a copy is exact or refused

`BoundedText N` has private fields, and `from_bytes` is its only constructor. `stored` is the
text a value lends. The theorems show, for every capacity `N`, that

* `from_bytes` returns an exact copy when the text fits and refuses it when it does not. It never
  returns a shortened copy.
* `as_bytes` returns `stored`, which for a copy made by `from_bytes` is the original text. So the
  fallback in `as_bytes` is never reached for a value that can be built.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- The bytes a bounded text lends: the first `length` bytes, or none at all if `length` exceeds
the capacity, which no constructor builds. -/
def stored {N : Usize} (t : attributes.text.BoundedText N) : Slice U8 :=
  if h : t.length.val ≤ N.val then
    Slice.from (t.bytes.val.take t.length.val) (by have := t.bytes.property; scalar_tac)
  else Slice.from [] (by simp)

theorem bounded_as_bytes_eq {N : Usize} (t : attributes.text.BoundedText N) :
    attributes.text.BoundedText.impl.as_bytes t = ok (stored t) := by
  unfold attributes.text.BoundedText.impl.as_bytes
  simp only [lift, bind_ok, core.slice.Slice.get,
    core.slice.index.SliceIndexRangeToUsizeSlice.get, stored]
  have hl : (Array.to_slice t.bytes).length = N.val := by simp [Slice.length]
  by_cases h : t.length.val ≤ N.val
  · have h' : t.length.val ≤ (Array.to_slice t.bytes).length := by omega
    simp only [h', ↓reduceIte, h, ↓reduceDIte, bind_ok, ok.injEq]
    exact Slice.ext _ _ (by simp)
  · have h' : ¬ t.length.val ≤ (Array.to_slice t.bytes).length := by omega
    simp only [h', ↓reduceIte, h, ↓reduceDIte, bind_ok, ok.injEq]
    exact Slice.ext _ _ (by simp only [Array.val_to_slice, Slice.from_val]; rfl)

theorem from_bytes_loop_unfold {N : Usize} (text : Slice U8) (bytes : Array U8 N) (i : Usize) :
    attributes.text.BoundedText.impl.from_bytes_loop text bytes i =
      (do let r ← attributes.text.BoundedText.impl.from_bytes_loop.body text bytes i
          match r with
          | ControlFlow.cont (b, j) => attributes.text.BoundedText.impl.from_bytes_loop text b j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.BoundedText.impl.from_bytes_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with ⟨b, j⟩ | x <;> rfl

theorem from_bytes_loop_spec {N : Usize} (text : Slice U8) (hN : text.length ≤ N.val) :
    ∀ (k : Nat) (index : Usize) (bytes : Array U8 N), text.length - index.val = k →
      index.val ≤ text.length → bytes.val.take index.val = text.val.take index.val →
      ∃ t, attributes.text.BoundedText.impl.from_bytes_loop text bytes index = ok (some t) ∧
        t.length.val = text.length ∧ t.bytes.val.take text.length = text.val := by
  intro k
  induction k with
  | zero =>
    intro index bytes hk hle hinv
    rw [from_bytes_loop_unfold]
    unfold attributes.text.BoundedText.impl.from_bytes_loop.body
    have h : ¬ index < Slice.len text := by scalar_tac
    have he : index.val = text.length := by omega
    simp only [h, ↓reduceIte, bind_ok]
    refine ⟨{ length := Slice.len text, bytes := bytes }, rfl, by simp [Slice.len], ?_⟩
    simp only
    rw [← he, hinv, he]
    simp [Slice.length]
  | succ k ih =>
    intro index bytes hk hle hinv
    rw [from_bytes_loop_unfold]
    unfold attributes.text.BoundedText.impl.from_bytes_loop.body
    have h : index < Slice.len text := by scalar_tac
    have hlt : index.val < text.val.length := by scalar_tac
    have hb : bytes.val.length = N.val := by simp
    have hlt' : index.val < bytes.val.length := by simp [Slice.length] at hN; omega
    have hget : text.val[index.val]? = some text.val[index.val] := List.getElem?_eq_getElem hlt
    have hget' : (Array.to_slice bytes).val[index.val]? = some bytes.val[index.val] := by
      simp [List.getElem?_eq_getElem hlt']
    have hadd := Usize.checked_add_bv_spec index 1#usize
    cases hc : Usize.checked_add index 1#usize with
    | none =>
      rw [hc] at hadd
      simp only at hadd
      scalar_tac
    | some j =>
      rw [hc] at hadd
      simp only at hadd
      obtain ⟨_, hj, _⟩ := hadd
      have hj' : j.val = index.val + 1 := by simpa using hj
      have hset : ((Array.to_slice bytes).set_opt index (some text.val[index.val])).val =
          bytes.val.set index.val text.val[index.val] := by
        simp [set_opt_some]
      have hlen : ((Array.to_slice bytes).set_opt index (some text.val[index.val])).val.length =
          N.val := by
        rw [hset]; simp
      obtain ⟨t, ht, ht1, ht2⟩ := ih j
        (Array.from_slice bytes ((Array.to_slice bytes).set_opt index (some text.val[index.val])))
        (by omega) (by omega) (by
          rw [Array.from_slice_val _ _ hlen, hset, hj', List.take_add_one,
            List.take_set_of_le (Nat.le_refl _), hinv, List.getElem?_set_self hlt',
            List.take_add_one, hget])
      refine ⟨t, ?_, ht1, ht2⟩
      simp only [h, ↓reduceIte, get_eq, hget, bind_ok, lift, Array.to_slice_mut,
        core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
      show (do
          let r ← (match (Array.to_slice bytes).val[index.val]? with
            | none => (ok (ControlFlow.done none) :
                Result (ControlFlow (Array U8 N × Usize) (Option (attributes.text.BoundedText N))))
            | some _ => ok (ControlFlow.cont (Array.from_slice bytes
                ((Array.to_slice bytes).set_opt index (some text.val[index.val])), j)))
          match r with
            | ControlFlow.cont (b, j) => attributes.text.BoundedText.impl.from_bytes_loop text b j
            | ControlFlow.done x => ok x) = ok (some t)
      rw [hget']
      simp only [bind_ok]
      exact ht

/-- `from_bytes` copies text that fits, exactly, and refuses text that does not fit. -/
theorem bounded_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.text.BoundedText.impl.from_bytes N text = ok r ∧
      (text.length ≤ N.val → ∃ t, r = some t ∧ t.length.val = text.length ∧ stored t = text) ∧
      (N.val < text.length → r = none) := by
  unfold attributes.text.BoundedText.impl.from_bytes
  by_cases h : Slice.len text > N
  · have h' : N.val < text.length := by scalar_tac
    exact ⟨none, by simp [h], by intro hh; omega, fun _ => rfl⟩
  · have h' : text.length ≤ N.val := by scalar_tac
    obtain ⟨t, ht, ht1, ht2⟩ := from_bytes_loop_spec text h' _ 0#usize (Array.repeat N 0#u8) rfl
      (by simp) (by simp)
    refine ⟨some t, by simp only [h, ↓reduceIte]; exact ht, ?_, by intro hh; omega⟩
    intro _
    refine ⟨t, rfl, ht1, Slice.ext _ _ ?_⟩
    simp only [stored, ht1, h', ↓reduceDIte, Slice.from_val]
    exact ht2

theorem bounded_len_spec {N : Usize} (t : attributes.text.BoundedText N) :
    ∃ r, attributes.text.BoundedText.impl.len t = ok r ∧ r = t.length := ⟨_, rfl, rfl⟩

theorem bounded_clone_spec {N : Usize} (t : attributes.text.BoundedText N) :
    ∃ r, attributes.text.BoundedText.Insts.CoreCloneClone.clone t = ok r ∧ r = t := by
  unfold attributes.text.BoundedText.Insts.CoreCloneClone.clone
  obtain ⟨a, ha, hb⟩ := ok_of_spec
    (core.array.CloneArray.clone_spec core.clone.CloneU8 t.bytes (by intro b _; rfl))
  rw [ha]
  subst hb
  exact ⟨t, by simp [lift], rfl⟩

/-! ## Byte-wise equality -/

theorem bytes_equal_loop_unfold (a b : Slice U8) (i : Usize) :
    attributes.text.bytes_equal_loop a b i =
      (do let r ← attributes.text.bytes_equal_loop.body a b i
          match r with
          | ControlFlow.cont j => attributes.text.bytes_equal_loop a b j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.bytes_equal_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with j | x <;> rfl

theorem bytes_equal_loop_spec (a b : Slice U8) (hl : a.length = b.length) :
    ∀ (k : Nat) (i : Usize), a.length - i.val = k → i.val ≤ a.length →
      a.val.take i.val = b.val.take i.val →
      attributes.text.bytes_equal_loop a b i = ok (decide (a.val = b.val)) := by
  intro k
  induction k with
  | zero =>
    intro i hk hle hpre
    rw [bytes_equal_loop_unfold]
    unfold attributes.text.bytes_equal_loop.body
    have h : ¬ i < Slice.len a := by scalar_tac
    have ha : a.val.take i.val = a.val := List.take_of_length_le (by simp [Slice.length] at hk hle ⊢; omega)
    have hb : b.val.take i.val = b.val := List.take_of_length_le (by simp [Slice.length] at hk hle hl ⊢; omega)
    simp only [h, ↓reduceIte, bind_ok]
    rw [← ha, ← hb, hpre]; simp
  | succ k ih =>
    intro i hk hle hpre
    rw [bytes_equal_loop_unfold]
    unfold attributes.text.bytes_equal_loop.body
    have h : i < Slice.len a := by scalar_tac
    have hia : i.val < a.val.length := by scalar_tac
    have hib : i.val < b.val.length := by simp [Slice.length] at hl; omega
    have hga : a.val[i.val]? = some a.val[i.val] := List.getElem?_eq_getElem hia
    have hgb : b.val[i.val]? = some b.val[i.val] := List.getElem?_eq_getElem hib
    simp only [h, ↓reduceIte, get_eq, bind_ok, hga, hgb]
    by_cases hx : a.val[i.val] = b.val[i.val]
    · have hadd := Usize.checked_add_bv_spec i 1#usize
      cases hc : Usize.checked_add i 1#usize with
      | none =>
        rw [hc] at hadd
        simp only at hadd
        scalar_tac
      | some j =>
        rw [hc] at hadd
        simp only at hadd
        obtain ⟨_, hj, _⟩ := hadd
        have hj' : j.val = i.val + 1 := by simpa using hj
        simp only [hx, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, lift, bind_ok]
        apply ih j (by omega) (by omega)
        rw [hj', List.take_add_one, List.take_add_one, hpre, hga, hgb, hx]
    · have hne : a.val ≠ b.val := by
        intro hh; apply hx; simp only [hh]
      have hbne : (a.val[i.val] != b.val[i.val]) = true := by simpa using hx
      simp only [hbne, ↓reduceIte, hne, decide_false, bind_ok]

/-- `bytes_equal` is equality of the byte lists. -/
theorem bytes_equal_eq (a b : Slice U8) :
    attributes.text.bytes_equal a b = ok (decide (a = b)) := by
  unfold attributes.text.bytes_equal
  by_cases hl : Slice.len a = Slice.len b
  · have hl' : a.length = b.length := by scalar_tac
    simp only [hl, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
    rw [bytes_equal_loop_spec a b hl' _ 0#usize rfl (by simp) (by simp)]
    have hiff : a.val = b.val ↔ a = b := ⟨fun h => Slice.ext _ _ h, fun h => by rw [h]⟩
    simp only [hiff]
  · have hne : a ≠ b := by intro hh; apply hl; rw [hh]
    have : (Slice.len a != Slice.len b) = true := by simpa using hl
    simp only [this, ↓reduceIte, hne, decide_false]

theorem bytes_equal_spec (a b : Slice U8) :
    ∃ r, attributes.text.bytes_equal a b = ok r ∧ (r = true ↔ a = b) :=
  ⟨_, bytes_equal_eq a b, by simp⟩

/-! ## Tokens -/

/-- The bytes an owned token lends. -/
def tokenBytes {N : Usize} (t : attributes.text.TokenBuf N) : Slice U8 := stored t.text

/-- `TokenBuf::<N>::from_bytes`, for every capacity `N`: at most `N` bytes are copied exactly, and
longer text is refused with `TokenTooLong`. -/
theorem token_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.text.TokenBuf.impl.from_bytes N text = ok r ∧
      (text.length ≤ N.val →
        ∃ t, r = .Ok t ∧ t.text.length.val = text.length ∧ tokenBytes t = text) ∧
      (N.val < text.length → r = .Err attributes.UAttributesError.TokenTooLong) := by
  unfold attributes.text.TokenBuf.impl.from_bytes
  obtain ⟨o, ho, hfit, hover⟩ := bounded_from_bytes_spec N text
  rw [ho]
  simp only [bind_ok]
  cases o with
  | none =>
    refine ⟨_, rfl, ?_, fun _ => rfl⟩
    intro hle
    obtain ⟨t, ht, _⟩ := hfit hle
    cases ht
  | some t =>
    refine ⟨_, rfl, ?_, ?_⟩
    · intro hle
      obtain ⟨t', ht', hs⟩ := hfit hle
      cases ht'
      exact ⟨_, rfl, hs⟩
    · intro hgt
      have := hover hgt
      cases this

/-- `as_bytes` lends the stored text. For a copy made by `from_bytes` that is the original. -/
theorem token_as_bytes_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.as_bytes t = ok r ∧ r = tokenBytes t ∧
      ∀ text, attributes.text.TokenBuf.impl.from_bytes N text = ok (.Ok t) → r = text := by
  refine ⟨tokenBytes t, bounded_as_bytes_eq t.text, rfl, ?_⟩
  intro text h
  obtain ⟨r, hr, hfit, hover⟩ := token_from_bytes_spec N text
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have hle : text.length ≤ N.val := by
    by_contra hh
    have := hover (by omega)
    cases this
  obtain ⟨t', ht', _, hs⟩ := hfit hle
  cases ht'
  exact hs

theorem token_as_bytes_eq {N : Usize} (t : attributes.text.TokenBuf N) :
    attributes.text.TokenBuf.impl.as_bytes t = ok (tokenBytes t) := bounded_as_bytes_eq t.text

/-- `len`, `is_empty` and `capacity`. For a copy made by `from_bytes`, `len` is the length of the
text that `as_bytes` lends. -/
theorem token_len_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.len t = ok r ∧ r = t.text.length ∧
      ∀ text, attributes.text.TokenBuf.impl.from_bytes N text = ok (.Ok t) →
        r.val = text.length ∧ r.val = (tokenBytes t).length := by
  refine ⟨t.text.length, rfl, rfl, ?_⟩
  intro text h
  obtain ⟨r, hr, hfit, hover⟩ := token_from_bytes_spec N text
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have hle : text.length ≤ N.val := by
    by_contra hh
    have := hover (by omega)
    cases this
  obtain ⟨t', ht', hl, hs⟩ := hfit hle
  cases ht'
  exact ⟨hl, by rw [hs, hl]⟩

theorem token_is_empty_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.is_empty t = ok r ∧ (r = true ↔ t.text.length.val = 0) := by
  refine ⟨decide (t.text.length = 0#usize), ?_, ?_⟩
  · simp [attributes.text.TokenBuf.impl.is_empty, attributes.text.BoundedText.impl.len]
  · rw [decide_eq_true_iff]; constructor <;> intro h <;> scalar_tac

theorem token_capacity_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.capacity t = ok r ∧ r = N := ⟨_, rfl, rfl⟩

theorem token_eq_spec {N : Usize} (a b : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.Insts.CoreCmpPartialEqTokenBuf.eq a b = ok r ∧
      (r = true ↔ tokenBytes a = tokenBytes b) := by
  unfold attributes.text.TokenBuf.Insts.CoreCmpPartialEqTokenBuf.eq
  rw [token_as_bytes_eq, token_as_bytes_eq]
  simp only [bind_ok]
  exact bytes_equal_spec _ _

/-! ## Traceparents -/

/-- The bytes an owned traceparent lends. -/
def traceBytes {N : Usize} (t : attributes.trace.TraceParent N) : Slice U8 := stored t.text

/-- `TraceParent::<N>::from_bytes`, for every capacity `N`: at most `N` bytes are copied exactly, and
longer text is refused with `TraceParentTooLong`. -/
theorem trace_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.trace.TraceParent.impl.from_bytes N text = ok r ∧
      (text.length ≤ N.val →
        ∃ t, r = .Ok t ∧ t.text.length.val = text.length ∧ traceBytes t = text) ∧
      (N.val < text.length → r = .Err attributes.UAttributesError.TraceParentTooLong) := by
  unfold attributes.trace.TraceParent.impl.from_bytes
  obtain ⟨o, ho, hfit, hover⟩ := bounded_from_bytes_spec N text
  rw [ho]
  simp only [bind_ok]
  cases o with
  | none =>
    refine ⟨_, rfl, ?_, fun _ => rfl⟩
    intro hle
    obtain ⟨t, ht, _⟩ := hfit hle
    cases ht
  | some t =>
    refine ⟨_, rfl, ?_, ?_⟩
    · intro hle
      obtain ⟨t', ht', hs⟩ := hfit hle
      cases ht'
      exact ⟨_, rfl, hs⟩
    · intro hgt
      have := hover hgt
      cases this

/-- `as_bytes` lends the stored text. For a copy made by `from_bytes` that is the original. -/
theorem trace_as_bytes_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.impl.as_bytes t = ok r ∧ r = traceBytes t ∧
      ∀ text, attributes.trace.TraceParent.impl.from_bytes N text = ok (.Ok t) → r = text := by
  refine ⟨traceBytes t, bounded_as_bytes_eq t.text, rfl, ?_⟩
  intro text h
  obtain ⟨r, hr, hfit, hover⟩ := trace_from_bytes_spec N text
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have hle : text.length ≤ N.val := by
    by_contra hh
    have := hover (by omega)
    cases this
  obtain ⟨t', ht', _, hs⟩ := hfit hle
  cases ht'
  exact hs

theorem trace_as_bytes_eq {N : Usize} (t : attributes.trace.TraceParent N) :
    attributes.trace.TraceParent.impl.as_bytes t = ok (traceBytes t) := bounded_as_bytes_eq t.text

/-- `len`, `is_empty` and `capacity`. For a copy made by `from_bytes`, `len` is the length of the
text that `as_bytes` lends. -/
theorem trace_len_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.impl.len t = ok r ∧ r = t.text.length ∧
      ∀ text, attributes.trace.TraceParent.impl.from_bytes N text = ok (.Ok t) →
        r.val = text.length ∧ r.val = (traceBytes t).length := by
  refine ⟨t.text.length, rfl, rfl, ?_⟩
  intro text h
  obtain ⟨r, hr, hfit, hover⟩ := trace_from_bytes_spec N text
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have hle : text.length ≤ N.val := by
    by_contra hh
    have := hover (by omega)
    cases this
  obtain ⟨t', ht', hl, hs⟩ := hfit hle
  cases ht'
  exact ⟨hl, by rw [hs, hl]⟩

theorem trace_is_empty_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.impl.is_empty t = ok r ∧ (r = true ↔ t.text.length.val = 0) := by
  refine ⟨decide (t.text.length = 0#usize), ?_, ?_⟩
  · simp [attributes.trace.TraceParent.impl.is_empty, attributes.text.BoundedText.impl.len]
  · rw [decide_eq_true_iff]; constructor <;> intro h <;> scalar_tac

theorem trace_capacity_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.impl.capacity t = ok r ∧ r = N := ⟨_, rfl, rfl⟩

theorem trace_clone_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.Insts.CoreCloneClone.clone t = ok r ∧ r = t := by
  unfold attributes.trace.TraceParent.Insts.CoreCloneClone.clone
  obtain ⟨r, hr, rfl⟩ := bounded_clone_spec t.text
  rw [hr]
  exact ⟨t, by simp only [bind_ok], rfl⟩

/-- `==` compares the lent bytes. -/
theorem trace_eq_spec {N : Usize} (a b : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.Insts.CoreCmpPartialEqTraceParent.eq a b = ok r ∧
      (r = true ↔ traceBytes a = traceBytes b) := by
  unfold attributes.trace.TraceParent.Insts.CoreCmpPartialEqTraceParent.eq
  rw [trace_as_bytes_eq, trace_as_bytes_eq]
  simp only [bind_ok]
  exact bytes_equal_spec _ _

/-- `TraceParent::is_valid` is `traceValueWithPolicy` on the lent bytes. -/
theorem trace_is_valid_eq {N : Usize} (t : attributes.trace.TraceParent N)
    (rules : attributes.trace.TraceRules) :
    attributes.trace.TraceParent.impl.is_valid t rules =
      ok (traceValueWithPolicy (absRules rules) (absString (traceBytes t))) := by
  unfold attributes.trace.TraceParent.impl.is_valid
  rw [trace_as_bytes_eq]
  simp only [bind_ok]
  exact accepts_eq rules _

/-- The standalone diagnosis is exact for any capacity. Its success is both
the extracted predicate and the pinned, non-optional specification. -/
theorem trace_validate_spec {N : Usize} (t : attributes.trace.TraceParent N)
    (rules : attributes.trace.TraceRules) :
    ∃ r, attributes.trace.TraceParent.impl.validate t rules = ok r ∧
      r = traceVerdict (strictOf rules) (absText (traceBytes t)) ∧
      (r = .Ok () ↔ traceValueWithPolicy (absRules rules) (absString (traceBytes t)) = true) ∧
      (r = .Ok () ↔ attributes.trace.TraceParent.impl.is_valid t rules = ok true) := by
  obtain ⟨r, hr, he, hs⟩ := rules_validate_spec rules (traceBytes t)
  unfold attributes.trace.TraceParent.impl.validate
  rw [trace_as_bytes_eq, bind_ok, trace_is_valid_eq]
  refine ⟨r, hr, he, hs, ?_⟩
  simp only [hs, Result.ok.injEq]

theorem default_token_capacity_val : attributes.DEFAULT_TOKEN_CAPACITY.val = 2048 := by
  unfold attributes.DEFAULT_TOKEN_CAPACITY; rfl

theorem default_traceparent_capacity_val : attributes.DEFAULT_TRACEPARENT_CAPACITY.val = 128 := by
  unfold attributes.DEFAULT_TRACEPARENT_CAPACITY; rfl

end UpCoreAttributes
