-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Status
import UpCoreStatusHex.HexDecode

/-!
# Spec anchors for the headline theorems

The headline theorems in `UpCoreStatusHexAllProofs` state every result in terms of a definition
from a pinned `UPProtocol.Spec.Basics.*` module. This file holds the vocabulary and the bridge
lemmas that connect the per-function triples (stated over local helpers) to those definitions.

* `Spec/Basics/Hex.lean`: `Hex.read?` explains every hex refusal and every decoded pair.
* `Spec/Basics/Status.lean`: `RefusalCode` and `refusal?` explain the never-success code.
* `Spec/Basics/Proto.lean` (domain `UStatus` only): `Proto.ofUCode`, `Proto.UStatus` and
  `UStatus.ucode?` explain canonical numbers, status codes and payload bytes.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics

namespace UpCoreStatusHex

/-! ## Hex -/

/-- A field the reader refuses is also refused by the spec reader `Hex.read?`. -/
theorem fieldError_read? {w : Nat} {s : List Char} {e : hex.HexError}
    (h : fieldError w s = some e) : Hex.read? w s = none := by
  unfold fieldError at h
  unfold Hex.read?
  by_cases h1 : 0 < s.length ∧ s.length ≤ w <;> by_cases h2 : s.all Char.isHexDigit = true <;>
    simp_all

/-- A character is a hexadecimal digit exactly when it is a one-digit spec field. -/
theorem read?_one_isSome (c : Char) : (Hex.read? 1 [c]).isSome = c.isHexDigit := by
  by_cases h : c.isHexDigit <;> simp [Hex.read?, h]

theorem all_read?_one (l : List Char) :
    l.all (fun c => (Hex.read? 1 [c]).isSome) = l.all Char.isHexDigit := by
  simp only [read?_one_isSome]

/-- Each value of a successful pair reading is the spec reading of that pair. -/
theorem readPairs_getElem? : ∀ (l : List Char) (vs : List Nat), readPairs l = some vs →
    vs.length = l.length / 2 ∧
      ∀ i, i < vs.length → Hex.read? 2 ((l.drop (2 * i)).take 2) = vs[i]?
  | [], vs, h => by
    simp only [readPairs, Option.some.injEq] at h
    subst h
    simp
  | [_], vs, h => by simp [readPairs] at h
  | a :: b :: t, vs, h => by
    simp only [readPairs] at h
    cases hab : Hex.read? 2 [a, b] with
    | none => simp [hab] at h
    | some v =>
      cases ht : readPairs t with
      | none => simp [hab, ht] at h
      | some ws =>
        simp only [hab, ht, Option.bind_some, Option.map_some, Option.some.injEq] at h
        subst h
        obtain ⟨hlen, hget⟩ := readPairs_getElem? t ws ht
        refine ⟨by simp only [List.length_cons, hlen]; omega, ?_⟩
        intro i hi
        cases i with
        | zero => simp [hab]
        | succ k =>
          rw [show 2 * (k + 1) = 2 * k + 1 + 1 by omega]
          simp only [List.drop_succ_cons, List.getElem?_cons_succ]
          exact hget k (by simp only [List.length_cons] at hi; omega)

/-! ## `UCode` -/

theorem ofUCode_toInt (c : UPProtocol.UCode) : (Proto.ofUCode c).toInt = (c.toNat : Int) := by
  cases c <;> decide

/-- `Proto.ofUCode` is injective: canonical codes have distinct spec numbers. -/
theorem ofUCode_inj {a b : UPProtocol.UCode} : Proto.ofUCode a = Proto.ofUCode b ↔ a = b := by
  constructor
  · intro h
    have h1 := congrArg Int32.toInt h
    rw [ofUCode_toInt, ofUCode_toInt] at h1
    exact (toNat_inj a b).mp (by exact_mod_cast h1)
  · rintro rfl; rfl

/-- The `ucode.proto` enumerator name of a spec status number, through the spec's
`UStatus.ucode?`; empty for a number with no canonical code. -/
def protoNameOf (n : Int32) : String := ((({ code := n } : Proto.UStatus).ucode?).map protoName).getD ""

theorem ucode?_ofUCode (c : UPProtocol.UCode) :
    ({ code := Proto.ofUCode c } : Proto.UStatus).ucode? = some c := by
  cases c <;> decide

theorem protoNameOf_ofUCode (c : UPProtocol.UCode) : protoNameOf (Proto.ofUCode c) = protoName c := by
  simp only [protoNameOf, ucode?_ofUCode, Option.map_some, Option.getD_some]

/-- Success is exactly the code that the spec does not accept as a refusal. -/
theorem refusal?_isNone (c : UPProtocol.UCode) : (refusal? c).isNone = decide (c = .ok) := by
  by_cases h : c = .ok <;> simp [refusal?, h]

/-! ## `UStatusCode` -/

/-- A status code as the spec status that carries only that number. -/
def codeStatus (s : status.UStatusCode) : Proto.UStatus := { code := absI32 s.raw }

theorem codeStatus_eq_iff (a b : status.UStatusCode) :
    codeStatus a = codeStatus b ↔ absI32 a.raw = absI32 b.raw := by
  simp [codeStatus]

end UpCoreStatusHex
