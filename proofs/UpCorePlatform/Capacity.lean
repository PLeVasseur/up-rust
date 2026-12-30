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
        | none => ok (core.result.Result.Err platform.CapacityFitError.CombinedTextExceedsObjectMax)
        | some s =>
          if s > limit then
            ok (core.result.Result.Err platform.CapacityFitError.CombinedTextExceedsObjectMax)
          else
            do let product ← lift (U64.checked_mul slots stride)
               match product with
               | none => ok (core.result.Result.Err platform.CapacityFitError.ArenaExceedsObjectMax)
               | some bytes =>
                 if bytes > limit then
                   ok (core.result.Result.Err platform.CapacityFitError.ArenaExceedsObjectMax)
                 else ok (core.result.Result.Ok ())) =
      ok (if limit.val < token.val + trace.val then
            core.result.Result.Err platform.CapacityFitError.CombinedTextExceedsObjectMax
          else if limit.val < slots.val * stride.val then
            core.result.Result.Err platform.CapacityFitError.ArenaExceedsObjectMax
          else core.result.Result.Ok ()) := by
  have ha := U64.checked_add_bv_spec token trace
  have hm := U64.checked_mul_bv_spec slots stride
  have lim : limit.val ≤ U64.max := by scalar_tac
  cases a : U64.checked_add token trace with
  | none =>
    rw [a] at ha
    change U64.max < token.val + trace.val at ha
    have h : limit.val < token.val + trace.val := by omega
    simp [h, lift]
  | some s =>
    rw [a] at ha
    simp only [lift, bind_ok, gt_iff_lt, UScalar.lt_equiv, ha.2.1]
    by_cases h : limit.val < token.val + trace.val
    · simp [h]
    · simp only [h, ↓reduceIte]
      cases m : U64.checked_mul slots stride with
      | none =>
        rw [m] at hm
        change U64.max < slots.val * stride.val at hm
        have h' : limit.val < slots.val * stride.val := by omega
        simp [h']
      | some p =>
        rw [m] at hm
        by_cases h' : limit.val < slots.val * stride.val <;> simp [hm.2.1, h']

/-- Exact ordered diagnostic specification for `CapacityProfile::check_fits_on`. -/
def expectedCapacityFit (c : platform.CapacityProfile) (p : platform.TargetProfile) :
    core.result.Result Unit platform.CapacityFitError :=
  let m := (geometry p.width).layout.objectMax
  if c.stack_bytes.val = 0 then .Err .ZeroStackBudget
  else if ¬ ((c.slots.val = 0) ↔ (c.slot_bytes.val = 0)) then .Err .UnpairedSlotDimensions
  else if m < c.token.val then .Err .TokenExceedsObjectMax
  else if m < c.trace.val then .Err .TraceExceedsObjectMax
  else if m < c.slots.val then .Err .SlotsExceedObjectMax
  else if m < c.slot_bytes.val then .Err .SlotBytesExceedObjectMax
  else if m < c.stack_bytes.val then .Err .StackExceedsObjectMax
  else if m < c.listeners.val then .Err .ListenersExceedObjectMax
  else if m < c.waiters.val then .Err .WaitersExceedObjectMax
  else if m < c.token.val + c.trace.val then .Err .CombinedTextExceedsObjectMax
  else if m < c.slots.val * c.slot_bytes.val then .Err .ArenaExceedsObjectMax
  else .Ok ()

/-- Full typed capacity diagnosis: identifies the first violated budget, slot-pairing,
field-bound, combined-text, or arena-extent requirement on `p`. -/
theorem check_fits_on_spec (c : platform.CapacityProfile) (p : platform.TargetProfile) :
    platform.CapacityProfile.impl.check_fits_on c p = ok (expectedCapacityFit c p) := by
  obtain ⟨om, ho, eo⟩ := word_width_object_max_spec p.width
  unfold platform.CapacityProfile.impl.check_fits_on expectedCapacityFit
  simp only [ho, bind_ok, lift, gt_iff_lt, UScalar.lt_equiv, UScalar.eq_equiv, bne_iff_ne, ne_eq,
    cast32, eo, show (0#u32).val = 0 from rfl, decide_eq_decide]
  by_cases h1 : c.stack_bytes.val = 0
  · simp only [h1, ↓reduceIte]
  simp only [h1, ↓reduceIte]
  by_cases h2 : (c.slots.val = 0) ↔ (c.slot_bytes.val = 0)
  · simp only [h2, not_true_eq_false, ↓reduceIte]
    by_cases h3 : (geometry p.width).layout.objectMax < c.token.val
    · simp only [h3, ↓reduceIte]
    simp only [h3, ↓reduceIte]
    by_cases h4 : (geometry p.width).layout.objectMax < c.trace.val
    · simp only [h4, ↓reduceIte]
    simp only [h4, ↓reduceIte]
    by_cases h5 : (geometry p.width).layout.objectMax < c.slots.val
    · simp only [h5, ↓reduceIte]
    simp only [h5, ↓reduceIte]
    by_cases h6 : (geometry p.width).layout.objectMax < c.slot_bytes.val
    · simp only [h6, ↓reduceIte]
    simp only [h6, ↓reduceIte]
    by_cases h7 : (geometry p.width).layout.objectMax < c.stack_bytes.val
    · simp only [h7, ↓reduceIte]
    simp only [h7, ↓reduceIte]
    by_cases h8 : (geometry p.width).layout.objectMax < c.listeners.val
    · simp only [h8, ↓reduceIte]
    simp only [h8, ↓reduceIte]
    by_cases h9 : (geometry p.width).layout.objectMax < c.waiters.val
    · simp only [h9, ↓reduceIte]
    simp only [h9, ↓reduceIte]
    have ha := arena_spec (UScalar.cast .U64 c.token) (UScalar.cast .U64 c.trace)
      (UScalar.cast .U64 c.slots) (UScalar.cast .U64 c.slot_bytes) om
    simp only [lift, bind_ok, gt_iff_lt, UScalar.lt_equiv, cast32, eo] at ha
    convert ha
  · simp only [h2, not_false_eq_true, ↓reduceIte]

theorem check_fits_on_ok_iff_fits_on (c : platform.CapacityProfile) (p : platform.TargetProfile) :
    platform.CapacityProfile.impl.check_fits_on c p = ok (.Ok ()) ↔
      platform.CapacityProfile.impl.fits_on c p = ok true := by
  rw [platform.CapacityProfile.impl.fits_on, check_fits_on_spec, bind_ok]
  cases expectedCapacityFit c p <;> simp [core.result.Result.is_ok]

theorem fits_on_spec (c : platform.CapacityProfile) (p : platform.TargetProfile) :
    platform.CapacityProfile.impl.fits_on c p =
      ok (let m := (geometry p.width).layout.objectMax
          decide (c.stack_bytes.val ≠ 0 ∧ ((c.slots.val = 0) ↔ (c.slot_bytes.val = 0)) ∧
            c.token.val ≤ m ∧ c.trace.val ≤ m ∧ c.slot_bytes.val ≤ m ∧ c.stack_bytes.val ≤ m ∧
            c.listeners.val ≤ m ∧ c.waiters.val ≤ m ∧ c.token.val + c.trace.val ≤ m ∧
            c.slots.val * c.slot_bytes.val ≤ m)) := by
  unfold platform.CapacityProfile.impl.fits_on
  rw [check_fits_on_spec c p, bind_ok]
  unfold expectedCapacityFit
  by_cases h1 : c.stack_bytes.val = 0
  · simp [h1, core.result.Result.is_ok]
  by_cases h2 : (c.slots.val = 0) ↔ (c.slot_bytes.val = 0)
  swap
  · simp [h1, h2, core.result.Result.is_ok]
  by_cases h3 : (geometry p.width).layout.objectMax < c.token.val
  · have hno : ¬ c.token.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, hno, core.result.Result.is_ok]
  by_cases h4 : (geometry p.width).layout.objectMax < c.trace.val
  · have hno : ¬ c.trace.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, hno, core.result.Result.is_ok]
  by_cases h5 : (geometry p.width).layout.objectMax < c.slots.val
  · have hslots_pos : 0 < c.slots.val := by omega
    have hsb_pos : 0 < c.slot_bytes.val := by
      have : c.slot_bytes.val ≠ 0 := fun hz => (by omega : c.slots.val ≠ 0) (h2.mpr hz)
      omega
    have hmul : c.slots.val ≤ c.slots.val * c.slot_bytes.val :=
      Nat.le_mul_of_pos_right c.slots.val hsb_pos
    have hno : ¬ c.slots.val * c.slot_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, hno, core.result.Result.is_ok]
  by_cases h6 : (geometry p.width).layout.objectMax < c.slot_bytes.val
  · have hno : ¬ c.slot_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, hno, core.result.Result.is_ok]
  by_cases h7 : (geometry p.width).layout.objectMax < c.stack_bytes.val
  · have hno : ¬ c.stack_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, hno, core.result.Result.is_ok]
  by_cases h8 : (geometry p.width).layout.objectMax < c.listeners.val
  · have hno : ¬ c.listeners.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, h8, hno, core.result.Result.is_ok]
  by_cases h9 : (geometry p.width).layout.objectMax < c.waiters.val
  · have hno : ¬ c.waiters.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, h8, h9, hno, core.result.Result.is_ok]
  by_cases h10 : (geometry p.width).layout.objectMax < c.token.val + c.trace.val
  · have hno : ¬ c.token.val + c.trace.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, hno, core.result.Result.is_ok]
  by_cases h11 : (geometry p.width).layout.objectMax < c.slots.val * c.slot_bytes.val
  · have hno : ¬ c.slots.val * c.slot_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, hno, core.result.Result.is_ok]
  · simp [h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, core.result.Result.is_ok,
      Nat.le_of_not_lt h3, Nat.le_of_not_lt h4, Nat.le_of_not_lt h6, Nat.le_of_not_lt h7,
      Nat.le_of_not_lt h8, Nat.le_of_not_lt h9, Nat.le_of_not_lt h10, Nat.le_of_not_lt h11]

end UpCorePlatform
