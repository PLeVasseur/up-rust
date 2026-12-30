-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Invariant

/-!
# `up_core::loan` and disjoint `Loopback` transform

Exact specifications for every extracted scoped loan helper, checked slot cursor,
live-custody failure carrier, and disjoint zero-copy transform (`apply_rx_lt_tx`,
`apply_tx_lt_rx`, `Loopback::transform_into`).
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

/-! ## Tail zeroing (`loan::zero_tail` and `loopback::zero_slice_tail`) -/

/-- `loan::wipe_slice` zeroes every byte in place across its optimization barriers. -/
theorem wipe_slice_spec (bytes : Slice U8) :
    loan.wipe_slice bytes = ok (Slice.from (List.replicate bytes.val.length 0#u8) (by simp)) := by
  unfold loan.wipe_slice
  simp only [slice_fill_u8_eq, core.hint.black_box, core.sync.atomic.compiler_fence,
    uncurry_apply_pair, bind_ok]

/-- Keep the first `k` bytes of `xs` and zero every remaining byte. -/
def zeroTailList (xs : List U8) (k : Nat) : List U8 :=
  xs.take k ++ List.replicate (xs.length - k) 0#u8

theorem zeroTailList_length (xs : List U8) (k : Nat) :
    (zeroTailList xs k).length = xs.length := by
  unfold zeroTailList
  simp only [List.length_append, List.length_take, List.length_replicate]
  omega

private theorem slice_set_zero_step (slot : Slice U8) (index : Usize)
    (hlt : index.val < slot.val.length) :
    (do
      let (o, get_mut_back) ←
        core.slice.Slice.get_mut (core.slice.index.SliceIndexUsizeSlice U8) slot index
      let slot1 ← match o with | none => ok (get_mut_back none) | some _ => ok (get_mut_back (some 0#u8))
      let index1 ← lift (core.num.Usize.wrapping_add index 1#usize)
      ok (ControlFlow.cont (slot1, index1) : ControlFlow (Slice U8 × Usize) (Slice U8))) =
    ok (ControlFlow.cont (slot.set_opt index (some 0#u8), core.num.Usize.wrapping_add index 1#usize)) := by
  have hget : slot.val[index.val]? = some slot.val[index.val] := List.getElem?_eq_getElem hlt
  simp only [lift, bind_ok, core.slice.Slice.get_mut, core.slice.index.Usize.get_mut,
    Slice.getElem?_Usize_eq]
  change ((match slot.val[index.val]? with
      | none => ok (slot.set_opt index none)
      | some _ => ok (slot.set_opt index (some 0#u8))) >>= fun slot1 =>
    ok (ControlFlow.cont (slot1, core.num.Usize.wrapping_add index 1#usize))) = _
  rw [hget]; exact bind_ok _ _

theorem loan_zero_tail_loop_unfold (slot : Slice U8) (i : Usize) :
    loan.zero_tail_loop slot i =
      (do let r ← loan.zero_tail_loop.body slot i
          match r with
          | ControlFlow.cont (s, j) => loan.zero_tail_loop s j
          | ControlFlow.done x => ok x) := by
  rw [loan.zero_tail_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨s, j⟩ | x <;> rfl

theorem loan_zero_tail_loop_spec (base : List U8) (start : Nat) (_hs : start ≤ base.length) :
    ∀ (k : Nat) (i : Usize) (slot : Slice U8), slot.val.length - i.val = k →
      slot.val.length = base.length → start ≤ i.val → i.val ≤ base.length →
      slot.val.take i.val = base.take start ++ List.replicate (i.val - start) 0#u8 →
      ∃ out, loan.zero_tail_loop slot i = ok out ∧ out.val = zeroTailList base start := by
  intro k
  induction k with
  | zero =>
    intro i slot hk hlen hge hle hinv
    rw [loan_zero_tail_loop_unfold]
    unfold loan.zero_tail_loop.body
    have hi : ¬ i < Slice.len slot := by scalar_tac
    have he : i.val = base.length := by omega
    refine ⟨slot, by simp [hi], ?_⟩
    have htake : slot.val.take i.val = slot.val := List.take_of_length_le (by omega)
    rw [← htake, hinv, he]; rfl
  | succ k ih =>
    intro i slot hk hlen hge hle hinv
    rw [loan_zero_tail_loop_unfold]
    have hi : i < Slice.len slot := by scalar_tac
    have hlt : i.val < slot.val.length := by omega
    have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
    have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [UpCoreStatusHex.usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    let nextSlot := slot.set_opt i (some 0#u8)
    have hnext_val : nextSlot.val = slot.val.set i.val 0#u8 := slice_set_some slot i 0#u8
    have hnext_len : nextSlot.val.length = base.length := by rw [hnext_val, List.length_set, hlen]
    have hnext_inv : nextSlot.val.take (i.val + 1) =
        base.take start ++ List.replicate ((i.val + 1) - start) 0#u8 := by
      rw [hnext_val, List.take_add_one, List.take_set_of_le (Nat.le_refl _), hinv,
        List.getElem?_set_self hlt, Option.toList_some,
        show (i.val + 1) - start = (i.val - start) + 1 by omega,
        List.replicate_succ', List.append_assoc]
    obtain ⟨out, hout, hval⟩ := ih (core.num.Usize.wrapping_add i 1#usize) nextSlot
      (by rw [hnext_len, hj]; omega) hnext_len (by rw [hj]; omega) (by rw [hj]; omega)
      (by rw [hj]; exact hnext_inv)
    refine ⟨out, ?_, hval⟩
    have hstep : loan.zero_tail_loop.body slot i =
        ok (ControlFlow.cont (nextSlot, core.num.Usize.wrapping_add i 1#usize)) := by
      unfold loan.zero_tail_loop.body
      simp only [hi, ↓reduceIte]
      exact slice_set_zero_step slot i hlt
    rw [hstep, bind_ok]
    exact hout

theorem loan_zero_tail_spec (slot : Slice U8) (start : Usize) :
    ∃ out, loan.zero_tail slot start = ok out ∧ out.val = zeroTailList slot.val start.val := by
  by_cases hs : start.val ≤ slot.val.length
  · exact loan_zero_tail_loop_spec slot.val start.val hs _ start slot rfl rfl (le_refl _) hs
      (by simp)
  · rw [loan.zero_tail, loan_zero_tail_loop_unfold]
    unfold loan.zero_tail_loop.body
    have hi : ¬ start < Slice.len slot := by scalar_tac
    refine ⟨slot, by simp [hi], ?_⟩
    unfold zeroTailList
    rw [List.take_of_length_le (by omega), show slot.val.length - start.val = 0 by omega]
    simp

theorem loopback_zero_slice_tail_loop_unfold (bytes : Slice U8) (i : Usize) :
    loopback.zero_slice_tail_loop bytes i =
      (do let r ← loopback.zero_slice_tail_loop.body bytes i
          match r with
          | ControlFlow.cont (s, j) => loopback.zero_slice_tail_loop s j
          | ControlFlow.done x => ok x) := by
  rw [loopback.zero_slice_tail_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨s, j⟩ | x <;> rfl

theorem loopback_zero_slice_tail_loop_spec (base : List U8) (start : Nat) (_hs : start ≤ base.length) :
    ∀ (k : Nat) (i : Usize) (slot : Slice U8), slot.val.length - i.val = k →
      slot.val.length = base.length → start ≤ i.val → i.val ≤ base.length →
      slot.val.take i.val = base.take start ++ List.replicate (i.val - start) 0#u8 →
      ∃ out, loopback.zero_slice_tail_loop slot i = ok out ∧ out.val = zeroTailList base start := by
  intro k
  induction k with
  | zero =>
    intro i slot hk hlen hge hle hinv
    rw [loopback_zero_slice_tail_loop_unfold]
    unfold loopback.zero_slice_tail_loop.body
    have hi : ¬ i < Slice.len slot := by scalar_tac
    have he : i.val = base.length := by omega
    refine ⟨slot, by simp [hi], ?_⟩
    have htake : slot.val.take i.val = slot.val := List.take_of_length_le (by omega)
    rw [← htake, hinv, he]; rfl
  | succ k ih =>
    intro i slot hk hlen hge hle hinv
    rw [loopback_zero_slice_tail_loop_unfold]
    have hi : i < Slice.len slot := by scalar_tac
    have hlt : i.val < slot.val.length := by omega
    have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
    have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [UpCoreStatusHex.usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    let nextSlot := slot.set_opt i (some 0#u8)
    have hnext_val : nextSlot.val = slot.val.set i.val 0#u8 := slice_set_some slot i 0#u8
    have hnext_len : nextSlot.val.length = base.length := by rw [hnext_val, List.length_set, hlen]
    have hnext_inv : nextSlot.val.take (i.val + 1) =
        base.take start ++ List.replicate ((i.val + 1) - start) 0#u8 := by
      rw [hnext_val, List.take_add_one, List.take_set_of_le (Nat.le_refl _), hinv,
        List.getElem?_set_self hlt, Option.toList_some,
        show (i.val + 1) - start = (i.val - start) + 1 by omega,
        List.replicate_succ', List.append_assoc]
    obtain ⟨out, hout, hval⟩ := ih (core.num.Usize.wrapping_add i 1#usize) nextSlot
      (by rw [hnext_len, hj]; omega) hnext_len (by rw [hj]; omega) (by rw [hj]; omega)
      (by rw [hj]; exact hnext_inv)
    refine ⟨out, ?_, hval⟩
    have hstep : loopback.zero_slice_tail_loop.body slot i =
        ok (ControlFlow.cont (nextSlot, core.num.Usize.wrapping_add i 1#usize)) := by
      unfold loopback.zero_slice_tail_loop.body
      simp only [hi, ↓reduceIte]
      exact slice_set_zero_step slot i hlt
    rw [hstep, bind_ok]
    exact hout

theorem loopback_zero_slice_tail_spec (bytes : Slice U8) (start : Usize) :
    ∃ out, loopback.zero_slice_tail bytes start = ok out ∧ out.val = zeroTailList bytes.val start.val := by
  by_cases hs : start.val ≤ bytes.val.length
  · exact loopback_zero_slice_tail_loop_spec bytes.val start.val hs _ start bytes rfl rfl (le_refl _) hs
      (by simp)
  · rw [loopback.zero_slice_tail, loopback_zero_slice_tail_loop_unfold]
    unfold loopback.zero_slice_tail_loop.body
    have hi : ¬ start < Slice.len bytes := by scalar_tac
    refine ⟨bytes, by simp [hi], ?_⟩
    unfold zeroTailList
    rw [List.take_of_length_le (by omega), show bytes.val.length - start.val = 0 by omega]
    simp

/-! ## `SliceWriter` and `SlotCursor` -/

theorem max_loan_len_val : loan.MAX_LOAN_LEN.val = 4294967295 := by simp [loan.MAX_LOAN_LEN]

theorem slice_writer_spec (src slot : Slice U8) :
    ∃ r out, loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write src slot = ok (r, src, out) ∧
      if src.val.length ≤ 4294967295 ∧ src.val.length ≤ slot.val.length then
        ∃ n : U32, r = .Ok n ∧ n.val = src.val.length ∧ out.val = overwrite slot.val src.val 0
      else r = .Err (codeOf .OutOfRange) ∧ out = slot := by
  unfold loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write
  by_cases h1 : Slice.len src > loan.MAX_LOAN_LEN
  · have h1' : ¬ src.val.length ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
    exact ⟨.Err (codeOf .OutOfRange), slot, by simp [h1, from_code_eq], by simp [h1']⟩
  · have h1' : src.val.length ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
    obtain ⟨⟨b, out⟩, hc, hcp⟩ := copy_into_spec slot 0#usize src
    simp only [h1, ↓reduceIte, hc, bind_ok]
    simp only [show (0#usize).val = 0 from rfl, Nat.zero_add] at hcp
    by_cases h2 : src.val.length ≤ slot.val.length
    · rw [ite_eq_left h2] at hcp
      obtain ⟨rfl, hout⟩ := hcp
      have hcast := cast_usize_u32 (Slice.len src) (by simpa [Slice.len_val] using h1')
      refine ⟨.Ok (UScalar.cast .U32 (Slice.len src)), out, by simp [lift], ?_⟩
      simp only [h1', h2, and_self, ↓reduceIte]
      exact ⟨_, rfl, by simpa [Slice.len_val] using hcast, hout⟩
    · rw [ite_eq_right h2] at hcp
      obtain ⟨rfl, rfl⟩ := Prod.mk.inj hcp
      exact ⟨.Err (codeOf .OutOfRange), out, by simp [from_code_eq], by simp [h2]⟩

theorem slot_cursor_new_spec :
    loan.SlotCursor.impl.new = ok ⟨0#usize, false⟩ := rfl

theorem slot_cursor_written_spec (c : loan.SlotCursor) :
    loan.SlotCursor.impl.written c = ok c.written := rfl

theorem slot_cursor_remaining_spec (c : loan.SlotCursor) (slot : Slice U8) :
    ∃ r, loan.SlotCursor.impl.remaining c slot = ok r ∧ r.val = slot.val.length - c.written.val := by
  refine ⟨core.num.Usize.saturating_sub (Slice.len slot) c.written, rfl, ?_⟩
  rw [usize_sat_sub_val, Slice.len_val, Slice.length]

theorem slot_cursor_is_overrun_spec (c : loan.SlotCursor) :
    loan.SlotCursor.impl.is_overrun c = ok c.overrun := rfl

theorem slot_cursor_put_slice_spec (c : loan.SlotCursor) (slot data : Slice U8) :
    ∃ r c' out, loan.SlotCursor.impl.put_slice c slot data = ok (r, c', out) ∧
      if ¬ c.overrun ∧ c.written.val + data.val.length ≤ 4294967295 ∧
          c.written.val + data.val.length ≤ slot.val.length then
        r = .Ok () ∧ c'.written.val = c.written.val + data.val.length ∧
          c'.overrun = false ∧ out.val = overwrite slot.val data.val c.written.val
      else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot := by
  unfold loan.SlotCursor.impl.put_slice
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), c, slot, by simp [ho, from_code_eq], by simp [ho]⟩
  · have hadd := Usize.checked_add_bv_spec c.written (Slice.len data)
    cases hc : Usize.checked_add c.written (Slice.len data) with
    | none =>
      rw [hc] at hadd
      change Usize.max < c.written.val + (Slice.len data).val at hadd
      have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
      have hno : ¬ c.written.val + data.val.length ≤ slot.val.length := by
        simp only [Slice.len_val, Slice.length] at hadd; omega
      exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
        by simp [ho, lift, hc, from_code_eq], by simp [hno]⟩
    | some end_ =>
      rw [hc] at hadd
      obtain ⟨_, hend, _⟩ := hadd
      rw [Slice.len_val] at hend
      by_cases hlim : end_ ≤ loan.MAX_LOAN_LEN
      · have hlim' : c.written.val + data.val.length ≤ 4294967295 := by
          have := max_loan_len_val; scalar_tac
        obtain ⟨⟨b, out⟩, hcp, hspec⟩ := copy_into_spec slot c.written data
        by_cases hfit : c.written.val + data.val.length ≤ slot.val.length
        · rw [ite_eq_left hfit] at hspec
          obtain ⟨rfl, hout⟩ := hspec
          exact ⟨.Ok (), { c with written := end_ }, out,
            by simp only [ho, Bool.false_eq_true, ↓reduceIte, lift, hc, bind_ok, hlim, hcp]; rfl,
            by simp [ho, hlim', hfit, hend, hout]⟩
        · rw [ite_eq_right hfit] at hspec
          obtain ⟨rfl, rfl⟩ := Prod.mk.inj hspec
          exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, out,
            by simp only [ho, Bool.false_eq_true, ↓reduceIte, lift, hc, bind_ok, hlim, hcp];
               simp [from_code_eq],
            by simp [hfit]⟩
      · have hlim' : ¬ c.written.val + data.val.length ≤ 4294967295 := by
          have := max_loan_len_val; scalar_tac
        exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
          by simp only [ho, Bool.false_eq_true, ↓reduceIte, lift, hc, bind_ok, hlim, from_code_eq],
          by simp [hlim']⟩

theorem put_zeros_loop_unfold (slot : Slice U8) (next i : Usize) :
    loan.SlotCursor.impl.put_zeros_loop slot next i =
      (do let r ← loan.SlotCursor.impl.put_zeros_loop.body next slot i
          match r with
          | ControlFlow.cont (s, j) => loan.SlotCursor.impl.put_zeros_loop s next j
          | ControlFlow.done x => ok x) := by
  rw [loan.SlotCursor.impl.put_zeros_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨s, j⟩ | x <;> rfl

theorem put_zeros_loop_spec (dst0 : List U8) (start next : Usize)
    (hstart : start.val ≤ next.val) (hnext : next.val ≤ dst0.length) :
    ∀ (k : Nat) (i : Usize) (slot : Slice U8), next.val - i.val = k →
      slot.val.length = dst0.length → start.val ≤ i.val → i.val ≤ next.val →
      slot.val = overwrite dst0 (List.replicate (i.val - start.val) 0#u8) start.val →
      ∃ out, loan.SlotCursor.impl.put_zeros_loop slot next i = ok out ∧
        out.val = overwrite dst0 (List.replicate (next.val - start.val) 0#u8) start.val := by
  intro k
  induction k with
  | zero =>
    intro i slot hk hlen hge hle hinv
    rw [put_zeros_loop_unfold]
    unfold loan.SlotCursor.impl.put_zeros_loop.body
    have hi : ¬ i < next := by scalar_tac
    have he : i.val = next.val := by omega
    exact ⟨slot, by simp [hi], by rw [hinv, he]⟩
  | succ k ih =>
    intro i slot hk hlen hge hle hinv
    rw [put_zeros_loop_unfold]
    have hi : i < next := by scalar_tac
    have hlt : i.val < slot.val.length := by omega
    have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
    have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [UpCoreStatusHex.usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    let nextSlot := slot.set_opt i (some 0#u8)
    have hnext_val : nextSlot.val = slot.val.set i.val 0#u8 := slice_set_some slot i 0#u8
    have hnext_len : nextSlot.val.length = dst0.length := by rw [hnext_val, List.length_set, hlen]
    have hnext_inv : nextSlot.val =
        overwrite dst0 (List.replicate ((i.val + 1) - start.val) 0#u8) start.val := by
      rw [hnext_val, hinv]
      have hfit : start.val + (next.val - start.val) ≤ dst0.length := by omega
      have hstep := overwrite_step dst0 (List.replicate (next.val - start.val) 0#u8) start.val
        (i.val - start.val) (by simp; omega) (by simp; omega)
      have htake1 : (List.replicate (next.val - start.val) 0#u8).take (i.val - start.val) =
          List.replicate (i.val - start.val) 0#u8 := by
        rw [List.take_replicate, Nat.min_eq_left (by omega)]
      have htake2 : (List.replicate (next.val - start.val) 0#u8).take ((i.val - start.val) + 1) =
          List.replicate ((i.val + 1) - start.val) 0#u8 := by
        rw [List.take_replicate, Nat.min_eq_left (by omega),
          show (i.val + 1) - start.val = (i.val - start.val) + 1 by omega]
      rw [htake1, htake2, List.getElem_replicate, show start.val + (i.val - start.val) = i.val by omega]
        at hstep
      exact hstep
    obtain ⟨out, hout, hval⟩ := ih (core.num.Usize.wrapping_add i 1#usize) nextSlot
      (by rw [hj]; omega) hnext_len (by rw [hj]; omega) (by rw [hj]; omega)
      (by rw [hj]; exact hnext_inv)
    refine ⟨out, ?_, hval⟩
    have hstep : loan.SlotCursor.impl.put_zeros_loop.body next slot i =
        ok (ControlFlow.cont (nextSlot, core.num.Usize.wrapping_add i 1#usize)) := by
      unfold loan.SlotCursor.impl.put_zeros_loop.body
      simp only [hi, ↓reduceIte]
      exact slice_set_zero_step slot i hlt
    rw [hstep, bind_ok]
    exact hout

theorem slot_cursor_put_zeros_spec (c : loan.SlotCursor) (slot : Slice U8) (count : Usize) :
    ∃ r c' out, loan.SlotCursor.impl.put_zeros c slot count = ok (r, c', out) ∧
      if ¬ c.overrun ∧ c.written.val + count.val ≤ 4294967295 ∧
          c.written.val + count.val ≤ slot.val.length then
        r = .Ok () ∧ c'.written.val = c.written.val + count.val ∧
          c'.overrun = false ∧ out.val = overwrite slot.val (List.replicate count.val 0#u8) c.written.val
      else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot := by
  unfold loan.SlotCursor.impl.put_zeros
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), c, slot, by simp [ho, from_code_eq], by simp [ho]⟩
  · have hadd := Usize.checked_add_bv_spec c.written count
    cases hc : Usize.checked_add c.written count with
    | none =>
      rw [hc] at hadd
      change Usize.max < c.written.val + count.val at hadd
      have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
      have hno : ¬ c.written.val + count.val ≤ slot.val.length := by omega
      exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
        by simp [ho, lift, from_code_eq], by simp [hno]⟩
    | some end_ =>
      rw [hc] at hadd
      obtain ⟨_, hend, _⟩ := hadd
      by_cases hlim : end_ ≤ loan.MAX_LOAN_LEN
      · have hlim' : c.written.val + count.val ≤ 4294967295 := by
          have := max_loan_len_val; scalar_tac
        by_cases hfit : end_ ≤ Slice.len slot
        · have hfit' : c.written.val + count.val ≤ slot.val.length := by
            have := Slice.len_val slot; scalar_tac
          obtain ⟨out, hout, hval⟩ := put_zeros_loop_spec slot.val c.written end_ (by omega)
            (by omega) _ c.written slot rfl rfl (le_refl _) (by omega)
            (by simp [overwrite])
          refine ⟨.Ok (), { c with written := end_ }, out,
            by simp only [ho, Bool.false_eq_true, ↓reduceIte, lift, bind_ok, hlim, hfit, hout],
            ?_⟩
          simp only [ho, hlim', hfit', and_self, hend, true_and]
          rwa [show end_.val - c.written.val = count.val by omega] at hval
        · have hfit' : ¬ c.written.val + count.val ≤ slot.val.length := by
            have := Slice.len_val slot; scalar_tac
          exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
            by simp only [ho, Bool.false_eq_true, ↓reduceIte, lift, bind_ok, hlim, hfit,
              from_code_eq],
            by simp [hfit']⟩
      · have hlim' : ¬ c.written.val + count.val ≤ 4294967295 := by
          have := max_loan_len_val; scalar_tac
        exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
          by simp only [ho, Bool.false_eq_true, ↓reduceIte, lift, bind_ok, hlim, from_code_eq],
          by simp [hlim']⟩

theorem slot_cursor_put_u8_spec (c : loan.SlotCursor) (slot : Slice U8) (v : U8) :
    loan.SlotCursor.impl.put_u8 c slot v =
      loan.SlotCursor.impl.put_slice c slot (Array.to_slice (Array.make 1#usize [v])) := by
  simp [loan.SlotCursor.impl.put_u8, lift]

theorem slot_cursor_put_u16_spec (c : loan.SlotCursor) (o : platform.Endian) (slot : Slice U8) (v : U16) :
    loan.SlotCursor.impl.put_u16 c o slot v =
      loan.SlotCursor.impl.put_slice c slot (Array.to_slice (match o with
        | .Little => core.num.U16.to_le_bytes v
        | .Big => core.num.U16.to_be_bytes v)) := by
  cases o <;> simp [loan.SlotCursor.impl.put_u16, lift]

theorem slot_cursor_put_u32_spec (c : loan.SlotCursor) (o : platform.Endian) (slot : Slice U8) (v : U32) :
    loan.SlotCursor.impl.put_u32 c o slot v =
      loan.SlotCursor.impl.put_slice c slot (Array.to_slice (match o with
        | .Little => core.num.U32.to_le_bytes v
        | .Big => core.num.U32.to_be_bytes v)) := by
  cases o <;> simp [loan.SlotCursor.impl.put_u32, lift]

theorem slot_cursor_put_u64_spec (c : loan.SlotCursor) (o : platform.Endian) (slot : Slice U8) (v : U64) :
    loan.SlotCursor.impl.put_u64 c o slot v =
      loan.SlotCursor.impl.put_slice c slot (Array.to_slice (match o with
        | .Little => core.num.U64.to_le_bytes v
        | .Big => core.num.U64.to_be_bytes v)) := by
  cases o <;> simp [loan.SlotCursor.impl.put_u64, lift]

theorem slot_cursor_finish_spec (c : loan.SlotCursor) :
    ∃ r, loan.SlotCursor.impl.finish c = ok r ∧
      if ¬ c.overrun ∧ c.written.val ≤ 4294967295 then
        ∃ n : U32, r = .Ok n ∧ n.val = c.written.val
      else r = .Err (codeOf .OutOfRange) := by
  unfold loan.SlotCursor.impl.finish
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), by simp [ho, from_code_eq], by simp [ho]⟩
  · by_cases hl : c.written > loan.MAX_LOAN_LEN
    · have hl' : ¬ c.written.val ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
      exact ⟨.Err (codeOf .OutOfRange), by simp [ho, hl, from_code_eq], by simp [hl']⟩
    · have hl' : c.written.val ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
      refine ⟨.Ok (UScalar.cast .U32 c.written), by simp [ho, hl, lift], ?_⟩
      simp only [ho, hl']
      exact ⟨_, rfl, cast_usize_u32 c.written hl'⟩

/-! ## `WriteFault`, `PublishFailure`, `write_into_slot`, and `publish_with` -/

theorem refusal_status_spec (e : status.UStatusCode) :
    loan.refusal_status e = ok (refusalStatus e) := by
  unfold loan.refusal_status refusalStatus
  by_cases h : e.raw = 0#i32 <;>
    simp [status.UStatusCode.impl.is_ok, from_code_eq, h]

theorem write_fault_status_spec (f : loan.WriteFault) :
    loan.WriteFault.impl.status f = ok (match f with
      | .Slot c => refusalStatus c
      | .Writer c => refusalStatus c
      | .Overclaim _ _ => codeOf .OutOfRange) := by
  cases f <;> simp [loan.WriteFault.impl.status, refusal_status_spec, from_code_eq]

theorem write_fault_status_nonzero (f : loan.WriteFault) :
    ∃ c, loan.WriteFault.impl.status f = ok c ∧ c.raw ≠ 0#i32 := by
  rw [write_fault_status_spec]
  cases f with
  | Slot c => exact ⟨refusalStatus c, rfl, refusal_nonzero c⟩
  | Writer c => exact ⟨refusalStatus c, rfl, refusal_nonzero c⟩
  | Overclaim _ _ => exact ⟨codeOf .OutOfRange, rfl, by decide⟩

theorem publish_failure_status_spec (f : loan.PublishFailure) :
    ∃ r, loan.PublishFailure.impl.status f = ok r ∧
      match f with
      | .Reserve c => r = refusalStatus c
      | .Write wf none => loan.WriteFault.impl.status wf = ok r
      | .Write _ (some d) => r = d.status
      | .Commit d => r = d.status := by
  cases f with
  | Reserve c => exact ⟨refusalStatus c, refusal_status_spec c, rfl⟩
  | Write wf debt =>
    cases debt with
    | none =>
      rw [loan.PublishFailure.impl.status, write_fault_status_spec]
      exact ⟨_, rfl, write_fault_status_spec wf⟩
    | some d => exact ⟨d.status, rfl, rfl⟩
  | Commit d => exact ⟨d.status, rfl, rfl⟩

theorem publish_failure_exposure_spec (f : loan.PublishFailure) :
    loan.PublishFailure.impl.exposure f = ok (match f with
      | .Reserve _ => .NotExposed
      | .Write _ none => .NotExposed
      | .Write _ (some d) => d.exposure
      | .Commit d => d.exposure) := by
  cases f with
  | Reserve _ => rfl
  | Write _ debt => cases debt <;> rfl
  | Commit _ => rfl

theorem publish_failure_into_settled_spec (f : loan.PublishFailure) :
    ∃ r, loan.PublishFailure.impl.into_settled f = ok r ∧
      match f with
      | .Reserve c => r = .Ok (settledNotExposed c)
      | .Write wf none => ∃ c, loan.WriteFault.impl.status wf = ok c ∧ r = .Ok (settledNotExposed c)
      | .Write _ (some d) =>
          (d.reservation = none → r = .Ok ⟨d.status, d.exposure⟩) ∧
          (d.reservation.isSome → r = .Err f)
      | .Commit d =>
          (d.reservation = none → r = .Ok ⟨d.status, d.exposure⟩) ∧
          (d.reservation.isSome → r = .Err f) := by
  unfold loan.PublishFailure.impl.into_settled
  cases f with
  | Reserve c =>
    exact ⟨_, by simp [settled_commit_not_exposed_spec], rfl⟩
  | Write wf debt =>
    cases debt with
    | none =>
      refine ⟨_, by simp [write_fault_status_spec, settled_commit_not_exposed_spec],
        _, write_fault_status_spec wf, rfl⟩
    | some d =>
      simp only [commit_into_settled_spec, bind_ok]
      cases d.reservation <;> simp
  | Commit d =>
    simp only [commit_into_settled_spec, bind_ok]
    cases d.reservation <;> simp

theorem write_into_slot_spec {W : Type} (a : loan.LoanWriter W) (w : W)
    (slot : Slice U8) (cap : U32)
    (hw : ∃ out w' slot', a.write w slot = ok (out, w', slot')) :
    ∃ res w1 slot1, loan.write_into_slot a w slot cap = ok (res, w1, slot1) ∧
      if slot.val.length ≠ cap.val then
        res = .Err (.Slot (codeOf .Internal)) ∧ w1 = w ∧ slot1 = slot
      else
        ∃ out slot', a.write w slot = ok (out, w1, slot') ∧
          match out with
          | .Ok n =>
            if n.val ≤ cap.val then
              res = .Ok n ∧ slot1.val = zeroTailList slot'.val n.val
            else
              res = .Err (.Overclaim n cap) ∧ slot1.val = List.replicate slot'.val.length 0#u8
          | .Err e =>
            res = .Err (.Writer (refusalStatus e)) ∧
              slot1.val = List.replicate slot'.val.length 0#u8 := by
  unfold loan.write_into_slot
  by_cases hlen : slot.val.length ≠ cap.val
  · have hne : (Slice.len slot != UScalar.cast .Usize cap) = true := by
      simp only [bne_iff_ne, ne_eq]
      intro heq
      have hv := congrArg UScalar.val heq
      rw [Slice.len_val, cast_u32_usize] at hv
      exact hlen hv
    exact ⟨.Err (.Slot (codeOf .Internal)), w, slot,
      by simp only [lift, bind_ok, hne, ↓reduceIte, from_code_eq], by simp [hlen]⟩
  · have heq : Slice.len slot = UScalar.cast .Usize cap := by
      apply UScalar.eq_of_val_eq
      rw [Slice.len_val, cast_u32_usize]
      exact Classical.not_not.mp hlen
    obtain ⟨out, w', slot', hwrite⟩ := hw
    simp only [lift, bind_ok, heq, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, hwrite, hlen,
      uncurry_apply_pair]
    cases out with
    | Ok n =>
      by_cases hn : n ≤ cap
      · have hn' : n.val ≤ cap.val := by scalar_tac
        obtain ⟨slot2, hz, hzv⟩ := loan_zero_tail_spec slot' (UScalar.cast .Usize n)
        refine ⟨.Ok n, w', slot2,
          by simp only [hn, ↓reduceIte, bind_ok, hz],
          _, slot', rfl, ?_⟩
        simp only [hn', ↓reduceIte, true_and]
        rwa [cast_u32_usize] at hzv
      · have hn' : ¬ n.val ≤ cap.val := by scalar_tac
        let zslot : Slice U8 := Slice.from (List.replicate slot'.val.length 0#u8) (by simp)
        refine ⟨.Err (.Overclaim n cap), w', zslot,
          by simp only [hn, ↓reduceIte, wipe_slice_spec, bind_ok, zslot],
          _, slot', rfl, by simp [hn', zslot]⟩
    | Err e =>
      let zslot : Slice U8 := Slice.from (List.replicate slot'.val.length 0#u8) (by simp)
      refine ⟨.Err (.Writer (refusalStatus e)), w', zslot,
        by simp only [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed, bind_ok, zslot],
        _, slot', rfl, by simp [zslot]⟩

/-- `publish_with` reserves once, bypasses `writer` on `None`, writes + tail-zeroes on `Some`,
commits once on success (never calling `abort_loan` on a consuming commit refusal), and wipes +
aborts once on any pre-commit fault. -/
theorem publish_with_spec {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (port : P) (route : frame.RouteHandle) (m : frame.FrameMeta N M) (writer : W) :
    ∃ r port' writer', loan.publish_with z a port route m writer = ok (r, port', writer') ∧
      ∃ rr port1, z.reserve_loan port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = .Err (.Reserve (refusalStatus e)) ∧ port' = port1 ∧ writer' = writer
        | .Ok tx =>
          match m.payload_len with
          | none => ∃ cr, z.commit_loan port1 tx none = ok (cr, port') ∧ writer' = writer ∧
              r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
          | some cap =>
            ∃ sr back, z.slot_mut port1 tx = ok (sr, back) ∧
              ∃ port2 outcome,
                (match sr with
                 | .Err e =>
                   outcome = .Err (.Slot (refusalStatus e)) ∧ port2 = back sr ∧ writer' = writer
                 | .Ok slot =>
                   ∃ slot1, loan.write_into_slot a writer slot cap = ok (outcome, writer', slot1) ∧
                     port2 = back (.Ok slot1)) ∧
                match outcome with
                | .Ok n => ∃ cr, z.commit_loan port2 tx (some n) = ok (cr, port') ∧
                    r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
                | .Err fault => ∃ ar, z.abort_loan port2 tx = ok (ar, port') ∧
                    r = .Err (.Write fault (match ar with | .Ok _ => none | .Err d => some d)) := by
  unfold loan.publish_with
  obtain ⟨⟨rr, port1⟩, hres⟩ := hz.reserve port route m
  simp only [hres, bind_ok, uncurry_apply_pair]
  cases rr with
  | Err e =>
    exact ⟨.Err (.Reserve (refusalStatus e)), port1, writer,
      by simp [not_exposed_spec, commit_status_spec, notExposed], _, _, rfl, rfl, rfl, rfl⟩
  | Ok tx =>
    simp only [frame_payload_len_spec, bind_ok]
    cases hm : m.payload_len with
    | none =>
      obtain ⟨⟨cr, port2⟩, hcom⟩ := hz.commit port1 tx none
      cases cr with
      | Ok _ =>
        exact ⟨.Ok (), port2, writer, by simp [hcom], _, _, rfl, _, hcom, rfl, rfl⟩
      | Err d =>
        exact ⟨.Err (.Commit d), port2, writer, by simp [hcom], _, _, rfl, _, hcom, rfl, rfl⟩
    | some cap =>
      obtain ⟨⟨sr, back⟩, hslot⟩ := hz.slot_mut port1 tx
      simp only [hslot, bind_ok, uncurry_apply_pair]
      cases sr with
      | Err e =>
        obtain ⟨⟨ar, port3⟩, hab⟩ := hz.abort (back (.Err e)) tx
        cases ar with
        | Ok _ =>
          refine ⟨_, port3, writer,
            by simp [not_exposed_spec, commit_status_spec, notExposed, hab],
            _, _, rfl, _, _, hslot, back (.Err e), .Err (.Slot (refusalStatus e)), ⟨rfl, rfl, rfl⟩,
            .Ok (), hab, rfl⟩
        | Err d =>
          refine ⟨_, port3, writer,
            by simp [not_exposed_spec, commit_status_spec, notExposed, hab],
            _, _, rfl, _, _, hslot, back (.Err e), .Err (.Slot (refusalStatus e)), ⟨rfl, rfl, rfl⟩,
            .Err d, hab, rfl⟩
      | Ok slot =>
        obtain ⟨outcome, writer1, slot1, hws, -⟩ := write_into_slot_spec a writer slot cap (ha writer slot)
        simp only [hws, bind_ok, uncurry_apply_pair]
        cases outcome with
        | Ok n =>
          obtain ⟨⟨cr, port3⟩, hcom⟩ := hz.commit (back (.Ok slot1)) tx (some n)
          cases cr with
          | Ok _ =>
            refine ⟨_, port3, writer1, by simp [hcom],
              _, _, rfl, _, _, hslot, back (.Ok slot1), .Ok n, ⟨slot1, hws, rfl⟩,
              .Ok (), hcom, rfl⟩
          | Err d =>
            refine ⟨_, port3, writer1, by simp [hcom],
              _, _, rfl, _, _, hslot, back (.Ok slot1), .Ok n, ⟨slot1, hws, rfl⟩,
              .Err d, hcom, rfl⟩
        | Err fault =>
          obtain ⟨⟨ar, port3⟩, hab⟩ := hz.abort (back (.Ok slot1)) tx
          cases ar with
          | Ok _ =>
            refine ⟨_, port3, writer1, by simp [hab],
              _, _, rfl, _, _, hslot, back (.Ok slot1), .Err fault, ⟨slot1, hws, rfl⟩,
              .Ok (), hab, rfl⟩
          | Err d =>
            refine ⟨_, port3, writer1, by simp [hab],
              _, _, rfl, _, _, hslot, back (.Ok slot1), .Err fault, ⟨slot1, hws, rfl⟩,
              .Err d, hab, rfl⟩

/-! ## `ReceiveFault`, `ReceiveOutcome`, `ReceiveFailure`, `inspect_loan`, and `receive_with` -/

theorem receive_fault_status_spec (f : loan.ReceiveFault) :
    loan.ReceiveFault.impl.status f = ok (match f with
      | .Poll c => refusalStatus c
      | .Access c => refusalStatus c
      | .Reader c => refusalStatus c) := by
  cases f <;> simp [loan.ReceiveFault.impl.status, refusal_status_spec]

theorem receive_fault_status_nonzero (f : loan.ReceiveFault) :
    ∃ c, loan.ReceiveFault.impl.status f = ok c ∧ c.raw ≠ 0#i32 := by
  rw [receive_fault_status_spec]
  cases f <;> exact ⟨refusalStatus _, rfl, refusal_nonzero _⟩

theorem receive_failure_outcome_spec (f : loan.ReceiveFailure) :
    loan.ReceiveFailure.impl.outcome f = ok f.outcome := rfl

theorem receive_failure_return_refused_spec (f : loan.ReceiveFailure) :
    loan.ReceiveFailure.impl.return_refused f = ok f.return_refused := rfl

theorem receive_failure_into_parts_spec (f : loan.ReceiveFailure) :
    loan.ReceiveFailure.impl.into_parts f = ok (f.outcome, f.return_refused) := rfl

theorem inspect_loan_spec {R : Type} {N M : Usize}
    (lr : loan.LoanReader R N M)
    (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (reader : R)
    (meta_ : core.result.Result (frame.FrameMeta N M) status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode) :
    ∃ out reader', loan.inspect_loan lr reader meta_ payload = ok (out, reader') ∧
      match meta_, payload with
      | .Err e, _ => out = .AccessFailed (refusalStatus e) ∧ reader' = reader
      | .Ok _, .Err e => out = .AccessFailed (refusalStatus e) ∧ reader' = reader
      | .Ok h, .Ok p =>
        (Describes h p →
          ∃ rr, lr.read reader h p = ok (rr, reader') ∧
            out = match rr with | .Ok _ => .Frame | .Err e => .ReaderFailed (refusalStatus e)) ∧
        (¬ Describes h p → out = .AccessFailed (codeOf .Internal) ∧ reader' = reader) := by
  unfold loan.inspect_loan
  cases meta_ with
  | Err e =>
    exact ⟨_, reader, by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl⟩
  | Ok h =>
    cases payload with
    | Err e =>
      exact ⟨_, reader, by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl⟩
    | Ok p =>
      obtain ⟨b, hb, hiff⟩ := describes_spec h p
      simp only [hb, bind_ok]
      cases b with
      | false =>
        have hnd : ¬ Describes h p := by intro hd; have := hiff.mpr hd; cases this
        exact ⟨.AccessFailed (codeOf .Internal), reader, by simp [from_code_eq],
          fun hd => absurd hd hnd, fun _ => ⟨rfl, rfl⟩⟩
      | true =>
        have hd : Describes h p := hiff.mp rfl
        obtain ⟨rr, r', hread⟩ := hlr reader h p
        cases rr with
        | Ok _ =>
          exact ⟨.Frame, r', by simp [hread], fun _ => ⟨.Ok (), hread, rfl⟩, fun hnd => absurd hd hnd⟩
        | Err e =>
          exact ⟨.ReaderFailed (refusalStatus e), r',
            by simp [hread, not_exposed_spec, commit_status_spec, notExposed],
            fun _ => ⟨.Err e, hread, rfl⟩, fun hnd => absurd hd hnd⟩

theorem receive_with_spec {P R : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (lr : loan.LoanReader R N M)
    (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (port : P) (route : frame.RouteHandle) (mark : frame.DrainMark) (reader : R) :
    ∃ r port' reader', loan.receive_with z lr port route mark reader = ok (r, port', reader') ∧
      ∃ pr port1, z.try_receive_loan port route mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Ok (.Failed (.Poll (refusalStatus e))) ∧ port' = port1 ∧ reader' = reader
        | .Ok .Empty => r = .Ok .Empty ∧ port' = port1 ∧ reader' = reader
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ port' = port1 ∧ reader' = reader
        | .Ok (.Frame rx) =>
          ∃ dm dv outcome rr, z.lease_meta port1 rx = ok dm ∧ z.view port1 rx = ok dv ∧
            loan.inspect_loan lr reader dm dv = ok (outcome, reader') ∧
            z.return_loan port1 rx = ok (rr, port') ∧
            match rr with
            | .Err d => r = .Err ⟨outcome, d⟩
            | .Ok _ => r = .Ok (match outcome with
                | .Frame => .Frame
                | .AccessFailed c => .Failed (.Access c)
                | .ReaderFailed c => .Failed (.Reader c)) := by
  unfold loan.receive_with
  obtain ⟨⟨pr, port1⟩, hpoll⟩ := hz.try_receive port route mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, port1, reader, by simp [not_exposed_spec, commit_status_spec, notExposed],
      _, _, rfl, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty => exact ⟨_, port1, reader, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | WorkLimit => exact ⟨_, port1, reader, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨dm, hdm⟩ := hz.lease_meta port1 rx
      obtain ⟨dv, hdv⟩ := hz.view port1 rx
      obtain ⟨outcome, reader', hins, -⟩ := inspect_loan_spec lr hlr reader dm dv
      obtain ⟨⟨rr, port2⟩, hret⟩ := hz.return_loan port1 rx
      simp only [hdm, hdv, hins, hret, bind_ok, uncurry_apply_pair]
      cases rr with
      | Err d =>
        exact ⟨.Err ⟨outcome, d⟩, port2, reader', rfl, _, _, rfl, dm, dv, outcome, .Err d,
          hdm, hdv, hins, hret, rfl⟩
      | Ok _ =>
        cases outcome <;>
          exact ⟨_, port2, reader', rfl, _, _, rfl, dm, dv, _, .Ok (), hdm, hdv, hins, hret, rfl⟩

/-! ## `TransformFailure`, `transform_with`, and disjoint `Loopback` transform -/

theorem transform_failure_cause_spec (f : loan.TransformFailure) :
    loan.TransformFailure.impl.cause f = ok f.cause := rfl

theorem transform_failure_tx_refused_spec (f : loan.TransformFailure) :
    loan.TransformFailure.impl.tx_refused f = ok f.tx_refused := by
  unfold loan.TransformFailure.impl.tx_refused; cases f.tx_refused <;> rfl

theorem transform_failure_rx_refused_spec (f : loan.TransformFailure) :
    loan.TransformFailure.impl.rx_refused f = ok f.rx_refused := by
  unfold loan.TransformFailure.impl.rx_refused; cases f.rx_refused <;> rfl

theorem transform_failure_into_parts_spec (f : loan.TransformFailure) :
    loan.TransformFailure.impl.into_parts f = ok (f.cause, f.tx_refused, f.rx_refused) := rfl

/-- `transform_with` settles both `tx` (commit on transform success, abort on failure) and `rx`
(always calling `return_loan`), never erasing an accepted TX commit if returning `rx` fails. -/
theorem transform_with_spec {P X : Type} {N M : Usize}
    (tc : loan.UZeroCopyTransformCore P N M)
    (hz : ZcTotal tc.transportUZeroCopyTransportCoreInst)
    (opInst : loan.LoanTransform X N M)
    (port : P) (rx : lease.RxLease) (tx : lease.TxReservation) (txHasPayload : Bool) (op : X)
    (ht : ∃ out p' op', tc.transform_into opInst port rx tx op = ok (out, p', op')) :
    ∃ r port' op', loan.transform_with tc opInst port rx tx txHasPayload op = ok (r, port', op') ∧
      ∃ ans port1, tc.transform_into opInst port rx tx op = ok (ans, port1, op') ∧
        ∃ port2 cause written txRefused rxRefused,
          (match ans with
           | .Ok n =>
             cause = none ∧ written = n ∧
               ∃ cr, tc.transportUZeroCopyTransportCoreInst.commit_loan port1 tx
                 (if txHasPayload then some n else none) = ok (cr, port2) ∧
                 txRefused = match cr with | .Ok _ => none | .Err d => some d
           | .Err e =>
             cause = some (refusalStatus e) ∧ written = 0#u32 ∧
               ∃ ar, tc.transportUZeroCopyTransportCoreInst.abort_loan port1 tx = ok (ar, port2) ∧
                 txRefused = match ar with | .Ok _ => none | .Err d => some d) ∧
          (∃ rr, tc.transportUZeroCopyTransportCoreInst.return_loan port2 rx = ok (rr, port') ∧
            rxRefused = match rr with | .Ok _ => none | .Err d => some d) ∧
          r = if cause.isNone && txRefused.isNone && rxRefused.isNone then .Ok written
              else .Err ⟨cause, txRefused, rxRefused⟩ := by
  unfold loan.transform_with
  obtain ⟨ans, port1, op1, htr⟩ := ht
  simp only [htr, bind_ok, uncurry_apply_pair]
  cases ans with
  | Ok n =>
    have hcl : (if txHasPayload = true then (ok (some n) : Result (Option U32)) else ok none) =
        ok (if txHasPayload then some n else none) := by cases txHasPayload <;> rfl
    obtain ⟨⟨cr, port2⟩, hcom⟩ := hz.commit port1 tx (if txHasPayload then some n else none)
    obtain ⟨⟨rr, port3⟩, hret⟩ := hz.return_loan port2 rx
    simp only [hcl, bind_ok, hcom, uncurry_apply_pair]
    cases cr <;> (
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr <;>
        exact ⟨_, port3, op1, by simp [core.option.Option.is_none]; rfl,
          _, _, rfl, port2, none, n, _, _, ⟨rfl, rfl, _, hcom, rfl⟩, ⟨_, hret, rfl⟩, by simp⟩)
  | Err e =>
    obtain ⟨⟨ar, port2⟩, hab⟩ := hz.abort port1 tx
    obtain ⟨⟨rr, port3⟩, hret⟩ := hz.return_loan port2 rx
    simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok, hab, uncurry_apply_pair]
    cases ar <;> (
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr <;>
        exact ⟨_, port3, op1, by simp [core.option.Option.is_none]; rfl,
          _, _, rfl, port2, some (refusalStatus e), 0#u32, _, _, ⟨rfl, rfl, _, hab, rfl⟩,
          ⟨_, hret, rfl⟩, by simp⟩)

/-- Updated TX slot bytes after a disjoint transform callback returns `r` and `bytes1`. -/
def transformResultBytes (txCap : U32) (origBytes : List U8)
    (r : core.result.Result U32 status.UStatusCode) (bytes1 : Slice U8) :
    core.result.Result U32 status.UStatusCode × List U8 :=
  match r with
  | .Ok written =>
    if written.val ≤ txCap.val then
      (.Ok written, zeroTailList bytes1.val written.val ++ origBytes.drop txCap.val)
    else
      (.Err (codeOf .OutOfRange), List.replicate bytes1.val.length 0#u8 ++ origBytes.drop txCap.val)
  | .Err refusal =>
    (.Err (refusalStatus refusal), List.replicate bytes1.val.length 0#u8 ++ origBytes.drop txCap.val)

private theorem set_range_to_slot {MTU : Usize} (slot : loopback.Slot MTU) (cap : U32)
    (hcap : cap.val ≤ MTU.val) (bytes2 : Slice U8) (hlen : bytes2.val.length = cap.val) :
    (Array.from_slice slot.bytes
      (.from ((Array.to_slice slot.bytes).val.setSlice! 0 bytes2.val) (by
        have := MTU.hBounds; simp [Array.to_slice]; scalar_tac))).val =
      bytes2.val ++ slot.bytes.val.drop cap.val := by
  have h1 : bytes2.val.length ≤ slot.bytes.val.length := by rw [hlen, array_len]; exact hcap
  have h2 : cap.val + (MTU.val - cap.val) = MTU.val := by omega
  simp [Array.from_slice, Array.to_slice, setSlice_front _ _ h1, hlen, h2]

theorem apply_rx_lt_tx_spec {X : Type} {MTU T P : Usize}
    (opInst : loan.LoanTransform X T P)
    (hop : ∀ x m i o, ∃ r x' o', opInst.apply x m i o = ok (r, x', o') ∧ o'.val.length = o.val.length)
    (slots : Slice (loopback.Slot MTU)) (rxIdx txIdx : Usize)
    (rxMeta : frame.FrameMeta T P) (txCap : U32) (op : X)
    (hlt : rxIdx.val < txIdx.val) (hb : txIdx.val < slots.val.length)
    (hcap : txCap.val ≤ MTU.val)
    (hrx : ∀ l, rxMeta.payload_len = some l → l.val ≤ MTU.val) :
    ∃ r slots' op' cbRes bytes1,
      loopback.apply_rx_lt_tx opInst slots rxIdx rxMeta txIdx txCap op = ok (r, slots', op') ∧
      let rxSlot := slots.val[rxIdx.val]'(by omega)
      let txSlot := slots.val[txIdx.val]'(by omega)
      let input : Option (Slice U8) := rxMeta.payload_len.map fun l =>
        Slice.from (rxSlot.bytes.val.take l.val) (by have := rxSlot.bytes.property; scalar_tac)
      let offer : Slice U8 :=
        Slice.from (txSlot.bytes.val.take txCap.val) (by have := txSlot.bytes.property; scalar_tac)
      opInst.apply op rxMeta input offer = ok (cbRes, op', bytes1) ∧
      r = (transformResultBytes txCap txSlot.bytes.val cbRes bytes1).1 ∧
      slots'.val.length = slots.val.length ∧
      (∀ k, k ≠ txIdx.val → slots'.val[k]? = slots.val[k]?) ∧
      ∃ txSlot', slots'.val[txIdx.val]? = some txSlot' ∧
        txSlot'.bytes.val = (transformResultBytes txCap txSlot.bytes.val cbRes bytes1).2 := by
  unfold loopback.apply_rx_lt_tx
  have htx_le : txIdx ≤ slots.length := by simp [Slice.length]; omega
  obtain ⟨⟨⟨lo, hi⟩, back⟩, hsplit, hlo_len, hhi_len, hlo_val, hhi_val, hback⟩ :=
    UpCoreStatusHex.ok_of_spec (core.slice.Slice.split_at_mut.spec slots txIdx htx_le)
  simp only [hsplit, bind_ok, uncurry_apply_pair]
  let rxSlot := slots.val[rxIdx.val]'(by omega)
  let txSlot := slots.val[txIdx.val]'(by omega)
  have hrx_lo : rxIdx.val < lo.val.length := by rw [hlo_val, List.length_take]; omega
  have hrx_get : lo.val[rxIdx.val]? = some rxSlot := by
    rw [List.getElem?_eq_getElem hrx_lo]
    congr 1; simp [rxSlot, hlo_val]
  have hhi_pos : 0 < hi.val.length := by rw [hhi_val, List.length_drop]; omega
  have htx_get : hi.val[0]? = some txSlot := by
    rw [List.getElem?_eq_getElem hhi_pos]
    congr 1; simp [txSlot, hhi_val]
  have htx_len : (Array.to_slice txSlot.bytes).length = MTU.val := by simp [Array.to_slice, Slice.length]
  let mkA (bytes2 : Slice U8) : Array U8 MTU :=
    Array.from_slice txSlot.bytes
      (.from ((Array.to_slice txSlot.bytes).val.setSlice! 0 bytes2.val) (by
        have := MTU.hBounds; simp [Array.to_slice]; scalar_tac))
  have hfinish : ∀ (bytes2 : Slice U8), bytes2.val.length = txCap.val →
      let a := mkA bytes2
      let slots1 := back (lo, hi.set_opt 0#usize (some ⟨a⟩))
      slots1.val.length = slots.val.length ∧
      (∀ k, k ≠ txIdx.val → slots1.val[k]? = slots.val[k]?) ∧
      slots1.val[txIdx.val]? = some ⟨a⟩ ∧
      a.val = bytes2.val ++ txSlot.bytes.val.drop txCap.val := by
    intro bytes2 hlen2
    have hhi'_len : (hi.set_opt 0#usize (some ⟨mkA bytes2⟩)).length = slots.length - txIdx.val := by
      simp [Slice.length, hhi_val, List.length_drop]
    obtain ⟨hbv, hbl⟩ := hback lo (hi.set_opt 0#usize (some ⟨mkA bytes2⟩)) hlo_len hhi'_len
    have hav := set_range_to_slot txSlot txCap hcap bytes2 hlen2
    refine ⟨by simpa [Slice.length] using hbl, ?_, ?_, hav⟩
    · intro k hk
      rw [hbv, hlo_val, slice_set_some, hhi_val, show (0#usize).val = 0 from rfl]
      by_cases hkl : k < txIdx.val
      · rw [List.getElem?_append_left (by simp; omega), List.getElem?_take_of_lt hkl]
      · rw [List.getElem?_append_right (by simp; omega)]
        have hlen_take : (slots.val.take txIdx.val).length = txIdx.val := by simp; omega
        rw [hlen_take, List.getElem?_set_ne (by omega), List.getElem?_drop,
          show txIdx.val + (k - txIdx.val) = k by omega]
    · rw [hbv, hlo_val, slice_set_some, hhi_val, show (0#usize).val = 0 from rfl]
      have hlen_take : (slots.val.take txIdx.val).length = txIdx.val := by simp; omega
      rw [List.getElem?_append_right (by omega), hlen_take, Nat.sub_self,
        List.getElem?_set_self (by rw [List.length_drop]; omega)]
  simp only [slice_get_eq, hrx_get, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get_mut,
    Slice.getElem?_Usize_eq, show (0#usize).val = 0 from rfl, htx_get, frame_payload_len_spec,
    uncurry_apply_pair]
  cases hm : rxMeta.payload_len with
  | none =>
    simp only [lift, Array.to_slice_mut, bind_ok,
      core.slice.index.SliceIndexRangeToUsizeSlice.get_mut,
      htx_len, cast_u32_usize, hcap, ↓reduceIte, uncurry_apply_pair]
    let offer : Slice U8 :=
      Slice.from ((Array.to_slice txSlot.bytes).val.slice 0 txCap.val) (by
        have := txSlot.bytes.property; simp [Array.to_slice, List.slice]; scalar_tac)
    have hoffer : offer = Slice.from (txSlot.bytes.val.take txCap.val)
        (by have := txSlot.bytes.property; scalar_tac) := by
      apply Slice.ext; simp [offer, Array.to_slice, List.slice]
    obtain ⟨cbRes, op', bytes1, happly, hlen1⟩ := hop op rxMeta none offer
    have happly0 := happly
    dsimp only [offer] at happly0
    simp only [happly0, bind_ok, uncurry_apply_pair]
    have hcap_len : bytes1.val.length = txCap.val := by
      rw [hlen1, hoffer]; simp [Slice.from_val, List.length_take]; omega
    cases cbRes with
    | Ok written =>
      by_cases hw : written ≤ txCap
      · have hw' : written.val ≤ txCap.val := hw
        obtain ⟨bytes2, hz, hzv⟩ := loopback_zero_slice_tail_spec bytes1 (UScalar.cast .Usize written)
        have hlen2 : bytes2.val.length = txCap.val := by
          rw [hzv, zeroTailList_length, hcap_len]
        have hf := hfinish bytes2 hlen2
        have hlen2_u : bytes2.length = txCap.val := hlen2
        refine ⟨.Ok written, _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, bind_ok, hz, hlen2_u, ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, hzv, txSlot]
      · have hw' : ¬ written.val ≤ txCap.val := hw
        let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
          (by simp)
        have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
        have hf := hfinish zbytes hlen2
        have hlen2_u : zbytes.length = txCap.val := hlen2
        refine ⟨.Err (codeOf .OutOfRange), _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, wipe_slice_spec, status_eq, bind_ok, zbytes, hlen2_u,
            ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, zbytes, txSlot]
    | Err refusal =>
      let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
        (by simp)
      have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
      have hf := hfinish zbytes hlen2
      have hlen2_u : zbytes.length = txCap.val := hlen2
      refine ⟨.Err (refusalStatus refusal), _, op', .Err refusal, bytes1,
        by simp only [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed,
          bind_ok, zbytes, hlen2_u, ↓reduceDIte]; rfl,
        ?_, rfl, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
      · simpa [hm, hoffer] using happly
      · simp [transformResultBytes, hf.2.2.2, zbytes, txSlot]
  | some l =>
    have hl : l.val ≤ MTU.val := hrx l hm
    have hrx_len : (Array.to_slice rxSlot.bytes).length = MTU.val := by simp [Array.to_slice, Slice.length]
    simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get,
      core.slice.index.SliceIndexRangeToUsizeSlice.get,
      core.slice.index.SliceIndexRangeToUsizeSlice.get_mut,
      hrx_len, htx_len, cast_u32_usize, hl, hcap, ↓reduceIte, uncurry_apply_pair]
    let inSlice : Slice U8 :=
      Slice.from ((Array.to_slice rxSlot.bytes).val.slice 0 l.val) (by
        have := rxSlot.bytes.property; simp [Array.to_slice, List.slice]; scalar_tac)
    let offer : Slice U8 :=
      Slice.from ((Array.to_slice txSlot.bytes).val.slice 0 txCap.val) (by
        have := txSlot.bytes.property; simp [Array.to_slice, List.slice]; scalar_tac)
    have hin : inSlice = Slice.from (rxSlot.bytes.val.take l.val)
        (by have := rxSlot.bytes.property; scalar_tac) := by
      apply Slice.ext; simp [inSlice, Array.to_slice, List.slice]
    have hoffer : offer = Slice.from (txSlot.bytes.val.take txCap.val)
        (by have := txSlot.bytes.property; scalar_tac) := by
      apply Slice.ext; simp [offer, Array.to_slice, List.slice]
    obtain ⟨cbRes, op', bytes1, happly, hlen1⟩ := hop op rxMeta (some inSlice) offer
    have happly0 := happly
    dsimp only [inSlice, offer] at happly0
    simp only [happly0, bind_ok, uncurry_apply_pair]
    have hcap_len : bytes1.val.length = txCap.val := by
      rw [hlen1, hoffer]; simp [Slice.from_val, List.length_take]; omega
    cases cbRes with
    | Ok written =>
      by_cases hw : written ≤ txCap
      · have hw' : written.val ≤ txCap.val := hw
        obtain ⟨bytes2, hz, hzv⟩ := loopback_zero_slice_tail_spec bytes1 (UScalar.cast .Usize written)
        have hlen2 : bytes2.val.length = txCap.val := by
          rw [hzv, zeroTailList_length, hcap_len]
        have hf := hfinish bytes2 hlen2
        have hlen2_u : bytes2.length = txCap.val := hlen2
        refine ⟨.Ok written, _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, bind_ok, hz, hlen2_u, ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hin, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, hzv, txSlot]
      · have hw' : ¬ written.val ≤ txCap.val := hw
        let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
          (by simp)
        have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
        have hf := hfinish zbytes hlen2
        have hlen2_u : zbytes.length = txCap.val := hlen2
        refine ⟨.Err (codeOf .OutOfRange), _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, wipe_slice_spec, status_eq, bind_ok, zbytes, hlen2_u,
            ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hin, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, zbytes, txSlot]
    | Err refusal =>
      let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
        (by simp)
      have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
      have hf := hfinish zbytes hlen2
      have hlen2_u : zbytes.length = txCap.val := hlen2
      refine ⟨.Err (refusalStatus refusal), _, op', .Err refusal, bytes1,
        by simp only [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed,
          bind_ok, zbytes, hlen2_u, ↓reduceDIte]; rfl,
        ?_, rfl, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
      · simpa [hm, hin, hoffer] using happly
      · simp [transformResultBytes, hf.2.2.2, zbytes, txSlot]

theorem apply_tx_lt_rx_spec {X : Type} {MTU T P : Usize}
    (opInst : loan.LoanTransform X T P)
    (hop : ∀ x m i o, ∃ r x' o', opInst.apply x m i o = ok (r, x', o') ∧ o'.val.length = o.val.length)
    (slots : Slice (loopback.Slot MTU)) (rxIdx txIdx : Usize)
    (rxMeta : frame.FrameMeta T P) (txCap : U32) (op : X)
    (hlt : txIdx.val < rxIdx.val) (hb : rxIdx.val < slots.val.length)
    (hcap : txCap.val ≤ MTU.val)
    (hrx : ∀ l, rxMeta.payload_len = some l → l.val ≤ MTU.val) :
    ∃ r slots' op' cbRes bytes1,
      loopback.apply_tx_lt_rx opInst slots rxIdx rxMeta txIdx txCap op = ok (r, slots', op') ∧
      let rxSlot := slots.val[rxIdx.val]'(by omega)
      let txSlot := slots.val[txIdx.val]'(by omega)
      let input : Option (Slice U8) := rxMeta.payload_len.map fun l =>
        Slice.from (rxSlot.bytes.val.take l.val) (by have := rxSlot.bytes.property; scalar_tac)
      let offer : Slice U8 :=
        Slice.from (txSlot.bytes.val.take txCap.val) (by have := txSlot.bytes.property; scalar_tac)
      opInst.apply op rxMeta input offer = ok (cbRes, op', bytes1) ∧
      r = (transformResultBytes txCap txSlot.bytes.val cbRes bytes1).1 ∧
      slots'.val.length = slots.val.length ∧
      (∀ k, k ≠ txIdx.val → slots'.val[k]? = slots.val[k]?) ∧
      ∃ txSlot', slots'.val[txIdx.val]? = some txSlot' ∧
        txSlot'.bytes.val = (transformResultBytes txCap txSlot.bytes.val cbRes bytes1).2 := by
  unfold loopback.apply_tx_lt_rx
  have hrx_le : rxIdx ≤ slots.length := by simp [Slice.length]; omega
  obtain ⟨⟨⟨lo, hi⟩, back⟩, hsplit, hlo_len, hhi_len, hlo_val, hhi_val, hback⟩ :=
    UpCoreStatusHex.ok_of_spec (core.slice.Slice.split_at_mut.spec slots rxIdx hrx_le)
  simp only [hsplit, bind_ok, uncurry_apply_pair]
  let rxSlot := slots.val[rxIdx.val]'(by omega)
  let txSlot := slots.val[txIdx.val]'(by omega)
  have htx_lo : txIdx.val < lo.val.length := by rw [hlo_val, List.length_take]; omega
  have htx_get : lo.val[txIdx.val]? = some txSlot := by
    rw [List.getElem?_eq_getElem htx_lo]
    congr 1; simp [txSlot, hlo_val]
  have hhi_pos : 0 < hi.val.length := by rw [hhi_val, List.length_drop]; omega
  have hrx_get : hi.val[0]? = some rxSlot := by
    rw [List.getElem?_eq_getElem hhi_pos]
    congr 1; simp [rxSlot, hhi_val]
  have htx_len : (Array.to_slice txSlot.bytes).length = MTU.val := by simp [Array.to_slice, Slice.length]
  let mkA (bytes2 : Slice U8) : Array U8 MTU :=
    Array.from_slice txSlot.bytes
      (.from ((Array.to_slice txSlot.bytes).val.setSlice! 0 bytes2.val) (by
        have := MTU.hBounds; simp [Array.to_slice]; scalar_tac))
  have hfinish : ∀ (bytes2 : Slice U8), bytes2.val.length = txCap.val →
      let a := mkA bytes2
      let slots1 := back (lo.set_opt txIdx (some ⟨a⟩), hi)
      slots1.val.length = slots.val.length ∧
      (∀ k, k ≠ txIdx.val → slots1.val[k]? = slots.val[k]?) ∧
      slots1.val[txIdx.val]? = some ⟨a⟩ ∧
      a.val = bytes2.val ++ txSlot.bytes.val.drop txCap.val := by
    intro bytes2 hlen2
    have hlo'_len : (lo.set_opt txIdx (some ⟨mkA bytes2⟩)).length = rxIdx.val := by
      simp [Slice.length, hlo_val, List.length_take]; omega
    obtain ⟨hbv, hbl⟩ := hback (lo.set_opt txIdx (some ⟨mkA bytes2⟩)) hi hlo'_len hhi_len
    have hav := set_range_to_slot txSlot txCap hcap bytes2 hlen2
    refine ⟨by simpa [Slice.length] using hbl, ?_, ?_, hav⟩
    · intro k hk
      rw [hbv, slice_set_some, hlo_val, hhi_val]
      by_cases hkl : k < rxIdx.val
      · rw [List.getElem?_append_left (by simp; omega), List.getElem?_set_ne (Ne.symm hk),
          List.getElem?_take_of_lt hkl]
      · rw [List.getElem?_append_right (by simp; omega)]
        have hlen_take : ((slots.val.take rxIdx.val).set txIdx.val ⟨mkA bytes2⟩).length = rxIdx.val := by
          simp; omega
        rw [hlen_take, List.getElem?_drop, show rxIdx.val + (k - rxIdx.val) = k by omega]
    · rw [hbv, slice_set_some, hlo_val, hhi_val]
      rw [List.getElem?_append_left (by simp; omega), List.getElem?_set_self (by simp; omega)]
  simp only [core.slice.Slice.get_mut, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, htx_get, bind_ok,
    slice_get_eq, show (0#usize).val = 0 from rfl, hrx_get, frame_payload_len_spec,
    uncurry_apply_pair]
  cases hm : rxMeta.payload_len with
  | none =>
    simp only [lift, Array.to_slice_mut, bind_ok,
      core.slice.index.SliceIndexRangeToUsizeSlice.get_mut,
      htx_len, cast_u32_usize, hcap, ↓reduceIte, uncurry_apply_pair]
    let offer : Slice U8 :=
      Slice.from ((Array.to_slice txSlot.bytes).val.slice 0 txCap.val) (by
        have := txSlot.bytes.property; simp [Array.to_slice, List.slice]; scalar_tac)
    have hoffer : offer = Slice.from (txSlot.bytes.val.take txCap.val)
        (by have := txSlot.bytes.property; scalar_tac) := by
      apply Slice.ext; simp [offer, Array.to_slice, List.slice]
    obtain ⟨cbRes, op', bytes1, happly, hlen1⟩ := hop op rxMeta none offer
    have happly0 := happly
    dsimp only [offer] at happly0
    simp only [happly0, bind_ok, uncurry_apply_pair]
    have hcap_len : bytes1.val.length = txCap.val := by
      rw [hlen1, hoffer]; simp [Slice.from_val, List.length_take]; omega
    cases cbRes with
    | Ok written =>
      by_cases hw : written ≤ txCap
      · have hw' : written.val ≤ txCap.val := hw
        obtain ⟨bytes2, hz, hzv⟩ := loopback_zero_slice_tail_spec bytes1 (UScalar.cast .Usize written)
        have hlen2 : bytes2.val.length = txCap.val := by
          rw [hzv, zeroTailList_length, hcap_len]
        have hf := hfinish bytes2 hlen2
        have hlen2_u : bytes2.length = txCap.val := hlen2
        refine ⟨.Ok written, _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, bind_ok, hz, hlen2_u, ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, hzv, txSlot]
      · have hw' : ¬ written.val ≤ txCap.val := hw
        let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
          (by simp)
        have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
        have hf := hfinish zbytes hlen2
        have hlen2_u : zbytes.length = txCap.val := hlen2
        refine ⟨.Err (codeOf .OutOfRange), _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, wipe_slice_spec, status_eq, bind_ok, zbytes, hlen2_u,
            ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, zbytes, txSlot]
    | Err refusal =>
      let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
        (by simp)
      have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
      have hf := hfinish zbytes hlen2
      have hlen2_u : zbytes.length = txCap.val := hlen2
      refine ⟨.Err (refusalStatus refusal), _, op', .Err refusal, bytes1,
        by simp only [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed,
          bind_ok, zbytes, hlen2_u, ↓reduceDIte]; rfl,
        ?_, rfl, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
      · simpa [hm, hoffer] using happly
      · simp [transformResultBytes, hf.2.2.2, zbytes, txSlot]
  | some l =>
    have hl : l.val ≤ MTU.val := hrx l hm
    have hrx_len : (Array.to_slice rxSlot.bytes).length = MTU.val := by simp [Array.to_slice, Slice.length]
    simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get,
      core.slice.index.SliceIndexRangeToUsizeSlice.get,
      core.slice.index.SliceIndexRangeToUsizeSlice.get_mut,
      hrx_len, htx_len, cast_u32_usize, hl, hcap, ↓reduceIte, uncurry_apply_pair]
    let inSlice : Slice U8 :=
      Slice.from ((Array.to_slice rxSlot.bytes).val.slice 0 l.val) (by
        have := rxSlot.bytes.property; simp [Array.to_slice, List.slice]; scalar_tac)
    let offer : Slice U8 :=
      Slice.from ((Array.to_slice txSlot.bytes).val.slice 0 txCap.val) (by
        have := txSlot.bytes.property; simp [Array.to_slice, List.slice]; scalar_tac)
    have hin : inSlice = Slice.from (rxSlot.bytes.val.take l.val)
        (by have := rxSlot.bytes.property; scalar_tac) := by
      apply Slice.ext; simp [inSlice, Array.to_slice, List.slice]
    have hoffer : offer = Slice.from (txSlot.bytes.val.take txCap.val)
        (by have := txSlot.bytes.property; scalar_tac) := by
      apply Slice.ext; simp [offer, Array.to_slice, List.slice]
    obtain ⟨cbRes, op', bytes1, happly, hlen1⟩ := hop op rxMeta (some inSlice) offer
    have happly0 := happly
    dsimp only [inSlice, offer] at happly0
    simp only [happly0, bind_ok, uncurry_apply_pair]
    have hcap_len : bytes1.val.length = txCap.val := by
      rw [hlen1, hoffer]; simp [Slice.from_val, List.length_take]; omega
    cases cbRes with
    | Ok written =>
      by_cases hw : written ≤ txCap
      · have hw' : written.val ≤ txCap.val := hw
        obtain ⟨bytes2, hz, hzv⟩ := loopback_zero_slice_tail_spec bytes1 (UScalar.cast .Usize written)
        have hlen2 : bytes2.val.length = txCap.val := by
          rw [hzv, zeroTailList_length, hcap_len]
        have hf := hfinish bytes2 hlen2
        have hlen2_u : bytes2.length = txCap.val := hlen2
        refine ⟨.Ok written, _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, bind_ok, hz, hlen2_u, ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hin, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, hzv, txSlot]
      · have hw' : ¬ written.val ≤ txCap.val := hw
        let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
          (by simp)
        have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
        have hf := hfinish zbytes hlen2
        have hlen2_u : zbytes.length = txCap.val := hlen2
        refine ⟨.Err (codeOf .OutOfRange), _, op', .Ok written, bytes1,
          by simp only [hw, ↓reduceIte, wipe_slice_spec, status_eq, bind_ok, zbytes, hlen2_u,
            ↓reduceDIte]; rfl,
          ?_, ?_, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
        · simpa [hm, hin, hoffer] using happly
        · simp [transformResultBytes, hw']
        · simp [transformResultBytes, hw', hf.2.2.2, zbytes, txSlot]
    | Err refusal =>
      let zbytes : Slice U8 := Slice.from (List.replicate bytes1.val.length 0#u8)
        (by simp)
      have hlen2 : zbytes.val.length = txCap.val := by simp [zbytes, hcap_len]
      have hf := hfinish zbytes hlen2
      have hlen2_u : zbytes.length = txCap.val := hlen2
      refine ⟨.Err (refusalStatus refusal), _, op', .Err refusal, bytes1,
        by simp only [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed,
          bind_ok, zbytes, hlen2_u, ↓reduceDIte]; rfl,
        ?_, rfl, hf.1, hf.2.1, ⟨_, hf.2.2.1, ?_⟩⟩
      · simpa [hm, hin, hoffer] using happly
      · simp [transformResultBytes, hf.2.2.2, zbytes, txSlot]

/-- `Loopback::transform_into` rejects stale, foreign, or aliased tokens with `FailedPrecondition`
and unchanged state; on disjoint live tokens it runs `op` in place without mutating `lanes`,
`metas`, `routes`, or any slot other than `tx.slot`. -/
theorem loopback_transform_into_spec {X : Type} {S B N M : Usize}
    (opInst : loan.LoanTransform X N M)
    (hop : ∀ x m i o, ∃ r x' o', opInst.apply x m i o = ok (r, x', o') ∧ o'.val.length = o.val.length)
    (lb : LB S B N M) (rx : lease.RxLease) (tx : lease.TxReservation) (op : X)
    (wf : Wf lb) :
    ∃ r lb' op',
      loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore.transform_into opInst lb rx tx op =
        ok (r, lb', op') ∧
      lb'.lanes = lb.lanes ∧ lb'.metas = lb.metas ∧ lb'.routes = lb.routes ∧
      match liveCell lb.lanes rx.«local» rx.origin rx.slot.val rx.generation .Loaned,
            liveTx lb.lanes tx with
      | none, _ => r = .Err (codeOf .FailedPrecondition) ∧ lb' = lb ∧ op' = op
      | some _, none => r = .Err (codeOf .FailedPrecondition) ∧ lb' = lb ∧ op' = op
      | some _crx, some ctx =>
        rx.slot.val ≠ tx.slot.val ∧
        (∀ k, k ≠ tx.slot.val → lb'.slots.val[k]? = lb.slots.val[k]?) ∧
        ∃ rxMeta rxSlot txSlot cbRes bytes1 txSlot',
          lb.metas.val[rx.slot.val]? = some (some rxMeta) ∧
          lb.slots.val[rx.slot.val]? = some rxSlot ∧
          lb.slots.val[tx.slot.val]? = some txSlot ∧
          let input : Option (Slice U8) := rxMeta.payload_len.map fun l =>
            Slice.from (rxSlot.bytes.val.take l.val) (by have := rxSlot.bytes.property; scalar_tac)
          let offer : Slice U8 :=
            Slice.from (txSlot.bytes.val.take ctx.capacity.val) (by have := txSlot.bytes.property; scalar_tac)
          opInst.apply op rxMeta input offer = ok (cbRes, op', bytes1) ∧
          r = (transformResultBytes ctx.capacity txSlot.bytes.val cbRes bytes1).1 ∧
          lb'.slots.val[tx.slot.val]? = some txSlot' ∧
          txSlot'.bytes.val = (transformResultBytes ctx.capacity txSlot.bytes.val cbRes bytes1).2 := by
  unfold loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore.transform_into
  rw [ready_len_spec, bind_ok]
  cases hrx : liveCell lb.lanes rx.«local» rx.origin rx.slot.val rx.generation .Loaned with
  | none =>
    exact ⟨.Err (codeOf .FailedPrecondition), lb, op, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
  | some crx =>
    rw [reserved_spec, bind_ok]
    cases htx : liveTx lb.lanes tx with
    | none =>
      exact ⟨.Err (codeOf .FailedPrecondition), lb, op, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
    | some ctx =>
      have hlive_tx := liveTx_some htx
      have hcrx_cell : lb.lanes.cells.val[rx.slot.val]? = some crx ∧ crx.state = .Loaned := by
        obtain ⟨_, h2, h3, _⟩ := liveCell_some hrx
        exact ⟨h2, h3⟩
      have hctx_cell : lb.lanes.cells.val[tx.slot.val]? = some ctx ∧ ctx.state = .Reserved := by
        obtain ⟨_, h2, h3, _⟩ := liveCell_some hlive_tx.1
        exact ⟨h2, h3⟩
      have hne_val : rx.slot.val ≠ tx.slot.val := by
        intro heq
        rw [heq, hctx_cell.1] at hcrx_cell
        cases Option.some.inj hcrx_cell.1
        rw [hctx_cell.2] at hcrx_cell
        cases hcrx_cell.2
      have hrx_lt : rx.slot.val < S.val := by
        have := getElem?_lt hcrx_cell.1; rwa [array_len] at this
      have htx_lt : tx.slot.val < S.val := by
        have := getElem?_lt hctx_cell.1; rwa [array_len] at this
      have hrx_u : (UScalar.cast .Usize rx.slot : Usize) ≠ UScalar.cast .Usize tx.slot := by
        intro h; exact hne_val (by simpa [cast_u32_usize] using congrArg UScalar.val h)
      have hrx_ge : ¬ (UScalar.cast .Usize rx.slot : Usize) ≥ S := by
        have := cast_u32_usize rx.slot; scalar_tac
      have htx_ge : ¬ (UScalar.cast .Usize tx.slot : Usize) ≥ S := by
        have := cast_u32_usize tx.slot; scalar_tac
      have hrx_mo : lb.metas.val[rx.slot.val]? = some (lb.metas.val[rx.slot.val]'(by rw [array_len]; exact hrx_lt)) :=
        List.getElem?_eq_getElem (by rw [array_len]; exact hrx_lt)
      have htx_mo : lb.metas.val[tx.slot.val]? = some (lb.metas.val[tx.slot.val]'(by rw [array_len]; exact htx_lt)) :=
        List.getElem?_eq_getElem (by rw [array_len]; exact htx_lt)
      have hrx_inv := wf.2 rx.slot.val crx _ hcrx_cell.1 hrx_mo
      have htx_inv := wf.2 tx.slot.val ctx _ hctx_cell.1 htx_mo
      obtain ⟨rxMeta, hmeta_eq, hlen_rx, _⟩ := hrx_inv.2.1 (Or.inr hcrx_cell.2)
      have hmeta : lb.metas.val[rx.slot.val]? = some (some rxMeta) := by rw [hrx_mo, hmeta_eq]
      have hcap : ctx.capacity.val ≤ B.val := htx_inv.1 (Or.inl hctx_cell.2)
      have hrx_bound : ∀ l, rxMeta.payload_len = some l → l.val ≤ B.val := by
        intro l hl
        have hle := hlen_rx
        simp only [metaLen, hl, Option.map_some, Option.getD_some] at hle
        exact le_trans hle (hrx_inv.1 (by simp [hcrx_cell.2]))
      simp only [rx_slot_spec, tx_slot_spec, lift, bind_ok, hrx_u, hrx_ge, htx_ge, ↓reduceIte,
        array_get_eq, cast_u32_usize, hmeta]
      have hslots_len : (Array.to_slice lb.slots).val.length = S.val := by simp [Array.to_slice]
      have hrx_slot_get : lb.slots.val[rx.slot.val]? = some (lb.slots.val[rx.slot.val]'(by rw [array_len]; exact hrx_lt)) :=
        List.getElem?_eq_getElem (by rw [array_len]; exact hrx_lt)
      have htx_slot_get : lb.slots.val[tx.slot.val]? = some (lb.slots.val[tx.slot.val]'(by rw [array_len]; exact htx_lt)) :=
        List.getElem?_eq_getElem (by rw [array_len]; exact htx_lt)
      by_cases hord : (UScalar.cast .Usize rx.slot : Usize) < UScalar.cast .Usize tx.slot
      · have hord' : rx.slot.val < tx.slot.val := by
          have := cast_u32_usize rx.slot; have := cast_u32_usize tx.slot; scalar_tac
        obtain ⟨r, s2, op', cbRes, bytes1, happ, hcb, hr_eq, hs2_len, hs2_other, txSlot', htx', hbytes'⟩ :=
          apply_rx_lt_tx_spec opInst hop (Array.to_slice lb.slots)
            (UScalar.cast .Usize rx.slot) (UScalar.cast .Usize tx.slot) rxMeta ctx.capacity op
            (by simpa [cast_u32_usize] using hord') (by rw [hslots_len, cast_u32_usize]; exact htx_lt)
            hcap hrx_bound
        simp only [hord, ↓reduceIte, Array.to_slice_mut, happ, bind_ok, uncurry_apply_pair]
        have hs2_S : s2.val.length = S.val := by rw [hs2_len, hslots_len]
        refine ⟨r, { lb with slots := Array.from_slice lb.slots s2 }, op', rfl, rfl, rfl, rfl,
          hne_val, ?_, rxMeta, _, _, cbRes, bytes1, txSlot', rfl, hrx_slot_get, htx_slot_get, ?_, ?_, ?_, ?_⟩
        · intro k hk
          rw [Array.from_slice_val _ _ hs2_S]
          have := hs2_other k (by simpa [cast_u32_usize] using hk)
          simpa [Array.to_slice] using this
        · simpa [Array.to_slice, cast_u32_usize] using hcb
        · simpa [Array.to_slice, cast_u32_usize] using hr_eq
        · rw [Array.from_slice_val _ _ hs2_S]
          simpa [cast_u32_usize] using htx'
        · simpa [Array.to_slice, cast_u32_usize] using hbytes'
      · have hord' : tx.slot.val < rx.slot.val := by
          have := cast_u32_usize rx.slot; have := cast_u32_usize tx.slot; scalar_tac
        obtain ⟨r, s2, op', cbRes, bytes1, happ, hcb, hr_eq, hs2_len, hs2_other, txSlot', htx', hbytes'⟩ :=
          apply_tx_lt_rx_spec opInst hop (Array.to_slice lb.slots)
            (UScalar.cast .Usize rx.slot) (UScalar.cast .Usize tx.slot) rxMeta ctx.capacity op
            (by simpa [cast_u32_usize] using hord') (by rw [hslots_len, cast_u32_usize]; exact hrx_lt)
            hcap hrx_bound
        simp only [hord, ↓reduceIte, Array.to_slice_mut, happ, bind_ok, uncurry_apply_pair]
        have hs2_S : s2.val.length = S.val := by rw [hs2_len, hslots_len]
        refine ⟨r, { lb with slots := Array.from_slice lb.slots s2 }, op', rfl, rfl, rfl, rfl,
          hne_val, ?_, rxMeta, _, _, cbRes, bytes1, txSlot', rfl, hrx_slot_get, htx_slot_get, ?_, ?_, ?_, ?_⟩
        · intro k hk
          rw [Array.from_slice_val _ _ hs2_S]
          have := hs2_other k (by simpa [cast_u32_usize] using hk)
          simpa [Array.to_slice] using this
        · simpa [Array.to_slice, cast_u32_usize] using hcb
        · simpa [Array.to_slice, cast_u32_usize] using hr_eq
        · rw [Array.from_slice_val _ _ hs2_S]
          simpa [cast_u32_usize] using htx'
        · simpa [Array.to_slice, cast_u32_usize] using hbytes'

end UpCoreTransport
