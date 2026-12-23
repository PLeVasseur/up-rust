-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Anchors
import UpCoreUuid.Uuid
import UpCoreUri.UUriModel
import UPProtocol.Spec.Basics.UAttributes
import UPProtocol.Spec.Basics.Registry

/-!
# Shared vocabulary: abstraction functions from extracted Rust values to specification values

`UpCore.ok_of_spec` (C4) turns Aeneas's total-correctness triple `m ⦃ r => P r ⦄` into
`∃ r, m = ok r ∧ P r`. Addresses use C6's `UpCoreUri.absUUri` and identifiers C5's
`UpCore.absUuid`: there is no local address or identifier model.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false


/-! ## Scalars -/


/-- Rust `u32` as `Scalar32`. -/
def absU32 (x : U32) : Scalar32 := ⟨x.val, by have := x.hBounds; simpa using this⟩

/-- Rust `u16` as `Id16`. -/
def absU16 (x : U16) : Id16 := ⟨x.val, by have := x.hBounds; simpa using this⟩

theorem i32_bounds (x : I32) : -2147483648 ≤ x.val ∧ x.val ≤ 2147483647 := by
  have := x.hBounds; simp at this; omega



theorem absI32_le {x y : I32} : absI32 x ≤ absI32 y ↔ x.val ≤ y.val := by
  rw [Int32.le_iff_toInt_le, absI32_toInt, absI32_toInt]

theorem absU32_inj {x y : U32} : absU32 x = absU32 y ↔ x = y := by
  constructor
  · intro h
    have := congrArg Fin.val h
    simp only [absU32] at this
    scalar_tac
  · intro h; rw [h]

theorem absU16_inj {x y : U16} : absU16 x = absU16 y ↔ x = y := by
  constructor
  · intro h
    have := congrArg Fin.val h
    simp only [absU16] at this
    scalar_tac
  · intro h; rw [h]

/-! ## Bytes as characters -/

/-- A Rust byte as the character with that code point. -/
def absByte (b : U8) : Char := Char.ofNat b.val

/-- The characters of a byte string. -/
def absText (s : Slice U8) : List Char := s.val.map absByte

/-- A byte string as a specification string. -/
def absString (s : Slice U8) : String := String.ofList (absText s)

/-- A payload as specification bytes. -/
def absPayload (s : Slice U8) : Proto.Bytes := s.val.map fun b => UInt8.ofNat b.val

theorem u8_lt (b : U8) : b.val < 256 := by
  have := b.hBounds; simp at this; omega

set_option maxRecDepth 100000 in
theorem toNat_ofNat_byte : ∀ n, n < 256 → (Char.ofNat n).toNat = n := by decide

theorem absByte_inj {a b : U8} : absByte a = absByte b ↔ a = b := by
  constructor
  · intro h
    have h' := congrArg Char.toNat h
    simp only [absByte, toNat_ofNat_byte _ (u8_lt a), toNat_ofNat_byte _ (u8_lt b)] at h'
    scalar_tac
  · intro h; rw [h]

theorem absText_inj {a b : Slice U8} : absText a = absText b ↔ a = b := by
  constructor
  · intro h
    have hv : a.val = b.val := by
      apply List.map_injective_iff.mpr _ h
      intro x y hxy
      exact absByte_inj.mp hxy
    exact Slice.ext _ _ hv
  · intro h; rw [h]

theorem absString_inj {a b : Slice U8} : absString a = absString b ↔ a = b := by
  constructor
  · intro h
    have := congrArg String.toList h
    simp only [absString, String.toList_ofList] at this
    exact absText_inj.mp this
  · intro h; rw [h]

@[simp] theorem absText_length (s : Slice U8) : (absText s).length = s.length := by
  simp [absText, Slice.length]

theorem absText_getElem? (s : Slice U8) (i : Nat) :
    (absText s)[i]? = (s.val[i]?).map absByte := by
  simp only [absText, List.getElem?_map]

example : absI32 0#i32 = 0 := by decide
example : absI32 7#i32 = 7 := by rfl

end UpCoreAttributes
