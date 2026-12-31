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
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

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

/-- `str::as_bytes` returns the UTF-8 bytes that Aeneas uses to represent `str`. Restated here (the
proof of `UpCoreStatusHex.as_bytes_spec`) so that no UUID module imports status or wire-format
modules, even transitively. -/
theorem str_as_bytes_spec (s : Str) : core.str.Str.impl.as_bytes s ⦃ r => r = s ⦄ := by
  unfold core.str.Str.impl.as_bytes
  exact (WP.spec_ok (x := (s : Slice U8))).mpr rfl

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

end UpCoreUuid
