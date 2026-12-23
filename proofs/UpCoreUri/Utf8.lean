-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Common

/-!
# Strict UTF-8 validation refinement (`is_valid_utf8` ↔ `ByteArray.IsValidUTF8`)
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

theorem wrapping_add_usize_val (a b : Usize) (h : a.val + b.val ≤ Usize.max) :
    (core.num.Usize.wrapping_add a b).val = a.val + b.val := by
  have hlt : a.val + b.val < Usize.size := by scalar_tac
  simp [core.num.Usize.wrapping_add, Nat.mod_eq_of_lt hlt]

theorem wrapping_sub_usize_val (a b : Usize) (h : b.val ≤ a.val) :
    (core.num.Usize.wrapping_sub a b).val = a.val - b.val := by
  have ha : a.bv.toNat < 2 ^ UScalarTy.Usize.numBits := a.bv.isLt
  have hb : b.bv.toNat < 2 ^ UScalarTy.Usize.numBits := b.bv.isLt
  have hle : b.bv.toNat ≤ a.bv.toNat := h
  simp only [core.num.Usize.wrapping_sub, UScalar.wrapping_sub, UScalar.val, BitVec.toNat_sub]
  have : 2 ^ UScalarTy.Usize.numBits - b.bv.toNat + a.bv.toNat =
      (a.bv.toNat - b.bv.toNat) + 2 ^ UScalarTy.Usize.numBits := by omega
  rw [this, Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]

private theorem uint8_and_eq_iff (x m v : U8) :
    ((toUInt8 x &&& toUInt8 m) == toUInt8 v) = true ↔ (x &&& m) = v := by
  constructor
  · intro h
    have h1 := beq_iff_eq.mp h
    apply UScalar.eq_of_val_eq
    have := congrArg UInt8.toNat h1
    simpa [UInt8.toNat_and, UScalar.val_and] using this
  · intro h
    apply beq_iff_eq.mpr
    apply UInt8.eq_of_toBitVec_eq
    apply BitVec.eq_of_toNat_eq
    change (toUInt8 x &&& toUInt8 m).toNat = (toUInt8 v).toNat
    have := congrArg UScalar.val h
    simpa [UInt8.toNat_and, UScalar.val_and] using this

private theorem parseFirstByte_done (x : U8) (h1 : x &&& 128#u8 = 0#u8) :
    ByteArray.utf8DecodeChar?.parseFirstByte (toUInt8 x) = .done := by
  unfold ByteArray.utf8DecodeChar?.parseFirstByte
  have b1 : (toUInt8 x &&& 128 == 0) = true := (uint8_and_eq_iff x 128#u8 0#u8).mpr h1
  simp [b1]

private theorem parseFirstByte_oneMore (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : x &&& 224#u8 = 192#u8) :
    ByteArray.utf8DecodeChar?.parseFirstByte (toUInt8 x) = .oneMore := by
  unfold ByteArray.utf8DecodeChar?.parseFirstByte
  have b1 : (toUInt8 x &&& 128 == 0) = false := by
    cases hb : (toUInt8 x &&& 128 == 0)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 128#u8 0#u8).mp hb) h1
  have b2 : (toUInt8 x &&& 224 == 192) = true := (uint8_and_eq_iff x 224#u8 192#u8).mpr h2
  simp [b1, b2]

private theorem parseFirstByte_twoMore (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : ¬ x &&& 224#u8 = 192#u8) (h3 : x &&& 240#u8 = 224#u8) :
    ByteArray.utf8DecodeChar?.parseFirstByte (toUInt8 x) = .twoMore := by
  unfold ByteArray.utf8DecodeChar?.parseFirstByte
  have b1 : (toUInt8 x &&& 128 == 0) = false := by
    cases hb : (toUInt8 x &&& 128 == 0)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 128#u8 0#u8).mp hb) h1
  have b2 : (toUInt8 x &&& 224 == 192) = false := by
    cases hb : (toUInt8 x &&& 224 == 192)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 224#u8 192#u8).mp hb) h2
  have b3 : (toUInt8 x &&& 240 == 224) = true := (uint8_and_eq_iff x 240#u8 224#u8).mpr h3
  simp [b1, b2, b3]

private theorem parseFirstByte_threeMore (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : ¬ x &&& 224#u8 = 192#u8)
    (h3 : ¬ x &&& 240#u8 = 224#u8) (h4 : x &&& 248#u8 = 240#u8) :
    ByteArray.utf8DecodeChar?.parseFirstByte (toUInt8 x) = .threeMore := by
  unfold ByteArray.utf8DecodeChar?.parseFirstByte
  have b1 : (toUInt8 x &&& 128 == 0) = false := by
    cases hb : (toUInt8 x &&& 128 == 0)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 128#u8 0#u8).mp hb) h1
  have b2 : (toUInt8 x &&& 224 == 192) = false := by
    cases hb : (toUInt8 x &&& 224 == 192)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 224#u8 192#u8).mp hb) h2
  have b3 : (toUInt8 x &&& 240 == 224) = false := by
    cases hb : (toUInt8 x &&& 240 == 224)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 240#u8 224#u8).mp hb) h3
  have b4 : (toUInt8 x &&& 248 == 240) = true := (uint8_and_eq_iff x 248#u8 240#u8).mpr h4
  simp [b1, b2, b3, b4]

private theorem parseFirstByte_invalid (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : ¬ x &&& 224#u8 = 192#u8)
    (h3 : ¬ x &&& 240#u8 = 224#u8) (h4 : ¬ x &&& 248#u8 = 240#u8) :
    ByteArray.utf8DecodeChar?.parseFirstByte (toUInt8 x) = .invalid := by
  unfold ByteArray.utf8DecodeChar?.parseFirstByte
  have b1 : (toUInt8 x &&& 128 == 0) = false := by
    cases hb : (toUInt8 x &&& 128 == 0)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 128#u8 0#u8).mp hb) h1
  have b2 : (toUInt8 x &&& 224 == 192) = false := by
    cases hb : (toUInt8 x &&& 224 == 192)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 224#u8 192#u8).mp hb) h2
  have b3 : (toUInt8 x &&& 240 == 224) = false := by
    cases hb : (toUInt8 x &&& 240 == 224)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 240#u8 224#u8).mp hb) h3
  have b4 : (toUInt8 x &&& 248 == 240) = false := by
    cases hb : (toUInt8 x &&& 248 == 240)
    · rfl
    · exact absurd ((uint8_and_eq_iff x 248#u8 240#u8).mp hb) h4
  simp [b1, b2, b3, b4]

private theorem isFirst_and_size_1 (x : U8) (h1 : x &&& 128#u8 = 0#u8) :
    ∃ (hf : (toUInt8 x).IsUTF8FirstByte), (toUInt8 x).utf8ByteSize hf = 1 := by
  have b1 : toUInt8 x &&& 128 = 0 := beq_iff_eq.mp ((uint8_and_eq_iff x 128#u8 0#u8).mpr h1)
  have hf : (toUInt8 x).IsUTF8FirstByte := Or.inl b1
  exact ⟨hf, by simp [UInt8.utf8ByteSize, b1]⟩

private theorem isFirst_and_size_2 (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : x &&& 224#u8 = 192#u8) :
    ∃ (hf : (toUInt8 x).IsUTF8FirstByte), (toUInt8 x).utf8ByteSize hf = 2 := by
  have b1 : ¬ toUInt8 x &&& 128 = 0 := fun hc => h1 ((uint8_and_eq_iff x 128#u8 0#u8).mp (beq_iff_eq.mpr hc))
  have b2 : toUInt8 x &&& 224 = 192 := beq_iff_eq.mp ((uint8_and_eq_iff x 224#u8 192#u8).mpr h2)
  have hf : (toUInt8 x).IsUTF8FirstByte := Or.inr (Or.inl b2)
  exact ⟨hf, by simp [UInt8.utf8ByteSize, b1, b2]⟩

private theorem isFirst_and_size_3 (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : ¬ x &&& 224#u8 = 192#u8) (h3 : x &&& 240#u8 = 224#u8) :
    ∃ (hf : (toUInt8 x).IsUTF8FirstByte), (toUInt8 x).utf8ByteSize hf = 3 := by
  have b1 : ¬ toUInt8 x &&& 128 = 0 := fun hc => h1 ((uint8_and_eq_iff x 128#u8 0#u8).mp (beq_iff_eq.mpr hc))
  have b2 : ¬ toUInt8 x &&& 224 = 192 := fun hc => h2 ((uint8_and_eq_iff x 224#u8 192#u8).mp (beq_iff_eq.mpr hc))
  have b3 : toUInt8 x &&& 240 = 224 := beq_iff_eq.mp ((uint8_and_eq_iff x 240#u8 224#u8).mpr h3)
  have hf : (toUInt8 x).IsUTF8FirstByte := Or.inr (Or.inr (Or.inl b3))
  exact ⟨hf, by simp [UInt8.utf8ByteSize, b1, b2, b3]⟩

private theorem isFirst_and_size_4 (x : U8)
    (h1 : ¬ x &&& 128#u8 = 0#u8) (h2 : ¬ x &&& 224#u8 = 192#u8)
    (h3 : ¬ x &&& 240#u8 = 224#u8) (h4 : x &&& 248#u8 = 240#u8) :
    ∃ (hf : (toUInt8 x).IsUTF8FirstByte), (toUInt8 x).utf8ByteSize hf = 4 := by
  have b1 : ¬ toUInt8 x &&& 128 = 0 := fun hc => h1 ((uint8_and_eq_iff x 128#u8 0#u8).mp (beq_iff_eq.mpr hc))
  have b2 : ¬ toUInt8 x &&& 224 = 192 := fun hc => h2 ((uint8_and_eq_iff x 224#u8 192#u8).mp (beq_iff_eq.mpr hc))
  have b3 : ¬ toUInt8 x &&& 240 = 224 := fun hc => h3 ((uint8_and_eq_iff x 240#u8 224#u8).mp (beq_iff_eq.mpr hc))
  have b4 : toUInt8 x &&& 248 = 240 := beq_iff_eq.mp ((uint8_and_eq_iff x 248#u8 240#u8).mpr h4)
  have hf : (toUInt8 x).IsUTF8FirstByte := Or.inr (Or.inr (Or.inr b4))
  exact ⟨hf, by simp [UInt8.utf8ByteSize, b1, b2, b3]⟩

private theorem validateUTF8At_done (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[k]'hk) = .done) :
    ba.validateUTF8At k = true := by
  unfold ByteArray.validateUTF8At
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq <;> rw [hp] at heq <;> cases heq
  rfl

private theorem validateUTF8At_oneMore (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[k]'hk) = .oneMore) :
    ba.validateUTF8At k =
      if h1 : k + 1 < ba.size then ByteArray.utf8DecodeChar?.verify₂ (ba[k]'hk) (ba[k + 1]'h1) else false := by
  unfold ByteArray.validateUTF8At
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq <;> rw [hp] at heq <;> cases heq

private theorem validateUTF8At_twoMore (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[k]'hk) = .twoMore) :
    ba.validateUTF8At k =
      if h1 : k + 2 < ba.size then
        ByteArray.utf8DecodeChar?.verify₃ (ba[k]'hk) (ba[k + 1]'(by omega)) (ba[k + 2]'h1)
      else false := by
  unfold ByteArray.validateUTF8At
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq <;> rw [hp] at heq <;> cases heq

private theorem validateUTF8At_threeMore (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[k]'hk) = .threeMore) :
    ba.validateUTF8At k =
      if h1 : k + 3 < ba.size then
        ByteArray.utf8DecodeChar?.verify₄ (ba[k]'hk) (ba[k + 1]'(by omega))
          (ba[k + 2]'(by omega)) (ba[k + 3]'h1)
      else false := by
  unfold ByteArray.validateUTF8At
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq <;> rw [hp] at heq <;> cases heq

private theorem validateUTF8At_invalid (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[k]'hk) = .invalid) :
    ba.validateUTF8At k = false := by
  unfold ByteArray.validateUTF8At
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq <;> rw [hp] at heq <;> cases heq

private theorem validateUTF8_go_false (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (hf : ba.validateUTF8At k = false) :
    ByteArray.validateUTF8.go ba k (Nat.le_of_lt hk) = false := by
  rw [ByteArray.validateUTF8.go.eq_def]
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq
  · rfl
  · rw [hf] at heq; cases heq

private theorem validateUTF8_go_true (ba : ByteArray) (k : Nat) (hk : k < ba.size)
    (ht : ba.validateUTF8At k = true) (hfb : (ba[k]'hk).IsUTF8FirstByte) (n : Nat)
    (hsz : (ba[k]'hk).utf8ByteSize hfb = n) (hkn : k + n ≤ ba.size) :
    ByteArray.validateUTF8.go ba k (Nat.le_of_lt hk) = ByteArray.validateUTF8.go ba (k + n) hkn := by
  rw [ByteArray.validateUTF8.go.eq_def]
  simp only [hk, ↓reduceDIte]
  split <;> rename_i heq <;> rw [ht] at heq <;> cases heq
  congr 1; exact congrArg (k + ·) hsz

private theorem validateUTF8_go_end (ba : ByteArray) (k : Nat) (hle : k ≤ ba.size) (hge : ¬ k < ba.size) :
    ByteArray.validateUTF8.go ba k hle = true := by
  rw [ByteArray.validateUTF8.go.eq_def]
  simp [hge]

private theorem assemble2_val (x x1 : U8) :
    ((core.num.U32.wrapping_shl (UScalar.cast .U32 (x &&& 31#u8)) 6#u32) |||
      (UScalar.cast .U32 (x1 &&& 63#u8))).val =
      (ByteArray.utf8DecodeChar?.assemble₂Unchecked (toUInt8 x) (toUInt8 x1)).toNat := by
  have hc0 : (UScalar.cast .U32 (x &&& 31#u8)).val = (x &&& 31#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hc1 : (UScalar.cast .U32 (x1 &&& 63#u8)).val = (x1 &&& 63#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  simp only [UScalar.val_or, core.num.U32.wrapping_shl, UScalar.wrapping_shl, UScalar.val,
    BitVec.toNat_shiftLeft, ByteArray.utf8DecodeChar?.assemble₂Unchecked,
    UInt32.toNat_or, UInt32.toNat_shiftLeft, UInt8.toNat_toUInt32, UInt8.toNat_and,
    toUInt8_toNat, UScalar.val_and]
  change (((UScalar.cast .U32 (x &&& 31#u8)).val <<< 6) % 2 ^ 32 |||
    (UScalar.cast .U32 (x1 &&& 63#u8)).val) =
    (((x.val &&& 31) <<< 6) % 2 ^ 32 ||| (x1.val &&& 63))
  rw [hc0, hc1, UScalar.val_and, UScalar.val_and]; rfl

private theorem assemble3_val (x x1 x2 : U8) :
    (((core.num.U32.wrapping_shl (UScalar.cast .U32 (x &&& 15#u8)) 12#u32) |||
       (core.num.U32.wrapping_shl (UScalar.cast .U32 (x1 &&& 63#u8)) 6#u32)) |||
      (UScalar.cast .U32 (x2 &&& 63#u8))).val =
      (ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat := by
  have hc0 : (UScalar.cast .U32 (x &&& 15#u8)).val = (x &&& 15#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hc1 : (UScalar.cast .U32 (x1 &&& 63#u8)).val = (x1 &&& 63#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hc2 : (UScalar.cast .U32 (x2 &&& 63#u8)).val = (x2 &&& 63#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  simp only [UScalar.val_or, core.num.U32.wrapping_shl, UScalar.wrapping_shl, UScalar.val,
    BitVec.toNat_shiftLeft, ByteArray.utf8DecodeChar?.assemble₃Unchecked,
    UInt32.toNat_or, UInt32.toNat_shiftLeft, UInt8.toNat_toUInt32, UInt8.toNat_and,
    toUInt8_toNat, UScalar.val_and]
  change ((((UScalar.cast .U32 (x &&& 15#u8)).val <<< 12) % 2 ^ 32 |||
    ((UScalar.cast .U32 (x1 &&& 63#u8)).val <<< 6) % 2 ^ 32) |||
    (UScalar.cast .U32 (x2 &&& 63#u8)).val) =
    ((((x.val &&& 15) <<< 12) % 2 ^ 32 ||| ((x1.val &&& 63) <<< 6) % 2 ^ 32) ||| (x2.val &&& 63))
  rw [hc0, hc1, hc2, UScalar.val_and, UScalar.val_and, UScalar.val_and]; rfl

private theorem assemble4_val (x x1 x2 x3 : U8) :
    ((((core.num.U32.wrapping_shl (UScalar.cast .U32 (x &&& 7#u8)) 18#u32) |||
        (core.num.U32.wrapping_shl (UScalar.cast .U32 (x1 &&& 63#u8)) 12#u32)) |||
       (core.num.U32.wrapping_shl (UScalar.cast .U32 (x2 &&& 63#u8)) 6#u32)) |||
      (UScalar.cast .U32 (x3 &&& 63#u8))).val =
      (ByteArray.utf8DecodeChar?.assemble₄Unchecked
        (toUInt8 x) (toUInt8 x1) (toUInt8 x2) (toUInt8 x3)).toNat := by
  have hc0 : (UScalar.cast .U32 (x &&& 7#u8)).val = (x &&& 7#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hc1 : (UScalar.cast .U32 (x1 &&& 63#u8)).val = (x1 &&& 63#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hc2 : (UScalar.cast .U32 (x2 &&& 63#u8)).val = (x2 &&& 63#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hc3 : (UScalar.cast .U32 (x3 &&& 63#u8)).val = (x3 &&& 63#u8).val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  simp only [UScalar.val_or, core.num.U32.wrapping_shl, UScalar.wrapping_shl, UScalar.val,
    BitVec.toNat_shiftLeft, ByteArray.utf8DecodeChar?.assemble₄Unchecked,
    UInt32.toNat_or, UInt32.toNat_shiftLeft, UInt8.toNat_toUInt32, UInt8.toNat_and,
    toUInt8_toNat, UScalar.val_and]
  change (((((UScalar.cast .U32 (x &&& 7#u8)).val <<< 18) % 2 ^ 32 |||
    ((UScalar.cast .U32 (x1 &&& 63#u8)).val <<< 12) % 2 ^ 32) |||
    ((UScalar.cast .U32 (x2 &&& 63#u8)).val <<< 6) % 2 ^ 32) |||
    (UScalar.cast .U32 (x3 &&& 63#u8)).val) =
    (((((x.val &&& 7) <<< 18) % 2 ^ 32 ||| ((x1.val &&& 63) <<< 12) % 2 ^ 32) |||
      ((x2.val &&& 63) <<< 6) % 2 ^ 32) ||| (x3.val &&& 63))
  rw [hc0, hc1, hc2, hc3, UScalar.val_and, UScalar.val_and, UScalar.val_and, UScalar.val_and]; rfl

theorem is_valid_utf8_range_loop_unfold (bs : Slice U8) (stop i : Usize) :
    UpCoreStatusHex.uri.authority.is_valid_utf8_range_loop bs stop i =
      (do let r ← UpCoreStatusHex.uri.authority.is_valid_utf8_range_loop.body bs stop i
          match r with
          | ControlFlow.cont j => UpCoreStatusHex.uri.authority.is_valid_utf8_range_loop bs stop j
          | ControlFlow.done b => ok b) := by
  rw [UpCoreStatusHex.uri.authority.is_valid_utf8_range_loop, loop.eq_1]
  congr 1; funext r; rcases r with j | b <;> rfl

private theorem validateUTF8_go_congr (ba : ByteArray) (j₁ j₂ : Nat) (h1 : j₁ ≤ ba.size)
    (h2 : j₂ ≤ ba.size) (heq : j₁ = j₂) :
    ByteArray.validateUTF8.go ba j₁ h1 = ByteArray.validateUTF8.go ba j₂ h2 := by
  subst heq; rfl

private theorem utf8_go_spec (bs : Slice U8) (start stop : Usize)
    (hss : start.val ≤ stop.val) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (i : Usize),
      stop.val - i.val = t → (hsi : start.val ≤ i.val) → (his : i.val ≤ stop.val) →
      UpCoreStatusHex.uri.authority.is_valid_utf8_range_loop bs stop i ⦃ r =>
        r = ByteArray.validateUTF8.go (toByteArray (absRange bs start.val stop.val)) (i.val - start.val) (by
          rw [toByteArray_size, absRange_length bs start.val stop.val hss hsl]; omega) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ht hsi his
  set ba := toByteArray (absRange bs start.val stop.val)
  have hbasize : ba.size = stop.val - start.val := by
    simp [ba, absRange_length bs start.val stop.val hss hsl]
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hu2 : (2#usize).val = 2 := by scalar_tac
  have hu3 : (3#usize).val = 3 := by scalar_tac
  have hu4 : (4#usize).val = 4 := by scalar_tac
  rw [is_valid_utf8_range_loop_unfold]
  unfold UpCoreStatusHex.uri.authority.is_valid_utf8_range_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    have hik : i.val - start.val < ba.size := by omega
    simp only [show (i < stop) = True from eq_true hilt', ↓reduceIte]
    have hbl' : i.val < bs.val.length := by simp only [Slice.length] at hsl; omega
    simp only [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl', bind_ok]
    set x : U8 := bs.val[i.val]'hbl'
    have hba0 : ba[i.val - start.val]'hik = toUInt8 x := by
      have h1 := absRange_getElem bs start.val stop.val (i.val - start.val) (by omega) hsl
      have heq : start.val + (i.val - start.val) = i.val := by omega
      change (absRange bs start.val stop.val)[i.val - start.val]'(by
        rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x
      simpa [heq, x] using h1
    have hmax : stop.val ≤ Usize.max := by scalar_tac
    simp only [lift, bind_ok]
    by_cases h1 : (x &&& 128#u8) = 0#u8
    · have hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[i.val - start.val]'hik) = .done := by
        rw [hba0]; exact parseFirstByte_done x h1
      have hvalAt := validateUTF8At_done ba (i.val - start.val) hik hp
      obtain ⟨hf, hsz⟩ := isFirst_and_size_1 x h1
      have hfb : (ba[i.val - start.val]'hik).IsUTF8FirstByte := by rw [hba0]; exact hf
      have hsz' : (ba[i.val - start.val]'hik).utf8ByteSize hfb = 1 := by simp only [hba0]; exact hsz
      simp only [h1, ↓reduceIte, lift, bind_ok, bind_tc_ok]
      set i' := core.num.Usize.wrapping_add i 1#usize
      have hi' : i'.val = i.val + 1 := by
        simpa [i', hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hrec := ih (stop.val - i'.val) (by omega) i' rfl (by omega) (by omega)
      exact WP.spec_mono hrec fun r hr => by
        rw [hr, validateUTF8_go_true ba (i.val - start.val) hik hvalAt hfb 1 hsz' (by omega)]
        apply validateUTF8_go_congr; omega
    · simp only [h1, ↓reduceIte, lift, bind_ok, bind_tc_ok]
      by_cases h2 : (x &&& 224#u8) = 192#u8
      · have hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[i.val - start.val]'hik) = .oneMore := by
          rw [hba0]; exact parseFirstByte_oneMore x h1 h2
        simp only [h2, ↓reduceIte, lift, bind_ok, bind_tc_ok]
        have hsub : (core.num.Usize.wrapping_sub stop i).val = stop.val - i.val :=
          wrapping_sub_usize_val stop i (by omega)
        by_cases hlen2 : stop.val - i.val < 2
        · have hlt2 : core.num.Usize.wrapping_sub stop i < 2#usize := by
            change (core.num.Usize.wrapping_sub stop i).val < 2; omega
          have hnot1 : ¬ (i.val - start.val + 1 < ba.size) := by omega
          have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
            rw [validateUTF8At_oneMore ba (i.val - start.val) hik hp]; simp [hnot1]
          simp only [hlt2, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
          exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
        · have hnlt2 : ¬ core.num.Usize.wrapping_sub stop i < 2#usize := by
            change ¬ (core.num.Usize.wrapping_sub stop i).val < 2; omega
          have hik1 : i.val - start.val + 1 < ba.size := by omega
          have hbl1 : i.val + 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
          have hi1 : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
            simpa [hu1] using wrapping_add_usize_val i 1#usize (by omega)
          simp only [hnlt2, ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
            core.slice.index.Usize.get, Slice.getElem?_Usize_eq, hi1, List.getElem?_eq_getElem hbl1, bind_ok, bind_tc_ok]
          set x1 : U8 := bs.val[i.val + 1]'hbl1 with hx1
          have hba1 : ba[i.val - start.val + 1]'hik1 = toUInt8 x1 := by
            have := absRange_getElem bs start.val stop.val (i.val - start.val + 1) (by omega) hsl
            have heq : start.val + (i.val - start.val + 1) = i.val + 1 := by omega
            change (absRange bs start.val stop.val)[i.val - start.val + 1]'(by
              rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x1
            simpa [heq, x1] using this
          step with is_utf8_cont_spec x1 as ⟨bc1, hbc1⟩
          by_cases hcont1 : (toUInt8 x1).isUTF8ContinuationByte = true
          · simp only [hbc1, ← hx1, hcont1, ↓reduceIte, lift, bind_ok, bind_tc_ok]
            set cp := (core.num.U32.wrapping_shl (UScalar.cast .U32 (x &&& 31#u8)) 6#u32) |||
              (UScalar.cast .U32 (x1 &&& 63#u8))
            have hcp : cp.val = (ByteArray.utf8DecodeChar?.assemble₂Unchecked (toUInt8 x) (toUInt8 x1)).toNat :=
              assemble2_val x x1
            by_cases hcp128 : cp.val < 128
            · have hltc : cp < 128#u32 := hcp128
              have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                rw [validateUTF8At_oneMore ba (i.val - start.val) hik hp]
                simp only [hik1, ↓reduceDIte, hba0, hba1, ByteArray.utf8DecodeChar?.verify₂,
                  hcont1, Bool.not_true, Bool.false_eq_true, ↓reduceIte, decide_eq_false_iff_not]
                change ¬ 128 ≤ (ByteArray.utf8DecodeChar?.assemble₂Unchecked (toUInt8 x) (toUInt8 x1)).toNat
                omega
              simp only [hltc, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
              exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
            · have hnltc : ¬ cp < 128#u32 := hcp128
              have hvalAt : ba.validateUTF8At (i.val - start.val) = true := by
                rw [validateUTF8At_oneMore ba (i.val - start.val) hik hp]
                simp only [hik1, ↓reduceDIte, hba0, hba1, ByteArray.utf8DecodeChar?.verify₂,
                  hcont1, Bool.not_true, Bool.false_eq_true, ↓reduceIte, decide_eq_true_eq]
                change 128 ≤ (ByteArray.utf8DecodeChar?.assemble₂Unchecked (toUInt8 x) (toUInt8 x1)).toNat
                omega
              obtain ⟨hf, hsz⟩ := isFirst_and_size_2 x h1 h2
              have hfb : (ba[i.val - start.val]'hik).IsUTF8FirstByte := by rw [hba0]; exact hf
              have hsz' : (ba[i.val - start.val]'hik).utf8ByteSize hfb = 2 := by simp only [hba0]; exact hsz
              simp only [hnltc, ↓reduceIte, lift, bind_ok, bind_tc_ok]
              set i' := core.num.Usize.wrapping_add i 2#usize
              have hi' : i'.val = i.val + 2 := by
                simpa [i', hu2] using wrapping_add_usize_val i 2#usize (by omega)
              have hrec := ih (stop.val - i'.val) (by omega) i' rfl (by omega) (by omega)
              exact WP.spec_mono hrec fun r hr => by
                rw [hr, validateUTF8_go_true ba (i.val - start.val) hik hvalAt hfb 2 hsz' (by omega)]
                apply validateUTF8_go_congr; omega
          · have hcf : (toUInt8 x1).isUTF8ContinuationByte = false := by
              cases h : (toUInt8 x1).isUTF8ContinuationByte <;> simp_all
            have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
              rw [validateUTF8At_oneMore ba (i.val - start.val) hik hp]
              simp only [hik1, ↓reduceDIte, hba0, hba1, ByteArray.utf8DecodeChar?.verify₂, hcf,
                Bool.not_false, ↓reduceIte]
            simp only [hbc1, ← hx1, hcf, Bool.false_eq_true, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
            exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
      · simp only [h2, ↓reduceIte, lift, bind_ok, bind_tc_ok]
        by_cases h3 : (x &&& 240#u8) = 224#u8
        · have hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[i.val - start.val]'hik) = .twoMore := by
            rw [hba0]; exact parseFirstByte_twoMore x h1 h2 h3
          simp only [h3, ↓reduceIte, lift, bind_ok, bind_tc_ok]
          have hsub : (core.num.Usize.wrapping_sub stop i).val = stop.val - i.val :=
            wrapping_sub_usize_val stop i (by omega)
          by_cases hlen3 : stop.val - i.val < 3
          · have hlt3 : core.num.Usize.wrapping_sub stop i < 3#usize := by
              change (core.num.Usize.wrapping_sub stop i).val < 3; omega
            have hnot2 : ¬ (i.val - start.val + 2 < ba.size) := by omega
            have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
              rw [validateUTF8At_twoMore ba (i.val - start.val) hik hp]; simp [hnot2]
            simp only [hlt3, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
            exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
          · have hnlt3 : ¬ core.num.Usize.wrapping_sub stop i < 3#usize := by
              change ¬ (core.num.Usize.wrapping_sub stop i).val < 3; omega
            have hik2 : i.val - start.val + 2 < ba.size := by omega
            have hbl1 : i.val + 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
            have hbl2 : i.val + 2 < bs.val.length := by simp only [Slice.length] at hsl; omega
            have hi1 : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
              simpa [hu1] using wrapping_add_usize_val i 1#usize (by omega)
            have hi2 : (core.num.Usize.wrapping_add i 2#usize).val = i.val + 2 := by
              simpa [hu2] using wrapping_add_usize_val i 2#usize (by omega)
            simp only [hnlt3, ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
              core.slice.index.Usize.get, Slice.getElem?_Usize_eq, hi1, hi2,
              List.getElem?_eq_getElem hbl1, List.getElem?_eq_getElem hbl2, bind_ok, bind_tc_ok]
            set x1 : U8 := bs.val[i.val + 1]'hbl1 with hx1
            set x2 : U8 := bs.val[i.val + 2]'hbl2 with hx2
            have hba1 : ba[i.val - start.val + 1]'(by omega) = toUInt8 x1 := by
              have := absRange_getElem bs start.val stop.val (i.val - start.val + 1) (by omega) hsl
              have heq : start.val + (i.val - start.val + 1) = i.val + 1 := by omega
              change (absRange bs start.val stop.val)[i.val - start.val + 1]'(by
                rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x1
              simpa [heq, x1] using this
            have hba2 : ba[i.val - start.val + 2]'hik2 = toUInt8 x2 := by
              have := absRange_getElem bs start.val stop.val (i.val - start.val + 2) (by omega) hsl
              have heq : start.val + (i.val - start.val + 2) = i.val + 2 := by omega
              change (absRange bs start.val stop.val)[i.val - start.val + 2]'(by
                rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x2
              simpa [heq, x2] using this
            step with is_utf8_cont_spec x1 as ⟨bc1, hbc1⟩
            by_cases hcont1 : (toUInt8 x1).isUTF8ContinuationByte = true
            · simp only [hbc1, ← hx1, hcont1, ↓reduceIte]
              step with is_utf8_cont_spec x2 as ⟨bc2, hbc2⟩
              by_cases hcont2 : (toUInt8 x2).isUTF8ContinuationByte = true
              · simp only [hbc2, ← hx2, hcont2, ↓reduceIte, lift, bind_ok, bind_tc_ok]
                set cp := ((core.num.U32.wrapping_shl (UScalar.cast .U32 (x &&& 15#u8)) 12#u32) |||
                   (core.num.U32.wrapping_shl (UScalar.cast .U32 (x1 &&& 63#u8)) 6#u32)) |||
                  (UScalar.cast .U32 (x2 &&& 63#u8))
                have hcp : cp.val = (ByteArray.utf8DecodeChar?.assemble₃Unchecked
                    (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat := assemble3_val x x1 x2
                by_cases hvalid3 : 2048 ≤ cp.val ∧ (cp.val < 55296 ∨ 57343 < cp.val)
                · have hge2048 : ¬ cp < 2048#u32 := by change ¬ cp.val < 2048; omega
                  have hnsurr : (if 55296#u32 ≤ cp then if cp ≤ 57343#u32 then ok true else ok false else ok false : Result Bool) = ok false := by
                    by_cases h55 : 55296#u32 ≤ cp
                    · have : ¬ cp ≤ 57343#u32 := by
                        have h55' : 55296 ≤ cp.val := h55
                        change ¬ cp.val ≤ 57343; omega
                      simp [h55, this]
                    · simp [h55]
                  have hvalAt : ba.validateUTF8At (i.val - start.val) = true := by
                    rw [validateUTF8At_twoMore ba (i.val - start.val) hik hp]
                    simp only [hik2, ↓reduceDIte, hba0, hba1, hba2,
                      ByteArray.utf8DecodeChar?.verify₃, hcont1, hcont2, Bool.not_true, Bool.or_self,
                      Bool.false_eq_true, ↓reduceIte, decide_eq_true_eq]
                    change 2048 ≤ (ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat ∧
                      ((ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat < 55296 ∨
                       57343 < (ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat)
                    omega
                  obtain ⟨hf, hsz⟩ := isFirst_and_size_3 x h1 h2 h3
                  have hfb : (ba[i.val - start.val]'hik).IsUTF8FirstByte := by rw [hba0]; exact hf
                  have hsz' : (ba[i.val - start.val]'hik).utf8ByteSize hfb = 3 := by simp only [hba0]; exact hsz
                  simp only [hge2048, ↓reduceIte, hnsurr, bind_ok, bind_tc_ok, Bool.false_eq_true, lift]
                  set i' := core.num.Usize.wrapping_add i 3#usize
                  have hi' : i'.val = i.val + 3 := by
                    simpa [i', hu3] using wrapping_add_usize_val i 3#usize (by omega)
                  have hrec := ih (stop.val - i'.val) (by omega) i' rfl (by omega) (by omega)
                  exact WP.spec_mono hrec fun r hr => by
                    rw [hr, validateUTF8_go_true ba (i.val - start.val) hik hvalAt hfb 3 hsz' (by omega)]
                    apply validateUTF8_go_congr; omega
                · have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                    rw [validateUTF8At_twoMore ba (i.val - start.val) hik hp]
                    simp only [hik2, ↓reduceDIte, hba0, hba1, hba2,
                      ByteArray.utf8DecodeChar?.verify₃, hcont1, hcont2, Bool.not_true, Bool.or_self,
                      Bool.false_eq_true, ↓reduceIte, decide_eq_false_iff_not]
                    change ¬ (2048 ≤ (ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat ∧
                      ((ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat < 55296 ∨
                       57343 < (ByteArray.utf8DecodeChar?.assemble₃Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2)).toNat))
                    omega
                  by_cases hlt2048 : cp.val < 2048
                  · have hc : cp < 2048#u32 := hlt2048
                    simp only [hc, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
                    exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
                  · have hc : ¬ cp < 2048#u32 := hlt2048
                    have h55 : 55296#u32 ≤ cp := by change 55296 ≤ cp.val; omega
                    have h57 : cp ≤ 57343#u32 := by change cp.val ≤ 57343; omega
                    simp only [hc, h55, h57, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
                    exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
              · have hcf2 : (toUInt8 x2).isUTF8ContinuationByte = false := by
                  cases h : (toUInt8 x2).isUTF8ContinuationByte <;> simp_all
                have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                  rw [validateUTF8At_twoMore ba (i.val - start.val) hik hp]
                  simp only [hik2, ↓reduceDIte, hba0, hba1, hba2,
                    ByteArray.utf8DecodeChar?.verify₃, hcont1, hcf2, Bool.not_false, Bool.or_true, ↓reduceIte]
                simp only [hbc2, ← hx2, hcf2, Bool.false_eq_true, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
                exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
            · have hcf1 : (toUInt8 x1).isUTF8ContinuationByte = false := by
                cases h : (toUInt8 x1).isUTF8ContinuationByte <;> simp_all
              have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                rw [validateUTF8At_twoMore ba (i.val - start.val) hik hp]
                simp only [hik2, ↓reduceDIte, hba0, hba1, hba2,
                  ByteArray.utf8DecodeChar?.verify₃, hcf1, Bool.not_false, Bool.true_or, ↓reduceIte]
              simp only [hbc1, ← hx1, hcf1, Bool.false_eq_true, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
              exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
        · simp only [h3, ↓reduceIte, lift, bind_ok, bind_tc_ok]
          by_cases h4 : (x &&& 248#u8) = 240#u8
          · have hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[i.val - start.val]'hik) = .threeMore := by
              rw [hba0]; exact parseFirstByte_threeMore x h1 h2 h3 h4
            simp only [h4, ↓reduceIte, lift, bind_ok, bind_tc_ok]
            have hsub : (core.num.Usize.wrapping_sub stop i).val = stop.val - i.val :=
              wrapping_sub_usize_val stop i (by omega)
            by_cases hlen4 : stop.val - i.val < 4
            · have hlt4 : core.num.Usize.wrapping_sub stop i < 4#usize := by
                change (core.num.Usize.wrapping_sub stop i).val < 4; omega
              have hnot3 : ¬ (i.val - start.val + 3 < ba.size) := by omega
              have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                rw [validateUTF8At_threeMore ba (i.val - start.val) hik hp]; simp [hnot3]
              simp only [hlt4, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
              exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
            · have hnlt4 : ¬ core.num.Usize.wrapping_sub stop i < 4#usize := by
                change ¬ (core.num.Usize.wrapping_sub stop i).val < 4; omega
              have hik3 : i.val - start.val + 3 < ba.size := by omega
              have hbl1 : i.val + 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
              have hbl2 : i.val + 2 < bs.val.length := by simp only [Slice.length] at hsl; omega
              have hbl3 : i.val + 3 < bs.val.length := by simp only [Slice.length] at hsl; omega
              have hi1 : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
                simpa [hu1] using wrapping_add_usize_val i 1#usize (by omega)
              have hi2 : (core.num.Usize.wrapping_add i 2#usize).val = i.val + 2 := by
                simpa [hu2] using wrapping_add_usize_val i 2#usize (by omega)
              have hi3 : (core.num.Usize.wrapping_add i 3#usize).val = i.val + 3 := by
                simpa [hu3] using wrapping_add_usize_val i 3#usize (by omega)
              simp only [hnlt4, ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
                core.slice.index.Usize.get, Slice.getElem?_Usize_eq, hi1, hi2, hi3,
                List.getElem?_eq_getElem hbl1, List.getElem?_eq_getElem hbl2, List.getElem?_eq_getElem hbl3,
                bind_ok, bind_tc_ok]
              set x1 : U8 := bs.val[i.val + 1]'hbl1 with hx1
              set x2 : U8 := bs.val[i.val + 2]'hbl2 with hx2
              set x3 : U8 := bs.val[i.val + 3]'hbl3 with hx3
              have hba1 : ba[i.val - start.val + 1]'(by omega) = toUInt8 x1 := by
                have := absRange_getElem bs start.val stop.val (i.val - start.val + 1) (by omega) hsl
                have heq : start.val + (i.val - start.val + 1) = i.val + 1 := by omega
                change (absRange bs start.val stop.val)[i.val - start.val + 1]'(by
                  rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x1
                simpa [heq, x1] using this
              have hba2 : ba[i.val - start.val + 2]'(by omega) = toUInt8 x2 := by
                have := absRange_getElem bs start.val stop.val (i.val - start.val + 2) (by omega) hsl
                have heq : start.val + (i.val - start.val + 2) = i.val + 2 := by omega
                change (absRange bs start.val stop.val)[i.val - start.val + 2]'(by
                  rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x2
                simpa [heq, x2] using this
              have hba3 : ba[i.val - start.val + 3]'hik3 = toUInt8 x3 := by
                have := absRange_getElem bs start.val stop.val (i.val - start.val + 3) (by omega) hsl
                have heq : start.val + (i.val - start.val + 3) = i.val + 3 := by omega
                change (absRange bs start.val stop.val)[i.val - start.val + 3]'(by
                  rw [absRange_length bs start.val stop.val hss hsl]; omega) = toUInt8 x3
                simpa [heq, x3] using this
              step with is_utf8_cont_spec x1 as ⟨bc1, hbc1⟩
              by_cases hcont1 : (toUInt8 x1).isUTF8ContinuationByte = true
              · simp only [hbc1, ← hx1, hcont1, ↓reduceIte]
                step with is_utf8_cont_spec x2 as ⟨bc2, hbc2⟩
                by_cases hcont2 : (toUInt8 x2).isUTF8ContinuationByte = true
                · simp only [hbc2, ← hx2, hcont2, ↓reduceIte]
                  step with is_utf8_cont_spec x3 as ⟨bc3, hbc3⟩
                  by_cases hcont3 : (toUInt8 x3).isUTF8ContinuationByte = true
                  · simp only [hbc3, ← hx3, hcont3, ↓reduceIte, lift, bind_ok, bind_tc_ok]
                    set cp := (((core.num.U32.wrapping_shl (UScalar.cast .U32 (x &&& 7#u8)) 18#u32) |||
                       (core.num.U32.wrapping_shl (UScalar.cast .U32 (x1 &&& 63#u8)) 12#u32)) |||
                      (core.num.U32.wrapping_shl (UScalar.cast .U32 (x2 &&& 63#u8)) 6#u32)) |||
                      (UScalar.cast .U32 (x3 &&& 63#u8))
                    have hcp : cp.val = (ByteArray.utf8DecodeChar?.assemble₄Unchecked
                        (toUInt8 x) (toUInt8 x1) (toUInt8 x2) (toUInt8 x3)).toNat := assemble4_val x x1 x2 x3
                    by_cases hvalid4 : 65536 ≤ cp.val ∧ cp.val ≤ 1114111
                    · have hlo4 : 65536#u32 ≤ cp := hvalid4.1
                      have hhi4 : cp ≤ 1114111#u32 := hvalid4.2
                      have hvalAt : ba.validateUTF8At (i.val - start.val) = true := by
                        rw [validateUTF8At_threeMore ba (i.val - start.val) hik hp]
                        simp only [hik3, ↓reduceDIte, hba0, hba1, hba2, hba3,
                          ByteArray.utf8DecodeChar?.verify₄, hcont1, hcont2, hcont3, Bool.not_true,
                          Bool.or_self, Bool.false_eq_true, ↓reduceIte, decide_eq_true_eq]
                        change 65536 ≤ (ByteArray.utf8DecodeChar?.assemble₄Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2) (toUInt8 x3)).toNat ∧
                          (ByteArray.utf8DecodeChar?.assemble₄Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2) (toUInt8 x3)).toNat ≤ 1114111
                        omega
                      obtain ⟨hf, hsz⟩ := isFirst_and_size_4 x h1 h2 h3 h4
                      have hfb : (ba[i.val - start.val]'hik).IsUTF8FirstByte := by rw [hba0]; exact hf
                      have hsz' : (ba[i.val - start.val]'hik).utf8ByteSize hfb = 4 := by simp only [hba0]; exact hsz
                      simp only [hlo4, hhi4, ↓reduceIte, bind_ok, bind_tc_ok, lift]
                      set i' := core.num.Usize.wrapping_add i 4#usize
                      have hi' : i'.val = i.val + 4 := by
                        simpa [i', hu4] using wrapping_add_usize_val i 4#usize (by omega)
                      have hrec := ih (stop.val - i'.val) (by omega) i' rfl (by omega) (by omega)
                      exact WP.spec_mono hrec fun r hr => by
                        rw [hr, validateUTF8_go_true ba (i.val - start.val) hik hvalAt hfb 4 hsz' (by omega)]
                        apply validateUTF8_go_congr; omega
                    · have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                        rw [validateUTF8At_threeMore ba (i.val - start.val) hik hp]
                        simp only [hik3, ↓reduceDIte, hba0, hba1, hba2, hba3,
                          ByteArray.utf8DecodeChar?.verify₄, hcont1, hcont2, hcont3, Bool.not_true,
                          Bool.or_self, Bool.false_eq_true, ↓reduceIte, decide_eq_false_iff_not]
                        change ¬ (65536 ≤ (ByteArray.utf8DecodeChar?.assemble₄Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2) (toUInt8 x3)).toNat ∧
                          (ByteArray.utf8DecodeChar?.assemble₄Unchecked (toUInt8 x) (toUInt8 x1) (toUInt8 x2) (toUInt8 x3)).toNat ≤ 1114111)
                        omega
                      by_cases h65 : 65536#u32 ≤ cp
                      · have : ¬ cp ≤ 1114111#u32 := by
                          have h65' : 65536 ≤ cp.val := h65; change ¬ cp.val ≤ 1114111; omega
                        simp only [h65, this, ↓reduceIte, bind_ok, bind_tc_ok, Bool.false_eq_true, WP.spec_ok]
                        exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
                      · simp only [h65, ↓reduceIte, bind_ok, bind_tc_ok, Bool.false_eq_true, WP.spec_ok]
                        exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
                  · have hcf3 : (toUInt8 x3).isUTF8ContinuationByte = false := by
                      cases h : (toUInt8 x3).isUTF8ContinuationByte <;> simp_all
                    have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                      rw [validateUTF8At_threeMore ba (i.val - start.val) hik hp]
                      simp only [hik3, ↓reduceDIte, hba0, hba1, hba2, hba3,
                        ByteArray.utf8DecodeChar?.verify₄, hcont1, hcont2, hcf3, Bool.not_false,
                        Bool.or_true, ↓reduceIte]
                    simp only [hbc3, ← hx3, hcf3, Bool.false_eq_true, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
                    exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
                · have hcf2 : (toUInt8 x2).isUTF8ContinuationByte = false := by
                    cases h : (toUInt8 x2).isUTF8ContinuationByte <;> simp_all
                  have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                    rw [validateUTF8At_threeMore ba (i.val - start.val) hik hp]
                    simp only [hik3, ↓reduceDIte, hba0, hba1, hba2, hba3,
                      ByteArray.utf8DecodeChar?.verify₄, hcont1, hcf2, Bool.not_false,
                      Bool.or_true, Bool.true_or, ↓reduceIte]
                  simp only [hbc2, ← hx2, hcf2, Bool.false_eq_true, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
                  exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
              · have hcf1 : (toUInt8 x1).isUTF8ContinuationByte = false := by
                  cases h : (toUInt8 x1).isUTF8ContinuationByte <;> simp_all
                have hvalAt : ba.validateUTF8At (i.val - start.val) = false := by
                  rw [validateUTF8At_threeMore ba (i.val - start.val) hik hp]
                  simp only [hik3, ↓reduceDIte, hba0, hba1, hba2, hba3,
                    ByteArray.utf8DecodeChar?.verify₄, hcf1, Bool.not_false, Bool.true_or, ↓reduceIte]
                simp only [hbc1, ← hx1, hcf1, Bool.false_eq_true, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
                exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
          · have hp : ByteArray.utf8DecodeChar?.parseFirstByte (ba[i.val - start.val]'hik) = .invalid := by
              rw [hba0]; exact parseFirstByte_invalid x h1 h2 h3 h4
            have hvalAt := validateUTF8At_invalid ba (i.val - start.val) hik hp
            simp only [h4, ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
            exact (validateUTF8_go_false ba (i.val - start.val) hik hvalAt).symm
  · have hnlt' : ¬ i < stop := by scalar_tac
    have hnik : ¬ i.val - start.val < ba.size := by omega
    simp only [show (i < stop) = False from eq_false hnlt', ↓reduceIte, bind_ok, bind_tc_ok, WP.spec_ok]
    exact (validateUTF8_go_end ba (i.val - start.val) (by omega) hnik).symm

@[step]
theorem is_valid_utf8_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.authority.is_valid_utf8_range bs start stop ⦃ r =>
      r = true ↔ (start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧
        (toByteArray (absRange bs start.val stop.val)).IsValidUTF8) ⦄ := by
  unfold UpCoreStatusHex.uri.authority.is_valid_utf8_range
  by_cases h1 : start.val > stop.val
  · have h1' : start > stop := by scalar_tac
    simp [h1', show ¬ start.val ≤ stop.val by omega]
  · have h1' : ¬ start > stop := by scalar_tac
    simp only [h1', ↓reduceIte]
    by_cases h2 : stop.val > bs.length
    · have h2' : stop > Slice.len bs := by scalar_tac
      simp [h2', show ¬ stop.val ≤ bs.length by omega]
    · have h2' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte]
      have hss : start.val ≤ stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have h := utf8_go_spec bs start stop hss hsl (stop.val - start.val) start rfl le_rfl hss
      step with h as ⟨r, hr⟩
      simp only [Nat.sub_self] at hr
      have hval : (toByteArray (absRange bs start.val stop.val)).validateUTF8 = r := hr.symm
      rw [← hval, ByteArray.validateUTF8_eq_true_iff]
      simp [hss, hsl]

@[step]
theorem is_valid_utf8_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.authority.is_valid_utf8 bs ⦃ r =>
      r = (String.fromUTF8? (toByteArray (absBytes bs))).isSome ⦄ := by
  unfold UpCoreStatusHex.uri.authority.is_valid_utf8
  step with is_valid_utf8_range_spec as ⟨r, hr⟩
  rw [Bool.eq_iff_iff, hr]
  have hfull : absRange bs 0 (Slice.len bs).val = absBytes bs := by
    simpa [Slice.len] using absRange_full bs
  rw [hfull]
  simp only [String.fromUTF8?, Slice.len]
  split <;> rename_i hv <;> simp [hv]

end UpCoreUri
