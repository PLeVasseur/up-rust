-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Headline
import UpCoreStatusHex.Witness

/-!
# Non-vacuity witnesses for `up-core`

This is the slice's witness module. It imports `UpCoreStatusHex.Witness` (the `status` and `hex`
witnesses) and adds one witness per `uuid` headline: each witness theorem's proof term is the
headline applied to concrete extracted values, with every premise (`V7wf`, `Represents`)
discharged on those values, so the premises are inhabited and no theorem is vacuous.
`up proofs` checks the shape of each witness in the kernel sweep.

The `example`s at the end (carried from the C5 non-vacuity module) evaluate the extracted Rust
model on the `uuid_string_serialization.feature` rows and reach the accepting branch and every
refusal of the text reader and the issuer, with the values the frozen spec computes.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreUuid.Witness
open UpCoreStatusHex UpCoreUuid UpCoreUuid.Headline

-- Decidable refusal reasons, for evaluating concrete witnesses.
deriving instance DecidableEq for uuid.UuidError

/-- `0189c7a6-8a3c-7123-b456-789abcdef012` as a Rust `UUID`. -/
def idA : uuid.UUID := { bytes := Array.make 16#usize [1#u8, 137#u8, 199#u8, 166#u8, 138#u8, 60#u8, 113#u8, 35#u8, 180#u8, 86#u8, 120#u8, 154#u8, 188#u8, 222#u8, 240#u8, 18#u8] }
/-- `0189c7a6-8a3c-7124-b456-789abcdef012`, one counter step later. -/
def idB : uuid.UUID := { bytes := Array.make 16#usize [1#u8, 137#u8, 199#u8, 166#u8, 138#u8, 60#u8, 113#u8, 36#u8, 180#u8, 86#u8, 120#u8, 154#u8, 188#u8, 222#u8, 240#u8, 18#u8] }
/-- The 16 bytes of `idA`. -/
def bytesA : Array U8 16#usize := Array.make 16#usize [1#u8, 137#u8, 199#u8, 166#u8, 138#u8, 60#u8, 113#u8, 35#u8, 180#u8, 86#u8, 120#u8, 154#u8, 188#u8, 222#u8, 240#u8, 18#u8]
/-- The text of `idA`. -/
def textA : Slice U8 := Slice.from [48#u8, 49#u8, 56#u8, 57#u8, 99#u8, 55#u8, 97#u8, 54#u8, 45#u8, 56#u8, 97#u8, 51#u8, 99#u8, 45#u8, 55#u8, 49#u8, 50#u8, 51#u8, 45#u8, 98#u8, 52#u8, 53#u8, 54#u8, 45#u8, 55#u8, 56#u8, 57#u8, 97#u8, 98#u8, 99#u8, 100#u8, 101#u8, 102#u8, 48#u8, 49#u8, 50#u8] (by scalar_tac)
/-- The text of `idA` as a Rust `str`. -/
def strA : Str := (textA : Slice U8)
/-- The UUIDv7 fields `(1000, 5, 42)`. -/
def state7 : uuid.issuer.UuidV7State := ⟨1000#u64, 5#u16, 42#u64⟩

theorem state7_wf : V7wf state7 := by simp [V7wf, state7]

/-- An issuer that has issued once, with newest entry `state7`. -/
def issuer1 : uuid.issuer.UuidIssuer := ⟨some state7, 1#u64⟩
/-- The one-entry history that `issuer1` represents. -/
def log1 : History := [absV7 state7]

theorem issuer1_rep : Represents issuer1 log1 := by
  refine ⟨by simp [issuer1, log1], by simp [issuer1, log1], ?_⟩
  intro y hy
  simp only [issuer1, Option.mem_def, Option.some.injEq] at hy
  subst hy
  exact state7_wf

theorem unix_ms_limit_w : type_of% unix_ms_limit_refines := unix_ms_limit_refines

theorem entropy_limit_w : type_of% entropy_limit_refines := entropy_limit_refines

theorem uuid_error_clone_w : type_of% (uuid_error_clone_refines uuid.UuidError.MisplacedHyphen) :=
  uuid_error_clone_refines uuid.UuidError.MisplacedHyphen

theorem uuid_error_eq_w : type_of% (uuid_error_eq_refines uuid.UuidError.InvalidDigit uuid.UuidError.InvalidDigit) :=
  uuid_error_eq_refines uuid.UuidError.InvalidDigit uuid.UuidError.InvalidDigit

theorem hyphen_at_w : type_of% (hyphen_at_refines textA 8#usize) :=
  hyphen_at_refines textA 8#usize

theorem uuid_clone_w : type_of% (uuid_clone_refines idA) := uuid_clone_refines idA

theorem from_be_bytes_w : type_of% (from_be_bytes_refines bytesA) := from_be_bytes_refines bytesA

theorem to_be_bytes_w : type_of% (to_be_bytes_refines idA) := to_be_bytes_refines idA

theorem from_words_w : type_of% (from_words_refines 0x0189c7a68a3c7123#u64 0xb456789abcdef012#u64) :=
  from_words_refines 0x0189c7a68a3c7123#u64 0xb456789abcdef012#u64

theorem msb_w : type_of% (msb_refines idA) := msb_refines idA

theorem lsb_w : type_of% (lsb_refines idA) := lsb_refines idA

theorem as_u128_w : type_of% (as_u128_refines idA) := as_u128_refines idA

theorem timestamp_ms_w : type_of% (timestamp_ms_refines idA) := timestamp_ms_refines idA

theorem version_w : type_of% (version_refines idA) := version_refines idA

theorem variant_w : type_of% (variant_refines idA) := variant_refines idA

theorem is_uprotocol_w : type_of% (is_uprotocol_refines idA) := is_uprotocol_refines idA

theorem is_expired_w : type_of% (is_expired_refines idA (some 100#u32) 1101#u64) :=
  is_expired_refines idA (some 100#u32) 1101#u64

theorem parse_hyphenated_w : type_of% (parse_hyphenated_refines textA) := parse_hyphenated_refines textA

theorem parse_uprotocol_w : type_of% (parse_uprotocol_refines textA) := parse_uprotocol_refines textA

theorem to_hyphenated_w : type_of% (to_hyphenated_refines idA) := to_hyphenated_refines idA

theorem uuid_eq_w : type_of% (uuid_eq_refines idA idB) := uuid_eq_refines idA idB

theorem uuid_cmp_w : type_of% (uuid_cmp_refines idA idB) := uuid_cmp_refines idA idB

theorem uuid_partial_cmp_w : type_of% (uuid_partial_cmp_refines idA idB) := uuid_partial_cmp_refines idA idB

theorem from_str_w : type_of% (from_str_refines strA) := from_str_refines strA

theorem v7_state_eq_w : type_of% (v7_state_eq_refines state7 state7) := v7_state_eq_refines state7 state7

theorem v7_new_full_w : type_of% (v7_new_full_refines 1000#u64 5#u16 42#u64) :=
  v7_new_full_refines 1000#u64 5#u16 42#u64

theorem unix_ms_w : type_of% (unix_ms_refines state7 state7_wf) := unix_ms_refines state7 state7_wf

theorem counter_w : type_of% (counter_refines state7 state7_wf) := counter_refines state7 state7_wf

theorem entropy_w : type_of% (entropy_refines state7 state7_wf) := entropy_refines state7 state7_wf

theorem to_uuid_w : type_of% (to_uuid_refines state7 state7_wf) := to_uuid_refines state7 state7_wf

theorem v7_next_full_w : type_of% (v7_next_full_refines state7 state7_wf 1000#u64 9#u64) :=
  v7_next_full_refines state7 state7_wf 1000#u64 9#u64

theorem empty_w : type_of% empty_refines := empty_refines

theorem resume_w : type_of% (resume_refines state7 state7_wf 1#u64) := resume_refines state7 state7_wf 1#u64

theorem newest_w : type_of% (newest_refines issuer1 log1 issuer1_rep) := newest_refines issuer1 log1 issuer1_rep

theorem revision_w : type_of% (revision_refines issuer1 log1 issuer1_rep) :=
  revision_refines issuer1 log1 issuer1_rep

theorem issue_full_w : type_of% (issue_full_refines issuer1 log1 issuer1_rep 1#u64 1000#u64 9#u64) :=
  issue_full_refines issuer1 log1 issuer1_rep 1#u64 1000#u64 9#u64

/-! ## Hypotheses are satisfiable -/


example : ∃ x : uuid.issuer.UuidV7State, V7wf x :=
  ⟨⟨0#u64, 0#u16, 0#u64⟩, by simp [V7wf]⟩

example : ∃ (s : uuid.issuer.UuidIssuer) (log : History), Represents s log :=
  ⟨⟨none, 0#u64⟩, [], by simp [Represents]⟩

example : ∃ (s : uuid.issuer.UuidIssuer) (log : History), log ≠ [] ∧ Represents s log := by
  obtain ⟨log, hh, hl⟩ := resume_history_exists (absV7 ⟨5#u64, 7#u16, 0#u64⟩) 3 (by decide)
  refine ⟨⟨some ⟨5#u64, 7#u16, 0#u64⟩, 3#u64⟩, log, ?_, ?_⟩
  · intro h; subst h; simp at hh
  · refine ⟨by simp [hl], by simp [hh], ?_⟩
    intro y hy; simp at hy; subst hy; simp [V7wf]

/-! ## The Gherkin text row is accepted with the stated words -/

/-- `uuid_string_serialization.feature` scenario 1, as bytes. -/
def gherkinText : Slice U8 := Slice.from [48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 49#u8, 45#u8, 55#u8, 48#u8, 48#u8, 48#u8, 45#u8, 56#u8, 48#u8, 49#u8, 48#u8, 45#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 97#u8, 49#u8, 97#u8] (by scalar_tac)

example : ∃ r, uuid.UUID.impl.parse_uprotocol gherkinText = ok r ∧
    okUuid r = some ⟨Fin.ofNat _ 0x0000000000017000, Fin.ofNat _ 0x80101010_10101a1a⟩ ∧
    errValue r = none := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse_uprotocol_spec gherkinText)
  have hp : posParse (absChars gherkinText.val) =
      some ⟨Fin.ofNat _ 0x0000000000017000, Fin.ofNat _ 0x80101010_10101a1a⟩ := by decide
  have hv7 : (⟨Fin.ofNat _ 0x0000000000017000, Fin.ofNat _ 0x80101010_10101a1a⟩ : UUID).isV7 = true := by
    simp only [UUID.isV7, UUID.version, UUID.variant, Fin.val_ofNat]; norm_num
  have hte : textError (absChars gherkinText.val) = none := by decide
  refine ⟨r, h1, ?_, ?_⟩
  · rw [h2, parse?_eq_posParse, hp]; simp only [Option.filter, hv7, ↓reduceIte]
  · rw [h3]; unfold uprotocolError; rw [parse?_eq_posParse, hp, hte]
    simp only [UUID.version, UUID.variant, Fin.val_ofNat]; norm_num

/-! ## Each refusal is reached, with its reason -/

/-- Scenario 2: version 4. -/
def versionFour : Slice U8 := Slice.from [48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 49#u8, 45#u8, 52#u8, 48#u8, 48#u8, 48#u8, 45#u8, 56#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 97#u8, 98#u8] (by scalar_tac)
/-- Scenario 2: variant `0b11`. -/
def variantNcs : Slice U8 := Slice.from [48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 49#u8, 45#u8, 55#u8, 48#u8, 48#u8, 48#u8, 45#u8, 99#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 97#u8, 98#u8] (by scalar_tac)
/-- A non-digit in the last group. -/
def badDigit : Slice U8 := Slice.from [48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 49#u8, 45#u8, 55#u8, 48#u8, 48#u8, 48#u8, 45#u8, 56#u8, 48#u8, 49#u8, 48#u8, 45#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 97#u8, 49#u8, 103#u8] (by scalar_tac)
/-- Braces make the text 38 bytes long. -/
def braced : Slice U8 := Slice.from [123#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 45#u8, 48#u8, 48#u8, 48#u8, 49#u8, 45#u8, 55#u8, 48#u8, 48#u8, 48#u8, 45#u8, 56#u8, 48#u8, 49#u8, 48#u8, 45#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 97#u8, 49#u8, 97#u8, 125#u8] (by scalar_tac)
/-- Underscores instead of hyphens. -/
def underscored : Slice U8 := Slice.from [48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 48#u8, 95#u8, 48#u8, 48#u8, 48#u8, 49#u8, 95#u8, 55#u8, 48#u8, 48#u8, 48#u8, 95#u8, 56#u8, 48#u8, 49#u8, 48#u8, 95#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 48#u8, 49#u8, 97#u8, 49#u8, 97#u8] (by scalar_tac)

example : ∃ r, uuid.UUID.impl.parse_uprotocol versionFour = ok r ∧ okUuid r = none ∧
    errValue r = some .WrongVersion := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse_uprotocol_spec versionFour)
  have hp : posParse (absChars versionFour.val) =
      some ⟨Fin.ofNat _ 0x0000000000014000, Fin.ofNat _ 0x80000000_000000ab⟩ := by decide
  have hv7 : (⟨Fin.ofNat _ 0x0000000000014000, Fin.ofNat _ 0x80000000_000000ab⟩ : UUID).isV7 = false := by
    simp only [UUID.isV7, UUID.version, UUID.variant, Fin.val_ofNat]; norm_num
  have hte : textError (absChars versionFour.val) = none := by decide
  refine ⟨r, h1, ?_, ?_⟩
  · rw [h2, parse?_eq_posParse, hp]; simp only [Option.filter, hv7, Bool.false_eq_true, ↓reduceIte]
  · rw [h3]; unfold uprotocolError; rw [parse?_eq_posParse, hp, hte]
    simp only [UUID.version, Fin.val_ofNat]; norm_num

example : ∃ r, uuid.UUID.impl.parse_uprotocol variantNcs = ok r ∧ okUuid r = none ∧
    errValue r = some .WrongVariant := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse_uprotocol_spec variantNcs)
  have hp : posParse (absChars variantNcs.val) =
      some ⟨Fin.ofNat _ 0x0000000000017000, Fin.ofNat _ 0xc0000000_000000ab⟩ := by decide
  have hv7 : (⟨Fin.ofNat _ 0x0000000000017000, Fin.ofNat _ 0xc0000000_000000ab⟩ : UUID).isV7 = false := by
    simp only [UUID.isV7, UUID.version, UUID.variant, Fin.val_ofNat]; norm_num
  have hte : textError (absChars variantNcs.val) = none := by decide
  refine ⟨r, h1, ?_, ?_⟩
  · rw [h2, parse?_eq_posParse, hp]; simp only [Option.filter, hv7, Bool.false_eq_true, ↓reduceIte]
  · rw [h3]; unfold uprotocolError; rw [parse?_eq_posParse, hp, hte]
    simp only [UUID.version, UUID.variant, Fin.val_ofNat]; norm_num

example : ∃ r, uuid.UUID.impl.parse_hyphenated badDigit = ok r ∧ okUuid r = none ∧
    errValue r = some .InvalidDigit := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse_hyphenated_pos_spec badDigit)
  exact ⟨r, h1, by rw [h2]; decide, by rw [h3]; decide⟩

example : ∃ r, uuid.UUID.impl.parse_hyphenated braced = ok r ∧ okUuid r = none ∧
    errValue r = some .InvalidLength := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse_hyphenated_pos_spec braced)
  exact ⟨r, h1, by rw [h2]; decide, by rw [h3]; decide⟩

example : ∃ r, uuid.UUID.impl.parse_hyphenated underscored = ok r ∧ okUuid r = none ∧
    errValue r = some .MisplacedHyphen := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse_hyphenated_pos_spec underscored)
  exact ⟨r, h1, by rw [h2]; decide, by rw [h3]; decide⟩

/-! ## Text, fields and the issuer on concrete values -/

example : (⟨Fin.ofNat _ 0x0000000000017000, Fin.ofNat _ 0x80101010_10101a1a⟩ : UUID).groups =
    [['0', '0', '0', '0', '0', '0', '0', '0'], ['0', '0', '0', '1'], ['7', '0', '0', '0'], ['8', '0', '1', '0'], ['1', '0', '1', '0', '1', '0', '1', '0', '1', 'a', '1', 'a']] := by
  decide

example : (V7.pack ⟨1000, 5, 42⟩).isV7 = true ∧ (V7.pack ⟨1000, 5, 42⟩).timestamp = 1000 := by
  decide

example : (V7.pack ⟨1000, 0, 0⟩).expired (some 100) 1100 = false ∧
    (V7.pack ⟨1000, 0, 0⟩).expired (some 100) 1101 = true ∧
    (V7.pack ⟨1000, 0, 0⟩).expired none 5000 = false := by
  decide

example : issue? [] 0 1000 7 = some ⟨1000, 0, 7⟩ ∧
    issue? [⟨1000, 0, 7⟩] 1 1000 9 = some ⟨1000, 1, 9⟩ ∧
    issue? [⟨1000, 0, 7⟩] 0 1000 9 = none ∧
    issue? [⟨1000, 0, 7⟩] 1 999 9 = none ∧
    issue? [⟨1000, 4095, 7⟩] 1 1000 9 = none := by
  decide

example : issueError [⟨1000, 0, 7⟩] 0 1000 9 = some .StaleRevision ∧
    issueError [⟨1000, 0, 7⟩] 1 999 9 = some .ClockRollback ∧
    issueError [⟨1000, 4095, 7⟩] 1 1000 9 = some .CounterExhausted ∧
    issueError [⟨1000, 0, 7⟩] 1 (2 ^ 48) 9 = some .OutOfRange ∧
    issueError [] 0 1000 7 = none := by
  decide

/-- One concrete Rust issue from an empty issuer: the spec issues `⟨1000, 0, 7⟩`. -/
example : ∃ p, uuid.issuer.UuidIssuer.impl.issue ⟨none, 0#u64⟩ 0#u64 1000#u64 7#u64 = ok p ∧
    ∃ u, p.1 = .Ok u ∧ absUuid u = V7.pack ⟨1000, 0, 7⟩ := by
  obtain ⟨p, h1, h2, _⟩ := ok_of_spec (issue_full_spec ⟨none, 0#u64⟩ [] (by simp [Represents])
    0#u64 1000#u64 7#u64)
  refine ⟨p, h1, ?_⟩
  revert h2
  cases p.1 with
  | Ok u =>
    rintro ⟨x, hx, hu, _⟩
    have : x = ⟨1000, 0, 7⟩ := by
      have e : issue? [] 0 1000 7 = some ⟨1000, 0, 7⟩ := by decide
      simp only [show (0#u64 : U64).val = 0 from rfl, show (1000#u64 : U64).val = 1000 from rfl,
        show (7#u64 : U64).val = 7 from rfl, e, Option.some.injEq] at hx
      exact hx.symm
    exact ⟨u, rfl, by rw [hu, this]⟩
  | Err e =>
    rintro ⟨_, h | h⟩
    · simp only [show (0#u64 : U64).val = 0 from rfl, show (1000#u64 : U64).val = 1000 from rfl,
        show (7#u64 : U64).val = 7 from rfl] at h
      exfalso; revert h; decide
    · simp at h

/-- `resume` with revision zero refuses with exactly `StaleRevision`. -/
example : ∃ r, uuid.issuer.UuidIssuer.impl.resume state7 0#u64 = ok r ∧ r = .Err .StaleRevision := by
  obtain ⟨r, h1, h2⟩ := ok_of_spec (resume_spec state7 state7_wf 0#u64)
  refine ⟨r, h1, ?_⟩
  revert h2
  cases r with
  | Ok s => intro h; exact absurd h.1 (by decide)
  | Err e => intro h; rw [h.2]

theorem issuer_empty_const_spec_w : type_of% issuer_empty_const_spec :=
  issuer_empty_const_spec

def textArrA : Array U8 36#usize := Array.make 36#usize [
  48#u8, 49#u8, 56#u8, 57#u8, 99#u8, 55#u8, 97#u8, 54#u8, 45#u8, 56#u8, 97#u8, 51#u8, 99#u8, 45#u8,
  55#u8, 49#u8, 50#u8, 51#u8, 45#u8, 98#u8, 52#u8, 53#u8, 54#u8, 45#u8, 55#u8, 56#u8, 57#u8, 97#u8,
  98#u8, 99#u8, 100#u8, 101#u8, 102#u8, 48#u8, 49#u8, 50#u8]

theorem parse_hyphenated_array_w : type_of% (parse_hyphenated_array_spec textArrA) :=
  parse_hyphenated_array_spec textArrA

theorem parse_uprotocol_array_w : type_of% (parse_uprotocol_array_spec textArrA) :=
  parse_uprotocol_array_spec textArrA

end UpCoreUuid.Witness
