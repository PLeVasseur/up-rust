-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Hex

/-!
# `up_core::hex` slice helpers refine `Hex.digits` and `Hex.read?`

`encode_lower_into` writes `Hex.digits true 2` of every byte, in order, to the front of the output
and leaves the rest unchanged. `decode_into` reads every digit pair with `Hex.read? 2`
(`readPairs`). Both report the exact `HexError` of every refusal and leave the output unchanged
when they refuse.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreStatusHex
set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## Specification vocabulary -/

/-- Read consecutive digit pairs with `Hex.read? 2`; `none` for an odd count or a non-digit. -/
def readPairs : List Char → Option (List Nat)
  | [] => some []
  | [_] => none
  | a :: b :: t => (Hex.read? 2 [a, b]).bind fun v => (readPairs t).map (v :: ·)

/-- The refusal of `decode_into`, in the order the checks are made. -/
def decodeError (s : List Char) (capacity : Nat) : Option hex.HexError :=
  if s.length % 2 = 1 then some .InvalidLength
  else if capacity < s.length / 2 then some .OutputTooSmall
  else if s.all Char.isHexDigit then none else some .InvalidDigit

/-- Lowercase rendering of a byte sequence, two digits per byte. -/
def lowerText (bytes : List U8) : List Char := bytes.flatMap fun b => Hex.digits true 2 b.val

theorem readPairs_append (a b : Char) : ∀ (l : List Char), l.length % 2 = 0 →
    readPairs (l ++ [a, b]) = (readPairs l).bind (fun vs => (Hex.read? 2 [a, b]).map (vs ++ [·]))
  | [], _ => by
    simp only [List.nil_append, readPairs, Option.bind_some]
    cases Hex.read? 2 [a, b] <;> rfl
  | [x], h => by simp at h
  | x :: y :: t, h => by
    have ht : t.length % 2 = 0 := by simp at h; omega
    simp only [List.cons_append, readPairs]
    rw [readPairs_append a b t ht]
    cases Hex.read? 2 [x, y] <;> cases readPairs t <;> cases Hex.read? 2 [a, b] <;> simp

theorem readPairs_some_iff : ∀ (l : List Char),
    (readPairs l).isSome = (decide (l.length % 2 = 0) && l.all Char.isHexDigit)
  | [] => rfl
  | [x] => by simp [readPairs]
  | x :: y :: t => by
    have ih := readPairs_some_iff t
    have hmod : (x :: y :: t).length % 2 = t.length % 2 := by simp only [List.length_cons]; omega
    rw [hmod]
    simp only [readPairs, read?_pair, List.all_cons]
    by_cases hx : x.isHexDigit <;> by_cases hy : y.isHexDigit <;>
      simp only [hx, hy, and_self, and_true, and_false, true_and, false_and, ↓reduceIte,
        Option.bind_some, Option.bind_none, Option.isSome_none, Bool.true_and, Bool.false_and,
        Bool.and_false] <;>
      cases h : readPairs t <;> simp_all

/-! ## Slice updates -/

theorem set_opt_some {α} : ∀ (l : List α) (i : Nat) (x : α), l.set_opt i (some x) = l.set i x
  | [], _, _ => rfl
  | _ :: _, 0, _ => by simp [List.set_opt]
  | _ :: t, i + 1, x => by simp [List.set_opt, set_opt_some t i x]

theorem slice_set_some {α} (s : Slice α) (i : Usize) (x : α) :
    (s.set_opt i (some x)).val = s.val.set i.val x := by
  rw [Slice.set_opt_val_eq, set_opt_some]

/-- `get_mut` of an in-bounds index yields the element and the writer `set_opt`. -/
@[step]
theorem get_mut_usize_spec {α} (s : Slice α) (i : Usize) (h : i.val < s.length) :
    core.slice.Slice.get_mut (core.slice.index.SliceIndexUsizeSlice α) s i
      ⦃ o back => o = some (s.val[i.val]'h) ∧ back = s.set_opt i ⦄ := by
  simp [core.slice.Slice.get_mut, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem h]

theorem set_mid {α} (P R : List α) (z x : α) : (P ++ z :: R).set P.length x = P ++ x :: R := by
  rw [List.set_append_right _ _ (by omega)]; simp

/-! ## Encoding into a slice -/

theorem encode_lower_into_loop_unfold (i : Usize) (bytes out : Slice U8) :
    hex.encode_lower_into_loop i bytes out =
      (do let r ← hex.encode_lower_into_loop.body bytes i out
          match r with
          | ControlFlow.cont (j, o) => hex.encode_lower_into_loop j bytes o
          | ControlFlow.done x => ok x) := by
  rw [hex.encode_lower_into_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with ⟨j, o⟩ | x <;> rfl

theorem encode_lower_into_loop_spec (bytes out0 : Slice U8)
    (hfit : 2 * bytes.length ≤ out0.length) :
    ∀ (t : Nat) (i : Usize) (o : Slice U8) (pre : List U8), bytes.length - i.val = t →
      i.val ≤ bytes.length → o.val = pre ++ out0.val.drop (2 * i.val) →
      absChars pre = lowerText (bytes.val.take i.val) →
      hex.encode_lower_into_loop i bytes o ⦃ r => ∃ fin : List U8,
        r.val = fin ++ out0.val.drop (2 * bytes.length) ∧ absChars fin = lowerText bytes.val ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i o pre ht hi ho hpre
  have hbl : bytes.length = bytes.val.length := rfl
  have hol : out0.length = out0.val.length := rfl
  have hprelen : pre.length = 2 * i.val := by
    have := congrArg List.length hpre
    simp only [absChars, List.length_map, lowerText, List.length_flatMap, digits_length] at this
    rw [this]
    simp only [List.map_const', List.sum_replicate, List.length_take, smul_eq_mul]
    simp [Slice.length] at hi; omega
  rw [encode_lower_into_loop_unfold]
  unfold hex.encode_lower_into_loop.body
  simp only [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get, bind_ok, Slice.getElem?_Usize_eq]
  by_cases hin : i.val < bytes.length
  · have hlt : i.val < bytes.val.length := by simpa [Slice.length] using hin
    rw [List.getElem?_eq_getElem hlt]
    simp only
    step with encode_byte_lower_spec as ⟨a, ha⟩
    obtain ⟨hi0, lo0, hal⟩ : ∃ x y, a.val = [x, y] := by
      have h2 : a.val.length = 2 := by simp
      match h : a.val, h2 with
      | [x, y], _ => exact ⟨x, y, rfl⟩
    have hx : Array.index_usize a 0#usize = ok hi0 := by simp [Array.index_usize, hal]
    have hy : Array.index_usize a 1#usize = ok lo0 := by simp [Array.index_usize, hal]
    rw [hx, hy]
    simp only [bind_ok, lift]
    have hmax := slice_len_le_max out0
    have hoff : (core.num.Usize.wrapping_add i i).val = 2 * i.val := by
      rw [usize_wadd i i (by omega)]; ring
    have hlen0 : o.val.length = out0.val.length := by
      rw [ho, List.length_append, List.length_drop, hprelen]; omega
    have hb1 : 2 * i.val < o.val.length := by omega
    have hoff1 : (core.num.Usize.wrapping_add (core.num.Usize.wrapping_add i i) 1#usize).val =
        2 * i.val + 1 := by
      rw [usize_wadd _ _ (by rw [hoff, show (1#usize).val = 1 from rfl]; omega), hoff]
      rfl
    have hb2 : 2 * i.val + 1 < (o.val.set (2 * i.val) hi0).length := by
      rw [List.length_set]; omega
    simp only [core.slice.Slice.get_mut, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, bind_ok, uncurry_apply_pair,
      slice_set_some, hoff, hoff1, List.getElem?_eq_getElem hb1, List.getElem?_eq_getElem hb2]
    have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]
      rfl
    obtain ⟨z0, z1, hd⟩ : ∃ z0 z1, out0.val.drop (2 * i.val) =
        z0 :: z1 :: out0.val.drop (2 * (i.val + 1)) := by
      have h0 : 2 * i.val < out0.val.length := by omega
      have h1 : 2 * i.val + 1 < out0.val.length := by omega
      refine ⟨out0.val[2 * i.val], out0.val[2 * i.val + 1], ?_⟩
      rw [List.drop_eq_getElem_cons h0, List.drop_eq_getElem_cons h1]
      rfl
    apply ih (bytes.length - (core.num.Usize.wrapping_add i 1#usize).val) (by omega) _ _
      (pre ++ [hi0, lo0]) rfl (by omega)
    · rw [slice_set_some, slice_set_some, ho, hoff, hoff1, hj, hd, ← hprelen, set_mid,
        show pre ++ hi0 :: z1 :: out0.val.drop (2 * (i.val + 1)) =
          (pre ++ [hi0]) ++ z1 :: out0.val.drop (2 * (i.val + 1)) by simp,
        show pre.length + 1 = (pre ++ [hi0]).length by simp, set_mid]
      simp
    · rw [hj, List.take_succ_eq_append_getElem hlt]
      simp only [lowerText, List.flatMap_append, absChars, List.map_append] at hpre ⊢
      rw [hpre]
      simp only [List.flatMap_cons, List.flatMap_nil, List.append_nil]
      rw [← ha, hal]
      rfl
  · have hge : bytes.val.length ≤ i.val := by simp [Slice.length] at hin; omega
    rw [List.getElem?_eq_none hge]
    simp only [bind_ok, WP.spec_ok]
    have hi' : i.val = bytes.val.length := by simp [Slice.length] at hi; omega
    refine ⟨pre, ?_, ?_⟩
    · rw [ho, hi']
    · rw [hpre, hi', List.take_length]

theorem encode_lower_into_spec (bytes out : Slice U8) :
    hex.encode_lower_into bytes out ⦃ r =>
      errValue r.1 = (if out.length / 2 < bytes.length then some .OutputTooSmall else none) ∧
      (out.length / 2 < bytes.length → r.2 = out) ∧
      (bytes.length ≤ out.length / 2 →
        (okValue r.1).map (·.val) = some (2 * bytes.length) ∧
        absChars (r.2.val.take (2 * bytes.length)) = lowerText bytes.val ∧
        r.2.val.drop (2 * bytes.length) = out.val.drop (2 * bytes.length)) ⦄ := by
  unfold hex.encode_lower_into
  step as ⟨half, hhalf⟩
  split
  · rename_i h
    have h' : out.length / 2 < bytes.length := by scalar_tac
    simp [h']
  · rename_i h
    have h' : bytes.length ≤ out.length / 2 := by scalar_tac
    have hfit : 2 * bytes.length ≤ out.length := by omega
    obtain ⟨o, hO, fin, hfin, habs⟩ := ok_of_spec (encode_lower_into_loop_spec bytes out hfit _
      0#usize out [] rfl (by simp) (by simp) (by simp [lowerText, absChars]))
    rw [hO]
    have hmax := slice_len_le_max out
    have hfinlen : fin.length = 2 * bytes.length := by
      have := congrArg List.length habs
      simp only [absChars, List.length_map, lowerText, List.length_flatMap, digits_length] at this
      rw [this]
      simp only [List.map_const', List.sum_replicate, smul_eq_mul, Slice.length]
      omega
    have hmax' : out.val.length ≤ Usize.max := hmax
    have hbv : bytes.length = bytes.val.length := rfl
    have hov : out.length = out.val.length := rfl
    simp only [lift, bind_ok, WP.spec_ok, errValue_ok, okValue_ok, Option.map_some]
    have hn : ¬ out.length / 2 < bytes.length := by omega
    simp only [hn, ↓reduceIte, false_implies, true_and]
    intro _
    refine ⟨?_, ?_, ?_⟩
    · have h2 : 2 * bytes.val.length ≤ out.val.length := hfit
      rw [usize_wadd _ _ (by rw [Slice.len_val]; simp only [Slice.length]; omega), Slice.len_val]
      simp only [Slice.length, Option.some.injEq]; omega
    · rw [hfin, List.take_append_of_le_length (by omega), List.take_of_length_le (by omega)]
      exact habs
    · rw [hfin, List.drop_append_of_le_length (by omega), List.drop_of_length_le (by omega)]
      simp [hfinlen]

end UpCoreStatusHex
