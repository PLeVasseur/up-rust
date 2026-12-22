-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.HexSlice

/-!
# `up_core::hex::decode_into` refines `readPairs` (`Hex.read? 2` per digit pair)

`check_digits` checks every byte before any write, so a refusal leaves the output unchanged.
`decode_pairs` writes the value of each pair in order; its loop invariant ties the written prefix
to `readPairs` of the digits consumed so far.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreStatusHex
set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## Checking every digit -/

theorem check_digits_loop_unfold (i : Usize) (text : Slice U8) :
    hex.check_digits_loop i text =
      (do let r ← hex.check_digits_loop.body text i
          match r with
          | ControlFlow.cont j => hex.check_digits_loop j text
          | ControlFlow.done x => ok x) := by
  rw [hex.check_digits_loop, loop.eq_1]
  congr 1
  funext r
  cases r <;> rfl

theorem check_digits_loop_spec (text : Slice U8) :
    ∀ (t : Nat) (i : Usize), text.length - i.val = t → i.val ≤ text.length →
      (absChars (text.val.take i.val)).all Char.isHexDigit = true →
      hex.check_digits_loop i text ⦃ r => r =
        if (absChars text.val).all Char.isHexDigit then .Ok () else .Err .InvalidDigit ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ht hi hall
  rw [check_digits_loop_unfold]
  unfold hex.check_digits_loop.body
  simp only [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get, bind_ok, Slice.getElem?_Usize_eq]
  by_cases hin : i.val < text.length
  · have hlt : i.val < text.val.length := by simpa [Slice.length] using hin
    rw [List.getElem?_eq_getElem hlt]
    simp only
    have htake : text.val.take (i.val + 1) = text.val.take i.val ++ [text.val[i.val]] :=
      List.take_succ_eq_append_getElem hlt
    step with decode_nibble_spec as ⟨o, ho, he⟩
    cases o with
    | Err e =>
      simp only [okValue_err, errValue_err, Option.map_none] at ho he
      have hnot : (Char.ofNat (text.val[i.val]).val).isHexDigit = false := not_hex_of_none ho
      have : (absChars text.val).all Char.isHexDigit = false := by
        rw [List.all_eq_false]
        exact ⟨_, List.mem_map.mpr ⟨_, List.getElem_mem hlt, rfl⟩, by simp [hnot]⟩
      simp only [hnot, Bool.false_eq_true, ↓reduceIte, Option.some.injEq] at he
      simp [this, he]
    | Ok v =>
      simp only [okValue_ok, Option.map_some] at ho
      obtain ⟨hhex, _⟩ := hex_of_some ho
      simp only [lift, bind_ok]
      have hjv : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
        rw [core.num.Usize.wrapping_add_val_eq]
        apply Nat.mod_eq_of_lt
        have := text.property; simp [Usize.size] at *; scalar_tac
      exact ih (text.length - (core.num.Usize.wrapping_add i 1#usize).val) (by omega) _ rfl
        (by omega)
        (by rw [hjv, htake]
            simp only [absChars, List.map_append, List.all_append, List.map_cons, List.map_nil,
              List.all_cons, List.all_nil, hhex, Bool.and_true, Bool.true_and]
            simpa only [absChars] using hall)
  · have hge : text.val.length ≤ i.val := by simp [Slice.length] at hin; omega
    rw [List.getElem?_eq_none hge]
    simp only [WP.spec_ok]
    have hi' : i.val = text.val.length := by simp [Slice.length] at hi; omega
    rw [hi', List.take_length] at hall
    simp [hall]

@[step]
theorem check_digits_spec (text : Slice U8) :
    hex.check_digits text ⦃ r => r =
      if (absChars text.val).all Char.isHexDigit then .Ok () else .Err .InvalidDigit ⦄ := by
  unfold hex.check_digits
  exact check_digits_loop_spec text _ 0#usize rfl (by simp) (by simp [absChars])

/-! ## One checked pair -/

theorem pair_at_spec (text : Slice U8) (p : Usize) (hp : 2 * p.val + 1 < text.length)
    (hall : (absChars text.val).all Char.isHexDigit = true) :
    hex.pair_at text p ⦃ r =>
      Hex.read? 2 [Char.ofNat (text.val[2 * p.val]'(by simp [Slice.length] at hp; omega)).val,
        Char.ofNat (text.val[2 * p.val + 1]'(by simpa [Slice.length] using hp)).val] =
        some r.val ⦄ := by
  have hl : 2 * p.val + 1 < text.val.length := by simpa [Slice.length] using hp
  have hmax := slice_len_le_max text
  have hoff : (core.num.Usize.wrapping_add p p).val = 2 * p.val := by
    rw [usize_wadd p p (by omega)]; ring
  have hoff1 : (core.num.Usize.wrapping_add (core.num.Usize.wrapping_add p p) 1#usize).val =
      2 * p.val + 1 := by
    rw [usize_wadd _ _ (by rw [hoff, show (1#usize).val = 1 from rfl]; omega), hoff]
    rfl
  have hhex : ∀ k (hk : k < text.val.length), (Char.ofNat (text.val[k]).val).isHexDigit = true := by
    intro k hk
    have := List.all_eq_true.mp hall _ (List.mem_map.mpr ⟨_, List.getElem_mem hk, rfl⟩)
    exact this
  unfold hex.pair_at
  simp only [lift, bind_ok, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get, Slice.getElem?_Usize_eq, hoff, hoff1,
    List.getElem?_eq_getElem (show 2 * p.val < text.val.length by omega),
    List.getElem?_eq_getElem hl]
  have hx := hhex (2 * p.val) (by omega)
  have hy := hhex (2 * p.val + 1) hl
  step with decode_nibble_spec as ⟨r0, h0, e0⟩
  step with decode_nibble_spec as ⟨r1, h1, e1⟩
  simp only [hx, hy, ↓reduceIte] at h0 h1 e0 e1
  cases r0 with
  | Err e => simp at h0
  | Ok v0 =>
    cases r1 with
    | Err e => simp at h1
    | Ok v1 =>
      simp only [okValue_ok, Option.map_some, Option.some.injEq] at h0 h1
      have hv0 : v0.val < 16 := by rw [h0]; exact value_lt_of_byte _ hx
      have hv1 : v1.val < 16 := by rw [h1]; exact value_lt_of_byte _ hy
      simp only
      step as ⟨s, hs, _⟩
      simp only [WP.spec_ok, read?_pair, hx, hy, and_self, ↓reduceIte, Option.some.injEq]
      rw [UScalar.val_or, hs, ← h0, ← h1]
      have : (v0.val <<< 4) % U8.size = v0.val <<< 4 := by
        rw [u8_size, Nat.shiftLeft_eq]; apply Nat.mod_eq_of_lt; omega
      rw [this, or_shift4 _ _ hv1]

/-! ## Writing the pairs -/

theorem decode_pairs_loop_unfold (text out : Slice U8) (count p : Usize) :
    hex.decode_pairs_loop text out count p =
      (do let r ← hex.decode_pairs_loop.body text count out p
          match r with
          | ControlFlow.cont (o, q) => hex.decode_pairs_loop text o count q
          | ControlFlow.done x => ok x) := by
  rw [hex.decode_pairs_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with ⟨o, q⟩ | x <;> rfl

theorem take_two_more {α} (l : List α) (k : Nat) (h : k + 1 < l.length) :
    l.take (k + 1 + 1) = l.take k ++ [l[k]'(by omega), l[k + 1]] := by
  have h0 : k < l.length := by omega
  rw [List.take_succ_eq_append_getElem h, List.take_succ_eq_append_getElem h0]
  simp only [List.append_assoc, List.cons_append, List.nil_append]

theorem decode_pairs_loop_spec (text out0 : Slice U8) (count : Usize)
    (hc : 2 * count.val ≤ text.length) (hcap : count.val ≤ out0.length)
    (hall : (absChars text.val).all Char.isHexDigit = true) :
    ∀ (t : Nat) (p : Usize) (o : Slice U8) (pre : List U8), count.val - p.val = t →
      p.val ≤ count.val → pre.length = p.val → o.val = pre ++ out0.val.drop p.val →
      readPairs (absChars (text.val.take (2 * p.val))) = some (pre.map (·.val)) →
      hex.decode_pairs_loop text o count p ⦃ r => ∃ fin : List U8, fin.length = count.val ∧
        r.val = fin ++ out0.val.drop count.val ∧
        readPairs (absChars (text.val.take (2 * count.val))) = some (fin.map (·.val)) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro p o pre ht hp hlen ho hpre
  have hmax := slice_len_le_max out0
  have htl : text.length = text.val.length := rfl
  have hol : out0.length = out0.val.length := rfl
  rw [decode_pairs_loop_unfold]
  unfold hex.decode_pairs_loop.body
  split
  · rename_i hlt
    have hlt' : p.val < count.val := by scalar_tac
    have hp1 : 2 * p.val + 1 < text.length := by omega
    step with pair_at_spec text p hp1 hall as ⟨b, hb⟩
    have hb1 : p.val < o.val.length := by
      rw [ho, List.length_append, List.length_drop]; omega
    simp only [core.slice.Slice.get_mut, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, bind_ok, uncurry_apply_pair,
      List.getElem?_eq_getElem hb1, lift]
    have hj : (core.num.Usize.wrapping_add p 1#usize).val = p.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]
      rfl
    obtain ⟨z, hd⟩ : ∃ z, out0.val.drop p.val = z :: out0.val.drop (p.val + 1) := by
      have h0 : p.val < out0.val.length := by omega
      exact ⟨out0.val[p.val], List.drop_eq_getElem_cons h0⟩
    apply ih (count.val - (core.num.Usize.wrapping_add p 1#usize).val) (by omega) _ _
      (pre ++ [b]) rfl (by omega) (by simp [hlen, hj])
    · rw [slice_set_some, ho, hd, ← hlen, set_mid, hj, hlen]
      simp
    · rw [hj, show 2 * (p.val + 1) = 2 * p.val + 1 + 1 by ring,
        take_two_more _ _ (by rw [← htl]; exact hp1)]
      simp only [absChars, List.map_append, List.map_cons, List.map_nil] at hpre ⊢
      rw [readPairs_append _ _ _ (by simp; omega), hpre]
      simp only [Option.bind_some, List.map_append, List.map_cons, List.map_nil]
      rw [hb]
      rfl
  · rename_i hge
    have hge' : count.val ≤ p.val := by scalar_tac
    have hpc : p.val = count.val := by omega
    simp only [bind_ok, WP.spec_ok]
    exact ⟨pre, by omega, by rw [ho, hpc], by rw [← hpc]; exact hpre⟩

/-! ## `decode_into` -/

theorem decode_into_spec (text out : Slice U8) :
    hex.decode_into text out ⦃ r =>
      errValue r.1 = decodeError (absChars text.val) out.length ∧
      (decodeError (absChars text.val) out.length ≠ none → r.2 = out) ∧
      (decodeError (absChars text.val) out.length = none →
        (okValue r.1).map (·.val) = some (text.length / 2) ∧
        readPairs (absChars text.val) = some ((r.2.val.take (text.length / 2)).map (·.val)) ∧
        r.2.val.drop (text.length / 2) = out.val.drop (text.length / 2)) ⦄ := by
  have hlenc : (absChars text.val).length = text.length := by simp [absChars, Slice.length]
  unfold hex.decode_into
  simp only [lift, bind_ok]
  have hand : (Slice.len text &&& 1#usize).val = text.length % 2 := by
    rw [UScalar.val_and, Slice.len_val, show (1#usize).val = 1 from rfl, Nat.and_one_is_mod]
  split
  · rename_i hodd
    have hodd0 : ¬ text.length % 2 = 0 := by simpa using hodd
    have hodd' : text.length % 2 = 1 := by omega
    simp [decodeError, hlenc, hodd']
  · rename_i heven
    have heven' : text.length % 2 = 0 := by simpa using heven
    step as ⟨count, hcount⟩
    rw [Slice.len_val] at hcount
    split
    · rename_i hbig
      have hbig' : out.length < text.length / 2 := by scalar_tac
      simp [decodeError, hlenc, heven', hbig']
    · rename_i hfits
      have hfits' : text.length / 2 ≤ out.length := by scalar_tac
      step with check_digits_spec as ⟨c, hc⟩
      by_cases hall : (absChars text.val).all Char.isHexDigit = true
      · simp only [hall, ↓reduceIte] at hc
        subst hc
        have hcnt : 2 * count.val = text.length := by omega
        obtain ⟨o, hO, fin, hfinlen, hfin, hread⟩ := ok_of_spec (decode_pairs_loop_spec text out count
          (by omega) (by omega) hall _ 0#usize out [] rfl (by simp) rfl (by simp)
          (by simp [absChars, readPairs]))
        rw [show hex.decode_pairs text out count = hex.decode_pairs_loop text out count 0#usize
          from rfl, hO]
        simp only [bind_ok, WP.spec_ok, errValue_ok, okValue_ok, Option.map_some]
        have hdec : decodeError (absChars text.val) out.length = none := by
          simp only [decodeError, hlenc, heven', hall]
          simp; omega
        refine ⟨hdec.symm, fun h => absurd hdec h, fun _ => ⟨?_, ?_, ?_⟩⟩
        · rw [hcount]
        · rw [hfin, ← hcount, List.take_append_of_le_length (by omega),
            List.take_of_length_le (by omega)]
          rw [hcnt, show text.length = text.val.length from rfl, List.take_length] at hread
          exact hread
        · rw [hfin, ← hcount, List.drop_append_of_le_length (by omega),
            List.drop_of_length_le (by omega)]
          simp [hfinlen]
      · have hall' : (absChars text.val).all Char.isHexDigit = false := by simpa using hall
        simp only [hall', Bool.false_eq_true, ↓reduceIte] at hc
        subst hc
        simp only [WP.spec_ok, errValue_err]
        have hdec : decodeError (absChars text.val) out.length = some .InvalidDigit := by
          simp only [decodeError, hlenc, heven', hall']
          simp; omega
        simp [hdec]

end UpCoreStatusHex
