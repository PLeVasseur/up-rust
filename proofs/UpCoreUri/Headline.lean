-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Anchors

/-! Refinement headlines covering the extracted `uri` operations and their postconditions,
anchored to the pinned `UPProtocol.Spec.Basics.UUri` definitions with concrete non-vacuity
witnesses in `UpCoreUri.Witness` alongside local contracts for implementation helpers and
modeled library calls. The URI parse, checked-match and canonical-render relations establish
success, value and refusal at the spec's Option granularity. Directed Rust tests additionally
distinguish Rust error variants and ordering. -/

open Aeneas Aeneas.Std Result

section
namespace UpCoreUri.Headline

/-- `uri::authority::is_utf8_cont` -/
theorem is_utf8_cont_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.authority.is_utf8_cont b = ok r ∧ (r = (toUInt8 b).isUTF8ContinuationByte) :=
  ok_of_spec (is_utf8_cont_spec b)

/-- `uri::authority::is_valid_utf8_range` -/
theorem is_valid_utf8_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.authority.is_valid_utf8_range bs start stop = ok r ∧ (r = true ↔ (start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧
        (toByteArray (absRange bs start.val stop.val)).IsValidUTF8)) ∧
      (r = true → ∃ u : UPProtocol.Basics.UUri, String.fromUTF8? (toByteArray (absRange bs start.val stop.val)) = some u.authorityName) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_utf8_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro hr
  obtain ⟨_, _, hv⟩ := hp.mp hr
  exact (isSome_iff_authority _).mp (by simp [String.fromUTF8?, hv])

/-- `uri::authority::is_valid_utf8` -/
theorem is_valid_utf8_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.authority.is_valid_utf8 bs = ok r ∧ (r = (String.fromUTF8? (toByteArray (absBytes bs))).isSome) ∧
      (r = true ↔ ∃ u : UPProtocol.Basics.UUri, String.fromUTF8? (toByteArray (absBytes bs)) = some u.authorityName) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_utf8_spec bs)
  refine ⟨r, hr, hp, ?_⟩
  rw [hp]; exact isSome_iff_authority _

/-- `uri::authority::copy_authority_range` -/
theorem copy_authority_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.authority.copy_authority_range bs start stop = ok r ∧ (if start.val > stop.val ∨ stop.val > bs.length then
        r = .Err .InvalidSyntax
      else if stop.val - start.val > 128 then
        r = .Err .AuthorityTooLong
      else
        ∃ a, r = .Ok a ∧ a.byte_len.val = stop.val - start.val ∧
          absAuthorityBytes a = absRange bs start.val stop.val) ∧
      (start.val ≤ stop.val → stop.val ≤ bs.length → 128 < stop.val - start.val → ∀ s, String.fromUTF8? (toByteArray (absRange bs start.val stop.val)) = some s → UPProtocol.Basics.UUri.wellFormed ⟨s, 0, 1, 0, 0⟩ = false) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (copy_authority_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro h1 h2 h3 s hs
  exact long_authority_not_wellFormed hs (by rw [absRange_length bs start.val stop.val h1 h2]; exact h3)

/-- `uri::write_byte` -/
theorem write_byte_refines {N : Usize} (buf : Array U8 N) (idx : Usize) (val : U8) (h : idx.val < N.val) :
    ∃ res, UpCoreStatusHex.uri.write_byte buf idx val = ok res ∧ (res.1 = true ∧ res.2.val = buf.val.set idx.val val) :=
  ok_of_spec (write_byte_spec buf idx val h)

/-- `uri::byte_or` -/
theorem byte_or_refines (bs : Slice U8) (idx : Usize) (d : U8) :
    ∃ r, UpCoreStatusHex.uri.byte_or bs idx d = ok r ∧ (r = (if h : idx.val < bs.length then bs.val[idx.val]'h else d)) :=
  ok_of_spec (byte_or_spec bs idx d)

/-- `uri::array_byte_or` -/
theorem array_byte_or_getD_refines {N : Usize} (buf : Array U8 N) (idx : Usize) (d : U8) :
    ∃ r, UpCoreStatusHex.uri.array_byte_or buf idx d = ok r ∧ (r = (buf.val[idx.val]?).getD d) :=
  ok_of_spec (array_byte_or_getD_spec buf idx d)

/-- `uri::write_usize` -/
theorem write_usize_refines {N : Usize} (buf : Array Usize N) (idx : Usize) (val : Usize) (h : idx.val < N.val) :
    ∃ res, UpCoreStatusHex.uri.write_usize buf idx val = ok res ∧ (res.1 = true ∧ res.2.val = buf.val.set idx.val val) :=
  ok_of_spec (write_usize_spec buf idx val h)

/-- `uri::read_usize_or` -/
theorem read_usize_or_refines {N : Usize} (buf : Array Usize N) (idx : Usize) (h : idx.val < N.val) :
    ∃ r, UpCoreStatusHex.uri.read_usize_or buf idx = ok r ∧ (r = buf.val[idx.val]'(by have := buf.property; omega)) :=
  ok_of_spec (read_usize_or_spec buf idx h)

/-- `uri::host::is_ascii_lower` -/
theorem is_ascii_lower_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_ascii_lower b = ok r ∧ (r = (Char.ofNat b.val).isLower) ∧
      (r = true → UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) = true) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_ascii_lower_spec b)
  refine ⟨r, hr, hp, ?_⟩
  intro hr; rw [hp] at hr; simp [UPProtocol.Basics.UUri.hostChar, hr]

/-- `uri::host::is_ascii_digit` -/
theorem is_ascii_digit_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_ascii_digit b = ok r ∧ (r = (Char.ofNat b.val).isDigit) ∧
      (r = true → UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) = true) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_ascii_digit_spec b)
  refine ⟨r, hr, hp, ?_⟩
  intro hr; rw [hp] at hr; simp [UPProtocol.Basics.UUri.hostChar, hr]

/-- `uri::host::is_ascii_upper` -/
theorem is_ascii_upper_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_ascii_upper b = ok r ∧ (r = (Char.ofNat b.val).isUpper) ∧
      (r = true → UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) = false) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_ascii_upper_spec b)
  refine ⟨r, hr, hp, ?_⟩
  intro hr; rw [hp] at hr; exact upper_not_hostChar b hr

/-- `uri::host::is_hex_digit` -/
theorem is_hex_digit_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_hex_digit b = ok r ∧ (r = (Char.ofNat b.val).isHexDigit) ∧
      (r = (UPProtocol.Basics.Hex.read? 1 [Char.ofNat b.val]).isSome) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_hex_digit_spec b)
  refine ⟨r, hr, hp, ?_⟩
  rw [hp]; by_cases h : (Char.ofNat b.val).isHexDigit <;> simp [UPProtocol.Basics.Hex.read?, h]

/-- `uri::host::hex_nibble_value` -/
theorem hex_nibble_value_refines (b : U8) (h : (Char.ofNat b.val).isHexDigit = true) :
    ∃ r, UpCoreStatusHex.uri.host.hex_nibble_value b = ok r ∧ (r.val = UPProtocol.Basics.Hex.value (Char.ofNat b.val) ∧ r.val < 16) :=
  ok_of_spec (hex_nibble_value_spec b h)

/-- `uri::host::is_host_char` -/
theorem is_host_char_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_host_char b = ok r ∧ (r = UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val)) :=
  ok_of_spec (is_host_char_spec b)

/-- `uri::host::is_ipv_future_tail_char` -/
theorem is_ipv_future_tail_char_refines (b : U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_ipv_future_tail_char b = ok r ∧ (r = ipvFutureTailCharSpec (Char.ofNat b.val)) ∧
      (UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) = true → r = true) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_ipv_future_tail_char_spec b)
  refine ⟨r, hr, hp, ?_⟩
  intro h; rw [hp]; simp [ipvFutureTailCharSpec, h]

/-- `uri::host::is_valid_ipv4_octet_range` -/
theorem is_valid_ipv4_octet_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_ipv4_octet_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipv4OctetChars (asciiChars (absRange bs start.val stop.val)))) ∧
      (∀ s : String, UPProtocol.Basics.UUri.ipv4Tail s = ((s.toList.splitOn '.').length == 4 && (s.toList.splitOn '.').all ipv4OctetChars)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_ipv4_octet_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro s; rw [ipv4Tail_eq_ipv4Chars]; rfl

/-- `uri::host::is_valid_ipv4_range` -/
theorem is_valid_ipv4_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_ipv4_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipv4Chars (asciiChars (absRange bs start.val stop.val)))) ∧
      (∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) && UPProtocol.Basics.UUri.ipv4Tail s)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_ipv4_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs; rw [ipv4Tail_eq_ipv4Chars, hs]; exact hp

/-- `uri::host::is_valid_h16_range` -/
theorem is_valid_h16_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_h16_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           h16Chars (asciiChars (absRange bs start.val stop.val)))) ∧
      (∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) && UPProtocol.Basics.UUri.h16 s)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_h16_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs; rw [h16_eq_h16Chars, hs]; exact hp

/-- `uri::host::count_ipv6_groups_range` -/
theorem count_ipv6_groups_range_refines (bs : Slice U8) (start stop : Usize) (allow_v4 : Bool) :
    ∃ r, UpCoreStatusHex.uri.host.count_ipv6_groups_range bs start stop allow_v4 = ok r ∧ (r.map UScalar.val =
        if start.val ≤ stop.val ∧ stop.val ≤ bs.length then
          groupsChars allow_v4 (asciiChars (absRange bs start.val stop.val))
        else none) ∧
      (∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → r.map UScalar.val = if start.val ≤ stop.val ∧ stop.val ≤ bs.length then UPProtocol.Basics.UUri.groups s allow_v4 else none) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (count_ipv6_groups_range_spec bs start stop allow_v4)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs; rw [groups_eq_groupsChars, hs]; exact hp

/-- `uri::host::find_double_colon` -/
theorem find_double_colon_refines (bs : Slice U8) (start stop : Usize) (hss : start.val ≤ stop.val) (hsl : stop.val ≤ bs.length) :
    ∃ r, UpCoreStatusHex.uri.host.find_double_colon bs start stop = ok r ∧ (match r with
      | none => splitDoubleColon (asciiChars (absRange bs start.val stop.val)) =
          [asciiChars (absRange bs start.val stop.val)]
      | some pos =>
        start.val ≤ pos.val ∧ pos.val + 2 ≤ stop.val ∧
        splitDoubleColon (asciiChars (absRange bs start.val stop.val)) =
          asciiChars (absRange bs start.val pos.val) ::
            splitDoubleColon (asciiChars (absRange bs (pos.val + 2) stop.val))) ∧
      (r = none → ∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → UPProtocol.Basics.UUri.ipv6 s = (UPProtocol.Basics.UUri.groups s true == some 8)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (find_double_colon_spec bs start stop hss hsl)
  refine ⟨r, hr, hp, ?_⟩
  intro hr s hs
  subst hr
  simp only at hp
  unfold UPProtocol.Basics.UUri.ipv6
  rw [splitOn_double_colon, hs, hp]
  simp only [List.map_cons, List.map_nil]
  rw [← hs, String.ofList_toList]

/-- `uri::host::is_valid_ipv6_range` -/
theorem is_valid_ipv6_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_ipv6_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipv6Chars (asciiChars (absRange bs start.val stop.val)))) ∧
      (∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) && UPProtocol.Basics.UUri.ipv6 s)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_ipv6_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs; rw [ipv6_eq_ipv6Chars, hs]; exact hp

/-- `uri::host::is_valid_ipv_future_range` -/
theorem is_valid_ipv_future_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_ipv_future_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipvFutureChars (asciiChars (absRange bs start.val stop.val)))) ∧
      (∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → r = true → UPProtocol.Basics.UUri.hostOnly ("[" ++ s ++ "]") = true) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_ipv_future_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs hr
  rw [hp] at hr
  simp only [Bool.and_eq_true] at hr
  exact ipvFuture_bracket_host s (by rw [hs]; exact hr.2)

/-- `uri::host::is_valid_host_range` -/
theorem is_valid_host_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_host_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           hostOnlyChars (asciiChars (absRange bs start.val stop.val)))) ∧
      (∀ s : String, s.toList = asciiChars (absRange bs start.val stop.val) → r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) && UPProtocol.Basics.UUri.hostOnly s)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_host_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs; rw [hostOnly_eq_hostOnlyChars, hs]; exact hp

/-- `uri::host::is_valid_host` -/
theorem is_valid_host_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.host.is_valid_host bs = ok r ∧ (r = (match String.fromUTF8? (toByteArray (absBytes bs)) with
           | some s => UPProtocol.Basics.UUri.hostOnly s
           | none => false)) :=
  ok_of_spec (is_valid_host_spec bs)

/-- `uri::AuthorityName::clone` -/
theorem authority_name_clone_refines (x : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.AuthorityName.Insts.CoreCloneClone.clone x = ok r ∧ (r = x) ∧
      (UPProtocol.Basics.UUri.wellFormed ⟨absAuthority r, 0, 1, 0, 0⟩ = UPProtocol.Basics.UUri.wellFormed ⟨absAuthority x, 0, 1, 0, 0⟩) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (authority_name_clone_spec x)
  refine ⟨r, hr, hp, ?_⟩
  rw [hp]

/-- `uri::authority::AuthorityName::empty` -/
theorem AuthorityName.empty_refines  :
    ∃ a, UpCoreStatusHex.uri.authority.AuthorityName.impl.empty = ok a ∧ (AuthorityWf a ∧ a.byte_len = 0#u8 ∧ absAuthorityBytes a = [] ∧ absAuthority a = "") ∧
      (UPProtocol.Basics.UUri.wellFormed ⟨absAuthority a, 0, 1, 0, 0⟩ = true) := by
  obtain ⟨a, ha, hp⟩ := ok_of_spec (AuthorityName.empty_spec )
  refine ⟨a, ha, hp, ?_⟩
  rw [hp.2.2.2]; exact wellFormed_local

/-- `uri::authority::AuthorityName::wildcard` -/
theorem AuthorityName.wildcard_refines  :
    ∃ a, UpCoreStatusHex.uri.authority.AuthorityName.impl.wildcard = ok a ∧ (AuthorityWf a ∧ a.byte_len = 1#u8 ∧ absAuthorityBytes a = [42] ∧
      absAuthority a = UPProtocol.Basics.UUri.anyAuthority) :=
  ok_of_spec (AuthorityName.wildcard_spec )

/-- `uri::authority::AuthorityName::from_utf8_bytes` -/
theorem AuthorityName.from_utf8_bytes_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.authority.AuthorityName.impl.from_utf8_bytes bs = ok r ∧ (match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if bs.length ≤ 128 then
          ∃ a, r = .Ok a ∧ AuthorityWf a ∧ absAuthorityBytes a = absBytes bs ∧ absAuthority a = s
        else r = .Err .AuthorityTooLong) ∧
      (∀ s, String.fromUTF8? (toByteArray (absBytes bs)) = some s → 128 < bs.length → UPProtocol.Basics.UUri.wellFormed ⟨s, 0, 1, 0, 0⟩ = false) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (AuthorityName.from_utf8_bytes_spec bs)
  refine ⟨r, hr, hp, ?_⟩
  intro s hs hl; exact long_authority_not_wellFormed hs (by rw [absBytes_length]; exact hl)

/-- `uri::authority::AuthorityName::from_valid_bytes` -/
theorem AuthorityName.from_valid_bytes_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.authority.AuthorityName.impl.from_valid_bytes bs = ok r ∧ (match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if bs.length > 128 then
          r = .Err .AuthorityTooLong
        else if s.isEmpty ∨ UPProtocol.Basics.UUri.hostOnly s = true then
          ∃ a, r = .Ok a ∧ AuthorityWf a ∧ absAuthorityBytes a = absBytes bs ∧ absAuthority a = s
        else r = .Err .InvalidAuthority) :=
  ok_of_spec (AuthorityName.from_valid_bytes_spec bs)

/-- `uri::authority::AuthorityName::len` -/
theorem AuthorityName.len_refines (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.authority.AuthorityName.impl.len a = ok r ∧ (r.val = a.byte_len.val) ∧
      (128 < r.val → UPProtocol.Basics.UUri.wellFormed ⟨absAuthority a, 0, 1, 0, 0⟩ = false) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (AuthorityName.len_spec a)
  refine ⟨r, hr, hp, ?_⟩
  intro h; rw [absAuthority_over a (by omega)]; exact wellFormed_slash

/-- `uri::authority::AuthorityName::is_empty` -/
theorem AuthorityName.is_empty_refines (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.authority.AuthorityName.impl.is_empty a = ok r ∧ (r = (a.byte_len.val == 0) ∧ (AuthorityWf a → r = (absAuthority a).isEmpty)) ∧
      (r = true → UPProtocol.Basics.UUri.wellFormed ⟨absAuthority a, 0, 1, 0, 0⟩ = true) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (AuthorityName.is_empty_spec a)
  refine ⟨r, hr, hp, ?_⟩
  intro hr
  rw [hp.1] at hr
  rw [absAuthority_zero a (by simpa using hr)]
  exact wellFormed_local

/-- `uri::authority::AuthorityName::is_wildcard` -/
theorem AuthorityName.is_wildcard_refines (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.authority.AuthorityName.impl.is_wildcard a = ok r ∧ (r = (absAuthority a == UPProtocol.Basics.UUri.anyAuthority)) :=
  ok_of_spec (AuthorityName.is_wildcard_spec a)

/-- `uri::authority::AuthorityName::as_bytes` -/
theorem AuthorityName.as_bytes_refines (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ s, UpCoreStatusHex.uri.authority.AuthorityName.impl.as_bytes a = ok s ∧ (absBytes s = if a.byte_len.val ≤ 128 then absAuthorityBytes a else []) ∧
      (AuthorityWf a → String.fromUTF8? (toByteArray (absBytes s)) = some (absAuthority a)) ∧
      (128 < a.byte_len.val → UPProtocol.Basics.UUri.wellFormed ⟨absAuthority a, 0, 1, 0, 0⟩ = false) := by
  obtain ⟨s, hs, hp⟩ := ok_of_spec (AuthorityName.as_bytes_spec a)
  refine ⟨s, hs, hp, fun hwf => ?_, fun h => ?_⟩
  · rw [hp]; simp only [hwf.1, ↓reduceIte]; exact hwf.fromUTF8?
  · rw [absAuthority_over a h]; exact wellFormed_slash

/-- `uri::authority::AuthorityName::as_str` -/
theorem AuthorityName.as_str_refines (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ t, UpCoreStatusHex.uri.authority.AuthorityName.impl.as_str a = ok t ∧ ((AuthorityWf a → absBytes t = absAuthorityBytes a ∧
        String.fromUTF8? (toByteArray (absBytes t)) = some (absAuthority a)) ∧
      (¬ AuthorityWf a → absBytes t = [])) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.authority_field = a → AuthorityWf a → String.fromUTF8? (toByteArray (absBytes t)) = some (absUUri u).authorityName) := by
  obtain ⟨t, ht, hp⟩ := ok_of_spec (AuthorityName.as_str_spec a)
  refine ⟨t, ht, hp, ?_⟩
  intro u hu hwf; subst hu; exact (hp.1 hwf).2

/-- `uri::authority::AuthorityName::is_valid` -/
theorem AuthorityName.is_valid_refines (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.authority.AuthorityName.impl.is_valid a = ok r ∧ (r = (decide ((absAuthority a).length ≤ 128) &&
           ((absAuthority a).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority a)) &&
           !(absAuthority a).toList.contains '/') ∧
      (r = true → AuthorityWf a)) :=
  ok_of_spec (AuthorityName.is_valid_spec a)

/-- `uri::authority::AuthorityName::from_str` -/
theorem AuthorityName.from_str_refines (text : Str) :
    ∃ r, UpCoreStatusHex.uri.AuthorityName.Insts.CoreStrTraitsFromStrUUriError.from_str text = ok r ∧ (match String.fromUTF8? (toByteArray (absBytes text)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if Slice.length text > 128 then
          r = .Err .AuthorityTooLong
        else if s.isEmpty ∨ UPProtocol.Basics.UUri.hostOnly s = true then
          ∃ a, r = .Ok a ∧ AuthorityWf a ∧ absAuthorityBytes a = absBytes text ∧ absAuthority a = s
        else r = .Err .InvalidAuthority) :=
  ok_of_spec (AuthorityName.from_str_spec text)

/-- `uri::authority::AuthorityName::eq` -/
theorem AuthorityName.eq_refines (a b : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq a b = ok r ∧ (r = (a.byte_len == b.byte_len && absAuthorityBytes a == absAuthorityBytes b) ∧
      (AuthorityWf a → AuthorityWf b → r = (absAuthority a == absAuthority b))) ∧
      (r = true → ∀ v : UPProtocol.Basics.UUri, { v with authorityName := absAuthority a } = { v with authorityName := absAuthority b }) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (AuthorityName.eq_spec a b)
  refine ⟨r, hr, hp, ?_⟩
  intro hr v
  rw [hp.1] at hr
  simp only [Bool.and_eq_true, beq_iff_eq] at hr
  rw [absAuthority_congr hr.1 hr.2]

/-- `uri::UUriError::clone` -/
theorem uuri_error_clone_refines (x : UpCoreStatusHex.uri.UUriError) :
    ∃ r, UpCoreStatusHex.uri.UUriError.Insts.CoreCloneClone.clone x = ok r ∧ (r = x) ∧
      (∀ bs : Slice U8, UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Err r) → ∀ s, String.fromUTF8? (toByteArray (absBytes bs)) = some s → UPProtocol.Basics.UUri.parse? s = none) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (uuri_error_clone_spec x)
  refine ⟨r, hr, hp, ?_⟩
  intro bs hb; exact parse_refusal_is_spec_refusal hb

/-- `uri::UUriError::code` -/
theorem UUriError.code_refines (e : UpCoreStatusHex.uri.UUriError) :
    ∃ r, UpCoreStatusHex.uri.UUriError.impl.code e = ok r ∧ (r.val = uuriErrorCode e) ∧
      (0 < r.val ∧ ∀ bs : Slice U8, UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Err e) → ∀ s, String.fromUTF8? (toByteArray (absBytes bs)) = some s → UPProtocol.Basics.UUri.parse? s = none) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UUriError.code_spec e)
  refine ⟨r, hr, hp, ?_⟩
  refine ⟨?_, fun bs hb => parse_refusal_is_spec_refusal hb⟩
  rw [hp]; cases e <;> simp [uuriErrorCode]

/-- `uri::UUriError::eq` -/
theorem UUriError.eq_refines (a b : UpCoreStatusHex.uri.UUriError) :
    ∃ r, UpCoreStatusHex.uri.UUriError.Insts.CoreCmpPartialEqUUriError.eq a b = ok r ∧ (r = true ↔ a = b) ∧
      (∀ bs : Slice U8, r = true → UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Err a) → UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok (.Err b) ∧ ∀ s, String.fromUTF8? (toByteArray (absBytes bs)) = some s → UPProtocol.Basics.UUri.parse? s = none) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UUriError.eq_spec a b)
  refine ⟨r, hr, hp, ?_⟩
  intro bs hr hb
  have hab := hp.mp hr
  subst hab
  exact ⟨hb, parse_refusal_is_spec_refusal hb⟩

/-- `uri::EntityId::clone` -/
theorem entity_id_clone_refines (x : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.Insts.CoreCloneClone.clone x = ok r ∧ (r = x) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, absUUri { u with entity_field := r } = absUUri { u with entity_field := x }) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (entity_id_clone_spec x)
  refine ⟨r, hr, hp, ?_⟩
  intro u; rw [hp]

/-- `uri::EntityId::any` -/
theorem EntityId.any_refines  :
    ∃ e, UpCoreStatusHex.uri.EntityId.impl.any = ok e ∧ (absEntityTypeId e = UPProtocol.Basics.UUri.anyId ∧
      absEntityInstanceId e = UPProtocol.Basics.UUri.anyId ∧
      e.packed.val = 4294967295) :=
  ok_of_spec (EntityId.any_spec )

/-- `uri::EntityId::from_packed` -/
theorem EntityId.from_packed_refines (packed : U32) :
    ∃ e, UpCoreStatusHex.uri.EntityId.impl.from_packed packed = ok e ∧ (e = { packed := packed }) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.entity_field = e → (absUUri u).typeId.val = packed.val % 65536 ∧ (absUUri u).instanceId.val = packed.val / 65536) := by
  obtain ⟨e, he, hp⟩ := ok_of_spec (EntityId.from_packed_spec packed)
  refine ⟨e, he, hp, ?_⟩
  intro u hu; subst hp; simp [absUUri, absEntityTypeId, absEntityInstanceId, hu]

/-- `uri::EntityId::from_parts` -/
theorem EntityId.from_parts_refines (type_id instance_id : U16) :
    ∃ e, UpCoreStatusHex.uri.EntityId.impl.from_parts type_id instance_id = ok e ∧ ((absEntityTypeId e).val = type_id.val ∧
      (absEntityInstanceId e).val = instance_id.val) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.entity_field = e → (absUUri u).typeId.val = type_id.val ∧ (absUUri u).instanceId.val = instance_id.val) := by
  obtain ⟨e, he, hp⟩ := ok_of_spec (EntityId.from_parts_spec type_id instance_id)
  refine ⟨e, he, hp, ?_⟩
  intro u hu; simp only [absUUri, hu]; exact hp

/-- `uri::EntityId::try_from_u64_parts` -/
theorem EntityId.try_from_u64_parts_refines (type_id instance_id : U64) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.try_from_u64_parts type_id instance_id = ok r ∧ (if type_id.val < 65536 ∧ instance_id.val < 65536 then
        ∃ e, r = .Ok e ∧
          (absEntityTypeId e).val = type_id.val ∧
          (absEntityInstanceId e).val = instance_id.val
      else
        r = .Err .FieldOutOfRange) ∧
      ((∃ e, r = .Ok e) ↔ (UPProtocol.Basics.UUri.fromFields? "" type_id.val instance_id.val 0 0).isSome) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (EntityId.try_from_u64_parts_spec type_id instance_id)
  refine ⟨r, hr, hp, ?_⟩
  by_cases hc : type_id.val < 65536 ∧ instance_id.val < 65536
  · simp only [hc, and_self, ↓reduceIte] at hp
    obtain ⟨e, he, _⟩ := hp
    simp [UPProtocol.Basics.UUri.fromFields?, hc, he]
  · simp only [hc, ↓reduceIte] at hp
    simp only [hp, reduceCtorEq]
    simp only [UPProtocol.Basics.UUri.fromFields?]
    split
    · rename_i h; exact absurd ⟨h.1, h.2.1⟩ hc
    · simp

/-- `uri::EntityId::as_u32` -/
theorem EntityId.as_u32_refines (e : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.as_u32 e = ok r ∧ (r = e.packed) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.entity_field = e → r.val = (absUUri u).instanceId.val * 65536 + (absUUri u).typeId.val) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (EntityId.as_u32_spec e)
  refine ⟨r, hr, hp, ?_⟩
  intro u hu; simp only [absUUri, absEntityTypeId, absEntityInstanceId, hu, hp]; omega

/-- `uri::EntityId::type_id` -/
theorem EntityId.type_id_refines (e : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.type_id e = ok r ∧ (r.val = (absEntityTypeId e).val) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.entity_field = e → r.val = (absUUri u).typeId.val) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (EntityId.type_id_spec e)
  refine ⟨r, hr, hp, ?_⟩
  intro u hu; simp only [absUUri, hu]; exact hp

/-- `uri::EntityId::instance_id` -/
theorem EntityId.instance_id_refines (e : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.instance_id e = ok r ∧ (r.val = (absEntityInstanceId e).val) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.entity_field = e → r.val = (absUUri u).instanceId.val) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (EntityId.instance_id_spec e)
  refine ⟨r, hr, hp, ?_⟩
  intro u hu; simp only [absUUri, hu]; exact hp

/-- `uri::EntityId::has_wildcard_type` -/
theorem EntityId.has_wildcard_type_refines (e : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.has_wildcard_type e = ok r ∧ (r = (absEntityTypeId e == UPProtocol.Basics.UUri.anyId)) :=
  ok_of_spec (EntityId.has_wildcard_type_spec e)

/-- `uri::EntityId::has_wildcard_instance` -/
theorem EntityId.has_wildcard_instance_refines (e : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.has_wildcard_instance e = ok r ∧ (r = (absEntityInstanceId e == UPProtocol.Basics.UUri.anyId)) :=
  ok_of_spec (EntityId.has_wildcard_instance_spec e)

/-- `uri::EntityId::is_valid` -/
theorem EntityId.is_valid_refines (e : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.impl.is_valid e = ok r ∧ (r = (absEntityInstanceId e != 0)) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, u.entity_field = e → r = false → (absUUri u).wellFormed = false) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (EntityId.is_valid_spec e)
  refine ⟨r, hr, hp, ?_⟩
  intro u hu hr
  rw [hp] at hr
  simp only [bne_eq_false_iff_eq] at hr
  simp [UPProtocol.Basics.UUri.wellFormed, absUUri, hu, hr]

/-- `uri::EntityId::eq` -/
theorem EntityId.eq_refines (a b : UpCoreStatusHex.uri.EntityId) :
    ∃ r, UpCoreStatusHex.uri.EntityId.Insts.CoreCmpPartialEqEntityId.eq a b = ok r ∧ (r = decide (a.packed = b.packed) ∧
      r = (absEntityTypeId a == absEntityTypeId b &&
           absEntityInstanceId a == absEntityInstanceId b)) ∧
      (r = true → ∀ u : UpCoreStatusHex.uri.UUri, absUUri { u with entity_field := a } = absUUri { u with entity_field := b }) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (EntityId.eq_spec a b)
  refine ⟨r, hr, hp, ?_⟩
  intro hr u
  rw [hp.1] at hr
  have hab : a = b := by
    cases a; cases b; simp_all
  rw [hab]

/-- `uri::UUri::clone` -/
theorem uuri_clone_refines (x : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.Insts.CoreCloneClone.clone x = ok r ∧ (r = x) ∧
      (absUUri r = absUUri x) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (uuri_clone_spec x)
  refine ⟨r, hr, hp, ?_⟩
  rw [hp]

/-- `uri::UUri::any` -/
theorem UUri.any_refines  :
    ∃ u, UpCoreStatusHex.uri.UUri.impl.any = ok u ∧ (absUUri u = UPProtocol.Basics.UUri.all ∧ AuthorityWf u.authority_field) :=
  ok_of_spec (UUri.any_spec )

/-- `uri::UUri::new` -/
theorem UUri.new_refines (a : UpCoreStatusHex.uri.AuthorityName) (e : UpCoreStatusHex.uri.EntityId) (ver : U8) (res : U16) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.new a e ver res = ok r ∧ (match validity (decide (128 < a.byte_len.val)) (absUUri ⟨a, e, ver, res⟩) with
      | .Ok _ => r = .Ok ⟨a, e, ver, res⟩ ∧ (absUUri ⟨a, e, ver, res⟩).wellFormed = true ∧ AuthorityWf a
      | .Err err => r = .Err err ∧ (absUUri ⟨a, e, ver, res⟩).wellFormed = false) :=
  ok_of_spec (UUri.new_spec a e ver res)

/-- `uri::UUri::from_packed_fields` -/
theorem UUri.from_packed_fields_refines (a : UpCoreStatusHex.uri.AuthorityName) (e : UpCoreStatusHex.uri.EntityId) (ver : U8) (res : U16) :
    ∃ u, UpCoreStatusHex.uri.UUri.impl.from_packed_fields a e ver res = ok u ∧ (u = { authority_field := a, entity_field := e, major_field := ver, resource_field := res }) ∧
      ((absUUri u).authorityName = absAuthority a ∧ (absUUri u).major.val = ver.val ∧ (absUUri u).resourceId.val = res.val) := by
  obtain ⟨u, hu, hp⟩ := ok_of_spec (UUri.from_packed_fields_spec a e ver res)
  refine ⟨u, hu, hp, ?_⟩
  subst hp; exact ⟨rfl, rfl, rfl⟩

/-- `uri::UUri::try_from_fields` -/
theorem UUri.try_from_fields_refines (a : UpCoreStatusHex.uri.AuthorityName) (t i v r : U64) :
    ∃ res, UpCoreStatusHex.uri.UUri.impl.try_from_fields a t i v r = ok res ∧ (if a.byte_len.val > 128 then
        res = .Err .AuthorityTooLong
      else if ¬ (toByteArray (absAuthorityBytes a)).IsValidUTF8 then
        res = .Err .InvalidUtf8
      else
        match UPProtocol.Basics.UUri.fromFields? (absAuthority a) t.val i.val v.val r.val with
        | none => res = .Err .FieldOutOfRange
        | some u' => ∃ u, res = .Ok u ∧ absUUri u = u' ∧ u.authority_field = a ∧ AuthorityWf u.authority_field) :=
  ok_of_spec (UUri.try_from_fields_spec a t i v r)

/-- `uri::UUri::authority` -/
theorem UUri.authority_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ a, UpCoreStatusHex.uri.UUri.impl.authority u = ok a ∧ (a = u.authority_field) ∧
      (absAuthority a = (absUUri u).authorityName) := by
  obtain ⟨a, ha, hp⟩ := ok_of_spec (UUri.authority_spec u)
  refine ⟨a, ha, hp, ?_⟩
  rw [hp]; rfl

/-- `uri::UUri::authority_bytes` -/
theorem UUri.authority_bytes_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ s, UpCoreStatusHex.uri.UUri.impl.authority_bytes u = ok s ∧ (absBytes s = if u.authority_field.byte_len.val ≤ 128 then absAuthorityBytes u.authority_field else []) ∧
      (AuthorityWf u.authority_field → String.fromUTF8? (toByteArray (absBytes s)) = some (absUUri u).authorityName) := by
  obtain ⟨s, hs, hp⟩ := ok_of_spec (UUri.authority_bytes_spec u)
  refine ⟨s, hs, hp, fun hwf => ?_⟩
  rw [hp]; simp only [hwf.1, ↓reduceIte]; exact hwf.fromUTF8?

/-- `uri::UUri::entity_id` -/
theorem UUri.entity_id_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ e, UpCoreStatusHex.uri.UUri.impl.entity_id u = ok e ∧ (e = u.entity_field) ∧
      (absEntityTypeId e = (absUUri u).typeId ∧ absEntityInstanceId e = (absUUri u).instanceId) := by
  obtain ⟨e, he, hp⟩ := ok_of_spec (UUri.entity_id_spec u)
  refine ⟨e, he, hp, ?_⟩
  rw [hp]; exact ⟨rfl, rfl⟩

/-- `uri::UUri::uentity_id` -/
theorem UUri.uentity_id_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.uentity_id u = ok r ∧ (r = u.entity_field.packed) ∧
      (r.val = (absUUri u).instanceId.val * 65536 + (absUUri u).typeId.val) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UUri.uentity_id_spec u)
  refine ⟨r, hr, hp, ?_⟩
  simp only [absUUri, absEntityTypeId, absEntityInstanceId, hp]; omega

/-- `uri::UUri::uentity_type_id` -/
theorem UUri.uentity_type_id_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.uentity_type_id u = ok r ∧ (r.val = (absUUri u).typeId.val) :=
  ok_of_spec (UUri.uentity_type_id_spec u)

/-- `uri::UUri::uentity_instance_id` -/
theorem UUri.uentity_instance_id_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.uentity_instance_id u = ok r ∧ (r.val = (absUUri u).instanceId.val) :=
  ok_of_spec (UUri.uentity_instance_id_spec u)

/-- `uri::UUri::uentity_major_version` -/
theorem UUri.uentity_major_version_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.uentity_major_version u = ok r ∧ (r.val = (absUUri u).major.val) :=
  ok_of_spec (UUri.uentity_major_version_spec u)

/-- `uri::UUri::resource_id` -/
theorem UUri.resource_id_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.resource_id u = ok r ∧ (r.val = (absUUri u).resourceId.val) :=
  ok_of_spec (UUri.resource_id_spec u)

/-- `uri::UUri::to_uri_ref` -/
theorem UUri.to_uri_ref_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ v, UpCoreStatusHex.uri.UUri.impl.to_uri_ref u = ok v ∧ ((u.authority_field.byte_len.val ≤ 128 →
        absBytes v.authority_slice = absAuthorityBytes u.authority_field ∧ absUUriRef v = absUUri u) ∧
      (AuthorityWf u.authority_field → ViewWf v)) ∧
      (AuthorityWf u.authority_field → (absUUriRef v).wellFormed = (absUUri u).wellFormed) := by
  obtain ⟨v, hv, hp⟩ := ok_of_spec (UUri.to_uri_ref_spec u)
  refine ⟨v, hv, hp, fun hwf => ?_⟩
  rw [(hp.1 hwf.1).2]

/-- `uri::UUri::is_valid` -/
theorem UUri.is_valid_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_valid u = ok r ∧ (r = (absUUri u).wellFormed ∧ (r = true → AuthorityWf u.authority_field)) :=
  ok_of_spec (UUri.is_valid_spec u)

/-- `uri::UUri::validate` -/
theorem UUri.validate_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.validate u = ok r ∧ (r = validity (decide (128 < u.authority_field.byte_len.val)) (absUUri u) ∧
      (r = .Ok () ↔ (absUUri u).wellFormed = true) ∧
      (r = .Ok () → AuthorityWf u.authority_field)) :=
  ok_of_spec (UUri.validate_spec u)

/-- `uri::UUri::has_unnamed_authority` -/
theorem UUri.has_unnamed_authority_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.has_unnamed_authority u = ok r ∧ (r = (u.authority_field.byte_len.val == 0) ∧
      (AuthorityWf u.authority_field → r = (absUUri u).authorityName.isEmpty)) :=
  ok_of_spec (UUri.has_unnamed_authority_spec u)

/-- `uri::UUri::has_wildcard_authority` -/
theorem UUri.has_wildcard_authority_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.has_wildcard_authority u = ok r ∧ (r = ((absUUri u).authorityName == UPProtocol.Basics.UUri.anyAuthority)) :=
  ok_of_spec (UUri.has_wildcard_authority_spec u)

/-- `uri::UUri::has_wildcard_entity_type` -/
theorem UUri.has_wildcard_entity_type_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.has_wildcard_entity_type u = ok r ∧ (r = ((absUUri u).typeId == UPProtocol.Basics.UUri.anyId)) :=
  ok_of_spec (UUri.has_wildcard_entity_type_spec u)

/-- `uri::UUri::has_wildcard_entity_instance` -/
theorem UUri.has_wildcard_entity_instance_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.has_wildcard_entity_instance u = ok r ∧ (r = ((absUUri u).instanceId == UPProtocol.Basics.UUri.anyId)) :=
  ok_of_spec (UUri.has_wildcard_entity_instance_spec u)

/-- `uri::UUri::has_wildcard_version` -/
theorem UUri.has_wildcard_version_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.has_wildcard_version u = ok r ∧ (r = ((absUUri u).major == UPProtocol.Basics.UUri.anyVersion)) :=
  ok_of_spec (UUri.has_wildcard_version_spec u)

/-- `uri::UUri::has_wildcard_resource_id` -/
theorem UUri.has_wildcard_resource_id_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.has_wildcard_resource_id u = ok r ∧ (r = ((absUUri u).resourceId == UPProtocol.Basics.UUri.anyId)) :=
  ok_of_spec (UUri.has_wildcard_resource_id_spec u)

/-- `uri::UUri::is_wildcard` -/
theorem UUri.is_wildcard_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_wildcard u = ok r ∧ (r = decide (¬ (absUUri u).concrete)) :=
  ok_of_spec (UUri.is_wildcard_spec u)

/-- `uri::UUri::is_concrete` -/
theorem UUri.is_concrete_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_concrete u = ok r ∧ (r = decide (absUUri u).concrete) :=
  ok_of_spec (UUri.is_concrete_spec u)

/-- `uri::UUri::is_rpc_method` -/
theorem UUri.is_rpc_method_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_rpc_method u = ok r ∧ (r = decide (absUUri u).method) :=
  ok_of_spec (UUri.is_rpc_method_spec u)

/-- `uri::UUri::is_rpc_response` -/
theorem UUri.is_rpc_response_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_rpc_response u = ok r ∧ (r = decide (absUUri u).reply) :=
  ok_of_spec (UUri.is_rpc_response_spec u)

/-- `uri::UUri::is_event` -/
theorem UUri.is_event_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_event u = ok r ∧ (r = decide (absUUri u).topic) :=
  ok_of_spec (UUri.is_event_spec u)

/-- `uri::UUri::is_notification_destination` -/
theorem UUri.is_notification_destination_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.is_notification_destination u = ok r ∧ (r = decide (absUUri u).reply) :=
  ok_of_spec (UUri.is_notification_destination_spec u)

/-- `uri::UUri::eq` -/
theorem UUri.eq_refines (u v : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.UUri.Insts.CoreCmpPartialEqUUri.eq u v = ok r ∧ (r = (u.entity_field.packed == v.entity_field.packed &&
           u.major_field == v.major_field &&
           u.resource_field == v.resource_field &&
           (u.authority_field.byte_len == v.authority_field.byte_len &&
            absAuthorityBytes u.authority_field == absAuthorityBytes v.authority_field)) ∧
      (AuthorityWf u.authority_field → AuthorityWf v.authority_field →
        r = (absUUri u == absUUri v))) :=
  ok_of_spec (UUri.eq_spec u v)

/-- `uri::UUriRef::clone` -/
theorem uuri_ref_clone_refines (x : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.Insts.CoreCloneClone.clone x = ok r ∧ (r = x) ∧
      (absUUriRef r = absUUriRef x) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (uuri_ref_clone_spec x)
  refine ⟨r, hr, hp, ?_⟩
  rw [hp]

/-- `uri::UUriRef::try_from_parts` -/
theorem UUriRef.try_from_parts_refines (bs : Slice U8) (e : UpCoreStatusHex.uri.EntityId) (ver : U8) (res : U16) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.try_from_parts bs e ver res = ok r ∧ (match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if bs.length ≤ 128 then
          ∃ ur, r = .Ok ur ∧ ur.authority_slice = bs ∧ ViewWf ur ∧
            absUUriRef ur = {
              authorityName := s
              typeId := absEntityTypeId e
              instanceId := absEntityInstanceId e
              major := ⟨ver.val, by have := ver.hBounds; simpa using this⟩
              resourceId := ⟨res.val, by have := res.hBounds; simpa using this⟩ }
        else
          r = .Err .AuthorityTooLong) :=
  ok_of_spec (UUriRef.try_from_parts_spec bs e ver res)

/-- `uri::UUriRef::authority_bytes` -/
theorem UUriRef.authority_bytes_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ s, UpCoreStatusHex.uri.UUriRef.impl.authority_bytes u = ok s ∧ (s = u.authority_slice) ∧
      (absAuthoritySlice s = (absUUriRef u).authorityName) := by
  obtain ⟨s, hs, hp⟩ := ok_of_spec (UUriRef.authority_bytes_spec u)
  refine ⟨s, hs, hp, ?_⟩
  rw [hp]; rfl

/-- `uri::UUriRef::entity_id` -/
theorem UUriRef.entity_id_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ e, UpCoreStatusHex.uri.UUriRef.impl.entity_id u = ok e ∧ (e = u.entity_field) ∧
      (absEntityTypeId e = (absUUriRef u).typeId ∧ absEntityInstanceId e = (absUUriRef u).instanceId) := by
  obtain ⟨e, he, hp⟩ := ok_of_spec (UUriRef.entity_id_spec u)
  refine ⟨e, he, hp, ?_⟩
  rw [hp]; exact ⟨rfl, rfl⟩

/-- `uri::UUriRef::uentity_type_id` -/
theorem UUriRef.uentity_type_id_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.uentity_type_id u = ok r ∧ (r.val = (absUUriRef u).typeId.val) :=
  ok_of_spec (UUriRef.uentity_type_id_spec u)

/-- `uri::UUriRef::uentity_instance_id` -/
theorem UUriRef.uentity_instance_id_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.uentity_instance_id u = ok r ∧ (r.val = (absUUriRef u).instanceId.val) :=
  ok_of_spec (UUriRef.uentity_instance_id_spec u)

/-- `uri::UUriRef::uentity_major_version` -/
theorem UUriRef.uentity_major_version_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.uentity_major_version u = ok r ∧ (r.val = (absUUriRef u).major.val) :=
  ok_of_spec (UUriRef.uentity_major_version_spec u)

/-- `uri::UUriRef::resource_id` -/
theorem UUriRef.resource_id_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.resource_id u = ok r ∧ (r.val = (absUUriRef u).resourceId.val) :=
  ok_of_spec (UUriRef.resource_id_spec u)

/-- `uri::UUriRef::is_valid` -/
theorem UUriRef.is_valid_refines (u : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.is_valid u = ok r ∧ (r = (absUUriRef u).wellFormed) :=
  ok_of_spec (UUriRef.is_valid_spec u)

/-- `uri::UUriRef::validate` -/
theorem UUriRef.validate_refines (v : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.validate v = ok r ∧ (r = validity (decide (128 < v.authority_slice.length)) (absUUriRef v) ∧
      (r = .Ok () ↔ (absUUriRef v).wellFormed = true)) :=
  ok_of_spec (UUriRef.validate_spec v)

/-- `uri::UUriRef::to_owned_uuri` -/
theorem UUriRef.to_owned_uuri_refines (v : UpCoreStatusHex.uri.UUriRef) :
    ∃ u, UpCoreStatusHex.uri.UUriRef.impl.to_owned_uuri v = ok u ∧ (absAuthorityBytes u.authority_field =
        (if v.authority_slice.length ≤ 128 then absBytes v.authority_slice else []) ∧
      u.entity_field = v.entity_field ∧ u.major_field = v.major_field ∧
      u.resource_field = v.resource_field ∧
      (ViewWf v → AuthorityWf u.authority_field ∧ absUUri u = absUUriRef v)) ∧
      (ViewWf v → (absUUri u).wellFormed = (absUUriRef v).wellFormed) := by
  obtain ⟨u, hu, hp⟩ := ok_of_spec (UUriRef.to_owned_uuri_spec v)
  refine ⟨u, hu, hp, fun hwf => ?_⟩
  rw [(hp.2.2.2.2 hwf).2]

/-- `uri::UUriRef::from` (`From<&UUri>`) -/
theorem UUriRef.from_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ v, UpCoreStatusHex.uri.UUriRef.Insts.CoreConvertFromSharedAUUri.from u = ok v ∧ ((u.authority_field.byte_len.val ≤ 128 →
        absBytes v.authority_slice = absAuthorityBytes u.authority_field ∧ absUUriRef v = absUUri u) ∧
      (AuthorityWf u.authority_field → ViewWf v)) ∧
      (AuthorityWf u.authority_field → (absUUriRef v).wellFormed = (absUUri u).wellFormed) := by
  obtain ⟨v, hv, hp⟩ := ok_of_spec (UUriRef.from_spec u)
  refine ⟨v, hv, hp, fun hwf => ?_⟩
  rw [(hp.1 hwf.1).2]

/-- `uri::UUri::from` (`From<UUriRef>`) -/
theorem UUri.from_refines (v : UpCoreStatusHex.uri.UUriRef) :
    ∃ u, UpCoreStatusHex.uri.UUri.Insts.CoreConvertFromUUriRef.from v = ok u ∧ (absAuthorityBytes u.authority_field =
        (if v.authority_slice.length ≤ 128 then absBytes v.authority_slice else []) ∧
      u.entity_field = v.entity_field ∧ u.major_field = v.major_field ∧
      u.resource_field = v.resource_field ∧
      (ViewWf v → AuthorityWf u.authority_field ∧ absUUri u = absUUriRef v)) ∧
      (ViewWf v → (absUUri u).wellFormed = (absUUriRef v).wellFormed) := by
  obtain ⟨u, hu, hp⟩ := ok_of_spec (UUri.from_spec v)
  refine ⟨u, hu, hp, fun hwf => ?_⟩
  rw [(hp.2.2.2.2 hwf).2]

/-- `uri::filter::UUriRef::matches` -/
theorem UUriRef.matches_refines (p c : UpCoreStatusHex.uri.UUriRef) :
    ∃ r, UpCoreStatusHex.uri.filter.UUriRef.impl.matches p c = ok r ∧ (r = (((absUUriRef p).authorityName == UPProtocol.Basics.UUri.anyAuthority ||
             (absBytes p.authority_slice == absBytes c.authority_slice)) &&
           decide (((absUUriRef p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).typeId = (absUUriRef c).typeId) ∧
                   ((absUUriRef p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).instanceId = (absUUriRef c).instanceId) ∧
                   ((absUUriRef p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUriRef p).major = (absUUriRef c).major) ∧
                   ((absUUriRef p).resourceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).resourceId = (absUUriRef c).resourceId))) ∧
      (ViewWf p → ViewWf c → r = (absUUriRef p).rawAccepts (absUUriRef c))) :=
  ok_of_spec (UUriRef.matches_spec p c)

/-- `uri::filter::UUri::matches` -/
theorem UUri.matches_refines (p c : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.filter.UUri.impl.matches p c = ok r ∧ ((p.authority_field.byte_len.val ≤ 128 → c.authority_field.byte_len.val ≤ 128 →
        r = (((absUUri p).authorityName == UPProtocol.Basics.UUri.anyAuthority ||
               (p.authority_field.byte_len == c.authority_field.byte_len &&
                absAuthorityBytes p.authority_field == absAuthorityBytes c.authority_field)) &&
             decide (((absUUri p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUri p).typeId = (absUUri c).typeId) ∧
                     ((absUUri p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUri p).instanceId = (absUUri c).instanceId) ∧
                     ((absUUri p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUri p).major = (absUUri c).major) ∧
                     ((absUUri p).resourceId = UPProtocol.Basics.UUri.anyId ∨ (absUUri p).resourceId = (absUUri c).resourceId)))) ∧
      (AuthorityWf p.authority_field → AuthorityWf c.authority_field →
        r = (absUUri p).rawAccepts (absUUri c))) :=
  ok_of_spec (UUri.matches_spec p c)

/-- `uri::filter::UUri::checked_match` -/
theorem filter.UUri.checked_match_refines (p c : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.filter.UUri.impl.checked_match p c = ok r ∧ (match r with
      | .Ok b =>
        (absUUri p).wellFormed = true ∧ (absUUri c).wellFormed = true ∧
        some b = (absUUri p).checkedMatch (absUUri c)
      | .Err _ =>
        ((absUUri p).wellFormed = false ∨ (absUUri c).wellFormed = false) ∧
        (absUUri p).checkedMatch (absUUri c) = none) :=
  ok_of_spec (filter.UUri.checked_match_spec p c)

/-- `uri::parse::is_valid_scheme_range` -/
theorem is_valid_scheme_range_refines (bs : Slice U8) (start stop : Usize) :
    ∃ r, UpCoreStatusHex.uri.parse.is_valid_scheme_range bs start stop = ok r ∧ (r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           decide (let cs := asciiChars (absRange bs start.val stop.val);
                   cs = [] ∨ cs.map Char.toLower = ['u', 'p', ':']))) ∧
      (r = false → start.val ≤ stop.val → stop.val ≤ bs.length → ∀ rest, UPProtocol.Basics.UUri.fields? (asciiChars (absRange bs start.val stop.val) :: rest) = none) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_valid_scheme_range_spec bs start stop)
  refine ⟨r, hr, hp, ?_⟩
  intro hr h1 h2 rest
  rw [hp] at hr
  simp only [h1, h2, and_self, decide_true, Bool.true_and, decide_eq_false_iff_not] at hr
  unfold UPProtocol.Basics.UUri.fields?
  split <;> simp_all

/-- `uri::parse::parse_hex_u16_range` -/
theorem parse_hex_u16_range_refines (bs : Slice U8) (start stop max_width : Usize) :
    ∃ r, UpCoreStatusHex.uri.parse.parse_hex_u16_range bs start stop max_width = ok r ∧ (r.map UScalar.val =
        if start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧ max_width.val ≤ 4 then
          UPProtocol.Basics.Hex.read? max_width.val (asciiChars (absRange bs start.val stop.val))
        else none) :=
  ok_of_spec (parse_hex_u16_range_spec bs start stop max_width)

/-- `uri::parse::parse_bytes` -/
theorem parse_bytes_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.parse.parse_bytes bs = ok r ∧ ((resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes bs)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field)) :=
  ok_of_spec (parse_bytes_spec bs)

/-- `uri::parse::UUri::parse` -/
theorem parse.UUri.parse_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok r ∧ ((resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes bs)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field)) :=
  ok_of_spec (parse.UUri.parse_spec bs)

/-- `uri::parse::UUri::from_str` -/
theorem UUri.from_str_refines (text : Str) :
    ∃ r, UpCoreStatusHex.uri.UUri.Insts.CoreStrTraitsFromStrUUriError.from_str text = ok r ∧ ((resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes text)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field)) :=
  ok_of_spec (UUri.from_str_spec text)

/-- `uri::render::UriTextBuf::clone` -/
theorem uri_text_buf_clone_refines (x : UpCoreStatusHex.uri.render.UriTextBuf) :
    ∃ r, UpCoreStatusHex.uri.render.UriTextBuf.Insts.CoreCloneClone.clone x = ok r ∧ (r = x) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok (.Ok x) → (absUUri u).canonical?.map (fun c => c.toUTF8.toList) = some (absUriText r)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (uri_text_buf_clone_spec x)
  refine ⟨r, hr, hp, ?_⟩
  intro u hu
  obtain ⟨c, hc, ht, _⟩ := rendered_text hu
  rw [hp, hc, ht]; rfl

/-- `uri::render::UriTextBuf::from_bytes` -/
theorem UriTextBuf.from_bytes_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes bs = ok r ∧ (match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some _ =>
        if bs.length ≤ 160 then
          ∃ buf, r = .Ok buf ∧ UriTextWf buf ∧ absUriText buf = absBytes bs
        else
          r = .Err .TextTooLong) ∧
      (∀ (u : UpCoreStatusHex.uri.UUri) (c : String), (absUUri u).canonical? = some c → absBytes bs = c.toUTF8.toList → ∃ buf, r = .Ok buf ∧ absUriText buf = absBytes bs) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UriTextBuf.from_bytes_spec bs)
  refine ⟨r, hr, hp, ?_⟩
  intro u c hc hb
  have hlen : bs.length ≤ 160 := by
    have := canonical_text_short hc
    rw [← hb, absBytes_length] at this; omega
  have hs : String.fromUTF8? (toByteArray (absBytes bs)) = some c := by
    rw [hb]; exact fromUTF8?_toUTF8_toList c
  rw [hs] at hp
  simp only [hlen, ↓reduceIte] at hp
  obtain ⟨buf, hbuf, _, htext⟩ := hp
  exact ⟨buf, hbuf, htext⟩

/-- `uri::render::UriTextBuf::len` -/
theorem UriTextBuf.len_refines (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    ∃ n, UpCoreStatusHex.uri.render.UriTextBuf.impl.len r = ok n ∧ (n.val = r.byte_len.val) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok (.Ok r) → ∃ c, (absUUri u).canonical? = some c ∧ n.val = c.toUTF8.toList.length) := by
  obtain ⟨n, hn, hp⟩ := ok_of_spec (UriTextBuf.len_spec r)
  refine ⟨n, hn, hp, ?_⟩
  intro u hu
  obtain ⟨c, hc, ht, hlen⟩ := rendered_text hu
  refine ⟨c, hc, ?_⟩
  rw [hp, ← ht, absUriText_length r (by omega)]

/-- `uri::render::UriTextBuf::is_empty` -/
theorem UriTextBuf.is_empty_refines (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    ∃ b, UpCoreStatusHex.uri.render.UriTextBuf.impl.is_empty r = ok b ∧ (b = (r.byte_len.val == 0)) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok (.Ok r) → (absUUri u).canonical?.isSome ∧ b = false) := by
  obtain ⟨b, hb, hp⟩ := ok_of_spec (UriTextBuf.is_empty_spec r)
  refine ⟨b, hb, hp, ?_⟩
  intro u hu
  obtain ⟨c, hc, ht, hlen⟩ := rendered_text hu
  refine ⟨by simp [hc], ?_⟩
  have hne := canonical_ne_empty hc
  rw [← ht] at hne
  have hpos : r.byte_len.val ≠ 0 := by
    intro h0
    apply hne
    rw [← List.length_eq_zero_iff, absUriText_length r (by omega), h0]
  rw [hp]; simpa using hpos

/-- `uri::render::UriTextBuf::as_bytes` -/
theorem UriTextBuf.as_bytes_refines (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    ∃ s, UpCoreStatusHex.uri.render.UriTextBuf.impl.as_bytes r = ok s ∧ (absBytes s = if r.byte_len.val ≤ 160 then absUriText r else []) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok (.Ok r) → (absUUri u).canonical?.map (fun c => c.toUTF8.toList) = some (absBytes s)) := by
  obtain ⟨s, hs, hp⟩ := ok_of_spec (UriTextBuf.as_bytes_spec r)
  refine ⟨s, hs, hp, ?_⟩
  intro u hu
  obtain ⟨c, hc, ht, hlen⟩ := rendered_text hu
  simp only [show r.byte_len.val ≤ 160 by omega, ↓reduceIte] at hp
  rw [hc, hp, ht]; rfl

/-- `uri::render::UriTextBuf::as_str` -/
theorem UriTextBuf.as_str_refines (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    ∃ t, UpCoreStatusHex.uri.render.UriTextBuf.impl.as_str r = ok t ∧ ((UriTextWf r → absBytes t = absUriText r ∧ (toByteArray (absBytes t)).IsValidUTF8) ∧
      (¬ UriTextWf r → absBytes t = [])) ∧
      (∀ u : UpCoreStatusHex.uri.UUri, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok (.Ok r) → String.fromUTF8? (toByteArray (absBytes t)) = (absUUri u).canonical?) := by
  obtain ⟨t, ht, hp⟩ := ok_of_spec (UriTextBuf.as_str_spec r)
  refine ⟨t, ht, hp, ?_⟩
  intro u hu
  obtain ⟨x, hx, _, _, h3⟩ := ok_of_spec (UUri.to_uri_text_spec u)
  rw [hu, ok.injEq] at hx
  obtain ⟨_, hwf, hc⟩ := h3 r hx.symm
  rw [(hp.1 hwf).1, hc]

/-- `uri::render::write_slash_hex_u16` -/
theorem write_slash_hex_u16_refines (out : Slice U8) (pos : Usize) (n : U16)
    (hfit : pos.val + 1 + (UPProtocol.Basics.Hex.short n.val).length ≤ out.length) :
    ∃ res, UpCoreStatusHex.uri.render.write_slash_hex_u16 out pos n = ok res ∧ (∃ p, res.1 = .Ok p ∧ res.2.length = out.length ∧
        p.val = pos.val + 1 + (UPProtocol.Basics.Hex.short n.val).length ∧
        (absBytes res.2).take p.val =
          (absBytes out).take pos.val ++ [47] ++ asciiToBytes (UPProtocol.Basics.Hex.short n.val)) :=
  ok_of_spec (write_slash_hex_u16_spec out pos n hfit)

/-- `uri::render::render_parts_into` -/
theorem render_parts_into_refines (auth : Slice U8) (entity : UpCoreStatusHex.uri.EntityId)
    (major : U8) (res : U16) (out : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.render.render_parts_into auth entity major res out = ok r ∧
      (let v : UpCoreStatusHex.uri.UUriRef := ⟨auth, entity, major, res⟩
      r.2.length = out.length ∧
      (auth.length > 128 → r.1 = .Err .AuthorityTooLong) ∧
      (match (absUUriRef v).canonical? with
       | some s =>
         s.toUTF8.toList.length ≤ 151 ∧
         if s.toUTF8.toList.length ≤ out.length then
           ∃ p, r.1 = .Ok p ∧ p.val = s.toUTF8.toList.length ∧
             (absBytes r.2).take p.val = s.toUTF8.toList
         else r.1 = .Err .TextTooLong
       | none => ∃ err, r.1 = .Err err)) :=
  ok_of_spec (render_parts_into_spec auth entity major res out)

/-- `uri::render::UUri::render_into` -/
theorem UUri.render_into_refines (u : UpCoreStatusHex.uri.UUri) (out : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.render.UUri.impl.render_into u out = ok r ∧
      (r.2.length = out.length ∧
      (u.authority_field.byte_len.val > 128 → r.1 = .Err .AuthorityTooLong) ∧
      (match (absUUri u).canonical? with
       | some s =>
         s.toUTF8.toList.length ≤ 151 ∧
         if s.toUTF8.toList.length ≤ out.length then
           ∃ p, r.1 = .Ok p ∧ p.val = s.toUTF8.toList.length ∧
             (absBytes r.2).take p.val = s.toUTF8.toList
         else r.1 = .Err .TextTooLong
       | none => ∃ err, r.1 = .Err err)) :=
  ok_of_spec (UUri.render_into_spec u out)

/-- `uri::render::UUriRef::render_into` -/
theorem UUriRef.render_into_refines (v : UpCoreStatusHex.uri.UUriRef) (out : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.render.UUriRef.impl.render_into v out = ok r ∧
      (r.2.length = out.length ∧
      (v.authority_slice.length > 128 → r.1 = .Err .AuthorityTooLong) ∧
      (match (absUUriRef v).canonical? with
       | some s =>
         s.toUTF8.toList.length ≤ 151 ∧
         if s.toUTF8.toList.length ≤ out.length then
           ∃ p, r.1 = .Ok p ∧ p.val = s.toUTF8.toList.length ∧
             (absBytes r.2).take p.val = s.toUTF8.toList
         else r.1 = .Err .TextTooLong
       | none => ∃ err, r.1 = .Err err)) :=
  ok_of_spec (UUriRef.render_into_spec v out)

/-- `uri::render::UUri::to_uri_text` -/
theorem UUri.to_uri_text_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok r ∧ ((resultToOption r).map absUriText = (absUUri u).canonical?.map (fun s => s.toUTF8.toList) ∧
      (u.authority_field.byte_len.val > 128 → r = .Err .AuthorityTooLong) ∧
      (∀ ru, r = .Ok ru → ru.byte_len.val ≤ 151 ∧ UriTextWf ru ∧
        String.fromUTF8? (toByteArray (absUriText ru)) = (absUUri u).canonical?)) :=
  ok_of_spec (UUri.to_uri_text_spec u)

/-- `core::str::from_utf8` accepts `v` iff its bytes are valid UTF-8, in which case parsing the
resulting string slice as a `UPProtocol.Basics.UUri` agrees with decoding `v` via
`String.fromUTF8?` and applying `UPProtocol.Basics.UUri.parse?`. -/
theorem from_utf8_parse_uuri_spec (v : Slice U8) :
    ∃ r, core.str.converts.from_utf8 v = ok r ∧
      match r with
      | .Ok s => ∃ h : (toByteArray (absBytes s)).IsValidUTF8,
          s = v ∧
          (String.fromUTF8? (toByteArray (absBytes v)) >>= UPProtocol.Basics.UUri.parse?) =
            UPProtocol.Basics.UUri.parse? (String.fromUTF8 (toByteArray (absBytes s)) h)
      | .Err _ => ¬ (toByteArray (absBytes v)).IsValidUTF8 ∧
          (String.fromUTF8? (toByteArray (absBytes v)) >>= UPProtocol.Basics.UUri.parse?) = none := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (from_utf8_spec v)
  refine ⟨r, hr, ?_⟩
  by_cases h : (toByteArray (absBytes v)).IsValidUTF8
  · simp only [h, ↓reduceIte] at hp
    subst hp
    refine ⟨h, rfl, ?_⟩
    simp [String.fromUTF8?, h]
  · simp only [h, ↓reduceIte] at hp
    subst hp
    exact ⟨h, by simp [String.fromUTF8?, h]⟩

end UpCoreUri.Headline
end
