-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Utf8
import UpCoreUri.StringBridge

/-!
# Authority & IP/Host validation refinement proofs (`UpCoreUri.Proofs.Host`)
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

@[simp] theorem usize_zero_val : (0#usize).val = 0 := by scalar_tac
@[simp] theorem slice_len_val {α} (bs : Slice α) : (Slice.len bs).val = bs.length := by
  simp [Slice.len]

theorem max_authority_len_val : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := by
  unfold UpCoreStatusHex.uri.MAX_AUTHORITY_LEN; scalar_tac

theorem wildcard_authority_byte_val : UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE.val = 42 := by
  unfold UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE; rfl

theorem list_length_takeWhile_le {α} (p : α → Bool) (l : List α) :
    (l.takeWhile p).length ≤ l.length :=
  (List.takeWhile_prefix (p := p) (l := l)).length_le

/-! ## Master ASCII/UTF-8 lifting lemmas -/

theorem utf8_match_eq_ascii_chars (bs : List UInt8) (f : String → Bool)
    (hascii : ∀ s, f s = true → ∀ c ∈ s.toList, c.toNat < 128)
    (g : List Char → Bool) (hg : ∀ s, f s = g s.toList)
    (hg_ascii : ∀ l, g l = true → ∀ c ∈ l, c.toNat < 128) :
    (match String.fromUTF8? (toByteArray bs) with | some s => f s | none => false) =
      g (asciiChars bs) := by
  by_cases ha : isAsciiBytes bs
  · rw [fromUTF8?_ascii bs ha]; dsimp only; rw [hg, asciiString_toList]
  · have hex : ∃ b ∈ bs, 128 ≤ b.toNat := by
      unfold isAsciiBytes at ha
      by_contra hnone
      apply ha
      intro b hb
      by_contra hlt
      exact hnone ⟨b, hb, by omega⟩
    obtain ⟨b, hbm, hge⟩ := hex
    have hgr : g (asciiChars bs) = false := by
      cases h : g (asciiChars bs)
      · rfl
      · exfalso
        have hmem : Char.ofNat b.toNat ∈ asciiChars bs :=
          List.mem_map.mpr ⟨b, hbm, rfl⟩
        have hlt := hg_ascii (asciiChars bs) h (Char.ofNat b.toNat) hmem
        rw [char_ofNat_toNat_of_lt b.toNat b.toNat_lt] at hlt
        omega
    rw [hgr]
    cases hf : String.fromUTF8? (toByteArray bs) with
    | none => rfl
    | some s =>
      dsimp only
      cases hfs : f s
      · rfl
      · exfalso
        have hbytes := toUTF8_toList_eq_bytes s bs hf
        have hsc := hascii s hfs
        have hisA : isAsciiBytes s.toUTF8.toList := (string_isAscii_iff s).mpr hsc
        rw [hbytes] at hisA
        exact ha hisA

/-! ## Range slicing helpers on `absRange` & `asciiChars` -/

theorem absRange_empty (bs : Slice U8) (i : Nat) : absRange bs i i = [] := by
  simp [absRange]

theorem absRange_cons (bs : Slice U8) (i stop : Nat) (hlt : i < stop) (hsl : stop ≤ bs.length) :
    absRange bs i stop = toUInt8 (bs.val[i]'(by simp only [Slice.length] at hsl; omega)) :: absRange bs (i + 1) stop := by
  apply List.ext_getElem
  · rw [absRange_length bs i stop (by omega) hsl, List.length_cons,
      absRange_length bs (i + 1) stop (by omega) hsl]; omega
  · intro k hk1 hk2
    cases k with
    | zero =>
      simpa using absRange_getElem bs i stop 0 (by omega) hsl
    | succ k' =>
      have hklt : k' + 1 < stop - i := by
        rw [absRange_length bs i stop (by omega) hsl] at hk1; exact hk1
      have h1 := absRange_getElem bs i stop (k' + 1) (by omega) hsl
      have h2 := absRange_getElem bs (i + 1) stop k' (by omega) hsl
      have heq : i + (k' + 1) = (i + 1) + k' := by omega
      simp only [List.getElem_cons_succ]
      rw [h1, h2]; congr 2

theorem absRange_snoc (bs : Slice U8) (start i : Nat) (hle : start ≤ i) (hlt : i < bs.length) :
    absRange bs start (i + 1) = absRange bs start i ++ [toUInt8 (bs.val[i]'hlt)] := by
  apply List.ext_getElem
  · rw [absRange_length bs start (i + 1) (by omega) (by omega), List.length_append,
      absRange_length bs start i hle (by omega)]; simp; omega
  · intro k hk1 hk2
    rw [absRange_length bs start (i + 1) (by omega) (by omega)] at hk1
    have h1 := absRange_getElem bs start (i + 1) k (by omega) (by omega)
    have hlen : (absRange bs start i).length = i - start := absRange_length bs start i hle (by omega)
    by_cases hlt' : k < i - start
    · have h2 := absRange_getElem bs start i k (by omega) (by omega)
      rw [List.getElem_append_left (by omega)]
      exact h1.trans h2.symm
    · have hk_eq : k = i - start := by omega
      rw [List.getElem_append_right (by omega)]
      have hidx : k - (absRange bs start i).length = 0 := by omega
      simp only [hidx, List.getElem_singleton]
      have hsum : start + k = i := by omega
      simpa [hsum] using h1

theorem absRange_append (bs : Slice U8) (a b c : Nat) (h1 : a ≤ b) (h2 : b ≤ c) (h3 : c ≤ bs.length) :
    absRange bs a c = absRange bs a b ++ absRange bs b c := by
  apply List.ext_getElem
  · rw [absRange_length bs a c (by omega) h3, List.length_append,
      absRange_length bs a b h1 (by omega), absRange_length bs b c h2 h3]; omega
  · intro k hk1 hk2
    rw [absRange_length bs a c (by omega) h3] at hk1
    have hget := absRange_getElem bs a c k (by omega) h3
    have hlab := absRange_length bs a b h1 (by omega)
    by_cases hlt : k < b - a
    · rw [List.getElem_append_left (by omega)]
      exact hget.trans (absRange_getElem bs a b k (by omega) (by omega)).symm
    · rw [List.getElem_append_right (by omega)]
      have hget2 := absRange_getElem bs b c (k - (absRange bs a b).length) (by omega) h3
      have hsum : b + (k - (absRange bs a b).length) = a + k := by omega
      rw [hget, hget2]; congr 2; exact hsum.symm

theorem asciiChars_cons (b : UInt8) (bs : List UInt8) :
    asciiChars (b :: bs) = Char.ofNat b.toNat :: asciiChars bs := rfl

theorem asciiChars_append (l₁ l₂ : List UInt8) :
    asciiChars (l₁ ++ l₂) = asciiChars l₁ ++ asciiChars l₂ := by
  simp [asciiChars]

theorem asciiChars_nil : asciiChars [] = [] := rfl

theorem char_ofNat_toUInt8 (x : U8) : Char.ofNat (toUInt8 x).toNat = Char.ofNat x.val := by
  rw [toUInt8_toNat]

private theorem u8_eq_iff_char (x c : U8) :
    x = c ↔ Char.ofNat x.val = Char.ofNat c.val := by
  have hx : x.val < 256 := by have := x.hBounds; simp at this; omega
  have hc : c.val < 256 := by have := c.hBounds; simp at this; omega
  constructor
  · intro h; rw [h]
  · intro h
    have htn := congrArg Char.toNat h
    rw [char_ofNat_toNat_of_lt x.val hx, char_ofNat_toNat_of_lt c.val hc] at htn
    exact UScalar.eq_of_val_eq htn

private theorem ipv4_three_digits_val (x0 x1 x2 : U8)
    (a0 : 48 ≤ x0.val) (b0 : x0.val ≤ 57)
    (a1 : 48 ≤ x1.val) (b1 : x1.val ≤ 57)
    (a2 : 48 ≤ x2.val) (b2 : x2.val ≤ 57) :
    (core.num.U16.wrapping_add
      (core.num.U16.wrapping_add
        (core.num.U16.wrapping_mul (UScalar.cast .U16 (core.num.U8.wrapping_sub x0 48#u8)) 100#u16)
        (core.num.U16.wrapping_mul (UScalar.cast .U16 (core.num.U8.wrapping_sub x1 48#u8)) 10#u16))
      (UScalar.cast .U16 (core.num.U8.wrapping_sub x2 48#u8))).val =
    100 * (x0.val - 48) + 10 * (x1.val - 48) + (x2.val - 48) := by
  have hsub : ∀ x : U8, 48 ≤ x.val → (core.num.U8.wrapping_sub x 48#u8).val = x.val - 48 := by
    intro x hx
    have hxb : x.val < 256 := by have := x.hBounds; simp at this; omega
    change (256 - 48 + x.val) % 256 = x.val - 48; omega
  have hs0 := hsub x0 a0
  have hs1 := hsub x1 a1
  have hs2 := hsub x2 a2
  have hcast : ∀ y : U8, (UScalar.cast .U16 y).val = y.val := by
    intro y
    rw [UScalar.cast_val_eq]
    have hyb : y.val < 2 ^ UScalarTy.U16.numBits := by have := y.hBounds; scalar_tac
    exact Nat.mod_eq_of_lt hyb
  have hc0 : (UScalar.cast .U16 (core.num.U8.wrapping_sub x0 48#u8)).val = x0.val - 48 := by
    rw [hcast, hs0]
  have hc1 : (UScalar.cast .U16 (core.num.U8.wrapping_sub x1 48#u8)).val = x1.val - 48 := by
    rw [hcast, hs1]
  have hc2 : (UScalar.cast .U16 (core.num.U8.wrapping_sub x2 48#u8)).val = x2.val - 48 := by
    rw [hcast, hs2]
  have hm0 : (core.num.U16.wrapping_mul (UScalar.cast .U16 (core.num.U8.wrapping_sub x0 48#u8)) 100#u16).val =
      100 * (x0.val - 48) := by
    change ((UScalar.cast .U16 (core.num.U8.wrapping_sub x0 48#u8)).val * 100) % 65536 = _
    rw [hc0]; omega
  have hm1 : (core.num.U16.wrapping_mul (UScalar.cast .U16 (core.num.U8.wrapping_sub x1 48#u8)) 10#u16).val =
      10 * (x1.val - 48) := by
    change ((UScalar.cast .U16 (core.num.U8.wrapping_sub x1 48#u8)).val * 10) % 65536 = _
    rw [hc1]; omega
  change ((((core.num.U16.wrapping_mul (UScalar.cast .U16 (core.num.U8.wrapping_sub x0 48#u8)) 100#u16).val +
    (core.num.U16.wrapping_mul (UScalar.cast .U16 (core.num.U8.wrapping_sub x1 48#u8)) 10#u16).val) % 65536) +
    (UScalar.cast .U16 (core.num.U8.wrapping_sub x2 48#u8)).val) % 65536 = _
  rw [hm0, hm1, hc2]; omega

/-! ## 1. IPv4 octet & address validation -/

@[step]
theorem is_valid_ipv4_octet_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.host.is_valid_ipv4_octet_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipv4OctetChars (asciiChars (absRange bs start.val stop.val))) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_ipv4_octet_range
  by_cases hge : start.val ≥ stop.val
  · have hge' : start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte, WP.spec_ok]
    by_cases heq : start.val = stop.val
    · rw [heq, absRange_empty, asciiChars_nil]; simp [ipv4OctetChars]
    · simp [show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have hge' : ¬ start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte]
    by_cases hout : stop.val > bs.length
    · have hout' : stop > Slice.len bs := by scalar_tac
      simp [hout', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have hout' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [hout', ↓reduceIte, lift, bind_ok]
      have hss : start.val < stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hmax : stop.val ≤ Usize.max := by scalar_tac
      have hsub : (core.num.Usize.wrapping_sub stop start).val = stop.val - start.val :=
        wrapping_sub_usize_val stop start (by omega)
      have hdec : decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by
        simp [Nat.le_of_lt hss, hsl]
      by_cases hgt3 : stop.val - start.val > 3
      · have hgt3' : core.num.Usize.wrapping_sub stop start > 3#usize := by
          change (core.num.Usize.wrapping_sub stop start).val > 3; omega
        simp only [hgt3', ↓reduceIte, WP.spec_ok, hdec, Bool.true_and]
        have hlen : (asciiChars (absRange bs start.val stop.val)).length ≥ 4 := by
          rw [asciiChars_length, absRange_length bs start.val stop.val (by omega) hsl]; omega
        rcases hl : asciiChars (absRange bs start.val stop.val) with _ | ⟨c0, _ | ⟨c1, _ | ⟨c2, _ | ⟨c3, tl⟩⟩⟩⟩
        · rw [hl] at hlen; simp at hlen
        · rw [hl] at hlen; simp at hlen
        · rw [hl] at hlen; simp at hlen
        · rw [hl] at hlen; simp at hlen
        · rfl
      · have hgt3' : ¬ core.num.Usize.wrapping_sub stop start > 3#usize := by
          change ¬ (core.num.Usize.wrapping_sub stop start).val > 3; omega
        simp only [hgt3', ↓reduceIte]
        have hbl0 : start.val < bs.val.length := by simp only [Slice.length] at hsl; omega
        simp only [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
          core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl0, bind_ok]
        set x0 : U8 := bs.val[start.val]'hbl0 with hx0
        step with is_ascii_digit_spec x0 as ⟨d0, hd0⟩
        rw [← hx0] at hd0; subst hd0
        have hu1 : (1#usize).val = 1 := by scalar_tac
        have hu2 : (2#usize).val = 2 := by scalar_tac
        by_cases hlen1 : stop.val - start.val = 1
        · have hrange : absRange bs start.val stop.val = [toUInt8 x0] := by
            rw [absRange_cons bs start.val stop.val hss hsl, show start.val + 1 = stop.val by omega, absRange_empty]
          have hlen1' : core.num.Usize.wrapping_sub stop start = 1#usize := by
            apply UScalar.eq_of_val_eq; omega
          by_cases hd0t : (Char.ofNat x0.val).isDigit = true
          · simp [hd0t, hlen1', hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars]
          · simp [hd0t, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars]
        · have hlen1' : core.num.Usize.wrapping_sub stop start ≠ 1#usize := by
            intro h; have := congrArg UScalar.val h; omega
          have hbl1 : start.val + 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
          have hi1 : (core.num.Usize.wrapping_add start 1#usize).val = start.val + 1 := by
            simpa [hu1] using wrapping_add_usize_val start 1#usize (by omega)
          set x1 : U8 := bs.val[start.val + 1]'hbl1 with hx1
          by_cases hlen2 : stop.val - start.val = 2
          · have hrange : absRange bs start.val stop.val = [toUInt8 x0, toUInt8 x1] := by
              rw [absRange_cons bs start.val stop.val hss hsl,
                absRange_cons bs (start.val + 1) stop.val (by omega) hsl,
                show start.val + 1 + 1 = stop.val by omega, absRange_empty]
            have hlen2' : core.num.Usize.wrapping_sub stop start = 2#usize := by
              apply UScalar.eq_of_val_eq; omega
            by_cases hd0t : (Char.ofNat x0.val).isDigit = true
            · simp only [hd0t, ↓reduceIte, hlen1']
              by_cases hz : x0 = 48#u8
              · have hc0 : Char.ofNat x0.val = '0' := by rw [hz]; rfl
                simp [hz, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars, hc0]
              · have hc0 : Char.ofNat x0.val ≠ '0' := fun h => hz ((u8_eq_iff_char x0 48#u8).mpr h)
                simp only [hz, ↓reduceIte, lift, bind_ok, core.slice.Slice.get,
                  core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get,
                  Slice.getElem?_Usize_eq, hi1, List.getElem?_eq_getElem hbl1]
                step with is_ascii_digit_spec x1 as ⟨d1, hd1⟩
                rw [← hx1] at hd1; subst hd1
                by_cases hd1t : (Char.ofNat x1.val).isDigit = true
                · simp [hd1t, hlen2', hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8,
                    ipv4OctetChars, hd0t, hc0]
                · simp [hd1t, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8,
                    ipv4OctetChars, hd0t]
            · simp [hd0t, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars]
          · have hlen3 : stop.val - start.val = 3 := by omega
            have hlen2' : core.num.Usize.wrapping_sub stop start ≠ 2#usize := by
              intro h; have := congrArg UScalar.val h; omega
            have hbl2 : start.val + 2 < bs.val.length := by simp only [Slice.length] at hsl; omega
            have hi2 : (core.num.Usize.wrapping_add start 2#usize).val = start.val + 2 := by
              simpa [hu2] using wrapping_add_usize_val start 2#usize (by omega)
            set x2 : U8 := bs.val[start.val + 2]'hbl2 with hx2
            have hrange : absRange bs start.val stop.val = [toUInt8 x0, toUInt8 x1, toUInt8 x2] := by
              rw [absRange_cons bs start.val stop.val hss hsl,
                absRange_cons bs (start.val + 1) stop.val (by omega) hsl,
                absRange_cons bs (start.val + 2) stop.val (by omega) hsl,
                show start.val + 2 + 1 = stop.val by omega, absRange_empty]
            by_cases hd0t : (Char.ofNat x0.val).isDigit = true
            · simp only [hd0t, ↓reduceIte, hlen1']
              by_cases hz : x0 = 48#u8
              · have hc0 : Char.ofNat x0.val = '0' := by rw [hz]; rfl
                simp [hz, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars, hc0]
              · have hc0 : Char.ofNat x0.val ≠ '0' := fun h => hz ((u8_eq_iff_char x0 48#u8).mpr h)
                have hbn0 : (Char.ofNat x0.val != '0') = true := by simp [hc0]
                simp only [hz, ↓reduceIte, lift, bind_ok, core.slice.Slice.get,
                  core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get,
                  Slice.getElem?_Usize_eq, hi1, List.getElem?_eq_getElem hbl1]
                step with is_ascii_digit_spec x1 as ⟨d1, hd1⟩
                rw [← hx1] at hd1; subst hd1
                by_cases hd1t : (Char.ofNat x1.val).isDigit = true
                · simp only [hd1t, ↓reduceIte, hlen2', lift, bind_ok, core.slice.Slice.get,
                    core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get,
                    Slice.getElem?_Usize_eq, hi2, List.getElem?_eq_getElem hbl2]
                  step with is_ascii_digit_spec x2 as ⟨d2, hd2⟩
                  rw [← hx2] at hd2; subst hd2
                  by_cases hd2t : (Char.ofNat x2.val).isDigit = true
                  · simp only [hd2t, ↓reduceIte, lift, bind_ok, WP.spec_ok, hdec, Bool.true_and,
                      hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars,
                      hd0t, hd1t, hbn0, Bool.and_true, Bool.true_and]
                    have hd_bounds : ∀ x : U8, (Char.ofNat x.val).isDigit = true → 48 ≤ x.val ∧ x.val ≤ 57 := by
                      intro x hdx
                      have hxlt : x.val < 256 := by have := x.hBounds; simp at this; omega
                      simp only [Char.isDigit, Bool.and_eq_true, decide_eq_true_eq] at hdx
                      have htn : (Char.ofNat x.val).val.toNat = x.val := char_ofNat_toNat_of_lt x.val hxlt
                      have h1 : 48 ≤ (Char.ofNat x.val).val.toNat := hdx.1
                      have h2 : (Char.ofNat x.val).val.toNat ≤ 57 := hdx.2
                      omega
                    have ⟨a0, b0⟩ := hd_bounds x0 hd0t
                    have ⟨a1, b1⟩ := hd_bounds x1 hd1t
                    have ⟨a2, b2⟩ := hd_bounds x2 hd2t
                    have ht0 : (Char.ofNat x0.val).toNat = x0.val := char_ofNat_toNat_of_lt x0.val (by omega)
                    have ht1 : (Char.ofNat x1.val).toNat = x1.val := char_ofNat_toNat_of_lt x1.val (by omega)
                    have ht2 : (Char.ofNat x2.val).toNat = x2.val := char_ofNat_toNat_of_lt x2.val (by omega)
                    have hsum_val := ipv4_three_digits_val x0 x1 x2 a0 b0 a1 b1 a2 b2
                    rw [ht0, ht1, ht2, Bool.eq_iff_iff]
                    simp only [decide_eq_true_eq]
                    change _ < 256 ↔ _
                    rw [hsum_val]
                  · simp [hd2t, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8,
                      ipv4OctetChars, hd0t, hd1t]
                · simp [hd1t, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8,
                    ipv4OctetChars, hd0t]
            · simp [hd0t, hdec, hrange, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, ipv4OctetChars]

def ipv4Chars (l : List Char) : Bool :=
  let octets := l.splitOn '.'
  octets.length == 4 && octets.all ipv4OctetChars

theorem ipv4Tail_eq_ipv4Chars (s : String) :
    UPProtocol.Basics.UUri.ipv4Tail s = ipv4Chars s.toList := by
  unfold UPProtocol.Basics.UUri.ipv4Tail ipv4Chars
  dsimp only
  rw [splitOn_dot, List.length_map, List.all_map]
  congr 1
  congr 1
  funext x
  change ipv4OctetSpec (String.ofList x) = ipv4OctetChars x
  rw [ipv4OctetSpec_eq_chars, String.toList_ofList]

private theorem is_valid_ipv4_range_loop_unfold (bs : Slice U8) (stop seg_start dots i : Usize) :
    UpCoreStatusHex.uri.host.is_valid_ipv4_range_loop bs stop seg_start dots i =
      (do let r ← UpCoreStatusHex.uri.host.is_valid_ipv4_range_loop.body bs stop seg_start dots i
          match r with
          | ControlFlow.cont (s', d', i') => UpCoreStatusHex.uri.host.is_valid_ipv4_range_loop bs stop s' d' i'
          | ControlFlow.done b => ok b) := by
  rw [UpCoreStatusHex.uri.host.is_valid_ipv4_range_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨⟨s', d'⟩, i'⟩ | b <;> rfl

private theorem splitCharAux_ne_nil (sep : Char) (cur suf : List Char) :
    splitCharAux sep cur suf ≠ [] := by
  induction suf generalizing cur with
  | nil => simp [splitCharAux]
  | cons c cs ih =>
    unfold splitCharAux
    split
    · simp
    · exact ih _

private theorem is_valid_ipv4_range_loop_spec (bs : Slice U8) (start stop : Usize)
    (_hss : start.val ≤ stop.val) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (seg_start dots i : Usize),
      stop.val - i.val = t →
      start.val ≤ seg_start.val → seg_start.val ≤ i.val → i.val ≤ stop.val →
      dots.val ≤ 3 →
      UpCoreStatusHex.uri.host.is_valid_ipv4_range_loop bs stop seg_start dots i ⦃ r =>
        let segs := splitCharAux '.' (asciiChars (absRange bs seg_start.val i.val)).reverse
          (asciiChars (absRange bs i.val stop.val))
        r = ((segs.length == 4 - dots.val) && segs.all ipv4OctetChars) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro seg_start dots i ht hss' hsi his hdots
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hu3 : (3#usize).val = 3 := by scalar_tac
  rw [is_valid_ipv4_range_loop_unfold]
  unfold UpCoreStatusHex.uri.host.is_valid_ipv4_range_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    have hbl : i.val < bs.val.length := by simp only [Slice.length] at hsl; omega
    simp only [hilt', ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl, bind_ok]
    set x : U8 := bs.val[i.val]'hbl with hx
    have hcons := absRange_cons bs i.val stop.val hilt hsl
    have hsnoc := absRange_snoc bs seg_start.val i.val hsi hbl
    by_cases hdot : x = 46#u8
    · have hch : Char.ofNat x.val = '.' := by rw [hdot]; rfl
      have hsegs :
          splitCharAux '.' (asciiChars (absRange bs seg_start.val i.val)).reverse
            (asciiChars (absRange bs i.val stop.val)) =
          asciiChars (absRange bs seg_start.val i.val) ::
            splitCharAux '.' [] (asciiChars (absRange bs (i.val + 1) stop.val)) := by
        rw [hcons, asciiChars_cons, ← hx, char_ofNat_toUInt8, hch]
        simp [splitCharAux]
      simp only [hdot, ↓reduceIte]
      by_cases hd3 : dots.val ≥ 3
      · have hd3' : dots ≥ 3#usize := by scalar_tac
        simp only [hd3', ↓reduceIte, bind_ok, WP.spec_ok]
        rw [hsegs]
        have hne := splitCharAux_ne_nil '.' [] (asciiChars (absRange bs (i.val + 1) stop.val))
        have hlen_ge : 2 ≤ (asciiChars (absRange bs seg_start.val i.val) ::
            splitCharAux '.' [] (asciiChars (absRange bs (i.val + 1) stop.val))).length := by
          cases htl : splitCharAux '.' [] (asciiChars (absRange bs (i.val + 1) stop.val)) with
          | nil => exact absurd htl hne
          | cons _ _ => simp
        have hbeq : ((asciiChars (absRange bs seg_start.val i.val) ::
            splitCharAux '.' [] (asciiChars (absRange bs (i.val + 1) stop.val))).length == 4 - dots.val) = false := by
          apply beq_false_of_ne; omega
        rw [hbeq]; rfl
      · have hd3' : ¬ dots ≥ 3#usize := by scalar_tac
        simp only [hd3', ↓reduceIte]
        step with is_valid_ipv4_octet_range_spec bs seg_start i as ⟨bo, hbo⟩
        have hdec : decide (seg_start.val ≤ i.val ∧ i.val ≤ bs.length) = true := by
          simp [hsi, show i.val ≤ bs.length by omega]
        rw [hdec, Bool.true_and] at hbo
        by_cases hbot : bo = true
        · simp only [hbot, ↓reduceIte, lift, bind_ok]
          set dots1 := core.num.Usize.wrapping_add dots 1#usize
          set i1 := core.num.Usize.wrapping_add i 1#usize
          have hd1 : dots1.val = dots.val + 1 := by
            have hu3max : 3 < Usize.max := by scalar_tac
            simpa [dots1, hu1] using wrapping_add_usize_val dots 1#usize (by omega)
          have hi1 : i1.val = i.val + 1 := by
            simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
          have hrec := ih (stop.val - i1.val) (by omega) i1 dots1 i1 rfl (by omega) le_rfl (by omega) (by omega)
          exact WP.spec_mono hrec fun r hr => by
            dsimp only at hr ⊢
            rw [hr, hsegs, hi1, hd1, absRange_empty, asciiChars_nil, List.reverse_nil]
            have hhead : ipv4OctetChars (asciiChars (absRange bs seg_start.val i.val)) = true := by
              rw [← hbo, hbot]
            simp only [List.length_cons, List.all_cons, hhead, Bool.true_and]
            congr 1
            rw [Bool.eq_iff_iff]; simp only [beq_iff_eq]; omega
        · have hbof : bo = false := by cases bo <;> simp_all
          simp only [hbof, Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok]
          rw [hsegs, List.all_cons, ← hbo, hbof]
          simp
    · have hch : Char.ofNat x.val ≠ '.' := fun h => hdot ((u8_eq_iff_char x 46#u8).mpr h)
      simp only [hdot, ↓reduceIte, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by
        simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hrec := ih (stop.val - i1.val) (by omega) seg_start dots i1 rfl hss' (by omega) (by omega) hdots
      exact WP.spec_mono hrec fun r hr => by
        dsimp only at hr ⊢
        rw [hr, hi1, hcons, hsnoc, asciiChars_cons, asciiChars_append, asciiChars_cons, asciiChars_nil,
          List.reverse_append, List.reverse_singleton, List.singleton_append, ← hx, char_ofNat_toUInt8]
        simp [splitCharAux, hch]
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    simp only [hilt', ↓reduceIte]
    have hsegs :
        splitCharAux '.' (asciiChars (absRange bs seg_start.val i.val)).reverse
          (asciiChars (absRange bs i.val stop.val)) =
        [asciiChars (absRange bs seg_start.val stop.val)] := by
      rw [hieq, absRange_empty, asciiChars_nil]
      simp [splitCharAux]
    by_cases hd3 : dots = 3#usize
    · simp only [hd3, ↓reduceIte]
      step with is_valid_ipv4_octet_range_spec bs seg_start stop as ⟨bo, hbo⟩
      have hdec : decide (seg_start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by
        simp [show seg_start.val ≤ stop.val by omega, hsl]
      rw [hdec, Bool.true_and] at hbo
      rw [hsegs, hbo, hu3]; simp
    · have hdv : dots.val ≠ 3 := fun h => hd3 (UScalar.eq_of_val_eq (by omega))
      simp only [hd3, ↓reduceIte, bind_ok, WP.spec_ok]
      rw [hsegs]
      have hbeq : (([asciiChars (absRange bs seg_start.val stop.val)]).length == 4 - dots.val) = false := by
        apply beq_false_of_ne; simp; omega
      rw [hbeq]; rfl

@[step]
theorem is_valid_ipv4_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.host.is_valid_ipv4_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipv4Chars (asciiChars (absRange bs start.val stop.val))) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_ipv4_range
  by_cases h1 : start.val > stop.val
  · have h1' : start > stop := by scalar_tac
    simp [h1', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have h1' : ¬ start > stop := by scalar_tac
    simp only [h1', ↓reduceIte]
    by_cases h2 : stop.val > bs.length
    · have h2' : stop > Slice.len bs := by scalar_tac
      simp [h2', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have h2' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte]
      have hss : start.val ≤ stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hloop := is_valid_ipv4_range_loop_spec bs start stop hss hsl (stop.val - start.val) start 0#usize start rfl le_rfl le_rfl hss (by scalar_tac)
      exact WP.spec_mono hloop fun r hr => by
        dsimp only at hr
        rw [hr, absRange_empty, asciiChars_nil, List.reverse_nil, splitCharAux_eq_splitOn]
        simp [hss, hsl, ipv4Chars]

/-! ## 2. `h16` validation -/

def h16Chars (l : List Char) : Bool :=
  !l.isEmpty && decide (l.length ≤ 4) && l.all Char.isHexDigit

theorem h16_eq_h16Chars (s : String) :
    UPProtocol.Basics.UUri.h16 s = h16Chars s.toList := by
  unfold UPProtocol.Basics.UUri.h16 h16Chars
  have hemp : s.isEmpty = s.toList.isEmpty := by
    cases hl : s.toList with
    | nil =>
      have : s = "" := by apply String.toList_injective; simpa using hl
      subst this; rfl
    | cons c cs =>
      have hlen := utf8Len_eq_utf8ByteSize s
      rw [hl] at hlen; have := char_utf8Size_pos c
      simp only [utf8Len_cons] at hlen
      simp only [String.isEmpty, List.isEmpty_cons, beq_eq_false_iff_ne]
      omega
  have hlen : s.length = s.toList.length := rfl
  simp [hemp, hlen]

private theorem all_hex_digits_loop_unfold (bs : Slice U8) (stop i : Usize) (ok1 : Bool) :
    UpCoreStatusHex.uri.host.all_hex_digits_loop bs stop i ok1 =
      (do let r ← UpCoreStatusHex.uri.host.all_hex_digits_loop.body bs stop i ok1
          match r with
          | ControlFlow.cont (i', ok') => UpCoreStatusHex.uri.host.all_hex_digits_loop bs stop i' ok'
          | ControlFlow.done b => ok b) := by
  rw [UpCoreStatusHex.uri.host.all_hex_digits_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨i', ok'⟩ | b <;> rfl

private theorem all_hex_digits_loop_spec (bs : Slice U8) (stop : Usize) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (i : Usize) (ok1 : Bool),
      stop.val - i.val = t → i.val ≤ stop.val →
      UpCoreStatusHex.uri.host.all_hex_digits_loop bs stop i ok1 ⦃ r =>
        r = (ok1 && (asciiChars (absRange bs i.val stop.val)).all Char.isHexDigit) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ok1 ht his
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [all_hex_digits_loop_unfold]
  unfold UpCoreStatusHex.uri.host.all_hex_digits_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    simp only [hilt', ↓reduceIte]
    cases ok1
    · simp [bind_ok]
    · simp only [↓reduceIte]
      step with byte_or_spec bs i 0#u8 as ⟨b, hb⟩
      have hbl : i.val < bs.length := by omega
      simp only [hbl, ↓reduceDIte] at hb
      step with is_hex_digit_spec b as ⟨bh, hbh⟩
      subst hb hbh
      simp only [Bool.true_and, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hcons := absRange_cons bs i.val stop.val hilt hsl
      cases hh : (Char.ofNat (bs.val[i.val]'hbl).val).isHexDigit
      · simp only [hh, Bool.false_eq_true, ↓reduceIte, bind_ok]
        have hrec := ih (stop.val - i1.val) (by omega) i1 false rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          rw [hr, hcons, asciiChars_cons, char_ofNat_toUInt8, List.all_cons, hh]; simp
      · simp only [hh, ↓reduceIte, bind_ok]
        have hrec := ih (stop.val - i1.val) (by omega) i1 true rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          rw [hr, hi1, hcons, asciiChars_cons, char_ofNat_toUInt8, List.all_cons, hh]
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    simp [hilt', bind_ok, hieq, absRange_empty, asciiChars_nil]

@[step]
theorem is_valid_h16_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.host.is_valid_h16_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           h16Chars (asciiChars (absRange bs start.val stop.val))) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_h16_range
  by_cases hge : start.val ≥ stop.val
  · have hge' : start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte, WP.spec_ok]
    by_cases heq : start.val = stop.val
    · rw [heq, absRange_empty]; simp [h16Chars, asciiChars_nil]
    · simp [show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have hge' : ¬ start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte]
    by_cases hout : stop.val > bs.length
    · have hout' : stop > Slice.len bs := by scalar_tac
      simp [hout', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have hout' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [hout', ↓reduceIte, lift, bind_ok]
      have hss : start.val < stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hsub : (core.num.Usize.wrapping_sub stop start).val = stop.val - start.val :=
        wrapping_sub_usize_val stop start (by omega)
      have hlen : (asciiChars (absRange bs start.val stop.val)).length = stop.val - start.val := by
        rw [asciiChars_length, absRange_length bs start.val stop.val (by omega) hsl]
      have hne : (asciiChars (absRange bs start.val stop.val)).isEmpty = false := by
        cases h : asciiChars (absRange bs start.val stop.val)
        · rw [h] at hlen; simp at hlen; omega
        · rfl
      by_cases hgt4 : stop.val - start.val > 4
      · have hgt4' : core.num.Usize.wrapping_sub stop start > 4#usize := by
          change (core.num.Usize.wrapping_sub stop start).val > 4; omega
        simp [hgt4', h16Chars, hlen, show ¬ (stop.val - start.val ≤ 4) by omega]
      · have hgt4' : ¬ core.num.Usize.wrapping_sub stop start > 4#usize := by
          change ¬ (core.num.Usize.wrapping_sub stop start).val > 4; omega
        simp only [hgt4', ↓reduceIte]
        unfold UpCoreStatusHex.uri.host.all_hex_digits
        have hloop := all_hex_digits_loop_spec bs stop hsl (stop.val - start.val) start true rfl (by omega)
        exact WP.spec_mono hloop fun r hr => by
          rw [hr]
          simp [h16Chars, hlen, hne, show start.val ≤ stop.val by omega, hsl, show stop.val - start.val ≤ 4 by omega]

/-! ## 3. IPv6 group counting & IPv6 validation -/

def groupsChars (allowV4 : Bool) (l : List Char) : Option Nat :=
  if l.isEmpty then some 0
  else
    let parts := l.splitOn ':'
    if parts.dropLast.all h16Chars then
      match parts.getLast? with
      | none => none
      | some last =>
        if h16Chars last then some parts.length
        else if allowV4 && ipv4Chars last then some (parts.length + 1)
        else none
    else none

theorem groups_eq_groupsChars (allowV4 : Bool) (s : String) :
    UPProtocol.Basics.UUri.groups s allowV4 = groupsChars allowV4 s.toList := by
  unfold UPProtocol.Basics.UUri.groups groupsChars
  have hemp : s.isEmpty = s.toList.isEmpty := by
    cases hl : s.toList with
    | nil =>
      have : s = "" := by apply String.toList_injective; simpa using hl
      subst this; rfl
    | cons c cs =>
      have hlen := utf8Len_eq_utf8ByteSize s
      rw [hl] at hlen; have := char_utf8Size_pos c
      simp only [utf8Len_cons] at hlen
      simp only [String.isEmpty, List.isEmpty_cons, beq_eq_false_iff_ne]
      omega
  rw [hemp]
  by_cases he : s.toList.isEmpty = true
  · simp [he]
  · simp only [he, Bool.false_eq_true, ↓reduceIte, splitOn_colon]
    set parts := s.toList.splitOn ':'
    have hdrop : (parts.map String.ofList).dropLast.all UPProtocol.Basics.UUri.h16 =
        parts.dropLast.all h16Chars := by
      rw [← List.map_dropLast, List.all_map]
      congr 1
      funext x
      change UPProtocol.Basics.UUri.h16 (String.ofList x) = h16Chars x
      rw [h16_eq_h16Chars, String.toList_ofList]
    cases hlast : parts.getLast? with
    | none =>
      have hml : (parts.map String.ofList).getLast? = none := by rw [List.getLast?_map, hlast]; rfl
      simp [hml]
    | some last =>
      have hml : (parts.map String.ofList).getLast? = some (String.ofList last) := by
        rw [List.getLast?_map, hlast]; rfl
      simp only [hml, Option.bind_some, hdrop]
      cases hdl : parts.dropLast.all h16Chars
      · rfl
      · simp only [↓reduceIte, guard, pure, Option.pure_def, Bind.bind, Option.bind_some]
        rw [h16_eq_h16Chars, ipv4Tail_eq_ipv4Chars, String.toList_ofList, List.length_map]
        by_cases hh : h16Chars last = true
        · simp [hh]
        · simp only [hh, Bool.false_eq_true, ↓reduceIte]
          cases hv : (allowV4 && ipv4Chars last)
          · rfl
          · simp

private theorem ipv4Chars_length_ge_7 (l : List Char) (h : ipv4Chars l = true) : 7 ≤ l.length := by
  have h1 : ∀ (suf cur : List Char) (k : Nat),
      (splitCharAux '.' cur suf).length = k → (splitCharAux '.' cur suf).all ipv4OctetChars = true →
      2 * k - 1 ≤ cur.length + suf.length := by
    intro suf
    induction suf with
    | nil =>
      intro cur k hlen hall
      simp only [splitCharAux, List.length_singleton, List.all_cons, List.all_nil, Bool.and_true] at hlen hall
      have hne : cur.reverse ≠ [] := by intro h0; rw [h0] at hall; simp [ipv4OctetChars] at hall
      have hpos : 1 ≤ cur.length := by
        cases cur with
        | nil => exact absurd rfl hne
        | cons _ _ => simp
      simp only [List.length_nil, Nat.add_zero]; omega
    | cons c cs ih =>
      intro cur k hlen hall
      simp only [splitCharAux] at hlen hall
      by_cases hc : c = '.'
      · simp only [hc, ↓reduceIte, List.length_cons, List.all_cons, Bool.and_eq_true] at hlen hall
        have hne : cur.reverse ≠ [] := by intro h0; rw [h0] at hall; simp [ipv4OctetChars] at hall
        have hpos : 1 ≤ cur.length := by
          cases cur with
          | nil => exact absurd rfl hne
          | cons _ _ => simp
        have hrec := ih [] (k - 1) (by omega) hall.2
        have hne2 := splitCharAux_ne_nil '.' [] cs
        have hk2 : 1 ≤ (splitCharAux '.' [] cs).length := by
          cases h2 : splitCharAux '.' [] cs with
          | nil => exact absurd h2 hne2
          | cons _ _ => simp
        simp only [List.length_nil, Nat.zero_add, List.length_cons] at hrec ⊢
        omega
      · simp only [hc, ↓reduceIte] at hlen hall
        have hrec := ih (c :: cur) k hlen hall
        simp only [List.length_cons] at hrec ⊢; omega
  unfold ipv4Chars at h
  simp only [Bool.and_eq_true, beq_iff_eq] at h
  rw [← splitCharAux_eq_splitOn] at h
  have := h1 l [] 4 h.1 h.2
  simpa using this

private theorem count_ipv6_groups_range_loop_unfold
    (bs : Slice U8) (stop : Usize) (allow_v4 : Bool) (seg_start count i : Usize) :
    UpCoreStatusHex.uri.host.count_ipv6_groups_range_loop bs stop allow_v4 seg_start count i =
      (do let r ← UpCoreStatusHex.uri.host.count_ipv6_groups_range_loop.body bs stop allow_v4 seg_start count i
          match r with
          | ControlFlow.cont (s', c', i') =>
            UpCoreStatusHex.uri.host.count_ipv6_groups_range_loop bs stop allow_v4 s' c' i'
          | ControlFlow.done o => ok o) := by
  rw [UpCoreStatusHex.uri.host.count_ipv6_groups_range_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨⟨s', c'⟩, i'⟩ | o <;> rfl

private theorem count_ipv6_groups_range_loop_spec (bs : Slice U8) (start stop : Usize) (allow_v4 : Bool)
    (_hss : start.val < stop.val) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (seg_start count i : Usize),
      stop.val - i.val = t →
      start.val ≤ seg_start.val → seg_start.val ≤ i.val → i.val ≤ stop.val →
      2 * count.val ≤ seg_start.val - start.val →
      UpCoreStatusHex.uri.host.count_ipv6_groups_range_loop bs stop allow_v4 seg_start count i ⦃ r =>
        let segs := splitCharAux ':' (asciiChars (absRange bs seg_start.val i.val)).reverse
          (asciiChars (absRange bs i.val stop.val))
        r.map UScalar.val =
          if segs.dropLast.all h16Chars then
            match segs.getLast? with
            | none => none
            | some last =>
              if h16Chars last then some (count.val + segs.length)
              else if allow_v4 && ipv4Chars last then some (count.val + segs.length + 1)
              else none
          else none ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro seg_start count i ht hss' hsi his hcnt
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hu2 : (2#usize).val = 2 := by scalar_tac
  rw [count_ipv6_groups_range_loop_unfold]
  unfold UpCoreStatusHex.uri.host.count_ipv6_groups_range_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    have hbl : i.val < bs.val.length := by simp only [Slice.length] at hsl; omega
    simp only [hilt', ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl, bind_ok]
    set x : U8 := bs.val[i.val]'hbl with hx
    have hcons := absRange_cons bs i.val stop.val hilt hsl
    have hsnoc := absRange_snoc bs seg_start.val i.val hsi hbl
    by_cases hcol : x = 58#u8
    · have hch : Char.ofNat x.val = ':' := by rw [hcol]; rfl
      set tailSegs := splitCharAux ':' [] (asciiChars (absRange bs (i.val + 1) stop.val)) with hts_def
      have htail_ne : tailSegs ≠ [] := splitCharAux_ne_nil ':' [] _
      have hsegs :
          splitCharAux ':' (asciiChars (absRange bs seg_start.val i.val)).reverse
            (asciiChars (absRange bs i.val stop.val)) =
          asciiChars (absRange bs seg_start.val i.val) :: tailSegs := by
        rw [hcons, asciiChars_cons, ← hx, char_ofNat_toUInt8, hch]
        simp [splitCharAux, hts_def]
      have hdrop : (asciiChars (absRange bs seg_start.val i.val) :: tailSegs).dropLast =
          asciiChars (absRange bs seg_start.val i.val) :: tailSegs.dropLast := by
        cases htl : tailSegs with
        | nil => exact absurd htl htail_ne
        | cons _ _ => rfl
      have hlast : (asciiChars (absRange bs seg_start.val i.val) :: tailSegs).getLast? = tailSegs.getLast? := by
        cases htl : tailSegs with
        | nil => exact absurd htl htail_ne
        | cons _ _ => simp
      simp only [hcol, ↓reduceIte]
      step with is_valid_h16_range_spec bs seg_start i as ⟨bh, hbh⟩
      have hdec : decide (seg_start.val ≤ i.val ∧ i.val ≤ bs.length) = true := by
        simp [hsi, show i.val ≤ bs.length by omega]
      rw [hdec, Bool.true_and] at hbh
      by_cases hbht : bh = true
      · have hh16 : h16Chars (asciiChars (absRange bs seg_start.val i.val)) = true := by rw [← hbh, hbht]
        have hpos : seg_start.val < i.val := by
          by_contra hle
          have heq : seg_start.val = i.val := by omega
          rw [heq, absRange_empty, asciiChars_nil] at hh16; simp [h16Chars] at hh16
        simp only [hbht, ↓reduceIte, lift, bind_ok]
        set count1 := core.num.Usize.wrapping_add count 1#usize
        set i1 := core.num.Usize.wrapping_add i 1#usize
        have hc1 : count1.val = count.val + 1 := by
          simpa [count1, hu1] using wrapping_add_usize_val count 1#usize (by omega)
        have hi1 : i1.val = i.val + 1 := by
          simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
        have hrec := ih (stop.val - i1.val) (by omega) i1 count1 i1 rfl (by omega) le_rfl (by omega) (by omega)
        exact WP.spec_mono hrec fun r hr => by
          dsimp only at hr ⊢
          rw [hr, hsegs, hdrop, hlast, List.all_cons, hh16, Bool.true_and, hi1, hc1,
            absRange_empty, asciiChars_nil, List.reverse_nil, ← hts_def]
          by_cases hdt : tailSegs.dropLast.all h16Chars = true
          · simp only [hdt, ↓reduceIte]
            cases tailSegs.getLast? with
            | none => rfl
            | some last =>
              simp only [List.length_cons]
              by_cases hhl : h16Chars last = true
              · simp [hhl]; omega
              · simp only [hhl, Bool.false_eq_true, ↓reduceIte]
                by_cases hv : (allow_v4 && ipv4Chars last) = true
                · simp [hv]; omega
                · simp [hv]
          · simp [hdt]
      · have hbhf : bh = false := by cases bh <;> simp_all
        have hh16 : h16Chars (asciiChars (absRange bs seg_start.val i.val)) = false := by rw [← hbh, hbhf]
        simp only [hbhf, Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok]
        rw [hsegs, hdrop, List.all_cons, hh16]; simp
    · have hch : Char.ofNat x.val ≠ ':' := fun h => hcol ((u8_eq_iff_char x 58#u8).mpr h)
      simp only [hcol, ↓reduceIte, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hrec := ih (stop.val - i1.val) (by omega) seg_start count i1 rfl hss' (by omega) (by omega) hcnt
      exact WP.spec_mono hrec fun r hr => by
        dsimp only at hr ⊢
        rw [hr, hi1, hcons, hsnoc, asciiChars_cons, asciiChars_append, asciiChars_cons, asciiChars_nil,
          List.reverse_append, List.reverse_singleton, List.singleton_append, ← hx, char_ofNat_toUInt8]
        simp [splitCharAux, hch]
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    simp only [hilt', ↓reduceIte]
    have hsegs :
        splitCharAux ':' (asciiChars (absRange bs seg_start.val i.val)).reverse
          (asciiChars (absRange bs i.val stop.val)) =
        [asciiChars (absRange bs seg_start.val stop.val)] := by
      rw [hieq, absRange_empty, asciiChars_nil]; simp [splitCharAux]
    step with is_valid_h16_range_spec bs seg_start stop as ⟨bh, hbh⟩
    have hdec : decide (seg_start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by
      simp [show seg_start.val ≤ stop.val by omega, hsl]
    rw [hdec, Bool.true_and] at hbh
    by_cases hbht : bh = true
    · have hh16 : h16Chars (asciiChars (absRange bs seg_start.val stop.val)) = true := by rw [← hbh, hbht]
      have hpos : seg_start.val < stop.val := by
        by_contra hle
        have heq : seg_start.val = stop.val := by omega
        rw [heq, absRange_empty, asciiChars_nil] at hh16; simp [h16Chars] at hh16
      have hc1 : (core.num.Usize.wrapping_add count 1#usize).val = count.val + 1 := by
        simpa [hu1] using wrapping_add_usize_val count 1#usize (by omega)
      simp only [hbht, ↓reduceIte, lift, bind_ok, WP.spec_ok]
      rw [hsegs]; simp [hh16, hc1]
    · have hbhf : bh = false := by cases bh <;> simp_all
      have hh16 : h16Chars (asciiChars (absRange bs seg_start.val stop.val)) = false := by rw [← hbh, hbhf]
      simp only [hbhf, Bool.false_eq_true, ↓reduceIte]
      cases allow_v4
      · simp only [Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok]
        rw [hsegs]; simp [hh16]
      · simp only [↓reduceIte]
        step with is_valid_ipv4_range_spec bs seg_start stop as ⟨bv, hbv⟩
        rw [hdec, Bool.true_and] at hbv
        by_cases hbvt : bv = true
        · have hv4 : ipv4Chars (asciiChars (absRange bs seg_start.val stop.val)) = true := by rw [← hbv, hbvt]
          have hge7 : 7 ≤ stop.val - seg_start.val := by
            have := ipv4Chars_length_ge_7 _ hv4
            rwa [asciiChars_length, absRange_length bs seg_start.val stop.val (by omega) hsl] at this
          have hc2 : (core.num.Usize.wrapping_add count 2#usize).val = count.val + 2 := by
            simpa [hu2] using wrapping_add_usize_val count 2#usize (by omega)
          simp only [hbvt, ↓reduceIte, lift, bind_ok, WP.spec_ok]
          rw [hsegs]; simp [hh16, hv4, hc2]
        · have hbvf : bv = false := by cases bv <;> simp_all
          have hv4 : ipv4Chars (asciiChars (absRange bs seg_start.val stop.val)) = false := by rw [← hbv, hbvf]
          simp only [hbvf, Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok]
          rw [hsegs]; simp [hh16, hv4]

@[step]
theorem count_ipv6_groups_range_spec (bs : Slice U8) (start stop : Usize) (allow_v4 : Bool) :
    UpCoreStatusHex.uri.host.count_ipv6_groups_range bs start stop allow_v4 ⦃ r =>
      r.map UScalar.val =
        if start.val ≤ stop.val ∧ stop.val ≤ bs.length then
          groupsChars allow_v4 (asciiChars (absRange bs start.val stop.val))
        else none ⦄ := by
  unfold UpCoreStatusHex.uri.host.count_ipv6_groups_range
  by_cases h1 : start.val > stop.val
  · have h1' : start > stop := by scalar_tac
    simp [h1', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have h1' : ¬ start > stop := by scalar_tac
    simp only [h1', ↓reduceIte]
    by_cases h2 : stop.val > bs.length
    · have h2' : stop > Slice.len bs := by scalar_tac
      simp [h2', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have h2' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte]
      have hss : start.val ≤ stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      by_cases heq : start = stop
      · subst heq
        simp [absRange_empty, asciiChars_nil, groupsChars, hsl]
      · have hlt : start.val < stop.val := by
          have : start.val ≠ stop.val := fun h => heq (UScalar.eq_of_val_eq h)
          omega
        simp only [heq, ↓reduceIte]
        have hloop := count_ipv6_groups_range_loop_spec bs start stop allow_v4 hlt hsl
          (stop.val - start.val) start 0#usize start rfl le_rfl le_rfl hss (by scalar_tac)
        exact WP.spec_mono hloop fun r hr => by
          dsimp only at hr
          rw [hr, absRange_empty, asciiChars_nil, List.reverse_nil, splitCharAux_eq_splitOn]
          have hne : (asciiChars (absRange bs start.val stop.val)).isEmpty = false := by
            have hlen : (asciiChars (absRange bs start.val stop.val)).length = stop.val - start.val := by
              rw [asciiChars_length, absRange_length bs start.val stop.val hss hsl]
            cases h : asciiChars (absRange bs start.val stop.val)
            · rw [h] at hlen; simp at hlen; omega
            · rfl
          simp [hss, hsl, groupsChars, hne]

/-! ### `find_double_colon` & `is_valid_ipv6` -/

def ipv6Chars (l : List Char) : Bool :=
  match splitDoubleColon l with
  | [full] => groupsChars true full == some 8
  | [left, right] => (groupsChars false left).any fun l => (groupsChars true right).any (l + · < 8)
  | _ => false

theorem ipv6_eq_ipv6Chars (s : String) :
    UPProtocol.Basics.UUri.ipv6 s = ipv6Chars s.toList := by
  unfold UPProtocol.Basics.UUri.ipv6 ipv6Chars
  rw [splitOn_double_colon]
  cases splitDoubleColon s.toList with
  | nil => rfl
  | cons a tl =>
    cases tl with
    | nil =>
      simp only [List.map_cons, List.map_nil, groups_eq_groupsChars, String.toList_ofList]
    | cons b tl2 =>
      cases tl2 with
      | nil =>
        simp only [List.map_cons, List.map_nil, groups_eq_groupsChars, String.toList_ofList]
      | cons _ _ => rfl

private theorem find_double_colon_loop_unfold (bs : Slice U8) (limit i : Usize) :
    UpCoreStatusHex.uri.host.find_double_colon_loop bs limit i =
      (do let r ← UpCoreStatusHex.uri.host.find_double_colon_loop.body bs limit i
          match r with
          | ControlFlow.cont i' => UpCoreStatusHex.uri.host.find_double_colon_loop bs limit i'
          | ControlFlow.done o => ok o) := by
  rw [UpCoreStatusHex.uri.host.find_double_colon_loop, loop.eq_1]
  congr 1; funext r; rcases r with i' | o <;> rfl

private theorem find_double_colon_loop_spec (bs : Slice U8) (start stop limit : Usize)
    (hlim : limit.val + 1 = stop.val) (hss : start.val ≤ limit.val) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (i : Usize),
      limit.val - i.val = t → start.val ≤ i.val → i.val ≤ limit.val →
      UpCoreStatusHex.uri.host.find_double_colon_loop bs limit i ⦃ r =>
        match r with
        | none =>
          splitDoubleColonAux (asciiChars (absRange bs start.val i.val)).reverse
            (asciiChars (absRange bs i.val stop.val)) =
            [asciiChars (absRange bs start.val stop.val)]
        | some pos =>
          start.val ≤ pos.val ∧ pos.val + 2 ≤ stop.val ∧
          splitDoubleColonAux (asciiChars (absRange bs start.val i.val)).reverse
            (asciiChars (absRange bs i.val stop.val)) =
            asciiChars (absRange bs start.val pos.val) ::
              splitDoubleColon (asciiChars (absRange bs (pos.val + 2) stop.val)) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ht hsi hil
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [find_double_colon_loop_unfold]
  unfold UpCoreStatusHex.uri.host.find_double_colon_loop.body
  by_cases hilt : i.val < limit.val
  · have hilt' : i < limit := by scalar_tac
    have hbl0 : i.val < bs.val.length := by simp only [Slice.length] at hsl; omega
    have hbl1 : i.val + 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
    have hi1 : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      simpa [hu1] using wrapping_add_usize_val i 1#usize (by omega)
    simp only [hilt', ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get, Slice.getElem?_Usize_eq, hi1,
      List.getElem?_eq_getElem hbl0, List.getElem?_eq_getElem hbl1, lift, bind_ok]
    set x0 : U8 := bs.val[i.val]'hbl0 with hx0
    set x1 : U8 := bs.val[i.val + 1]'hbl1 with hx1
    have hcons2 : absRange bs i.val stop.val =
        toUInt8 x0 :: toUInt8 x1 :: absRange bs (i.val + 2) stop.val := by
      rw [absRange_cons bs i.val stop.val (by omega) hsl,
        absRange_cons bs (i.val + 1) stop.val (by omega) hsl]
    by_cases hc0 : x0 = 58#u8
    · have hch0 : Char.ofNat x0.val = ':' := by rw [hc0]; rfl
      simp only [hc0, ↓reduceIte]
      by_cases hc1 : x1 = 58#u8
      · have hch1 : Char.ofNat x1.val = ':' := by rw [hc1]; rfl
        simp only [hc1, ↓reduceIte, bind_ok, WP.spec_ok]
        refine ⟨hsi, by omega, ?_⟩
        rw [hcons2, asciiChars_cons, asciiChars_cons, char_ofNat_toUInt8, char_ofNat_toUInt8, hch0, hch1]
        simp [splitDoubleColonAux, splitDoubleColon]
      · have hch1 : Char.ofNat x1.val ≠ ':' := fun h => hc1 ((u8_eq_iff_char x1 58#u8).mpr h)
        simp only [hc1, ↓reduceIte, lift, bind_ok]
        set i1 := core.num.Usize.wrapping_add i 1#usize
        have hi1' : i1.val = i.val + 1 := hi1
        have hrec := ih (limit.val - i1.val) (by omega) i1 rfl (by omega) (by omega)
        have hsnoc := absRange_snoc bs start.val i.val hsi hbl0
        exact WP.spec_mono hrec fun r hr => by
          have hstep :
              splitDoubleColonAux (asciiChars (absRange bs start.val i.val)).reverse
                (asciiChars (absRange bs i.val stop.val)) =
              splitDoubleColonAux (asciiChars (absRange bs start.val i1.val)).reverse
                (asciiChars (absRange bs i1.val stop.val)) := by
            rw [hcons2, asciiChars_cons, asciiChars_cons, char_ofNat_toUInt8, char_ofNat_toUInt8,
              splitDoubleColonAux]
            simp only [hch1, and_false, ↓reduceIte, hi1', hsnoc, asciiChars_append, asciiChars_cons,
              asciiChars_nil, List.reverse_append, List.reverse_singleton, List.singleton_append,
              ← hx0, char_ofNat_toUInt8, absRange_cons bs (i.val + 1) stop.val (by omega) hsl, ← hx1]
          cases r with
          | none => rw [hstep]; exact hr
          | some pos => obtain ⟨a, b, c⟩ := hr; exact ⟨a, b, hstep.trans c⟩
    · have hch0 : Char.ofNat x0.val ≠ ':' := fun h => hc0 ((u8_eq_iff_char x0 58#u8).mpr h)
      simp only [hc0, ↓reduceIte, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1' : i1.val = i.val + 1 := hi1
      have hrec := ih (limit.val - i1.val) (by omega) i1 rfl (by omega) (by omega)
      have hsnoc := absRange_snoc bs start.val i.val hsi hbl0
      exact WP.spec_mono hrec fun r hr => by
        have hstep :
            splitDoubleColonAux (asciiChars (absRange bs start.val i.val)).reverse
              (asciiChars (absRange bs i.val stop.val)) =
            splitDoubleColonAux (asciiChars (absRange bs start.val i1.val)).reverse
              (asciiChars (absRange bs i1.val stop.val)) := by
          rw [hcons2, asciiChars_cons, asciiChars_cons, char_ofNat_toUInt8, char_ofNat_toUInt8,
            splitDoubleColonAux]
          simp only [hch0, false_and, ↓reduceIte, hi1', hsnoc, asciiChars_append, asciiChars_cons,
            asciiChars_nil, List.reverse_append, List.reverse_singleton, List.singleton_append,
            ← hx0, char_ofNat_toUInt8, absRange_cons bs (i.val + 1) stop.val (by omega) hsl, ← hx1]
        cases r with
        | none => rw [hstep]; exact hr
        | some pos => obtain ⟨a, b, c⟩ := hr; exact ⟨a, b, hstep.trans c⟩
  · have hilt' : ¬ i < limit := by scalar_tac
    have hieq : i.val = limit.val := by omega
    simp only [hilt', ↓reduceIte, bind_ok, WP.spec_ok]
    have hbl : limit.val < bs.val.length := by simp only [Slice.length] at hsl; omega
    have hlast : absRange bs i.val stop.val = [toUInt8 (bs.val[limit.val]'hbl)] := by
      rw [hieq, absRange_cons bs limit.val stop.val (by omega) hsl, hlim, absRange_empty]
    have hsnoc : absRange bs start.val stop.val =
        absRange bs start.val limit.val ++ [toUInt8 (bs.val[limit.val]'hbl)] := by
      rw [← hlim]; exact absRange_snoc bs start.val limit.val hss hbl
    rw [hlast, hsnoc, hieq, asciiChars_append, asciiChars_cons, asciiChars_nil]
    simp [splitDoubleColonAux]

@[step]
theorem find_double_colon_spec (bs : Slice U8) (start stop : Usize)
    (hss : start.val ≤ stop.val) (hsl : stop.val ≤ bs.length) :
    UpCoreStatusHex.uri.host.find_double_colon bs start stop ⦃ r =>
      match r with
      | none => splitDoubleColon (asciiChars (absRange bs start.val stop.val)) =
          [asciiChars (absRange bs start.val stop.val)]
      | some pos =>
        start.val ≤ pos.val ∧ pos.val + 2 ≤ stop.val ∧
        splitDoubleColon (asciiChars (absRange bs start.val stop.val)) =
          asciiChars (absRange bs start.val pos.val) ::
            splitDoubleColon (asciiChars (absRange bs (pos.val + 2) stop.val)) ⦄ := by
  unfold UpCoreStatusHex.uri.host.find_double_colon
  have h1 : ¬ start > stop := by scalar_tac
  have h2 : ¬ stop > Slice.len bs := by scalar_tac
  simp only [h1, h2, ↓reduceIte, lift, bind_ok]
  have hsub : (core.num.Usize.wrapping_sub stop start).val = stop.val - start.val :=
    wrapping_sub_usize_val stop start hss
  by_cases hlt2 : stop.val - start.val < 2
  · have hlt2' : core.num.Usize.wrapping_sub stop start < 2#usize := by
      change (core.num.Usize.wrapping_sub stop start).val < 2; omega
    simp only [hlt2', ↓reduceIte, WP.spec_ok]
    have hlen : (asciiChars (absRange bs start.val stop.val)).length < 2 := by
      rw [asciiChars_length, absRange_length bs start.val stop.val hss hsl]; omega
    rcases hl : asciiChars (absRange bs start.val stop.val) with _ | ⟨c0, _ | _⟩
    · rfl
    · rfl
    · rw [hl] at hlen; simp at hlen
  · have hlt2' : ¬ core.num.Usize.wrapping_sub stop start < 2#usize := by
      change ¬ (core.num.Usize.wrapping_sub stop start).val < 2; omega
    simp only [hlt2', ↓reduceIte, lift, bind_ok]
    have hu1 : (1#usize).val = 1 := by scalar_tac
    set lim := core.num.Usize.wrapping_sub stop 1#usize
    have hlim_val : lim.val = stop.val - 1 := by
      simpa [lim, hu1] using wrapping_sub_usize_val stop 1#usize (by omega)
    have hlim : lim.val + 1 = stop.val := by omega
    have hloop := find_double_colon_loop_spec bs start stop lim hlim (by omega) hsl
      (lim.val - start.val) start rfl le_rfl (by omega)
    exact WP.spec_mono hloop fun r hr => by
      simpa [absRange_empty, asciiChars_nil, splitDoubleColon] using hr

private theorem splitDoubleColonAux_ne_nil (cur suf : List Char) :
    splitDoubleColonAux cur suf ≠ [] := by
  induction suf generalizing cur with
  | nil => simp [splitDoubleColonAux]
  | cons c cs ih =>
    cases cs with
    | nil => simp [splitDoubleColonAux]
    | cons c2 cs' =>
      unfold splitDoubleColonAux
      split
      · simp
      · exact ih _

@[step]
theorem is_valid_ipv6_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.host.is_valid_ipv6_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipv6Chars (asciiChars (absRange bs start.val stop.val))) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_ipv6_range
  by_cases h1 : start.val > stop.val
  · have h1' : start > stop := by scalar_tac
    simp [h1', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have h1' : ¬ start > stop := by scalar_tac
    simp only [h1', ↓reduceIte]
    by_cases h2 : stop.val > bs.length
    · have h2' : stop > Slice.len bs := by scalar_tac
      simp [h2', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have h2' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte]
      have hss : start.val ≤ stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hmax : stop.val ≤ Usize.max := by scalar_tac
      have hu2 : (2#usize).val = 2 := by scalar_tac
      have hu8 : (8#usize).val = 8 := by scalar_tac
      have hdec : decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by simp [hss, hsl]
      step with find_double_colon_spec bs start stop hss hsl as ⟨o, ho⟩
      cases o with
      | none =>
        dsimp only at ho
        step with count_ipv6_groups_range_spec bs start stop true as ⟨o1, ho1⟩
        simp only [hss, hsl, and_self, ↓reduceIte] at ho1
        simp only [hdec, Bool.true_and, ipv6Chars, ho]
        cases o1 with
        | none =>
          simp only [Option.map_none] at ho1
          simp [← ho1]
        | some i1 =>
          simp only [Option.map_some] at ho1
          rw [← ho1]
          dsimp only
          by_cases hi8 : i1.val = 8
          · rw [hi8]; simp
          · rcases hv : i1.val with _ | _ | _ | _ | _ | _ | _ | _ | _ | _
            all_goals first | exact absurd hv hi8 | simp
      | some pos =>
        obtain ⟨hsp, hp2, hsplit⟩ := ho
        simp only [lift, bind_ok]
        set rs := core.num.Usize.wrapping_add pos 2#usize
        have hrs : rs.val = pos.val + 2 := by
          simpa [rs, hu2] using wrapping_add_usize_val pos 2#usize (by omega)
        step with find_double_colon_spec bs rs stop (by omega) hsl as ⟨o1, ho1⟩
        cases o1 with
        | none =>
          dsimp only at ho1
          rw [hrs] at ho1
          rw [ho1] at hsplit
          simp only [hdec, Bool.true_and, ipv6Chars, hsplit]
          step with count_ipv6_groups_range_spec bs start pos false as ⟨o2, ho2⟩
          simp only [hsp, show pos.val ≤ bs.length by omega, and_self, ↓reduceIte] at ho2
          cases o2 with
          | none =>
            simp only [Option.map_none] at ho2; simp [← ho2]
          | some v =>
            simp only [Option.map_some] at ho2
            step with count_ipv6_groups_range_spec bs rs stop true as ⟨o3, ho3⟩
            rw [hrs] at ho3
            simp only [hp2, hsl, and_self, ↓reduceIte] at ho3
            cases o3 with
            | none =>
              simp only [Option.map_none] at ho3
              simp only [WP.spec_ok, ← ho2, ← ho3, Option.any_some, Option.any_none]
            | some v1 =>
              simp only [Option.map_some] at ho3
              dsimp only
              rw [← ho2, ← ho3]
              simp only [Option.any_some]
              by_cases hv8 : v.val < 8
              · have hv8' : v < 8#usize := by scalar_tac
                have hsub : (core.num.Usize.wrapping_sub 8#usize v).val = 8 - v.val := by
                  simpa [hu8] using wrapping_sub_usize_val 8#usize v (by omega)
                simp only [hv8', ↓reduceIte, lift, bind_ok, WP.spec_ok]
                rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq]
                change v1.val < (core.num.Usize.wrapping_sub 8#usize v).val ↔ v.val + v1.val < 8
                omega
              · have hv8' : ¬ v < 8#usize := by scalar_tac
                simp only [hv8', ↓reduceIte, WP.spec_ok]
                symm; simp only [decide_eq_false_iff_not]; omega
        | some pos2 =>
          obtain ⟨_, _, hsplit2⟩ := ho1
          rw [hrs] at hsplit2
          rw [hsplit2] at hsplit
          simp only [WP.spec_ok, hdec, Bool.true_and, ipv6Chars, hsplit]
          rcases h3 : splitDoubleColon (asciiChars (absRange bs (pos2.val + 2) stop.val)) with _ | ⟨hd, tl⟩
          · exact absurd h3 (splitDoubleColonAux_ne_nil [] _)
          · rfl

/-! ## 4. IPvFuture validation -/

def ipvFutureChars (l : List Char) : Bool :=
  match l with
  | [] => false
  | c0 :: rest =>
    let ver := rest.takeWhile Char.isHexDigit
    let tail := rest.drop ver.length
    (c0 == 'v' || c0 == 'V') && !ver.isEmpty &&
      match tail with
      | '.' :: t => !t.isEmpty && t.all ipvFutureTailCharSpec
      | _ => false

theorem ipvFutureSpec_eq_ipvFutureChars (s : String) :
    ipvFutureSpec s = ipvFutureChars s.toList := by
  unfold ipvFutureSpec ipvFutureChars
  have hstart_v : s.startsWith "v" = decide (['v'] <+: s.toList) := by
    rw [Bool.eq_iff_iff]; simp [String.startsWith_string_iff]
  have hstart_V : s.startsWith "V" = decide (['V'] <+: s.toList) := by
    rw [Bool.eq_iff_iff]; simp [String.startsWith_string_iff]
  cases hl : s.toList with
  | nil =>
    simp [hstart_v, hstart_V, hl]
  | cons c0 rest =>
    set verSlice := (s.drop 1).toString.takeWhile Char.isHexDigit
    set ver : String := verSlice.copy
    have hver_list : ver.toList = rest.takeWhile Char.isHexDigit := by
      have hd1 : (s.drop 1).toString.toList = rest := by
        change (s.drop 1).copy.toList = rest
        rw [String.toList_copy_drop, hl]; rfl
      rw [show ver = ((s.drop 1).toString.takeWhile Char.isHexDigit).copy from rfl,
        string_takeWhile_toList, hd1]
    have hver_len : ver.length = (rest.takeWhile Char.isHexDigit).length := by
      rw [← hver_list]; rfl
    have hsz_copy : verSlice.utf8ByteSize = ver.utf8ByteSize := by
      have := String.Slice.utf8ByteSize_copy (s := verSlice); exact this.symm
    have hver_emp : verSlice.isEmpty = (rest.takeWhile Char.isHexDigit).isEmpty := by
      rw [← hver_list]
      cases hvl : ver.toList with
      | nil =>
        have hsz : ver.utf8ByteSize = 0 := by rw [← utf8Len_eq_utf8ByteSize, hvl]; rfl
        rw [Bool.eq_iff_iff, String.Slice.isEmpty_iff, hsz_copy, hsz]; simp
      | cons vc vcs =>
        have hlen := utf8Len_eq_utf8ByteSize ver
        rw [hvl] at hlen; have := char_utf8Size_pos vc
        simp only [utf8Len_cons] at hlen
        cases h1 : verSlice.isEmpty
        · rfl
        · exfalso; have := String.Slice.isEmpty_iff.mp h1; omega
    have htail_list : (s.drop (ver.length + 1)).toString.toList =
        rest.drop (rest.takeWhile Char.isHexDigit).length := by
      change (s.drop (ver.length + 1)).copy.toList = _
      rw [String.toList_copy_drop, hl, hver_len, List.drop_succ_cons]
    have htail_len : (s.drop (ver.length + 1)).toString.length =
        (rest.drop (rest.takeWhile Char.isHexDigit).length).length := by
      rw [← htail_list]; rfl
    have htail_dot : (s.drop (ver.length + 1)).toString.startsWith "." =
        decide (['.'] <+: rest.drop (rest.takeWhile Char.isHexDigit).length) := by
      rw [Bool.eq_iff_iff, ← htail_list]; simp [String.startsWith_string_iff]
    have htail_drop : ((s.drop (ver.length + 1)).toString.drop 1).toString.toList =
        (rest.drop (rest.takeWhile Char.isHexDigit).length).drop 1 := by
      have h1 : ((s.drop (ver.length + 1)).toString.drop 1).copy.toList =
          (s.drop (ver.length + 1)).toString.toList.drop 1 := String.toList_copy_drop
      change ((s.drop (ver.length + 1)).toString.drop 1).copy.toList = _
      rw [h1, htail_list]
    have hc0_eq : (s.startsWith "v" || s.startsWith "V") = (c0 == 'v' || c0 == 'V') := by
      rw [hstart_v, hstart_V, hl, Bool.eq_iff_iff]
      simp only [Bool.or_eq_true, decide_eq_true_eq, beq_iff_eq, List.cons_prefix_cons, List.nil_prefix, and_true]
      exact ⟨fun h => h.elim (fun h1 => Or.inl h1.symm) (fun h1 => Or.inr h1.symm),
             fun h => h.elim (fun h1 => Or.inl h1.symm) (fun h1 => Or.inr h1.symm)⟩
    change ((s.startsWith "v" || s.startsWith "V") &&
      !verSlice.isEmpty &&
      (s.drop (ver.length + 1)).toString.startsWith "." &&
      decide ((s.drop (ver.length + 1)).toString.length > 1) &&
      ((s.drop (ver.length + 1)).toString.drop 1).toString.toList.all ipvFutureTailCharSpec) = _
    rw [hc0_eq, hver_emp, htail_dot, htail_len, htail_drop]
    dsimp only
    cases htd : rest.drop (rest.takeWhile Char.isHexDigit).length with
    | nil => simp
    | cons tc ts =>
      by_cases htc : tc = '.'
      · subst htc
        cases ts with
        | nil => simp
        | cons t0 ts' => simp
      · have hnp : ¬ ['.'] <+: tc :: ts := by
          intro hp; rw [List.cons_prefix_cons] at hp; exact htc hp.1.symm
        simp [htc, hnp]

private theorem scan_hex_end_loop_unfold (bs : Slice U8) (stop i : Usize) (scanning : Bool) :
    UpCoreStatusHex.uri.host.scan_hex_stop_loop bs stop i scanning =
      (do let r ← UpCoreStatusHex.uri.host.scan_hex_stop_loop.body bs stop i scanning
          match r with
          | ControlFlow.cont (i', s') => UpCoreStatusHex.uri.host.scan_hex_stop_loop bs stop i' s'
          | ControlFlow.done r => ok r) := by
  rw [UpCoreStatusHex.uri.host.scan_hex_stop_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨i', s'⟩ | r <;> rfl

private theorem scan_hex_end_loop_spec (bs : Slice U8) (stop : Usize) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (i : Usize) (scanning : Bool),
      stop.val - i.val = t → i.val ≤ stop.val →
      UpCoreStatusHex.uri.host.scan_hex_stop_loop bs stop i scanning ⦃ r =>
        if scanning then
          r.val = i.val + ((asciiChars (absRange bs i.val stop.val)).takeWhile Char.isHexDigit).length
        else r = i ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i scanning ht his
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [scan_hex_end_loop_unfold]
  unfold UpCoreStatusHex.uri.host.scan_hex_stop_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    simp only [hilt', ↓reduceIte]
    cases scanning
    · simp [bind_ok]
    · simp only [↓reduceIte]
      step with byte_or_spec bs i 0#u8 as ⟨b, hb⟩
      have hbl : i.val < bs.length := by omega
      simp only [hbl, ↓reduceDIte] at hb
      step with is_hex_digit_spec b as ⟨bh, hbh⟩
      subst hb hbh
      have hcons := absRange_cons bs i.val stop.val hilt hsl
      cases hh : (Char.ofNat (bs.val[i.val]'hbl).val).isHexDigit
      · simp only [hh, Bool.false_eq_true, ↓reduceIte, bind_ok]
        rw [scan_hex_end_loop_unfold]
        unfold UpCoreStatusHex.uri.host.scan_hex_stop_loop.body
        simp only [hilt', ↓reduceIte, Bool.false_eq_true, bind_ok, WP.spec_ok]
        rw [hcons, asciiChars_cons, char_ofNat_toUInt8, List.takeWhile_cons, hh]; simp
      · simp only [hh, ↓reduceIte, lift, bind_ok]
        set i1 := core.num.Usize.wrapping_add i 1#usize
        have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
        have hrec := ih (stop.val - i1.val) (by omega) i1 true rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          simp only [↓reduceIte] at hr ⊢
          rw [hr, hi1, hcons, asciiChars_cons, char_ofNat_toUInt8, List.takeWhile_cons, hh]
          simp; omega
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    cases scanning <;> simp [hilt', bind_ok, hieq, absRange_empty, asciiChars_nil]

private theorem all_ipv_future_tail_loop_unfold (bs : Slice U8) (stop i : Usize) (ok1 : Bool) :
    UpCoreStatusHex.uri.host.all_ipv_future_tail_loop bs stop i ok1 =
      (do let r ← UpCoreStatusHex.uri.host.all_ipv_future_tail_loop.body bs stop i ok1
          match r with
          | ControlFlow.cont (i', ok') => UpCoreStatusHex.uri.host.all_ipv_future_tail_loop bs stop i' ok'
          | ControlFlow.done b => ok b) := by
  rw [UpCoreStatusHex.uri.host.all_ipv_future_tail_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨i', ok'⟩ | b <;> rfl

private theorem all_ipv_future_tail_loop_spec (bs : Slice U8) (stop : Usize) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (i : Usize) (ok1 : Bool),
      stop.val - i.val = t → i.val ≤ stop.val →
      UpCoreStatusHex.uri.host.all_ipv_future_tail_loop bs stop i ok1 ⦃ r =>
        r = (ok1 && (asciiChars (absRange bs i.val stop.val)).all ipvFutureTailCharSpec) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ok1 ht his
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [all_ipv_future_tail_loop_unfold]
  unfold UpCoreStatusHex.uri.host.all_ipv_future_tail_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    simp only [hilt', ↓reduceIte]
    cases ok1
    · simp [bind_ok]
    · simp only [↓reduceIte]
      step with byte_or_spec bs i 0#u8 as ⟨b, hb⟩
      have hbl : i.val < bs.length := by omega
      simp only [hbl, ↓reduceDIte] at hb
      step with is_ipv_future_tail_char_spec b as ⟨bh, hbh⟩
      subst hb hbh
      simp only [Bool.true_and, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hcons := absRange_cons bs i.val stop.val hilt hsl
      cases hh : ipvFutureTailCharSpec (Char.ofNat (bs.val[i.val]'hbl).val)
      · simp only [hh, Bool.false_eq_true, ↓reduceIte, bind_ok]
        have hrec := ih (stop.val - i1.val) (by omega) i1 false rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          rw [hr, hcons, asciiChars_cons, char_ofNat_toUInt8, List.all_cons, hh]; simp
      · simp only [hh, ↓reduceIte, bind_ok]
        have hrec := ih (stop.val - i1.val) (by omega) i1 true rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          rw [hr, hi1, hcons, asciiChars_cons, char_ofNat_toUInt8, List.all_cons, hh]
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    simp [hilt', bind_ok, hieq, absRange_empty, asciiChars_nil]

private theorem drop_absRange_eq (bs : Slice U8) (a b k : Nat) (h1 : a + k ≤ b) (h2 : b ≤ bs.length) :
    (absRange bs a b).drop k = absRange bs (a + k) b := by
  have happ := absRange_append bs a (a + k) b (by omega) h1 h2
  have hlen : (absRange bs a (a + k)).length = k := by
    rw [absRange_length bs a (a + k) (by omega) (by omega)]; omega
  rw [happ, List.drop_append_of_le_length (by omega), List.drop_eq_nil_of_le (by omega), List.nil_append]

private theorem ipv_future_after_v_spec (bs : Slice U8) (start stop : Usize)
    (hss : start.val < stop.val) (hsl : stop.val ≤ bs.length)
    (x : U8) (hx : x = bs.val[start.val]'(by simp only [Slice.length] at hsl; omega))
    (hv : Char.ofNat x.val = 'v' ∨ Char.ofNat x.val = 'V') :
    (do
      let ver_start ← lift (core.num.Usize.wrapping_add start 1#usize)
      let dot_pos ← UpCoreStatusHex.uri.host.scan_hex_stop bs ver_start stop
      if dot_pos = ver_start then ok false
      else if dot_pos ≥ stop then ok false
      else
        let o1 ← core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice U8) bs dot_pos
        match o1 with
        | none => ok false
        | some x1 =>
          if x1 != 46#u8 then ok false
          else
            let tail_start ← lift (core.num.Usize.wrapping_add dot_pos 1#usize)
            if tail_start ≥ stop then ok false
            else UpCoreStatusHex.uri.host.all_ipv_future_tail bs tail_start stop) ⦃ r =>
      r = ipvFutureChars (asciiChars (absRange bs start.val stop.val)) ⦄ := by
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  simp only [lift, bind_ok]
  set ver_start := core.num.Usize.wrapping_add start 1#usize with hvs_def
  have hvs : ver_start.val = start.val + 1 := by
    simpa [ver_start, hu1] using wrapping_add_usize_val start 1#usize (by omega)
  have hcons0 : absRange bs start.val stop.val = toUInt8 x :: absRange bs ver_start.val stop.val := by
    rw [hvs, hx]; exact absRange_cons bs start.val stop.val hss hsl
  have hbv : (Char.ofNat x.val == 'v' || Char.ofNat x.val == 'V') = true := by
    rcases hv with h | h <;> simp [h]
  unfold UpCoreStatusHex.uri.host.scan_hex_stop
  step with scan_hex_end_loop_spec bs stop hsl (stop.val - ver_start.val) ver_start true rfl (by omega) as ⟨dot_pos, hdp⟩
  simp only [↓reduceIte] at hdp
  rw [← hvs_def] at hdp
  set rest := asciiChars (absRange bs ver_start.val stop.val) with hrest_def
  set ver := rest.takeWhile Char.isHexDigit with hver_def
  have hver_le : ver.length ≤ stop.val - ver_start.val := by
    have h1 : ver.length ≤ rest.length := list_length_takeWhile_le _ _
    have h2 : rest.length = stop.val - ver_start.val := by
      rw [hrest_def, asciiChars_length, absRange_length bs ver_start.val stop.val (by omega) hsl]
    omega
  rw [hcons0, asciiChars_cons, char_ofNat_toUInt8, ipvFutureChars]
  simp only [hbv, Bool.true_and]
  change _ ⦃ r => r = (!ver.isEmpty && match rest.drop ver.length with | '.' :: t => !t.isEmpty && t.all ipvFutureTailCharSpec | _ => false) ⦄
  by_cases hve : dot_pos = ver_start
  · have hv0 : ver.length = 0 := by rw [hve] at hdp; omega
    have hve' : ver.isEmpty = true := by cases h : ver with | nil => rfl | cons _ _ => rw [h] at hv0; simp at hv0
    simp [hve, hve']
  · have hvpos : 0 < ver.length := by
      have : dot_pos.val ≠ ver_start.val := fun h => hve (UScalar.eq_of_val_eq h)
      omega
    have hve' : ver.isEmpty = false := by cases h : ver with | nil => rw [h] at hvpos; simp at hvpos | cons _ _ => rfl
    simp only [hve, ↓reduceIte, hve', Bool.not_false, Bool.true_and]
    have hdrop_eq : rest.drop ver.length = asciiChars (absRange bs dot_pos.val stop.val) := by
      have : rest.drop ver.length = asciiChars ((absRange bs ver_start.val stop.val).drop ver.length) := by
        simp [hrest_def, asciiChars]
      rw [this, drop_absRange_eq bs ver_start.val stop.val ver.length (by omega) hsl, ← hdp]
    rw [hdrop_eq]
    by_cases hge : dot_pos.val ≥ stop.val
    · have hge' : dot_pos ≥ stop := by scalar_tac
      have heq : dot_pos.val = stop.val := by omega
      simp [hge', heq, absRange_empty, asciiChars_nil]
    · have hge' : ¬ dot_pos ≥ stop := by scalar_tac
      have hbl : dot_pos.val < bs.val.length := by simp only [Slice.length] at hsl; omega
      simp only [hge', ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
        core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl, bind_ok]
      set x1 : U8 := bs.val[dot_pos.val]'hbl with hx1
      have hcons1 : absRange bs dot_pos.val stop.val =
          toUInt8 x1 :: absRange bs (dot_pos.val + 1) stop.val :=
        absRange_cons bs dot_pos.val stop.val (by omega) hsl
      rw [hcons1, asciiChars_cons, char_ofNat_toUInt8]
      by_cases hdot : x1 = 46#u8
      · have hch1 : Char.ofNat x1.val = '.' := by rw [hdot]; rfl
        simp only [hdot, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, hch1, lift, bind_ok]
        set tail_start := core.num.Usize.wrapping_add dot_pos 1#usize
        have hts : tail_start.val = dot_pos.val + 1 := by
          simpa [tail_start, hu1] using wrapping_add_usize_val dot_pos 1#usize (by omega)
        by_cases hte : tail_start.val ≥ stop.val
        · have hte' : tail_start ≥ stop := by scalar_tac
          have heq : dot_pos.val + 1 = stop.val := by omega
          simp [hte', heq, absRange_empty, asciiChars_nil]
        · have hte' : ¬ tail_start ≥ stop := by scalar_tac
          simp only [hte', ↓reduceIte]
          unfold UpCoreStatusHex.uri.host.all_ipv_future_tail
          have hloop := all_ipv_future_tail_loop_spec bs stop hsl (stop.val - tail_start.val)
            tail_start true rfl (by omega)
          have hne_tail : (asciiChars (absRange bs (dot_pos.val + 1) stop.val)).isEmpty = false := by
            have hlen : (asciiChars (absRange bs (dot_pos.val + 1) stop.val)).length = stop.val - (dot_pos.val + 1) := by
              rw [asciiChars_length, absRange_length bs (dot_pos.val + 1) stop.val (by omega) hsl]
            cases h : asciiChars (absRange bs (dot_pos.val + 1) stop.val)
            · rw [h] at hlen; simp at hlen; omega
            · rfl
          exact WP.spec_mono hloop fun r hr => by
            rw [hr, hts]; simp [hne_tail]
      · have hne_b : (x1 != 46#u8) = true := by simp [hdot]
        have hch1 : Char.ofNat x1.val ≠ '.' := fun h => hdot ((u8_eq_iff_char x1 46#u8).mpr h)
        simp only [hne_b, ↓reduceIte, WP.spec_ok]
        have hmatch : (match Char.ofNat x1.val :: asciiChars (absRange bs (dot_pos.val + 1) stop.val) with
            | '.' :: t => !t.isEmpty && t.all ipvFutureTailCharSpec
            | _ => false) = false := by
          split
          · rename_i _ heq; exact absurd (List.cons.inj heq).1 hch1
          · rfl
        exact hmatch.symm

@[step]
theorem is_valid_ipv_future_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.host.is_valid_ipv_future_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           ipvFutureChars (asciiChars (absRange bs start.val stop.val))) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_ipv_future_range
  by_cases hge : start.val ≥ stop.val
  · have hge' : start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte, WP.spec_ok]
    by_cases heq : start.val = stop.val
    · rw [heq, absRange_empty]; simp [ipvFutureChars, asciiChars_nil]
    · simp [show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have hge' : ¬ start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte]
    by_cases hout : stop.val > bs.length
    · have hout' : stop > Slice.len bs := by scalar_tac
      simp [hout', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have hout' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [hout', ↓reduceIte]
      have hss : start.val < stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hbl : start.val < bs.val.length := by simp only [Slice.length] at hsl; omega
      have hdec : decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by simp [Nat.le_of_lt hss, hsl]
      have hget0 : core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice U8) bs start =
          ok (some (bs.val[start.val]'hbl)) := by
        simp [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
          core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl]
      rw [hget0]; simp only [bind_ok, hdec, Bool.true_and]
      set x : U8 := bs.val[start.val]'hbl with hx
      by_cases hv1 : x = 118#u8
      · simp only [hv1, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
        exact ipv_future_after_v_spec bs start stop hss hsl x rfl (Or.inl (by rw [hv1]; rfl))
      · have hne1 : (x != 118#u8) = true := by simp [hv1]
        simp only [hne1, ↓reduceIte]
        by_cases hv2 : x = 86#u8
        · simp only [hv2, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
          exact ipv_future_after_v_spec bs start stop hss hsl x rfl (Or.inr (by rw [hv2]; rfl))
        · have hne2 : (x != 86#u8) = true := by simp [hv2]
          simp only [hne2, ↓reduceIte, WP.spec_ok]
          have hc1 : Char.ofNat x.val ≠ 'v' := fun h => hv1 ((u8_eq_iff_char x 118#u8).mpr h)
          have hc2 : Char.ofNat x.val ≠ 'V' := fun h => hv2 ((u8_eq_iff_char x 86#u8).mpr h)
          rw [absRange_cons bs start.val stop.val hss hsl, asciiChars_cons, ← hx, char_ofNat_toUInt8,
            ipvFutureChars]
          simp [hc1, hc2]

/-! ## 5. `host_only` validation -/

def hostOnlyChars (l : List Char) : Bool :=
  match l with
  | [] => false
  | c0 :: rest =>
    if c0 == '[' && l.getLast? == some ']' then
      match rest.reverse with
      | [] => false
      | _ :: midRev => ipv6Chars midRev.reverse || ipvFutureChars midRev.reverse
    else
      l == ['*'] || l.all UPProtocol.Basics.UUri.hostChar

theorem hostOnly_eq_hostOnlyChars (s : String) :
    UPProtocol.Basics.UUri.hostOnly s = hostOnlyChars s.toList := by
  rw [hostOnly_eq_spec]
  unfold hostOnlyChars
  have hst : s.startsWith "[" = decide (['['] <+: s.toList) := by
    rw [Bool.eq_iff_iff]; simp [String.startsWith_string_iff]
  have hend : s.endsWith "]" = decide ([']'] <:+ s.toList) := by
    rw [Bool.eq_iff_iff, ← String.endsWith_toSlice, String.Slice.endsWith_string_iff, String.copy_toSlice]
    change [']'] <:+ s.toList ↔ decide ([']'] <:+ s.toList) = true
    simp [decide_eq_true_iff]
  cases hl : s.toList with
  | nil =>
    have hs : s = "" := by apply String.toList_injective; simpa using hl
    subst hs; rfl
  | cons c0 rest =>
    have hst' : s.startsWith "[" = (c0 == '[') := by
      rw [hst, hl, Bool.eq_iff_iff]
      simp only [decide_eq_true_eq, beq_iff_eq, List.cons_prefix_cons, List.nil_prefix, and_true]
      exact eq_comm
    have hend' : s.endsWith "]" = ((c0 :: rest).getLast? == some ']') := by
      rw [hend, hl, Bool.eq_iff_iff]
      simp only [decide_eq_true_eq, beq_iff_eq]
      constructor
      · intro hsuf
        obtain ⟨t, ht⟩ := hsuf
        have : (c0 :: rest).getLast? = (t ++ [']']).getLast? := by rw [ht]
        rw [this]; simp
      · intro hgl
        have hne : c0 :: rest ≠ [] := by simp
        have hlast : (c0 :: rest).getLast hne = ']' := by
          rw [List.getLast?_eq_getLast_of_ne_nil hne] at hgl; exact Option.some.inj hgl
        exact ⟨(c0 :: rest).dropLast, by rw [← hlast]; exact List.dropLast_append_getLast hne⟩
    rw [hst', hend']
    by_cases hbr : (c0 == '[' && (c0 :: rest).getLast? == some ']') = true
    · simp only [hbr, ↓reduceIte]
      simp only [Bool.and_eq_true, beq_iff_eq] at hbr
      have hin : ((s.drop 1).dropEnd 1).toString.toList = (rest).take (rest.length - 1) := by
        change ((s.drop 1).dropEnd 1).copy.toList = _
        rw [String.Slice.toList_copy_dropEnd, String.toList_copy_drop, hl]; rfl
      cases hrev : rest.reverse with
      | nil =>
        have hr0 : rest = [] := List.reverse_eq_nil_iff.mp hrev
        rw [hr0, hbr.1] at hbr; simp at hbr
      | cons last midRev =>
        have hrest : rest = midRev.reverse ++ [last] := by
          have := congrArg List.reverse hrev; simpa using this
        have hmid : ((s.drop 1).dropEnd 1).toString.toList = midRev.reverse := by
          rw [hin, hrest]; simp [List.take_left]
        rw [ipv6_eq_ipv6Chars, ipvFutureSpec_eq_ipvFutureChars, hmid]
    · simp only [hbr, Bool.false_eq_true, ↓reduceIte]
      have hemp : s.isEmpty = false := by
        have hlen := utf8Len_eq_utf8ByteSize s
        rw [hl] at hlen; have := char_utf8Size_pos c0
        simp only [utf8Len_cons] at hlen
        simp only [String.isEmpty, beq_eq_false_iff_ne]; omega
      have hany : (s == UPProtocol.Basics.UUri.anyAuthority) = (c0 :: rest == ['*']) := by
        rw [Bool.eq_iff_iff]; simp only [beq_iff_eq]
        constructor
        · intro h; rw [← hl, h]; rfl
        · intro h; apply String.toList_injective; rw [hl, h]; rfl
      rw [hemp, hany]; simp

theorem hostOnlyChars_ascii (l : List Char) (h : hostOnlyChars l = true) :
    ∀ c ∈ l, c.toNat < 128 := by
  have := hostOnly_ascii (String.ofList l) (by rw [hostOnly_eq_hostOnlyChars, String.toList_ofList]; exact h)
  simpa using this

private theorem all_host_chars_loop_unfold (bs : Slice U8) (stop i : Usize) (ok1 : Bool) :
    UpCoreStatusHex.uri.host.all_host_chars_loop bs stop i ok1 =
      (do let r ← UpCoreStatusHex.uri.host.all_host_chars_loop.body bs stop i ok1
          match r with
          | ControlFlow.cont (i', ok') => UpCoreStatusHex.uri.host.all_host_chars_loop bs stop i' ok'
          | ControlFlow.done b => ok b) := by
  rw [UpCoreStatusHex.uri.host.all_host_chars_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨i', ok'⟩ | b <;> rfl

private theorem all_host_chars_loop_spec (bs : Slice U8) (stop : Usize) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (i : Usize) (ok1 : Bool),
      stop.val - i.val = t → i.val ≤ stop.val →
      UpCoreStatusHex.uri.host.all_host_chars_loop bs stop i ok1 ⦃ r =>
        r = (ok1 && (asciiChars (absRange bs i.val stop.val)).all UPProtocol.Basics.UUri.hostChar) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ok1 ht his
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [all_host_chars_loop_unfold]
  unfold UpCoreStatusHex.uri.host.all_host_chars_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    simp only [hilt', ↓reduceIte]
    cases ok1
    · simp [bind_ok]
    · simp only [↓reduceIte]
      step with byte_or_spec bs i 0#u8 as ⟨b, hb⟩
      have hbl : i.val < bs.length := by omega
      simp only [hbl, ↓reduceDIte] at hb
      step with is_host_char_spec b as ⟨bh, hbh⟩
      subst hb hbh
      simp only [Bool.true_and, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hcons := absRange_cons bs i.val stop.val hilt hsl
      cases hh : UPProtocol.Basics.UUri.hostChar (Char.ofNat (bs.val[i.val]'hbl).val)
      · simp only [hh, Bool.false_eq_true, ↓reduceIte, bind_ok]
        have hrec := ih (stop.val - i1.val) (by omega) i1 false rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          rw [hr, hcons, asciiChars_cons, char_ofNat_toUInt8, List.all_cons, hh]; simp
      · simp only [hh, ↓reduceIte, bind_ok]
        have hrec := ih (stop.val - i1.val) (by omega) i1 true rfl (by omega)
        exact WP.spec_mono hrec fun r hr => by
          rw [hr, hi1, hcons, asciiChars_cons, char_ofNat_toUInt8, List.all_cons, hh]
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    simp [hilt', bind_ok, hieq, absRange_empty, asciiChars_nil]

private theorem nonbracket_host_spec (bs : Slice U8) (start stop : Usize)
    (hss : start.val < stop.val) (hsl : stop.val ≤ bs.length)
    (x : U8) (hx : x = bs.val[start.val]'(by simp only [Slice.length] at hsl; omega))
    (hnotbr : ¬ (Char.ofNat x.val = '[' ∧
      (asciiChars (absRange bs start.val stop.val)).getLast? = some ']')) :
    (if core.num.Usize.wrapping_sub stop start = 1#usize then
       if x = UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE then ok true
       else UpCoreStatusHex.uri.host.all_host_chars bs start stop
     else UpCoreStatusHex.uri.host.all_host_chars bs start stop) ⦃ r =>
      r = hostOnlyChars (asciiChars (absRange bs start.val stop.val)) ⦄ := by
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hsub : (core.num.Usize.wrapping_sub stop start).val = stop.val - start.val :=
    wrapping_sub_usize_val stop start (by omega)
  have hcons0 : absRange bs start.val stop.val = toUInt8 x :: absRange bs (start.val + 1) stop.val := by
    rw [hx]; exact absRange_cons bs start.val stop.val hss hsl
  have hbr_false : (Char.ofNat x.val == '[' &&
      (Char.ofNat x.val :: asciiChars (absRange bs (start.val + 1) stop.val)).getLast? == some ']') = false := by
    have hlist : Char.ofNat x.val :: asciiChars (absRange bs (start.val + 1) stop.val) =
        asciiChars (absRange bs start.val stop.val) := by
      rw [hcons0, asciiChars_cons, char_ofNat_toUInt8]
    rw [hlist]
    cases hb : (Char.ofNat x.val == '[' && (asciiChars (absRange bs start.val stop.val)).getLast? == some ']')
    · rfl
    · exfalso; simp only [Bool.and_eq_true, beq_iff_eq] at hb; exact hnotbr hb
  rw [hcons0, asciiChars_cons, char_ofNat_toUInt8, hostOnlyChars]
  simp only [hbr_false, Bool.false_eq_true, ↓reduceIte]
  by_cases hlen1 : stop.val - start.val = 1
  · have hlen1' : core.num.Usize.wrapping_sub stop start = 1#usize :=
      UScalar.eq_of_val_eq (by rw [hsub, hu1]; exact hlen1)
    have htail0 : absRange bs (start.val + 1) stop.val = [] := by
      rw [show start.val + 1 = stop.val by omega, absRange_empty]
    simp only [hlen1', ↓reduceIte, htail0, asciiChars_nil]
    by_cases hstar : x = UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE
    · have hch : Char.ofNat UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE.val = '*' := by rw [wildcard_authority_byte_val]
      simp [hstar, hch]
    · have hch : Char.ofNat x.val ≠ '*' := fun h =>
        hstar ((u8_eq_iff_char x UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE).mpr (by rw [wildcard_authority_byte_val]; exact h))
      simp only [hstar, ↓reduceIte]
      unfold UpCoreStatusHex.uri.host.all_host_chars
      have hloop := all_host_chars_loop_spec bs stop hsl (stop.val - start.val) start true rfl (by omega)
      exact WP.spec_mono hloop fun r hr => by
        rw [hr, hcons0, htail0, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8]
        simp [hch]
  · have hlen1' : core.num.Usize.wrapping_sub stop start ≠ 1#usize := by
      intro h; have h1 := congrArg UScalar.val h; omega
    have hne_star : (Char.ofNat x.val :: asciiChars (absRange bs (start.val + 1) stop.val) == ['*']) = false := by
      apply beq_false_of_ne
      intro h
      have hlen := congrArg List.length h
      rw [List.length_cons, asciiChars_length, absRange_length bs (start.val + 1) stop.val (by omega) hsl] at hlen
      simp at hlen; omega
    simp only [hlen1', ↓reduceIte, hne_star, Bool.false_or]
    unfold UpCoreStatusHex.uri.host.all_host_chars
    have hloop := all_host_chars_loop_spec bs stop hsl (stop.val - start.val) start true rfl (by omega)
    exact WP.spec_mono hloop fun r hr => by
      rw [hr, hcons0, asciiChars_cons, char_ofNat_toUInt8]; simp

@[step]
theorem is_valid_host_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.host.is_valid_host_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           hostOnlyChars (asciiChars (absRange bs start.val stop.val))) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_host_range
  by_cases hge : start.val ≥ stop.val
  · have hge' : start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte, WP.spec_ok]
    by_cases heq : start.val = stop.val
    · rw [heq, absRange_empty]; simp [hostOnlyChars, asciiChars_nil]
    · simp [show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have hge' : ¬ start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte]
    by_cases hout : stop.val > bs.length
    · have hout' : stop > Slice.len bs := by scalar_tac
      simp [hout', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have hout' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [hout', ↓reduceIte, lift, bind_ok]
      have hss : start.val < stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hmax : stop.val ≤ Usize.max := by scalar_tac
      have hu1 : (1#usize).val = 1 := by scalar_tac
      have hbl0 : start.val < bs.val.length := by simp only [Slice.length] at hsl; omega
      have hbl1 : stop.val - 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
      have hdec : decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by simp [Nat.le_of_lt hss, hsl]
      have hlast_idx : (core.num.Usize.wrapping_sub stop 1#usize).val = stop.val - 1 := by
        simpa [hu1] using wrapping_sub_usize_val stop 1#usize (by omega)
      simp only [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
        core.slice.index.Usize.get, Slice.getElem?_Usize_eq, hlast_idx,
        List.getElem?_eq_getElem hbl0, List.getElem?_eq_getElem hbl1, bind_ok, hdec, Bool.true_and]
      set x0 : U8 := bs.val[start.val]'hbl0 with hx0
      set x1 : U8 := bs.val[stop.val - 1]'hbl1 with hx1
      have hsnoc : absRange bs start.val stop.val =
          absRange bs start.val (stop.val - 1) ++ [toUInt8 x1] := by
        have := absRange_snoc bs start.val (stop.val - 1) (by omega) hbl1
        simpa [show stop.val - 1 + 1 = stop.val by omega, hx1] using this
      have hgl : (asciiChars (absRange bs start.val stop.val)).getLast? = some (Char.ofNat x1.val) := by
        rw [hsnoc, asciiChars_append, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8]
        simp
      by_cases hlb : x0 = 91#u8
      · have hch0 : Char.ofNat x0.val = '[' := by rw [hlb]; rfl
        simp only [hlb, ↓reduceIte]
        by_cases hrb : x1 = 93#u8
        · have hch1 : Char.ofNat x1.val = ']' := by rw [hrb]; rfl
          simp only [hrb, ↓reduceIte, lift, bind_ok]
          set ist := core.num.Usize.wrapping_add start 1#usize with hist_def
          set ien := core.num.Usize.wrapping_sub stop 1#usize with hien_def
          have hist : ist.val = start.val + 1 := by
            simpa [ist, hu1] using wrapping_add_usize_val start 1#usize (by omega)
          have hien : ien.val = stop.val - 1 := hlast_idx
          have hcons0 : absRange bs start.val stop.val = toUInt8 x0 :: absRange bs (start.val + 1) stop.val :=
            absRange_cons bs start.val stop.val hss hsl
          by_cases hge_in : ist.val > ien.val
          · have heq_idx : start.val = stop.val - 1 := by omega
            have hx_eq : x0 = x1 := by simp only [x0, x1, heq_idx]
            rw [hlb, hrb] at hx_eq; cases hx_eq
          · have hge_in' : ¬ ist > ien := by scalar_tac
            simp only [hge_in', ↓reduceIte]
            have hmid_snoc : absRange bs (start.val + 1) stop.val =
                absRange bs ist.val ien.val ++ [toUInt8 x1] := by
              rw [hist, hien]
              simpa [show stop.val - 1 + 1 = stop.val by omega, hx1] using
                absRange_snoc bs (start.val + 1) (stop.val - 1) (by omega) hbl1
            have hrev : (asciiChars (absRange bs (start.val + 1) stop.val)).reverse =
                ']' :: (asciiChars (absRange bs ist.val ien.val)).reverse := by
              rw [hmid_snoc, asciiChars_append, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, hch1,
                List.reverse_append, List.reverse_singleton, List.singleton_append]
            have hdec_in : decide (ist.val ≤ ien.val ∧ ien.val ≤ bs.length) = true := by
              simp [show ist.val ≤ ien.val by omega, show ien.val ≤ bs.length by omega]
            step with is_valid_ipv6_range_spec bs ist ien as ⟨b6, hb6⟩
            rw [hdec_in, Bool.true_and, ← hist_def, ← hien_def] at hb6
            rw [hcons0, asciiChars_cons, char_ofNat_toUInt8, hostOnlyChars]
            have hbr_true : (Char.ofNat x0.val == '[' &&
                (Char.ofNat x0.val :: asciiChars (absRange bs (start.val + 1) stop.val)).getLast? == some ']') = true := by
              have hlist : Char.ofNat x0.val :: asciiChars (absRange bs (start.val + 1) stop.val) =
                  asciiChars (absRange bs start.val stop.val) := by
                rw [hcons0, asciiChars_cons, char_ofNat_toUInt8]
              rw [hlist, hgl, hch0, hch1]; rfl
            simp only [hbr_true, ↓reduceIte, hrev, List.reverse_reverse]
            by_cases hb6t : b6 = true
            · simp [hb6t, ← hb6]
            · have hb6f : b6 = false := by cases b6 <;> simp_all
              simp only [hb6f, Bool.false_eq_true, ↓reduceIte]
              step with is_valid_ipv_future_range_spec bs ist ien as ⟨bf, hbf⟩
              rw [hdec_in, Bool.true_and, ← hist_def, ← hien_def] at hbf
              rw [← hb6, hb6f, Bool.false_or, hbf]
        · simp only [hrb, ↓reduceIte]
          have hnot : ¬ (Char.ofNat x0.val = '[' ∧
              (asciiChars (absRange bs start.val stop.val)).getLast? = some ']') := by
            rw [hgl]; intro ⟨_, h⟩
            exact hrb ((u8_eq_iff_char x1 93#u8).mpr (Option.some.inj h))
          rw [← hlb]
          exact nonbracket_host_spec bs start stop hss hsl x0 rfl hnot
      · simp only [hlb, ↓reduceIte]
        have hnot : ¬ (Char.ofNat x0.val = '[' ∧
            (asciiChars (absRange bs start.val stop.val)).getLast? = some ']') := by
          intro ⟨h, _⟩
          exact hlb ((u8_eq_iff_char x0 91#u8).mpr h)
        exact nonbracket_host_spec bs start stop hss hsl x0 rfl hnot

@[step]
theorem is_valid_host_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.host.is_valid_host bs ⦃ r =>
      r = (match String.fromUTF8? (toByteArray (absBytes bs)) with
           | some s => UPProtocol.Basics.UUri.hostOnly s
           | none => false) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_valid_host
  step with is_valid_host_range_spec as ⟨r, hr⟩
  have hfull : absRange bs 0 (Slice.len bs).val = absBytes bs := by
    rw [slice_len_val]; exact absRange_full bs
  rw [hr, hfull, slice_len_val]
  simp only [Nat.zero_le, le_refl, and_self, decide_true, Bool.true_and]
  exact (utf8_match_eq_ascii_chars (absBytes bs) UPProtocol.Basics.UUri.hostOnly
    hostOnly_ascii hostOnlyChars hostOnly_eq_hostOnlyChars hostOnlyChars_ascii).symm


end UpCoreUri
