-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.NativeAbi

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform

namespace UpCorePlatform

/-- The two widened operations are still checked. Exceeding the machine bound
also exceeds either target's single-object limit. -/
theorem arena_spec (token trace slots stride limit : U64) :
    (do let sum ← lift (U64.checked_add token trace)
        match sum with
        | none => ok false
        | some s =>
          if s > limit then
            ok false
          else
            do let product ← lift (U64.checked_mul slots stride)
               match product with
               | none => ok false
               | some bytes => ok (bytes <= limit)) =
      ok (decide (token.val + trace.val ≤ limit.val ∧ slots.val * stride.val ≤ limit.val)) := by
  have ha := U64.checked_add_bv_spec token trace
  have hm := U64.checked_mul_bv_spec slots stride
  have lim : limit.val ≤ U64.max := by scalar_tac
  cases a : U64.checked_add token trace with
  | none =>
    rw [a] at ha
    change U64.max < token.val + trace.val at ha
    have h : ¬ token.val + trace.val ≤ limit.val := by omega
    simp [h, lift]
  | some s =>
    rw [a] at ha
    simp only [lift, bind_ok, gt_iff_lt, UScalar.lt_equiv, UScalar.le_equiv, ha.2.1]
    by_cases h : limit.val < token.val + trace.val
    · have hno : ¬ token.val + trace.val ≤ limit.val := by omega
      simp [h, hno]
    · have hok : token.val + trace.val ≤ limit.val := by omega
      simp only [h, hok, true_and, ↓reduceIte]
      cases m : U64.checked_mul slots stride with
      | none =>
        rw [m] at hm
        change U64.max < slots.val * stride.val at hm
        have h' : ¬ slots.val * stride.val ≤ limit.val := by omega
        simp [h']
      | some p =>
        rw [m] at hm
        simp [hm.2.1]

theorem fits_on_spec (c : platform.CapacityProfile) (p : platform.TargetProfile) :
    platform.CapacityProfile.impl.fits_on c p =
      ok (let m := (geometry p.width).layout.objectMax
          decide (c.stack_bytes.val ≠ 0 ∧ ((c.slots.val = 0) ↔ (c.slot_bytes.val = 0)) ∧
            c.token.val ≤ m ∧ c.trace.val ≤ m ∧ c.slot_bytes.val ≤ m ∧ c.stack_bytes.val ≤ m ∧
            c.listeners.val ≤ m ∧ c.waiters.val ≤ m ∧ c.token.val + c.trace.val ≤ m ∧
            c.slots.val * c.slot_bytes.val ≤ m)) := by
  obtain ⟨om, ho, eo⟩ := word_width_object_max_spec p.width
  unfold platform.CapacityProfile.impl.fits_on
  simp only [ho, bind_ok, lift, gt_iff_lt, UScalar.lt_equiv, UScalar.eq_equiv, bne_iff_ne, ne_eq,
    cast32, eo, show (0#u32).val = 0 from rfl, decide_eq_decide]
  by_cases h1 : c.stack_bytes.val = 0
  · simp [h1]
  by_cases h2 : (c.slots.val = 0) ↔ (c.slot_bytes.val = 0)
  swap
  · simp [h1, h2]
  by_cases h3 : (geometry p.width).layout.objectMax < c.token.val
  · have hno : ¬ c.token.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, hno]
  by_cases h4 : (geometry p.width).layout.objectMax < c.trace.val
  · have hno : ¬ c.trace.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, hno]
  by_cases h5 : (geometry p.width).layout.objectMax < c.slots.val
  · have hslots_pos : 0 < c.slots.val := by omega
    have hsb_pos : 0 < c.slot_bytes.val := by
      have : c.slot_bytes.val ≠ 0 := fun hz => (by omega : c.slots.val ≠ 0) (h2.mpr hz)
      omega
    have hmul : c.slots.val ≤ c.slots.val * c.slot_bytes.val :=
      Nat.le_mul_of_pos_right c.slots.val hsb_pos
    have hno : ¬ c.slots.val * c.slot_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, hno]
  by_cases h6 : (geometry p.width).layout.objectMax < c.slot_bytes.val
  · have hno : ¬ c.slot_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, hno]
  by_cases h7 : (geometry p.width).layout.objectMax < c.stack_bytes.val
  · have hno : ¬ c.stack_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, hno]
  by_cases h8 : (geometry p.width).layout.objectMax < c.listeners.val
  · have hno : ¬ c.listeners.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, h8, hno]
  by_cases h9 : (geometry p.width).layout.objectMax < c.waiters.val
  · have hno : ¬ c.waiters.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, h8, h9, hno]
  simp only [h1, h2, h3, h4, h5, h6, h7, h8, h9, not_false_eq_true, not_true_eq_false, ↓reduceIte,
    Nat.le_of_not_lt h3, Nat.le_of_not_lt h4, Nat.le_of_not_lt h6, Nat.le_of_not_lt h7,
    Nat.le_of_not_lt h8, Nat.le_of_not_lt h9, true_and, UScalar.le_equiv, eo]
  have ha := arena_spec (UScalar.cast .U64 c.token) (UScalar.cast .U64 c.trace)
    (UScalar.cast .U64 c.slots) (UScalar.cast .U64 c.slot_bytes) om
  simp only [lift, bind_ok, gt_iff_lt, UScalar.lt_equiv, UScalar.le_equiv, cast32, eo] at ha
  exact ha

theorem capacity_profile_clone_spec (c : platform.CapacityProfile) :
    platform.CapacityProfile.Insts.CoreCloneClone.clone c = ok c := rfl

end UpCorePlatform
