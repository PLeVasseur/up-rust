-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.Common

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform UPProtocol.Proof.Platform.AeneasBridge

namespace UpCorePlatform

theorem u32_to_usize_spec (n : U32) :
    ∃ r, platform.u32_to_usize n = ok r ∧ r.val = n.val := ⟨_, rfl, castToIndex n⟩

theorem usize_to_u64_spec (n : Usize) :
    ∃ r, platform.usize_to_u64 n = ok r ∧ r.val = n.val := ⟨_, rfl, castIndex n⟩

theorem usize_to_u32_spec (n : Usize) :
    platform.usize_to_u32 n = ok (if n.val < 2^32 then some (UScalar.cast .U32 n) else none) ∧
      (n.val < 2^32 → (UScalar.cast .U32 n).val = n.val) := by
  constructor
  · simp only [platform.usize_to_u32, UScalar.le_equiv, lift, bind_ok,
      show (4294967295#usize).val = 4294967295 from rfl]
    split_ifs <;> first | rfl | omega
  · intro h
    rw [UScalar.cast_val_eq]
    exact Nat.mod_eq_of_lt h

theorem u64_to_usize_spec (t : TargetParams) (h : Matches t UScalarTy.Usize.numBits) (n : U64) :
    ∃ r, platform.u64_to_usize n = ok r ∧
      r.map UScalar.val = (if n.val ≤ t.addressMax then some n.val else none) := by
  have hm := address_of_matches t h
  have hc : (UScalar.cast .Usize n).val = n.val % (Usize.max + 1) := by
    rw [UScalar.cast_val_eq, UpCoreStatusHex.usize_max_eq, UScalar.size_def]
  simp only [platform.u64_to_usize, lift, bind_ok, UScalar.eq_equiv, castIndex, hc]
  by_cases hn : n.val ≤ t.addressMax
  · have hx := Nat.mod_eq_of_lt (show n.val < Usize.max + 1 by omega)
    exact ⟨some (UScalar.cast .Usize n), by simp [hx], by simp only [Option.map_some, hc, hx, hn, ↓reduceIte]⟩
  · have hx := Nat.mod_lt n.val (show 0 < Usize.max + 1 by omega)
    have ne : n.val % (Usize.max + 1) ≠ n.val := by omega
    exact ⟨none, by simp [ne], by simp [hn]⟩

/-- A placement requires a non-null pointer even when the byte count is zero.
The exclusive end can be exactly one beyond the last address. -/
theorem extent_fits_spec (w : platform.WordWidth) (base bytes : U64) :
    platform.extent_fits w base bytes = ok (fitsObject (geometry w) base.val bytes.val) := by
  obtain ⟨am, ha, ea⟩ := word_width_address_max_spec w
  obtain ⟨om, ho, eo⟩ := word_width_object_max_spec w
  have lim : (geometry w).layout.addressLimit = am.val + 1 := by rw [ea]; cases w <;> rfl
  simp only [platform.extent_fits, ha, ho, bind_ok, lift, fitsObject, ← ea, ← eo, lim,
    UScalar.eq_equiv, gt_iff_lt, UScalar.lt_equiv, show (0#u64).val = 0 from rfl]
  split_ifs
  · simp [*]
  · rw [ok.injEq, Bool.eq_iff_iff]; simp; omega
  · rw [ok.injEq, Bool.eq_iff_iff]; simp; omega
  · rw [ok.injEq, Bool.eq_iff_iff]; simp; omega
  · rw [ok.injEq, Bool.eq_iff_iff, decide_eq_true_eq, decide_eq_true_eq, UScalar.le_equiv]
    rw [sub64 bytes 1#u64 (by change 1 ≤ bytes.val; omega), sub64 am base (by omega)]
    change (bytes.val - 1 ≤ am.val - base.val) ↔ _
    omega

/-- The width and installation are premises, independent of the machine running Lean. -/
theorem extent_tierB (t : TargetParams) (h : Matches t UScalarTy.Usize.numBits)
    (w : platform.WordWidth) (hw : absWidth w = t.width) :
    TierB t UScalarTy.Usize.numBits t
      (fun r : U64 × U64 => fun i : Nat × Nat => r.1.val = i.1 ∧ r.2.val = i.2)
      (fun r => platform.extent_fits w r.1 r.2) (fun cfg i => ok (fitsObject cfg i.1 i.2)) := by
  refine ⟨h, rfl, ⟨(1#u64, 0#u64), (1, 0), rfl, rfl⟩, ?_⟩
  rintro ⟨x,y⟩ ⟨a,b⟩ ⟨rfl,rfl⟩
  rw [extent_fits_spec]
  simp only [fitsObject, TargetParams.addressMax, TargetParams.layout, geometry, hw]
  rfl

theorem pow2_characterization (n : Nat) (hn : n < 2^32) :
    isPow2 n = true ↔ ∃ k < 32, n = 2^k := by
  simp only [isPow2, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq]
  constructor
  · rintro ⟨pos, mask⟩
    have h := Nat.log2_self_le (Nat.ne_of_gt pos)
    have u : n < 2^n.log2 * 2 := by rw [← Nat.pow_succ]; exact Nat.lt_log2_self
    refine ⟨n.log2, (Nat.pow_lt_pow_iff_right (by decide : 1 < 2)).mp (by omega), ?_⟩
    by_contra ne
    have bit : (n-1).testBit n.log2 = true := by
      have hd : (n-1) / 2^n.log2 = 1 := by
        apply Nat.div_eq_of_lt_le <;> simp <;> omega
      simp [Nat.testBit, Nat.shiftRight_eq_div_pow, hd]
    have hm := congrArg (fun m => Nat.testBit m n.log2) mask
    simp [Nat.testBit_and, Nat.testBit_log2 (Nat.ne_of_gt pos), bit] at hm
  · rintro ⟨k, _, rfl⟩
    exact ⟨by positivity, by rw [Nat.and_two_pow_sub_one_eq_mod, Nat.mod_self]⟩

theorem power_of_two_new_spec (n : U32) :
    platform.PowerOfTwoAlign.impl.new n = ok (if isPow2 n.val then some n else none) ∧
      (isPow2 n.val = true ↔ PowerOfTwoWf n) := by
  refine ⟨?_, pow2_characterization n.val n.hBounds⟩
  simp only [platform.PowerOfTwoAlign.impl.new, lift, bind_ok, bne_iff_ne,
    UScalar.eq_equiv, show (0#u32).val = 0 from rfl, isPow2, Bool.and_eq_true,
    decide_eq_true_eq, beq_iff_eq]
  by_cases h : n.val = 0
  · simp [h]
  · rw [UScalar.val_and, sub32 _ _ (by change 1 ≤ n.val; omega)]
    simp [h, Nat.pos_of_ne_zero h]
    split <;> rfl

theorem alignment_bytes_spec (a : platform.PowerOfTwoAlign) :
    platform.PowerOfTwoAlign.impl.bytes a = ok (a : U32) := rfl

theorem sum_is_aligned_u64_eq_mod (a : platform.PowerOfTwoAlign) (ha : PowerOfTwoWf a)
    (x y : U64) : platform.PowerOfTwoAlign.impl.sum_is_aligned_u64 a x y =
      ok (decide ((x.val + y.val) % (a : U32).val = 0)) := by
  obtain ⟨k, hk, he⟩ := ha
  have pos : 0 < 2^k := by positivity
  have m : (core.num.U64.wrapping_sub (UScalar.cast .U64 (a : U32)) 1#u64).val = 2^k - 1 := by
    rw [sub64 _ _ (by rw [cast32, he]; exact pos), cast32, he]; rfl
  have bound : 2^k < 2^32 := Nat.pow_lt_pow_right (by decide) hk
  have sm : x.val % 2^k + y.val % 2^k < UScalar.size .U64 := by
    have := Nat.mod_lt x.val pos
    have := Nat.mod_lt y.val pos
    rw [UScalar.size_def, UScalarTy.U64_numBits_eq]
    omega
  simp only [platform.PowerOfTwoAlign.impl.sum_is_aligned_u64, lift, bind_ok, UScalar.eq_equiv,
    UScalar.val_and, core.num.U64.wrapping_add_val_eq, m, he, Nat.and_two_pow_sub_one_eq_mod,
    Nat.mod_eq_of_lt sm, ← Nat.add_mod, show (0#u64).val = 0 from rfl]

/-- Round to a multiple by clearing the low bits of the checked sum. -/
def rounded (n a limit : Nat) : Option Nat :=
  if n + (a - 1) ≤ limit then some (n + (a - 1) - (n + (a - 1)) % a) else none

theorem rounded_exact {n a limit r : Nat} (pos : 0 < a)
    (h : rounded n a limit = some r) :
    n ≤ r ∧ r < n + a ∧ r ≤ limit ∧ r % a = 0 := by
  unfold rounded at h
  split at h
  · have hm := Nat.mod_lt (n + (a-1)) pos
    have he := Nat.mod_le (n + (a-1)) a
    rw [← Option.some.inj h]
    refine ⟨by omega, by omega, by omega, ?_⟩
    have eq := Nat.mod_add_div (n + (a-1)) a
    rw [show n + (a-1) - (n + (a-1)) % a = a * ((n + (a-1)) / a) by omega,
      Nat.mul_mod_right]
  · contradiction

theorem round_up_u64_spec (a : platform.PowerOfTwoAlign) (ha : PowerOfTwoWf a) (n : U64) :
    ∃ r, platform.PowerOfTwoAlign.impl.round_up_u64 a n = ok r ∧
      r.map UScalar.val = rounded n.val (a : U32).val U64.max := by
  obtain ⟨k, _, he⟩ := ha
  have pos : 0 < 2^k := by positivity
  let mask := core.num.U64.wrapping_sub (UScalar.cast .U64 (a : U32)) 1#u64
  have hm : mask.val = 2^k - 1 := by
    unfold mask
    rw [sub64 _ _ (by rw [cast32, he]; exact pos), cast32, he]; rfl
  have h := U64.checked_add_bv_spec n mask
  simp only [platform.PowerOfTwoAlign.impl.round_up_u64, lift, bind_ok, he, rounded]
  cases hc : U64.checked_add n mask with
  | none =>
    rw [hc] at h
    change U64.max < n.val + mask.val at h
    rw [hm] at h
    refine ⟨none, ?_, by simp [Nat.not_le.mpr h]⟩
    rfl
  | some z =>
    rw [hc] at h
    simp only [hm] at h
    have le : (z &&& mask).val ≤ z.val := by
      rw [UScalar.val_and, hm, Nat.and_two_pow_sub_one_eq_mod]
      exact Nat.mod_le _ _
    refine ⟨some (core.num.U64.wrapping_sub z (z &&& mask)), ?_, ?_⟩
    · rfl
    · simp only [Option.map_some, sub64 _ _ le, UScalar.val_and, hm, Nat.and_two_pow_sub_one_eq_mod,
        h.1, h.2.1, ↓reduceIte]

theorem round_up_usize_spec (a : platform.PowerOfTwoAlign) (ha : PowerOfTwoWf a) (n : Usize) :
    ∃ r, platform.PowerOfTwoAlign.impl.round_up_usize a n = ok r ∧
      r.map UScalar.val = rounded n.val (a : U32).val Usize.max := by
  obtain ⟨k, _, he⟩ := ha
  have pos : 0 < 2^k := by positivity
  let mask := UScalar.cast .Usize (core.num.U32.wrapping_sub (a : U32) 1#u32)
  have hm : mask.val = 2^k - 1 := by
    unfold mask
    rw [castToIndex, sub32 _ _ (by rw [he]; exact pos), he]; rfl
  have h := Usize.checked_add_bv_spec n mask
  simp only [platform.PowerOfTwoAlign.impl.round_up_usize, platform.u32_to_usize, lift, bind_ok, he, rounded]
  cases hc : Usize.checked_add n mask with
  | none =>
    rw [hc] at h
    change Usize.max < n.val + mask.val at h
    rw [hm] at h
    refine ⟨none, ?_, by simp [Nat.not_le.mpr h]⟩
    rfl
  | some z =>
    rw [hc] at h
    simp only [hm] at h
    have le : (z &&& mask).val ≤ z.val := by
      rw [UScalar.val_and, hm, Nat.and_two_pow_sub_one_eq_mod]
      exact Nat.mod_le _ _
    refine ⟨some (core.num.Usize.wrapping_sub z (z &&& mask)), ?_, ?_⟩
    · rfl
    · simp only [Option.map_some, subIndex _ _ le, UScalar.val_and, hm, Nat.and_two_pow_sub_one_eq_mod,
        h.1, h.2.1, ↓reduceIte]

/-- The mask calculation and the spec's padding formula choose the same multiple.
The power-of-two modulus is a multiple of the alignment, so the checked sum
overflows exactly when the aligned result exceeds the last address. -/
theorem rounded_eq (n a m : Nat) (pos : 0 < a) (divides : a ∣ m + 1) :
    rounded n a m =
      (let result := n + (a - n % a) % a
       if result ≤ m then some result else none) := by
  let r := n + (a - n % a) % a
  have hn : n ≤ r := Nat.le_add_right _ _
  have hr : r < n + a := Nat.add_lt_add_left (Nat.mod_lt _ pos) n
  have hm : r % a = 0 := by
    unfold r
    rw [Nat.add_mod, Nat.mod_mod, Nat.add_mod_mod, Nat.add_sub_of_le (Nat.mod_lt n pos).le,
      Nat.mod_self]
  have diff : n + (a-1) - r < a := by omega
  have hd : (n + (a-1)) % a = n + (a-1) - r := by
    conv => lhs; rw [show n + (a-1) = r + (n + (a-1) - r) by omega]
    rw [Nat.add_mod, hm, Nat.zero_add, Nat.mod_mod, Nat.mod_eq_of_lt diff]
  have fit : r ≤ m ↔ n + (a-1) ≤ m := by
    constructor
    · intro le
      have step : a ∣ m + 1 - r := Nat.dvd_sub divides (Nat.dvd_of_mod_eq_zero hm)
      have ha := Nat.le_of_dvd (by omega : 0 < m + 1 - r) step
      omega
    · omega
  unfold rounded
  change _ = if r ≤ m then some r else none
  simp only [fit, hd, show n + (a-1) - (n + (a-1) - r) = r by omega]

/-- Given an actual route grant, matching index width recovers the pinned
rounding operation, including its upper-bound refusal. -/
theorem round_up_on_spec (t : TargetParams) (ht : Matches t UScalarTy.Usize.numBits)
    (a : U32) (ha : isPow2 a.val = true) (grant : Nat)
    (allowed : a.val ≤ min t.routeAlignMax (min grant t.alignmentMax)) (n : Usize) :
    ∃ r, platform.PowerOfTwoAlign.impl.round_up_usize a n = ok r ∧
      r.map UScalar.val = roundUp? t n.val a.val grant := by
  have wf := (power_of_two_new_spec a).2.mp ha
  obtain ⟨r, h, eq⟩ := round_up_usize_spec a wf n
  refine ⟨r, h, ?_⟩
  obtain ⟨k, hk, he⟩ := wf
  have pos : 0 < a.val := by rw [he]; positivity
  have divides : a.val ∣ t.addressMax + 1 := by
    rw [he, ← address_of_matches t ht, UpCoreStatusHex.usize_max_eq, UScalar.size_def]
    apply Nat.pow_dvd_pow
    rw [UScalarTy.Usize_numBits_eq]
    rcases System.Platform.numBits_eq with h | h <;> omega
  rw [eq, address_of_matches t ht, rounded_eq _ _ _ pos divides]
  simp only [roundUp?, ha, allowed, decide_true, Bool.and_self, ↓reduceIte]

theorem word_width_clone_spec (w : platform.WordWidth) :
    platform.WordWidth.Insts.CoreCloneClone.clone w = ok w := rfl

theorem endian_clone_spec (e : platform.Endian) :
    platform.Endian.Insts.CoreCloneClone.clone e = ok e := rfl

theorem target_profile_clone_spec (p : platform.TargetProfile) :
    platform.TargetProfile.Insts.CoreCloneClone.clone p = ok p := rfl

theorem power_of_two_align_clone_spec (a : platform.PowerOfTwoAlign) :
    platform.PowerOfTwoAlign.Insts.CoreCloneClone.clone a = ok a := rfl

end UpCorePlatform
