-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Bytes
import UPProtocol.Spec.Basics.UUID

/-!
# Network byte order: a Rust `UUID` (16 bytes, big-endian) is the spec's two-word `UUID`

`absUuid` reads the first eight bytes as the most significant word and the last eight as the
least significant word, both big-endian. `layout` shows the 16 bytes are exactly the big-endian
encoding of the spec's 128-bit `UUID.key`, and `absUuid_bijective` shows the abstraction loses and
invents nothing. `from_words`, `msb`, `lsb`, `as_u128`, `from_be_bytes`, `to_be_bytes`, and the
manual `PartialEq`, `Ord` and `PartialOrd` are proved against it.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreUuid
open UpCoreStatusHex
set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- Big-endian value of a byte list. -/
def beVal (l : List UInt8) : Nat := leVal l.reverse

/-- A pair of Rust words as the spec's `UUID`. -/
def absWords (m l : U64) : UUID :=
  ⟨⟨m.val, by simpa using m.hBounds⟩, ⟨l.val, by simpa using l.hBounds⟩⟩

/-- A Rust `UUID` as the spec's `UUID`: bytes `0..8` and `8..16`, each big-endian. -/
def absUuid (u : uuid.UUID) : UUID :=
  ⟨Fin.ofNat _ (beVal ((absArr u.bytes).take 8)), Fin.ofNat _ (beVal ((absArr u.bytes).drop 8))⟩

theorem beVal_lt8 (l : List UInt8) (h : l.length = 8) : beVal l < 2 ^ 64 := by
  have := leVal_lt l.reverse
  simpa [beVal, h] using this

@[simp] theorem absArr_length (b : Array U8 16#usize) : (absArr b).length = 16 := by
  simp [absArr]

theorem absUuid_msb_val (u : uuid.UUID) : (absUuid u).msb.val = beVal ((absArr u.bytes).take 8) := by
  simp only [absUuid, Fin.val_ofNat]
  exact Nat.mod_eq_of_lt (beVal_lt8 _ (by simp))

theorem absUuid_lsb_val (u : uuid.UUID) : (absUuid u).lsb.val = beVal ((absArr u.bytes).drop 8) := by
  simp only [absUuid, Fin.val_ofNat]
  exact Nat.mod_eq_of_lt (beVal_lt8 _ (by simp))

/-- The 16 bytes are the big-endian encoding of the spec's 128-bit key. -/
theorem layout (u : uuid.UUID) : (leBytes 16 (absUuid u).key).reverse = absArr u.bytes := by
  set A := absArr u.bytes with hA
  have hm := absUuid_msb_val u
  have hl := absUuid_lsb_val u
  have hlb : beVal (A.drop 8) < 2 ^ 64 := beVal_lt8 _ (by simp [hA])
  have hk : (absUuid u).key = beVal (A.take 8) * 2 ^ 64 + beVal (A.drop 8) := by
    simp only [UUID.key, hm, hl, hA]
  rw [hk, show (16 : Nat) = 8 + 8 from rfl, leBytes_add, List.reverse_append,
    ← leBytes_mod 8 (beVal (A.take 8) * 2 ^ 64 + beVal (A.drop 8))]
  have h1 : (beVal (A.take 8) * 2 ^ 64 + beVal (A.drop 8)) % 256 ^ 8 = beVal (A.drop 8) := by
    rw [show (256 : Nat) ^ 8 = 2 ^ 64 by norm_num]; omega
  have h2 : (beVal (A.take 8) * 2 ^ 64 + beVal (A.drop 8)) / 256 ^ 8 = beVal (A.take 8) := by
    rw [show (256 : Nat) ^ 8 = 2 ^ 64 by norm_num]; omega
  rw [h1, h2]
  have e1 : leBytes 8 (beVal (A.take 8)) = (A.take 8).reverse := by
    have := leBytes_leVal (A.take 8).reverse
    simpa [beVal, hA] using this
  have e2 : leBytes 8 (beVal (A.drop 8)) = (A.drop 8).reverse := by
    have := leBytes_leVal (A.drop 8).reverse
    simpa [beVal, hA] using this
  rw [e1, e2, List.reverse_reverse, List.reverse_reverse, List.take_append_drop]

theorem absArr_injective {n : Usize} (a b : Array U8 n) (h : absArr a = absArr b) : a = b := by
  apply Aeneas.Std.Array.ext
  apply List.map_injective_iff.mpr _ h
  intro x y hxy
  have hx : x.val < 256 := by scalar_tac
  have hy : y.val < 256 := by scalar_tac
  have := congrArg UInt8.toNat hxy
  simp only [UInt8.toNat_ofNat'] at this
  apply UScalar.eq_of_val_eq
  omega

theorem absUuid_injective : Function.Injective absUuid := by
  intro a b h
  have ha := layout a
  have hb := layout b
  rw [h] at ha
  have : a.bytes = b.bytes := absArr_injective _ _ (by rw [← ha, hb])
  cases a; cases b; simp_all

theorem list8 {α} (l : List α) (h : l.length = 8) :
    ∃ a0 a1 a2 a3 a4 a5 a6 a7, l = [a0, a1, a2, a3, a4, a5, a6, a7] := by
  match l, h with
  | [a0, a1, a2, a3, a4, a5, a6, a7], _ => exact ⟨a0, a1, a2, a3, a4, a5, a6, a7, rfl⟩

theorem list16 {α} (l : List α) (h : l.length = 16) :
    ∃ a0 a1 a2 a3 a4 a5 a6 a7 a8 a9 a10 a11 a12 a13 a14 a15,
      l = [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15] := by
  match l, h with
  | [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15], _ =>
    exact ⟨a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15, rfl⟩

/-! ## The public byte-order functions -/

theorem from_words_bytes (m l : U64) :
    uuid.UUID.impl.from_words m l ⦃ r => absArr r.bytes = (leBytes 8 m.val).reverse ++ (leBytes 8 l.val).reverse ⦄ := by
  unfold uuid.UUID.impl.from_words
  simp only [lift, bind_ok]
  have hm := to_be_bytes64_val m
  have hl := to_be_bytes64_val l
  obtain ⟨m0, m1, m2, m3, m4, m5, m6, m7, hmv⟩ := list8 (core.num.U64.to_be_bytes m).val (by simp)
  obtain ⟨l0, l1, l2, l3, l4, l5, l6, l7, hlv⟩ := list8 (core.num.U64.to_be_bytes l).val (by simp)
  step*
  simp only [hmv, hlv] at *
  simp only [List.getElem_cons_zero, List.getElem_cons_succ] at *
  subst_vars
  rw [← hm, ← hl]
  simp [absArr, Array.make_val]

theorem from_words_spec (m l : U64) :
    uuid.UUID.impl.from_words m l ⦃ r => absUuid r = absWords m l ⦄ := by
  apply WP.spec_mono (from_words_bytes m l)
  intro r hr
  have hmb := m.hBounds
  have hlb := l.hBounds
  simp only [UScalarTy.U64_numBits_eq] at hmb hlb
  simp only [absUuid, absWords, UUID.mk.injEq, hr]
  have ht : ((leBytes 8 m.val).reverse ++ (leBytes 8 l.val).reverse).take 8 = (leBytes 8 m.val).reverse :=
    List.take_left' (by simp)
  have hd : ((leBytes 8 m.val).reverse ++ (leBytes 8 l.val).reverse).drop 8 = (leBytes 8 l.val).reverse :=
    List.drop_left' (by simp)
  rw [ht, hd]
  simp only [beVal, List.reverse_reverse, leVal_leBytes]
  constructor <;> apply Fin.ext <;> simp [Fin.val_ofNat, Nat.mod_eq_of_lt, hmb, hlb]

theorem absUuid_bijective : Function.Bijective absUuid := by
  refine ⟨absUuid_injective, fun y => ?_⟩
  have hm : (UScalar.ofNatCore (ty := .U64) y.msb.val (by simpa using y.msb.isLt)).val = y.msb.val :=
    UScalar.ofNatCore_val_eq _
  have hl : (UScalar.ofNatCore (ty := .U64) y.lsb.val (by simpa using y.lsb.isLt)).val = y.lsb.val :=
    UScalar.ofNatCore_val_eq _
  obtain ⟨r, _, hr⟩ := ok_of_spec (from_words_spec
    (UScalar.ofNatCore y.msb.val (by simpa using y.msb.isLt))
    (UScalar.ofNatCore y.lsb.val (by simpa using y.lsb.isLt)))
  refine ⟨r, ?_⟩
  rw [hr]
  simp only [absWords, hm, hl]

theorem msb_spec (u : uuid.UUID) : uuid.UUID.impl.msb u ⦃ r => r.val = (absUuid u).msb.val ⦄ := by
  unfold uuid.UUID.impl.msb
  obtain ⟨b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15, hb⟩ :=
    list16 u.bytes.val (by simp)
  step*
  rw [absUuid_msb_val, from_be_bytes64_val]
  simp_all only [List.getElem_cons_zero, List.getElem_cons_succ]
  simp [beVal, absArr, Array.make_val, hb]

theorem lsb_spec (u : uuid.UUID) : uuid.UUID.impl.lsb u ⦃ r => r.val = (absUuid u).lsb.val ⦄ := by
  unfold uuid.UUID.impl.lsb
  obtain ⟨b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15, hb⟩ :=
    list16 u.bytes.val (by simp)
  step*
  rw [absUuid_lsb_val, from_be_bytes64_val]
  simp_all only [List.getElem_cons_zero, List.getElem_cons_succ]
  simp [beVal, absArr, Array.make_val, hb]

theorem as_u128_spec (u : uuid.UUID) : uuid.UUID.impl.as_u128 u ⦃ r => r.val = (absUuid u).key ⦄ := by
  unfold uuid.UUID.impl.as_u128
  simp only [WP.spec_ok]
  rw [from_be_bytes128_val]
  have hm := absUuid_msb_val u
  have hl := absUuid_lsb_val u
  simp only [UUID.key, hm, hl]
  set A := absArr u.bytes with hA
  have hsplit : (u.bytes.val.map (fun x => UInt8.ofNat x.val)).reverse =
      (A.drop 8).reverse ++ (A.take 8).reverse := by
    rw [← List.reverse_append, List.take_append_drop]; rfl
  rw [hsplit, leVal_append]
  simp only [beVal, List.length_reverse, List.length_drop, hA, absArr_length]
  norm_num
  ring

theorem from_be_bytes_spec (b : Array U8 16#usize) :
    uuid.UUID.impl.from_be_bytes b ⦃ r => r.bytes = b ∧ (leBytes 16 (absUuid r).key).reverse = absArr b ⦄ := by
  simp only [uuid.UUID.impl.from_be_bytes, WP.spec_ok, true_and]
  exact layout ⟨b⟩

theorem to_be_bytes_spec (u : uuid.UUID) :
    uuid.UUID.impl.to_be_bytes u ⦃ r => r = u.bytes ∧ absArr r = (leBytes 16 (absUuid u).key).reverse ⦄ := by
  simp only [uuid.UUID.impl.to_be_bytes, WP.spec_ok, true_and]
  exact (layout u).symm

theorem uuid_clone_spec (x : uuid.UUID) : uuid.UUID.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  simp [uuid.UUID.Insts.CoreCloneClone.clone]

/-! ## Equality and ordering follow the 128-bit key -/

theorem key_injective : Function.Injective UUID.key := by
  intro x y h
  have hx := x.lsb.isLt
  have hy := y.lsb.isLt
  simp only [UUID.key] at h
  have hm : x.msb.val = y.msb.val := by omega
  have hl : x.lsb.val = y.lsb.val := by omega
  cases x; cases y
  simp only [UUID.mk.injEq]
  exact ⟨Fin.ext hm, Fin.ext hl⟩

theorem uuid_eq_spec (a b : uuid.UUID) :
    uuid.UUID.Insts.CoreCmpPartialEqUUID.eq a b ⦃ r =>
      (r = true ↔ a = b) ∧ (r = true ↔ absUuid a = absUuid b) ⦄ := by
  unfold uuid.UUID.Insts.CoreCmpPartialEqUUID.eq
  step with as_u128_spec as ⟨x, hx⟩
  step with as_u128_spec as ⟨y, hy⟩
  have e1 : x = y ↔ absUuid a = absUuid b := by
    constructor
    · intro h; apply key_injective; rw [← hx, ← hy, h]
    · intro h; apply UScalar.eq_of_val_eq; rw [hx, hy, h]
  have e2 : absUuid a = absUuid b ↔ a = b :=
    ⟨fun h => absUuid_injective h, fun h => by rw [h]⟩
  simp only [WP.spec_ok, decide_eq_true_eq]
  exact ⟨e1.trans e2, e1⟩

theorem uuid_cmp_spec (a b : uuid.UUID) :
    uuid.UUID.Insts.CoreCmpOrd.cmp a b ⦃ r => r = compare (absUuid a).key (absUuid b).key ⦄ := by
  unfold uuid.UUID.Insts.CoreCmpOrd.cmp
  step with as_u128_spec as ⟨x, hx⟩
  step with as_u128_spec as ⟨y, hy⟩
  rw [← hx, ← hy]
  split
  · rename_i h
    have : x.val < y.val := by scalar_tac
    simp [Nat.compare_eq_lt.mpr this]
  · rename_i h
    split
    · rename_i h2
      subst h2
      simp
    · rename_i h2
      have : y.val < x.val := by
        have : x.val ≠ y.val := fun e => h2 (UScalar.eq_of_val_eq e)
        scalar_tac
      simp [Nat.compare_eq_gt.mpr this]

theorem uuid_partial_cmp_spec (a b : uuid.UUID) :
    uuid.UUID.Insts.CoreCmpPartialOrdUUID.partial_cmp a b ⦃ r =>
      r = some (compare (absUuid a).key (absUuid b).key) ⦄ := by
  unfold uuid.UUID.Insts.CoreCmpPartialOrdUUID.partial_cmp
  step with uuid_cmp_spec as ⟨o, ho⟩
  simp [ho]

end UpCoreUuid
