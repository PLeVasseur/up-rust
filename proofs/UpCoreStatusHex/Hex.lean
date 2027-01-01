-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Common
import UPProtocol.Spec.Basics.Hex

/-!
# `up_core::hex` digits, bytes and fields refine `UPProtocol.Spec.Basics.Hex`

Bytes are read as characters with the same code point (`absChars`). Every fallible function is
specified on both outcomes: `okValue` gives the successful value and `errValue` the exact
`HexError`. `decode_bounded_loop_spec` is a loop induction over the Aeneas `loop` fixpoint that
establishes `Hex.read?` for every width up to 16 and every byte slice.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreStatusHex
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## Character facts, checked over the whole byte range -/

theorem isHexDigit_ofNat : ∀ n < 256, (Char.ofNat n).isHexDigit =
    decide (48 ≤ n ∧ n ≤ 57 ∨ 97 ≤ n ∧ n ≤ 102 ∨ 65 ≤ n ∧ n ≤ 70) := by
  intro n hn
  have hval : (Char.ofNat n).val.toNat = n := by
    simp [Char.ofNat, Nat.isValidChar, show n < 0xd800 by omega]
  simp only [Char.isHexDigit, Char.isDigit, UInt32.le_iff_toNat_le, hval]
  have h48 : ('0' : Char).val.toNat = 48 := rfl
  have h57 : ('9' : Char).val.toNat = 57 := rfl
  have h97 : ('a' : Char).val.toNat = 97 := rfl
  have h102 : ('f' : Char).val.toNat = 102 := rfl
  have h65 : ('A' : Char).val.toNat = 65 := rfl
  have h70 : ('F' : Char).val.toNat = 70 := rfl
  simp only [h48, h57, h97, h102, h65, h70]
  rw [Bool.eq_iff_iff]
  simp only [Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq]
  omega

theorem value_ofNat : ∀ n < 256, (Char.ofNat n).isHexDigit = true →
    Hex.value (Char.ofNat n) = (if n ≤ 57 then n - 48 else if n ≤ 70 then n - 55 else n - 87) := by
  intro n hn hhex
  have hval : (Char.ofNat n).val.toNat = n := by
    simp [Char.ofNat, Nat.isValidChar, show n < 0xd800 by omega]
  have htoNat : (Char.ofNat n).toNat = n := hval
  rw [isHexDigit_ofNat n hn, decide_eq_true_eq] at hhex
  unfold Hex.value
  have hdig : (Char.ofNat n).isDigit = decide (48 ≤ n ∧ n ≤ 57) := by
    simp only [Char.isDigit, UInt32.le_iff_toNat_le, hval]
    have h48 : ('0' : Char).val.toNat = 48 := rfl
    have h57 : ('9' : Char).val.toNat = 57 := rfl
    simp only [h48, h57]
    rw [Bool.eq_iff_iff]
    simp only [Bool.and_eq_true, decide_eq_true_eq]
  rw [hdig]
  by_cases h1 : n ≤ 57
  · have hge : 48 ≤ n := by omega
    simp [h1, hge, htoNat]
  · have hfalse : ¬ (48 ≤ n ∧ n ≤ 57) := by omega
    rw [decide_eq_false hfalse]
    simp only [Bool.false_eq_true, ↓reduceIte, h1]
    unfold Char.toUpper
    simp only [UInt32.le_iff_toNat_le, hval]
    have h97 : ('a' : Char).val.toNat = 97 := rfl
    have h122 : ('z' : Char).val.toNat = 122 := rfl
    simp only [h97, h122]
    by_cases h2 : n ≤ 70
    · have hnot : ¬ (97 ≤ n ∧ n ≤ 122) := by omega
      simp [hnot, h2, htoNat]
    · have hlow : 97 ≤ n ∧ n ≤ 122 := by omega
      simp only [hlow, and_self, ↓reduceDIte, h2]
      change ((Char.ofNat n).val + ('A'.val - 'a'.val)).toNat - 55 = n - 87
      have hdiff : ('A'.val - 'a'.val).toNat = 4294967264 := by decide
      rw [UInt32.toNat_add, hval, hdiff]
      have hmod : (n + 4294967264) % 2 ^ 32 = n - 32 := by omega
      rw [hmod]
      omega

theorem digit_toNat : ∀ (lower : Bool) (d : Fin 16),
    (Hex.digit lower d).toNat =
      (if d.val < 10 then d.val + 48 else d.val + (if lower then 87 else 55)) := by decide

theorem or48 : ∀ d < 16, d ||| 48 = d + 48 := by decide

theorem value_lt_of_byte (x : U8) (h : (Char.ofNat x.val).isHexDigit = true) :
    Hex.value (Char.ofNat x.val) < 16 := by
  have hx : x.val < 256 := by scalar_tac
  rw [value_ofNat x.val hx h]
  rw [isHexDigit_ofNat x.val hx] at h
  simp at h
  split <;> [omega; split <;> omega]

theorem ofNat_digit (lower : Bool) (d : Fin 16) :
    Char.ofNat (Hex.digit lower d).toNat = Hex.digit lower d := Char.ofNat_toNat _

/-! ## `HexError` -/

theorem hex_error_eq_spec (a b : hex.HexError) :
    hex.HexError.Insts.CoreCmpPartialEqHexError.eq a b ⦃ r => (r = true ↔ a = b) ⦄ := by
  cases a <;> cases b <;> simp [hex.HexError.Insts.CoreCmpPartialEqHexError.eq]

theorem hex_error_clone_spec (e : hex.HexError) :
    hex.HexError.Insts.CoreCloneClone.clone e ⦃ r => r = e ⦄ := by
  simp [hex.HexError.Insts.CoreCloneClone.clone]

theorem hex_error_refusal_code_spec (e : hex.HexError) :
    hex.HexError.impl.refusal_code e =
      ok (match e with
          | .OutputTooSmall => status.RefusalCode.impl.OUT_OF_RANGE
          | _ => status.RefusalCode.impl.INVALID_ARGUMENT) := by
  cases e <;> rfl

theorem hex_error_to_status_code_spec (e : hex.HexError) :
    hex.HexError.impl.to_status_code e =
      ok (match e with
          | .OutputTooSmall => ⟨11#i32⟩
          | _ => ⟨3#i32⟩) := by
  cases e <;>
    simp [hex.HexError.impl.to_status_code, hex.HexError.impl.refusal_code,
      status.RefusalCode.impl.to_status_code, status.UStatusCode.impl.from_code,
      status.UCode.impl.to_i32, status.RefusalCode.impl.OUT_OF_RANGE,
      status.RefusalCode.impl.INVALID_ARGUMENT]

/-! ## Digits -/

@[step]
theorem digit_spec (lower : Bool) (nibble : U8) (h : nibble.val < 16) :
    hex.digit lower nibble ⦃ r => r.val = (Hex.digit lower (Fin.ofNat 16 nibble.val)).toNat ⦄ := by
  unfold hex.digit
  rw [digit_toNat]
  simp only [Fin.ofNat, Fin.val_mk, Nat.mod_eq_of_lt h]
  split
  · rename_i h10
    have h' : nibble.val < 10 := by scalar_tac
    simp only [WP.spec_ok, h', ↓reduceIte, UScalar.val_or]
    exact or48 _ (by omega)
  · rename_i h10
    have h' : ¬ nibble.val < 10 := by scalar_tac
    simp only [h', ↓reduceIte]
    split
    · step as ⟨k, hk⟩
      simp only [core.num.U8.wrapping_add_val_eq, hk]
      simp only [UScalar.size]; scalar_tac
    · step as ⟨k, hk⟩
      simp only [core.num.U8.wrapping_add_val_eq, hk]
      simp only [UScalar.size]; scalar_tac

theorem encode_nibble_lower_spec (nibble : U8) :
    hex.encode_nibble_lower nibble ⦃ r =>
      (okValue r).map (·.val) = (if h : nibble.val < 16 then
        some (Hex.digit true ⟨nibble.val, h⟩).toNat else none) ∧
      errValue r = (if nibble.val < 16 then none else some .NibbleOutOfRange) ⦄ := by
  unfold hex.encode_nibble_lower
  split
  · have h : ¬ nibble.val < 16 := by scalar_tac
    simp [h]
  · have h : nibble.val < 16 := by scalar_tac
    step with digit_spec true nibble h as ⟨d, hd⟩
    simp only [h, ↓reduceDIte, ↓reduceIte, okValue_ok, errValue_ok, Option.map_some,
      hd, and_true]
    congr 3
    exact Fin.ext (by simp [Nat.mod_eq_of_lt h])

theorem encode_nibble_upper_spec (nibble : U8) :
    hex.encode_nibble_upper nibble ⦃ r =>
      (okValue r).map (·.val) = (if h : nibble.val < 16 then
        some (Hex.digit false ⟨nibble.val, h⟩).toNat else none) ∧
      errValue r = (if nibble.val < 16 then none else some .NibbleOutOfRange) ⦄ := by
  unfold hex.encode_nibble_upper
  split
  · have h : ¬ nibble.val < 16 := by scalar_tac
    simp [h]
  · have h : nibble.val < 16 := by scalar_tac
    step with digit_spec false nibble h as ⟨d, hd⟩
    simp only [h, ↓reduceDIte, ↓reduceIte, okValue_ok, errValue_ok, Option.map_some,
      hd, and_true]
    congr 3
    exact Fin.ext (by simp [Nat.mod_eq_of_lt h])

@[simp] theorem digits_zero (lower : Bool) (n : Nat) : Hex.digits lower 0 n = [] := rfl

theorem digits_succ_left (lower : Bool) (w n : Nat) :
    Hex.digits lower (w + 1) n = Hex.digit lower (Fin.ofNat 16 (n / 16 ^ w)) :: Hex.digits lower w n := by
  induction w generalizing n with
  | zero => simp [Hex.digits]
  | succ w ih =>
    rw [Hex.digits, ih, Hex.digits]
    simp [Nat.div_div_eq_div_mul, Nat.pow_succ, Nat.mul_comm]

theorem digits_length (lower : Bool) : ∀ (w n : Nat), (Hex.digits lower w n).length = w
  | 0, _ => rfl
  | w + 1, n => by rw [Hex.digits, List.length_append, digits_length lower w]; rfl

theorem digits_two (lower : Bool) (n : Nat) :
    Hex.digits lower 2 n = [Hex.digit lower (Fin.ofNat 16 (n / 16)), Hex.digit lower (Fin.ofNat 16 n)] := by
  rw [digits_succ_left, digits_succ_left]; simp

theorem byte_nibbles (b : U8) :
    (Fin.ofNat 16 (b.val >>> 4) : Fin 16) = Fin.ofNat 16 (b.val / 16) ∧
      (Fin.ofNat 16 (b.val &&& 15) : Fin 16) = Fin.ofNat 16 b.val := by
  constructor
  · simp [Nat.shiftRight_eq_div_pow]
  · apply Fin.ext
    simp only [Fin.val_ofNat]
    have : b.val &&& 15 = b.val % 16 := by
      have : (15 : Nat) = 2 ^ 4 - 1 := rfl
      rw [this, Nat.and_two_pow_sub_one_eq_mod]
    rw [this, Nat.mod_mod]

theorem encode_byte_spec (lower : Bool) (b : U8)
    (f : U8 → Result (Array U8 2#usize))
    (hf : f b = (do
      let i ← b >>> 4#i32
      let i1 ← hex.digit lower i
      let i2 ← lift (b &&& 15#u8)
      let i3 ← hex.digit lower i2
      ok (Array.make 2#usize [ i1, i3 ]))) :
    f b ⦃ r => absChars r.val = Hex.digits lower 2 b.val ⦄ := by
  rw [hf]
  have hb := b.hBounds
  step as ⟨a, ha, _⟩
  have ha16 : a.val < 16 := by
    rw [ha, Nat.shiftRight_eq_div_pow]; simp only [UScalarTy.U8_numBits_eq] at hb; omega
  step with digit_spec lower a ha16 as ⟨d1, hd1⟩
  simp only [lift, bind_ok]
  have hm : (b &&& 15#u8).val < 16 := by
    rw [UScalar.val_and]; exact Nat.lt_of_le_of_lt Nat.and_le_right (by decide)
  step with digit_spec lower (b &&& 15#u8) hm as ⟨d0, hd0⟩
  simp only [absChars, Array.make_val, List.map_cons, List.map_nil, digits_two, hd1,
    hd0, Char.ofNat_toNat, List.cons.injEq, and_true]
  have h15 : (15#u8 : U8).val = 15 := by simp
  have hn := byte_nibbles b
  refine ⟨?_, ?_⟩
  · rw [ha]; exact congrArg _ hn.1
  · rw [UScalar.val_and, h15]; exact congrArg _ hn.2

theorem encode_byte_lower_spec (b : U8) :
    hex.encode_byte_lower b ⦃ r => absChars r.val = Hex.digits true 2 b.val ⦄ :=
  encode_byte_spec true b hex.encode_byte_lower (by unfold hex.encode_byte_lower; rfl)

theorem encode_byte_upper_spec (b : U8) :
    hex.encode_byte_upper b ⦃ r => absChars r.val = Hex.digits false 2 b.val ⦄ :=
  encode_byte_spec false b hex.encode_byte_upper (by unfold hex.encode_byte_upper; rfl)

/-! ## Reading -/

@[step]
theorem decode_nibble_spec (c : U8) :
    hex.decode_nibble c ⦃ r => (okValue r).map (·.val) =
      (if (Char.ofNat c.val).isHexDigit then some (Hex.value (Char.ofNat c.val)) else none) ∧
      errValue r = (if (Char.ofNat c.val).isHexDigit then none else some .InvalidDigit) ⦄ := by
  have hc : c.val < 256 := by scalar_tac
  have hv := value_ofNat c.val hc
  rw [isHexDigit_ofNat c.val hc] at hv ⊢
  unfold hex.decode_nibble
  split_ifs
  all_goals (try (step as ⟨k, hk⟩))
  all_goals (simp only [lift, bind_ok, WP.spec_ok, Option.map_some, Option.map_none,
    okValue_ok, okValue_err, errValue_ok, errValue_err])
  all_goals (simp only [decide_eq_true_eq] at *)
  all_goals first
    | (exfalso; scalar_tac)
    | (refine ⟨?_, ?_⟩ <;> first | trivial | rfl | (exfalso; scalar_tac) | skip)
  all_goals (rw [Option.some.injEq, hv (by assumption)]; (try subst hk)
             simp only [core.num.U8.wrapping_sub_val_eq, UScalar.size, UScalarTy.numBits] at *
             split_ifs <;> scalar_tac)

theorem hex_of_some {c : Char} {v w : Nat} (h : some v = if c.isHexDigit then some w else none) :
    c.isHexDigit = true ∧ v = w := by
  by_cases hc : c.isHexDigit <;> simp_all

theorem not_hex_of_none {c : Char} {w : Nat} (h : (none : Option Nat) = if c.isHexDigit then some w else none) :
    c.isHexDigit = false := by
  by_cases hc : c.isHexDigit <;> simp_all

/-- `Hex.read?`'s accumulation. -/
def hexFold (l : List Char) : Nat := l.foldl (fun n c => 16 * n + Hex.value c) 0

theorem hexFold_append (l : List Char) (c : Char) :
    hexFold (l ++ [c]) = 16 * hexFold l + Hex.value c := by
  simp [hexFold, List.foldl_append]

theorem hexFold_lt (l : List U8) (h : (absChars l).all Char.isHexDigit = true) :
    hexFold (absChars l) < 16 ^ l.length := by
  induction l using List.reverseRecOn with
  | nil => simp [hexFold, absChars]
  | append_singleton l x ih =>
    simp only [absChars, List.map_append, List.map_cons, List.map_nil, List.all_append,
      List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true] at h
    have h1 := ih (by simpa [absChars] using h.1)
    have h2 := value_lt_of_byte x h.2
    simp only [absChars, List.map_append, List.map_cons, List.map_nil] at h1 ⊢
    rw [hexFold_append, List.length_append, List.length_singleton, Nat.pow_succ]
    omega

theorem or_shift4 (a v : Nat) (hv : v < 16) : (a <<< 4) ||| v = 16 * a + v := by
  rw [← Nat.shiftLeft_add_eq_or_of_lt (by simpa using hv), Nat.shiftLeft_eq]; ring

/-- The two-digit reading used by `decode_byte` and `decode_into`. -/
theorem read?_pair (a b : Char) :
    Hex.read? 2 [a, b] = if a.isHexDigit ∧ b.isHexDigit then
      some (16 * Hex.value a + Hex.value b) else none := by
  by_cases ha : a.isHexDigit <;> by_cases hb : b.isHexDigit <;>
    simp [Hex.read?, ha, hb, List.foldl]

theorem decode_byte_spec (pair : Array U8 2#usize) :
    hex.decode_byte pair ⦃ r => (okValue r).map (·.val) = Hex.read? 2 (absChars pair.val) ∧
      errValue r = (if (absChars pair.val).all Char.isHexDigit then none else some .InvalidDigit) ⦄ := by
  unfold hex.decode_byte
  obtain ⟨x, y, hxy⟩ : ∃ x y, pair.val = [x, y] := by
    have h2 : pair.val.length = 2 := by simp
    match h : pair.val, h2 with
    | [x, y], _ => exact ⟨x, y, rfl⟩
  have hx : Array.index_usize pair 0#usize = ok x := by
    simp [Array.index_usize, hxy]
  have hy : Array.index_usize pair 1#usize = ok y := by
    simp [Array.index_usize, hxy]
  rw [hx, hy]
  simp only [bind_ok, hxy, absChars, List.map_cons, List.map_nil, read?_pair, List.all_cons,
    List.all_nil, Bool.and_true]
  step as ⟨r0, h0, e0⟩
  step as ⟨r1, h1, e1⟩
  cases r0 with
  | Err e =>
    simp only [okValue_err, errValue_err, Option.map_none] at h0 e0
    have hx' : (Char.ofNat x.val).isHexDigit = false := not_hex_of_none h0
    simp [hx']
  | Ok v0 =>
    simp only [okValue_ok, Option.map_some] at h0
    obtain ⟨hx', h0⟩ := hex_of_some h0
    cases r1 with
    | Err e =>
      simp only [okValue_err, errValue_err, Option.map_none] at h1 e1
      have hy' : (Char.ofNat y.val).isHexDigit = false := not_hex_of_none h1
      simp [hy']
    | Ok v1 =>
      simp only [okValue_ok, Option.map_some] at h1
      obtain ⟨hy', h1⟩ := hex_of_some h1
      have hv0 : v0.val < 16 := by rw [h0]; exact value_lt_of_byte x hx'
      have hv1 : v1.val < 16 := by rw [h1]; exact value_lt_of_byte y hy'
      simp only
      step as ⟨s, hs, _⟩
      simp only [lift, bind_ok, WP.spec_ok, okValue_ok, errValue_ok, Option.map_some, hx', hy',
        and_self, ↓reduceIte, Bool.and_self, Option.some.injEq, and_true]
      rw [UScalar.val_or, hs, ← h0, ← h1]
      have : (v0.val <<< 4) % U8.size = v0.val <<< 4 := by
        rw [u8_size, Nat.shiftLeft_eq]; apply Nat.mod_eq_of_lt; omega
      rw [this, or_shift4 _ _ hv1]

theorem decode_bounded_loop_unfold (i : Usize) (text : Slice U8) (acc : U64) :
    hex.decode_bounded_loop i text acc =
      (do let r ← hex.decode_bounded_loop.body text i acc
          match r with
          | ControlFlow.cont (j, a) => hex.decode_bounded_loop j text a
          | ControlFlow.done x => ok x) := by
  rw [hex.decode_bounded_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with ⟨j, a⟩ | x <;> rfl

theorem decode_bounded_loop_spec (text : Slice U8) (hlen : text.length ≤ 16) :
    ∀ (t : Nat) (i : Usize) (acc : U64), text.length - i.val = t → i.val ≤ text.length →
      (absChars (text.val.take i.val)).all Char.isHexDigit = true →
      acc.val = hexFold (absChars (text.val.take i.val)) →
      hex.decode_bounded_loop i text acc ⦃ r => (okValue r).map (·.val) =
        (if (absChars text.val).all Char.isHexDigit then some (hexFold (absChars text.val))
        else none) ∧
        errValue r = (if (absChars text.val).all Char.isHexDigit then none
          else some .InvalidDigit) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i acc ht hi hall hacc
  rw [decode_bounded_loop_unfold]
  unfold hex.decode_bounded_loop.body
  simp only [core.slice.Slice.get,
    core.slice.index.Usize.get, bind_ok, Slice.getElem?_Usize_eq]
  by_cases hin : i.val < text.length
  · have hlt : i.val < text.val.length := by simpa [Slice.length] using hin
    rw [List.getElem?_eq_getElem hlt]
    simp only
    have htake : text.val.take (i.val + 1) = text.val.take i.val ++ [text.val[i.val]] :=
      List.take_succ_eq_append_getElem hlt
    step with decode_nibble_spec as ⟨o, ho, he⟩
    cases o with
    | Err e =>
      simp only [okValue_err, errValue_err, Option.map_none] at ho he
      have hnot : (Char.ofNat (text.val[i.val]).val).isHexDigit = false := not_hex_of_none ho
      have : (absChars text.val).all Char.isHexDigit = false := by
        rw [List.all_eq_false]
        exact ⟨_, List.mem_map.mpr ⟨_, List.getElem_mem hlt, rfl⟩, by simp [hnot]⟩
      simp only [hnot] at he
      simp [this, he]
    | Ok v =>
      simp only [okValue_ok, Option.map_some] at ho
      obtain ⟨hhex, hv⟩ := hex_of_some ho
      have hv16 : v.val < 16 := by rw [hv]; exact value_lt_of_byte _ hhex
      have hbound : acc.val < 16 ^ i.val := by
        rw [hacc]
        have := hexFold_lt (text.val.take i.val) hall
        simpa [List.length_take, Nat.min_eq_left (Nat.le_of_lt hlt)] using this
      have hacc60 : acc.val < 2 ^ 60 := by
        have : (16 : Nat) ^ i.val ≤ 16 ^ 15 := Nat.pow_le_pow_right (by decide) (by omega)
        have h1615 : (16 : Nat) ^ 15 = 2 ^ 60 := by norm_num
        omega
      simp only
      step as ⟨a1, ha1, _⟩
      simp only [lift, bind_ok]
      have ha3v : (a1 ||| core.convert.num.FromU64U8.from v).val = 16 * acc.val + v.val := by
        rw [UScalar.val_or, ha1, core.convert.num.FromU64U8.from_val_eq]
        have hs := u64_size
        have : (acc.val <<< 4) % U64.size = acc.val <<< 4 := by
          rw [hs, Nat.shiftLeft_eq]
          apply Nat.mod_eq_of_lt
          have : (2:Nat)^64 = 2^60 * 2^4 := by norm_num
          omega
        rw [this, or_shift4 _ _ hv16]
      have hjv : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
        rw [core.num.Usize.wrapping_add_val_eq]
        apply Nat.mod_eq_of_lt
        have := text.property; simp [Usize.size] at *; scalar_tac
      have := ih (text.length - (core.num.Usize.wrapping_add i 1#usize).val) (by omega)
        (core.num.Usize.wrapping_add i 1#usize) (a1 ||| core.convert.num.FromU64U8.from v) rfl
        (by omega)
        (by rw [hjv, htake]
            simp only [absChars, List.map_append, List.all_append, List.map_cons, List.map_nil,
              List.all_cons, List.all_nil, hhex, Bool.and_true]
            simpa only [absChars] using hall)
        (by rw [hjv, htake, ha3v, hacc, hv]
            simp only [absChars, List.map_append, List.map_cons, List.map_nil, hexFold_append])
      exact this
  · have hge : text.val.length ≤ i.val := by simp [Slice.length] at hin; omega
    rw [List.getElem?_eq_none hge]
    simp only
    have hi' : i.val = text.val.length := by simp [Slice.length] at hi; omega
    rw [hi', List.take_length] at hall hacc
    simp [hall, hacc]

/-- The exact refusal of a bounded field reading. -/
def fieldError (w : Nat) (s : List Char) : Option hex.HexError :=
  if ¬ (0 < s.length ∧ s.length ≤ w) then some .InvalidLength
  else if s.all Char.isHexDigit then none else some .InvalidDigit

theorem decode_bounded_spec (text : Slice U8) (mx : Usize) (hmx : mx.val ≤ 16) :
    hex.decode_bounded text mx ⦃ r => (okValue r).map (·.val) = Hex.read? mx.val (absChars text.val) ∧
      errValue r = fieldError mx.val (absChars text.val) ∧
      ∀ v ∈ okValue r, v.val < 16 ^ text.length ∧ text.length ≤ mx.val ⦄ := by
  unfold hex.decode_bounded
  simp only [core.slice.Slice.is_empty, bind_ok]
  have hlenv : text.length = (absChars text.val).length := by simp [absChars, Slice.length]
  split
  · rename_i h
    have h0 : text.length = 0 := by simpa using h
    simp [Hex.read?, fieldError, ← hlenv, h0]
  · rename_i h
    have h0 : 0 < text.length := by
      have : ¬ text.length = 0 := by simpa using h
      omega
    split
    · rename_i h2
      have : ¬ text.length ≤ mx.val := by scalar_tac
      simp [Hex.read?, fieldError, ← hlenv, this]
    · rename_i h2
      have hle : text.length ≤ mx.val := by scalar_tac
      have hl16 : text.length ≤ 16 := by omega
      have := decode_bounded_loop_spec text hl16 _ 0#usize 0#u64 rfl (by simp)
        (by simp [absChars]) (by simp [absChars, hexFold])
      apply WP.spec_mono this
      intro r ⟨hr, he⟩
      refine ⟨?_, ?_, ?_⟩
      · rw [hr]
        simp only [Hex.read?, ← hlenv, h0, hle, true_and]
        rfl
      · rw [he]
        simp only [fieldError, ← hlenv, h0, hle, and_self, not_true_eq_false, ↓reduceIte]
      · intro v hv
        cases r with
        | Err e => simp at hv
        | Ok w =>
          simp only [okValue_ok, Option.mem_def, Option.some.injEq] at hv
          subst hv
          simp only [okValue_ok, Option.map_some] at hr
          split at hr
          · rename_i hall
            simp only [Option.some.injEq] at hr
            rw [hr]
            have := hexFold_lt text.val hall
            exact ⟨by simpa [Slice.length] using this, hle⟩
          · simp at hr

theorem decode_cast_lt {mx : Nat} {text : Slice U8} {v : U64}
    (h : v.val < 16 ^ text.length ∧ text.length ≤ mx) : v.val < 16 ^ mx :=
  Nat.lt_of_lt_of_le h.1 (Nat.pow_le_pow_right (by decide) h.2)

theorem decode_u16_spec (text : Slice U8) :
    hex.decode_u16 text ⦃ r => (okValue r).map (·.val) = Hex.read? 4 (absChars text.val) ∧
      errValue r = fieldError 4 (absChars text.val) ⦄ := by
  unfold hex.decode_u16
  step with decode_bounded_spec text 4#usize (by simp) as ⟨o, ho, he, hb⟩
  cases o with
  | Err e => simpa using ⟨ho, he⟩
  | Ok v =>
    have hv : v.val < 2 ^ 16 := by have := decode_cast_lt (hb v rfl); simpa using this
    simp only [lift, bind_ok, u64_to_le_bytes_0, u64_to_le_bytes_1, WP.spec_ok, okValue_ok,
      errValue_ok, Option.map_some] at ho he ⊢
    refine ⟨?_, he⟩
    rw [← ho, u16_from_le_bytes_val, leOctet_val, leOctet_val]
    congr 1; omega

theorem decode_u32_spec (text : Slice U8) :
    hex.decode_u32 text ⦃ r => (okValue r).map (·.val) = Hex.read? 8 (absChars text.val) ∧
      errValue r = fieldError 8 (absChars text.val) ⦄ := by
  unfold hex.decode_u32
  step with decode_bounded_spec text 8#usize (by simp) as ⟨o, ho, he, hb⟩
  cases o with
  | Err e => simpa using ⟨ho, he⟩
  | Ok v =>
    have hv : v.val < 2 ^ 32 := by have := decode_cast_lt (hb v rfl); simpa using this
    simp only [lift, bind_ok, u64_to_le_bytes_0, u64_to_le_bytes_1, u64_to_le_bytes_2,
      u64_to_le_bytes_3, WP.spec_ok, okValue_ok, errValue_ok, Option.map_some] at ho he ⊢
    refine ⟨?_, he⟩
    rw [← ho, u32_from_le_bytes_val, leOctet_val, leOctet_val, leOctet_val, leOctet_val]
    congr 1; omega

/-! ## Short segments -/

theorem nib16 (v : U16) (k : Nat) :
    ((v.val >>> k) % 2 ^ 8 % 16 : Nat) = (v.val / 2 ^ k) % 16 ∧
      (((v.val >>> k) &&& 15) % 2 ^ 8 : Nat) = (v.val / 2 ^ k) % 16 := by
  have h15 : ∀ x : Nat, x &&& 15 = x % 16 := by
    intro x
    have : (15 : Nat) = 2 ^ 4 - 1 := rfl
    rw [this, Nat.and_two_pow_sub_one_eq_mod]
  rw [Nat.shiftRight_eq_div_pow, h15]
  constructor
  · exact Nat.mod_mod_of_dvd _ (by norm_num)
  · exact Nat.mod_eq_of_lt (by omega)

theorem encode_u16_short_upper_spec (v : U16) :
    hex.encode_u16_short_upper v ⦃ r => absChars (r.1.val.take r.2.val) = Hex.short v.val ∧
      r.2.val = Hex.width v.val ∧ ∀ x ∈ r.1.val.drop r.2.val, x.val = 0 ⦄ := by
  unfold hex.encode_u16_short_upper
  have hv := v.hBounds
  simp only [UScalarTy.U16_numBits_eq] at hv
  simp only [lift, bind_ok]
  step as ⟨a3, ha3, _⟩
  have h3 : (UScalar.cast .U8 a3).val < 16 := by
    rw [UScalar.cast_val_eq, ha3, Nat.shiftRight_eq_div_pow]; simp; omega
  step with digit_spec false _ h3 as ⟨d3, hd3⟩
  step as ⟨a2, ha2, _⟩
  have h2 : (UScalar.cast .U8 (a2 &&& 15#u16)).val < 16 := by
    rw [UScalar.cast_val_eq, UScalar.val_and]
    exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) (Nat.lt_of_le_of_lt Nat.and_le_right (by decide))
  step with digit_spec false _ h2 as ⟨d2, hd2⟩
  step as ⟨a1, ha1, _⟩
  have h1 : (UScalar.cast .U8 (a1 &&& 15#u16)).val < 16 := by
    rw [UScalar.cast_val_eq, UScalar.val_and]
    exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) (Nat.lt_of_le_of_lt Nat.and_le_right (by decide))
  step with digit_spec false _ h1 as ⟨d1, hd1⟩
  have h0 : (UScalar.cast .U8 (v &&& 15#u16)).val < 16 := by
    rw [UScalar.cast_val_eq, UScalar.val_and]
    exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) (Nat.lt_of_le_of_lt Nat.and_le_right (by decide))
  step with digit_spec false _ h0 as ⟨d0, hd0⟩
  have e3 : Char.ofNat d3.val = Hex.digit false (Fin.ofNat 16 (v.val / 16 ^ 3)) := by
    rw [hd3, Char.ofNat_toNat]; congr 1; apply Fin.ext
    simp only [Fin.val_ofNat, UScalar.cast_val_eq, ha3, UScalarTy.U8_numBits_eq]
    rw [(nib16 v 12).1]; norm_num
  have e2 : Char.ofNat d2.val = Hex.digit false (Fin.ofNat 16 (v.val / 16 ^ 2)) := by
    rw [hd2, Char.ofNat_toNat]; congr 1; apply Fin.ext
    simp only [Fin.val_ofNat, UScalar.cast_val_eq, UScalar.val_and, ha2, UScalarTy.U8_numBits_eq]
    rw [show (15#u16 : U16).val = 15 from rfl, (nib16 v 8).2]; norm_num
  have e1 : Char.ofNat d1.val = Hex.digit false (Fin.ofNat 16 (v.val / 16 ^ 1)) := by
    rw [hd1, Char.ofNat_toNat]; congr 1; apply Fin.ext
    simp only [Fin.val_ofNat, UScalar.cast_val_eq, UScalar.val_and, ha1, UScalarTy.U8_numBits_eq]
    rw [show (15#u16 : U16).val = 15 from rfl, (nib16 v 4).2]; norm_num
  have e0 : Char.ofNat d0.val = Hex.digit false (Fin.ofNat 16 (v.val / 16 ^ 0)) := by
    rw [hd0, Char.ofNat_toNat]; congr 1; apply Fin.ext
    simp only [Fin.val_ofNat, UScalar.cast_val_eq, UScalar.val_and, UScalarTy.U8_numBits_eq]
    have := (nib16 v 0).2
    simp only [Nat.shiftRight_zero, pow_zero, Nat.div_one] at this ⊢
    rw [show (15#u16 : U16).val = 15 from rfl, this, Nat.mod_mod]
  have hw : Hex.width v.val = 1 ∨ Hex.width v.val = 2 ∨ Hex.width v.val = 3 ∨
      Hex.width v.val = 4 := by
    unfold Hex.width; split_ifs <;> simp
  simp only [Hex.short, Hex.width]
  by_cases c1 : v.val < 16
  · have : v < 16#u16 := by scalar_tac
    simp only [this, ↓reduceIte, WP.spec_ok, c1]
    simp [Array.make_val, absChars, digits_succ_left, e0]
  · have : ¬ v < 16#u16 := by scalar_tac
    simp only [this, ↓reduceIte, c1]
    by_cases c2 : v.val < 256
    · have : v < 256#u16 := by scalar_tac
      simp only [this, ↓reduceIte, WP.spec_ok, c2]
      simp [Array.make_val, absChars, digits_succ_left, e0, e1]
    · have : ¬ v < 256#u16 := by scalar_tac
      simp only [this, ↓reduceIte, c2]
      by_cases c3 : v.val < 4096
      · have : v < 4096#u16 := by scalar_tac
        simp only [this, ↓reduceIte, WP.spec_ok, c3]
        simp [Array.make_val, absChars, digits_succ_left, e0, e1, e2]
      · have : ¬ v < 4096#u16 := by scalar_tac
        simp only [this, ↓reduceIte, WP.spec_ok, c3]
        simp [Array.make_val, absChars, digits_succ_left, e0, e1, e2, e3]

end UpCoreStatusHex
