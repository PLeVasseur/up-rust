-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs

/-!
# Shared refinement vocabulary

`ok_of_spec` turns Aeneas's total-correctness triple `m ⦃ r => P r ⦄` into the plain statement
`∃ r, m = ok r ∧ P r`: the extracted Rust function terminates without panic, overflow or
divergence, and its result satisfies `P`.
-/

open Aeneas Aeneas.Std Result

namespace UpCoreStatusHex

theorem ok_of_spec {α} {m : Result α} {p : α → Prop} (h : WP.spec m p) : ∃ r, m = ok r ∧ p r := by
  revert h
  refine Result.cases (motive := fun m => WP.spec m p → ∃ r, m = ok r ∧ p r) m ?_ ?_ ?_
  · intro r h; exact ⟨r, rfl, by simpa using h⟩
  · intro i k h; simp at h
  · intro h; simp at h

/-- Rust `&[u8]` as the spec's `Bytes` (`List UInt8`). -/
def absBytes (s : Slice U8) : List UInt8 := s.val.map fun x => UInt8.ofNat x.val

/-- ASCII text: each byte is the character with that code point. -/
def absChars (s : List U8) : List Char := s.map fun x => Char.ofNat x.val

/-- The successful value of a Rust `Result`, forgetting the error. -/
def okValue {α ε} : core.result.Result α ε → Option α
  | .Ok a => some a
  | .Err _ => none

/-- The error of a Rust `Result`, forgetting the successful value. -/
def errValue {α ε} : core.result.Result α ε → Option ε
  | .Ok _ => none
  | .Err e => some e

@[simp] theorem okValue_ok {α ε} (a : α) : okValue (core.result.Result.Ok a : core.result.Result α ε) = some a := rfl
@[simp] theorem okValue_err {α ε} (e : ε) : okValue (core.result.Result.Err e : core.result.Result α ε) = none := rfl
@[simp] theorem errValue_ok {α ε} (a : α) : errValue (core.result.Result.Ok a : core.result.Result α ε) = none := rfl
@[simp] theorem errValue_err {α ε} (e : ε) : errValue (core.result.Result.Err e : core.result.Result α ε) = some e := rfl

@[simp] theorem absBytes_length (s : Slice U8) : (absBytes s).length = s.length := by
  simp [absBytes, Slice.length]

theorem u8_ofNat_inj {a b : U8} (h : UInt8.ofNat a.val = UInt8.ofNat b.val) : a = b := by
  have ha := a.hBounds
  have hb := b.hBounds
  have h1 : (UInt8.ofNat a.val).toNat = (UInt8.ofNat b.val).toNat := by rw [h]
  simp only [UInt8.toNat_ofNat'] at h1
  simp only [UScalarTy.U8_numBits_eq] at ha hb
  apply UScalar.eq_of_val_eq
  have : (2 : Nat) ^ 8 = 256 := by norm_num
  rw [this] at ha hb
  omega

theorem map_u8_inj {l1 l2 : List U8}
    (h : l1.map (fun x => UInt8.ofNat x.val) = l2.map (fun x => UInt8.ofNat x.val)) : l1 = l2 := by
  induction l1 generalizing l2 with
  | nil => cases l2 <;> simp_all
  | cons a t ih =>
    cases l2 with
    | nil => simp at h
    | cons b u =>
      simp only [List.map_cons, List.cons.injEq] at h
      rw [u8_ofNat_inj h.1, ih h.2]

theorem absBytes_inj {a b : Slice U8} (h : absBytes a = absBytes b) : a = b := by
  apply Slice.ext
  exact map_u8_inj h

theorem u64_size : U64.size = 2 ^ 64 := by rw [U64.size_def, U64.numBits_def]; rfl
theorem u32_size : U32.size = 2 ^ 32 := by rw [U32.size_def, U32.numBits_def]; rfl
theorem u16_size : U16.size = 2 ^ 16 := by rw [U16.size_def, U16.numBits_def]; rfl
theorem u8_size : U8.size = 2 ^ 8 := by rw [U8.size_def, U8.numBits_def]; rfl

theorem usize_size_ge : 2 ^ 32 ≤ UScalar.size .Usize := by
  rw [UScalar.size_def]
  cases System.Platform.numBits_eq <;> simp [*]

theorem usize_max_eq : Usize.max + 1 = UScalar.size .Usize := by
  rw [Usize.max_def, Usize.numBits_def, UScalar.size_def]
  have : 0 < 2 ^ UScalarTy.Usize.numBits := by simp
  omega

/-- A `usize` wrapping addition that provably stays in range is an exact addition. -/
theorem usize_wadd (a b : Usize) (h : a.val + b.val ≤ Usize.max) :
    (core.num.Usize.wrapping_add a b).val = a.val + b.val := by
  rw [core.num.Usize.wrapping_add_val_eq]
  apply Nat.mod_eq_of_lt
  have := usize_max_eq
  omega

theorem slice_len_le_max {α} (s : Slice α) : s.length ≤ Usize.max := by
  have := s.property; simp [Slice.length] at *

end UpCoreStatusHex
