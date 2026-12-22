-- SPDX-License-Identifier: Apache-2.0
import UPProtocol.Spec.Basics.UUID
import UpCoreStatusHex.Common

/-!
# RFC 9562 text: the frozen `UUID.parse?` (split on `-`) equals a positional reader

`parse?` splits its input on `-` and demands exactly five groups of lengths 8-4-4-4-12.
`posParse` instead checks the length 36 and the four dash positions and reads the five fixed
slices. `parse?_eq_posParse` proves the two equal on every character list; the Rust reader is then
proved against `posParse`.
-/

open UPProtocol.Basics

namespace UpCoreUuid
open UpCoreStatusHex
set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- The slice `l[i..j]`. -/
def subl (l : List Char) (i j : Nat) : List Char := (l.drop i).take (j - i)

/-- The five group reads and the word layout of `UUID.parse?`. -/
def combine (a b c d e : List Char) : Option UUID :=
  (Hex.read? 8 a).bind fun x => (Hex.read? 4 b).bind fun y => (Hex.read? 4 c).bind fun z =>
  (Hex.read? 4 d).bind fun w => (Hex.read? 12 e).bind fun v =>
    some ⟨Fin.ofNat _ (x * 2 ^ 32 + y * 65536 + z), Fin.ofNat _ (w * 2 ^ 48 + v)⟩

/-- Length 36 with dashes at offsets 8, 13, 18 and 23. -/
def posOK (l : List Char) : Prop :=
  l.length = 36 ∧ l[8]? = some '-' ∧ l[13]? = some '-' ∧ l[18]? = some '-' ∧ l[23]? = some '-'

instance (l : List Char) : Decidable (posOK l) := by unfold posOK; infer_instance

/-- The positional reader. -/
def posParse (l : List Char) : Option UUID :=
  if posOK l then combine (subl l 0 8) (subl l 9 13) (subl l 14 18) (subl l 19 23) (subl l 24 36)
  else none

theorem parse_unfold (s : String) : UUID.parse? s = match s.toList.splitOn '-' with
    | [a, b, c, d, e] =>
      if [a.length, b.length, c.length, d.length, e.length] = [8, 4, 4, 4, 12] then
        combine a b c d e else none
    | _ => none := by
  unfold UUID.parse?
  split
  · rename_i heq
    rw [heq]
    simp only [guard]
    split <;> rfl
  · rename_i hne
    split
    · rename_i a b c d e heq; exact absurd heq (hne a b c d e)
    · rfl

theorem read?_all {w : Nat} {s : List Char} {v : Nat} (h : Hex.read? w s = some v) :
    s.all Char.isHexDigit = true := by
  unfold Hex.read? at h
  split at h
  · rename_i hc; exact hc.2.2
  · simp at h

theorem read?_len {w : Nat} {s : List Char} {v : Nat} (h : Hex.read? w s = some v) :
    s.length ≤ w := by
  unfold Hex.read? at h
  split at h
  · rename_i hc; exact hc.2.1
  · simp at h

theorem no_dash {s : List Char} (h : s.all Char.isHexDigit = true) : '-' ∉ s := by
  intro hm
  have := List.all_eq_true.mp h '-' hm
  revert this; decide

theorem combine_some {a b c d e : List Char} {r : UUID} (h : combine a b c d e = some r) :
    '-' ∉ a ∧ '-' ∉ b ∧ '-' ∉ c ∧ '-' ∉ d ∧ '-' ∉ e := by
  unfold combine at h
  cases ha : Hex.read? 8 a <;> simp [ha] at h
  cases hb : Hex.read? 4 b <;> simp [hb] at h
  cases hc : Hex.read? 4 c <;> simp [hc] at h
  cases hd : Hex.read? 4 d <;> simp [hd] at h
  cases he : Hex.read? 12 e <;> simp [he] at h
  exact ⟨no_dash (read?_all ha), no_dash (read?_all hb), no_dash (read?_all hc),
    no_dash (read?_all hd), no_dash (read?_all he)⟩

/-- The five groups joined by dashes. -/
def joinG (a b c d e : List Char) : List Char := a ++ '-' :: b ++ '-' :: c ++ '-' :: d ++ '-' :: e

theorem intercalate5 (a b c d e : List Char) : ['-'].intercalate [a, b, c, d, e] = joinG a b c d e := by
  simp [List.intercalate, joinG]

theorem drop_dash (l : List Char) (i : Nat) (h : l[i]? = some '-') :
    l.drop i = '-' :: l.drop (i + 1) := by
  have hi : i < l.length := by
    by_contra hc; rw [List.getElem?_eq_none (by omega)] at h; simp at h
  rw [List.drop_eq_getElem_cons hi]
  rw [List.getElem?_eq_getElem hi] at h
  simp only [Option.some.injEq] at h
  rw [h]

theorem seg (l : List Char) (i k : Nat) (h : l[i + k]? = some '-') :
    l.drop i = (l.drop i).take k ++ '-' :: l.drop (i + k + 1) := by
  conv => lhs; rw [← List.take_append_drop k (l.drop i)]
  rw [List.drop_drop, drop_dash l (i + k) h]

theorem joinG_pos (a b c d e : List Char) (ha : a.length = 8) (hb : b.length = 4)
    (hc : c.length = 4) (hd : d.length = 4) (he : e.length = 12) :
    posOK (joinG a b c d e) ∧ subl (joinG a b c d e) 0 8 = a ∧ subl (joinG a b c d e) 9 13 = b ∧
      subl (joinG a b c d e) 14 18 = c ∧ subl (joinG a b c d e) 19 23 = d ∧
      subl (joinG a b c d e) 24 36 = e := by
  have hj : joinG a b c d e = a ++ '-' :: (b ++ '-' :: (c ++ '-' :: (d ++ '-' :: e))) := by
    simp [joinG]
  have d9 : (joinG a b c d e).drop 9 = b ++ '-' :: (c ++ '-' :: (d ++ '-' :: e)) := by
    rw [hj, show 9 = 8 + 1 from rfl, ← List.drop_drop, List.drop_left' ha]; rfl
  have d14 : (joinG a b c d e).drop 14 = c ++ '-' :: (d ++ '-' :: e) := by
    rw [show 14 = 9 + 4 + 1 from rfl, ← List.drop_drop, ← List.drop_drop, d9, List.drop_left' hb]; rfl
  have d19 : (joinG a b c d e).drop 19 = d ++ '-' :: e := by
    rw [show 19 = 14 + 4 + 1 from rfl, ← List.drop_drop, ← List.drop_drop, d14, List.drop_left' hc]; rfl
  have d24 : (joinG a b c d e).drop 24 = e := by
    rw [show 24 = 19 + 4 + 1 from rfl, ← List.drop_drop, ← List.drop_drop, d19, List.drop_left' hd]; rfl
  refine ⟨⟨?_, ?_, ?_, ?_, ?_⟩, ?_, ?_, ?_, ?_, ?_⟩
  · rw [hj]; simp [ha, hb, hc, hd, he]
  · rw [hj, List.getElem?_append_right (by omega), ha]; rfl
  · rw [show 13 = 9 + 4 from rfl, ← List.getElem?_drop, d9, List.getElem?_append_right (by omega), hb]; rfl
  · rw [show 18 = 14 + 4 from rfl, ← List.getElem?_drop, d14, List.getElem?_append_right (by omega), hc]; rfl
  · rw [show 23 = 19 + 4 from rfl, ← List.getElem?_drop, d19, List.getElem?_append_right (by omega), hd]; rfl
  · simp only [subl, List.drop_zero]; rw [hj]; exact List.take_left' ha
  · simp only [subl]; rw [d9]; exact List.take_left' hb
  · simp only [subl]; rw [d14]; exact List.take_left' hc
  · simp only [subl]; rw [d19]; exact List.take_left' hd
  · simp only [subl]; rw [d24]; exact List.take_of_length_le (by omega)

/-- A positionally valid list is the dash-join of its slices. -/
theorem pos_join (l : List Char) (h : posOK l) :
    l = joinG (subl l 0 8) (subl l 9 13) (subl l 14 18) (subl l 19 23) (subl l 24 36) := by
  obtain ⟨hl, h8, h13, h18, h23⟩ := h
  have s0 := seg l 0 8 h8
  have s9 := seg l 9 4 h13
  have s14 := seg l 14 4 h18
  have s19 := seg l 19 4 h23
  have e24 : subl l 24 36 = l.drop 24 := by
    simp only [subl]; exact List.take_of_length_le (by simp; omega)
  simp only [List.drop_zero] at s0
  rw [e24]
  simp only [subl, joinG, List.drop_zero, show (36 : Nat) - 24 = 12 from rfl]
  conv => lhs; rw [s0, s9, s14, s19]
  simp

theorem parse?_eq_posParse (l : List Char) : UUID.parse? (String.ofList l) = posParse l := by
  rw [parse_unfold, String.toList_ofList]
  -- (spec some ⇒ positional some) and (positional some ⇒ spec some)
  cases hp : posParse l with
  | some r =>
    unfold posParse at hp
    split at hp
    · rename_i hok
      have hnd := combine_some hp
      have hj := pos_join l hok
      have hsplit : l.splitOn '-' = [subl l 0 8, subl l 9 13, subl l 14 18, subl l 19 23, subl l 24 36] := by
        conv => lhs; rw [hj]
        rw [← intercalate5]
        apply List.splitOn_intercalate
        · intro g hg
          simp only [List.mem_cons, List.mem_nil_iff, or_false] at hg
          rcases hg with rfl | rfl | rfl | rfl | rfl
          exacts [hnd.1, hnd.2.1, hnd.2.2.1, hnd.2.2.2.1, hnd.2.2.2.2]
        · simp
      rw [hsplit]
      have hlen := hok.1
      simp only
      have l1 : (subl l 0 8).length = 8 := by simp [subl]; omega
      have l2 : (subl l 9 13).length = 4 := by simp [subl]; omega
      have l3 : (subl l 14 18).length = 4 := by simp [subl]; omega
      have l4 : (subl l 19 23).length = 4 := by simp [subl]; omega
      have l5 : (subl l 24 36).length = 12 := by simp [subl]; omega
      simp only [l1, l2, l3, l4, l5, and_self, ↓reduceIte]
      exact hp
    · simp at hp
  | none =>
    split
    · rename_i a b c d e heq
      split
      · rename_i hlen
        simp only [List.cons.injEq, and_true] at hlen
        obtain ⟨la, lb, lc, ld, le⟩ := hlen
        cases hc : combine a b c d e with
        | none => rfl
        | some r =>
          exfalso
          have hj : l = joinG a b c d e := by
            rw [← intercalate5, ← heq, List.intercalate_splitOn]
          obtain ⟨hok, s1, s2, s3, s4, s5⟩ := joinG_pos a b c d e la lb lc ld le
          rw [← hj] at hok s1 s2 s3 s4 s5
          unfold posParse at hp
          simp only [hok, ↓reduceIte, s1, s2, s3, s4, s5, hc] at hp
          simp at hp
      · rfl
    · rfl

end UpCoreUuid
