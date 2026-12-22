-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Common

/-!
# Byte-order arithmetic for the 16-byte `UUID`

`core::num::{u64,u128}::{to,from}_be_bytes` are modelled by Aeneas through `BitVec.toLEBytes` and
`BitVec.fromLEBytes`. This module relates them to the little-endian value `leVal` of a byte list
and to `leBytes k n`, the `k` low-order octets of `n`, least significant first. Both are defined
here; nothing is taken from a wire format.
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUuid
open UpCoreStatusHex
set_option linter.unusedSimpArgs false

/-- A Rust `[u8; N]` as a list of octets. -/
def absArr {n : Usize} (a : Array U8 n) : List UInt8 := a.val.map fun x => UInt8.ofNat x.val

/-- Little-endian value of a byte list. -/
def leVal : List UInt8 → Nat
  | [] => 0
  | x :: xs => x.toNat + 256 * leVal xs

/-- The `k` low-order octets of `n`, least significant first. -/
def leBytes : Nat → Nat → List UInt8
  | 0, _ => []
  | k + 1, n => UInt8.ofNat n :: leBytes k (n / 256)

theorem leVal_lt : ∀ (l : List UInt8), leVal l < 2 ^ (8 * l.length)
  | [] => by simp [leVal]
  | x :: xs => by
    have ih := leVal_lt xs
    have hx := x.toNat_lt
    show x.toNat + 256 * leVal xs < 2 ^ (8 * (xs.length + 1))
    rw [Nat.mul_succ, Nat.pow_add]
    have h8 : (2 : Nat) ^ 8 = 256 := by norm_num
    rw [h8]
    omega

/-- `BitVec.fromLEBytes` reads the little-endian value. -/
theorem fromLEBytes_toNat : ∀ (l : List U8),
    (BitVec.fromLEBytes (l.map U8.bv)).toNat = leVal (l.map fun x => UInt8.ofNat x.val)
  | [] => by simp only [leVal, List.map_nil]; rfl
  | x :: xs => by
    have ih := fromLEBytes_toNat xs
    have hr := (BitVec.fromLEBytes (xs.map U8.bv)).isLt
    simp only [List.length_map] at hr
    rw [List.map_cons, BitVec.fromLEBytes]
    simp only [BitVec.toNat_or, BitVec.toNat_setWidth, BitVec.toNat_shiftLeft, List.length_cons,
      List.length_map]
    have hx : x.bv.toNat < 2 ^ 8 := x.bv.isLt
    set v := (BitVec.fromLEBytes (List.map U8.bv xs)).toNat with hv
    set P := (2 : Nat) ^ (8 * xs.length) with hP
    have hpow : (2 : Nat) ^ (8 * (xs.length + 1)) = P * 256 := by
      rw [hP, Nat.mul_succ, Nat.pow_add]
    rw [hpow]
    have h1 : x.bv.toNat % (P * 256) = x.bv.toNat := Nat.mod_eq_of_lt (by
      have : 1 ≤ P := Nat.one_le_two_pow; nlinarith)
    have h2 : v % (P * 256) = v := Nat.mod_eq_of_lt (by nlinarith)
    have h3 : (v <<< 8) % (P * 256) = v * 256 := by
      rw [Nat.shiftLeft_eq]; apply Nat.mod_eq_of_lt; nlinarith
    rw [h1, h2, h3, Nat.lor_comm, show v * 256 = 2 ^ 8 * v by ring,
      ← Nat.two_pow_add_eq_or_of_lt hx, ih]
    simp only [List.map_cons, leVal, UInt8.toNat_ofNat']
    have : x.val = x.bv.toNat := rfl
    rw [← this, Nat.mod_eq_of_lt (by scalar_tac)]
    ring

/-- `BitVec.toLEBytes` writes `leBytes`. -/
theorem toLEBytes_leBytes : ∀ (m w : Nat) (b : BitVec w), w = 8 * m →
    (BitVec.toLEBytes b).map (fun y => UInt8.ofNat y.toNat) = leBytes m b.toNat
  | 0, w, b, h => by subst h; simp [BitVec.toLEBytes, leBytes]
  | m + 1, w, b, h => by
    rw [BitVec.toLEBytes, ite_eq_left_of_eq_true _ _ (eq_true (show w > 0 by omega)), List.map_cons,
      leBytes]
    have ih := toLEBytes_leBytes m (w - 8) ((b >>> 8).setWidth (w - 8)) (by omega)
    rw [ih]
    congr 1
    · apply UInt8.toNat_inj.mp
      simp [BitVec.toNat_setWidth]
    · congr 1
      simp only [BitVec.toNat_setWidth, BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow]
      apply Nat.mod_eq_of_lt
      have := b.isLt
      have hw : (2 : Nat) ^ w = 2 ^ (w - 8) * 2 ^ 8 := by rw [← Nat.pow_add]; congr 1; omega
      rw [hw] at this
      exact Nat.div_lt_of_lt_mul (by simpa [Nat.mul_comm] using this)

theorem from_be_bytes64_val (a : Array U8 8#usize) :
    (core.num.U64.from_be_bytes a).val = leVal ((a.val.map (fun x => UInt8.ofNat x.val)).reverse) := by
  rw [← List.map_reverse, ← fromLEBytes_toNat]
  simp only [core.num.U64.from_be_bytes, UScalar.val, BitVec.toNat_cast, BitVec.fromBEBytes,
    List.map_reverse]
  rw [List.map_reverse]

theorem from_be_bytes128_val (a : Array U8 16#usize) :
    (core.num.U128.from_be_bytes a).val = leVal ((a.val.map (fun x => UInt8.ofNat x.val)).reverse) := by
  rw [← List.map_reverse, ← fromLEBytes_toNat]
  simp only [core.num.U128.from_be_bytes, UScalar.val, BitVec.toNat_cast, BitVec.fromBEBytes,
    List.map_reverse]
  rw [List.map_reverse]

theorem to_be_bytes64_val (v : U64) :
    (core.num.U64.to_be_bytes v).val.map (fun x => UInt8.ofNat x.val) = (leBytes 8 v.val).reverse := by
  simp only [core.num.U64.to_be_bytes, Array.from_val, List.map_map, BitVec.toBEBytes,
    List.map_reverse]
  congr 1
  exact toLEBytes_leBytes 8 64 v.bv rfl

theorem leVal_append : ∀ (a b : List UInt8), leVal (a ++ b) = leVal a + 256 ^ a.length * leVal b
  | [], b => by simp [leVal]
  | x :: xs, b => by
    simp only [List.cons_append, leVal, leVal_append xs b, List.length_cons, Nat.pow_succ]
    ring

theorem leVal_leBytes : ∀ (k n : Nat), leVal (leBytes k n) = n % 256 ^ k
  | 0, n => by simp [leBytes, leVal, Nat.mod_one]
  | k + 1, n => by
    rw [leBytes, leVal, leVal_leBytes k (n / 256), Nat.pow_succ', Nat.mod_mul]
    simp only [UInt8.toNat_ofNat']

theorem leBytes_add : ∀ (a b n : Nat), leBytes (a + b) n = leBytes a n ++ leBytes b (n / 256 ^ a)
  | 0, b, n => by simp [leBytes]
  | a + 1, b, n => by
    rw [show a + 1 + b = (a + b) + 1 by omega, leBytes, leBytes_add a b (n / 256), leBytes]
    simp [Nat.div_div_eq_div_mul, Nat.pow_succ, Nat.mul_comm]

theorem leBytes_mod : ∀ (k n : Nat), leBytes k (n % 256 ^ k) = leBytes k n
  | 0, n => by simp [leBytes]
  | k + 1, n => by
    rw [leBytes, leBytes]
    congr 1
    · apply UInt8.toNat_inj.mp
      simp [Nat.pow_succ, Nat.mod_mod_of_dvd _ (Dvd.intro_left _ rfl)]
    · rw [← leBytes_mod k (n / 256), ← leBytes_mod k ((n % 256 ^ (k + 1)) / 256)]
      congr 1
      rw [Nat.pow_succ', Nat.mod_mul_right_div_self, Nat.mod_mod]

theorem leBytes_leVal : ∀ (l : List UInt8), leBytes l.length (leVal l) = l
  | [] => by simp [leBytes]
  | x :: xs => by
    rw [List.length_cons, leBytes, leVal]
    have hx := x.toNat_lt
    congr 1
    · apply UInt8.toNat_inj.mp; simp
    · rw [show (x.toNat + 256 * leVal xs) / 256 = leVal xs by omega]
      exact leBytes_leVal xs

@[simp] theorem leBytes_length : ∀ (k n : Nat), (leBytes k n).length = k
  | 0, _ => rfl
  | k + 1, n => by rw [leBytes, List.length_cons, leBytes_length k]

end UpCoreUuid
