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
  simp only [lift, bind_ok, Array.to_slice_mut, slice_fill_u8_eq, uncurry_apply_pair]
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

theorem from_bytes_loop_unfold {N : Usize} (text : Slice U8) (length : U32) (bytes : Array U8 N) (i : Usize) :
    attributes.text.BoundedText.impl.from_bytes_loop text length bytes i =
      (do let r ← attributes.text.BoundedText.impl.from_bytes_loop.body text length bytes i
          match r with
          | ControlFlow.cont (b, j) => attributes.text.BoundedText.impl.from_bytes_loop text length b j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.BoundedText.impl.from_bytes_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with ⟨b, j⟩ | x <;> rfl

theorem from_bytes_loop_spec {N : Usize} (text : Slice U8) (hfit : TextFits N text) :
    ∀ (k : Nat) (index : Usize) (bytes : Array U8 N), text.length - index.val = k →
      index.val ≤ text.length →
      bytes.val = text.val.take index.val ++ List.replicate (N.val - index.val) 0#u8 →
      attributes.text.BoundedText.impl.from_bytes_loop text (UScalar.cast .U32 (Slice.len text)) bytes index =
        ok (some (canonBounded text hfit.1)) := by
  intro k
  induction k with
  | zero =>
    intro index bytes hk hle hinv
    rw [from_bytes_loop_unfold]
    unfold attributes.text.BoundedText.impl.from_bytes_loop.body
    have h : ¬ index < Slice.len text := by scalar_tac
    have he : index.val = text.length := by omega
    simp only [h, ↓reduceIte, bind_ok, ok.injEq, Option.some.injEq]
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
          | ControlFlow.cont (b, j) => attributes.text.BoundedText.impl.from_bytes_loop text (UScalar.cast .U32 (Slice.len text)) b j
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
  · by_cases h2 : (Slice.len text).val ≤ 4294967295
    · have hfit : TextFits N text := by constructor <;> scalar_tac
      have hloop := from_bytes_loop_spec text hfit _ 0#usize (Array.repeat N 0#u8) rfl
        (by simp) (by simp [Array.repeat])
      refine ⟨some (canonBounded text hfit.1),
        by simp only [h1, ↓reduceIte, usize_to_u32_of_le _ h2, bind_ok]; exact hloop,
        fun _ => ⟨rfl, canonBounded_length text hfit, stored_canonBounded text hfit⟩,
        fun hn => absurd hfit hn⟩
    · have h2' : 4294967295 < (Slice.len text).val := by omega
      have h2l : 4294967295 < text.length := by simpa [Slice.len_val, Slice.length] using h2'
      exact ⟨none, by simp [h1, usize_to_u32_of_gt _ h2'], fun h => by omega, fun _ => rfl⟩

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
  · by_cases h2 : (Slice.len text).val ≤ 4294967295
    · have hfit : TextFits N text := by constructor <;> scalar_tac
      refine ⟨fun _ => ?_, fun hn => absurd hfit hn⟩
      let z : Slice U8 :=
        Slice.from (List.replicate (Array.to_slice self.bytes).val.length 0#u8)
          (by simp; scalar_tac)
      obtain ⟨⟨cb, s2⟩, hc, hcp⟩ := copy_into_spec z 0#usize text
      have hzlen : z.val.length = N.val := by simp [z, Array.to_slice]
      have hle : (0#usize).val + text.val.length ≤ z.val.length := by
        rw [hzlen, show (0#usize).val = 0 from rfl, Nat.zero_add]; exact hfit.1
      simp only [hle, ↓reduceIte] at hcp
      have hs2_val : s2.val = text.val ++ List.replicate (N.val - text.val.length) 0#u8 := by
        rw [hcp.2]
        simp [overwrite, z, Array.to_slice, List.drop_replicate]
      have hs2_len : s2.val.length = N.val := by
        rw [hs2_val]; simp; have := hfit.1; omega
      simp only [h1, ↓reduceIte, usize_to_u32_of_le _ h2, lift, Array.to_slice_mut, bind_ok,
        slice_fill_u8_eq, uncurry_apply_pair]
      have hc' : transport.copy_into
          (Slice.from (List.replicate (Array.to_slice self.bytes).val.length 0#u8)
            (by simp; scalar_tac)) 0#usize text = ok (cb, s2) := hc
      simp only [hc', bind_ok, uncurry_apply_pair, ok.injEq]
      have hbytes : Array.from_slice self.bytes s2 = (canonBounded text hfit.1).bytes := by
        apply Std.Array.ext
        rw [Array.from_slice_val _ _ hs2_len, hs2_val]
        simp [canonBounded]
      rw [hbytes]; rfl
    · have h2' : 4294967295 < (Slice.len text).val := by omega
      have h2l : 4294967295 < text.length := by simpa [Slice.len_val, Slice.length] using h2'
      exact ⟨fun h => by omega, fun _ => by simp [h1, usize_to_u32_of_gt _ h2']⟩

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

/-! ## Constant-time byte comparison (`ct_eq_bytes`) -/

private theorem uscalar_eq_of_bv {ty} {a b : UScalar ty} (h : a.bv = b.bv) : a = b := by
  cases a; cases b; cases h; rfl

private theorem u8_xor_zero_iff (a b : U8) : (a ^^^ b) = 0#u8 ↔ a = b := by
  constructor
  · intro h
    apply uscalar_eq_of_bv
    exact BitVec.xor_eq_zero_iff.mp (congrArg UScalar.bv h)
  · rintro rfl
    apply uscalar_eq_of_bv
    exact BitVec.xor_self

private theorem u8_or_zero_iff (a b : U8) : (a ||| b) = 0#u8 ↔ a = 0#u8 ∧ b = 0#u8 := by
  constructor
  · intro h
    have ⟨h1, h2⟩ := BitVec.or_eq_zero_iff.mp (congrArg UScalar.bv h)
    exact ⟨uscalar_eq_of_bv h1, uscalar_eq_of_bv h2⟩
  · rintro ⟨rfl, rfl⟩
    apply uscalar_eq_of_bv
    rfl

private theorem u32_xor_zero_iff (a b : U32) : (a ^^^ b) = 0#u32 ↔ a = b := by
  constructor
  · intro h
    apply uscalar_eq_of_bv
    exact BitVec.xor_eq_zero_iff.mp (congrArg UScalar.bv h)
  · rintro rfl
    apply uscalar_eq_of_bv
    exact BitVec.xor_self

private theorem from_u32_u8_zero_iff (b : U8) :
    core.convert.num.FromU32U8.from b = 0#u32 ↔ b = 0#u8 := by
  constructor
  · intro h
    apply UScalar.eq_of_val_eq
    have hv : (BitVec.setWidth 32 b.bv).toNat = 0 := congrArg UScalar.val h
    rw [BitVec.toNat_setWidth] at hv
    have hb : b.bv.toNat < 2 ^ 32 := Nat.lt_trans b.bv.isLt (by decide)
    rw [Nat.mod_eq_of_lt hb] at hv
    exact hv
  · rintro rfl
    rfl

private theorem usize_xor_zero_iff (a b : Usize) : (a ^^^ b) = 0#usize ↔ a = b := by
  constructor
  · intro h
    apply uscalar_eq_of_bv
    exact BitVec.xor_eq_zero_iff.mp (congrArg UScalar.bv h)
  · rintro rfl
    apply uscalar_eq_of_bv
    exact BitVec.xor_self

private theorem usize_or_zero_iff (a b : Usize) : (a ||| b) = 0#usize ↔ a = 0#usize ∧ b = 0#usize := by
  constructor
  · intro h
    have ⟨h1, h2⟩ := BitVec.or_eq_zero_iff.mp (congrArg UScalar.bv h)
    exact ⟨uscalar_eq_of_bv h1, uscalar_eq_of_bv h2⟩
  · rintro ⟨rfl, rfl⟩
    apply uscalar_eq_of_bv
    rfl

private theorem from_usize_u8_zero_iff (b : U8) :
    core.convert.num.FromUsizeU8.from b = 0#usize ↔ b = 0#u8 := by
  constructor
  · intro h
    apply UScalar.eq_of_val_eq
    have hv : (BitVec.setWidth System.Platform.numBits b.bv).toNat = 0 := congrArg UScalar.val h
    rw [BitVec.toNat_setWidth] at hv
    have hb : b.bv.toNat < 2 ^ System.Platform.numBits := by
      have h1 : b.bv.toNat < 2 ^ 8 := b.bv.isLt
      rcases System.Platform.numBits_eq with hw | hw <;> rw [hw] <;> omega
    rw [Nat.mod_eq_of_lt hb] at hv
    exact hv
  · rintro rfl
    apply uscalar_eq_of_bv
    apply BitVec.eq_of_toNat_eq
    simp only [core.convert.num.FromUsizeU8.from, BitVec.toNat_setWidth]
    rfl

private theorem byte_or_eq (s : Slice U8) (i : Usize) (d : U8) :
    uri.byte_or s i d = ok ((s.val[i.val]?).getD d) := by
  unfold uri.byte_or
  simp only [get_eq]
  cases s.val[i.val]? <;> simp [bind_ok]

theorem ct_eq_bytes_loop_unfold (left right : Slice U8) (diff : U8) (i : Usize) :
    attributes.text.ct_eq_bytes_loop left right diff i =
      (do let r ← attributes.text.ct_eq_bytes_loop.body left right diff i
          match r with
          | ControlFlow.cont (d, j) => attributes.text.ct_eq_bytes_loop left right d j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.ct_eq_bytes_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨d, j⟩ | x <;> rfl

theorem ct_eq_bytes_loop_spec (left right : Slice U8) :
    ∀ (k : Nat) (diff : U8) (i : Usize), right.val.length - i.val = k → i.val ≤ right.val.length →
      ∃ r, attributes.text.ct_eq_bytes_loop left right diff i = ok r ∧
        (left.val.length = right.val.length →
          (r = 0#u8 ↔ diff = 0#u8 ∧ left.val.drop i.val = right.val.drop i.val)) := by
  intro k
  induction k with
  | zero =>
    intro diff i hk hle
    rw [ct_eq_bytes_loop_unfold]; unfold attributes.text.ct_eq_bytes_loop.body
    have h : ¬ i < Slice.len right := by scalar_tac
    refine ⟨diff, by simp [h], fun hlen => ?_⟩
    have hd1 : left.val.drop i.val = [] := List.drop_eq_nil_of_le (by omega)
    have hd2 : right.val.drop i.val = [] := List.drop_eq_nil_of_le (by omega)
    simp [hd1, hd2]
  | succ k ih =>
    intro diff i hk hle
    rw [ct_eq_bytes_loop_unfold]; unfold attributes.text.ct_eq_bytes_loop.body
    have h : i < Slice.len right := by scalar_tac
    have hlt2 : i.val < right.val.length := by omega
    have hmax : right.val.length ≤ Usize.max := slice_len_le_max right
    have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    let a := (left.val[i.val]?).getD 0#u8
    let b := (right.val[i.val]?).getD 0#u8
    let diff1 := diff ||| (a ^^^ b)
    obtain ⟨r, hr, hp⟩ := ih diff1 (core.num.Usize.wrapping_add i 1#usize) (by omega) (by omega)
    refine ⟨r, by simp [h, byte_or_eq, lift, a, b, diff1, hr], fun hlen => ?_⟩
    have hlt1 : i.val < left.val.length := by omega
    have ha : a = left.val[i.val]'hlt1 := by simp [a, List.getElem?_eq_getElem hlt1]
    have hb : b = right.val[i.val]'hlt2 := by simp [b, List.getElem?_eq_getElem hlt2]
    rw [hp hlen, hj, List.drop_eq_getElem_cons hlt1, List.drop_eq_getElem_cons hlt2, List.cons.injEq]
    simp only [diff1, ha, hb, u8_or_zero_iff, u8_xor_zero_iff]
    tauto

/-- `ct_eq_bytes` scans every byte of `right` without short-circuiting on length mismatch or
first difference, and agrees with slice equality. -/
theorem ct_eq_bytes_spec (left right : Slice U8) :
    ∃ r, attributes.text.ct_eq_bytes left right = ok r ∧ (r = true ↔ left = right) := by
  unfold attributes.text.ct_eq_bytes
  obtain ⟨bd, hbd, hp⟩ := ct_eq_bytes_loop_spec left right _ 0#u8 0#usize rfl (by simp)
  simp only [lift, bind_ok, hbd]
  refine ⟨_, rfl, ?_⟩
  rw [decide_eq_true_iff, usize_or_zero_iff, usize_xor_zero_iff, from_usize_u8_zero_iff]
  constructor
  · rintro ⟨hlen, hzero⟩
    have hve : left.val.length = right.val.length := by
      have := congrArg UScalar.val hlen; simpa [Slice.len_val] using this
    have hdrop := ((hp hve).mp hzero).2
    simp only [show (0#usize).val = 0 from rfl, List.drop_zero] at hdrop
    exact Slice.ext _ _ hdrop
  · rintro rfl
    refine ⟨rfl, (hp rfl).mpr ⟨rfl, rfl⟩⟩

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

/-- `TokenBuf::clear` zeroes every byte and resets length to zero (`EMPTY`). -/
theorem token_clear_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    attributes.text.TokenBuf.impl.clear t = ok (attributes.text.TokenBuf.impl.EMPTY N) := by
  unfold attributes.text.TokenBuf.impl.clear
  simp [bounded_clear_spec, attributes.text.TokenBuf.impl.EMPTY]

/-- `expose_secret` lends the stored token bytes. For a copy made by `from_bytes` that is the original. -/
theorem token_expose_secret_eq {N : Usize} (t : attributes.text.TokenBuf N) :
    attributes.text.TokenBuf.impl.expose_secret t = ok (tokenBytes t) := bounded_as_bytes_eq t.text

theorem token_expose_secret_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.expose_secret t = ok r ∧ r = tokenBytes t ∧
      ∀ text, attributes.text.TokenBuf.impl.from_bytes N text = ok (.Ok t) → r = text := by
  refine ⟨tokenBytes t, token_expose_secret_eq t, rfl, ?_⟩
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

theorem token_ct_eq_loop_unfold {N : Usize} (a b : Array U8 N) (diff : U32) (bdiff : U8) (i : Usize) :
    attributes.text.TokenBuf.impl.ct_eq_loop a b diff bdiff i =
      (do let r ← attributes.text.TokenBuf.impl.ct_eq_loop.body a b diff bdiff i
          match r with
          | ControlFlow.cont (d, j) => attributes.text.TokenBuf.impl.ct_eq_loop a b diff d j
          | ControlFlow.done x => ok x) := by
  rw [attributes.text.TokenBuf.impl.ct_eq_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨d, j⟩ | x <;> rfl

theorem token_ct_eq_loop_spec {N : Usize} (a b : Array U8 N) (diff : U32) :
    ∀ (k : Nat) (bdiff : U8) (i : Usize), N.val - i.val = k → i.val ≤ N.val →
      ∃ r, attributes.text.TokenBuf.impl.ct_eq_loop a b diff bdiff i = ok r ∧
        (r = true ↔ diff = 0#u32 ∧ bdiff = 0#u8 ∧ a.val.drop i.val = b.val.drop i.val) := by
  intro k
  induction k with
  | zero =>
    intro bdiff i hk hle
    rw [token_ct_eq_loop_unfold]; unfold attributes.text.TokenBuf.impl.ct_eq_loop.body
    have h : ¬ i < N := by scalar_tac
    have hd1 : a.val.drop i.val = [] := List.drop_eq_nil_of_le (by simp; omega)
    have hd2 : b.val.drop i.val = [] := List.drop_eq_nil_of_le (by simp; omega)
    refine ⟨decide ((diff ||| core.convert.num.FromU32U8.from bdiff) = 0#u32),
      by simp [h, lift], ?_⟩
    simp [hd1, hd2, from_u32_u8_zero_iff]
  | succ k ih =>
    intro bdiff i hk hle
    rw [token_ct_eq_loop_unfold]; unfold attributes.text.TokenBuf.impl.ct_eq_loop.body
    have h : i < N := by scalar_tac
    have hlt1 : i.val < a.val.length := by simp; omega
    have hlt2 : i.val < b.val.length := by simp; omega
    have hg1 : a.val[i.val]? = some (a.val[i.val]'hlt1) := List.getElem?_eq_getElem hlt1
    have hg2 : b.val[i.val]? = some (b.val[i.val]'hlt2) := List.getElem?_eq_getElem hlt2
    have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    let bdiff1 := bdiff ||| (a.val[i.val]'hlt1 ^^^ b.val[i.val]'hlt2)
    obtain ⟨r, hr, hp⟩ := ih bdiff1 (core.num.Usize.wrapping_add i 1#usize) (by omega) (by omega)
    refine ⟨r, by simp [h, lift, get_eq, hg1, hg2, bdiff1, hr], ?_⟩
    rw [hp, hj, List.drop_eq_getElem_cons hlt1, List.drop_eq_getElem_cons hlt2, List.cons.injEq]
    simp only [bdiff1, u8_or_zero_iff, u8_xor_zero_iff]
    tauto

/-- `TokenBuf::ct_eq` compares length and all `N` storage bytes in constant time. -/
theorem token_ct_eq_spec {N : Usize} (a b : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.ct_eq a b = ok r ∧ (r = true ↔ a = b) := by
  unfold attributes.text.TokenBuf.impl.ct_eq
  obtain ⟨r, hr, hp⟩ := token_ct_eq_loop_spec a.text.bytes b.text.bytes
    (a.text.length ^^^ b.text.length) _ 0#u8 0#usize rfl (by simp)
  refine ⟨r, by simp [lift, hr], ?_⟩
  rw [hp]
  simp only [u32_xor_zero_iff, show (0#usize).val = 0 from rfl, List.drop_zero, true_and]
  constructor
  · rintro ⟨hl, hb⟩
    rcases a with ⟨⟨la, ba⟩⟩; rcases b with ⟨⟨lb, bb⟩⟩
    simp only at hl hb
    subst hl
    have : ba = bb := Std.Array.ext ba bb hb
    subst this; rfl
  · rintro rfl; exact ⟨rfl, rfl⟩

/-- `TokenBuf::ct_eq_bytes` compares the stored token against `expected` via `ct_eq_bytes`. -/
theorem token_ct_eq_bytes_spec {N : Usize} (t : attributes.text.TokenBuf N) (expected : Slice U8) :
    ∃ r, attributes.text.TokenBuf.impl.ct_eq_bytes t expected = ok r ∧
      (r = true ↔ tokenBytes t = expected) := by
  unfold attributes.text.TokenBuf.impl.ct_eq_bytes
  rw [token_expose_secret_eq, bind_ok]
  exact ct_eq_bytes_spec (tokenBytes t) expected

/-- The optional bytes an inline token slot lends. -/
def tokenSlotBytes {N : Usize} (t : attributes.text.TokenSlot N) : Option (Slice U8) :=
  if t.present then some (stored t.text) else none

/-- The all-zero absent `TokenSlot` (`EMPTY`). -/
def emptyTokenSlot (N : Usize) : attributes.text.TokenSlot N :=
  ⟨false, attributes.text.BoundedText.impl.ZERO N⟩

theorem token_slot_empty_eq (N : Usize) :
    attributes.text.TokenSlot.impl.EMPTY N = emptyTokenSlot N := by
  simp [attributes.text.TokenSlot.impl.EMPTY, emptyTokenSlot]

/-- Result of `TokenSlot::put_into` for fitting optional bytes. -/
def putTokenSlot {N : Usize} (dst : attributes.text.TokenSlot N) (bytes : Option (Slice U8))
    (h : ∀ s ∈ bytes, TextFits N s) : attributes.text.TokenSlot N :=
  match bytes with
  | none => if dst.present then emptyTokenSlot N else dst
  | some s => ⟨true, canonBounded s (h s rfl).1⟩

theorem tokenSlotBytes_putTokenSlot {N : Usize} (dst : attributes.text.TokenSlot N)
    (bytes : Option (Slice U8)) (h : ∀ s ∈ bytes, TextFits N s) :
    tokenSlotBytes (putTokenSlot dst bytes h) = bytes := by
  cases bytes with
  | none =>
    cases hp : dst.present with
    | false => simp [putTokenSlot, tokenSlotBytes, hp]
    | true => simp [putTokenSlot, tokenSlotBytes, emptyTokenSlot, hp]
  | some s =>
    simp [putTokenSlot, tokenSlotBytes, stored_canonBounded _ (h s rfl)]

/-- `TokenSlot::<N>::from_bytes` mirrors `TokenBuf::<N>::from_bytes` with `present = true`. -/
theorem token_slot_from_bytes_spec (N : Usize) (text : Slice U8) :
    ∃ r, attributes.text.TokenSlot.impl.from_bytes N text = ok r ∧
      (TextFits N text →
        ∃ t, r = .Ok t ∧ t.present = true ∧ t.text.length.val = text.length ∧
          tokenSlotBytes t = some text) ∧
      (¬ TextFits N text → r = .Err attributes.UAttributesError.TokenTooLong) := by
  unfold attributes.text.TokenSlot.impl.from_bytes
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
      exact ⟨_, rfl, rfl, hl, by simp [tokenSlotBytes, hs]⟩
    · intro hgt
      have := hover hgt
      cases this

/-- `TokenSlot::put_into` updates the slot in place without double-zeroing or clearing an already
absent slot. -/
theorem token_slot_put_into_spec {N : Usize} (dst : attributes.text.TokenSlot N)
    (bytes : Option (Slice U8)) (h : ∀ s ∈ bytes, TextFits N s) :
    attributes.text.TokenSlot.impl.put_into dst bytes = ok (putTokenSlot dst bytes h) := by
  unfold attributes.text.TokenSlot.impl.put_into putTokenSlot
  cases bytes with
  | none =>
    cases hp : dst.present with
    | false => simp
    | true => simp [bounded_clear_spec, emptyTokenSlot]
  | some text =>
    simp [(bounded_copy_from_bytes_spec dst.text text).1 (h text rfl)]

theorem token_slot_as_bytes_eq {N : Usize} (t : attributes.text.TokenSlot N) :
    attributes.text.TokenSlot.impl.as_bytes t = ok (tokenSlotBytes t) := by
  unfold attributes.text.TokenSlot.impl.as_bytes tokenSlotBytes
  cases t.present with
  | false => rfl
  | true => simp [bounded_as_bytes_eq]

theorem token_slot_ct_eq_bytes_spec {N : Usize} (t : attributes.text.TokenSlot N) (expected : Slice U8) :
    ∃ r, attributes.text.TokenSlot.impl.ct_eq_bytes t expected = ok r ∧
      (r = true ↔ tokenSlotBytes t = some expected) := by
  unfold attributes.text.TokenSlot.impl.ct_eq_bytes tokenSlotBytes
  rw [bounded_as_bytes_eq, bind_ok]
  obtain ⟨r, hr, hiff⟩ := ct_eq_bytes_spec (stored t.text) expected
  rw [hr, bind_ok]
  cases hp : t.present with
  | false => exact ⟨false, rfl, by simp⟩
  | true => exact ⟨r, rfl, by simpa using hiff⟩

/-- `as_bytes` lends the stored text. For a copy made by `from_bytes` that is the original. -/
theorem token_as_bytes_spec {N : Usize} (t : attributes.text.TokenBuf N) :
    ∃ r, attributes.text.TokenBuf.impl.as_bytes t = ok r ∧ r = tokenBytes t ∧
      ∀ text, attributes.text.TokenBuf.impl.from_bytes N text = ok (.Ok t) → r = text :=
  token_expose_secret_spec t

theorem token_as_bytes_eq {N : Usize} (t : attributes.text.TokenBuf N) :
    attributes.text.TokenBuf.impl.as_bytes t = ok (tokenBytes t) := token_expose_secret_eq t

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
  obtain ⟨r, hr, hp⟩ := ok_of_spec (bytes_eq_spec (tokenBytes a) (tokenBytes b))
  exact ⟨r, hr, by simp [hp]⟩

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
  obtain ⟨r, hr, hp⟩ := ok_of_spec (bytes_eq_spec (traceBytes a) (traceBytes b))
  exact ⟨r, hr, by simp [hp]⟩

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

theorem token_empty_const_spec (N : Usize) :
    (attributes.text.TokenBuf.impl.EMPTY N).text = attributes.text.BoundedText.impl.ZERO N := by
  simp [attributes.text.TokenBuf.impl.EMPTY]

theorem trace_empty_const_spec (N : Usize) :
    (attributes.trace.TraceParent.impl.EMPTY N).text = attributes.text.BoundedText.impl.ZERO N := by
  simp [attributes.trace.TraceParent.impl.EMPTY]

theorem uattributes_error_refusal_code_spec (e : attributes.UAttributesError) :
    attributes.UAttributesError.impl.refusal_code e = ok (match e with
      | .TokenTooLong | .TraceParentTooLong => status.RefusalCode.impl.RESOURCE_EXHAUSTED
      | _ => status.RefusalCode.impl.INVALID_ARGUMENT) := by
  cases e <;> rfl

theorem uattributes_error_to_status_code_spec (e : attributes.UAttributesError) :
    attributes.UAttributesError.impl.to_status_code e = ok (match e with
      | .TokenTooLong | .TraceParentTooLong => ⟨8#i32⟩
      | _ => ⟨3#i32⟩) := by
  cases e <;>
    simp [attributes.UAttributesError.impl.to_status_code,
      attributes.UAttributesError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code, status.RefusalCode.impl.RESOURCE_EXHAUSTED,
      status.RefusalCode.impl.INVALID_ARGUMENT,
      status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]

theorem token_copy_from_bytes_spec {N : Usize} (self : attributes.text.TokenBuf N)
    (text : Slice U8) :
    ∃ r out, attributes.text.TokenBuf.impl.copy_from_bytes self text = ok (r, out) ∧
      (∀ h : TextFits N text, r = .Ok () ∧ out = ⟨canonBounded text h.1⟩ ∧ tokenBytes out = text) ∧
      (¬ TextFits N text → r = .Err .TokenTooLong ∧ out = self) := by
  unfold attributes.text.TokenBuf.impl.copy_from_bytes
  by_cases h1 : Slice.len text > N
  · have h1' : N.val < text.length := by scalar_tac
    exact ⟨.Err .TokenTooLong, self, by simp [h1], fun h => by omega, fun _ => ⟨rfl, rfl⟩⟩
  · by_cases h2 : Slice.len text > attributes.text.MAX_TEXT_LEN
    · have h2' : 4294967295 < text.length := by have := max_text_len_val; scalar_tac
      exact ⟨.Err .TokenTooLong, self, by simp [h1, h2], fun h => by omega, fun _ => ⟨rfl, rfl⟩⟩
    · have hfit : TextFits N text := by
        have := max_text_len_val
        constructor <;> scalar_tac
      have hcp := (bounded_copy_from_bytes_spec self.text text).1 hfit
      refine ⟨.Ok (), ⟨canonBounded text hfit.1⟩, by simp [h1, h2, hcp], ?_,
        fun hn => absurd hfit hn⟩
      intro _
      exact ⟨rfl, rfl, by simpa [tokenBytes] using stored_canonBounded text hfit⟩

theorem trace_clear_spec {N : Usize} (t : attributes.trace.TraceParent N) :
    attributes.trace.TraceParent.impl.clear t = ok (attributes.trace.TraceParent.impl.EMPTY N) := by
  unfold attributes.trace.TraceParent.impl.clear
  simp [bounded_clear_spec, attributes.trace.TraceParent.impl.EMPTY]

theorem trace_copy_from_bytes_spec {N : Usize} (self : attributes.trace.TraceParent N)
    (text : Slice U8) :
    ∃ r out, attributes.trace.TraceParent.impl.copy_from_bytes self text = ok (r, out) ∧
      (∀ h : TextFits N text, r = .Ok () ∧ out = ⟨canonBounded text h.1⟩ ∧ traceBytes out = text) ∧
      (¬ TextFits N text → r = .Err .TraceParentTooLong ∧ out = self) := by
  unfold attributes.trace.TraceParent.impl.copy_from_bytes
  by_cases h1 : Slice.len text > N
  · have h1' : N.val < text.length := by scalar_tac
    exact ⟨.Err .TraceParentTooLong, self, by simp [h1], fun h => by omega, fun _ => ⟨rfl, rfl⟩⟩
  · by_cases h2 : Slice.len text > attributes.text.MAX_TEXT_LEN
    · have h2' : 4294967295 < text.length := by have := max_text_len_val; scalar_tac
      exact ⟨.Err .TraceParentTooLong, self, by simp [h1, h2], fun h => by omega, fun _ => ⟨rfl, rfl⟩⟩
    · have hfit : TextFits N text := by
        have := max_text_len_val
        constructor <;> scalar_tac
      have hcp := (bounded_copy_from_bytes_spec self.text text).1 hfit
      refine ⟨.Ok (), ⟨canonBounded text hfit.1⟩, by simp [h1, h2, hcp], ?_,
        fun hn => absurd hfit hn⟩
      intro _
      exact ⟨rfl, rfl, by simpa [traceBytes] using stored_canonBounded text hfit⟩

end UpCoreAttributes
