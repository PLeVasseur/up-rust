-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.Arch

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform

namespace UpCorePlatform

/-- An optional fingerprint distinguishes absence from an explicit zero. -/
theorem same_opt_spec (x y : Option U64) : platform.same_opt_u64 x y = ok (decide (x = y)) := by
  cases x <;> cases y <;> simp [platform.same_opt_u64]

/-- `NativeAbiDescriptor::from_layout` admits valid layouts including ZSTs (`SIZE == 0,
INITIALIZED == 0`), deriving `endian` from `L::LITTLE_ENDIAN` and `width` from `local.width`. -/
theorem from_layout_spec {L : Type} (u : wire.UpNativeLayout L) (p : platform.TargetProfile)
    (abi : Option U64) (id gen : U32) (size init al : Usize) (little : Bool)
    (h1 : u.LAYOUT_ID = ok id) (h2 : u.GENERATION = ok gen)
    (h3 : u.SIZE = ok size) (h4 : u.INITIALIZED = ok init)
    (h5 : u.ALIGN = ok al) (h6 : u.LITTLE_ENDIAN = ok little) :
    platform.NativeAbiDescriptor.impl.from_layout u p abi =
      ok (if id.val ≠ 0 ∧ gen.val ≠ 0 ∧ size.val < 2^32 ∧ init.val < 2^32 ∧
          init.val = size.val ∧ al.val < 2^32 ∧ isPow2 al.val ∧ size.val % al.val = 0 ∧
          abi ≠ some 0#u64 then
        some ⟨id, gen, UScalar.cast .U32 size, UScalar.cast .U32 init, UScalar.cast .U32 al,
          (if little then .Little else .Big), p.width, abi⟩ else none) := by
  unfold platform.NativeAbiDescriptor.impl.from_layout
  simp only [h1, h2, h3, h4, h5, h6, bind_ok, UScalar.eq_equiv, show (0#u32).val = 0 from rfl]
  by_cases hid : id.val = 0
  · simp [hid]
  simp only [hid, ↓reduceIte]
  by_cases hgen : gen.val = 0
  · simp [hgen]
  simp only [hgen, ↓reduceIte, (usize_to_u32_spec size).1, bind_ok]
  by_cases hs : size.val < 2^32
  · simp only [hs, ↓reduceIte, (usize_to_u32_spec init).1, bind_ok]
    by_cases hi : init.val < 2^32
    · have hszv := (usize_to_u32_spec size).2 hs
      have hinv := (usize_to_u32_spec init).2 hi
      simp only [hi, ↓reduceIte, bne_iff_ne, ne_eq, UScalar.eq_equiv, hszv, hinv]
      by_cases heq : init.val = size.val
      swap
      · simp [heq]
      simp only [heq, not_true_eq_false, ↓reduceIte, (usize_to_u32_spec al).1, bind_ok]
      by_cases ha : al.val < 2^32
      · have halv := (usize_to_u32_spec al).2 ha
        simp only [ha, ↓reduceIte, (power_of_two_new_spec (UScalar.cast .U32 al)).1, halv, bind_ok]
        by_cases hp : isPow2 al.val = true
        · have hwf : PowerOfTwoWf (UScalar.cast .U32 al) :=
            (power_of_two_new_spec (UScalar.cast .U32 al)).2.mp (by rw [halv]; exact hp)
          obtain ⟨k, _, hk⟩ := hwf
          have hmask : (core.num.U32.wrapping_sub (UScalar.cast .U32 al) 1#u32).val =
              (UScalar.cast .U32 al).val - 1 := by
            rw [sub32 _ _ (by rw [hk]; change 0 < 2^k; positivity)]; rfl
          have hmod : (UScalar.cast .U32 size &&&
              core.num.U32.wrapping_sub (UScalar.cast .U32 al) 1#u32).val = size.val % al.val := by
            rw [UScalar.val_and, hmask, hszv, hk, Nat.and_two_pow_sub_one_eq_mod, ← hk, halv]
          simp only [hp, ↓reduceIte, alignment_bytes_spec, lift, bind_ok, hmod,
            show (0#u32).val = 0 from rfl]
          by_cases hdiv : size.val % al.val = 0
          swap
          · simp [hdiv]
          simp only [hdiv, not_true_eq_false, ↓reduceIte, same_opt_spec, bind_ok, decide_eq_true_eq]
          by_cases habi : abi = some 0#u64
          · simp [habi]
          · simp only [hid, hgen, habi, not_false_eq_true, ↓reduceIte, and_true,
              platform.Endian.impl.from_little_endian]
            cases little <;> simp
        · simp only [hp, Bool.false_eq_true, ↓reduceIte, false_and, and_false]
      · simp only [ha, ↓reduceIte, false_and, and_false]
    · simp only [hi, ↓reduceIte, false_and, and_false]
  · simp only [hs, ↓reduceIte, false_and, and_false]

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

end UpCorePlatform
