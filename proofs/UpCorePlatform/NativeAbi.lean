-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.Arch

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform

namespace UpCorePlatform

/-- An optional fingerprint distinguishes absence from an explicit zero. -/
theorem same_opt_spec (x y : Option U64) : platform.same_opt_u64 x y = ok (decide (x = y)) := by
  cases x <;> cases y <;> simp [platform.same_opt_u64]

theorem ifRight (p : Prop) [Decidable p] (b : Bool) :
    (if p then ok b else ok false) = ok (decide p && b) := by by_cases h : p <;> simp [h]

/-- This is the descriptor and slot check (admitting ZSTs with `size_bytes = 0,
initialized_bytes = 0`). Registry uniqueness and field offsets are obligations of the
installation, outside this value-level operation. -/
theorem admits_on_spec (d : platform.NativeAbiDescriptor) (p : platform.TargetProfile)
    (len : U64) (slot cap : platform.PowerOfTwoAlign) (ha : PowerOfTwoWf d.align) :
    platform.NativeAbiDescriptor.impl.admits_on d p len slot cap =
      ok (decide (d.layout_id.val ≠ 0 ∧ d.generation.val ≠ 0 ∧
        d.initialized_bytes.val = d.size_bytes.val ∧ d.size_bytes.val % (d.align : U32).val = 0 ∧
        d.size_bytes.val ≤ len.val ∧ d.size_bytes.val ≤ (geometry p.width).layout.objectMax ∧
        absWidth d.width = absWidth p.width ∧ absEndian d.endian = absEndian p.endian ∧
        (d.align : U32).val ≤ (geometry p.width).alignmentMax ∧
        (d.align : U32).val ≤ (slot : U32).val ∧ (d.align : U32).val ≤ (cap : U32).val ∧
        d.native_abi ≠ some 0#u64)) := by
  obtain ⟨k, _, hk⟩ := ha
  obtain ⟨om, ho, eo⟩ := word_width_object_max_spec p.width
  obtain ⟨am, hm, em⟩ := word_width_alignment_max_spec p.width
  have mask : (core.num.U32.wrapping_sub d.align 1#u32).val = (d.align : U32).val - 1 := by
    rw [sub32 _ _ (by rw [hk]; change 0 < 2^k; positivity)]; rfl
  unfold platform.NativeAbiDescriptor.impl.admits_on
  simp only [alignment_bytes_spec, lift, bind_ok, ho, hm, width_same, endian_same, same_opt_spec,
    bne_iff_ne, decide_eq_true_eq, gt_iff_lt, UScalar.lt_equiv, UScalar.eq_equiv, UScalar.val_and,
    mask, cast32, eo, em, hk, Nat.and_two_pow_sub_one_eq_mod, show (0#u32).val = 0 from rfl, ne_eq]
  by_cases h1 : d.layout_id.val = 0
  · simp [h1]
  by_cases h2 : d.generation.val = 0
  · simp [h1, h2]
  by_cases h4 : d.initialized_bytes.val = d.size_bytes.val
  swap
  · simp [h1, h2, h4]
  by_cases h5 : d.size_bytes.val % 2 ^ k = 0
  swap
  · simp [h1, h2, h4, h5]
  by_cases h7 : len.val < d.size_bytes.val
  · have hno : ¬ d.size_bytes.val ≤ len.val := by omega
    simp [h1, h2, h4, h5, h7, hno]
  by_cases h8 : (geometry p.width).layout.objectMax < d.size_bytes.val
  · have hno : ¬ d.size_bytes.val ≤ (geometry p.width).layout.objectMax := by omega
    simp [h1, h2, h4, h5, h7, h8, hno]
  by_cases h9 : absWidth d.width = absWidth p.width
  swap
  · simp [h1, h2, h4, h5, h7, h8, h9]
  by_cases h10 : absEndian d.endian = absEndian p.endian
  swap
  · simp [h1, h2, h4, h5, h7, h8, h9, h10]
  by_cases h11 : (geometry p.width).alignmentMax < 2 ^ k
  · have hno : ¬ 2 ^ k ≤ (geometry p.width).alignmentMax := by omega
    simp [h1, h2, h4, h5, h7, h8, h9, h10, h11, hno]
  by_cases h12 : (slot : U32).val < 2 ^ k
  · have hno : ¬ 2 ^ k ≤ (slot : U32).val := by omega
    simp [h1, h2, h4, h5, h7, h8, h9, h10, h11, h12, hno]
  by_cases h13 : (cap : U32).val < 2 ^ k
  · have hno : ¬ 2 ^ k ≤ (cap : U32).val := by omega
    simp [h1, h2, h4, h5, h7, h8, h9, h10, h11, h12, h13, hno]
  by_cases h14 : d.native_abi = some 0#u64
  · simp [h1, h2, h4, h5, h7, h8, h9, h10, h11, h12, h13, h14]
  · simp [h1, h2, h4, h5, h7, h8, h9, h10, h11, h12, h13, h14,
      Nat.le_of_not_lt h7, Nat.le_of_not_lt h8, Nat.le_of_not_lt h11, Nat.le_of_not_lt h12,
      Nat.le_of_not_lt h13]

theorem agrees_spec (x y : platform.NativeAbiDescriptor) :
    platform.NativeAbiDescriptor.impl.agrees x y = ok (decide
      (x.layout_id = y.layout_id ∧ x.generation = y.generation ∧ x.size_bytes = y.size_bytes ∧
       x.initialized_bytes = y.initialized_bytes ∧ (x.align : U32) = (y.align : U32) ∧
       absEndian x.endian = absEndian y.endian ∧ absWidth x.width = absWidth y.width ∧
       x.native_abi = y.native_abi)) := by
  simp only [platform.NativeAbiDescriptor.impl.agrees, alignment_bytes_spec, bind_ok,
    endian_same, width_same, same_opt_spec, decide_eq_true_eq, ifRight]
  rw [ok.injEq, Bool.eq_iff_iff]
  simp only [Bool.and_eq_true, decide_eq_true_eq]

theorem agrees_iff (x y : platform.NativeAbiDescriptor) :
    platform.NativeAbiDescriptor.impl.agrees x y = ok true ↔ x = y := by
  have w : ∀ a b, absWidth a = absWidth b ↔ a = b := by
    intro a b; cases a <;> cases b <;> simp [absWidth]
  have e : ∀ a b, absEndian a = absEndian b ↔ a = b := by
    intro a b; cases a <;> cases b <;> simp [absEndian]
  cases x; cases y
  simp [agrees_spec, w, e]

theorem agreement_equivalence :
    Equivalence (fun a b => platform.NativeAbiDescriptor.impl.agrees a b = ok true) := by
  constructor <;> simp only [agrees_iff] <;> intros <;> subst_vars <;> trivial

theorem native_abi_descriptor_clone_spec (d : platform.NativeAbiDescriptor) :
    platform.NativeAbiDescriptor.Insts.CoreCloneClone.clone d = ok d := rfl

end UpCorePlatform
