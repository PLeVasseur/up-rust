-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Layout
import UpCoreStatusHex.Hex
import UpCoreUuid.Text

/-!
# `up_core::uuid::UUID` refines `UPProtocol.Spec.Basics.UUID`

Field readers (`UUID.timestamp`, `UUID.version`, `UUID.variant`, `UUID.isV7`), TTL expiry
(`UUID.expired`), hyphenated text (`UUID.text`, written through `hex::encode_byte_lower`) and the
text readers (`UUID.parse?`, read through `hex::decode_u16` and `hex::decode_u32`), each with its
exact refusal. No wire format is involved.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreUuid
open UpCoreStatusHex
/-! ## Fields -/

theorem timestamp_ms_spec (u : uuid.UUID) :
    uuid.UUID.impl.timestamp_ms u ⦃ r => r.val = (absUuid u).timestamp ⦄ := by
  unfold uuid.UUID.impl.timestamp_ms
  step with msb_spec as ⟨m, hm⟩
  step as ⟨z, hz, _⟩
  simp [hz, hm, UUID.timestamp, Nat.shiftRight_eq_div_pow]

theorem version_spec (u : uuid.UUID) :
    uuid.UUID.impl.version u ⦃ r => r.val = (absUuid u).version ⦄ := by
  unfold uuid.UUID.impl.version
  step with msb_spec as ⟨m, hm⟩
  step as ⟨z, hz, _⟩
  simp only [lift, bind_ok, WP.spec_ok, UScalar.cast_val_eq, UScalar.val_and, hz, hm,
    UUID.version, Nat.shiftRight_eq_div_pow]
  have : (15#u64).val = 2 ^ 4 - 1 := by rfl
  rw [this, Nat.and_two_pow_sub_one_eq_mod]
  simp; omega

theorem variant_spec (u : uuid.UUID) :
    uuid.UUID.impl.variant u ⦃ r => r.val = (absUuid u).variant ⦄ := by
  unfold uuid.UUID.impl.variant
  step with lsb_spec as ⟨l, hl⟩
  step as ⟨z, hz, _⟩
  simp only [UScalar.cast_val_eq, hz, hl, UUID.variant, Nat.shiftRight_eq_div_pow]
  have := (absUuid u).lsb.isLt
  simp at this ⊢; omega

theorem is_uprotocol_spec (u : uuid.UUID) :
    uuid.UUID.impl.is_uprotocol u ⦃ b => b = (absUuid u).isV7 ⦄ := by
  unfold uuid.UUID.impl.is_uprotocol
  step with version_spec as ⟨v, hv⟩
  split
  · step with variant_spec as ⟨w, hw⟩
    rw [Bool.eq_iff_iff]; simp_all [UUID.isV7, UScalar.eq_equiv]
  · simp_all [UUID.isV7, UScalar.eq_equiv]

/-- Rust `u32` TTL as the spec's `Fin (2^32)`. -/
def absTtl (t : U32) : Fin (2 ^ 32) := ⟨t.val, by simpa using t.hBounds⟩

theorem is_expired_spec (u : uuid.UUID) (ttl : Option U32) (now : U64) :
    uuid.UUID.impl.is_expired u ttl now ⦃ b => b = (absUuid u).expired (ttl.map absTtl) now.val ⦄ := by
  unfold uuid.UUID.impl.is_expired
  have hts : (absUuid u).timestamp < 2 ^ 48 := by
    simp only [UUID.timestamp]
    have := (absUuid u).msb.isLt; omega
  cases ttl with
  | none =>
    simp [UUID.expired]
  | some t =>
    have ht := t.hBounds
    simp only [bind_ok]
    have hc : (UScalar.cast .U64 t).val = t.val := by simp
    split
    · rename_i hpos
      step with is_uprotocol_spec as ⟨b, hb⟩
      have hpos' : 0 < t.val := by rw [← hc]; scalar_tac
      split
      · rename_i hv7
        step with timestamp_ms_spec as ⟨ts, hts'⟩
        simp only [lift, bind_ok, WP.spec_ok]
        have hsum : (core.num.U64.wrapping_add ts (UScalar.cast .U64 t)).val = ts.val + t.val := by
          rw [core.num.U64.wrapping_add_val_eq, hc, UScalar.size_UScalarTyU64, u64_size]
          apply Nat.mod_eq_of_lt; simp at ht; omega
        simp only [UUID.expired, Option.map_some, Option.getD_some, absTtl]
        rw [← hb, hv7]
        rw [Bool.eq_iff_iff]
        simp only [decide_eq_true_eq, hpos', decide_true, Bool.not_true, Bool.false_or,
          Bool.true_and, UScalar.lt_equiv, hsum, hts']
        constructor <;> intro h <;> first | exact decide_eq_true h | exact of_decide_eq_true h
      · rename_i hv7
        simp only [WP.spec_ok, UUID.expired, Option.map_some, Option.getD_some, absTtl]
        simp at hv7
        rw [← hb, hv7]
        simp [hpos']
    · rename_i hz
      have hz' : t.val = 0 := by rw [← hc]; scalar_tac
      simp [UUID.expired, absTtl, hz']

/-! ## Writing RFC 9562 text -/

theorem digits_add (lower : Bool) (a : Nat) : ∀ (b n : Nat),
    Hex.digits lower (a + b) n = Hex.digits lower a (n / 16 ^ b) ++ Hex.digits lower b n
  | 0, n => by simp [Hex.digits]
  | b + 1, n => by
    rw [show a + (b + 1) = (a + b) + 1 by omega, Hex.digits, digits_add lower a b (n / 16),
      Hex.digits, List.append_assoc]
    congr 2
    rw [Nat.div_div_eq_div_mul, Nat.pow_succ, Nat.mul_comm]

theorem digits_mod (lower : Bool) : ∀ (w n : Nat), Hex.digits lower w (n % 16 ^ w) = Hex.digits lower w n
  | 0, _ => rfl
  | w + 1, n => by
    rw [Hex.digits, Hex.digits]
    congr 1
    · rw [← digits_mod lower w (n / 16), ← digits_mod lower w (n % 16 ^ (w + 1) / 16)]
      congr 1
      rw [Nat.pow_succ', Nat.mod_mul_right_div_self, Nat.mod_mod]
    · congr 2
      apply Fin.ext
      simp only [Fin.val_ofNat]
      exact Nat.mod_mod_of_dvd _ (Dvd.intro_left _ rfl)

/-- Two lowercase digits per octet, most significant octet first. -/
def byteText (l : List UInt8) : List Char := l.flatMap fun b => Hex.digits true 2 b.toNat

theorem beVal_append (p q : List UInt8) : beVal (p ++ q) = beVal p * 256 ^ q.length + beVal q := by
  simp only [beVal, List.reverse_append, leVal_append, List.length_reverse]; ring

theorem beVal_lt (q : List UInt8) : beVal q < 256 ^ q.length := by
  have := leVal_lt q.reverse
  rw [List.length_reverse, Nat.pow_mul] at this
  simpa [beVal] using this

theorem digits_leVal : ∀ r : List UInt8, Hex.digits true (2 * r.length) (leVal r) = byteText r.reverse
  | [] => by simp [byteText]
  | x :: xs => by
    have hx := x.toNat_lt
    rw [List.length_cons, show 2 * (xs.length + 1) = 2 * xs.length + 2 by ring, digits_add]
    have h1 : leVal (x :: xs) / 16 ^ 2 = leVal xs := by simp only [leVal]; omega
    have h2 : Hex.digits true 2 (leVal (x :: xs)) = Hex.digits true 2 x.toNat := by
      rw [← digits_mod true 2 (leVal (x :: xs)), ← digits_mod true 2 x.toNat]
      congr 1; simp only [leVal]; omega
    rw [h1, h2, digits_leVal xs]
    simp [byteText, List.reverse_cons, List.flatMap_append]

theorem digits_beVal_suffix (p q : List UInt8) :
    Hex.digits true (2 * q.length) (beVal (p ++ q)) = byteText q := by
  rw [← digits_mod, beVal_append, show (16 : Nat) ^ (2 * q.length) = 256 ^ q.length by
      rw [Nat.pow_mul], Nat.mul_add_mod_self_right, Nat.mod_eq_of_lt (beVal_lt q)]
  have := digits_leVal q.reverse
  simpa [beVal] using this

theorem beVal_append_div (p q : List UInt8) : beVal (p ++ q) / 256 ^ q.length = beVal p := by
  rw [beVal_append]
  have := beVal_lt q
  have hp : 0 < 256 ^ q.length := by positivity
  rw [Nat.add_comm, Nat.add_mul_div_right _ _ hp, Nat.div_eq_of_lt this, Nat.zero_add]

/-- Two lowercase digits of one Rust octet. -/
def D (c : U8) : List Char := Hex.digits true 2 c.val

theorem byteText_ofNat (l : List U8) : byteText (l.map fun x => UInt8.ofNat x.val) = l.flatMap D := by
  induction l with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.map_cons, List.flatMap_cons, byteText] at ih ⊢
    rw [ih]; congr 2
    simp only [UInt8.toNat_ofNat']; have := x.hBounds; simp at this; omega

theorem text_bytes (u : uuid.UUID) (c0 c1 c2 c3 c4 c5 c6 c7 c8 c9 c10 c11 c12 c13 c14 c15 : U8)
    (hb : u.bytes.val = [c0, c1, c2, c3, c4, c5, c6, c7, c8, c9, c10, c11, c12, c13, c14, c15]) :
    (absUuid u).text = String.ofList (D c0 ++ D c1 ++ D c2 ++ D c3 ++ '-' :: (D c4 ++ D c5 ++ '-' ::
      (D c6 ++ D c7 ++ '-' :: (D c8 ++ D c9 ++ '-' ::
      (D c10 ++ D c11 ++ D c12 ++ D c13 ++ D c14 ++ D c15))))) := by
  have hm := absUuid_msb_val u
  have hl := absUuid_lsb_val u
  simp only [absArr, hb] at hm hl
  simp only [List.map_cons, List.map_nil, List.take, List.drop] at hm hl
  set C : U8 → UInt8 := fun x => UInt8.ofNat x.val with hC
  simp only [UUID.text, UUID.groups, hm, hl]
  congr 1
  have g1 : Hex.digits true 8 (beVal [C c0, C c1, C c2, C c3, C c4, C c5, C c6, C c7] / 2 ^ 32) =
      byteText [C c0, C c1, C c2, C c3] := by
    have := beVal_append_div [C c0, C c1, C c2, C c3] [C c4, C c5, C c6, C c7]
    simp only [List.cons_append, List.nil_append, List.length_cons, List.length_nil] at this
    norm_num at this ⊢; rw [this]
    have := digits_beVal_suffix [] [C c0, C c1, C c2, C c3]
    simpa using this
  have g2 : Hex.digits true 4 (beVal [C c0, C c1, C c2, C c3, C c4, C c5, C c6, C c7] / 65536 % 65536) =
      byteText [C c4, C c5] := by
    rw [show (65536 : Nat) = 16 ^ 4 by norm_num, digits_mod]
    have := beVal_append_div [C c0, C c1, C c2, C c3, C c4, C c5] [C c6, C c7]
    simp only [List.cons_append, List.nil_append, List.length_cons, List.length_nil] at this
    norm_num at this ⊢; rw [this]
    have := digits_beVal_suffix [C c0, C c1, C c2, C c3] [C c4, C c5]
    simpa using this
  have g3 : Hex.digits true 4 (beVal [C c0, C c1, C c2, C c3, C c4, C c5, C c6, C c7] % 65536) =
      byteText [C c6, C c7] := by
    rw [show (65536 : Nat) = 16 ^ 4 by norm_num, digits_mod]
    have := digits_beVal_suffix [C c0, C c1, C c2, C c3, C c4, C c5] [C c6, C c7]
    simpa using this
  have g4 : Hex.digits true 4 (beVal [C c8, C c9, C c10, C c11, C c12, C c13, C c14, C c15] / 2 ^ 48) =
      byteText [C c8, C c9] := by
    have := beVal_append_div [C c8, C c9] [C c10, C c11, C c12, C c13, C c14, C c15]
    simp only [List.cons_append, List.nil_append, List.length_cons, List.length_nil] at this
    norm_num at this ⊢; rw [this]
    have := digits_beVal_suffix [] [C c8, C c9]
    simpa using this
  have g5 : Hex.digits true 12 (beVal [C c8, C c9, C c10, C c11, C c12, C c13, C c14, C c15] % 2 ^ 48) =
      byteText [C c10, C c11, C c12, C c13, C c14, C c15] := by
    rw [show (2 : Nat) ^ 48 = 16 ^ 12 by norm_num, digits_mod]
    have := digits_beVal_suffix [C c8, C c9] [C c10, C c11, C c12, C c13, C c14, C c15]
    simpa using this
  rw [g1, g2, g3, g4, g5]
  have e1 := byteText_ofNat [c0, c1, c2, c3]
  have e2 := byteText_ofNat [c4, c5]
  have e3 := byteText_ofNat [c6, c7]
  have e4 := byteText_ofNat [c8, c9]
  have e5 := byteText_ofNat [c10, c11, c12, c13, c14, c15]
  simp only [List.map_cons, List.map_nil] at e1 e2 e3 e4 e5
  rw [e1, e2, e3, e4, e5]
  simp [List.intercalate, List.flatMap_cons]

theorem pair_of_post {a : Std.Array U8 2#usize} {b h l : U8}
    (ha : absChars a.val = Hex.digits true 2 b.val) (hh : h = a.val[0]'(by simp)) (hl : l = a.val[1]'(by simp)) :
    D b = [Char.ofNat h.val, Char.ofNat l.val] := by
  have hlen : a.val.length = 2 := by simp
  obtain ⟨x, y, hxy⟩ : ∃ x y, a.val = [x, y] := by
    match a.val, hlen with
    | [x, y], _ => exact ⟨x, y, rfl⟩
  simp only [hxy, List.getElem_cons_zero, List.getElem_cons_succ] at hh hl
  rw [D, ← ha, hxy, hh, hl]; rfl

theorem hyphen_char : Char.ofNat (45#u8 : U8).val = '-' := by decide

attribute [local step] encode_byte_lower_spec in
theorem to_hyphenated_spec (u : uuid.UUID) :
    uuid.UUID.impl.to_hyphenated u ⦃ r => String.ofList (absChars r.val) = (absUuid u).text ⦄ := by
  obtain ⟨c0, c1, c2, c3, c4, c5, c6, c7, c8, c9, c10, c11, c12, c13, c14, c15, hb⟩ :=
    list16 u.bytes.val (by simp)
  rw [text_bytes u c0 c1 c2 c3 c4 c5 c6 c7 c8 c9 c10 c11 c12 c13 c14 c15 hb]
  unfold uuid.UUID.impl.to_hyphenated
  step*
  simp only [hb, List.getElem_cons_zero, List.getElem_cons_succ] at b0_post b1_post b2_post b3_post b4_post b5_post b6_post b7_post b8_post b9_post b10_post b11_post b12_post b13_post b14_post b15_post
  subst b0_post b1_post b2_post b3_post b4_post b5_post b6_post b7_post b8_post b9_post b10_post b11_post b12_post b13_post b14_post b15_post
  rw [pair_of_post a_post h0_post l0_post, pair_of_post a1_post h1_post l1_post,
    pair_of_post a2_post h2_post l2_post, pair_of_post a3_post h3_post l3_post,
    pair_of_post a4_post h4_post l4_post, pair_of_post a5_post h5_post l5_post,
    pair_of_post a6_post h6_post l6_post, pair_of_post a7_post h7_post l7_post,
    pair_of_post a8_post h8_post l8_post, pair_of_post a9_post h9_post l9_post,
    pair_of_post a10_post h10_post l10_post, pair_of_post a11_post h11_post l11_post,
    pair_of_post a12_post h12_post l12_post, pair_of_post a13_post h13_post l13_post,
    pair_of_post a14_post h14_post l14_post, pair_of_post a15_post h15_post l15_post]
  simp [absChars, Array.make_val]

/-! ## Reading RFC 9562 text -/

/-- A Rust `Result<UUID, UuidError>` as the spec's `Option UUID`. -/
def okUuid : core.result.Result uuid.UUID uuid.UuidError → Option UUID
  | .Ok u => some (absUuid u)
  | .Err _ => none

/-- The exact refusal of `parse_hyphenated`: the first failing check in order. -/
def textError (l : List Char) : Option uuid.UuidError :=
  if l.length ≠ 36 then some .InvalidLength
  else if ¬ (l[8]? = some '-' ∧ l[13]? = some '-' ∧ l[18]? = some '-' ∧ l[23]? = some '-') then
    some .MisplacedHyphen
  else if posParse l = none then some .InvalidDigit else none

theorem hexFold_from (a : Nat) : ∀ (y : List Char),
    y.foldl (fun n c => 16 * n + Hex.value c) a = a * 16 ^ y.length + y.foldl (fun n c => 16 * n + Hex.value c) 0
  | [] => by simp
  | c :: cs => by
    simp only [List.foldl_cons, List.length_cons]
    rw [hexFold_from (16 * a + Hex.value c) cs, hexFold_from (16 * 0 + Hex.value c) cs, Nat.pow_succ]
    ring

theorem read?_split (x y : List Char) (hx : x.length = 4) (hy : y.length = 8) :
    Hex.read? 12 (x ++ y) = (Hex.read? 4 x).bind fun p => (Hex.read? 8 y).map fun q => p * 2 ^ 32 + q := by
  unfold Hex.read?
  simp only [List.length_append, hx, hy, List.all_append]
  by_cases ha : x.all Char.isHexDigit = true
  · by_cases hb : y.all Char.isHexDigit = true
    · simp only [ha, hb, Bool.and_self, and_self, show 0 < 12 by omega, show 0 < 4 by omega,
        show 0 < 8 by omega, le_refl, ↓reduceIte, Option.bind_some, Option.map_some, List.foldl_append]
      rw [hexFold_from _ y, hy]; norm_num
    · simp [ha, hb]
  · simp [ha]

theorem subl_split (l : List Char) : subl l 24 36 = subl l 24 28 ++ subl l 28 36 := by
  simp only [subl, show 36 - 24 = 4 + 8 by rfl, List.take_add, List.drop_drop]

theorem hyphen_ofNat : ∀ n < 256, (Char.ofNat n = '-') = (n = 45) := by
  intro n hn
  have hval : (Char.ofNat n).toNat = n := by
    change (Char.ofNat n).val.toNat = n
    simp [Char.ofNat, Nat.isValidChar, show n < 0xd800 by omega]
  exact propext ⟨fun h => by rw [← hval, h]; rfl, fun h => by subst h; rfl⟩

theorem hyphen_at_spec (text : Slice U8) (i : Usize) :
    uuid.hyphen_at text i ⦃ b => b = decide ((absChars text.val)[i.val]? = some '-') ⦄ := by
  unfold uuid.hyphen_at
  simp only [core.slice.Slice.get,
    core.slice.index.Usize.get, bind_ok, Slice.getElem?_Usize_eq]
  cases hx : text.val[i.val]? with
  | none =>
    simp only [WP.spec_ok, absChars, List.getElem?_map, hx, Option.map_none]
    simp
  | some x =>
    simp only [absChars, List.getElem?_map, hx, Option.map_some, Option.some.injEq]
    have hxb : x.val < 256 := by scalar_tac
    simp only [hyphen_ofNat x.val hxb]
    split
    · simp only [WP.spec_ok]
      have : (45#8#uscalar : U8).val = 45 := rfl
      simp [this]
    · rename_i h45
      have : x.val ≠ 45 := by
        intro h; apply h45; exact UScalar.eq_of_val_eq (by rw [h]; rfl)
      simp [this]

theorem absChars_subl (text : Slice U8) (i j : Nat) :
    absChars (text.val.slice i j) = subl (absChars text.val) i j := by
  simp [absChars, subl, List.slice, List.map_take, List.map_drop]

theorem get_range (text : Slice U8) (i j : Usize) (h1 : i.val ≤ j.val) (h2 : j.val ≤ text.length) :
    ∃ sl, core.slice.Slice.get (core.slice.index.SliceIndexRangeUsizeSlice U8) text
      { start := i, «end» := j } = ok (some sl) ∧ sl.val = text.val.slice i.val j.val := by
  simp only [core.slice.Slice.get,
    core.slice.index.SliceIndexRangeUsizeSlice.get]
  have hc : i ≤ j ∧ j ≤ Slice.length text := ⟨by scalar_tac, by scalar_tac⟩
  simp only [hc, and_self, ↓reduceIte]
  exact ⟨_, rfl, Slice.from_val _ _⟩


theorem parse_hyphenated_pos_spec (text : Slice U8) :
    uuid.UUID.impl.parse_hyphenated text ⦃ r => okUuid r = posParse (absChars text.val) ∧
      errValue r = textError (absChars text.val) ⦄ := by
  unfold uuid.UUID.impl.parse_hyphenated
  have htl : uuid.TEXT_LEN = 36#usize := by unfold uuid.TEXT_LEN; rfl
  rw [htl]
  have hlen : (absChars text.val).length = text.length := by simp [absChars, Slice.length]
  by_cases h36 : text.length = 36
  · have hc : ¬ (Slice.len text != 36#usize) = true := by
      simp only [bne_iff_ne, ne_eq, not_not]; apply UScalar.eq_of_val_eq; simpa using h36
    simp only [hc, Bool.false_eq_true, ↓reduceIte]
    have hneg : ∀ k : Nat, (absChars text.val)[k]? ≠ some '-' → k = 8 ∨ k = 13 ∨ k = 18 ∨ k = 23 →
        posParse (absChars text.val) = none ∧ textError (absChars text.val) = some .MisplacedHyphen := by
      intro k hk hk'
      have : ¬ ((absChars text.val)[8]? = some '-' ∧ (absChars text.val)[13]? = some '-' ∧
          (absChars text.val)[18]? = some '-' ∧ (absChars text.val)[23]? = some '-') := by
        rcases hk' with rfl | rfl | rfl | rfl <;> tauto
      refine ⟨?_, ?_⟩
      · unfold posParse posOK
        simp only [this, and_false, ↓reduceIte]
      · unfold textError
        simp only [hlen, h36, ne_eq, not_true_eq_false, ↓reduceIte, this, not_false_eq_true]
    step with hyphen_at_spec as ⟨b8, hb8⟩
    split
    · rename_i hd8
      step with hyphen_at_spec as ⟨b13, hb13⟩
      split
      · rename_i hd13
        step with hyphen_at_spec as ⟨b18, hb18⟩
        split
        · rename_i hd18
          step with hyphen_at_spec as ⟨b23, hb23⟩
          split
          · rename_i hd23
            have p8 : (absChars text.val)[8]? = some '-' := by simpa [hd8] using hb8
            have p13 : (absChars text.val)[13]? = some '-' := by simpa [hd13] using hb13
            have p18 : (absChars text.val)[18]? = some '-' := by simpa [hd18] using hb18
            have p23 : (absChars text.val)[23]? = some '-' := by simpa [hd23] using hb23
            have hok : posOK (absChars text.val) := ⟨by rw [hlen, h36], p8, p13, p18, p23⟩
            have h36' : text.val.length = 36 := h36
            obtain ⟨sa, ga, va⟩ := get_range text 0#usize 8#usize (by simp) (by simp; omega)
            obtain ⟨sb, gb, vb⟩ := get_range text 9#usize 13#usize (by simp) (by simp; omega)
            obtain ⟨sc, gc, vc⟩ := get_range text 14#usize 18#usize (by simp) (by simp; omega)
            obtain ⟨sd, gd, vd⟩ := get_range text 19#usize 23#usize (by simp) (by simp; omega)
            obtain ⟨se, ge, ve⟩ := get_range text 24#usize 28#usize (by simp) (by simp; omega)
            obtain ⟨sf, gf, vf⟩ := get_range text 28#usize 36#usize (by simp) (by simp; omega)
            rw [ga, gb, gc, gd, ge, gf]
            simp only [bind_ok]
            step with decode_u32_spec sa as ⟨oa, hoa, _⟩
            step with decode_u16_spec sb as ⟨ob, hob, _⟩
            step with decode_u16_spec sc as ⟨oc, hoc, _⟩
            step with decode_u16_spec sd as ⟨od, hod, _⟩
            step with decode_u16_spec se as ⟨oe, hoe, _⟩
            step with decode_u32_spec sf as ⟨of, hof, _⟩
            rw [va, absChars_subl] at hoa
            rw [vb, absChars_subl] at hob
            rw [vc, absChars_subl] at hoc
            rw [vd, absChars_subl] at hod
            rw [ve, absChars_subl] at hoe
            rw [vf, absChars_subl] at hof
            simp only [show (0#usize : Usize).val = 0 from rfl, show (8#usize : Usize).val = 8 from rfl, show (9#usize : Usize).val = 9 from rfl, show (13#usize : Usize).val = 13 from rfl, show (14#usize : Usize).val = 14 from rfl, show (18#usize : Usize).val = 18 from rfl, show (19#usize : Usize).val = 19 from rfl, show (23#usize : Usize).val = 23 from rfl, show (24#usize : Usize).val = 24 from rfl, show (28#usize : Usize).val = 28 from rfl, show (36#usize : Usize).val = 36 from rfl] at hoa hob hoc hod hoe hof
            have hpos : posParse (absChars text.val) = combine (subl (absChars text.val) 0 8)
                (subl (absChars text.val) 9 13) (subl (absChars text.val) 14 18)
                (subl (absChars text.val) 19 23) (subl (absChars text.val) 24 28 ++ subl (absChars text.val) 28 36) := by
              unfold posParse; simp only [hok, ↓reduceIte, subl_split]
            have herr : textError (absChars text.val) =
                if posParse (absChars text.val) = none then some .InvalidDigit else none := by
              unfold textError
              simp only [hlen, h36, ne_eq, not_true_eq_false, ↓reduceIte, p8, p13, p18, p23, and_self,
                not_true_eq_false]
            rw [herr, hpos]
            have hl4 : (subl (absChars text.val) 24 28).length = 4 := by simp [subl]; omega
            have hl8 : (subl (absChars text.val) 28 36).length = 8 := by simp [subl]; omega
            simp only [combine, read?_split _ _ hl4 hl8]
            cases oa with
            | Err _ => simp only [okValue_err, Option.map_none] at hoa; simp [← hoa, okUuid]
            | Ok a =>
            cases ob with
            | Err _ => simp only [okValue_err, Option.map_none] at hob; simp [← hob, okUuid]
            | Ok b =>
            cases oc with
            | Err _ => simp only [okValue_err, Option.map_none] at hoc; simp [← hoc, okUuid]
            | Ok c =>
            cases od with
            | Err _ => simp only [okValue_err, Option.map_none] at hod; simp [← hod, okUuid]
            | Ok d =>
            cases oe with
            | Err _ => simp only [okValue_err, Option.map_none] at hoe; simp [← hoe, okUuid]
            | Ok e =>
            cases of with
            | Err _ => simp only [okValue_err, Option.map_none] at hof; simp [← hof, okUuid]
            | Ok f =>
            simp only [okValue_ok, Option.map_some] at hoa hob hoc hod hoe hof
            rw [← hoa, ← hob, ← hoc, ← hod, ← hoe, ← hof]
            simp only [Option.bind_some, Option.map_some]
            have ha32 : a.val < 2 ^ 32 := by scalar_tac
            have hb16 : b.val < 2 ^ 16 := by scalar_tac
            have hc16 : c.val < 2 ^ 16 := by scalar_tac
            have hd16 : d.val < 2 ^ 16 := by scalar_tac
            have he16 : e.val < 2 ^ 16 := by scalar_tac
            have hf32 : f.val < 2 ^ 32 := by scalar_tac
            step*
            have v1 : i1.val = a.val := by rw [i1_post]; simp
            have v3 : i3.val = b.val := by rw [i3_post]; simp
            have v6 : i6.val = c.val := by rw [i6_post]; simp
            have v7 : i7.val = d.val := by rw [i7_post]; simp
            have v9 : i9.val = e.val := by rw [i9_post]; simp
            have v12 : i12.val = f.val := by rw [i12_post]; simp
            have v2 : i2.val = 2 ^ 32 * a.val := by
              rw [i2_post, v1, Nat.shiftLeft_eq, u64_size, Nat.mod_eq_of_lt (by omega)]; ring
            have v4 : i4.val = b.val * 2 ^ 16 := by
              rw [i4_post, v3, Nat.shiftLeft_eq, u64_size, Nat.mod_eq_of_lt (by omega)]
            have v8 : i8.val = 2 ^ 48 * d.val := by
              rw [i8_post, v7, Nat.shiftLeft_eq, u64_size, Nat.mod_eq_of_lt (by omega)]; ring
            have v10 : i10.val = e.val * 2 ^ 32 := by
              rw [i10_post, v9, Nat.shiftLeft_eq, u64_size, Nat.mod_eq_of_lt (by omega)]
            have v5 : i5.val = 2 ^ 16 * (2 ^ 16 * a.val + b.val) := by
              rw [i5_post, UScalar.val_or, v2, v4, ← Nat.two_pow_add_eq_or_of_lt (by omega)]; ring
            have vm : msb.val = a.val * 2 ^ 32 + b.val * 65536 + c.val := by
              rw [msb_post, UScalar.val_or, v5, v6, ← Nat.two_pow_add_eq_or_of_lt hc16]; ring
            have v11 : i11.val = 2 ^ 32 * (2 ^ 16 * d.val + e.val) := by
              rw [i11_post, UScalar.val_or, v8, v10, ← Nat.two_pow_add_eq_or_of_lt (by omega)]; ring
            have vl : lsb.val = d.val * 2 ^ 48 + (e.val * 2 ^ 32 + f.val) := by
              rw [lsb_post, UScalar.val_or, v11, v12, ← Nat.two_pow_add_eq_or_of_lt hf32]; ring
            step with from_words_spec as ⟨u, hu⟩
            simp only [okUuid, hu, absWords, Option.some.injEq, reduceCtorEq, ↓reduceIte, errValue_ok,
              and_true, UUID.mk.injEq]
            constructor <;> apply Fin.ext <;> simp only [Fin.val_ofNat] <;>
              [rw [vm, Nat.mod_eq_of_lt (by omega)]; rw [vl, Nat.mod_eq_of_lt (by omega)]]
          · rename_i hd23
            obtain ⟨h1, h2⟩ := hneg 23 (by simpa [hd23] using hb23) (by omega)
            simp [h1, h2, okUuid]
        · rename_i hd18
          obtain ⟨h1, h2⟩ := hneg 18 (by simpa [hd18] using hb18) (by omega)
          simp [h1, h2, okUuid]
      · rename_i hd13
        obtain ⟨h1, h2⟩ := hneg 13 (by simpa [hd13] using hb13) (by omega)
        simp [h1, h2, okUuid]
    · rename_i hd8
      obtain ⟨h1, h2⟩ := hneg 8 (by simpa [hd8] using hb8) (by omega)
      simp [h1, h2, okUuid]
  · have hc : (Slice.len text != 36#usize) = true := by
      simp only [bne_iff_ne, ne_eq]; intro h; apply h36
      have := congrArg UScalar.val h; simpa using this
    simp only [hc, ↓reduceIte, WP.spec_ok, okUuid, errValue_err]
    unfold posParse posOK textError
    simp [hlen, h36]


/-- `parse_hyphenated` is the frozen `UUID.parse?` on the same text (each byte read as the
character with that code), refusing with the first failing check. -/
theorem parse_hyphenated_spec (text : Slice U8) :
    uuid.UUID.impl.parse_hyphenated text ⦃ r =>
      okUuid r = UUID.parse? (String.ofList (absChars text.val)) ∧
      errValue r = textError (absChars text.val) ⦄ := by
  rw [parse?_eq_posParse]
  exact parse_hyphenated_pos_spec text

/-- The exact refusal of `parse_uprotocol`: a text refusal, then the version, then the variant. -/
def uprotocolError (l : List Char) : Option uuid.UuidError :=
  match textError l, UUID.parse? (String.ofList l) with
  | some e, _ => some e
  | none, some x => if x.version ≠ 7 then some .WrongVersion
      else if x.variant ≠ 0b10 then some .WrongVariant else none
  | none, none => none

/-- `parse_uprotocol` is `UUID.parse?` filtered by `UUID.isV7`. -/
theorem parse_uprotocol_spec (text : Slice U8) :
    uuid.UUID.impl.parse_uprotocol text ⦃ r =>
      okUuid r = (UUID.parse? (String.ofList (absChars text.val))).filter UUID.isV7 ∧
      errValue r = uprotocolError (absChars text.val) ⦄ := by
  unfold uuid.UUID.impl.parse_uprotocol
  step with parse_hyphenated_spec as ⟨r, hr, he⟩
  unfold uprotocolError
  rw [← hr, ← he]
  cases r with
  | Err e => simp [okUuid]
  | Ok id =>
    simp only
    step with version_spec as ⟨v, hv⟩
    simp only [okUuid, errValue_ok, Option.filter, UUID.isV7] at *
    split
    · rename_i h7
      have : ¬ (absUuid id).version = 7 := by
        rw [← hv]; intro h; simp only [bne_iff_ne, ne_eq] at h7; apply h7
        apply UScalar.eq_of_val_eq; simpa using h
      simp [this]
    · rename_i h7
      have h7' : (absUuid id).version = 7 := by
        rw [← hv]; simp only [bne_iff_ne, ne_eq, not_not] at h7; rw [h7]; rfl
      step with variant_spec as ⟨w, hw⟩
      split
      · rename_i h2
        have : ¬ (absUuid id).variant = 2 := by
          rw [← hw]; intro h; simp only [bne_iff_ne, ne_eq] at h2; apply h2
          apply UScalar.eq_of_val_eq; simpa using h
        simp [h7', this]
      · rename_i h2
        have : (absUuid id).variant = 2 := by
          rw [← hw]; simp only [bne_iff_ne, ne_eq, not_not] at h2; rw [h2]; rfl
        simp [h7', this]

/-- `FromStr::from_str` is `parse_hyphenated` on the text's UTF-8 bytes. -/
theorem from_str_spec (s : Str) :
    uuid.UUID.Insts.CoreStrTraitsFromStrUuidError.from_str s ⦃ r =>
      okUuid r = UUID.parse? (String.ofList (absChars s.val)) ∧
      errValue r = textError (absChars s.val) ⦄ := by
  unfold uuid.UUID.Insts.CoreStrTraitsFromStrUuidError.from_str
  step with str_as_bytes_spec as ⟨b, hb⟩
  subst hb
  exact parse_hyphenated_spec _

/-! ## `UuidError` -/

theorem uuid_error_clone_spec (x : uuid.UuidError) :
    uuid.UuidError.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  simp [uuid.UuidError.Insts.CoreCloneClone.clone]

theorem uuid_error_eq_spec (a b : uuid.UuidError) :
    uuid.UuidError.Insts.CoreCmpPartialEqUuidError.eq a b ⦃ r => (r = true ↔ a = b) ⦄ := by
  cases a <;> cases b <;> simp [uuid.UuidError.Insts.CoreCmpPartialEqUuidError.eq]

theorem uuid_error_refusal_code_spec (e : uuid.UuidError) :
    uuid.UuidError.impl.refusal_code e =
      ok (match e with
          | .InvalidLength | .MisplacedHyphen | .InvalidDigit | .WrongVersion | .WrongVariant =>
              status.RefusalCode.impl.INVALID_ARGUMENT
          | .OutOfRange => status.RefusalCode.impl.OUT_OF_RANGE
          | .StaleRevision => status.RefusalCode.impl.ABORTED
          | .ClockRollback => status.RefusalCode.impl.FAILED_PRECONDITION
          | .CounterExhausted => status.RefusalCode.impl.RESOURCE_EXHAUSTED) := by
  cases e <;> rfl

theorem uuid_error_to_status_code_spec (e : uuid.UuidError) :
    uuid.UuidError.impl.to_status_code e =
      ok (match e with
          | .InvalidLength | .MisplacedHyphen | .InvalidDigit | .WrongVersion | .WrongVariant => ⟨3#i32⟩
          | .OutOfRange => ⟨11#i32⟩
          | .StaleRevision => ⟨10#i32⟩
          | .ClockRollback => ⟨9#i32⟩
          | .CounterExhausted => ⟨8#i32⟩) := by
  cases e <;>
    simp [uuid.UuidError.impl.to_status_code, uuid.UuidError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code, status.UStatusCode.impl.from_code,
      status.UCode.impl.to_i32, status.RefusalCode.impl.INVALID_ARGUMENT,
      status.RefusalCode.impl.OUT_OF_RANGE, status.RefusalCode.impl.ABORTED,
      status.RefusalCode.impl.FAILED_PRECONDITION, status.RefusalCode.impl.RESOURCE_EXHAUSTED]

/-! ## `NIL`, `as_bytes`, `from_u128`, `encode_hyphenated_into`, and array parsers -/

theorem uuid_nil_spec :
    uuid.UUID.impl.NIL = ⟨Array.repeat 16#usize 0#u8⟩ ∧ absUuid uuid.UUID.impl.NIL = ⟨0, 0⟩ := by
  refine ⟨by simp [uuid.UUID.impl.NIL], ?_⟩
  simp [uuid.UUID.impl.NIL, absUuid, beVal, Array.repeat]
  decide

theorem uuid_as_bytes_spec (u : uuid.UUID) :
    uuid.UUID.impl.as_bytes u = ok u.bytes := rfl

theorem uuid_from_u128_spec (v : U128) :
    uuid.UUID.impl.from_u128 v = ok ⟨core.num.U128.to_be_bytes v⟩ := by
  simp [uuid.UUID.impl.from_u128, lift]

theorem uuid_encode_hyphenated_into_spec (u : uuid.UUID) (out : Slice U8) :
    ∃ r out', uuid.UUID.impl.encode_hyphenated_into u out = ok (r, out') ∧
      (out.val.length < 36 → r = .Err .OutputTooSmall ∧ out' = out) ∧
      (36 ≤ out.val.length →
        ∃ text, uuid.UUID.impl.to_hyphenated u = ok text ∧
          String.ofList (absChars text.val) = (absUuid u).text ∧
          r = .Ok uuid.TEXT_LEN ∧ out'.val = overwrite out.val text.val 0) := by
  unfold uuid.UUID.impl.encode_hyphenated_into
  have htl : uuid.TEXT_LEN = 36#usize := by unfold uuid.TEXT_LEN; rfl
  have hlen : (Slice.len out).val = out.val.length := Slice.len_val out
  by_cases hlt : Slice.len out < uuid.TEXT_LEN
  · have hlt' : out.val.length < 36 := by rw [htl] at hlt; scalar_tac
    exact ⟨.Err .OutputTooSmall, out, by simp [hlt], fun _ => ⟨rfl, rfl⟩, fun h => by omega⟩
  · have hge' : 36 ≤ out.val.length := by rw [htl] at hlt; scalar_tac
    obtain ⟨text, htext, hstr⟩ := ok_of_spec (to_hyphenated_spec u)
    obtain ⟨⟨b, out1⟩, hcp, hcpp⟩ := copy_into_spec out 0#usize (Array.to_slice text)
    have hfit : (0#usize).val + (Array.to_slice text).val.length ≤ out.val.length := by
      simp [Array.to_slice]; omega
    simp only [hfit, ↓reduceIte] at hcpp
    obtain ⟨rfl, hout1⟩ := hcpp
    refine ⟨.Ok uuid.TEXT_LEN, out1, by simp [hlt, htext, lift, hcp],
      fun h => by omega, fun _ => ⟨text, htext, hstr, rfl, by simpa [Array.to_slice] using hout1⟩⟩

private theorem array_index_u8_eq {n : Usize} (v : Array U8 n) (i : Usize) (k : Nat)
    (hi : i.val = k) (h : k < n.val) :
    Array.index_usize v i = ok (v.val[k]'(by rw [v.property]; exact h)) := by
  subst hi
  obtain ⟨x, hx, rfl⟩ := ok_of_spec (Array.index_usize_spec v i (by simpa [v.property] using h))
  exact hx

private theorem read?_append (wa wb : Nat) (x y : List Char)
    (hx : x.length = wa) (hy : y.length = wb) (hwa : 0 < wa) (hwb : 0 < wb) :
    Hex.read? (wa + wb) (x ++ y) =
      (Hex.read? wa x).bind fun p => (Hex.read? wb y).map fun q => p * 16 ^ wb + q := by
  unfold Hex.read?
  simp only [List.length_append, hx, hy, List.all_append]
  by_cases ha : x.all Char.isHexDigit = true
  · by_cases hb : y.all Char.isHexDigit = true
    · simp only [ha, hb, Bool.and_self, and_self, hwa, hwb, show 0 < wa + wb by omega,
        le_refl, ↓reduceIte, Option.bind_some, Option.map_some, List.foldl_append]
      rw [hexFold_from _ y, hy]
    · simp [ha, hb]
  · simp [ha]

private theorem beVal_u8_pair (a b : U8) :
    beVal [UInt8.ofNat a.val, UInt8.ofNat b.val] = a.val * 256 + b.val := by
  have ha : a.val < 256 := by scalar_tac
  have hb : b.val < 256 := by scalar_tac
  simp only [beVal, List.reverse_cons, List.reverse_nil, List.nil_append, List.cons_append,
    leVal, UInt8.toNat_ofNat', Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb]
  ring

private theorem beVal_u8_quad (a b c d : U8) :
    beVal [UInt8.ofNat a.val, UInt8.ofNat b.val, UInt8.ofNat c.val, UInt8.ofNat d.val] =
      (a.val * 256 + b.val) * 65536 + (c.val * 256 + d.val) := by
  have hsplit : [UInt8.ofNat a.val, UInt8.ofNat b.val, UInt8.ofNat c.val, UInt8.ofNat d.val] =
      [UInt8.ofNat a.val, UInt8.ofNat b.val] ++ [UInt8.ofNat c.val, UInt8.ofNat d.val] := rfl
  rw [hsplit, beVal_append, beVal_u8_pair, beVal_u8_pair]
  simp only [List.length_cons, List.length_nil]
  ring

theorem decode_hex_quad_spec (digits : Array U8 8#usize) :
    ∃ r, uuid.decode_hex_quad digits = ok r ∧
      match r with
      | .Err e =>
        e = .InvalidDigit ∧
        Hex.read? 8 (absChars digits.val) = none ∧
        (Hex.read? 4 (absChars (digits.val.take 4)) = none ∨
          Hex.read? 4 (absChars (digits.val.drop 4)) = none)
      | .Ok out =>
        Hex.read? 4 (absChars (digits.val.take 4)) = some (beVal ((absArr out).take 2)) ∧
        Hex.read? 4 (absChars (digits.val.drop 4)) = some (beVal ((absArr out).drop 2)) ∧
        Hex.read? 8 (absChars digits.val) = some (beVal (absArr out)) := by
  obtain ⟨d0, d1, d2, d3, d4, d5, d6, d7, hdig⟩ := list8 digits.val (by simp)
  have hpair0 : absChars (Array.make 2#usize [d0, d1]).val = [Char.ofNat d0.val, Char.ofNat d1.val] := by
    simp [absChars, Array.make_val]
  have hpair1 : absChars (Array.make 2#usize [d2, d3]).val = [Char.ofNat d2.val, Char.ofNat d3.val] := by
    simp [absChars, Array.make_val]
  have hpair2 : absChars (Array.make 2#usize [d4, d5]).val = [Char.ofNat d4.val, Char.ofNat d5.val] := by
    simp [absChars, Array.make_val]
  have hpair3 : absChars (Array.make 2#usize [d6, d7]).val = [Char.ofNat d6.val, Char.ofNat d7.val] := by
    simp [absChars, Array.make_val]
  have hread4a : Hex.read? 4 (absChars (digits.val.take 4)) =
      (Hex.read? 2 [Char.ofNat d0.val, Char.ofNat d1.val]).bind fun p =>
        (Hex.read? 2 [Char.ofNat d2.val, Char.ofNat d3.val]).map fun q => p * 256 + q := by
    have ht : absChars (digits.val.take 4) =
        [Char.ofNat d0.val, Char.ofNat d1.val] ++ [Char.ofNat d2.val, Char.ofNat d3.val] := by
      simp [absChars, hdig]
    have h := read?_append 2 2 [Char.ofNat d0.val, Char.ofNat d1.val]
      [Char.ofNat d2.val, Char.ofNat d3.val] rfl rfl (by decide) (by decide)
    simpa [ht] using h
  have hread4b : Hex.read? 4 (absChars (digits.val.drop 4)) =
      (Hex.read? 2 [Char.ofNat d4.val, Char.ofNat d5.val]).bind fun p =>
        (Hex.read? 2 [Char.ofNat d6.val, Char.ofNat d7.val]).map fun q => p * 256 + q := by
    have hd : absChars (digits.val.drop 4) =
        [Char.ofNat d4.val, Char.ofNat d5.val] ++ [Char.ofNat d6.val, Char.ofNat d7.val] := by
      simp [absChars, hdig]
    have h := read?_append 2 2 [Char.ofNat d4.val, Char.ofNat d5.val]
      [Char.ofNat d6.val, Char.ofNat d7.val] rfl rfl (by decide) (by decide)
    simpa [hd] using h
  have hread8 : Hex.read? 8 (absChars digits.val) =
      (Hex.read? 4 (absChars (digits.val.take 4))).bind fun p =>
        (Hex.read? 4 (absChars (digits.val.drop 4))).map fun q => p * 65536 + q := by
    have hs : absChars digits.val = absChars (digits.val.take 4) ++ absChars (digits.val.drop 4) := by
      simp [absChars, hdig]
    have hl1 : (absChars (digits.val.take 4)).length = 4 := by simp [absChars, hdig]
    have hl2 : (absChars (digits.val.drop 4)).length = 4 := by simp [absChars, hdig]
    have h := read?_append 4 4 (absChars (digits.val.take 4)) (absChars (digits.val.drop 4))
      hl1 hl2 (by decide) (by decide)
    simpa [hs] using h
  obtain ⟨r0, hr0, hv0, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [d0, d1]))
  obtain ⟨r1, hr1, hv1, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [d2, d3]))
  obtain ⟨r2, hr2, hv2, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [d4, d5]))
  obtain ⟨r3, hr3, hv3, _⟩ := ok_of_spec (decode_byte_spec (Array.make 2#usize [d6, d7]))
  rw [hpair0] at hv0; rw [hpair1] at hv1; rw [hpair2] at hv2; rw [hpair3] at hv3
  have hidx0 : Array.index_usize digits 0#usize = ok d0 := by
    simpa [hdig] using array_index_u8_eq digits 0#usize 0 rfl (by scalar_tac)
  have hidx1 : Array.index_usize digits 1#usize = ok d1 := by
    simpa [hdig] using array_index_u8_eq digits 1#usize 1 rfl (by scalar_tac)
  have hidx2 : Array.index_usize digits 2#usize = ok d2 := by
    simpa [hdig] using array_index_u8_eq digits 2#usize 2 rfl (by scalar_tac)
  have hidx3 : Array.index_usize digits 3#usize = ok d3 := by
    simpa [hdig] using array_index_u8_eq digits 3#usize 3 rfl (by scalar_tac)
  have hidx4 : Array.index_usize digits 4#usize = ok d4 := by
    simpa [hdig] using array_index_u8_eq digits 4#usize 4 rfl (by scalar_tac)
  have hidx5 : Array.index_usize digits 5#usize = ok d5 := by
    simpa [hdig] using array_index_u8_eq digits 5#usize 5 rfl (by scalar_tac)
  have hidx6 : Array.index_usize digits 6#usize = ok d6 := by
    simpa [hdig] using array_index_u8_eq digits 6#usize 6 rfl (by scalar_tac)
  have hidx7 : Array.index_usize digits 7#usize = ok d7 := by
    simpa [hdig] using array_index_u8_eq digits 7#usize 7 rfl (by scalar_tac)
  cases r0 with
  | Err _ =>
    simp only [okValue_err, Option.map_none] at hv0
    refine ⟨.Err .InvalidDigit, ?_, rfl, ?_, Or.inl (by simp [hread4a, ← hv0])⟩
    · unfold uuid.decode_hex_quad; simp only [hidx0, hidx1, hidx2, hidx3, hidx4, hidx5, hidx6, hidx7, bind_ok, hr0]
    · simp [hread8, hread4a, ← hv0]
  | Ok b0 =>
    simp only [okValue_ok, Option.map_some] at hv0
    cases r1 with
    | Err _ =>
      simp only [okValue_err, Option.map_none] at hv1
      refine ⟨.Err .InvalidDigit, ?_, rfl, ?_, Or.inl (by simp [hread4a, ← hv0, ← hv1])⟩
      · unfold uuid.decode_hex_quad; simp only [hidx0, hidx1, hidx2, hidx3, hidx4, hidx5, hidx6, hidx7, bind_ok, hr0, hr1]
      · simp [hread8, hread4a, ← hv0, ← hv1]
    | Ok b1 =>
      simp only [okValue_ok, Option.map_some] at hv1
      cases r2 with
      | Err _ =>
        simp only [okValue_err, Option.map_none] at hv2
        refine ⟨.Err .InvalidDigit, ?_, rfl, ?_, Or.inr (by simp [hread4b, ← hv2])⟩
        · unfold uuid.decode_hex_quad; simp only [hidx0, hidx1, hidx2, hidx3, hidx4, hidx5, hidx6, hidx7, bind_ok, hr0, hr1, hr2]
        · simp [hread8, hread4a, hread4b, ← hv0, ← hv1, ← hv2]
      | Ok b2 =>
        simp only [okValue_ok, Option.map_some] at hv2
        cases r3 with
        | Err _ =>
          simp only [okValue_err, Option.map_none] at hv3
          refine ⟨.Err .InvalidDigit, ?_, rfl, ?_, Or.inr (by simp [hread4b, ← hv2, ← hv3])⟩
          · unfold uuid.decode_hex_quad; simp only [hidx0, hidx1, hidx2, hidx3, hidx4, hidx5, hidx6, hidx7, bind_ok, hr0, hr1, hr2, hr3]
          · simp [hread8, hread4a, hread4b, ← hv0, ← hv1, ← hv2, ← hv3]
        | Ok b3 =>
          simp only [okValue_ok, Option.map_some] at hv3
          refine ⟨.Ok (Array.make 4#usize [b0, b1, b2, b3]), ?_, ?_, ?_, ?_⟩
          · unfold uuid.decode_hex_quad; simp only [hidx0, hidx1, hidx2, hidx3, hidx4, hidx5, hidx6, hidx7, bind_ok, hr0, hr1, hr2, hr3]
          · simp [hread4a, ← hv0, ← hv1, absArr, Array.make_val, beVal_u8_pair]
          · simp [hread4b, ← hv2, ← hv3, absArr, Array.make_val, beVal_u8_pair]
          · simp [hread8, hread4a, hread4b, ← hv0, ← hv1, ← hv2, ← hv3, absArr, Array.make_val, beVal_u8_quad]

private theorem subl_eq_absChars (l : List U8) (i j : Nat) :
    subl (absChars l) i j = absChars ((l.drop i).take (j - i)) := by
  simp [subl, absChars, List.map_take, List.map_drop]

private theorem list_drop_take_4 (l : List U8) (i : Nat) (hi : i + 4 ≤ l.length) :
    (l.drop i).take 4 =
      [l[i]'(by omega), l[i + 1]'(by omega), l[i + 2]'(by omega), l[i + 3]'(by omega)] := by
  apply List.ext_getElem
  · simp; omega
  · intro k hk1 hk2
    simp only [List.length_take, List.length_drop] at hk1
    rcases k with _ | _ | _ | _ | k
    · simp
    · simp
    · simp
    · simp
    · simp at hk2; omega

private theorem list_drop_take_8 (l : List U8) (i : Nat) (hi : i + 8 ≤ l.length) :
    (l.drop i).take 8 =
      [l[i]'(by omega), l[i + 1]'(by omega), l[i + 2]'(by omega), l[i + 3]'(by omega),
       l[i + 4]'(by omega), l[i + 5]'(by omega), l[i + 6]'(by omega), l[i + 7]'(by omega)] := by
  apply List.ext_getElem
  · simp; omega
  · intro k hk1 hk2
    simp only [List.length_take, List.length_drop] at hk1
    rcases k with _ | _ | _ | _ | _ | _ | _ | _ | k
    · simp
    · simp
    · simp
    · simp
    · simp
    · simp
    · simp
    · simp
    · simp at hk2; omega

private theorem absUuid_from_quads (a0 a1 a2 a3 : Array U8 4#usize) :
    let u : uuid.UUID := {
      bytes := Array.make 16#usize [
        a0.val[0]'(by simp), a0.val[1]'(by simp), a0.val[2]'(by simp), a0.val[3]'(by simp),
        a1.val[0]'(by simp), a1.val[1]'(by simp), a1.val[2]'(by simp), a1.val[3]'(by simp),
        a2.val[0]'(by simp), a2.val[1]'(by simp), a2.val[2]'(by simp), a2.val[3]'(by simp),
        a3.val[0]'(by simp), a3.val[1]'(by simp), a3.val[2]'(by simp), a3.val[3]'(by simp)]
    }
    absUuid u =
      ⟨Fin.ofNat _ (beVal (absArr a0) * 2 ^ 32 +
        beVal ((absArr a1).take 2) * 65536 + beVal ((absArr a1).drop 2)),
       Fin.ofNat _ (beVal ((absArr a2).take 2) * 2 ^ 48 +
        (beVal ((absArr a2).drop 2) * 2 ^ 32 + beVal (absArr a3)))⟩ := by
  intro u
  have hu_msb : (absArr u.bytes).take 8 =
      absArr a0 ++ (absArr a1).take 2 ++ (absArr a1).drop 2 := by
    have hlen_a0 : a0.val.length = 4 := by simp
    have hlen_a1 : a1.val.length = 4 := by simp
    match h0l : a0.val, hlen_a0, h1l : a1.val, hlen_a1 with
    | [x0, x1, x2, x3], _, [y0, y1, y2, y3], _ =>
      simp [u, absArr, Array.make_val, h0l, h1l]
  have hu_lsb : (absArr u.bytes).drop 8 =
      (absArr a2).take 2 ++ (absArr a2).drop 2 ++ absArr a3 := by
    have hlen_a2 : a2.val.length = 4 := by simp
    have hlen_a3 : a3.val.length = 4 := by simp
    match h2l : a2.val, hlen_a2, h3l : a3.val, hlen_a3 with
    | [x0, x1, x2, x3], _, [y0, y1, y2, y3], _ =>
      simp [u, absArr, Array.make_val, h2l, h3l]
  have h1t : ((absArr a1).take 2).length = 2 := by simp [absArr]
  have h1d : ((absArr a1).drop 2).length = 2 := by simp [absArr]
  have h2d : ((absArr a2).drop 2).length = 2 := by simp [absArr]
  have h3l : (absArr a3).length = 4 := by simp [absArr]
  unfold absUuid
  rw [hu_msb, hu_lsb, beVal_append, beVal_append, beVal_append, beVal_append, h1t, h1d, h2d, h3l]
  simp only [UUID.mk.injEq]
  have hp2 : (256 : Nat) ^ 2 = 65536 := by norm_num
  have hp4 : (256 : Nat) ^ 4 = 2 ^ 32 := by norm_num
  rw [hp2, hp4]
  constructor
  · apply Fin.ext; simp only [Fin.val_ofNat]; exact congrArg (· % 2 ^ 64) (by ring)
  · apply Fin.ext; simp only [Fin.val_ofNat]; exact congrArg (· % 2 ^ 64) (by ring)

private theorem u8_eq_45_iff_absChar_dash (text : Array U8 36#usize) (k : Nat) (hk : k < 36) :
    (absChars text.val)[k]? = some '-' ↔ text.val[k]'(by simp; omega) = 45#u8 := by
  have hk' : k < text.val.length := by simp; omega
  simp only [absChars, List.getElem?_map, List.getElem?_eq_getElem hk', Option.map_some,
    Option.some.injEq]
  have hlt : (text.val[k]'hk').val < 256 := by scalar_tac
  rw [hyphen_ofNat _ hlt]
  constructor
  · intro h; exact UScalar.eq_of_val_eq (by simpa using h)
  · intro h; rw [h]; rfl

theorem parse_hyphenated_array_spec (text : Array U8 36#usize) :
    ∃ r, uuid.UUID.impl.parse_hyphenated_array text = ok r ∧
      okUuid r = UUID.parse? (String.ofList (absChars text.val)) ∧
      errValue r = textError (absChars text.val) := by
  rw [parse?_eq_posParse]
  have hlen36 : text.val.length = 36 := by simp
  have hclen : (absChars text.val).length = 36 := by simp [absChars]
  unfold uuid.UUID.impl.parse_hyphenated_array
  simp only [
    array_index_u8_eq text 0#usize 0 rfl (by scalar_tac),
    array_index_u8_eq text 1#usize 1 rfl (by scalar_tac),
    array_index_u8_eq text 2#usize 2 rfl (by scalar_tac),
    array_index_u8_eq text 3#usize 3 rfl (by scalar_tac),
    array_index_u8_eq text 4#usize 4 rfl (by scalar_tac),
    array_index_u8_eq text 5#usize 5 rfl (by scalar_tac),
    array_index_u8_eq text 6#usize 6 rfl (by scalar_tac),
    array_index_u8_eq text 7#usize 7 rfl (by scalar_tac),
    array_index_u8_eq text 8#usize 8 rfl (by scalar_tac),
    array_index_u8_eq text 9#usize 9 rfl (by scalar_tac),
    array_index_u8_eq text 10#usize 10 rfl (by scalar_tac),
    array_index_u8_eq text 11#usize 11 rfl (by scalar_tac),
    array_index_u8_eq text 12#usize 12 rfl (by scalar_tac),
    array_index_u8_eq text 13#usize 13 rfl (by scalar_tac),
    array_index_u8_eq text 14#usize 14 rfl (by scalar_tac),
    array_index_u8_eq text 15#usize 15 rfl (by scalar_tac),
    array_index_u8_eq text 16#usize 16 rfl (by scalar_tac),
    array_index_u8_eq text 17#usize 17 rfl (by scalar_tac),
    array_index_u8_eq text 18#usize 18 rfl (by scalar_tac),
    array_index_u8_eq text 19#usize 19 rfl (by scalar_tac),
    array_index_u8_eq text 20#usize 20 rfl (by scalar_tac),
    array_index_u8_eq text 21#usize 21 rfl (by scalar_tac),
    array_index_u8_eq text 22#usize 22 rfl (by scalar_tac),
    array_index_u8_eq text 23#usize 23 rfl (by scalar_tac),
    array_index_u8_eq text 24#usize 24 rfl (by scalar_tac),
    array_index_u8_eq text 25#usize 25 rfl (by scalar_tac),
    array_index_u8_eq text 26#usize 26 rfl (by scalar_tac),
    array_index_u8_eq text 27#usize 27 rfl (by scalar_tac),
    array_index_u8_eq text 28#usize 28 rfl (by scalar_tac),
    array_index_u8_eq text 29#usize 29 rfl (by scalar_tac),
    array_index_u8_eq text 30#usize 30 rfl (by scalar_tac),
    array_index_u8_eq text 31#usize 31 rfl (by scalar_tac),
    array_index_u8_eq text 32#usize 32 rfl (by scalar_tac),
    array_index_u8_eq text 33#usize 33 rfl (by scalar_tac),
    array_index_u8_eq text 34#usize 34 rfl (by scalar_tac),
    array_index_u8_eq text 35#usize 35 rfl (by scalar_tac),
    bind_ok]
  by_cases h0 : text.val[8]'(by simp) = 45#u8
  · by_cases h1 : text.val[13]'(by simp) = 45#u8
    · by_cases h2 : text.val[18]'(by simp) = 45#u8
      · by_cases h3 : text.val[23]'(by simp) = 45#u8
        · simp only [h0, h1, h2, h3, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
          have p8 : (absChars text.val)[8]? = some '-' := (u8_eq_45_iff_absChar_dash text 8 (by decide)).mpr h0
          have p13 : (absChars text.val)[13]? = some '-' := (u8_eq_45_iff_absChar_dash text 13 (by decide)).mpr h1
          have p18 : (absChars text.val)[18]? = some '-' := (u8_eq_45_iff_absChar_dash text 18 (by decide)).mpr h2
          have p23 : (absChars text.val)[23]? = some '-' := (u8_eq_45_iff_absChar_dash text 23 (by decide)).mpr h3
          have hpok : posOK (absChars text.val) := ⟨hclen, p8, p13, p18, p23⟩
          have hpos : posParse (absChars text.val) =
              combine (subl (absChars text.val) 0 8) (subl (absChars text.val) 9 13)
                (subl (absChars text.val) 14 18) (subl (absChars text.val) 19 23)
                (subl (absChars text.val) 24 28 ++ subl (absChars text.val) 28 36) := by
            unfold posParse; simp only [hpok, ↓reduceIte, subl_split]
          have herr : textError (absChars text.val) =
              if posParse (absChars text.val) = none then some .InvalidDigit else none := by
            unfold textError
            simp only [hclen, ne_eq, not_true_eq_false, ↓reduceIte, p8, p13, p18, p23, and_self,
              not_true_eq_false]
          have hl4 : (subl (absChars text.val) 24 28).length = 4 := by simp [subl, hclen]
          have hl8 : (subl (absChars text.val) 28 36).length = 8 := by simp [subl, hclen]
          have hpos' : posParse (absChars text.val) =
              (Hex.read? 8 (subl (absChars text.val) 0 8)).bind fun x =>
              (Hex.read? 4 (subl (absChars text.val) 9 13)).bind fun y =>
              (Hex.read? 4 (subl (absChars text.val) 14 18)).bind fun z =>
              (Hex.read? 4 (subl (absChars text.val) 19 23)).bind fun w =>
              ((Hex.read? 4 (subl (absChars text.val) 24 28)).bind fun p =>
                (Hex.read? 8 (subl (absChars text.val) 28 36)).map fun q => p * 2 ^ 32 + q).bind fun v =>
                some ⟨Fin.ofNat _ (x * 2 ^ 32 + y * 65536 + z), Fin.ofNat _ (w * 2 ^ 48 + v)⟩ := by
            rw [hpos]; unfold combine; rw [read?_split _ _ hl4 hl8]
          let arr0 : Array U8 8#usize := Array.make 8#usize [
            text.val[0]'(by simp), text.val[1]'(by simp), text.val[2]'(by simp), text.val[3]'(by simp),
            text.val[4]'(by simp), text.val[5]'(by simp), text.val[6]'(by simp), text.val[7]'(by simp)]
          let arr1 : Array U8 8#usize := Array.make 8#usize [
            text.val[9]'(by simp), text.val[10]'(by simp), text.val[11]'(by simp), text.val[12]'(by simp),
            text.val[14]'(by simp), text.val[15]'(by simp), text.val[16]'(by simp), text.val[17]'(by simp)]
          let arr2 : Array U8 8#usize := Array.make 8#usize [
            text.val[19]'(by simp), text.val[20]'(by simp), text.val[21]'(by simp), text.val[22]'(by simp),
            text.val[24]'(by simp), text.val[25]'(by simp), text.val[26]'(by simp), text.val[27]'(by simp)]
          let arr3 : Array U8 8#usize := Array.make 8#usize [
            text.val[28]'(by simp), text.val[29]'(by simp), text.val[30]'(by simp), text.val[31]'(by simp),
            text.val[32]'(by simp), text.val[33]'(by simp), text.val[34]'(by simp), text.val[35]'(by simp)]
          have hs0 : subl (absChars text.val) 0 8 = absChars arr0.val := by
            rw [subl_eq_absChars, list_drop_take_8 text.val 0 (by omega)]
            simp [arr0, Array.make_val]
          have hs1a : subl (absChars text.val) 9 13 = absChars (arr1.val.take 4) := by
            rw [subl_eq_absChars, list_drop_take_4 text.val 9 (by omega)]
            simp [arr1, Array.make_val]
          have hs1b : subl (absChars text.val) 14 18 = absChars (arr1.val.drop 4) := by
            rw [subl_eq_absChars, list_drop_take_4 text.val 14 (by omega)]
            simp [arr1, Array.make_val]
          have hs2a : subl (absChars text.val) 19 23 = absChars (arr2.val.take 4) := by
            rw [subl_eq_absChars, list_drop_take_4 text.val 19 (by omega)]
            simp [arr2, Array.make_val]
          have hs2b : subl (absChars text.val) 24 28 = absChars (arr2.val.drop 4) := by
            rw [subl_eq_absChars, list_drop_take_4 text.val 24 (by omega)]
            simp [arr2, Array.make_val]
          have hs3 : subl (absChars text.val) 28 36 = absChars arr3.val := by
            rw [subl_eq_absChars, list_drop_take_8 text.val 28 (by omega)]
            simp [arr3, Array.make_val]
          obtain ⟨q0, hq0, hq0p⟩ := decode_hex_quad_spec arr0
          rw [hq0, bind_ok]
          cases q0 with
          | Err e =>
            obtain ⟨rfl, hnone, _⟩ := hq0p
            have hpn : posParse (absChars text.val) = none := by rw [hpos', hs0, hnone]; rfl
            exact ⟨.Err .InvalidDigit, rfl, by simp [okUuid, hpn], by simp [herr, hpn]⟩
          | Ok a0 =>
            obtain ⟨_, _, hq0_8⟩ := hq0p
            simp only [
              array_index_u8_eq a0 0#usize 0 rfl (by scalar_tac),
              array_index_u8_eq a0 1#usize 1 rfl (by scalar_tac),
              array_index_u8_eq a0 2#usize 2 rfl (by scalar_tac),
              array_index_u8_eq a0 3#usize 3 rfl (by scalar_tac),
              bind_ok]
            obtain ⟨q1, hq1, hq1p⟩ := decode_hex_quad_spec arr1
            rw [hq1, bind_ok]
            cases q1 with
            | Err e =>
              obtain ⟨rfl, _, hnone | hnone⟩ := hq1p
              · have hpn : posParse (absChars text.val) = none := by
                  rw [hpos', hs0, hq0_8, hs1a, hnone]; rfl
                exact ⟨.Err .InvalidDigit, rfl, by simp [okUuid, hpn], by simp [herr, hpn]⟩
              · have hpn : posParse (absChars text.val) = none := by
                  rw [hpos', hs0, hq0_8, hs1b, hnone]
                  cases Hex.read? 4 (subl (absChars text.val) 9 13) <;> rfl
                exact ⟨.Err .InvalidDigit, rfl, by simp [okUuid, hpn], by simp [herr, hpn]⟩
            | Ok a1 =>
              obtain ⟨hq1_a, hq1_b, _⟩ := hq1p
              simp only [
                array_index_u8_eq a1 0#usize 0 rfl (by scalar_tac),
                array_index_u8_eq a1 1#usize 1 rfl (by scalar_tac),
                array_index_u8_eq a1 2#usize 2 rfl (by scalar_tac),
                array_index_u8_eq a1 3#usize 3 rfl (by scalar_tac),
                bind_ok]
              obtain ⟨q2, hq2, hq2p⟩ := decode_hex_quad_spec arr2
              rw [hq2, bind_ok]
              cases q2 with
              | Err e =>
                obtain ⟨rfl, _, hnone | hnone⟩ := hq2p
                · have hpn : posParse (absChars text.val) = none := by
                    rw [hpos', hs0, hq0_8, hs1a, hq1_a, hs1b, hq1_b, hs2a, hnone]; rfl
                  exact ⟨.Err .InvalidDigit, rfl, by simp [okUuid, hpn], by simp [herr, hpn]⟩
                · have hpn : posParse (absChars text.val) = none := by
                    rw [hpos', hs0, hq0_8, hs1a, hq1_a, hs1b, hq1_b, hs2b, hnone]
                    cases Hex.read? 4 (subl (absChars text.val) 19 23) <;> rfl
                  exact ⟨.Err .InvalidDigit, rfl, by simp [okUuid, hpn], by simp [herr, hpn]⟩
              | Ok a2 =>
                obtain ⟨hq2_a, hq2_b, _⟩ := hq2p
                simp only [
                  array_index_u8_eq a2 0#usize 0 rfl (by scalar_tac),
                  array_index_u8_eq a2 1#usize 1 rfl (by scalar_tac),
                  array_index_u8_eq a2 2#usize 2 rfl (by scalar_tac),
                  array_index_u8_eq a2 3#usize 3 rfl (by scalar_tac),
                  bind_ok]
                obtain ⟨q3, hq3, hq3p⟩ := decode_hex_quad_spec arr3
                rw [hq3, bind_ok]
                cases q3 with
                | Err e =>
                  obtain ⟨rfl, hnone, _⟩ := hq3p
                  have hpn : posParse (absChars text.val) = none := by
                    rw [hpos', hs0, hq0_8, hs1a, hq1_a, hs1b, hq1_b, hs2a, hq2_a, hs2b, hq2_b, hs3, hnone]
                    rfl
                  exact ⟨.Err .InvalidDigit, rfl, by simp [okUuid, hpn], by simp [herr, hpn]⟩
                | Ok a3 =>
                  obtain ⟨_, _, hq3_8⟩ := hq3p
                  simp only [
                    array_index_u8_eq a3 0#usize 0 rfl (by scalar_tac),
                    array_index_u8_eq a3 1#usize 1 rfl (by scalar_tac),
                    array_index_u8_eq a3 2#usize 2 rfl (by scalar_tac),
                    array_index_u8_eq a3 3#usize 3 rfl (by scalar_tac),
                    bind_ok, uuid.UUID.impl.from_be_bytes]
                  let u : uuid.UUID := {
                    bytes := Array.make 16#usize [
                      a0.val[0]'(by simp), a0.val[1]'(by simp), a0.val[2]'(by simp), a0.val[3]'(by simp),
                      a1.val[0]'(by simp), a1.val[1]'(by simp), a1.val[2]'(by simp), a1.val[3]'(by simp),
                      a2.val[0]'(by simp), a2.val[1]'(by simp), a2.val[2]'(by simp), a2.val[3]'(by simp),
                      a3.val[0]'(by simp), a3.val[1]'(by simp), a3.val[2]'(by simp), a3.val[3]'(by simp)]
                  }
                  have hpos_val : posParse (absChars text.val) =
                      some ⟨Fin.ofNat _ (beVal (absArr a0) * 2 ^ 32 +
                              beVal ((absArr a1).take 2) * 65536 + beVal ((absArr a1).drop 2)),
                            Fin.ofNat _ (beVal ((absArr a2).take 2) * 2 ^ 48 +
                              (beVal ((absArr a2).drop 2) * 2 ^ 32 + beVal (absArr a3)))⟩ := by
                    rw [hpos', hs0, hq0_8, hs1a, hq1_a, hs1b, hq1_b, hs2a, hq2_a, hs2b, hq2_b, hs3, hq3_8]
                    rfl
                  have hu_eq := absUuid_from_quads a0 a1 a2 a3
                  refine ⟨.Ok u, rfl, ?_, ?_⟩
                  · simp only [okUuid, hpos_val]; exact congrArg some hu_eq
                  · simp only [errValue_ok, herr, hpos_val, reduceCtorEq, ↓reduceIte]
        · have hn : (absChars text.val)[23]? ≠ some '-' := fun hm => h3 ((u8_eq_45_iff_absChar_dash text 23 (by decide)).mp hm)
          have hbad : ¬ ((absChars text.val)[8]? = some '-' ∧ (absChars text.val)[13]? = some '-' ∧
              (absChars text.val)[18]? = some '-' ∧ (absChars text.val)[23]? = some '-') :=
            fun h => hn h.2.2.2
          refine ⟨.Err .MisplacedHyphen, by simp [h0, h1, h2, h3], ?_, ?_⟩
          · simp only [okUuid, posParse, posOK, hbad, and_false, ↓reduceIte]
          · unfold textError; simp only [hclen, ne_eq, not_true_eq_false, ↓reduceIte, hbad, not_false_eq_true, errValue_err]
      · have hn : (absChars text.val)[18]? ≠ some '-' := fun hm => h2 ((u8_eq_45_iff_absChar_dash text 18 (by decide)).mp hm)
        have hbad : ¬ ((absChars text.val)[8]? = some '-' ∧ (absChars text.val)[13]? = some '-' ∧
            (absChars text.val)[18]? = some '-' ∧ (absChars text.val)[23]? = some '-') :=
          fun h => hn h.2.2.1
        refine ⟨.Err .MisplacedHyphen, by simp [h0, h1, h2], ?_, ?_⟩
        · simp only [okUuid, posParse, posOK, hbad, and_false, ↓reduceIte]
        · unfold textError; simp only [hclen, ne_eq, not_true_eq_false, ↓reduceIte, hbad, not_false_eq_true, errValue_err]
    · have hn : (absChars text.val)[13]? ≠ some '-' := fun hm => h1 ((u8_eq_45_iff_absChar_dash text 13 (by decide)).mp hm)
      have hbad : ¬ ((absChars text.val)[8]? = some '-' ∧ (absChars text.val)[13]? = some '-' ∧
          (absChars text.val)[18]? = some '-' ∧ (absChars text.val)[23]? = some '-') :=
        fun h => hn h.2.1
      refine ⟨.Err .MisplacedHyphen, by simp [h0, h1], ?_, ?_⟩
      · simp only [okUuid, posParse, posOK, hbad, and_false, ↓reduceIte]
      · unfold textError; simp only [hclen, ne_eq, not_true_eq_false, ↓reduceIte, hbad, not_false_eq_true, errValue_err]
  · have hn : (absChars text.val)[8]? ≠ some '-' := fun hm => h0 ((u8_eq_45_iff_absChar_dash text 8 (by decide)).mp hm)
    have hbad : ¬ ((absChars text.val)[8]? = some '-' ∧ (absChars text.val)[13]? = some '-' ∧
        (absChars text.val)[18]? = some '-' ∧ (absChars text.val)[23]? = some '-') :=
      fun h => hn h.1
    refine ⟨.Err .MisplacedHyphen, by simp [h0], ?_, ?_⟩
    · simp only [okUuid, posParse, posOK, hbad, and_false, ↓reduceIte]
    · unfold textError; simp only [hclen, ne_eq, not_true_eq_false, ↓reduceIte, hbad, not_false_eq_true, errValue_err]

theorem parse_uprotocol_array_spec (text : Array U8 36#usize) :
    ∃ r, uuid.UUID.impl.parse_uprotocol_array text = ok r ∧
      okUuid r = (UUID.parse? (String.ofList (absChars text.val))).filter UUID.isV7 ∧
      errValue r = uprotocolError (absChars text.val) := by
  obtain ⟨r0, hr0, hok0, herr0⟩ := parse_hyphenated_array_spec text
  unfold uprotocolError
  rw [← hok0, ← herr0]
  cases r0 with
  | Err e =>
    refine ⟨.Err e, ?_, by simp [okUuid], by simp [errValue]⟩
    unfold uuid.UUID.impl.parse_uprotocol_array
    rw [hr0, bind_ok]
  | Ok id =>
    obtain ⟨v, hv, hveq⟩ := ok_of_spec (version_spec id)
    obtain ⟨w, hw, hweq⟩ := ok_of_spec (variant_spec id)
    have hstep : uuid.UUID.impl.parse_uprotocol_array text =
        (if v != 7#u8 then ok (.Err .WrongVersion)
         else if w != 2#u8 then ok (.Err .WrongVariant)
         else ok (.Ok id)) := by
      unfold uuid.UUID.impl.parse_uprotocol_array
      rw [hr0, bind_ok]
      dsimp only
      rw [hv, bind_ok]
      by_cases h7 : (v != 7#u8) = true
      · rw [ite_eq_left h7, ite_eq_left h7]
      · rw [ite_eq_right h7, ite_eq_right h7, hw, bind_ok]
    simp only [okUuid, errValue_ok, Option.filter, UUID.isV7]
    by_cases h7 : v != 7#u8
    · have h7n : (absUuid id).version ≠ 7 := by
        rw [← hveq]; intro h; simp only [bne_iff_ne, ne_eq] at h7; apply h7
        apply UScalar.eq_of_val_eq; simpa using h
      refine ⟨.Err .WrongVersion, by rw [hstep, ite_eq_left h7], by simp [h7n], by simp [h7n]⟩
    · have h7e : (absUuid id).version = 7 := by
        rw [← hveq]; simp only [bne_iff_ne, ne_eq, not_not] at h7; rw [h7]; rfl
      by_cases h2 : w != 2#u8
      · have h2n : (absUuid id).variant ≠ 2 := by
          rw [← hweq]; intro h; simp only [bne_iff_ne, ne_eq] at h2; apply h2
          apply UScalar.eq_of_val_eq; simpa using h
        refine ⟨.Err .WrongVariant, by rw [hstep, ite_eq_right h7, ite_eq_left h2],
          by simp [h7e, h2n], by simp [h7e, h2n]⟩
      · have h2e : (absUuid id).variant = 2 := by
          rw [← hweq]; simp only [bne_iff_ne, ne_eq, not_not] at h2; rw [h2]; rfl
        refine ⟨.Ok id, by rw [hstep, ite_eq_right h7, ite_eq_right h2],
          by simp [h7e, h2e], by simp [h7e, h2e]⟩

end UpCoreUuid
