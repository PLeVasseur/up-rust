-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Scalars

/-!
# Fixed-capacity text: a copy is exact or refused

`BoundedText N` has private fields (`length : u32`, `bytes : [u8; N]`), and `from_bytes` /
`copy_from_bytes` are its constructors/mutators. `stored` is the text a value lends. The theorems
show, for every capacity `N`, that:

* `from_bytes` returns an exact copy when the text fits (`≤ N` and `≤ 2^32 - 1`) and refuses it
  when it does not. It never returns a shortened copy.
* `copy_from_bytes` overwrites the prefix in place and zeroes every trailing byte, yielding the
  same canonical `BoundedText` regardless of previous buffer contents.
* `as_bytes` returns `stored`, which for a copy made by `from_bytes` or `copy_from_bytes` is the
  original text.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- A byte slice fits in `BoundedText<N>` when it fits both `N` and `u32::MAX`. -/
abbrev TextFits (N : Usize) (text : Slice U8) : Prop :=
  text.length ≤ N.val ∧ text.length ≤ 4294967295

theorem max_text_len_val : attributes.text.MAX_TEXT_LEN.val = 4294967295 := by
  simp [attributes.text.MAX_TEXT_LEN]

/-- The bytes a bounded text lends: the first `length` bytes, or none at all if `length` exceeds
the capacity, which no constructor builds. -/
def stored {N : Usize} (t : attributes.text.BoundedText N) : Slice U8 :=
  if h : t.length.val ≤ N.val then
    Slice.from (t.bytes.val.take t.length.val) (by have := t.bytes.property; scalar_tac)
  else Slice.from [] (by simp)

/-- Canonical zero-padded storage for `text` inside `BoundedText<N>`. -/
def canonBounded {N : Usize} (text : Slice U8) (h : text.length ≤ N.val) :
    attributes.text.BoundedText N :=
  ⟨UScalar.cast .U32 (Slice.len text),
   Array.from (text.val ++ List.replicate (N.val - text.val.length) 0#u8)
     (by simp [Slice.length] at h ⊢; omega)⟩

theorem canonBounded_length {N : Usize} (text : Slice U8) (h : TextFits N text) :
    (canonBounded text h.1).length.val = text.length := by
  have hl : (Slice.len text).val ≤ 4294967295 := by simpa [Slice.len_val, Slice.length] using h.2
  simp [canonBounded, cast_usize_u32 (Slice.len text) hl, Slice.length]

theorem stored_canonBounded {N : Usize} (text : Slice U8) (h : TextFits N text) :
    stored (canonBounded text h.1) = text := by
  apply Slice.ext
  have hl : (canonBounded text h.1).length.val = text.length := canonBounded_length text h
  simp only [stored, hl]
  rw [dite_eq_left_of_eq_true (eq_true h.1)]
  simp only [Slice.from_val, canonBounded, Array.from_val, Slice.length]
  exact List.take_left' rfl

/-- Any stored view fits its own capacity and `u32::MAX` (because `length` is a `u32`). -/
theorem stored_fits {N : Usize} (t : attributes.text.BoundedText N) :
    TextFits N (stored t) := by
  unfold TextFits stored
  split
  · rename_i h
    have hu : t.length.val ≤ 4294967295 := by
      have := t.length.hBounds
      simp only [UScalarTy.U32_numBits_eq] at this
      omega
    simp only [Slice.length, Slice.from_val, List.length_take]
    exact ⟨le_trans (min_le_left _ _) h, le_trans (min_le_left _ _) hu⟩
  · simp [Slice.length]

theorem bounded_as_bytes_eq {N : Usize} (t : attributes.text.BoundedText N) :
    attributes.text.BoundedText.impl.as_bytes t = ok (stored t) := by
  unfold attributes.text.BoundedText.impl.as_bytes
  simp only [lift, bind_ok, core.slice.Slice.get,
    core.slice.index.SliceIndexRangeToUsizeSlice.get, cast_u32_usize, stored]
  have hl : (Array.to_slice t.bytes).length = N.val := by simp [Slice.length]
  by_cases h : t.length.val ≤ N.val
  · have h' : t.length.val ≤ (Array.to_slice t.bytes).length := by omega
    simp only [h', ↓reduceIte, h, ↓reduceDIte, bind_ok, ok.injEq]
    exact Slice.ext _ _ (by simp)
  · have h' : ¬ t.length.val ≤ (Array.to_slice t.bytes).length := by omega
    simp only [h', ↓reduceIte, h, ↓reduceDIte, bind_ok, ok.injEq]
    exact Slice.ext _ _ (by simp only [Array.val_to_slice, Slice.from_val]; rfl)

theorem bounded_zero_eq (N : Usize) :
    attributes.text.BoundedText.impl.ZERO N = ⟨0#u32, Array.repeat N 0#u8⟩ := by
  simp [attributes.text.BoundedText.impl.ZERO]

theorem bounded_clear_spec {N : Usize} (t : attributes.text.BoundedText N) :
    attributes.text.BoundedText.impl.clear t = ok (attributes.text.BoundedText.impl.ZERO N) := by
  unfold attributes.text.BoundedText.impl.clear
  rw [bounded_zero_eq]
  simp only [lift, bind_ok, Array.to_slice_mut, slice_fill_u8_eq, core.hint.black_box,
    core.sync.atomic.compiler_fence, uncurry_apply_pair]
  have hlen : (Slice.from (List.replicate (Array.to_slice t.bytes).val.length 0#u8)
      (by simp [Array.to_slice]; scalar_tac)).val.length = N.val := by
    simp [Array.to_slice]
  have hbytes : Array.from_slice t.bytes
      (Slice.from (List.replicate (Array.to_slice t.bytes).val.length 0#u8)
        (by simp [Array.to_slice]; scalar_tac)) = Array.repeat N 0#u8 := by
    apply Std.Array.ext
    rw [Array.from_slice_val _ _ hlen]
    simp [Array.to_slice, Array.repeat]
  exact congrArg ok (congrArg (attributes.text.BoundedText.mk 0#u32) hbytes)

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

theorem from_bytes_loop_spec {N : Usize} (text : Slice U8) (hfit : TextFits N text) :
    ∀ (k : Nat) (index : Usize) (bytes : Array U8 N), text.length - index.val = k →
      index.val ≤ text.length →
      bytes.val = text.val.take index.val ++ List.replicate (N.val - index.val) 0#u8 →
      attributes.text.BoundedText.impl.from_bytes_loop text bytes index =
        ok (some (canonBounded text hfit.1)) := by
  intro k
  induction k with
  | zero =>
    intro index bytes hk hle hinv
    rw [from_bytes_loop_unfold]
    unfold attributes.text.BoundedText.impl.from_bytes_loop.body
    have h : ¬ index < Slice.len text := by scalar_tac
    have he : index.val = text.length := by omega
    simp only [h, ↓reduceIte, lift, bind_ok, ok.injEq, Option.some.injEq]
    have hbytes : bytes = (canonBounded text hfit.1).bytes := by
      apply Std.Array.ext
      rw [hinv, he]
      simp [canonBounded, Slice.length]
    cases bytes
    simp only [canonBounded] at hbytes ⊢
    exact congrArg _ hbytes
  | succ k ih =>
    intro index bytes hk hle hinv
    rw [from_bytes_loop_unfold]
    unfold attributes.text.BoundedText.impl.from_bytes_loop.body
    have h : index < Slice.len text := by scalar_tac
    have hlt : index.val < text.val.length := by scalar_tac
    have hb : bytes.val.length = N.val := by simp
    have hN : text.length ≤ N.val := hfit.1
    have hlt' : index.val < bytes.val.length := by simp [Slice.length] at hN; omega
    have hget : text.val[index.val]? = some text.val[index.val] := List.getElem?_eq_getElem hlt
    have hget' : (Array.to_slice bytes).val[index.val]? = some bytes.val[index.val] := by
      simp [List.getElem?_eq_getElem hlt']
    have hmax : text.length ≤ Usize.max := slice_len_le_max text
    have hj : (core.num.Usize.wrapping_add index 1#usize).val = index.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    have hset : ((Array.to_slice bytes).set_opt index (some text.val[index.val])).val =
        bytes.val.set index.val text.val[index.val] := by
      simp [set_opt_some]
    have hlen : ((Array.to_slice bytes).set_opt index (some text.val[index.val])).val.length =
        N.val := by
      rw [hset]; simp
    have hnext : (Array.from_slice bytes
        ((Array.to_slice bytes).set_opt index (some text.val[index.val]))).val =
        text.val.take (index.val + 1) ++ List.replicate (N.val - (index.val + 1)) 0#u8 := by
      rw [Array.from_slice_val _ _ hlen, hset, hinv]
      have htlen : (text.val.take index.val).length = index.val := by simp; omega
      have hrep : List.replicate (N.val - index.val) 0#u8 =
          0#u8 :: List.replicate (N.val - (index.val + 1)) 0#u8 := by
        rw [show N.val - index.val = (N.val - (index.val + 1)) + 1 by simp [Slice.length] at hN; omega,
          List.replicate_succ]
      rw [hrep]
      have hmid : (text.val.take index.val ++ 0#u8 :: List.replicate (N.val - (index.val + 1)) 0#u8).set
          index.val text.val[index.val] =
          text.val.take index.val ++ text.val[index.val] :: List.replicate (N.val - (index.val + 1)) 0#u8 := by
        simpa [htlen] using
          set_mid (text.val.take index.val) (List.replicate (N.val - (index.val + 1)) 0#u8)
            0#u8 text.val[index.val]
      rw [hmid, List.take_add_one, hget, Option.toList_some, List.append_assoc, List.singleton_append]
    have hih := ih (core.num.Usize.wrapping_add index 1#usize)
      (Array.from_slice bytes ((Array.to_slice bytes).set_opt index (some text.val[index.val])))
      (by rw [hj]; omega) (by rw [hj]; omega) (by rw [hj]; exact hnext)
    simp only [h, ↓reduceIte, get_eq, hget, bind_ok, lift, Array.to_slice_mut,
      core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
    show (do
        let r ← (match (Array.to_slice bytes).val[index.val]? with
          | none => (ok (ControlFlow.done none) :
              Result (ControlFlow (Array U8 N × Usize) (Option (attributes.text.BoundedText N))))
          | some _ => ok (ControlFlow.cont (Array.from_slice bytes
              ((Array.to_slice bytes).set_opt index (some text.val[index.val])),
              core.num.Usize.wrapping_add index 1#usize)))
        match r with
          | ControlFlow.cont (b, j) => attributes.text.BoundedText.impl.from_bytes_loop text b j
          | ControlFlow.done x => ok x) = ok (some (canonBounded text hfit.1))
    rw [hget']
    simp only [bind_ok]
    exact hih

/-- `from_bytes` copies text that fits (`≤ N` and `≤ u32::MAX`) into canonical zero-padded storage,
and refuses longer text. -/
theorem bounded_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.text.BoundedText.impl.from_bytes N text = ok r ∧
      (∀ h : TextFits N text,
        r = some (canonBounded text h.1) ∧ (canonBounded text h.1).length.val = text.length ∧
          stored (canonBounded text h.1) = text) ∧
      (¬ TextFits N text → r = none) := by
  unfold attributes.text.BoundedText.impl.from_bytes
  by_cases h1 : Slice.len text > N
  · have h1' : N.val < text.length := by scalar_tac
    exact ⟨none, by simp [h1], fun h => by omega, fun _ => rfl⟩
  · by_cases h2 : Slice.len text > attributes.text.MAX_TEXT_LEN
    · have h2' : 4294967295 < text.length := by have := max_text_len_val; scalar_tac
      exact ⟨none, by simp [h1, h2], fun h => by omega, fun _ => rfl⟩
    · have hfit : TextFits N text := by
        have := max_text_len_val
        constructor <;> scalar_tac
      have hloop := from_bytes_loop_spec text hfit _ 0#usize (Array.repeat N 0#u8) rfl
        (by simp) (by simp [Array.repeat])
      refine ⟨some (canonBounded text hfit.1), by simp only [h1, h2, ↓reduceIte]; exact hloop,
        fun _ => ⟨rfl, canonBounded_length text hfit, stored_canonBounded text hfit⟩,
        fun hn => absurd hfit hn⟩

theorem copy_from_bytes_loop1_unfold {N : Usize} (self : attributes.text.BoundedText N) (i : Usize) :
    attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0 self i =
      (do let r ← attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0.body self i
          match r with
          | ControlFlow.cont (s, j) =>
              attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0 s j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0, loop.eq_1]
  congr 1; funext r; rcases r with ⟨s, j⟩ | x <;> rfl

theorem copy_from_bytes_loop1_spec {N : Usize} (prefix_ : List U8) (_hp : prefix_.length ≤ N.val) :
    ∀ (k : Nat) (index : Usize) (self : attributes.text.BoundedText N), N.val - index.val = k →
      prefix_.length ≤ index.val → index.val ≤ N.val →
      self.bytes.val.take index.val =
        prefix_ ++ List.replicate (index.val - prefix_.length) 0#u8 →
      ∃ out, attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0 self index = ok out ∧
        out.bytes.val = prefix_ ++ List.replicate (N.val - prefix_.length) 0#u8 := by
  intro k
  induction k with
  | zero =>
    intro index self hk hge hle hinv
    rw [copy_from_bytes_loop1_unfold]
    unfold attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0.body
    have h : ¬ index < N := by scalar_tac
    have he : index.val = N.val := by omega
    refine ⟨self, by simp [h], ?_⟩
    have htake : self.bytes.val.take N.val = self.bytes.val := by simp
    rw [← htake, ← he, hinv, he]
  | succ k ih =>
    intro index self hk hge hle hinv
    rw [copy_from_bytes_loop1_unfold]
    have h : index < N := by scalar_tac
    have hlt : index.val < self.bytes.val.length := by simp; omega
    have hget : (Array.to_slice self.bytes).val[index.val]? = some self.bytes.val[index.val] := by
      simp [List.getElem?_eq_getElem hlt]
    have hj : (core.num.Usize.wrapping_add index 1#usize).val = index.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; have := N.hBounds; scalar_tac)]; rfl
    have hset : ((Array.to_slice self.bytes).set_opt index (some 0#u8)).val =
        self.bytes.val.set index.val 0#u8 := by simp [set_opt_some]
    have hlen : ((Array.to_slice self.bytes).set_opt index (some 0#u8)).val.length = N.val := by
      rw [hset]; simp
    let nextBytes := Array.from_slice self.bytes ((Array.to_slice self.bytes).set_opt index (some 0#u8))
    have hinv' : nextBytes.val.take (index.val + 1) =
        prefix_ ++ List.replicate ((index.val + 1) - prefix_.length) 0#u8 := by
      simp only [nextBytes, Array.from_slice_val _ _ hlen, hset]
      rw [List.take_add_one, List.take_set_of_le (Nat.le_refl _), hinv,
        List.getElem?_set_self hlt, Option.toList_some,
        show (index.val + 1) - prefix_.length = (index.val - prefix_.length) + 1 by omega,
        List.replicate_succ', List.append_assoc]
    obtain ⟨out, hout, hbytes⟩ := ih (core.num.Usize.wrapping_add index 1#usize)
      { self with bytes := nextBytes } (by rw [hj]; omega) (by rw [hj]; omega) (by rw [hj]; omega)
      (by rw [hj]; exact hinv')
    refine ⟨out, ?_, hbytes⟩
    have hstep : attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0.body self index =
        ok (ControlFlow.cont ({ self with bytes := nextBytes },
          core.num.Usize.wrapping_add index 1#usize)) := by
      unfold attributes.text.BoundedText.impl.copy_from_bytes_loop0_loop0.body
      simp only [h, ↓reduceIte, lift, bind_ok, Array.to_slice_mut,
        core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
      change ((match (Array.to_slice self.bytes).val[index.val]? with
          | none => ok (Array.from_slice self.bytes ((Array.to_slice self.bytes).set_opt index none))
          | some _ => ok nextBytes) >>= fun a =>
        ok (ControlFlow.cont ({ self with bytes := a },
          core.num.Usize.wrapping_add index 1#usize))) = _
      rw [hget]; exact bind_ok _ _
    rw [hstep, bind_ok]
    exact hout

theorem copy_from_bytes_loop0_unfold {N : Usize} (self : attributes.text.BoundedText N)
    (text : Slice U8) (i : Usize) :
    attributes.text.BoundedText.impl.copy_from_bytes_loop0 self text i =
      (do let r ← attributes.text.BoundedText.impl.copy_from_bytes_loop0.body text self i
          match r with
          | ControlFlow.cont (s, j) =>
              attributes.text.BoundedText.impl.copy_from_bytes_loop0 s text j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.BoundedText.impl.copy_from_bytes_loop0, loop.eq_1]
  congr 1; funext r; rcases r with ⟨s, j⟩ | x <;> rfl

theorem copy_from_bytes_loop0_spec {N : Usize} (text : Slice U8) (hfit : TextFits N text) :
    ∀ (k : Nat) (index : Usize) (self : attributes.text.BoundedText N), text.length - index.val = k →
      index.val ≤ text.length →
      self.bytes.val.take index.val = text.val.take index.val →
      attributes.text.BoundedText.impl.copy_from_bytes_loop0 self text index =
        ok ((canonBounded text hfit.1).length, (canonBounded text hfit.1).bytes) := by
  intro k
  induction k with
  | zero =>
    intro index self hk hle hinv
    rw [copy_from_bytes_loop0_unfold]
    unfold attributes.text.BoundedText.impl.copy_from_bytes_loop0.body
    have h : ¬ index < Slice.len text := by scalar_tac
    have he : index.val = text.length := by omega
    have htake : self.bytes.val.take index.val =
        text.val ++ List.replicate (index.val - text.val.length) 0#u8 := by
      rw [hinv, he]
      simp [Slice.length]
    obtain ⟨out, hout, hbytes⟩ := copy_from_bytes_loop1_spec text.val hfit.1 (N.val - index.val)
      index self rfl (by simp [Slice.length] at he; omega) (by have := hfit.1; omega) htake
    simp only [h, ↓reduceIte, hout, bind_ok, lift, core.hint.black_box,
      core.sync.atomic.compiler_fence, uncurry_apply_pair, ok.injEq, Prod.mk.injEq]
    refine ⟨rfl, ?_⟩
    apply Std.Array.ext
    rw [hbytes]
    simp [canonBounded]
  | succ k ih =>
    intro index self hk hle hinv
    rw [copy_from_bytes_loop0_unfold]
    unfold attributes.text.BoundedText.impl.copy_from_bytes_loop0.body
    have h : index < Slice.len text := by scalar_tac
    have hlt : index.val < text.val.length := by scalar_tac
    have hN : text.length ≤ N.val := hfit.1
    have hlt' : index.val < self.bytes.val.length := by simp [Slice.length] at hN ⊢; omega
    have hget : text.val[index.val]? = some text.val[index.val] := List.getElem?_eq_getElem hlt
    have hget' : (Array.to_slice self.bytes).val[index.val]? = some self.bytes.val[index.val] := by
      simp [List.getElem?_eq_getElem hlt']
    have hmax : text.length ≤ Usize.max := slice_len_le_max text
    have hj : (core.num.Usize.wrapping_add index 1#usize).val = index.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    have hset : ((Array.to_slice self.bytes).set_opt index (some text.val[index.val])).val =
        self.bytes.val.set index.val text.val[index.val] := by simp [set_opt_some]
    have hlen : ((Array.to_slice self.bytes).set_opt index (some text.val[index.val])).val.length =
        N.val := by rw [hset]; simp
    let nextBytes := Array.from_slice self.bytes
      ((Array.to_slice self.bytes).set_opt index (some text.val[index.val]))
    have hih := ih (core.num.Usize.wrapping_add index 1#usize) { self with bytes := nextBytes }
      (by rw [hj]; omega) (by rw [hj]; omega) (by
        rw [hj]
        simp only [nextBytes, Array.from_slice_val _ _ hlen, hset, List.take_add_one,
          List.take_set_of_le (Nat.le_refl _), hinv, List.getElem?_set_self hlt', hget])
    simp only [h, ↓reduceIte, get_eq, hget, bind_ok, lift, Array.to_slice_mut,
      core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
    show (do
        let r ← (match (Array.to_slice self.bytes).val[index.val]? with
          | none => (ok (ControlFlow.done (self.length,
              Array.from_slice self.bytes ((Array.to_slice self.bytes).set_opt index none))) :
              Result (ControlFlow (attributes.text.BoundedText N × Usize) (U32 × Array U8 N)))
          | some _ => ok (ControlFlow.cont ({ self with bytes := nextBytes },
              core.num.Usize.wrapping_add index 1#usize)))
        match r with
          | ControlFlow.cont (s, j) => attributes.text.BoundedText.impl.copy_from_bytes_loop0 s text j
          | ControlFlow.done x => ok x) =
      ok ((canonBounded text hfit.1).length, (canonBounded text hfit.1).bytes)
    rw [hget']
    simp only [bind_ok]
    exact hih

/-- `copy_from_bytes` overwrites the whole buffer canonically when `TextFits`, independent of `self`,
and is a no-op otherwise. -/
theorem bounded_copy_from_bytes_spec {N : Usize} (self : attributes.text.BoundedText N)
    (text : Slice U8) :
    (∀ h : TextFits N text,
      attributes.text.BoundedText.impl.copy_from_bytes self text = ok (canonBounded text h.1)) ∧
    (¬ TextFits N text →
      attributes.text.BoundedText.impl.copy_from_bytes self text = ok self) := by
  unfold attributes.text.BoundedText.impl.copy_from_bytes
  by_cases h1 : Slice.len text > N
  · have h1' : N.val < text.length := by scalar_tac
    exact ⟨fun h => by omega, fun _ => by simp [h1]⟩
  · by_cases h2 : Slice.len text > attributes.text.MAX_TEXT_LEN
    · have h2' : 4294967295 < text.length := by have := max_text_len_val; scalar_tac
      exact ⟨fun h => by omega, fun _ => by simp [h1, h2]⟩
    · have hfit : TextFits N text := by
        have := max_text_len_val
        constructor <;> scalar_tac
      have hloop := copy_from_bytes_loop0_spec text hfit _ 0#usize self rfl (by simp) (by simp)
      refine ⟨fun _ => ?_, fun hn => absurd hfit hn⟩
      simp only [h1, h2, ↓reduceIte, hloop, bind_ok]
      rfl

theorem bounded_len_spec {N : Usize} (t : attributes.text.BoundedText N) :
    ∃ r, attributes.text.BoundedText.impl.len t = ok r ∧ r.val = t.length.val :=
  ⟨UScalar.cast .Usize t.length, rfl, cast_u32_usize t.length⟩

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

/-- `TokenBuf::<N>::from_bytes`, for every capacity `N`: text fitting `N` and `u32::MAX` is copied
exactly, and longer text is refused with `TokenTooLong`. -/
theorem token_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.text.TokenBuf.impl.from_bytes N text = ok r ∧
      (TextFits N text →
        ∃ t, r = .Ok t ∧ t.text.length.val = text.length ∧ tokenBytes t = text) ∧
      (¬ TextFits N text → r = .Err attributes.UAttributesError.TokenTooLong) := by
  unfold attributes.text.TokenBuf.impl.from_bytes
  obtain ⟨o, ho, hfit, hover⟩ := bounded_from_bytes_spec N text
  rw [ho]
  simp only [bind_ok]
  cases o with
  | none =>
    refine ⟨_, rfl, ?_, fun _ => rfl⟩
    intro hle
    have := (hfit hle).1
    cases this
  | some t =>
    refine ⟨_, rfl, ?_, ?_⟩
    · intro hle
      obtain ⟨ht, hl, hs⟩ := hfit hle
      cases ht
      exact ⟨_, rfl, hl, hs⟩
    · intro hgt
      have := hover hgt
      cases this

/-- `TokenBuf::put_into` updates an optional slot canonically when `bytes` fits, independent of `dst`. -/
theorem token_put_into_spec {N : Usize} (dst : Option (attributes.text.TokenBuf N))
    (bytes : Option (Slice U8)) :
    (bytes = none → attributes.text.TokenBuf.impl.put_into dst bytes = ok none) ∧
    (∀ text (h : TextFits N text), bytes = some text →
      attributes.text.TokenBuf.impl.put_into dst bytes =
        ok (some ⟨canonBounded text h.1⟩)) := by
  constructor
  · rintro rfl
    unfold attributes.text.TokenBuf.impl.put_into
    cases dst with
    | none => rfl
    | some stored => simp [bounded_clear_spec]
  · rintro text h rfl
    unfold attributes.text.TokenBuf.impl.put_into
    cases dst with
    | none =>
      simp only [core.option.Option.is_none, Option.isNone, ↓reduceIte, bind_ok,
        (bounded_copy_from_bytes_spec _ text).1 h]
    | some stored =>
      simp only [core.option.Option.is_none, Option.isNone, Bool.false_eq_true, ↓reduceIte, bind_ok,
        (bounded_copy_from_bytes_spec _ text).1 h]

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
  have hle : TextFits N text := by
    by_contra hh
    have := hover hh
    cases this
  obtain ⟨t', ht', _, hs⟩ := hfit hle
  cases ht'
  exact hs

theorem token_as_bytes_eq {N : Usize} (t : attributes.text.TokenBuf N) :
    attributes.text.TokenBuf.impl.as_bytes t = ok (tokenBytes t) := bounded_as_bytes_eq t.text

/-- `len`, `is_empty` and `capacity`. For a copy made by `from_bytes`, `len` is the length of the
text that `as_bytes` lends. -/
theorem token_len_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.len t = ok r ∧ r.val = t.text.length.val ∧
      ∀ text, attributes.text.TokenBuf.impl.from_bytes N text = ok (.Ok t) →
        r.val = text.length ∧ r.val = (tokenBytes t).length := by
  refine ⟨UScalar.cast .Usize t.text.length, rfl, cast_u32_usize t.text.length, ?_⟩
  intro text h
  obtain ⟨r, hr, hfit, hover⟩ := token_from_bytes_spec N text
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have hle : TextFits N text := by
    by_contra hh
    have := hover hh
    cases this
  obtain ⟨t', ht', hl, hs⟩ := hfit hle
  cases ht'
  rw [cast_u32_usize]
  exact ⟨hl, by rw [hs, hl]⟩

theorem token_is_empty_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.is_empty t = ok r ∧ (r = true ↔ t.text.length.val = 0) := by
  refine ⟨decide (UScalar.cast .Usize t.text.length = 0#usize), ?_, ?_⟩
  · simp [attributes.text.TokenBuf.impl.is_empty, attributes.text.BoundedText.impl.len]
  · rw [decide_eq_true_iff]
    constructor
    · intro h
      have hv := congrArg UScalar.val h
      rw [cast_u32_usize] at hv
      exact hv
    · intro h
      apply UScalar.eq_of_val_eq
      rw [cast_u32_usize]
      exact h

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

/-- `TraceParent::<N>::from_bytes`, for every capacity `N`: text fitting `N` and `u32::MAX` is
copied exactly, and longer text is refused with `TraceParentTooLong`. -/
theorem trace_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.trace.TraceParent.impl.from_bytes N text = ok r ∧
      (TextFits N text →
        ∃ t, r = .Ok t ∧ t.text.length.val = text.length ∧ traceBytes t = text) ∧
      (¬ TextFits N text → r = .Err attributes.UAttributesError.TraceParentTooLong) := by
  unfold attributes.trace.TraceParent.impl.from_bytes
  obtain ⟨o, ho, hfit, hover⟩ := bounded_from_bytes_spec N text
  rw [ho]
  simp only [bind_ok]
  cases o with
  | none =>
    refine ⟨_, rfl, ?_, fun _ => rfl⟩
    intro hle
    have := (hfit hle).1
    cases this
  | some t =>
    refine ⟨_, rfl, ?_, ?_⟩
    · intro hle
      obtain ⟨ht, hl, hs⟩ := hfit hle
      cases ht
      exact ⟨_, rfl, hl, hs⟩
    · intro hgt
      have := hover hgt
      cases this

/-- `TraceParent::put_into` updates an optional slot canonically when `bytes` fits, independent of `dst`. -/
theorem trace_put_into_spec {N : Usize} (dst : Option (attributes.trace.TraceParent N))
    (bytes : Option (Slice U8)) :
    (bytes = none → attributes.trace.TraceParent.impl.put_into dst bytes = ok none) ∧
    (∀ text (h : TextFits N text), bytes = some text →
      attributes.trace.TraceParent.impl.put_into dst bytes =
        ok (some ⟨canonBounded text h.1⟩)) := by
  constructor
  · rintro rfl
    unfold attributes.trace.TraceParent.impl.put_into
    cases dst with
    | none => rfl
    | some stored => simp [bounded_clear_spec]
  · rintro text h rfl
    unfold attributes.trace.TraceParent.impl.put_into
    cases dst with
    | none =>
      simp only [core.option.Option.is_none, Option.isNone, ↓reduceIte, bind_ok,
        (bounded_copy_from_bytes_spec _ text).1 h]
    | some stored =>
      simp only [core.option.Option.is_none, Option.isNone, Bool.false_eq_true, ↓reduceIte, bind_ok,
        (bounded_copy_from_bytes_spec _ text).1 h]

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
  have hle : TextFits N text := by
    by_contra hh
    have := hover hh
    cases this
  obtain ⟨t', ht', _, hs⟩ := hfit hle
  cases ht'
  exact hs

theorem trace_as_bytes_eq {N : Usize} (t : attributes.trace.TraceParent N) :
    attributes.trace.TraceParent.impl.as_bytes t = ok (traceBytes t) := bounded_as_bytes_eq t.text

/-- `len`, `is_empty` and `capacity`. For a copy made by `from_bytes`, `len` is the length of the
text that `as_bytes` lends. -/
theorem trace_len_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.impl.len t = ok r ∧ r.val = t.text.length.val ∧
      ∀ text, attributes.trace.TraceParent.impl.from_bytes N text = ok (.Ok t) →
        r.val = text.length ∧ r.val = (traceBytes t).length := by
  refine ⟨UScalar.cast .Usize t.text.length, rfl, cast_u32_usize t.text.length, ?_⟩
  intro text h
  obtain ⟨r, hr, hfit, hover⟩ := trace_from_bytes_spec N text
  rw [h] at hr
  simp only [ok.injEq] at hr
  subst hr
  have hle : TextFits N text := by
    by_contra hh
    have := hover hh
    cases this
  obtain ⟨t', ht', hl, hs⟩ := hfit hle
  cases ht'
  rw [cast_u32_usize]
  exact ⟨hl, by rw [hs, hl]⟩

theorem trace_is_empty_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    ∃ r, attributes.trace.TraceParent.impl.is_empty t = ok r ∧ (r = true ↔ t.text.length.val = 0) := by
  refine ⟨decide (UScalar.cast .Usize t.text.length = 0#usize), ?_, ?_⟩
  · simp [attributes.trace.TraceParent.impl.is_empty, attributes.text.BoundedText.impl.len]
  · rw [decide_eq_true_iff]
    constructor
    · intro h
      have hv := congrArg UScalar.val h
      rw [cast_u32_usize] at hv
      exact hv
    · intro h
      apply UScalar.eq_of_val_eq
      rw [cast_u32_usize]
      exact h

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

end UpCoreAttributes
