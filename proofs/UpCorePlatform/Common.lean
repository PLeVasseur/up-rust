-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Common
import UPProtocol.Proof.Platform.AeneasBridge

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform
open UPProtocol.Proof.Platform.AeneasBridge

namespace UpCorePlatform

def absWidth : platform.WordWidth → WordWidth
  | .Bits32 => .bits32
  | .Bits64 => .bits64

def absEndian : platform.Endian → Endian
  | .Little => .littleEndian
  | .Big => .bigEndian

/-- The arithmetic fragment needs no capabilities, page size or stack grant. -/
def geometry (w : platform.WordWidth) : TargetParams :=
  ⟨absWidth w, .littleEndian, none, none, 0, false, false, 0⟩

def PowerOfTwoWf (a : platform.PowerOfTwoAlign) : Prop :=
  ∃ k < 32, (a : U32).val = 2 ^ k

theorem address_of_matches (t : TargetParams) (h : Matches t UScalarTy.Usize.numBits) :
    Usize.max = t.addressMax := by
  rw [Usize.max_def, Usize.numBits_def]
  exact usize_max_eq_of_matches t h

theorem cast32 (x : U32) : (UScalar.cast .U64 x).val = x.val := by
  apply UScalar.cast_val_mod_pow_greater_numBits_eq
  simp

theorem castIndex (x : Usize) : (UScalar.cast .U64 x).val = x.val := by
  apply UScalar.cast_val_mod_pow_greater_numBits_eq
  simp

theorem castToIndex (x : U32) : (UScalar.cast .Usize x).val = x.val := by
  apply UScalar.cast_val_mod_pow_greater_numBits_eq
  simp

theorem sub_mod (a b m : Nat) (h : b ≤ a) (ha : a < m) :
    (a + (m - b)) % m = a - b := by
  rw [show a + (m - b) = a - b + m by omega, Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]

theorem sub64 (a b : U64) (h : b.val ≤ a.val) :
    (core.num.U64.wrapping_sub a b).val = a.val - b.val := by
  rw [core.num.U64.wrapping_sub_val_eq, UScalar.size_def]
  exact sub_mod _ _ _ h a.hBounds

theorem sub32 (a b : U32) (h : b.val ≤ a.val) :
    (core.num.U32.wrapping_sub a b).val = a.val - b.val := by
  rw [core.num.U32.wrapping_sub_val_eq, UScalar.size_def]
  exact sub_mod _ _ _ h a.hBounds

theorem subIndex (a b : Usize) (h : b.val ≤ a.val) :
    (core.num.Usize.wrapping_sub a b).val = a.val - b.val := by
  rw [core.num.Usize.wrapping_sub_val_eq, UScalar.size_def]
  exact sub_mod _ _ _ h a.hBounds

theorem width_same (a b : platform.WordWidth) :
    platform.WordWidth.impl.same a b = ok (decide (absWidth a = absWidth b)) := by
  cases a <;> cases b <;> rfl

theorem endian_same (a b : platform.Endian) :
    platform.Endian.impl.same a b = ok (decide (absEndian a = absEndian b)) := by
  cases a <;> cases b <;> rfl

theorem word_width_bits_spec (w : platform.WordWidth) :
    ∃ r, platform.WordWidth.impl.bits w = ok r ∧ r.val = (absWidth w).bits := by
  cases w <;> exact ⟨_, rfl, rfl⟩

theorem word_width_address_max_spec (w : platform.WordWidth) :
    ∃ r, platform.WordWidth.impl.address_max w = ok r ∧ r.val = (geometry w).addressMax := by
  cases w <;> exact ⟨_, rfl, rfl⟩

theorem word_width_object_max_spec (w : platform.WordWidth) :
    ∃ r, platform.WordWidth.impl.object_max w = ok r ∧ r.val = (geometry w).layout.objectMax := by
  cases w <;> exact ⟨_, rfl, rfl⟩

theorem word_width_alignment_max_spec (w : platform.WordWidth) :
    ∃ r, platform.WordWidth.impl.alignment_max w = ok r ∧ r.val = (geometry w).alignmentMax := by
  cases w <;> exact ⟨_, rfl, rfl⟩

theorem endian_from_spec (b : Bool) :
    ∃ e, platform.Endian.impl.from_little_endian b = ok e ∧
      absEndian e = (if b then Endian.littleEndian else Endian.bigEndian) := by
  cases b <;> exact ⟨_, rfl, rfl⟩

theorem endian_is_little_spec (e : platform.Endian) :
    platform.Endian.impl.is_little e = ok (decide (absEndian e = .littleEndian)) := by
  cases e <;> rfl

theorem power_of_two_align_one_spec :
    platform.PowerOfTwoAlign.impl.ONE = 1#u32 ∧ PowerOfTwoWf platform.PowerOfTwoAlign.impl.ONE := by
  refine ⟨by simp [platform.PowerOfTwoAlign.impl.ONE], ⟨0, by decide, ?_⟩⟩
  simp [platform.PowerOfTwoAlign.impl.ONE]

end UpCorePlatform
