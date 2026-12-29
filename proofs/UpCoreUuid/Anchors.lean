-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Uuid
import UpCoreUuid.Issuer

/-!
# Spec anchors for the UUID headline theorems

The headline theorems in `UpCoreUuid.Headline` state every result in terms of a definition from
the pinned `UPProtocol.Spec.Basics.UUID` module (`UUID.parse?`, `UUID.text`, `UUID.key`,
`UUID.msb`, `V7`, `V7.pack`, `V7.next?`, `History`, `issue?`, `commit`). This file holds the
bridge lemmas that connect the per-function triples to those definitions:

* every text refusal of the Rust reader is a refusal of the spec reader `UUID.parse?`;
* a missing hyphen at a separator offset is a spec refusal;
* issuing strictly increases the 128-bit key (`UUID.key`) over the previous newest entry, which
  is the Rust-level form of the spec's monotonicity claim for one issuer.

Nothing here imports any wire-format module.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreUuid
open UpCoreStatusHex

/-! ## Text -/

/-- A text that `parse_hyphenated` refuses is also refused by the spec reader `UUID.parse?`. -/
theorem textError_parse? {l : List Char} {e : uuid.UuidError} (h : textError l = some e) :
    UUID.parse? (String.ofList l) = none := by
  rw [parse?_eq_posParse]
  by_contra hp
  have hok : posOK l := by
    by_contra hn
    exact hp (by simp [posParse, hn])
  obtain ⟨h1, h8, h13, h18, h23⟩ := hok
  have c1 : ¬ (l.length ≠ 36) := by omega
  have c2 : ¬ ¬ (l[8]? = some '-' ∧ l[13]? = some '-' ∧ l[18]? = some '-' ∧ l[23]? = some '-') :=
    fun hn => hn ⟨h8, h13, h18, h23⟩
  simp only [textError, c1, c2, hp, ↓reduceIte, reduceCtorEq] at h

/-- A text without a hyphen at one of the separator offsets 8, 13, 18 and 23 is refused by the
spec reader `UUID.parse?`. -/
theorem missing_hyphen_parse? (l : List Char) (i : Nat) (hi : i ∈ [8, 13, 18, 23])
    (h : l[i]? ≠ some '-') : UUID.parse? (String.ofList l) = none := by
  rw [parse?_eq_posParse]
  have hn : ¬ posOK l := by
    rintro ⟨_, h8, h13, h18, h23⟩
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hi
    rcases hi with rfl | rfl | rfl | rfl <;> contradiction
  simp [posParse, hn]

/-! ## Monotonic issue -/

/-- The 128-bit key of a packed UUIDv7. -/
theorem pack_key (x : V7) : (V7.pack x).key =
    (x.unixMs.val * 65536 + 28672 + x.randA.val) * 2 ^ 64 + (2 ^ 63 + x.randB.val) := by
  have h1 := x.unixMs.isLt
  have h2 := x.randA.isLt
  have h3 := x.randB.isLt
  simp only [V7.pack, UUID.key, Fin.val_ofNat]
  rw [Nat.mod_eq_of_lt (by omega), Nat.mod_eq_of_lt (by omega)]
  norm_num

/-- One spec issuer step strictly increases the packed key. -/
theorem next?_key_lt {x y : V7} {now : Fin (2 ^ 48)} {e : Fin (2 ^ 62)}
    (h : x.next? now e = some y) : (V7.pack x).key < (V7.pack y).key := by
  have hb := x.randB.isLt
  have hb' := y.randB.isLt
  have ha := x.randA.isLt
  rw [pack_key, pack_key]
  unfold V7.next? at h
  split at h
  · rename_i hlt
    simp only [Option.some.injEq] at h
    subst h
    have : x.unixMs.val < now.val := hlt
    have : (x.unixMs.val + 1) * 65536 ≤ now.val * 65536 := Nat.mul_le_mul_right _ this
    simp only
    nlinarith
  · split at h
    · rename_i hc
      simp only [Option.some.injEq] at h
      subst h
      simp only [hc.1]
      nlinarith
    · simp at h

/-- Issuing strictly increases the key over the issuer's previous newest entry: if the Rust issuer
represents a history whose newest entry is `p` and `issue` returns `Ok u`, then
`(V7.pack p).key < (absUuid u).key`. The previous UUID that this issuer returned is `V7.pack p`
(`issue_full_spec`), so successive UUIDs of one issuer are strictly increasing. -/
theorem issue_key_increases (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log)
    (p : V7) (hp : log.head? = some p) (rev now entropy : U64) (u : uuid.UUID)
    (s' : uuid.issuer.UuidIssuer)
    (h : uuid.issuer.UuidIssuer.impl.issue s rev now entropy = ok (.Ok u, s')) :
    (V7.pack p).key < (absUuid u).key := by
  obtain ⟨q, hq, hpost, _⟩ := ok_of_spec (issue_full_spec s log hs rev now entropy)
  rw [h] at hq
  simp only [ok.injEq] at hq
  subst hq
  obtain ⟨x, hx, hu, _⟩ := hpost
  rw [hu]
  cases log with
  | nil => simp at hp
  | cons q qs =>
    simp only [List.head?_cons, Option.some.injEq] at hp
    subst hp
    unfold issue? at hx
    split at hx
    · exact next?_key_lt hx
    · simp at hx

end UpCoreUuid
