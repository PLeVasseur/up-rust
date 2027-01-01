-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Headline

/-!
# Non-vacuity examples for the `uri` refinements

Every hypothesis of a `uri` headline is satisfiable, and the per-function triples of the
extracted Rust model, instantiated on concrete inputs, reach the accepting branch and several
refusing branches of `UUri::parse`, the canonical text, both outcomes of `matches`, a refusal of
`checked_match`, each result of `validate`, the text of `as_str`, a view round trip, and `eq`. The model's results are derived through the refinement theorems, and the spec side is evaluated
directly via `parse?_eq_parseChars`, `hostOnly_eq_hostOnlyChars`, and ordinary `decide`. IP literals are exercised by the Rust URI test suite. Rows
are from the upstream UUri feature files; `r040b` and `r064` are alternate spellings (another
case, and the scheme-less local form of `up:/1/1/1/A1FB`) of the rows they are named after.
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri.NonVacuity

/-- A parse accepted by the frozen spec yields an `Ok` address with that abstraction and the
authority invariant. -/
theorem parse_accepts (bs : Slice U8) (s : String) (U : UPProtocol.Basics.UUri)
    (hs : String.fromUTF8? (toByteArray (absBytes bs)) = some s)
    (hp : UPProtocol.Basics.UUri.parse? s = some U) :
    ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Ok u) ∧ absUUri u = U ∧
      AuthorityWf u.authority_field := by
  obtain ⟨r, h1, h2, h3⟩ := ok_of_spec (parse.UUri.parse_spec bs)
  rw [hs] at h2
  simp only [hp] at h2
  cases r with
  | Ok u => exact ⟨u, h1, by simpa [resultToOption] using h2, h3 u rfl⟩
  | Err e => simp [resultToOption] at h2

/-- A parse refused by the frozen spec yields `Err`. -/
theorem parse_refuses (bs : Slice U8) (s : String)
    (hs : String.fromUTF8? (toByteArray (absBytes bs)) = some s)
    (hp : UPProtocol.Basics.UUri.parse? s = none) :
    ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Err e) := by
  obtain ⟨r, h1, h2, _⟩ := ok_of_spec (parse.UUri.parse_spec bs)
  rw [hs] at h2
  simp only [hp] at h2
  cases r with
  | Ok u => simp [resultToOption] at h2
  | Err e => exact ⟨e, h1⟩

/-- Gherkin r040: `//vcu.my_vin/AA/1/1/A1FB`. -/
def r040 : Slice U8 := Slice.from [47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 46#u8, 109#u8, 121#u8, 95#u8, 118#u8, 105#u8, 110#u8, 47#u8, 65#u8, 65#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8, 49#u8, 70#u8, 66#u8] (by scalar_tac)
/-- The same address in another spelling: `UP://vcu.my_vin/00aa/0001/01/a1fb`. -/
def r040b : Slice U8 := Slice.from [85#u8, 80#u8, 58#u8, 47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 46#u8, 109#u8, 121#u8, 95#u8, 118#u8, 105#u8, 110#u8, 47#u8, 48#u8, 48#u8, 97#u8, 97#u8, 47#u8, 48#u8, 48#u8, 48#u8, 49#u8, 47#u8, 48#u8, 49#u8, 47#u8, 97#u8, 49#u8, 102#u8, 98#u8] (by scalar_tac)
/-- Gherkin r041 pattern: `//*/AA/1/1/A1FB`. -/
def r041p : Slice U8 := Slice.from [47#u8, 47#u8, 42#u8, 47#u8, 65#u8, 65#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8, 49#u8, 70#u8, 66#u8] (by scalar_tac)
/-- Gherkin r043 pattern: `//mcu1/AA/1/1/A1FB`. -/
def r043p : Slice U8 := Slice.from [47#u8, 47#u8, 109#u8, 99#u8, 117#u8, 49#u8, 47#u8, 65#u8, 65#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8, 49#u8, 70#u8, 66#u8] (by scalar_tac)
/-- Gherkin r064 (`up:/1/1/1/A1FB`), alternate scheme-less spelling: `/1/1/1/A1FB`. -/
def r064 : Slice U8 := Slice.from [47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8, 49#u8, 70#u8, 66#u8] (by scalar_tac)
/-- Gherkin r103, instance zero: `/101/0/1/A1FB`. -/
def r103 : Slice U8 := Slice.from [47#u8, 49#u8, 48#u8, 49#u8, 47#u8, 48#u8, 47#u8, 49#u8, 47#u8, 65#u8, 49#u8, 70#u8, 66#u8] (by scalar_tac)
/-- Gherkin r091, unsupported scheme: `xy://vcu.my_vin/101/1/1/A`. -/
def r091 : Slice U8 := Slice.from [120#u8, 121#u8, 58#u8, 47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 46#u8, 109#u8, 121#u8, 95#u8, 118#u8, 105#u8, 110#u8, 47#u8, 49#u8, 48#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8] (by scalar_tac)
/-- Gherkin r092, query: `//vcu.my_vin/101/1/1/A?foo=bar`. -/
def r092 : Slice U8 := Slice.from [47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 46#u8, 109#u8, 121#u8, 95#u8, 118#u8, 105#u8, 110#u8, 47#u8, 49#u8, 48#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8, 63#u8, 102#u8, 111#u8, 111#u8, 61#u8, 98#u8, 97#u8, 114#u8] (by scalar_tac)
/-- Gherkin r106, three-digit major: `//vcu.my-vin/101/1/123/A1FB`. -/
def r106 : Slice U8 := Slice.from [47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 46#u8, 109#u8, 121#u8, 45#u8, 118#u8, 105#u8, 110#u8, 47#u8, 49#u8, 48#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8, 50#u8, 51#u8, 47#u8, 65#u8, 49#u8, 70#u8, 66#u8] (by scalar_tac)
/-- Gherkin r090, too many segments: `//vcu.my_vin/101/1/1/A/unexpected`. -/
def r090 : Slice U8 := Slice.from [47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 46#u8, 109#u8, 121#u8, 95#u8, 118#u8, 105#u8, 110#u8, 47#u8, 49#u8, 48#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 65#u8, 47#u8, 117#u8, 110#u8, 101#u8, 120#u8, 112#u8, 101#u8, 99#u8, 116#u8, 101#u8, 100#u8] (by scalar_tac)
/-- Uppercase host: `//VCU/1/1/1/1`. -/
def upper : Slice U8 := Slice.from [47#u8, 47#u8, 86#u8, 67#u8, 85#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 49#u8] (by scalar_tac)

/-! ## Accepting parses, including the hypotheses `AuthorityWf` and `isHexDigit` -/

private theorem parse?_eval (s : String) :
    UPProtocol.Basics.UUri.parse? s =
      (UPProtocol.Basics.UUri.fields? (s.toList.splitOn '/')).filter fun u =>
        decide (u.authorityName.length ≤ 128) &&
        (u.authorityName.isEmpty || hostOnlyChars u.authorityName.toList) &&
        (u.instanceId != 0) &&
        !u.authorityName.toList.contains '/' := by
  rw [parse?_eq_parseChars]
  unfold parseChars
  congr 1
  funext u
  simp only [UPProtocol.Basics.UUri.wellFormed, hostOnly_eq_hostOnlyChars]

theorem r040_accepted : ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok u) ∧
    absUUri u = ⟨"vcu.my_vin", 0xAA, 1, 1, 0xA1FB⟩ ∧ AuthorityWf u.authority_field :=
  parse_accepts r040 "//vcu.my_vin/AA/1/1/A1FB" _ (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

theorem r040b_accepted : ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse r040b = ok (.Ok u) ∧
    absUUri u = ⟨"vcu.my_vin", 0xAA, 1, 1, 0xA1FB⟩ ∧ AuthorityWf u.authority_field :=
  parse_accepts r040b "UP://vcu.my_vin/00aa/0001/01/a1fb" _ (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

theorem r041p_accepted : ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse r041p = ok (.Ok u) ∧
    absUUri u = ⟨"*", 0xAA, 1, 1, 0xA1FB⟩ ∧ AuthorityWf u.authority_field :=
  parse_accepts r041p "//*/AA/1/1/A1FB" _ (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

theorem r043p_accepted : ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse r043p = ok (.Ok u) ∧
    absUUri u = ⟨"mcu1", 0xAA, 1, 1, 0xA1FB⟩ ∧ AuthorityWf u.authority_field :=
  parse_accepts r043p "//mcu1/AA/1/1/A1FB" _ (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

theorem r064_accepted : ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse r064 = ok (.Ok u) ∧
    absUUri u = ⟨"", 1, 1, 1, 0xA1FB⟩ ∧ AuthorityWf u.authority_field :=
  parse_accepts r064 "/1/1/1/A1FB" _ (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

example : ∃ a : UpCoreStatusHex.uri.AuthorityName, AuthorityWf a := by
  obtain ⟨u, -, -, hw⟩ := r040_accepted
  exact ⟨_, hw⟩

example : (Char.ofNat (65#u8 : U8).val).isHexDigit = true := by decide

-- Index, span and position hypotheses of the private helpers.
example : ∃ (N idx : Usize), idx.val < N.val := ⟨1#usize, 0#usize, by scalar_tac⟩

example : ∃ (bs : Slice U8) (start stop : Usize), start.val ≤ stop.val ∧ stop.val ≤ bs.length :=
  ⟨r040, 0#usize, 2#usize, by scalar_tac, by simp [r040]⟩

example : ∃ pos : Usize, pos.val + 4 ≤ 160 := ⟨156#usize, by scalar_tac⟩

example : ∃ (span_len pos : Usize), span_len.val ≤ 128 ∧ pos.val + span_len.val ≤ 160 :=
  ⟨128#usize, 5#usize, by scalar_tac, by scalar_tac⟩

/-! ## Refusing parses -/

example : ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse r103 = ok (.Err e) :=
  parse_refuses r103 "/101/0/1/A1FB" (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

example : ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse r091 = ok (.Err e) :=
  parse_refuses r091 "xy://vcu.my_vin/101/1/1/A" (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

example : ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse r092 = ok (.Err e) :=
  parse_refuses r092 "//vcu.my_vin/101/1/1/A?foo=bar" (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

example : ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse r106 = ok (.Err e) :=
  parse_refuses r106 "//vcu.my-vin/101/1/123/A1FB" (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

example : ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse r090 = ok (.Err e) :=
  parse_refuses r090 "//vcu.my_vin/101/1/1/A/unexpected" (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

example : ∃ e, UpCoreStatusHex.uri.parse.UUri.impl.parse upper = ok (.Err e) :=
  parse_refuses upper "//VCU/1/1/1/1" (by rw [fromUTF8?_ascii _ (by unfold isAsciiBytes; decide)]; decide)
    (by rw [parse?_eval]; decide)

/-! ## Rendering, matching, checked matching and equality on parsed values -/

/-- `to_uri_text` of r040 renders the canonical `up://vcu.my_vin/AA/1/1/A1FB`. -/
example : ∃ u r, UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok u) ∧
    UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok r ∧
    (resultToOption r).map absUriText = some "up://vcu.my_vin/AA/1/1/A1FB".toUTF8.toList := by
  obtain ⟨u, hu, ha, _⟩ := r040_accepted
  obtain ⟨r, h1, h2, _⟩ := ok_of_spec (UUri.to_uri_text_spec u)
  refine ⟨u, r, hu, h1, ?_⟩
  have hcan : (⟨"vcu.my_vin", 0xAA, 1, 1, 0xA1FB⟩ : UPProtocol.Basics.UUri).canonical? =
      some "up://vcu.my_vin/AA/1/1/A1FB" := by
    simp only [UPProtocol.Basics.UUri.canonical?, UPProtocol.Basics.UUri.wellFormed,
      hostOnly_eq_hostOnlyChars]
    decide
  rw [h2, ha, hcan]; rfl

/-- Gherkin r041: the wildcard-authority pattern matches. -/
example : ∃ p c, UpCoreStatusHex.uri.parse.UUri.impl.parse r041p = ok (.Ok p) ∧
    UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok c) ∧
    UpCoreStatusHex.uri.filter.UUri.impl.matches p c = ok true := by
  obtain ⟨p, hp, hap, hwp⟩ := r041p_accepted
  obtain ⟨c, hc, hac, hwc⟩ := r040_accepted
  obtain ⟨b, hb, _, hb2⟩ := ok_of_spec (UUri.matches_spec p c)
  refine ⟨p, c, hp, hc, ?_⟩
  rw [hb, hb2 hwp hwc, hap, hac]; exact congrArg ok (by decide)

/-- Gherkin r043: a different authority does not match. -/
example : ∃ p c, UpCoreStatusHex.uri.parse.UUri.impl.parse r043p = ok (.Ok p) ∧
    UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok c) ∧
    UpCoreStatusHex.uri.filter.UUri.impl.matches p c = ok false := by
  obtain ⟨p, hp, hap, hwp⟩ := r043p_accepted
  obtain ⟨c, hc, hac, hwc⟩ := r040_accepted
  obtain ⟨b, hb, _, hb2⟩ := ok_of_spec (UUri.matches_spec p c)
  refine ⟨p, c, hp, hc, ?_⟩
  rw [hb, hb2 hwp hwc, hap, hac]; exact congrArg ok (by decide)

/-- `checked_match` of two well-formed addresses returns the raw decision. -/
example : ∃ p c, UpCoreStatusHex.uri.parse.UUri.impl.parse r041p = ok (.Ok p) ∧
    UpCoreStatusHex.uri.parse.UUri.impl.parse r064 = ok (.Ok c) ∧
    UpCoreStatusHex.uri.filter.UUri.impl.checked_match p c = ok (.Ok false) := by
  obtain ⟨p, hp, hap, _⟩ := r041p_accepted
  obtain ⟨c, hc, hac, _⟩ := r064_accepted
  obtain ⟨r, hr, hpost⟩ := ok_of_spec (filter.UUri.checked_match_spec p c)
  refine ⟨p, c, hp, hc, ?_⟩
  rw [hr]
  cases r with
  | Ok b =>
    obtain ⟨_, _, hb⟩ := hpost
    rw [hap, hac] at hb
    have hc : UPProtocol.Basics.UUri.checkedMatch ⟨"*", 0xAA, 1, 1, 0xA1FB⟩ ⟨"", 1, 1, 1, 0xA1FB⟩ =
        some false := by
      simp only [UPProtocol.Basics.UUri.checkedMatch, UPProtocol.Basics.UUri.wellFormed,
        hostOnly_eq_hostOnlyChars]
      decide
    rw [hc, Option.some.injEq] at hb
    rw [hb]
  | Err e =>
    obtain ⟨_, hn⟩ := hpost
    rw [hap, hac] at hn
    have hc : UPProtocol.Basics.UUri.checkedMatch ⟨"*", 0xAA, 1, 1, 0xA1FB⟩ ⟨"", 1, 1, 1, 0xA1FB⟩ =
        some false := by
      simp only [UPProtocol.Basics.UUri.checkedMatch, UPProtocol.Basics.UUri.wellFormed,
        hostOnly_eq_hostOnlyChars]
      decide
    rw [hc] at hn; cases hn

/-- `checked_match` refuses an instance-zero candidate (`UUri.checkedMatch` is `none`). -/
example : ∃ p e, UpCoreStatusHex.uri.parse.UUri.impl.parse r041p = ok (.Ok p) ∧
    UpCoreStatusHex.uri.filter.UUri.impl.checked_match p
      ⟨p.authority_field, ⟨0x000000AA#u32⟩, 1#u8, 0xA1FB#u16⟩ = ok (.Err e) := by
  obtain ⟨p, hp, hap, _⟩ := r041p_accepted
  let c : UpCoreStatusHex.uri.UUri := ⟨p.authority_field, ⟨0x000000AA#u32⟩, 1#u8, 0xA1FB#u16⟩
  obtain ⟨r, hr, hpost⟩ := ok_of_spec (filter.UUri.checked_match_spec p c)
  have hz : (absUUri c).instanceId = 0 := by
    apply Fin.ext
    show (0x000000AA#u32 : U32).val / 65536 = 0
    have : (0x000000AA#u32 : U32).val = 170 := by scalar_tac
    rw [this]
  cases r with
  | Ok b =>
    obtain ⟨_, hwc, _⟩ := hpost
    unfold UPProtocol.Basics.UUri.wellFormed at hwc
    simp [hz] at hwc
  | Err e => exact ⟨p, e, hp, hr⟩

/-- Two spellings of r040 are equal under `PartialEq for UUri`; r040 and r043's pattern are not. -/
example : ∃ u v w, UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok u) ∧
    UpCoreStatusHex.uri.parse.UUri.impl.parse r040b = ok (.Ok v) ∧
    UpCoreStatusHex.uri.parse.UUri.impl.parse r043p = ok (.Ok w) ∧
    UpCoreStatusHex.uri.UUri.Insts.CoreCmpPartialEqUUri.eq u v = ok true ∧
    UpCoreStatusHex.uri.UUri.Insts.CoreCmpPartialEqUUri.eq u w = ok false := by
  obtain ⟨u, hu, hau, hwu⟩ := r040_accepted
  obtain ⟨v, hv, hav, hwv⟩ := r040b_accepted
  obtain ⟨w, hw, haw, hww⟩ := r043p_accepted
  obtain ⟨b1, hb1, _, hb1'⟩ := ok_of_spec (UUri.eq_spec u v)
  obtain ⟨b2, hb2, _, hb2'⟩ := ok_of_spec (UUri.eq_spec u w)
  refine ⟨u, v, w, hu, hv, hw, ?_, ?_⟩
  · rw [hb1, hb1' hwu hwv, hau, hav]; exact congrArg ok (by decide)
  · rw [hb2, hb2' hwu hww, hau, haw]; exact congrArg ok (by decide)

/-- `validate` accepts r040 and names each reachable refusal: instance zero, then an uppercase
host whatever the instance. -/
example : ∃ u, UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok u) ∧
    UpCoreStatusHex.uri.UUri.impl.validate u = ok (.Ok ()) := by
  obtain ⟨u, hu, ha, _⟩ := r040_accepted
  obtain ⟨r, hr, _, hiff, _⟩ := ok_of_spec (UUri.validate_spec u)
  refine ⟨u, hu, ?_⟩
  rw [hr, hiff.mpr (by rw [ha]; simp only [UPProtocol.Basics.UUri.wellFormed, hostOnly_eq_hostOnlyChars]; decide)]

example : validity false ⟨"vcu", 0xAA, 0, 1, 1⟩ = .Err .ZeroInstanceId := by
  simp [validity, show authorityOk "vcu" = true by simp only [authorityOk, hostOnly_eq_hostOnlyChars]; decide]

example : validity false ⟨"VCU", 0xAA, 0, 1, 1⟩ = .Err .InvalidAuthority := by
  simp [validity, show authorityOk "VCU" = false by simp only [authorityOk, hostOnly_eq_hostOnlyChars]; decide]

/-- `as_str` of the parsed r040 authority is `vcu.my_vin`, and its view copies back to the same
address, so the hypotheses `AuthorityWf` and `ViewWf` hold on real values. -/
example : ∃ u t v w, UpCoreStatusHex.uri.parse.UUri.impl.parse r040 = ok (.Ok u) ∧
    UpCoreStatusHex.uri.authority.AuthorityName.impl.as_str u.authority_field = ok t ∧
    String.fromUTF8? (toByteArray (absBytes t)) = some "vcu.my_vin" ∧
    UpCoreStatusHex.uri.UUri.impl.to_uri_ref u = ok v ∧ ViewWf v ∧
    UpCoreStatusHex.uri.UUriRef.impl.to_owned_uuri v = ok w ∧
    absUUri w = ⟨"vcu.my_vin", 0xAA, 1, 1, 0xA1FB⟩ := by
  obtain ⟨u, hu, ha, hwf⟩ := r040_accepted
  obtain ⟨t, ht, h1, _⟩ := ok_of_spec (AuthorityName.as_str_spec u.authority_field)
  obtain ⟨v, hv, h2, h3⟩ := ok_of_spec (UUri.to_uri_ref_spec u)
  obtain ⟨w, hw, _, _, _, _, h4⟩ := ok_of_spec (UUriRef.to_owned_uuri_spec v)
  refine ⟨u, t, v, w, hu, ht, ?_, hv, h3 hwf, hw, ?_⟩
  · rw [(h1 hwf).2]
    exact congrArg some (congrArg UPProtocol.Basics.UUri.authorityName ha)
  · rw [(h4 (h3 hwf)).2, (h2 hwf.1).2, ha]

end UpCoreUri.NonVacuity
