-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.UriCodec

/-!
# Spec anchors for the `uri` headline theorems

The headline theorems in `UpCoreUri.Headline` state every result in terms of a definition from
the pinned `UPProtocol.Spec.Basics.UUri` module (or `Basics.Hex` for hexadecimal digits). Most
per-function triples already do. This file holds the bridge lemmas for the rest:

* an authority over capacity, or one whose bytes do not decode, is never part of a well-formed
  spec address (`UUri.wellFormed`); the local authority `""` always is;
* valid UTF-8 is exactly "the bytes spell the authority of some spec address";
* a bracketed IP-future literal is a spec host (`UUri.hostOnly`), which stands in for the spec's
  private `ipvFuture`;
* every refusal of `UUri::parse` is a spec refusal (`UUri.parse?` is `none`);
* a rendered `UriTextBuf` holds the spec's canonical text (`UUri.canonical?`), which is never
  empty and fits in 151 bytes.

Nothing here imports any wire-format module.
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

/-! ## Authorities and `UUri.wellFormed` -/

/-- The abstraction of an undecodable or over-capacity authority is never well formed. -/
theorem wellFormed_slash : UPProtocol.Basics.UUri.wellFormed ⟨"/", 0, 1, 0, 0⟩ = false := by
  simp only [UPProtocol.Basics.UUri.wellFormed, hostOnly_eq_hostOnlyChars]
  decide

/-- The local (empty) authority is well formed in checked use. -/
theorem wellFormed_local : UPProtocol.Basics.UUri.wellFormed ⟨"", 0, 1, 0, 0⟩ = true := by
  decide

theorem absAuthority_over (a : UpCoreStatusHex.uri.AuthorityName) (h : 128 < a.byte_len.val) :
    absAuthority a = "/" := by
  unfold absAuthority
  simp [show ¬ a.byte_len.val ≤ 128 by omega]

theorem fromUTF8?_nil : String.fromUTF8? (toByteArray []) = some "" := by
  have h := fromUTF8?_ascii [] (by simp [isAsciiBytes])
  simpa [asciiString, asciiChars] using h

theorem absAuthority_zero (a : UpCoreStatusHex.uri.AuthorityName) (h : a.byte_len.val = 0) :
    absAuthority a = "" := by
  have hb : absAuthorityBytes a = [] := by simp [absAuthorityBytes, absArrayBytes, h]
  unfold absAuthority
  simp [h, hb, fromUTF8?_nil]

/-- An authority of more than 128 UTF-8 bytes is never part of a well-formed spec address: a
spec host is ASCII, so its character count is its byte count. -/
theorem long_authority_not_wellFormed {bs : List UInt8} {s : String}
    (h : String.fromUTF8? (toByteArray bs) = some s) (hl : 128 < bs.length) :
    UPProtocol.Basics.UUri.wellFormed ⟨s, 0, 1, 0, 0⟩ = false := by
  have hb : s.toUTF8.toList = bs := toUTF8_toList_eq_bytes s bs h
  have hsz : s.utf8ByteSize = bs.length := by
    have : s.utf8ByteSize = s.toUTF8.toList.length := by rw [byteArray_toList_eq_data]; rfl
    rw [this, hb]
  have hne : s.isEmpty = false := by
    simp only [String.isEmpty, beq_eq_false_iff_ne]; omega
  simp only [UPProtocol.Basics.UUri.wellFormed, hne, Bool.false_or]
  cases hho : UPProtocol.Basics.UUri.hostOnly s with
  | false => simp
  | true =>
    have hasc : isAsciiBytes s.toUTF8.toList := (string_isAscii_iff s).mpr (hostOnly_ascii s hho)
    have hs := congrArg String.length (string_eq_asciiString_of_isAscii s hasc)
    rw [asciiString_length, hb] at hs
    have hlong : ¬ s.length ≤ 128 := by omega
    simp [hlong]

/-- Valid UTF-8 is exactly "the bytes spell the authority of some spec address". -/
theorem isSome_iff_authority (b : ByteArray) :
    (String.fromUTF8? b).isSome = true ↔
      ∃ u : UPProtocol.Basics.UUri, String.fromUTF8? b = some u.authorityName := by
  constructor
  · intro h
    obtain ⟨s, hs⟩ := Option.isSome_iff_exists.mp h
    exact ⟨⟨s, 0, 0, 0, 0⟩, hs⟩
  · rintro ⟨u, hu⟩
    simp [hu]

theorem absAuthority_congr {a b : UpCoreStatusHex.uri.AuthorityName}
    (hl : a.byte_len = b.byte_len) (hb : absAuthorityBytes a = absAuthorityBytes b) :
    absAuthority a = absAuthority b := by
  unfold absAuthority
  rw [hl, hb]

/-! ## Host grammar -/

/-- `UUri.hostOnly` of a bracketed literal is the IPv6 or IP-future grammar of its inside. -/
theorem hostOnly_bracket (s : String) :
    UPProtocol.Basics.UUri.hostOnly ("[" ++ s ++ "]") =
      (ipv6Chars s.toList || ipvFutureChars s.toList) := by
  rw [hostOnly_eq_hostOnlyChars]
  have ht : ("[" ++ s ++ "]").toList = '[' :: (s.toList ++ [']']) := by simp
  rw [ht]
  have hl : ('[' :: (s.toList ++ [']'])).getLast? = some ']' := by
    rw [← List.cons_append, List.getLast?_append]; simp
  simp [hostOnlyChars, List.reverse_append, hl]

/-- An IP-future text (the spec's private `ipvFuture`) is a spec host once bracketed. -/
theorem ipvFuture_bracket_host (s : String) (h : ipvFutureChars s.toList = true) :
    UPProtocol.Basics.UUri.hostOnly ("[" ++ s ++ "]") = true := by
  simp [hostOnly_bracket, h]

/-- An uppercase ASCII letter is never a character of a (lowercase) spec host name. -/
theorem upper_not_hostChar (b : U8) (h : (Char.ofNat b.val).isUpper = true) :
    UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) = false := by
  cases b with | mk bv =>
  revert h; revert bv; change ∀ bv : BitVec 8, _; decide

/-! ## Parsing and rendering -/

/-- Every refusal of `UUri::parse` is a refusal of the spec reader `UUri.parse?`. -/
theorem parse_refusal_is_spec_refusal {bs : Slice U8} {e : UpCoreStatusHex.uri.UUriError}
    (h : UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Err e)) :
    ∀ s, String.fromUTF8? (toByteArray (absBytes bs)) = some s →
      UPProtocol.Basics.UUri.parse? s = none := by
  intro s hs'
  have hs := parse.UUri.parse_spec bs
  rw [h] at hs
  simp only [WP.spec_ok] at hs
  have h1 := hs.1
  rw [hs'] at h1
  simpa using h1.symm

/-- A rendered text buffer holds the spec's canonical text, in at most 151 bytes. -/
theorem rendered_text {u : UpCoreStatusHex.uri.UUri} {t : UpCoreStatusHex.uri.render.UriTextBuf}
    (h : UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok (.Ok t)) :
    ∃ c, (absUUri u).canonical? = some c ∧ absUriText t = c.toUTF8.toList ∧
      t.byte_len.val ≤ 151 := by
  have hs := UUri.to_uri_text_spec u
  rw [h] at hs
  simp only [WP.spec_ok] at hs
  obtain ⟨h1, _, h3⟩ := hs
  obtain ⟨hlen, _, _⟩ := h3 t rfl
  cases hc : (absUUri u).canonical? with
  | none => simp only [hc, resultToOption_ok, Option.map_some, Option.map_none, reduceCtorEq] at h1
  | some c =>
    simp only [hc, resultToOption_ok, Option.map_some, Option.some.injEq] at h1
    exact ⟨c, rfl, h1, hlen⟩

theorem absUriText_length (t : UpCoreStatusHex.uri.render.UriTextBuf) (h : t.byte_len.val ≤ 160) :
    (absUriText t).length = t.byte_len.val := by
  unfold absUriText
  exact absArrayBytes_length _ _ (by simpa using h)

/-- The canonical text of every address fits in 151 bytes (and so in a `UriTextBuf`). -/
theorem canonical_text_short {u : UpCoreStatusHex.uri.UUri} {c : String}
    (hc : (absUUri u).canonical? = some c) : c.toUTF8.toList.length ≤ 151 := by
  obtain ⟨r, hr, h1, _, h3⟩ := ok_of_spec (UUri.to_uri_text_spec u)
  cases r with
  | Err e => simp only [hc, resultToOption_err, Option.map_some, Option.map_none, reduceCtorEq] at h1
  | Ok t =>
    obtain ⟨hlen, _, _⟩ := h3 t rfl
    simp only [hc, resultToOption_ok, Option.map_some, Option.some.injEq] at h1
    rw [← h1, absUriText_length t (by omega)]
    exact hlen

/-- The canonical text of an address is never empty: it starts with the scheme `up:`. -/
theorem canonical_ne_empty {v : UPProtocol.Basics.UUri} {c : String}
    (h : v.canonical? = some c) : c.toUTF8.toList ≠ [] := by
  intro he
  have h1 := fromUTF8?_toUTF8_toList c
  rw [he, fromUTF8?_nil] at h1
  have hc : c = "" := (Option.some.inj h1).symm
  unfold UPProtocol.Basics.UUri.canonical? at h
  split at h
  · cases h
    have h2 := congrArg String.toList hc
    rw [String.toList_ofList] at h2
    have h3 : List.intercalate ['/'] v.parts = [] := by rw [h2]; simp
    have key : ∀ rest : List (List Char), List.intercalate ['/'] (['u', 'p', ':'] :: rest) ≠ [] := by
      intro rest; cases rest <;> simp [List.intercalate, List.intersperse]
    unfold UPProtocol.Basics.UUri.parts at h3
    exact key _ h3
  · cases h

end UpCoreUri
