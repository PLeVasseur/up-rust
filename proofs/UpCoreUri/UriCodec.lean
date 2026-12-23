-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.UUriModel

/-!
# URI rendering & parsing total-correctness refinement proofs (`UpCoreUri.Proofs.UriCodec`)

Covers the public functions of `src/uri/render.rs` and `src/uri/parse.rs`:
- `UriTextBuf::{clone, from_bytes, len, is_empty, as_bytes, as_str}`
- `render::render_to_buf`, `UUri::to_uri_text`
- `parse::parse_bytes`, `UUri::parse`, `FromStr for UUri`
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

def resultToOption {α ε : Type} : core.result.Result α ε → Option α
  | .Ok a => some a
  | .Err _ => none

@[simp] theorem resultToOption_ok {α ε : Type} (a : α) :
    resultToOption (ε := ε) (.Ok a) = some a := rfl

@[simp] theorem resultToOption_err {α ε : Type} (e : ε) :
    resultToOption (α := α) (.Err e) = none := rfl

theorem max_uri_text_len_val : UpCoreStatusHex.uri.MAX_URI_TEXT_LEN.val = 160 := by
  unfold UpCoreStatusHex.uri.MAX_URI_TEXT_LEN; scalar_tac

/-! ## 1. `UriTextBuf` constructors & accessors + array-append algebra -/

theorem absArrayBytes_set_append {n : Usize} (a b : Array U8 n) (pos : Nat) (x : U8)
    (hpos : pos < n.val) (hset : b.val = a.val.set pos x) :
    absArrayBytes b (pos + 1) = absArrayBytes a pos ++ [toUInt8 x] := by
  apply List.ext_getElem
  · rw [absArrayBytes_length b (pos + 1) (by omega), List.length_append,
      absArrayBytes_length a pos (by omega), List.length_singleton]
  · intro k hk1 hk2
    have hklt : k < pos + 1 := by rwa [absArrayBytes_length b (pos + 1) (by omega)] at hk1
    rw [absArrayBytes_getElem b (pos + 1) k hklt (by omega)]
    by_cases hkp : k < pos
    · have hk_lhs : k < (absArrayBytes a pos).length := by rwa [absArrayBytes_length a pos (by omega)]
      rw [List.getElem_append_left hk_lhs, absArrayBytes_getElem a pos k hkp (by omega)]
      congr 1; simp [hset, List.getElem_set, show pos ≠ k by omega]
    · have hkeq : k = pos := by omega
      subst hkeq
      have hk_ge : (absArrayBytes a k).length ≤ k := by rw [absArrayBytes_length a k (by omega)]
      rw [List.getElem_append_right hk_ge]
      simp only [absArrayBytes_length a k (by omega), Nat.sub_self, List.getElem_singleton]
      congr 1
      have hbl : k < a.val.length := by have := a.property; omega
      simp [hset]

private theorem UriTextBuf.from_bytes_loop_unfold
    (bs : Slice U8) (buf : Array U8 160#usize) (idx : Usize) (copied : Bool) :
    UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop bs buf idx copied =
      (do let r ← UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop.body bs buf idx copied
          match r with
          | ControlFlow.cont (buf', idx', copied') =>
            UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop bs buf' idx' copied'
          | ControlFlow.done o => ok o) := by
  rw [UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨buf', idx', copied'⟩ | o <;> rfl

private theorem UriTextBuf.from_bytes_loop_spec
    (bs : Slice U8) (hlen : bs.length ≤ 160) :
    ∀ (t : Nat) (buf : Array U8 160#usize) (idx : Usize),
      bs.length - idx.val = t → (hil : idx.val ≤ bs.length) →
      (∀ k (hk : k < idx.val), buf.val[k]'(by have := buf.property; scalar_tac) =
        bs.val[k]'(by simp only [Slice.length] at hil; omega)) →
      UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop bs buf idx true ⦃ res =>
        res.2 = true ∧
        ∀ k (hk : k < bs.length), res.1.val[k]'(by have := res.1.property; scalar_tac) =
          bs.val[k]'hk ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro buf idx ht hil hinv
  have hmax : bs.length ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [UriTextBuf.from_bytes_loop_unfold]
  unfold UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop.body
  by_cases hilt : idx.val < bs.length
  · have hilt' : idx < Slice.len bs := by scalar_tac
    simp only [hilt', ↓reduceIte]
    step with byte_or_spec bs idx 0#u8 as ⟨cur, hcur⟩
    simp only [hilt, ↓reduceDIte] at hcur
    step with write_byte_spec buf idx cur (by scalar_tac) as ⟨wb, hwrote, hbuf1⟩
    rcases wb with ⟨wrote, buf1⟩; dsimp only at hwrote hbuf1; subst hwrote
    change (do
      let r : ControlFlow (Array U8 160#usize × Usize × Bool) (Array U8 160#usize × Bool) ← (do
        let copied1 ← if true = true then ok true else ok false
        let idx1 ← lift (core.num.Usize.wrapping_add idx 1#usize)
        ok (ControlFlow.cont (buf1, idx1, copied1)))
      match r with
      | ControlFlow.cont (buf', idx', copied') =>
        UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes_loop bs buf' idx' copied'
      | ControlFlow.done o => ok o) ⦃ _ ⦄
    simp only [↓reduceIte, lift, bind_ok]
    set idx1 := core.num.Usize.wrapping_add idx 1#usize
    have hi1 : idx1.val = idx.val + 1 := by simpa [idx1, hu1] using wrapping_add_usize_val idx 1#usize (by omega)
    have hinv1 : ∀ k (hk : k < idx1.val), buf1.val[k]'(by have := buf1.property; scalar_tac) =
        bs.val[k]'(by simp only [Slice.length] at hil hilt; omega) := by
      intro k hk
      simp only [hbuf1, List.getElem_set]
      by_cases hkeq : idx.val = k
      · subst hkeq; simp [hcur]
      · simp only [hkeq, ↓reduceIte]; exact hinv k (by omega)
    exact ih (bs.length - idx1.val) (by omega) buf1 idx1 rfl (by omega) hinv1
  · have hilt' : ¬ idx < Slice.len bs := by scalar_tac
    simp only [hilt', ↓reduceIte, bind_ok, WP.spec_ok]
    exact ⟨trivial, fun k hk => hinv k (by omega)⟩

@[step]
theorem uri_text_buf_clone_spec (x : UpCoreStatusHex.uri.render.UriTextBuf) :
    UpCoreStatusHex.uri.render.UriTextBuf.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  unfold UpCoreStatusHex.uri.render.UriTextBuf.Insts.CoreCloneClone.clone
  step with core.array.CloneArray.clone_spec core.clone.CloneU8 x.octets (by intro b _; rfl) as ⟨o, ho⟩
  subst ho
  simp [lift]

@[step]
theorem UriTextBuf.from_bytes_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes bs ⦃ r =>
      match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some _ =>
        if bs.length ≤ 160 then
          ∃ buf, r = .Ok buf ∧ UriTextWf buf ∧ absUriText buf = absBytes bs
        else
          r = .Err .TextTooLong ⦄ := by
  unfold UpCoreStatusHex.uri.render.UriTextBuf.impl.from_bytes
  have h160 : UpCoreStatusHex.uri.MAX_URI_TEXT_LEN.val = 160 := max_uri_text_len_val
  step with is_valid_utf8_spec bs as ⟨bu, hbu⟩
  cases hutf : String.fromUTF8? (toByteArray (absBytes bs)) with
  | none => rw [hutf] at hbu; simp [hbu]
  | some s =>
    rw [hutf] at hbu; simp only [Option.isSome_some] at hbu
    simp only [hbu, ↓reduceIte]
    by_cases hgt : bs.length > 160
    · have hgt' : Slice.len bs > UpCoreStatusHex.uri.MAX_URI_TEXT_LEN := by
        change (Slice.len bs).val > UpCoreStatusHex.uri.MAX_URI_TEXT_LEN.val; rw [slice_len_val]; omega
      simp [hgt', show ¬ bs.length ≤ 160 by omega]
    · have hgt' : ¬ Slice.len bs > UpCoreStatusHex.uri.MAX_URI_TEXT_LEN := by
        change ¬ (Slice.len bs).val > UpCoreStatusHex.uri.MAX_URI_TEXT_LEN.val; rw [slice_len_val]; omega
      have hle : bs.length ≤ 160 := by omega
      simp only [hgt', hle, ↓reduceIte]
      have hloop := UriTextBuf.from_bytes_loop_spec bs hle bs.length (Array.repeat 160#usize 0#u8) 0#usize
        (by scalar_tac) (by scalar_tac) (by intro k hk; scalar_tac)
      step with hloop as ⟨buf1, copied, hcop, hbytes⟩
      subst hcop
      simp only [↓reduceIte, lift, bind_ok, WP.spec_ok]
      have hcast : (UScalar.cast .U8 (Slice.len bs)).val = bs.length := by
        rw [UScalar.cast_val_eq, slice_len_val]
        exact Nat.mod_eq_of_lt (by change bs.length < 2 ^ 8; omega)
      have habs : absUriText { octets := buf1, byte_len := UScalar.cast .U8 (Slice.len bs) } = absBytes bs := by
        apply List.ext_getElem
        · unfold absUriText
          rw [hcast, absArrayBytes_length buf1 bs.length (by scalar_tac), absBytes_length]
        · intro k hk1 hk2
          have hklt : k < bs.length := by rwa [absBytes_length] at hk2
          unfold absUriText
          change (absArrayBytes buf1 (UScalar.cast .U8 (Slice.len bs)).val)[k]'(by
            rw [hcast, absArrayBytes_length buf1 bs.length (by scalar_tac)]; exact hklt) = _
          simp only [hcast]
          rw [absArrayBytes_getElem buf1 bs.length k hklt (by scalar_tac), hbytes k hklt,
            absBytes_getElem bs k hklt]
      have hvalid : (toByteArray (absArrayBytes buf1 (UScalar.cast .U8 (Slice.len bs)).val)).IsValidUTF8 := by
        change (toByteArray (absUriText { octets := buf1, byte_len := UScalar.cast .U8 (Slice.len bs) })).IsValidUTF8
        rw [habs]
        simp only [String.fromUTF8?] at hutf; split at hutf
        · assumption
        · cases hutf
      exact ⟨_, rfl, ⟨by dsimp only; omega, hvalid⟩, habs⟩

@[step]
theorem UriTextBuf.len_spec (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    UpCoreStatusHex.uri.render.UriTextBuf.impl.len r ⦃ n => n.val = r.byte_len.val ⦄ := by
  unfold UpCoreStatusHex.uri.render.UriTextBuf.impl.len
  simp only [WP.spec_ok]
  rw [UScalar.cast_val_eq]
  have h1 : r.byte_len.val < 2 ^ UScalarTy.Usize.numBits := by have := r.byte_len.hBounds; scalar_tac
  exact Nat.mod_eq_of_lt h1

@[step]
theorem UriTextBuf.is_empty_spec (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    UpCoreStatusHex.uri.render.UriTextBuf.impl.is_empty r ⦃ b => b = (r.byte_len.val == 0) ⦄ := by
  unfold UpCoreStatusHex.uri.render.UriTextBuf.impl.is_empty
  simp only [WP.spec_ok]
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq]
  constructor
  · intro h; rw [h]; rfl
  · intro h; exact UScalar.eq_of_val_eq h

/-- `UriTextBuf::as_bytes` lends exactly the active bytes. The empty fallback needs
`byte_len > 160`, which `UriTextWf` (kept by every constructor) excludes. -/
@[step]
theorem UriTextBuf.as_bytes_spec (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    UpCoreStatusHex.uri.render.UriTextBuf.impl.as_bytes r ⦃ s =>
      absBytes s = if r.byte_len.val ≤ 160 then absUriText r else [] ⦄ := by
  unfold UpCoreStatusHex.uri.render.UriTextBuf.impl.as_bytes
  simp only [lift, bind_ok]
  have hcast : (UScalar.cast .Usize r.byte_len).val = r.byte_len.val := by
    rw [UScalar.cast_val_eq]
    have h1 : r.byte_len.val < 2 ^ UScalarTy.Usize.numBits := by have := r.byte_len.hBounds; scalar_tac
    exact Nat.mod_eq_of_lt h1
  have hlen_s : r.octets.to_slice.length = 160 := by
    simp [Array.to_slice, Slice.from_val, Slice.length]
  unfold core.slice.Slice.get core.slice.index.SliceIndexRangeToUsizeSlice
    core.slice.index.SliceIndexRangeToUsizeSlice.get
  by_cases hle : r.byte_len.val ≤ 160
  · have hcond : (UScalar.cast .Usize r.byte_len).val ≤ r.octets.to_slice.length := by omega
    simp only [hcond, hle, ↓reduceIte, bind_ok, WP.spec_ok]
    simp [absBytes, absUriText, absArrayBytes, Array.to_slice, Slice.from_val, List.slice,
      List.map_take, hcast]
  · have hcond : ¬ (UScalar.cast .Usize r.byte_len).val ≤ r.octets.to_slice.length := by omega
    simp only [hcond, hle, ↓reduceIte, bind_ok, WP.spec_ok]
    exact absBytes_empty_slice

/-- `UriTextBuf::as_str` is the text. Both fallbacks need a value that breaks `UriTextWf`, which
no constructor builds. -/
@[step]
theorem UriTextBuf.as_str_spec (r : UpCoreStatusHex.uri.render.UriTextBuf) :
    UpCoreStatusHex.uri.render.UriTextBuf.impl.as_str r ⦃ t =>
      (UriTextWf r → absBytes t = absUriText r ∧ (toByteArray (absBytes t)).IsValidUTF8) ∧
      (¬ UriTextWf r → absBytes t = []) ⦄ := by
  unfold UpCoreStatusHex.uri.render.UriTextBuf.impl.as_str
  step with UriTextBuf.as_bytes_spec r as ⟨s, hs⟩
  step with from_utf8_spec s as ⟨x, hx⟩
  by_cases hle : r.byte_len.val ≤ 160
  · simp only [hle, ↓reduceIte] at hs
    rw [hs] at hx
    by_cases hv : (toByteArray (absUriText r)).IsValidUTF8
    · simp only [hv, ↓reduceIte] at hx
      subst hx
      exact (WP.spec_ok _).mpr ⟨fun _ => ⟨hs, by rw [hs]; exact hv⟩, fun h => absurd ⟨hle, hv⟩ h⟩
    · simp only [hv, ↓reduceIte] at hx
      subst hx
      exact (WP.spec_ok _).mpr ⟨fun h => absurd h.2 hv, fun _ => absBytes_empty_str⟩
  · simp only [hle, ↓reduceIte] at hs
    rw [hs] at hx
    have hv : (toByteArray []).IsValidUTF8 := isValidUTF8_of_ascii [] (by intro b h; cases h)
    simp only [hv, ↓reduceIte] at hx
    subst hx
    exact (WP.spec_ok _).mpr ⟨fun h => absurd h.1 hle, fun _ => hs⟩

def asciiToBytes (cs : List Char) : List UInt8 := cs.map fun c => UInt8.ofNat c.toNat

@[simp] theorem asciiToBytes_nil : asciiToBytes [] = [] := rfl
@[simp] theorem asciiToBytes_cons (c : Char) (cs : List Char) :
    asciiToBytes (c :: cs) = UInt8.ofNat c.toNat :: asciiToBytes cs := rfl
@[simp] theorem asciiToBytes_append (l1 l2 : List Char) :
    asciiToBytes (l1 ++ l2) = asciiToBytes l1 ++ asciiToBytes l2 := List.map_append
@[simp] theorem asciiToBytes_length (cs : List Char) : (asciiToBytes cs).length = cs.length :=
  List.length_map _

theorem toUInt8_eq_asciiToByte (x : U8) (hx : x.val < 128) :
    toUInt8 x = UInt8.ofNat (Char.ofNat x.val).toNat := by
  rw [char_ofNat_toNat_of_lt x.val (by omega)]; rfl

theorem string_toUTF8_toList_ascii (cs : List Char) (h : ∀ c ∈ cs, c.toNat < 128) :
    (String.ofList cs).toUTF8.toList = asciiToBytes cs := by
  have h1 : (String.ofList cs).toByteArray = List.utf8Encode cs := String.toByteArray_ofList
  rw [byteArray_toList_eq_data]
  simp only [String.toUTF8, h1, List.utf8Encode, list_toByteArray_eq, toByteArray, List.toList_toArray]
  clear h1
  induction cs with
  | nil => rfl
  | cons c cs ih =>
    have hc := h c List.mem_cons_self
    have heq := utf8EncodeChar_ascii (UInt8.ofNat c.toNat) (by
      rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]; exact hc)
    have hch : Char.ofNat (UInt8.ofNat c.toNat).toNat = c := by
      rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]; exact Char.ofNat_toNat c
    rw [hch] at heq
    simp only [List.flatMap_cons, heq, List.singleton_append, asciiToBytes_cons]
    congr 1
    exact ih (fun x hx => h x (List.mem_cons_of_mem c hx))

theorem asciiToBytes_isAscii (cs : List Char) (h : ∀ c ∈ cs, c.toNat < 128) :
    isAsciiBytes (asciiToBytes cs) := by
  intro b hb
  obtain ⟨c, hc, rfl⟩ := List.mem_map.mp hb
  have := h c hc
  rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]; exact this

/-! ## 2. `copy_authority_to_text`, `write_short_hex_u16`, `render_to_buf`, `UUri::to_uri_text` -/

private theorem copy_authority_to_text_loop_unfold
    (src : Array U8 128#usize) (span_len : Usize) (dst : Array U8 160#usize)
    (idx cursor : Usize) (copied : Bool) :
    UpCoreStatusHex.uri.render.copy_authority_to_text_loop src span_len dst idx cursor copied =
      (do let r ← UpCoreStatusHex.uri.render.copy_authority_to_text_loop.body src span_len dst idx cursor copied
          match r with
          | ControlFlow.cont (dst', idx', cursor', copied') =>
            UpCoreStatusHex.uri.render.copy_authority_to_text_loop src span_len dst' idx' cursor' copied'
          | ControlFlow.done res => ok res) := by
  rw [UpCoreStatusHex.uri.render.copy_authority_to_text_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨dst', idx', cursor', copied'⟩ | res <;> rfl

private theorem copy_authority_to_text_loop_spec
    (src : Array U8 128#usize) (span_len : Usize) (hlen : span_len.val ≤ 128) :
    ∀ (t : Nat) (dst : Array U8 160#usize) (idx cursor : Usize),
      span_len.val - idx.val = t → idx.val ≤ span_len.val → cursor.val + (span_len.val - idx.val) ≤ 160 →
      UpCoreStatusHex.uri.render.copy_authority_to_text_loop src span_len dst idx cursor true ⦃ res =>
        res.2.2 = true ∧
        res.2.1.val = cursor.val + (span_len.val - idx.val) ∧
        absArrayBytes res.1 res.2.1.val =
          absArrayBytes dst cursor.val ++ (absArrayBytes src span_len.val).drop idx.val ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro dst idx cursor ht hil hp
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hmax : 160 ≤ Usize.max := by scalar_tac
  rw [copy_authority_to_text_loop_unfold]
  unfold UpCoreStatusHex.uri.render.copy_authority_to_text_loop.body
  by_cases hilt : idx.val < span_len.val
  · have hilt' : idx < span_len := by scalar_tac
    simp only [hilt', ↓reduceIte]
    step with array_byte_or_spec src idx 0#u8 (by scalar_tac) as ⟨b, hb⟩
    step with write_byte_spec dst cursor b (by scalar_tac) as ⟨wb, hwrote, hdst1⟩
    rcases wb with ⟨wrote, dst1⟩; dsimp only at hwrote hdst1; subst hwrote
    change (do
      let r : ControlFlow (Array U8 160#usize × Usize × Usize × Bool) (Array U8 160#usize × Usize × Bool) ← (do
        if true = true then
          let cursor1 ← lift (core.num.Usize.wrapping_add cursor 1#usize)
          let idx1 ← lift (core.num.Usize.wrapping_add idx 1#usize)
          ok (ControlFlow.cont (dst1, idx1, cursor1, true))
        else ok (ControlFlow.cont (dst1, idx, cursor, false)))
      match r with
      | ControlFlow.cont (dst', idx', cursor', copied') =>
        UpCoreStatusHex.uri.render.copy_authority_to_text_loop src span_len dst' idx' cursor' copied'
      | ControlFlow.done res => ok res) ⦃ _ ⦄
    simp only [↓reduceIte, lift, bind_ok]
    set cursor1 := core.num.Usize.wrapping_add cursor 1#usize
    set idx1 := core.num.Usize.wrapping_add idx 1#usize
    have hp1 : cursor1.val = cursor.val + 1 := by
      simpa [cursor1, hu1] using wrapping_add_usize_val cursor 1#usize (by omega)
    have hi1 : idx1.val = idx.val + 1 := by
      simpa [idx1, hu1] using wrapping_add_usize_val idx 1#usize (by omega)
    have hrec := ih (span_len.val - idx1.val) (by omega) dst1 idx1 cursor1 rfl (by omega) (by omega)
    exact WP.spec_mono hrec fun res ⟨hcop, hpos, habs⟩ => by
      refine ⟨hcop, by omega, ?_⟩
      have happ := absArrayBytes_set_append dst dst1 cursor.val b (by scalar_tac) hdst1
      have hdrop : (absArrayBytes src span_len.val).drop idx.val =
          toUInt8 b :: (absArrayBytes src span_len.val).drop idx1.val := by
        have hil' : idx.val < (absArrayBytes src span_len.val).length := by
          rw [absArrayBytes_length src span_len.val (by scalar_tac)]; exact hilt
        rw [List.drop_eq_getElem_cons hil', absArrayBytes_getElem src span_len.val idx.val hilt (by scalar_tac),
          hi1, hb]
      rw [habs, hp1, happ, hdrop, List.append_assoc, List.singleton_append]
  · have hilt' : ¬ idx < span_len := by scalar_tac
    have hieq : idx.val = span_len.val := by omega
    simp only [hilt', ↓reduceIte, bind_ok, WP.spec_ok]
    refine ⟨trivial, by omega, ?_⟩
    have hdrop : (absArrayBytes src span_len.val).drop idx.val = [] := by
      apply List.drop_eq_nil_of_le
      rw [absArrayBytes_length src span_len.val (by scalar_tac)]; omega
    rw [hdrop, List.append_nil]

@[step]
theorem copy_authority_to_text_spec
    (src : Array U8 128#usize) (span_len : Usize) (dst : Array U8 160#usize) (pos : Usize)
    (hlen : span_len.val ≤ 128) (hpos : pos.val + span_len.val ≤ 160) :
    UpCoreStatusHex.uri.render.copy_authority_to_text src span_len dst pos ⦃ res =>
      ∃ p, res.1 = .Ok p ∧ p.val = pos.val + span_len.val ∧
        absArrayBytes res.2 p.val = absArrayBytes dst pos.val ++ absArrayBytes src span_len.val ⦄ := by
  unfold UpCoreStatusHex.uri.render.copy_authority_to_text
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  have hngt : ¬ span_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
    change ¬ span_len.val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
  simp only [hngt, ↓reduceIte]
  have hloop := copy_authority_to_text_loop_spec src span_len hlen span_len.val dst 0#usize pos
    (by scalar_tac) (by scalar_tac) (by scalar_tac)
  step with hloop as ⟨dst1, cursor, copied, hcop, hp, ha⟩
  subst hcop
  simp only [usize_zero_val, Nat.sub_zero, List.drop_zero] at hp ha
  simp only [↓reduceIte, WP.spec_ok]
  exact ⟨cursor, rfl, hp, ha⟩

private theorem u16_shr_val (n : U16) (k : U32) (hk : k.val < 16) :
    (core.num.U16.wrapping_shr n k).val = n.val / 2 ^ k.val := by
  simp only [core.num.U16.wrapping_shr, UScalar.wrapping_shr, UScalar.val, BitVec.toNat_ushiftRight]
  have hmod : k.val % 16 = k.val := Nat.mod_eq_of_lt hk
  change n.val >>> (k.val % 16) = n.val / 2 ^ k.val
  rw [hmod, Nat.shiftRight_eq_div_pow]

private theorem fin16_ofNat_cast_u8_u16 (x : U16) :
    Fin.ofNat 16 (UScalar.cast .U8 x).val = Fin.ofNat 16 x.val := by
  apply Fin.ext
  rw [Fin.val_ofNat, Fin.val_ofNat, UScalar.cast_val_eq]
  change (x.val % 256) % 16 = x.val % 16
  omega

private theorem hex_digit_ascii (d : Fin 16) :
    (UPProtocol.Basics.Hex.digit false d).toNat < 128 := by
  unfold UPProtocol.Basics.Hex.digit
  have hd := d.isLt
  split
  · rw [char_ofNat_toNat_of_lt _ (by omega)]; omega
  · simp only [Bool.false_eq_true, ↓reduceIte]
    rw [char_ofNat_toNat_of_lt _ (by omega)]; omega

theorem hex_short_ascii (n : Nat) :
    ∀ c ∈ UPProtocol.Basics.Hex.short n, c.toNat < 128 := by
  unfold UPProtocol.Basics.Hex.short UPProtocol.Basics.Hex.width
  have hgo : ∀ w m, ∀ c ∈ UPProtocol.Basics.Hex.digits false w m, c.toNat < 128 := by
    intro w
    induction w with
    | zero => intro _ _ hc; cases hc
    | succ w ih =>
      intro m c hc
      simp only [UPProtocol.Basics.Hex.digits, List.mem_append, List.mem_singleton] at hc
      rcases hc with h1 | rfl
      · exact ih _ _ h1
      · exact hex_digit_ascii _
  exact hgo _ _

theorem hex_short_length_le_4 (n : Nat) : (UPProtocol.Basics.Hex.short n).length ≤ 4 := by
  unfold UPProtocol.Basics.Hex.short UPProtocol.Basics.Hex.width
  have hlen : ∀ w m, (UPProtocol.Basics.Hex.digits false w m).length = w := by
    intro w; induction w with
    | zero => intro _; rfl
    | succ w ih => intro m; simp [UPProtocol.Basics.Hex.digits, ih]
  rw [hlen]; split <;> (try split) <;> (try split) <;> omega

@[step]
theorem write_short_hex_u16_spec (buf : Array U8 160#usize) (pos : Usize) (n : U16)
    (hpos : pos.val + 4 ≤ 160) :
    UpCoreStatusHex.uri.render.write_short_hex_u16 buf pos n ⦃ res =>
      ∃ p, res.1 = .Ok p ∧
        p.val = pos.val + (UPProtocol.Basics.Hex.short n.val).length ∧
        absArrayBytes res.2 p.val =
          absArrayBytes buf pos.val ++ asciiToBytes (UPProtocol.Basics.Hex.short n.val) ⦄ := by
  have hmax : 160 ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hu2 : (2#usize).val = 2 := by scalar_tac
  have hu3 : (3#usize).val = 3 := by scalar_tac
  have hu4 : (4#usize).val = 4 := by scalar_tac
  unfold UpCoreStatusHex.uri.render.write_short_hex_u16
  by_cases h1 : n.val < 16
  · have h1' : n < 16#u16 := h1
    simp only [h1', ↓reduceIte, lift, bind_ok]
    step with upper_hex_byte_spec (UScalar.cast .U8 n) as ⟨b0, hb0, hb0a⟩
    step with write_byte_spec buf pos b0 (by scalar_tac) as ⟨w0, buf1, hw0, hbuf1⟩
    subst hw0
    simp only [↓reduceIte, lift, bind_ok, WP.spec_ok]
    have hp1 : (core.num.Usize.wrapping_add pos 1#usize).val = pos.val + 1 := by
      simpa [hu1] using wrapping_add_usize_val pos 1#usize (by omega)
    have hshort : UPProtocol.Basics.Hex.short n.val = [UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 n.val)] := by
      simp [UPProtocol.Basics.Hex.short, UPProtocol.Basics.Hex.width, h1, UPProtocol.Basics.Hex.digits]
    rw [hshort]
    refine ⟨_, rfl, by simpa using hp1, ?_⟩
    rw [hp1, absArrayBytes_set_append buf buf1 pos.val b0 (by scalar_tac) hbuf1]
    congr 1; simp only [asciiToBytes_cons, asciiToBytes_nil]
    congr 1; rw [toUInt8_eq_asciiToByte b0 hb0a, hb0, fin16_ofNat_cast_u8_u16]
  · have h1' : ¬ n < 16#u16 := h1
    simp only [h1', ↓reduceIte]
    by_cases h2 : n.val < 256
    · have h2' : n < 256#u16 := h2
      simp only [h2', ↓reduceIte, lift, bind_ok]
      step with upper_hex_byte_spec (UScalar.cast .U8 (core.num.U16.wrapping_shr n 4#u32)) as ⟨b0, hb0, hb0a⟩
      step with write_byte_spec buf pos b0 (by scalar_tac) as ⟨w0, buf1, hw0, hbuf1⟩
      subst hw0
      simp only [↓reduceIte, lift, bind_ok]
      set p1 := core.num.Usize.wrapping_add pos 1#usize
      have hp1 : p1.val = pos.val + 1 := by simpa [p1, hu1] using wrapping_add_usize_val pos 1#usize (by omega)
      step with upper_hex_byte_spec (UScalar.cast .U8 n) as ⟨b1, hb1, hb1a⟩
      step with write_byte_spec buf1 p1 b1 (by scalar_tac) as ⟨w1, buf2, hw1, hbuf2⟩
      subst hw1
      simp only [↓reduceIte, lift, bind_ok, WP.spec_ok]
      have hp2 : (core.num.Usize.wrapping_add pos 2#usize).val = pos.val + 2 := by
        simpa [hu2] using wrapping_add_usize_val pos 2#usize (by omega)
      have hshort : UPProtocol.Basics.Hex.short n.val =
          [UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 (n.val / 16)),
           UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 n.val)] := by
        simp [UPProtocol.Basics.Hex.short, UPProtocol.Basics.Hex.width, h1, h2, UPProtocol.Basics.Hex.digits]
      rw [hshort]
      refine ⟨_, rfl, by simpa using hp2, ?_⟩
      have ha1 := absArrayBytes_set_append buf buf1 pos.val b0 (by scalar_tac) hbuf1
      have ha2 := absArrayBytes_set_append buf1 buf2 p1.val b1 (by scalar_tac) hbuf2
      rw [hp2, show pos.val + 2 = p1.val + 1 by omega, ha2, hp1, ha1, List.append_assoc]
      congr 1; simp only [List.singleton_append, asciiToBytes_cons, asciiToBytes_nil]
      have hshr4 : (core.num.U16.wrapping_shr n 4#u32).val = n.val / 16 := u16_shr_val n 4#u32 (by decide)
      congr 1
      · rw [toUInt8_eq_asciiToByte b0 hb0a, hb0, fin16_ofNat_cast_u8_u16, hshr4]
      · congr 1; rw [toUInt8_eq_asciiToByte b1 hb1a, hb1, fin16_ofNat_cast_u8_u16]
    · have h2' : ¬ n < 256#u16 := h2
      simp only [h2', ↓reduceIte]
      by_cases h3 : n.val < 4096
      · have h3' : n < 4096#u16 := h3
        simp only [h3', ↓reduceIte, lift, bind_ok]
        step with upper_hex_byte_spec (UScalar.cast .U8 (core.num.U16.wrapping_shr n 8#u32)) as ⟨b0, hb0, hb0a⟩
        step with write_byte_spec buf pos b0 (by scalar_tac) as ⟨w0, buf1, hw0, hbuf1⟩
        subst hw0
        simp only [↓reduceIte, lift, bind_ok]
        set p1 := core.num.Usize.wrapping_add pos 1#usize
        have hp1 : p1.val = pos.val + 1 := by simpa [p1, hu1] using wrapping_add_usize_val pos 1#usize (by omega)
        step with upper_hex_byte_spec (UScalar.cast .U8 (core.num.U16.wrapping_shr n 4#u32)) as ⟨b1, hb1, hb1a⟩
        step with write_byte_spec buf1 p1 b1 (by scalar_tac) as ⟨w1, buf2, hw1, hbuf2⟩
        subst hw1
        simp only [↓reduceIte, lift, bind_ok]
        set p2 := core.num.Usize.wrapping_add pos 2#usize
        have hp2 : p2.val = pos.val + 2 := by simpa [p2, hu2] using wrapping_add_usize_val pos 2#usize (by omega)
        step with upper_hex_byte_spec (UScalar.cast .U8 n) as ⟨b2, hb2, hb2a⟩
        step with write_byte_spec buf2 p2 b2 (by scalar_tac) as ⟨w2, buf3, hw2, hbuf3⟩
        subst hw2
        simp only [↓reduceIte, lift, bind_ok, WP.spec_ok]
        have hp3 : (core.num.Usize.wrapping_add pos 3#usize).val = pos.val + 3 := by
          simpa [hu3] using wrapping_add_usize_val pos 3#usize (by omega)
        have hshort : UPProtocol.Basics.Hex.short n.val =
            [UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 (n.val / 256)),
             UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 (n.val / 16)),
             UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 n.val)] := by
          simp [UPProtocol.Basics.Hex.short, UPProtocol.Basics.Hex.width, h1, h2, h3,
            UPProtocol.Basics.Hex.digits, Nat.div_div_eq_div_mul]
        rw [hshort]
        refine ⟨_, rfl, by simpa using hp3, ?_⟩
        have ha1 := absArrayBytes_set_append buf buf1 pos.val b0 (by scalar_tac) hbuf1
        have ha2 := absArrayBytes_set_append buf1 buf2 p1.val b1 (by scalar_tac) hbuf2
        have ha3 := absArrayBytes_set_append buf2 buf3 p2.val b2 (by scalar_tac) hbuf3
        rw [hp3, show pos.val + 3 = p2.val + 1 by omega, ha3, show p2.val = p1.val + 1 by omega, ha2, hp1, ha1,
          List.append_assoc, List.append_assoc]
        congr 1; simp only [List.singleton_append, asciiToBytes_cons, asciiToBytes_nil]
        have hshr8 : (core.num.U16.wrapping_shr n 8#u32).val = n.val / 256 := u16_shr_val n 8#u32 (by decide)
        have hshr4 : (core.num.U16.wrapping_shr n 4#u32).val = n.val / 16 := u16_shr_val n 4#u32 (by decide)
        congr 1
        · rw [toUInt8_eq_asciiToByte b0 hb0a, hb0, fin16_ofNat_cast_u8_u16, hshr8]
        · congr 1
          · rw [toUInt8_eq_asciiToByte b1 hb1a, hb1, fin16_ofNat_cast_u8_u16, hshr4]
          · congr 1; rw [toUInt8_eq_asciiToByte b2 hb2a, hb2, fin16_ofNat_cast_u8_u16]
      · have h3' : ¬ n < 4096#u16 := h3
        simp only [h3', ↓reduceIte, lift, bind_ok]
        step with upper_hex_byte_spec (UScalar.cast .U8 (core.num.U16.wrapping_shr n 12#u32)) as ⟨b0, hb0, hb0a⟩
        step with write_byte_spec buf pos b0 (by scalar_tac) as ⟨w0, buf1, hw0, hbuf1⟩
        subst hw0
        simp only [↓reduceIte, lift, bind_ok]
        set p1 := core.num.Usize.wrapping_add pos 1#usize
        have hp1 : p1.val = pos.val + 1 := by simpa [p1, hu1] using wrapping_add_usize_val pos 1#usize (by omega)
        step with upper_hex_byte_spec (UScalar.cast .U8 (core.num.U16.wrapping_shr n 8#u32)) as ⟨b1, hb1, hb1a⟩
        step with write_byte_spec buf1 p1 b1 (by scalar_tac) as ⟨w1, buf2, hw1, hbuf2⟩
        subst hw1
        simp only [↓reduceIte, lift, bind_ok]
        set p2 := core.num.Usize.wrapping_add pos 2#usize
        have hp2 : p2.val = pos.val + 2 := by simpa [p2, hu2] using wrapping_add_usize_val pos 2#usize (by omega)
        step with upper_hex_byte_spec (UScalar.cast .U8 (core.num.U16.wrapping_shr n 4#u32)) as ⟨b2, hb2, hb2a⟩
        step with write_byte_spec buf2 p2 b2 (by scalar_tac) as ⟨w2, buf3, hw2, hbuf3⟩
        subst hw2
        simp only [↓reduceIte, lift, bind_ok]
        set p3 := core.num.Usize.wrapping_add pos 3#usize
        have hp3 : p3.val = pos.val + 3 := by simpa [p3, hu3] using wrapping_add_usize_val pos 3#usize (by omega)
        step with upper_hex_byte_spec (UScalar.cast .U8 n) as ⟨b3, hb3, hb3a⟩
        step with write_byte_spec buf3 p3 b3 (by scalar_tac) as ⟨w3, buf4, hw3, hbuf4⟩
        subst hw3
        simp only [↓reduceIte, lift, bind_ok, WP.spec_ok]
        have hp4 : (core.num.Usize.wrapping_add pos 4#usize).val = pos.val + 4 := by
          simpa [hu4] using wrapping_add_usize_val pos 4#usize (by omega)
        have hshort : UPProtocol.Basics.Hex.short n.val =
            [UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 (n.val / 4096)),
             UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 (n.val / 256)),
             UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 (n.val / 16)),
             UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 n.val)] := by
          simp [UPProtocol.Basics.Hex.short, UPProtocol.Basics.Hex.width, h1, h2, h3,
            UPProtocol.Basics.Hex.digits, Nat.div_div_eq_div_mul]
        rw [hshort]
        refine ⟨_, rfl, by simpa using hp4, ?_⟩
        have ha1 := absArrayBytes_set_append buf buf1 pos.val b0 (by scalar_tac) hbuf1
        have ha2 := absArrayBytes_set_append buf1 buf2 p1.val b1 (by scalar_tac) hbuf2
        have ha3 := absArrayBytes_set_append buf2 buf3 p2.val b2 (by scalar_tac) hbuf3
        have ha4 := absArrayBytes_set_append buf3 buf4 p3.val b3 (by scalar_tac) hbuf4
        rw [hp4, show pos.val + 4 = p3.val + 1 by omega, ha4, show p3.val = p2.val + 1 by omega, ha3,
          show p2.val = p1.val + 1 by omega, ha2, hp1, ha1,
          List.append_assoc, List.append_assoc, List.append_assoc]
        congr 1; simp only [List.singleton_append, asciiToBytes_cons, asciiToBytes_nil]
        have hshr12 : (core.num.U16.wrapping_shr n 12#u32).val = n.val / 4096 := u16_shr_val n 12#u32 (by decide)
        have hshr8 : (core.num.U16.wrapping_shr n 8#u32).val = n.val / 256 := u16_shr_val n 8#u32 (by decide)
        have hshr4 : (core.num.U16.wrapping_shr n 4#u32).val = n.val / 16 := u16_shr_val n 4#u32 (by decide)
        congr 1
        · rw [toUInt8_eq_asciiToByte b0 hb0a, hb0, fin16_ofNat_cast_u8_u16, hshr12]
        · congr 1
          · rw [toUInt8_eq_asciiToByte b1 hb1a, hb1, fin16_ofNat_cast_u8_u16, hshr8]
          · congr 1
            · rw [toUInt8_eq_asciiToByte b2 hb2a, hb2, fin16_ofNat_cast_u8_u16, hshr4]
            · congr 1; rw [toUInt8_eq_asciiToByte b3 hb3a, hb3, fin16_ofNat_cast_u8_u16]

/-- Shared tail lemma for writing `/<type>/<inst>/<major>/<res>` into `buf` at `pos ≤ 133`. -/
private theorem render_tail_spec (u : UpCoreStatusHex.uri.UUri) (buf : Array U8 160#usize) (pos : Usize)
    (hpos : pos.val ≤ 133) :
    (do
      let (b7, buf7) ← UpCoreStatusHex.uri.write_byte buf pos 47#u8
      if b7 then
        let i3 ← UpCoreStatusHex.uri.UUri.impl.uentity_type_id u
        let (r1, buf8) ← UpCoreStatusHex.uri.render.write_short_hex_u16 buf7 (core.num.Usize.wrapping_add pos 1#usize) i3
        match r1 with
        | core.result.Result.Ok p1 =>
          let (b8, buf9) ← UpCoreStatusHex.uri.write_byte buf8 p1 47#u8
          if b8 then
            let i5 ← UpCoreStatusHex.uri.UUri.impl.uentity_instance_id u
            let (r2, buf10) ← UpCoreStatusHex.uri.render.write_short_hex_u16 buf9 (core.num.Usize.wrapping_add p1 1#usize) i5
            match r2 with
            | core.result.Result.Ok p2 =>
              let (b9, buf11) ← UpCoreStatusHex.uri.write_byte buf10 p2 47#u8
              if b9 then
                let (r3, buf12) ← UpCoreStatusHex.uri.render.write_short_hex_u16 buf11 (core.num.Usize.wrapping_add p2 1#usize) (UScalar.cast .U16 u.major_field)
                match r3 with
                | core.result.Result.Ok p3 =>
                  let (b10, buf13) ← UpCoreStatusHex.uri.write_byte buf12 p3 47#u8
                  if b10 then
                    let (r4, buf14) ← UpCoreStatusHex.uri.render.write_short_hex_u16 buf13 (core.num.Usize.wrapping_add p3 1#usize) u.resource_field
                    match r4 with
                    | core.result.Result.Ok p4 =>
                      ok (core.result.Result.Ok ({ octets := buf14, byte_len := UScalar.cast .U8 p4 } : UpCoreStatusHex.uri.render.UriTextBuf))
                    | core.result.Result.Err err => ok (core.result.Result.Err err)
                  else ok (core.result.Result.Err UpCoreStatusHex.uri.UUriError.TextTooLong)
                | core.result.Result.Err err => ok (core.result.Result.Err err)
              else ok (core.result.Result.Err UpCoreStatusHex.uri.UUriError.TextTooLong)
            | core.result.Result.Err err => ok (core.result.Result.Err err)
          else ok (core.result.Result.Err UpCoreStatusHex.uri.UUriError.TextTooLong)
        | core.result.Result.Err err => ok (core.result.Result.Err err)
      else ok (core.result.Result.Err UpCoreStatusHex.uri.UUriError.TextTooLong)) ⦃ r =>
      ∃ ru, r = .Ok ru ∧ ru.byte_len.val ≤ 151 ∧
        absUriText ru =
          absArrayBytes buf pos.val ++
          [47] ++ asciiToBytes (UPProtocol.Basics.Hex.short (absUUri u).typeId.val) ++
          [47] ++ asciiToBytes (UPProtocol.Basics.Hex.short (absUUri u).instanceId.val) ++
          [47] ++ asciiToBytes (UPProtocol.Basics.Hex.short (absUUri u).major.val) ++
          [47] ++ asciiToBytes (UPProtocol.Basics.Hex.short (absUUri u).resourceId.val) ⦄ := by
  have hmax : 160 ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  step with write_byte_spec buf pos 47#u8 (by scalar_tac) as ⟨b7, buf7, hb7, hbuf7⟩
  subst hb7
  simp only [↓reduceIte, lift, bind_ok]
  set i2 := core.num.Usize.wrapping_add pos 1#usize
  have hi2 : i2.val = pos.val + 1 := by simpa [i2, hu1] using wrapping_add_usize_val pos 1#usize (by omega)
  step with UUri.uentity_type_id_spec u as ⟨tid, htid⟩
  step with write_short_hex_u16_spec buf7 i2 tid (by omega) as ⟨r1, buf8, p1, hr1, hp1, hbuf8⟩
  subst hr1
  have hlen_t := hex_short_length_le_4 tid.val
  have hp1_le : p1.val ≤ 138 := by rw [hp1, hi2]; omega
  step with write_byte_spec buf8 p1 47#u8 (by scalar_tac) as ⟨b8, buf9, hb8, hbuf9⟩
  subst hb8
  simp only [↓reduceIte, lift, bind_ok]
  set i4 := core.num.Usize.wrapping_add p1 1#usize
  have hi4 : i4.val = p1.val + 1 := by simpa [i4, hu1] using wrapping_add_usize_val p1 1#usize (by omega)
  step with UUri.uentity_instance_id_spec u as ⟨iid, hiid⟩
  step with write_short_hex_u16_spec buf9 i4 iid (by omega) as ⟨r2, buf10, p2, hr2, hp2, hbuf10⟩
  subst hr2
  have hlen_i := hex_short_length_le_4 iid.val
  have hp2_le : p2.val ≤ 143 := by rw [hp2, hi4]; omega
  step with write_byte_spec buf10 p2 47#u8 (by scalar_tac) as ⟨b9, buf11, hb9, hbuf11⟩
  subst hb9
  simp only [↓reduceIte, lift, bind_ok]
  set i6 := core.num.Usize.wrapping_add p2 1#usize
  have hi6 : i6.val = p2.val + 1 := by simpa [i6, hu1] using wrapping_add_usize_val p2 1#usize (by omega)
  have hcast_ver : (UScalar.cast .U16 u.major_field).val = u.major_field.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := u.major_field.hBounds; scalar_tac)
  step with write_short_hex_u16_spec buf11 i6 (UScalar.cast .U16 u.major_field) (by omega)
    as ⟨r3, buf12, p3, hr3, hp3, hbuf12⟩
  subst hr3
  have hlen_v : (UPProtocol.Basics.Hex.short (UScalar.cast .U16 u.major_field).val).length ≤ 2 := by
    rw [hcast_ver]; unfold UPProtocol.Basics.Hex.short UPProtocol.Basics.Hex.width
    have hlt256 : u.major_field.val < 256 := by have := u.major_field.hBounds; simp at this; omega
    split
    · simp [UPProtocol.Basics.Hex.digits]
    · simp [hlt256, UPProtocol.Basics.Hex.digits]
  have hp3_le : p3.val ≤ 146 := by rw [hp3, hi6]; omega
  step with write_byte_spec buf12 p3 47#u8 (by scalar_tac) as ⟨b10, buf13, hb10, hbuf13⟩
  subst hb10
  simp only [↓reduceIte, lift, bind_ok]
  set i8 := core.num.Usize.wrapping_add p3 1#usize
  have hi8 : i8.val = p3.val + 1 := by simpa [i8, hu1] using wrapping_add_usize_val p3 1#usize (by omega)
  step with write_short_hex_u16_spec buf13 i8 u.resource_field (by omega) as ⟨r4, buf14, p4, hr4, hp4, hbuf14⟩
  subst hr4
  have hlen_r := hex_short_length_le_4 u.resource_field.val
  have hp4_le : p4.val ≤ 151 := by rw [hp4, hi8]; omega
  have hcast_len : (UScalar.cast .U8 p4).val = p4.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by scalar_tac)
  simp only [WP.spec_ok]
  refine ⟨_, rfl, by change (UScalar.cast .U8 p4).val ≤ 151; omega, ?_⟩
  unfold absUriText
  rw [hcast_len]
  have ha1 := absArrayBytes_set_append buf buf7 pos.val 47#u8 (by scalar_tac) hbuf7
  have ha2 := absArrayBytes_set_append buf8 buf9 p1.val 47#u8 (by scalar_tac) hbuf9
  have ha3 := absArrayBytes_set_append buf10 buf11 p2.val 47#u8 (by scalar_tac) hbuf11
  have ha4 := absArrayBytes_set_append buf12 buf13 p3.val 47#u8 (by scalar_tac) hbuf13
  rw [hbuf14, hi8, ha4, hbuf12, hi6, ha3, hbuf10, hi4, ha2, hbuf8, hi2, ha1, htid, hiid, hcast_ver]
  have hmaj : u.major_field.val = (absUUri u).major.val := rfl
  have hres : u.resource_field.val = (absUUri u).resourceId.val := rfl
  rw [hmaj, hres]
  simp only [toUInt8, List.append_assoc]; rfl

@[step]
theorem render_to_buf_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.render.render_to_buf u ⦃ r =>
      (resultToOption r).map absUriText = (absUUri u).canonical?.map (fun s => s.toUTF8.toList) ∧
      (u.authority_field.byte_len.val > 128 → r = .Err .AuthorityTooLong) ∧
      (∀ ru, r = .Ok ru → ru.byte_len.val ≤ 151 ∧ UriTextWf ru ∧
        String.fromUTF8? (toByteArray (absUriText ru)) = (absUUri u).canonical?) ⦄ := by
  unfold UpCoreStatusHex.uri.render.render_to_buf UPProtocol.Basics.UUri.canonical?
  simp only [lift, bind_ok]
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  have hcast_al : (UScalar.cast .Usize u.authority_field.byte_len).val = u.authority_field.byte_len.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := u.authority_field.byte_len.hBounds; scalar_tac)
  by_cases hgt : u.authority_field.byte_len.val > 128
  · have hgt' : UScalar.cast .Usize u.authority_field.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change (UScalar.cast .Usize u.authority_field.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    have hwf_f : (absUUri u).wellFormed = false := by
      unfold UPProtocol.Basics.UUri.wellFormed absUUri absAuthority
      simp [show ¬ u.authority_field.byte_len.val ≤ 128 by omega]
    simp [hgt', hwf_f]
  · have hgt' : ¬ UScalar.cast .Usize u.authority_field.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change ¬ (UScalar.cast .Usize u.authority_field.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    have hal128 : u.authority_field.byte_len.val ≤ 128 := by omega
    simp only [hgt', ↓reduceIte]
    step with AuthorityName.is_valid_spec u.authority_field as ⟨ba, hba1, hba2⟩
    cases ba with
    | false =>
      have hwf_f : (absUUri u).wellFormed = false := by
        unfold UPProtocol.Basics.UUri.wellFormed
        have ha : (absUUri u).authorityName = absAuthority u.authority_field := rfl
        rw [ha]
        cases ha1 : decide ((absAuthority u.authority_field).length ≤ 128) <;>
        cases ha2 : ((absAuthority u.authority_field).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority u.authority_field)) <;>
        cases ha3 : (!(absAuthority u.authority_field).toList.contains '/') <;> simp_all
      simp [hwf_f, hgt]
    | true =>
      have hwf_a : AuthorityWf u.authority_field := hba2 rfl
      simp only [↓reduceIte]
      step with EntityId.is_valid_spec u.entity_field as ⟨be, hbe⟩
      cases be with
      | false =>
        have hwf_f : (absUUri u).wellFormed = false := by
          unfold UPProtocol.Basics.UUri.wellFormed
          have : ((absUUri u).instanceId != 0) = false := hbe.symm
          simp [this]
        simp [hwf_f, hgt]
      | true =>
        have hwf_u : (absUUri u).wellFormed = true := by
          unfold UPProtocol.Basics.UUri.wellFormed
          have h1 : (decide ((absAuthority u.authority_field).length ≤ 128) &&
            ((absAuthority u.authority_field).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority u.authority_field)) &&
            !(absAuthority u.authority_field).toList.contains '/') = true := hba1.symm
          simp only [Bool.and_eq_true] at h1
          have h2 : ((absUUri u).instanceId != 0) = true := hbe.symm
          have ha : (absUUri u).authorityName = absAuthority u.authority_field := rfl
          rw [ha, h1.1.1, h1.1.2, h1.2, h2]; rfl
        simp only [↓reduceIte]
        have hmax : 160 ≤ Usize.max := by scalar_tac
        have hu1 : (1#usize).val = 1 := by scalar_tac
        have hu2 : (2#usize).val = 2 := by scalar_tac
        have hu3 : (3#usize).val = 3 := by scalar_tac
        step with write_byte_spec (Array.repeat 160#usize 0#u8) 0#usize 117#u8 (by scalar_tac) as ⟨w0, buf1, hw0, hbuf1⟩
        subst hw0; simp only [↓reduceIte]
        step with write_byte_spec buf1 1#usize 112#u8 (by scalar_tac) as ⟨w1, buf2, hw1, hbuf2⟩
        subst hw1; simp only [↓reduceIte]
        step with write_byte_spec buf2 2#usize 58#u8 (by scalar_tac) as ⟨w2, buf3, hw2, hbuf3⟩
        subst hw2; simp only [↓reduceIte]
        have ha_up : absArrayBytes buf3 3 = [117, 112, 58] := by
          have ha1 := absArrayBytes_set_append (Array.repeat 160#usize 0#u8) buf1 0 117#u8 (by scalar_tac) hbuf1
          have ha2 := absArrayBytes_set_append buf1 buf2 1 112#u8 (by scalar_tac) hbuf2
          have ha3 := absArrayBytes_set_append buf2 buf3 2 58#u8 (by scalar_tac) hbuf3
          rw [ha3, ha2, ha1]; rfl
        have hauth_utf8 : (absAuthority u.authority_field).toUTF8.toList = absAuthorityBytes u.authority_field := by
          obtain ⟨s, hs⟩ : ∃ s, String.fromUTF8? (toByteArray (absAuthorityBytes u.authority_field)) = some s := by
            simp [String.fromUTF8?, hwf_a.2]
          have habs : absAuthority u.authority_field = s := by unfold absAuthority; simp [hal128, hs]
          rw [habs]; exact toUTF8_toList_eq_bytes s _ hs
        have hauth_ascii : ∀ c ∈ (absAuthority u.authority_field).toList, c.toNat < 128 := by
          have hwf' := hwf_u
          unfold UPProtocol.Basics.UUri.wellFormed at hwf'
          simp only [Bool.and_eq_true, Bool.or_eq_true] at hwf'
          rcases hwf'.1.1.2 with hemp | hho
          · intro c hc
            have hsz : (absAuthority u.authority_field).utf8ByteSize = 0 := by
              simp only [String.isEmpty, beq_iff_eq] at hemp; exact hemp
            have hlen := utf8Len_eq_utf8ByteSize (absAuthority u.authority_field)
            cases hl : (absAuthority u.authority_field).toList with
            | nil => rw [hl] at hc; cases hc
            | cons x xs =>
              rw [hl] at hlen; have := char_utf8Size_pos x; simp only [utf8Len_cons] at hlen; omega
          · exact hostOnly_ascii _ hho
        have hauth_bytes_eq : absAuthorityBytes u.authority_field = asciiToBytes (absAuthority u.authority_field).toList := by
          rw [← hauth_utf8, ← String.ofList_toList (s := absAuthority u.authority_field)]
          simpa [String.ofList_toList] using string_toUTF8_toList_ascii (absAuthority u.authority_field).toList hauth_ascii
        have hauth_empty_iff : u.authority_field.byte_len.val = 0 ↔ absAuthority u.authority_field = "" := by
          constructor
          · intro h0
            have : (absAuthority u.authority_field).toList = [] := by
              have hlen := congrArg List.length hauth_bytes_eq
              rw [absAuthorityBytes, absArrayBytes_length u.authority_field.octets u.authority_field.byte_len.val (by scalar_tac),
                asciiToBytes_length, h0] at hlen
              exact List.eq_nil_of_length_eq_zero hlen.symm
            apply String.toList_injective; simpa using this
          · intro heq
            have hlen := congrArg List.length hauth_bytes_eq
            rw [heq, absAuthorityBytes, absArrayBytes_length u.authority_field.octets u.authority_field.byte_len.val (by scalar_tac)] at hlen
            exact hlen
        have hcs_ascii : ∀ c ∈ List.intercalate ['/'] (absUUri u).parts, c.toNat < 128 := by
          intro c hc
          have hmem_inter : ∀ (sep : List Char) (ls : List (List Char)),
              c ∈ List.intercalate sep ls → (∃ p ∈ ls, c ∈ p) ∨ c ∈ sep := by
            intro sep ls
            induction ls with
            | nil => intro h; cases h
            | cons x xs ih =>
              cases xs with
              | nil => intro h; left; exact ⟨x, List.mem_cons_self, by simpa [List.intercalate] using h⟩
              | cons y ys =>
                intro h
                have h1 : List.intercalate sep (x :: y :: ys) = x ++ sep ++ List.intercalate sep (y :: ys) := by
                  simp [List.intercalate, List.intersperse_cons_cons]
                rw [h1] at h
                simp only [List.mem_append] at h
                rcases h with (hx | hs) | hrest
                · left; exact ⟨x, List.mem_cons_self, hx⟩
                · right; exact hs
                · rcases ih hrest with ⟨p, hp, hcp⟩ | hs
                  · left; exact ⟨p, List.mem_cons_of_mem x hp, hcp⟩
                  · right; exact hs
          rcases hmem_inter ['/'] (absUUri u).parts hc with ⟨p, hp, hcp⟩ | hslash
          · unfold UPProtocol.Basics.UUri.parts at hp
            dsimp only at hp
            by_cases hae : (absUUri u).authorityName = ""
            · simp only [hae, ↓reduceIte, List.nil_append, List.mem_cons, List.not_mem_nil, or_false] at hp
              rcases hp with rfl | rfl | rfl | rfl | rfl
              · simp only [List.mem_cons, List.not_mem_nil, or_false] at hcp
                rcases hcp with rfl | rfl | rfl <;> decide
              · exact hex_short_ascii _ _ hcp
              · exact hex_short_ascii _ _ hcp
              · exact hex_short_ascii _ _ hcp
              · exact hex_short_ascii _ _ hcp
            · simp only [hae, ↓reduceIte, List.cons_append, List.nil_append, List.mem_cons, List.not_mem_nil, or_false] at hp
              rcases hp with rfl | rfl | rfl | rfl | rfl | rfl | rfl
              · simp only [List.mem_cons, List.not_mem_nil, or_false] at hcp
                rcases hcp with rfl | rfl | rfl <;> decide
              · cases hcp
              · exact hauth_ascii _ hcp
              · exact hex_short_ascii _ _ hcp
              · exact hex_short_ascii _ _ hcp
              · exact hex_short_ascii _ _ hcp
              · exact hex_short_ascii _ _ hcp
          · simp only [List.mem_singleton] at hslash; subst hslash; decide
        by_cases hgt0 : u.authority_field.byte_len.val > 0
        · have hgt0' : UScalar.cast .Usize u.authority_field.byte_len > 0#usize := by
            change (UScalar.cast .Usize u.authority_field.byte_len).val > (0#usize).val; rw [hcast_al, usize_zero_val]; exact hgt0
          have hne : absAuthority u.authority_field ≠ "" := fun h => by have := hauth_empty_iff.mpr h; omega
          simp only [hgt0', ↓reduceIte]
          step with write_byte_spec buf3 3#usize 47#u8 (by scalar_tac) as ⟨w3, buf4, hw3, hbuf4⟩
          subst hw3; simp only [↓reduceIte, lift, bind_ok]
          have hp4 : (core.num.Usize.wrapping_add 3#usize 1#usize).val = 4 := by
            simpa [hu3, hu1] using wrapping_add_usize_val 3#usize 1#usize (by omega)
          step with write_byte_spec buf4 (core.num.Usize.wrapping_add 3#usize 1#usize) 47#u8 (by scalar_tac) as ⟨w4, buf5, hw4, hbuf5⟩
          subst hw4; simp only [↓reduceIte, lift, bind_ok]
          have hp5 : (core.num.Usize.wrapping_add 3#usize 2#usize).val = 5 := by
            simpa [hu3, hu2] using wrapping_add_usize_val 3#usize 2#usize (by omega)
          step with copy_authority_to_text_spec u.authority_field.octets (UScalar.cast .Usize u.authority_field.byte_len)
            buf5 (core.num.Usize.wrapping_add 3#usize 2#usize) (by omega) (by omega) as ⟨rc, buf6, p, hrc, hp, habs6⟩
          subst hrc
          exact WP.spec_mono (render_tail_spec u buf6 p (by omega)) fun r ⟨ru, hru_eq, hru_le, hru_bytes⟩ => by
            subst hru_eq
            have ha4 := absArrayBytes_set_append buf3 buf4 3 47#u8 (by scalar_tac) hbuf4
            have ha5 := absArrayBytes_set_append buf4 buf5 (core.num.Usize.wrapping_add 3#usize 1#usize).val 47#u8 (by scalar_tac) hbuf5
            have hbytes_spec : absUriText ru = (String.ofList (List.intercalate ['/'] (absUUri u).parts)).toUTF8.toList := by
              rw [hru_bytes, habs6, hp5, show (5 : Nat) = (core.num.Usize.wrapping_add 3#usize 1#usize).val + 1 by omega,
                ha5, hp4, ha4, ha_up, hcast_al]
              have hab_def : absArrayBytes u.authority_field.octets u.authority_field.byte_len.val =
                  absAuthorityBytes u.authority_field := rfl
              rw [hab_def, hauth_bytes_eq, string_toUTF8_toList_ascii _ hcs_ascii]
              unfold UPProtocol.Basics.UUri.parts
              dsimp only
              simp [toUInt8, absUUri, hne, List.intercalate, List.append_assoc]
            have hvalid : (toByteArray (absArrayBytes ru.octets ru.byte_len.val)).IsValidUTF8 := by
              change (toByteArray (absUriText ru)).IsValidUTF8
              rw [hbytes_spec, ← string_toByteArray_eq_toByteArray]
              exact (String.ofList (List.intercalate ['/'] (absUUri u).parts)).isValidUTF8
            simp only [hwf_u, ↓reduceIte, resultToOption_ok, Option.map_some, hgt, IsEmpty.forall_iff, true_and]
            refine ⟨congrArg some hbytes_spec, ?_⟩
            intro ru' h'; cases h'
            exact ⟨hru_le, ⟨by omega, hvalid⟩, by rw [hbytes_spec, fromUTF8?_toUTF8_toList]⟩
        · have hgt0' : ¬ UScalar.cast .Usize u.authority_field.byte_len > 0#usize := by
            change ¬ (UScalar.cast .Usize u.authority_field.byte_len).val > (0#usize).val; rw [hcast_al, usize_zero_val]; omega
          have heq : absAuthority u.authority_field = "" := hauth_empty_iff.mp (by omega)
          simp only [hgt0', ↓reduceIte]
          exact WP.spec_mono (render_tail_spec u buf3 3#usize (by scalar_tac)) fun r ⟨ru, hru_eq, hru_le, hru_bytes⟩ => by
            subst hru_eq
            have hbytes_spec : absUriText ru = (String.ofList (List.intercalate ['/'] (absUUri u).parts)).toUTF8.toList := by
              rw [hru_bytes, hu3, ha_up, string_toUTF8_toList_ascii _ hcs_ascii]
              unfold UPProtocol.Basics.UUri.parts
              dsimp only
              simp [absUUri, heq, List.intercalate, List.append_assoc]
            have hvalid : (toByteArray (absArrayBytes ru.octets ru.byte_len.val)).IsValidUTF8 := by
              change (toByteArray (absUriText ru)).IsValidUTF8
              rw [hbytes_spec, ← string_toByteArray_eq_toByteArray]
              exact (String.ofList (List.intercalate ['/'] (absUUri u).parts)).isValidUTF8
            simp only [hwf_u, ↓reduceIte, resultToOption_ok, Option.map_some, hgt, IsEmpty.forall_iff, true_and]
            refine ⟨congrArg some hbytes_spec, ?_⟩
            intro ru' h'; cases h'
            exact ⟨hru_le, ⟨by omega, hvalid⟩, by rw [hbytes_spec, fromUTF8?_toUTF8_toList]⟩

@[step]
theorem UUri.to_uri_text_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u ⦃ r =>
      (resultToOption r).map absUriText = (absUUri u).canonical?.map (fun s => s.toUTF8.toList) ∧
      (u.authority_field.byte_len.val > 128 → r = .Err .AuthorityTooLong) ∧
      (∀ ru, r = .Ok ru → ru.byte_len.val ≤ 151 ∧ UriTextWf ru ∧
        String.fromUTF8? (toByteArray (absUriText ru)) = (absUUri u).canonical?) ⦄ := by
  unfold UpCoreStatusHex.uri.render.UUri.impl.to_uri_text
  exact render_to_buf_spec u

/-! ## 3. URI string parsing (`parse::parse_bytes` & `UUri::parse`) -/

private theorem char_toLower_u_iff (x : U8) :
    (Char.ofNat x.val).toLower = 'u' ↔ x = 117#u8 ∨ x = 85#u8 := by
  cases x with | mk bv => revert bv; change ∀ bv : BitVec 8, _; decide

private theorem char_toLower_p_iff (x : U8) :
    (Char.ofNat x.val).toLower = 'p' ↔ x = 112#u8 ∨ x = 80#u8 := by
  cases x with | mk bv => revert bv; change ∀ bv : BitVec 8, _; decide

private theorem char_toLower_colon_iff (x : U8) :
    (Char.ofNat x.val).toLower = ':' ↔ x = 58#u8 := by
  cases x with | mk bv => revert bv; change ∀ bv : BitVec 8, _; decide

@[step]
theorem is_valid_scheme_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.parse.is_valid_scheme_range bs start stop ⦃ r =>
      r = (decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) &&
           decide (let cs := asciiChars (absRange bs start.val stop.val);
                   cs = [] ∨ cs.map Char.toLower = ['u', 'p', ':'])) ⦄ := by
  unfold UpCoreStatusHex.uri.parse.is_valid_scheme_range
  by_cases h1 : start.val > stop.val
  · have h1' : start > stop := by scalar_tac
    simp [h1', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
  · have h1' : ¬ start > stop := by scalar_tac
    simp only [h1', ↓reduceIte]
    by_cases h2 : stop.val > bs.length
    · have h2' : stop > Slice.len bs := by scalar_tac
      simp [h2', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length) by omega]
    · have h2' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte, lift, bind_ok]
      have hss : start.val ≤ stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hmax : stop.val ≤ Usize.max := by scalar_tac
      have hsub : (core.num.Usize.wrapping_sub stop start).val = stop.val - start.val :=
        wrapping_sub_usize_val stop start hss
      have hdec : decide (start.val ≤ stop.val ∧ stop.val ≤ bs.length) = true := by simp [hss, hsl]
      by_cases h0 : stop.val - start.val = 0
      · have h0' : core.num.Usize.wrapping_sub stop start = 0#usize :=
          UScalar.eq_of_val_eq (by rw [hsub, usize_zero_val]; exact h0)
        simp only [h0', ↓reduceIte, WP.spec_ok, hdec, Bool.true_and]
        rw [show stop.val = start.val by omega, absRange_empty, asciiChars_nil]; simp
      · have h0' : core.num.Usize.wrapping_sub stop start ≠ 0#usize := by
          intro h; have := congrArg UScalar.val h; rw [hsub, usize_zero_val] at this; exact h0 this
        simp only [h0', ↓reduceIte]
        have hu1 : (1#usize).val = 1 := by scalar_tac
        have hu2 : (2#usize).val = 2 := by scalar_tac
        have hu3 : (3#usize).val = 3 := by scalar_tac
        by_cases h3 : stop.val - start.val = 3
        · have h3' : (core.num.Usize.wrapping_sub stop start != 3#usize) = false := by
            have : core.num.Usize.wrapping_sub stop start = 3#usize :=
              UScalar.eq_of_val_eq (by rw [hsub, hu3]; exact h3)
            simp [this]
          have hbl0 : start.val < bs.val.length := by simp only [Slice.length] at hsl; omega
          have hbl1 : start.val + 1 < bs.val.length := by simp only [Slice.length] at hsl; omega
          have hbl2 : start.val + 2 < bs.val.length := by simp only [Slice.length] at hsl; omega
          have hi1 : (core.num.Usize.wrapping_add start 1#usize).val = start.val + 1 := by
            simpa [hu1] using wrapping_add_usize_val start 1#usize (by omega)
          have hi2 : (core.num.Usize.wrapping_add start 2#usize).val = start.val + 2 := by
            simpa [hu2] using wrapping_add_usize_val start 2#usize (by omega)
          simp only [h3', Bool.false_eq_true, ↓reduceIte, lift, bind_ok, core.slice.Slice.get,
            core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get,
            Slice.getElem?_Usize_eq, hi1, hi2, List.getElem?_eq_getElem hbl0,
            List.getElem?_eq_getElem hbl1, List.getElem?_eq_getElem hbl2]
          set x0 : U8 := bs.val[start.val]'hbl0
          set x1 : U8 := bs.val[start.val + 1]'hbl1
          set x2 : U8 := bs.val[start.val + 2]'hbl2
          have hcs : asciiChars (absRange bs start.val stop.val) =
              [Char.ofNat x0.val, Char.ofNat x1.val, Char.ofNat x2.val] := by
            rw [absRange_cons bs start.val stop.val (by omega) hsl,
              absRange_cons bs (start.val + 1) stop.val (by omega) hsl,
              absRange_cons bs (start.val + 2) stop.val (by omega) hsl,
              show start.val + 2 + 1 = stop.val by omega, absRange_empty]
            simp [asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8, x0, x1, x2]
          simp only [hdec, Bool.true_and, hcs]
          have hiff : ([Char.ofNat x0.val, Char.ofNat x1.val, Char.ofNat x2.val] = [] ∨
              [Char.ofNat x0.val, Char.ofNat x1.val, Char.ofNat x2.val].map Char.toLower = ['u', 'p', ':']) ↔
              ((x0 = 117#u8 ∨ x0 = 85#u8) ∧ (x1 = 112#u8 ∨ x1 = 80#u8) ∧ x2 = 58#u8) := by
            simp only [List.cons_ne_nil, false_or, List.map_cons, List.map_nil, List.cons.injEq, and_true,
              char_toLower_u_iff, char_toLower_p_iff, char_toLower_colon_iff]
          have hdec_eq : decide ([Char.ofNat x0.val, Char.ofNat x1.val, Char.ofNat x2.val] = [] ∨
              [Char.ofNat x0.val, Char.ofNat x1.val, Char.ofNat x2.val].map Char.toLower = ['u', 'p', ':']) =
              decide ((x0 = 117#u8 ∨ x0 = 85#u8) ∧ (x1 = 112#u8 ∨ x1 = 80#u8) ∧ x2 = 58#u8) := by
            rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq]; exact hiff
          rw [hdec_eq]
          by_cases hx0a : x0 = 117#u8
          · by_cases hx1a : x1 = 112#u8
            · simp [hx0a, hx1a]
            · by_cases hx1b : x1 = 80#u8
              · simp [hx0a, hx1a, hx1b]
              · simp [hx0a, hx1a, hx1b]
          · by_cases hx0b : x0 = 85#u8
            · by_cases hx1a : x1 = 112#u8
              · simp [hx0a, hx0b, hx1a]
              · by_cases hx1b : x1 = 80#u8
                · simp [hx0a, hx0b, hx1a, hx1b]
                · simp [hx0a, hx0b, hx1a, hx1b]
            · simp [hx0a, hx0b]
        · have h3' : (core.num.Usize.wrapping_sub stop start != 3#usize) = true := by
            apply bne_iff_ne.mpr; intro h; have := congrArg UScalar.val h; rw [hsub, hu3] at this; exact h3 this
          simp only [h3', ↓reduceIte, WP.spec_ok, hdec, Bool.true_and]
          have hlen : (asciiChars (absRange bs start.val stop.val)).length = stop.val - start.val := by
            rw [asciiChars_length, absRange_length bs start.val stop.val hss hsl]
          symm; simp only [decide_eq_false_iff_not]; intro hor
          rcases hor with he | he
          · rw [he] at hlen; simp at hlen; omega
          · have := congrArg List.length he; simp only [List.length_map, hlen] at this; simp at this; omega

private theorem parse_hex_u16_range_loop_unfold
    (bs : Slice U8) (stop : Usize) (acc : U16) (valid : Bool) (i : Usize) :
    UpCoreStatusHex.uri.parse.parse_hex_u16_range_loop bs stop acc valid i =
      (do let r ← UpCoreStatusHex.uri.parse.parse_hex_u16_range_loop.body bs stop acc valid i
          match r with
          | ControlFlow.cont (acc', valid', i') =>
            UpCoreStatusHex.uri.parse.parse_hex_u16_range_loop bs stop acc' valid' i'
          | ControlFlow.done res => ok res) := by
  rw [UpCoreStatusHex.uri.parse.parse_hex_u16_range_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨acc', valid', i'⟩ | res <;> rfl

private theorem parse_hex_u16_range_loop_spec (bs : Slice U8) (stop : Usize) (hsl : stop.val ≤ bs.length) :
    ∀ (t : Nat) (acc : U16) (valid : Bool) (i : Usize),
      stop.val - i.val = t → i.val ≤ stop.val →
      (acc.val + 1) * 16 ^ t ≤ 65536 →
      UpCoreStatusHex.uri.parse.parse_hex_u16_range_loop bs stop acc valid i ⦃ res =>
        res.2 = (valid && (asciiChars (absRange bs i.val stop.val)).all Char.isHexDigit) ∧
        (res.2 = true →
          res.1.val = (asciiChars (absRange bs i.val stop.val)).foldl
            (fun n c => 16 * n + UPProtocol.Basics.Hex.value c) acc.val) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro acc valid i ht his hbound
  have hmax : stop.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [parse_hex_u16_range_loop_unfold]
  unfold UpCoreStatusHex.uri.parse.parse_hex_u16_range_loop.body
  by_cases hilt : i.val < stop.val
  · have hilt' : i < stop := by scalar_tac
    simp only [hilt', ↓reduceIte]
    cases valid with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok, Bool.false_and]
      exact ⟨trivial, fun h => by cases h⟩
    | true =>
      simp only [↓reduceIte, Bool.true_and]
      step with byte_or_spec bs i 0#u8 as ⟨b, hb⟩
      have hbl : i.val < bs.length := by omega
      simp only [hbl, ↓reduceDIte] at hb
      step with is_hex_digit_spec b as ⟨bh, hbh⟩
      have hcons := absRange_cons bs i.val stop.val hilt hsl
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hpow_pos : 1 ≤ 16 ^ (t - 1) := Nat.one_le_pow _ _ (by decide)
      have hpow_eq : 16 ^ t = 16 * 16 ^ (t - 1) := by
        cases t with
        | zero => omega
        | succ t' => simp [Nat.pow_succ, Nat.mul_comm]
      cases hbt : bh with
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, lift, bind_ok]
        have hch_f : (Char.ofNat b.val).isHexDigit = false := by rw [← hbh, hbt]
        have hbound1 : (acc.val + 1) * 16 ^ (stop.val - i1.val) ≤ 65536 := by
          have : 16 ^ (stop.val - i1.val) ≤ 16 ^ t := Nat.pow_le_pow_right (by decide) (by omega)
          exact le_trans (Nat.mul_le_mul_left _ this) hbound
        have hrec := ih (stop.val - i1.val) (by omega) acc false i1 rfl (by omega) hbound1
        step with hrec as ⟨res, h2, _⟩
        rw [hcons, asciiChars_cons, ← hb, char_ofNat_toUInt8, List.all_cons, hch_f, Bool.false_and]
        simp only [Bool.false_and] at h2
        exact ⟨h2, fun h => by rw [h2] at h; cases h⟩
      | true =>
        simp only [↓reduceIte, lift, bind_ok]
        have hch_t : (Char.ofNat b.val).isHexDigit = true := by rw [← hbh, hbt]
        step with hex_nibble_value_spec b hch_t as ⟨nib, hnib, hnib16⟩
        have hacc_lt : acc.val * 16 < 65536 := by rw [hpow_eq] at hbound; nlinarith
        have hshl : (core.num.U16.wrapping_shl acc 4#u32).val = 16 * acc.val := by
          simp only [core.num.U16.wrapping_shl, UScalar.wrapping_shl, UScalar.val, BitVec.toNat_shiftLeft]
          change ((acc.val <<< 4) % 2 ^ 16) = 16 * acc.val
          rw [Nat.shiftLeft_eq]; omega
        have hcn : (UScalar.cast .U16 nib).val = nib.val := by
          rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := nib.hBounds; scalar_tac)
        set acc2 := core.num.U16.wrapping_add (core.num.U16.wrapping_shl acc 4#u32) (UScalar.cast .U16 nib)
        have hacc2 : acc2.val = 16 * acc.val + nib.val := by
          simp only [acc2, core.num.U16.wrapping_add, UScalar.wrapping_add, UScalar.val, BitVec.toNat_add]
          change ((core.num.U16.wrapping_shl acc 4#u32).val + (UScalar.cast .U16 nib).val) % 65536 = _
          rw [hshl, hcn, Nat.mod_eq_of_lt (by omega)]; rfl
        have hbound1 : (acc2.val + 1) * 16 ^ (stop.val - i1.val) ≤ 65536 := by
          have ht1 : stop.val - i1.val = t - 1 := by omega
          rw [ht1, hacc2]
          rw [hpow_eq] at hbound
          nlinarith
        have hrec := ih (stop.val - i1.val) (by omega) acc2 true i1 rfl (by omega) hbound1
        exact WP.spec_mono hrec fun res ⟨h2, h1⟩ => by
          rw [hcons, asciiChars_cons, ← hb, char_ofNat_toUInt8, List.all_cons, hch_t, Bool.true_and,
            List.foldl_cons, ← hnib, ← hacc2, ← hi1]
          simp only [Bool.true_and] at h2
          exact ⟨h2, h1⟩
  · have hilt' : ¬ i < stop := by scalar_tac
    have hieq : i.val = stop.val := by omega
    simp only [hilt', ↓reduceIte, bind_ok, WP.spec_ok, hieq, absRange_empty, asciiChars_nil,
      List.all_nil, Bool.and_true, List.foldl_nil]
    exact ⟨trivial, fun _ => trivial⟩

@[step]
theorem parse_hex_u16_range_spec (bs : Slice U8) (start stop max_width : Usize) :
    UpCoreStatusHex.uri.parse.parse_hex_u16_range bs start stop max_width ⦃ r =>
      r.map UScalar.val =
        if start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧ max_width.val ≤ 4 then
          UPProtocol.Basics.Hex.read? max_width.val (asciiChars (absRange bs start.val stop.val))
        else none ⦄ := by
  unfold UpCoreStatusHex.uri.parse.parse_hex_u16_range
  by_cases hge : start.val ≥ stop.val
  · have hge' : start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte, WP.spec_ok, Option.map_none]
    by_cases hcond : start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧ max_width.val ≤ 4
    · have heq : start.val = stop.val := by omega
      simp [hcond, heq, absRange_empty, asciiChars_nil, UPProtocol.Basics.Hex.read?]
    · simp [hcond]
  · have hge' : ¬ start ≥ stop := by scalar_tac
    simp only [hge', ↓reduceIte]
    by_cases hout : stop.val > bs.length
    · have hout' : stop > Slice.len bs := by scalar_tac
      simp [hout', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧ max_width.val ≤ 4) by omega]
    · have hout' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [hout', ↓reduceIte, lift, bind_ok]
      have hss : start.val < stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      have hsub : (core.num.Usize.wrapping_sub stop start).val = stop.val - start.val :=
        wrapping_sub_usize_val stop start (by omega)
      have hlen : (asciiChars (absRange bs start.val stop.val)).length = stop.val - start.val := by
        rw [asciiChars_length, absRange_length bs start.val stop.val (by omega) hsl]
      by_cases hgtw : stop.val - start.val > max_width.val
      · have hgtw' : core.num.Usize.wrapping_sub stop start > max_width := by
          change (core.num.Usize.wrapping_sub stop start).val > max_width.val; omega
        simp only [hgtw', ↓reduceIte, WP.spec_ok, Option.map_none]
        split
        · unfold UPProtocol.Basics.Hex.read?; simp [hlen, show ¬ stop.val - start.val ≤ max_width.val by omega]
        · rfl
      · have hgtw' : ¬ core.num.Usize.wrapping_sub stop start > max_width := by
          change ¬ (core.num.Usize.wrapping_sub stop start).val > max_width.val; omega
        simp only [hgtw', ↓reduceIte]
        by_cases hmw : max_width.val > 4
        · have hmw' : max_width > 4#usize := by scalar_tac
          simp [hmw', show ¬ (start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧ max_width.val ≤ 4) by omega]
        · have hmw' : ¬ max_width > 4#usize := by scalar_tac
          simp only [hmw', ↓reduceIte]
          have hcond : start.val ≤ stop.val ∧ stop.val ≤ bs.length ∧ max_width.val ≤ 4 :=
            ⟨by omega, hsl, by omega⟩
          have hbound : ((0#u16).val + 1) * 16 ^ (stop.val - start.val) ≤ 65536 := by
            have hle4 : stop.val - start.val ≤ 4 := by omega
            have h1 : 16 ^ (stop.val - start.val) ≤ 16 ^ 4 := Nat.pow_le_pow_right (by decide) hle4
            change (0 + 1) * 16 ^ (stop.val - start.val) ≤ 65536
            omega
          step with parse_hex_u16_range_loop_spec bs stop hsl (stop.val - start.val) 0#u16 true start
            rfl (by omega) hbound as ⟨acc, ok1, h2, h1⟩
          simp only [Bool.true_and] at h2
          simp only [hcond, and_self, ↓reduceIte, UPProtocol.Basics.Hex.read?, hlen,
            show 0 < stop.val - start.val by omega, show stop.val - start.val ≤ max_width.val by omega,
            true_and]
          cases ok1 with
          | true =>
            have hall : (asciiChars (absRange bs start.val stop.val)).all Char.isHexDigit = true := h2.symm
            simp only [↓reduceIte, WP.spec_ok, Option.map_some, hall]
            congr 1; exact h1 rfl
          | false =>
            have hall : (asciiChars (absRange bs start.val stop.val)).all Char.isHexDigit = false := h2.symm
            simp [hall]

/-! ### Slash splitting and `parse_bytes` -/

def parseChars (l : List Char) : Option UPProtocol.Basics.UUri :=
  (UPProtocol.Basics.UUri.fields? (l.splitOn '/')).filter UPProtocol.Basics.UUri.wellFormed

theorem parse?_eq_parseChars (s : String) :
    UPProtocol.Basics.UUri.parse? s = parseChars s.toList := rfl

private theorem char_toLower_ascii_of_target (c target : Char)
    (ht : target = 'u' ∨ target = 'p' ∨ target = ':') (h : c.toLower = target) :
    c.toNat < 128 := by
  unfold Char.toLower at h
  by_cases hup : c.val ≥ 65 ∧ c.val ≤ 90
  · change c.val.toNat < 128
    have h2 : c.val.toNat ≤ 90 := hup.2
    omega
  · have heq : c = target := by simpa [hup] using h
    subst heq; rcases ht with rfl | rfl | rfl <;> decide

private theorem scheme_ascii (s : List Char)
    (h : s = [] ∨ s.map Char.toLower = ['u', 'p', ':']) :
    ∀ c ∈ s, c.toNat < 128 := by
  rcases h with rfl | hmap
  · intro _ hc; cases hc
  · rcases s with _ | ⟨c0, _ | ⟨c1, _ | ⟨c2, _ | _⟩⟩⟩ <;> simp at hmap
    intro c hc
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hc
    rcases hc with rfl | rfl | rfl
    · exact char_toLower_ascii_of_target c 'u' (Or.inl rfl) hmap.1
    · exact char_toLower_ascii_of_target c 'p' (Or.inr (Or.inl rfl)) hmap.2.1
    · exact char_toLower_ascii_of_target c ':' (Or.inr (Or.inr rfl)) hmap.2.2

private theorem hex_read?_ascii (w : Nat) (l : List Char) (n : Nat)
    (h : UPProtocol.Basics.Hex.read? w l = some n) :
    ∀ c ∈ l, c.toNat < 128 := by
  unfold UPProtocol.Basics.Hex.read? at h
  split at h
  · rename_i hc
    intro c hmem
    exact isHexDigit_ascii c (List.all_eq_true.mp hc.2.2 c hmem)
  · cases h

private theorem splitOn_mem_ascii (sep : Char) (hsep : sep.toNat < 128) (l : List Char)
    (h : ∀ part ∈ l.splitOn sep, ∀ c ∈ part, c.toNat < 128) :
    ∀ c ∈ l, c.toNat < 128 := by
  have hgo : ∀ cur suf : List Char,
      (∀ part ∈ splitCharAux sep cur suf, ∀ c ∈ part, c.toNat < 128) →
      (∀ c ∈ cur, c.toNat < 128) ∧ (∀ c ∈ suf, c.toNat < 128) := by
    intro cur suf
    induction suf generalizing cur with
    | nil =>
      intro hall
      refine ⟨fun c hc => hall cur.reverse (by simp [splitCharAux]) c (List.mem_reverse.mpr hc),
              fun _ hc => by cases hc⟩
    | cons x xs ih =>
      intro hall
      unfold splitCharAux at hall
      by_cases hxs : x = sep
      · subst hxs
        simp only [↓reduceIte, List.mem_cons] at hall
        have hcur : ∀ c ∈ cur, c.toNat < 128 :=
          fun c hc => hall cur.reverse (Or.inl rfl) c (List.mem_reverse.mpr hc)
        have htail := (ih [] (fun p hp => hall p (Or.inr hp))).2
        refine ⟨hcur, fun c hc => ?_⟩
        rcases List.mem_cons.mp hc with rfl | hmem
        · exact hsep
        · exact htail c hmem
      · simp only [hxs, ↓reduceIte] at hall
        have ⟨h1, h2⟩ := ih (x :: cur) hall
        refine ⟨fun c hc => h1 c (List.mem_cons_of_mem x hc), fun c hc => ?_⟩
        rcases List.mem_cons.mp hc with rfl | hmem
        · exact h1 c List.mem_cons_self
        · exact h2 c hmem
  rw [← splitCharAux_eq_splitOn] at h
  exact (hgo [] l h).2

theorem parseChars_ascii (l : List Char) (u : UPProtocol.Basics.UUri) (h : parseChars l = some u) :
    ∀ c ∈ l, c.toNat < 128 := by
  unfold parseChars at h
  rw [Option.filter_eq_some_iff] at h
  obtain ⟨hf, hwf⟩ := h
  apply splitOn_mem_ascii '/' (by decide) l
  unfold UPProtocol.Basics.UUri.fields? at hf
  split at hf
  · rename_i s t i v r heq
    split at hf
    · rename_i hsch
      unfold UPProtocol.Basics.UUri.path? at hf
      cases ht : UPProtocol.Basics.Hex.read? 4 t <;> rw [ht] at hf <;> try cases hf
      cases hi : UPProtocol.Basics.Hex.read? 4 i <;> rw [hi] at hf <;> try cases hf
      cases hv : UPProtocol.Basics.Hex.read? 2 v <;> rw [hv] at hf <;> try cases hf
      cases hr : UPProtocol.Basics.Hex.read? 4 r <;> rw [hr] at hf <;> try cases hf
      intro part hp c hc
      rw [heq] at hp
      simp only [List.mem_cons, List.not_mem_nil, or_false] at hp
      rcases hp with rfl | rfl | rfl | rfl | rfl
      · exact scheme_ascii _ hsch c hc
      · exact hex_read?_ascii 4 _ _ ht c hc
      · exact hex_read?_ascii 4 _ _ hi c hc
      · exact hex_read?_ascii 2 _ _ hv c hc
      · exact hex_read?_ascii 4 _ _ hr c hc
    · cases hf
  · rename_i s hhost t i v r heq
    split at hf
    · rename_i hsch
      unfold UPProtocol.Basics.UUri.path? at hf
      cases ht : UPProtocol.Basics.Hex.read? 4 t <;> rw [ht] at hf <;> try cases hf
      cases hi : UPProtocol.Basics.Hex.read? 4 i <;> rw [hi] at hf <;> try cases hf
      cases hv : UPProtocol.Basics.Hex.read? 2 v <;> rw [hv] at hf <;> try cases hf
      cases hr : UPProtocol.Basics.Hex.read? 4 r <;> rw [hr] at hf <;> try cases hf
      have hau : u.authorityName = String.ofList hhost := by
        simp only [Bind.bind, Option.bind_some] at hf
        unfold UPProtocol.Basics.UUri.fromFields? at hf
        split at hf
        · cases hf; rfl
        · cases hf
      have hho : UPProtocol.Basics.UUri.hostOnly (String.ofList hhost) = true := by
        unfold UPProtocol.Basics.UUri.wellFormed at hwf
        rw [hau] at hwf
        simp only [Bool.and_eq_true, Bool.or_eq_true] at hwf
        rcases hwf.1.1.2 with hemp | hok
        · exfalso
          cases hhost with
          | nil => exact hsch.2 rfl
          | cons ch cs =>
            have hlen := utf8Len_eq_utf8ByteSize (String.ofList (ch :: cs))
            rw [String.toList_ofList] at hlen; have := char_utf8Size_pos ch
            simp only [utf8Len_cons] at hlen
            simp only [String.isEmpty, beq_iff_eq] at hemp; omega
        · exact hok
      intro part hp c hc
      rw [heq] at hp
      simp only [List.mem_cons, List.not_mem_nil, or_false] at hp
      rcases hp with rfl | rfl | rfl | rfl | rfl | rfl | rfl
      · exact scheme_ascii _ hsch.1 c hc
      · cases hc
      · exact hostOnly_ascii (String.ofList part) hho c (by simpa using hc)
      · exact hex_read?_ascii 4 _ _ ht c hc
      · exact hex_read?_ascii 4 _ _ hi c hc
      · exact hex_read?_ascii 2 _ _ hv c hc
      · exact hex_read?_ascii 4 _ _ hr c hc
    · cases hf
  · cases hf

theorem parse?_ascii (s : String) (u : UPProtocol.Basics.UUri)
    (h : UPProtocol.Basics.UUri.parse? s = some u) :
    ∀ c ∈ s.toList, c.toNat < 128 :=
  parseChars_ascii s.toList u h

private theorem splitCharAux_length_eq (sep : Char) (cur suf : List Char) :
    (splitCharAux sep cur suf).length = suf.count sep + 1 := by
  induction suf generalizing cur with
  | nil => simp [splitCharAux]
  | cons c cs ih =>
    unfold splitCharAux
    by_cases h : c = sep
    · subst h; simp [ih]
    · simp only [h, ↓reduceIte, ih, List.count_cons]; simp [h]

private theorem splitOn_length_eq_count_succ (sep : Char) (l : List Char) :
    (l.splitOn sep).length = l.count sep + 1 := by
  rw [← splitCharAux_eq_splitOn, splitCharAux_length_eq]

private theorem splitCharAux_no_sep (sep : Char) (cur suf : List Char) (h : ∀ c ∈ suf, c ≠ sep) :
    splitCharAux sep cur suf = [cur.reverse ++ suf] := by
  induction suf generalizing cur with
  | nil => unfold splitCharAux; simp only [↓reduceIte, List.append_nil]
  | cons c cs ih =>
    have hne : c ≠ sep := h c List.mem_cons_self
    unfold splitCharAux
    simp only [hne, ↓reduceIte]
    rw [ih (c :: cur) (fun x hx => h x (List.mem_cons_of_mem c hx))]
    simp [List.reverse_cons, List.append_assoc]

private theorem splitCharAux_append_sep (sep : Char) (cur pre suf : List Char)
    (hpre : ∀ c ∈ pre, c ≠ sep) :
    splitCharAux sep cur (pre ++ sep :: suf) =
      (cur.reverse ++ pre) :: splitCharAux sep [] suf := by
  induction pre generalizing cur with
  | nil =>
    conv_lhs => unfold splitCharAux
    simp
  | cons c cs ih =>
    have hne : c ≠ sep := hpre c List.mem_cons_self
    conv_lhs => unfold splitCharAux
    simp only [List.cons_append, hne, ↓reduceIte]
    rw [ih (c :: cur) (fun x hx => hpre x (List.mem_cons_of_mem c hx))]
    simp [List.reverse_cons, List.append_assoc]

private theorem u8_eq_iff_char_u (x y : U8) : x = y ↔ Char.ofNat x.val = Char.ofNat y.val := by
  constructor
  · intro h; rw [h]
  · intro h
    have hx : x.val < 256 := by have := x.hBounds; simp at this; omega
    have hy : y.val < 256 := by have := y.hBounds; simp at this; omega
    have h1 := congrArg Char.toNat h
    rw [char_ofNat_toNat_of_lt x.val hx, char_ofNat_toNat_of_lt y.val hy] at h1
    exact UScalar.eq_of_val_eq h1

private def slashRecord (bs : Slice U8) (slashes : Array Usize 6#usize) (k i : Nat) : Prop :=
  ∃ (hk6 : k ≤ 6),
  (∀ j (hj : j < k), (slashes.val[j]'(by have := slashes.property; scalar_tac)).val < i) ∧
  (∀ j1 j2 (h1 : j1 < j2) (h2 : j2 < k),
    (slashes.val[j1]'(by have := slashes.property; scalar_tac)).val <
    (slashes.val[j2]'(by have := slashes.property; scalar_tac)).val) ∧
  (∀ j (hj : j < k),
    let pos := (slashes.val[j]'(by have := slashes.property; scalar_tac)).val
    ∃ (hbl : pos < bs.length), bs.val[pos]'hbl = 47#u8) ∧
  (∀ idx (hi : idx < i) (hbl : idx < bs.length),
    bs.val[idx]'hbl = 47#u8 →
    ∃ j, ∃ (hj : j < k), (slashes.val[j]'(by have := slashes.property; scalar_tac)).val = idx)

private theorem slashRecord_count (bs : Slice U8) (slashes : Array Usize 6#usize) (k i : Nat)
    (hi : i ≤ bs.length) (hrec : slashRecord bs slashes k i) :
    (asciiChars (absRange bs 0 i)).count '/' = k := by
  obtain ⟨hk6, hlt, hmono, his, hcov⟩ := hrec
  have hgo : ∀ (m : Nat), m ≤ i →
      (asciiChars (absRange bs 0 m)).count '/' =
        (List.range k).countP (fun j =>
          if hj : j < k then decide ((slashes.val[j]'(by have := slashes.property; scalar_tac)).val < m)
          else false) := by
    intro m hm
    induction m with
    | zero =>
      simp only [absRange_empty, asciiChars_nil, List.count_nil]
      symm; rw [List.countP_eq_zero]
      intro j _; split <;> simp
    | succ m ih =>
      have hbl : m < bs.val.length := by simp only [Slice.length] at hi; omega
      have hsnoc := absRange_snoc bs 0 m (Nat.zero_le m) hbl
      rw [hsnoc, asciiChars_append, asciiChars_cons, asciiChars_nil, char_ofNat_toUInt8,
        List.count_append, ih (by omega)]
      by_cases h47 : bs.val[m]'hbl = 47#u8
      · have hch : Char.ofNat (bs.val[m]'hbl).val = '/' := by rw [h47]; rfl
        rw [hch]; simp only [List.count_singleton, beq_self_eq_true, ↓reduceIte]
        obtain ⟨j0, hj0, hpos0⟩ := hcov m (by omega) (by simp only [Slice.length]; exact hbl) h47
        have huniq : ∀ j (hj : j < k),
            (slashes.val[j]'(by have := slashes.property; scalar_tac)).val = m → j = j0 := by
          intro j hj heq
          by_contra hne
          rcases Nat.lt_or_gt_of_ne hne with h1 | h1
          · have := hmono j j0 h1 hj0; omega
          · have := hmono j0 j h1 hj; omega
        have hdiff : ∀ l : List Nat, l.Nodup → (∀ j ∈ l, j < k) →
            l.countP (fun j => if hj : j < k then decide ((slashes.val[j]'(by have := slashes.property; scalar_tac)).val < m + 1) else false) =
            l.countP (fun j => if hj : j < k then decide ((slashes.val[j]'(by have := slashes.property; scalar_tac)).val < m) else false) +
              (if j0 ∈ l then 1 else 0) := by
          intro l
          induction l with
          | nil => intro _ _; simp
          | cons a tl ihl =>
            intro hnd hall
            rw [List.nodup_cons] at hnd
            have ha : a < k := hall a List.mem_cons_self
            have hrec_l := ihl hnd.2 (fun x hx => hall x (List.mem_cons_of_mem a hx))
            simp only [List.countP_cons, ha, ↓reduceDIte, List.mem_cons]
            by_cases haj : a = j0
            · subst haj
              simp only [hpos0, Nat.lt_succ_self, decide_true, Nat.lt_irrefl, decide_false,
                Bool.false_eq_true, ↓reduceIte, true_or, hnd.1, false_or] at hrec_l ⊢
              omega
            · have hne_m : (slashes.val[a]'(by have := slashes.property; scalar_tac)).val ≠ m := fun h =>
                haj (huniq a ha h)
              have hiff : decide ((slashes.val[a]'(by have := slashes.property; scalar_tac)).val < m + 1) =
                  decide ((slashes.val[a]'(by have := slashes.property; scalar_tac)).val < m) := by
                rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq]; omega
              have hmem_eq : (j0 = a ∨ j0 ∈ tl) ↔ j0 ∈ tl := by simp [Ne.symm haj]
              rw [hiff, hrec_l]
              by_cases hjtl : j0 ∈ tl <;> simp [hmem_eq, hjtl, Bool.false_eq_true] <;> omega
        rw [hdiff (List.range k) List.nodup_range (fun j hj => List.mem_range.mp hj)]
        simp [List.mem_range.mpr hj0]
      · have hch : Char.ofNat (bs.val[m]'hbl).val ≠ '/' := fun h => h47 ((u8_eq_iff_char_u _ 47#u8).mpr h)
        simp only [List.count_singleton, beq_false_of_ne hch, Bool.false_eq_true, ↓reduceIte, Nat.add_zero]
        apply List.countP_congr
        intro j hj
        have hjk : j < k := List.mem_range.mp hj
        simp only [hjk, ↓reduceDIte]
        have hne_m : (slashes.val[j]'(by have := slashes.property; scalar_tac)).val ≠ m := by
          intro heq
          obtain ⟨hbl', hv'⟩ := his j hjk
          apply h47; simp only [← heq]; exact hv'
        simp only [decide_eq_true_eq]; omega
  rw [hgo i le_rfl]
  have hall : (List.range k).countP (fun j =>
      if hj : j < k then decide ((slashes.val[j]'(by have := slashes.property; scalar_tac)).val < i)
      else false) = (List.range k).length := by
    rw [List.countP_eq_length]
    intro j hj
    have hjk : j < k := List.mem_range.mp hj
    simp [hjk, hlt j hjk]
  rw [hall, List.length_range]

private theorem absRange_split_at (bs : Slice U8) (a b c : Nat)
    (hab : a ≤ b) (hbc : b < c) (hc : c ≤ bs.length)
    (hslash : bs.val[b]'(by simp only [Slice.length] at hc; omega) = 47#u8) :
    asciiChars (absRange bs a c) =
      asciiChars (absRange bs a b) ++ '/' :: asciiChars (absRange bs (b + 1) c) := by
  have h1 : absRange bs a c = absRange bs a b ++ absRange bs b c := by
    apply List.ext_getElem
    · rw [absRange_length bs a c (by omega) hc, List.length_append,
        absRange_length bs a b hab (by omega), absRange_length bs b c (by omega) hc]; omega
    · intro k hk1 hk2
      have hklt : k < c - a := by rwa [absRange_length bs a c (by omega) hc] at hk1
      rw [absRange_getElem bs a c k (by omega) hc]
      by_cases hkb : k < b - a
      · have hkl : k < (absRange bs a b).length := by rwa [absRange_length bs a b hab (by omega)]
        rw [List.getElem_append_left hkl, absRange_getElem bs a b k (by omega) (by omega)]
      · have hge : (absRange bs a b).length ≤ k := by rw [absRange_length bs a b hab (by omega)]; omega
        rw [List.getElem_append_right hge]
        simp only [absRange_length bs a b hab (by omega)]
        rw [absRange_getElem bs b c (k - (b - a)) (by omega) hc]
        congr 1; simp only [show b + (k - (b - a)) = a + k by omega]
  rw [h1, absRange_cons bs b c hbc hc, asciiChars_append, asciiChars_cons, char_ofNat_toUInt8, hslash]
  rfl

private theorem no_slash_between (bs : Slice U8) (a b : Nat) (hb : b ≤ bs.length)
    (hnone : ∀ idx, a ≤ idx → idx < b → (hbl : idx < bs.length) → bs.val[idx]'hbl ≠ 47#u8) :
    ∀ c ∈ asciiChars (absRange bs a b), c ≠ '/' := by
  intro c hc
  obtain ⟨u, hu, rfl⟩ := List.mem_map.mp hc
  obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hu
  have hab : a ≤ b := by
    by_contra hgt
    have : absRange bs a b = [] := by simp [absRange, show b - a = 0 by omega]
    rw [this] at hk; simp at hk
  have hklt : k < b - a := by rwa [absRange_length bs a b hab hb] at hk
  rw [absRange_getElem bs a b k (by omega) hb, char_ofNat_toUInt8]
  intro heq
  exact hnone (a + k) (by omega) (by omega) (by omega) ((u8_eq_iff_char_u _ 47#u8).mpr heq)

private theorem splitOn_of_4_slashes (bs : Slice U8) (slashes : Array Usize 6#usize)
    (hrec : slashRecord bs slashes 4 bs.length) :
    let s0 := (slashes.val[0]'(by have := slashes.property; scalar_tac)).val
    let s1 := (slashes.val[1]'(by have := slashes.property; scalar_tac)).val
    let s2 := (slashes.val[2]'(by have := slashes.property; scalar_tac)).val
    let s3 := (slashes.val[3]'(by have := slashes.property; scalar_tac)).val
    (asciiChars (absBytes bs)).splitOn '/' =
      [asciiChars (absRange bs 0 s0),
       asciiChars (absRange bs (s0 + 1) s1),
       asciiChars (absRange bs (s1 + 1) s2),
       asciiChars (absRange bs (s2 + 1) s3),
       asciiChars (absRange bs (s3 + 1) bs.length)] := by
  obtain ⟨_, hlt, hmono, his, hcov⟩ := hrec
  dsimp only
  set s0 := (slashes.val[0]'(by have := slashes.property; scalar_tac)).val
  set s1 := (slashes.val[1]'(by have := slashes.property; scalar_tac)).val
  set s2 := (slashes.val[2]'(by have := slashes.property; scalar_tac)).val
  set s3 := (slashes.val[3]'(by have := slashes.property; scalar_tac)).val
  have h01 : s0 < s1 := hmono 0 1 (by decide) (by decide)
  have h12 : s1 < s2 := hmono 1 2 (by decide) (by decide)
  have h23 : s2 < s3 := hmono 2 3 (by decide) (by decide)
  have h3l : s3 < bs.length := hlt 3 (by decide)
  obtain ⟨_, hs0⟩ := his 0 (by decide)
  obtain ⟨_, hs1⟩ := his 1 (by decide)
  obtain ⟨_, hs2⟩ := his 2 (by decide)
  obtain ⟨_, hs3⟩ := his 3 (by decide)
  have hno : ∀ a b, (∀ j (hj : j < 4), ¬ (a ≤ (slashes.val[j]'(by have := slashes.property; scalar_tac)).val ∧
      (slashes.val[j]'(by have := slashes.property; scalar_tac)).val < b)) →
      b ≤ bs.length → ∀ c ∈ asciiChars (absRange bs a b), c ≠ '/' := by
    intro a b hnot hb
    apply no_slash_between bs a b hb
    intro idx h1 h2 hbl h47
    obtain ⟨j, hj, hjpos⟩ := hcov idx (by omega) hbl h47
    exact hnot j hj ⟨by omega, by omega⟩
  have hn0 : ∀ c ∈ asciiChars (absRange bs 0 s0), c ≠ '/' := hno 0 s0 (fun j hj ⟨_, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 by omega) with rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn1 : ∀ c ∈ asciiChars (absRange bs (s0 + 1) s1), c ≠ '/' := hno (s0 + 1) s1 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 by omega) with rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn2 : ∀ c ∈ asciiChars (absRange bs (s1 + 1) s2), c ≠ '/' := hno (s1 + 1) s2 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 by omega) with rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn3 : ∀ c ∈ asciiChars (absRange bs (s2 + 1) s3), c ≠ '/' := hno (s2 + 1) s3 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 by omega) with rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn4 : ∀ c ∈ asciiChars (absRange bs (s3 + 1) bs.length), c ≠ '/' := hno (s3 + 1) bs.length (fun j hj ⟨h1, _⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 by omega) with rfl | rfl | rfl | rfl <;> omega) le_rfl
  rw [← absRange_full bs, ← splitCharAux_eq_splitOn,
    absRange_split_at bs 0 s0 bs.length (Nat.zero_le _) (by omega) le_rfl hs0,
    splitCharAux_append_sep '/' [] _ _ hn0,
    absRange_split_at bs (s0 + 1) s1 bs.length (by omega) (by omega) le_rfl hs1,
    splitCharAux_append_sep '/' [] _ _ hn1,
    absRange_split_at bs (s1 + 1) s2 bs.length (by omega) (by omega) le_rfl hs2,
    splitCharAux_append_sep '/' [] _ _ hn2,
    absRange_split_at bs (s2 + 1) s3 bs.length (by omega) h3l le_rfl hs3,
    splitCharAux_append_sep '/' [] _ _ hn3,
    splitCharAux_no_sep '/' [] _ hn4]
  simp

private theorem splitOn_of_6_slashes (bs : Slice U8) (slashes : Array Usize 6#usize)
    (hrec : slashRecord bs slashes 6 bs.length) :
    let s0 := (slashes.val[0]'(by have := slashes.property; scalar_tac)).val
    let s1 := (slashes.val[1]'(by have := slashes.property; scalar_tac)).val
    let s2 := (slashes.val[2]'(by have := slashes.property; scalar_tac)).val
    let s3 := (slashes.val[3]'(by have := slashes.property; scalar_tac)).val
    let s4 := (slashes.val[4]'(by have := slashes.property; scalar_tac)).val
    let s5 := (slashes.val[5]'(by have := slashes.property; scalar_tac)).val
    (asciiChars (absBytes bs)).splitOn '/' =
      [asciiChars (absRange bs 0 s0),
       asciiChars (absRange bs (s0 + 1) s1),
       asciiChars (absRange bs (s1 + 1) s2),
       asciiChars (absRange bs (s2 + 1) s3),
       asciiChars (absRange bs (s3 + 1) s4),
       asciiChars (absRange bs (s4 + 1) s5),
       asciiChars (absRange bs (s5 + 1) bs.length)] := by
  obtain ⟨_, hlt, hmono, his, hcov⟩ := hrec
  dsimp only
  set s0 := (slashes.val[0]'(by have := slashes.property; scalar_tac)).val
  set s1 := (slashes.val[1]'(by have := slashes.property; scalar_tac)).val
  set s2 := (slashes.val[2]'(by have := slashes.property; scalar_tac)).val
  set s3 := (slashes.val[3]'(by have := slashes.property; scalar_tac)).val
  set s4 := (slashes.val[4]'(by have := slashes.property; scalar_tac)).val
  set s5 := (slashes.val[5]'(by have := slashes.property; scalar_tac)).val
  have h01 : s0 < s1 := hmono 0 1 (by decide) (by decide)
  have h12 : s1 < s2 := hmono 1 2 (by decide) (by decide)
  have h23 : s2 < s3 := hmono 2 3 (by decide) (by decide)
  have h34 : s3 < s4 := hmono 3 4 (by decide) (by decide)
  have h45 : s4 < s5 := hmono 4 5 (by decide) (by decide)
  have h5l : s5 < bs.length := hlt 5 (by decide)
  obtain ⟨_, hs0⟩ := his 0 (by decide)
  obtain ⟨_, hs1⟩ := his 1 (by decide)
  obtain ⟨_, hs2⟩ := his 2 (by decide)
  obtain ⟨_, hs3⟩ := his 3 (by decide)
  obtain ⟨_, hs4⟩ := his 4 (by decide)
  obtain ⟨_, hs5⟩ := his 5 (by decide)
  have hno : ∀ a b, (∀ j (hj : j < 6), ¬ (a ≤ (slashes.val[j]'(by have := slashes.property; scalar_tac)).val ∧
      (slashes.val[j]'(by have := slashes.property; scalar_tac)).val < b)) →
      b ≤ bs.length → ∀ c ∈ asciiChars (absRange bs a b), c ≠ '/' := by
    intro a b hnot hb
    apply no_slash_between bs a b hb
    intro idx h1 h2 hbl h47
    obtain ⟨j, hj, hjpos⟩ := hcov idx (by omega) hbl h47
    exact hnot j hj ⟨by omega, by omega⟩
  have hn0 : ∀ c ∈ asciiChars (absRange bs 0 s0), c ≠ '/' := hno 0 s0 (fun j hj ⟨_, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn1 : ∀ c ∈ asciiChars (absRange bs (s0 + 1) s1), c ≠ '/' := hno (s0 + 1) s1 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn2 : ∀ c ∈ asciiChars (absRange bs (s1 + 1) s2), c ≠ '/' := hno (s1 + 1) s2 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn3 : ∀ c ∈ asciiChars (absRange bs (s2 + 1) s3), c ≠ '/' := hno (s2 + 1) s3 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn4 : ∀ c ∈ asciiChars (absRange bs (s3 + 1) s4), c ≠ '/' := hno (s3 + 1) s4 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn5 : ∀ c ∈ asciiChars (absRange bs (s4 + 1) s5), c ≠ '/' := hno (s4 + 1) s5 (fun j hj ⟨h1, h2⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) (by omega)
  have hn6 : ∀ c ∈ asciiChars (absRange bs (s5 + 1) bs.length), c ≠ '/' := hno (s5 + 1) bs.length (fun j hj ⟨h1, _⟩ => by
    rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 by omega) with rfl | rfl | rfl | rfl | rfl | rfl <;> omega) le_rfl
  rw [← absRange_full bs, ← splitCharAux_eq_splitOn,
    absRange_split_at bs 0 s0 bs.length (Nat.zero_le _) (by omega) le_rfl hs0,
    splitCharAux_append_sep '/' [] _ _ hn0,
    absRange_split_at bs (s0 + 1) s1 bs.length (by omega) (by omega) le_rfl hs1,
    splitCharAux_append_sep '/' [] _ _ hn1,
    absRange_split_at bs (s1 + 1) s2 bs.length (by omega) (by omega) le_rfl hs2,
    splitCharAux_append_sep '/' [] _ _ hn2,
    absRange_split_at bs (s2 + 1) s3 bs.length (by omega) (by omega) le_rfl hs3,
    splitCharAux_append_sep '/' [] _ _ hn3,
    absRange_split_at bs (s3 + 1) s4 bs.length (by omega) (by omega) le_rfl hs4,
    splitCharAux_append_sep '/' [] _ _ hn4,
    absRange_split_at bs (s4 + 1) s5 bs.length (by omega) h5l le_rfl hs5,
    splitCharAux_append_sep '/' [] _ _ hn5,
    splitCharAux_no_sep '/' [] _ hn6]
  simp

private theorem hex_value_lt_16 (c : Char) (h : c.isHexDigit = true) :
    UPProtocol.Basics.Hex.value c < 16 := by
  have ha : c.toNat < 128 := isHexDigit_ascii c h
  have hc : c = Char.ofNat c.toNat := (Char.ofNat_toNat c).symm
  rw [hc] at h ⊢
  have hall : ∀ n : Fin 128, (Char.ofNat n.val).isHexDigit = true →
      UPProtocol.Basics.Hex.value (Char.ofNat n.val) < 16 := by decide
  exact hall ⟨c.toNat, ha⟩ h

private theorem hex_read2_lt_256 (l : List Char) (n : Nat)
    (h : UPProtocol.Basics.Hex.read? 2 l = some n) : n < 256 := by
  unfold UPProtocol.Basics.Hex.read? at h
  split at h
  · rename_i hc
    have hv := Option.some.inj h
    rcases hl : l with _ | ⟨c0, _ | ⟨c1, _ | _⟩⟩
    · rw [hl] at hc; simp at hc
    · rw [hl] at hv hc; simp only [List.foldl_cons, List.foldl_nil, Nat.mul_zero, Nat.zero_add] at hv
      have h0 := hex_value_lt_16 c0 (by simpa [List.all_cons] using hc.2.2)
      omega
    · rw [hl] at hv hc
      simp only [List.foldl_cons, List.foldl_nil, Nat.mul_zero, Nat.zero_add] at hv
      have hall := hc.2.2
      simp only [List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true] at hall
      have h0 := hex_value_lt_16 c0 hall.1
      have h1 := hex_value_lt_16 c1 hall.2
      omega
    · rw [hl] at hc; simp at hc
  · cases h

private theorem path?_authorityName (host : String) (t i v r : List Char) (u : UPProtocol.Basics.UUri)
    (h : UPProtocol.Basics.UUri.path? host t i v r = some u) : u.authorityName = host := by
  unfold UPProtocol.Basics.UUri.path? at h
  cases ht : UPProtocol.Basics.Hex.read? 4 t <;> rw [ht] at h <;> try cases h
  cases hi : UPProtocol.Basics.Hex.read? 4 i <;> rw [hi] at h <;> try cases h
  cases hv : UPProtocol.Basics.Hex.read? 2 v <;> rw [hv] at h <;> try cases h
  cases hr : UPProtocol.Basics.Hex.read? 4 r <;> rw [hr] at h <;> try cases h
  simp only [Bind.bind, Option.bind_some] at h
  unfold UPProtocol.Basics.UUri.fromFields? at h
  split at h
  · cases h; rfl
  · cases h

private theorem parse_bytes_loop_unfold
    (bs : Slice U8) (slashes : Array Usize 6#usize) (slash_count i : Usize) :
    UpCoreStatusHex.uri.parse.parse_bytes_loop bs slashes slash_count i =
      (do let r ← UpCoreStatusHex.uri.parse.parse_bytes_loop.body bs slashes slash_count i
          match r with
          | ControlFlow.cont (sl', sc', i') => UpCoreStatusHex.uri.parse.parse_bytes_loop bs sl' sc' i'
          | ControlFlow.done o => ok o) := by
  rw [UpCoreStatusHex.uri.parse.parse_bytes_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨sl', sc', i'⟩ | o <;> rfl

set_option maxHeartbeats 800000 in
private theorem parse_bytes_loop_spec (bs : Slice U8) :
    ∀ (t : Nat) (slashes : Array Usize 6#usize) (slash_count i : Usize),
      bs.length - i.val = t → i.val ≤ bs.length →
      slashRecord bs slashes slash_count.val i.val →
      UpCoreStatusHex.uri.parse.parse_bytes_loop bs slashes slash_count i ⦃ r =>
        (resultToOption r).map absUUri = parseChars (asciiChars (absBytes bs)) ∧
        (∀ u, r = .Ok u → AuthorityWf u.authority_field) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro slashes slash_count i ht hil hrec
  have hmax : bs.length ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  have hu2 : (2#usize).val = 2 := by scalar_tac
  have hu4 : (4#usize).val = 4 := by scalar_tac
  have hu6 : (6#usize).val = 6 := by scalar_tac
  rw [parse_bytes_loop_unfold]
  unfold UpCoreStatusHex.uri.parse.parse_bytes_loop.body
  by_cases hilt : i.val < bs.length
  · have hilt' : i < Slice.len bs := by scalar_tac
    have hbl : i.val < bs.val.length := hilt
    simp only [hilt', ↓reduceIte, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
      core.slice.index.Usize.get, Slice.getElem?_Usize_eq, List.getElem?_eq_getElem hbl, bind_ok]
    set x : U8 := bs.val[i.val]'hbl with hx
    by_cases h47 : x = 47#u8
    · simp only [h47, ↓reduceIte]
      by_cases hge6 : slash_count.val ≥ 6
      · have hge6' : slash_count ≥ 6#usize := by scalar_tac
        simp only [hge6', ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
        refine ⟨?_, fun _ h => by cases h⟩
        have hcnt_pre := slashRecord_count bs slashes slash_count.val i.val hil hrec
        have hcnt_all : (asciiChars (absBytes bs)).count '/' ≥ 7 := by
          have hpre : absBytes bs = absRange bs 0 i.val ++ absRange bs i.val bs.length := by
            rw [← absRange_full bs]
            apply List.ext_getElem
            · rw [absRange_length bs 0 bs.length (Nat.zero_le _) le_rfl, List.length_append,
                absRange_length bs 0 i.val (Nat.zero_le _) hil, absRange_length bs i.val bs.length hil le_rfl]; omega
            · intro k hk1 hk2
              have hklt : k < bs.length := by rwa [absRange_length bs 0 bs.length (Nat.zero_le _) le_rfl] at hk1
              rw [absRange_getElem bs 0 bs.length k (by omega) le_rfl]
              by_cases hki : k < i.val
              · have hkl : k < (absRange bs 0 i.val).length := by rwa [absRange_length bs 0 i.val (Nat.zero_le _) hil]
                rw [List.getElem_append_left hkl, absRange_getElem bs 0 i.val k (by omega) hil]
              · have hge : (absRange bs 0 i.val).length ≤ k := by rw [absRange_length bs 0 i.val (Nat.zero_le _) hil]; omega
                rw [List.getElem_append_right hge]
                simp only [absRange_length bs 0 i.val (Nat.zero_le _) hil, Nat.sub_zero]
                rw [absRange_getElem bs i.val bs.length (k - i.val) (by omega) le_rfl]
                congr 1; simp only [Nat.zero_add, show i.val + (k - i.val) = k by omega]
          rw [hpre, asciiChars_append, List.count_append, hcnt_pre,
            absRange_cons bs i.val bs.length hilt le_rfl, asciiChars_cons, ← hx, char_ofNat_toUInt8, h47]
          have hch : Char.ofNat (47#u8).val = '/' := rfl
          rw [hch, List.count_cons]; simp; omega
        have hlen_sp : ((asciiChars (absBytes bs)).splitOn '/').length ≥ 8 := by
          rw [splitOn_length_eq_count_succ]; omega
        unfold parseChars
        cases hsp : (asciiChars (absBytes bs)).splitOn '/' with
        | nil => rw [hsp] at hlen_sp; simp at hlen_sp
        | cons a0 tl0 =>
          unfold UPProtocol.Basics.UUri.fields?
          rcases tl0 with _ | ⟨a1, _ | ⟨a2, _ | ⟨a3, _ | ⟨a4, _ | ⟨a5, _ | ⟨a6, _ | ⟨a7, tl⟩⟩⟩⟩⟩⟩⟩ <;>
            (first | (rw [hsp] at hlen_sp; simp at hlen_sp; done) | rfl)
      · have hge6' : ¬ slash_count ≥ 6#usize := by scalar_tac
        simp only [hge6', ↓reduceIte]
        step with write_usize_spec slashes slash_count i (by scalar_tac) as ⟨ws1, _, hsl1⟩
        rcases ws1 with ⟨_, sl1⟩; dsimp only at hsl1
        change (do
          let r : ControlFlow (Array Usize 6#usize × Usize × Usize) (core.result.Result UpCoreStatusHex.uri.UUri UpCoreStatusHex.uri.UUriError) ← (do
            let sc1 ← lift (core.num.Usize.wrapping_add slash_count 1#usize)
            let i1 ← lift (core.num.Usize.wrapping_add i 1#usize)
            ok (ControlFlow.cont (sl1, sc1, i1)))
          match r with
          | ControlFlow.cont (sl', sc', i') =>
            UpCoreStatusHex.uri.parse.parse_bytes_loop bs sl' sc' i'
          | ControlFlow.done res => ok res) ⦃ _ ⦄
        simp only [lift, bind_ok]
        set sc1 := core.num.Usize.wrapping_add slash_count 1#usize
        set i1 := core.num.Usize.wrapping_add i 1#usize
        have hsc1 : sc1.val = slash_count.val + 1 := by
          have : 6 < Usize.max := by scalar_tac
          simpa [sc1, hu1] using wrapping_add_usize_val slash_count 1#usize (by omega)
        have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
        have hrec1 : slashRecord bs sl1 sc1.val i1.val := by
          obtain ⟨hk6, hlt, hmono, his, hcov⟩ := hrec
          refine ⟨by omega, ?_, ?_, ?_, ?_⟩
          · intro j hj
            simp only [hsl1, List.getElem_set]
            by_cases hje : slash_count.val = j
            · subst hje; simp; omega
            · simp only [hje, ↓reduceIte]; have := hlt j (by omega); omega
          · intro j1 j2 h12 hj2
            simp only [hsl1, List.getElem_set]
            by_cases h2e : slash_count.val = j2
            · subst h2e
              have hne1 : slash_count.val ≠ j1 := by omega
              simp only [hne1, ↓reduceIte, ↓reduceIte]; exact hlt j1 (by omega)
            · have hne1 : slash_count.val ≠ j1 := by omega
              simp only [hne1, h2e, ↓reduceIte]; exact hmono j1 j2 h12 (by omega)
          · intro j hj
            simp only [hsl1, List.getElem_set]
            by_cases hje : slash_count.val = j
            · subst hje; simp; exact ⟨hilt, by simpa [hx] using h47⟩
            · simp only [hje, ↓reduceIte]; exact his j (by omega)
          · intro idx hidx hbl' h47'
            by_cases hie : idx = i.val
            · subst hie
              refine ⟨slash_count.val, by omega, ?_⟩
              simp [hsl1]
            · obtain ⟨j, hj, hjp⟩ := hcov idx (by omega) hbl' h47'
              refine ⟨j, by omega, ?_⟩
              simp only [hsl1, List.getElem_set, show slash_count.val ≠ j by omega, ↓reduceIte]
              exact hjp
        exact ih (bs.length - i1.val) (by omega) sl1 sc1 i1 rfl (by omega) hrec1
    · simp only [h47, ↓reduceIte, lift, bind_ok]
      set i1 := core.num.Usize.wrapping_add i 1#usize
      have hi1 : i1.val = i.val + 1 := by simpa [i1, hu1] using wrapping_add_usize_val i 1#usize (by omega)
      have hrec1 : slashRecord bs slashes slash_count.val i1.val := by
        obtain ⟨hk6, hlt, hmono, his, hcov⟩ := hrec
        refine ⟨hk6, fun j hj => by have := hlt j hj; omega, hmono, his, ?_⟩
        intro idx hidx hbl' h47'
        by_cases hie : idx = i.val
        · subst hie; exact absurd (by simpa [hx] using h47') h47
        · exact hcov idx (by omega) hbl' h47'
      exact ih (bs.length - i1.val) (by omega) slashes slash_count i1 rfl (by omega) hrec1
  · have hilt' : ¬ i < Slice.len bs := by scalar_tac
    have hieq : i.val = bs.length := by omega
    rw [hieq] at hrec
    simp only [hilt', ↓reduceIte]
    by_cases hsc4 : slash_count = 4#usize
    · simp only [hsc4, ↓reduceIte]
      have hsc4v : slash_count.val = 4 := by rw [hsc4]; exact hu4
      rw [hsc4v] at hrec
      have hsp4 := splitOn_of_4_slashes bs slashes hrec
      dsimp only at hsp4
      obtain ⟨_, hlt, hmono, _, _⟩ := hrec
      step with read_usize_or_spec slashes 0#usize (by scalar_tac) as ⟨s0, hs0⟩
      step with read_usize_or_spec slashes 1#usize (by scalar_tac) as ⟨s1, hs1⟩
      step with read_usize_or_spec slashes 2#usize (by scalar_tac) as ⟨s2, hs2⟩
      step with read_usize_or_spec slashes 3#usize (by scalar_tac) as ⟨s3, hs3⟩
      have h01 : s0.val < s1.val := by rw [hs0, hs1]; exact hmono 0 1 (by decide) (by decide)
      have h12 : s1.val < s2.val := by rw [hs1, hs2]; exact hmono 1 2 (by decide) (by decide)
      have h23 : s2.val < s3.val := by rw [hs2, hs3]; exact hmono 2 3 (by decide) (by decide)
      have h3l : s3.val < bs.length := by rw [hs3]; exact hlt 3 (by decide)
      rw [← hs0, ← hs1, ← hs2, ← hs3] at hsp4
      step with is_valid_scheme_range_spec bs 0#usize s0 as ⟨bsch, hbsch⟩
      have hdec_s : decide (0 ≤ s0.val ∧ s0.val ≤ bs.length) = true := by simp [show s0.val ≤ bs.length by omega]
      rw [hdec_s, Bool.true_and] at hbsch
      unfold parseChars
      rw [hsp4]
      unfold UPProtocol.Basics.UUri.fields?
      cases bsch with
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
        have hns : ¬ (asciiChars (absRange bs 0 s0.val) = [] ∨
            (asciiChars (absRange bs 0 s0.val)).map Char.toLower = ['u', 'p', ':']) := by
          have := hbsch.symm; simpa using this
        simp [hns]
      | true =>
        simp only [↓reduceIte, lift, bind_ok]
        have hsch : asciiChars (absRange bs 0 s0.val) = [] ∨
            (asciiChars (absRange bs 0 s0.val)).map Char.toLower = ['u', 'p', ':'] := by
          have := hbsch.symm; simpa using this
        simp only [hsch, ↓reduceIte]
        have hp0 : (core.num.Usize.wrapping_add s0 1#usize).val = s0.val + 1 := by
          simpa [hu1] using wrapping_add_usize_val s0 1#usize (by omega)
        have hp1 : (core.num.Usize.wrapping_add s1 1#usize).val = s1.val + 1 := by
          simpa [hu1] using wrapping_add_usize_val s1 1#usize (by omega)
        have hp2 : (core.num.Usize.wrapping_add s2 1#usize).val = s2.val + 1 := by
          simpa [hu1] using wrapping_add_usize_val s2 1#usize (by omega)
        have hp3 : (core.num.Usize.wrapping_add s3 1#usize).val = s3.val + 1 := by
          simpa [hu1] using wrapping_add_usize_val s3 1#usize (by omega)
        step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s0 1#usize) s1 4#usize as ⟨ot, hot⟩
        rw [hp0] at hot
        simp only [show s0.val + 1 ≤ s1.val by omega, show s1.val ≤ bs.length by omega,
          show (4 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hot
        unfold UPProtocol.Basics.UUri.path?
        rw [← hot]
        cases ot with
        | none => simp
        | some tid =>
          simp only [Bind.bind, Option.map_some, Option.bind_some, lift, bind_ok]
          step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s1 1#usize) s2 4#usize as ⟨oi, hoi⟩
          rw [hp1] at hoi
          simp only [show s1.val + 1 ≤ s2.val by omega, show s2.val ≤ bs.length by omega,
            show (4 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hoi
          rw [← hoi]
          cases oi with
          | none => simp
          | some iid =>
            simp only [Bind.bind, Option.map_some, Option.bind_some, lift, bind_ok]
            step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s2 1#usize) s3 2#usize as ⟨ov, hov⟩
            rw [hp2] at hov
            simp only [show s2.val + 1 ≤ s3.val by omega, show s3.val ≤ bs.length by omega,
              show (2 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hov
            rw [← hov]
            cases ov with
            | none => simp
            | some maj =>
              simp only [Bind.bind, Option.map_some, Option.bind_some, lift, bind_ok]
              step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s3 1#usize) (Slice.len bs) 4#usize as ⟨or_, hor⟩
              rw [hp3] at hor
              simp only [slice_len_val, show s3.val + 1 ≤ bs.length by omega, le_refl,
                show (4 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hor
              rw [← hor]
              cases or_ with
              | none => simp
              | some rid =>
                simp only [Bind.bind, Option.map_some, Option.bind_some]
                have hm_lt : maj.val < 256 := hex_read2_lt_256 _ maj.val (by simpa using hov.symm)
                have ht_lt : tid.val < 65536 := by have := tid.hBounds; simp at this; omega
                have hi_lt : iid.val < 65536 := by have := iid.hBounds; simp at this; omega
                have hr_lt : rid.val < 65536 := by have := rid.hBounds; simp at this; omega
                unfold UPProtocol.Basics.UUri.fromFields?
                simp only [ht_lt, hi_lt, hm_lt, hr_lt, and_self, ↓reduceDIte]
                by_cases hiz : iid = 0#u16
                · subst hiz
                  simp only [↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
                  refine ⟨?_, fun _ h => by cases h⟩
                  unfold Option.filter UPProtocol.Basics.UUri.wellFormed
                  simp
                · have hiz_nat : iid.val ≠ 0 := fun h => hiz (UScalar.eq_of_val_eq h)
                  simp only [hiz, ↓reduceIte]
                  step with EntityId.from_parts_spec tid iid as ⟨eid, he1, he2⟩
                  step with AuthorityName.empty_spec as ⟨a, hwf_a, _, _, habs_a⟩
                  step with UUri.from_packed_fields_spec a eid (UScalar.cast .U8 maj) rid as ⟨u, hu⟩
                  subst hu
                  simp only [bind_ok, WP.spec_ok, resultToOption_ok, Option.map_some]
                  refine ⟨?_, fun _ h => by cases h; exact hwf_a⟩
                  have hcm : (UScalar.cast .U8 maj).val = maj.val := by
                    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by scalar_tac)
                  have hwf_res : UPProtocol.Basics.UUri.wellFormed
                      { authorityName := "", typeId := ⟨tid.val, ht_lt⟩, instanceId := ⟨iid.val, hi_lt⟩,
                        major := ⟨maj.val, hm_lt⟩, resourceId := ⟨rid.val, hr_lt⟩ } = true := by
                    unfold UPProtocol.Basics.UUri.wellFormed
                    simp [Fin.ext_iff, hiz_nat]
                  simp only [Option.filter, hwf_res, ↓reduceIte]
                  congr 1; unfold absUUri; simp only [habs_a]; congr 1
                  · exact Fin.ext he1
                  · exact Fin.ext he2
                  · exact Fin.ext hcm
    · simp only [hsc4, ↓reduceIte]
      by_cases hsc6 : slash_count = 6#usize
      · simp only [hsc6, ↓reduceIte]
        have hsc6v : slash_count.val = 6 := by rw [hsc6]; exact hu6
        rw [hsc6v] at hrec
        have hsp6 := splitOn_of_6_slashes bs slashes hrec
        dsimp only at hsp6
        obtain ⟨_, hlt, hmono, _, _⟩ := hrec
        step with read_usize_or_spec slashes 0#usize (by scalar_tac) as ⟨s0, hs0⟩
        step with read_usize_or_spec slashes 1#usize (by scalar_tac) as ⟨s1, hs1⟩
        step with read_usize_or_spec slashes 2#usize (by scalar_tac) as ⟨s2, hs2⟩
        step with read_usize_or_spec slashes 3#usize (by scalar_tac) as ⟨s3, hs3⟩
        step with read_usize_or_spec slashes 4#usize (by scalar_tac) as ⟨s4, hs4⟩
        step with read_usize_or_spec slashes 5#usize (by scalar_tac) as ⟨s5, hs5⟩
        have h01 : s0.val < s1.val := by rw [hs0, hs1]; exact hmono 0 1 (by decide) (by decide)
        have h12 : s1.val < s2.val := by rw [hs1, hs2]; exact hmono 1 2 (by decide) (by decide)
        have h23 : s2.val < s3.val := by rw [hs2, hs3]; exact hmono 2 3 (by decide) (by decide)
        have h34 : s3.val < s4.val := by rw [hs3, hs4]; exact hmono 3 4 (by decide) (by decide)
        have h45 : s4.val < s5.val := by rw [hs4, hs5]; exact hmono 4 5 (by decide) (by decide)
        have h5l : s5.val < bs.length := by rw [hs5]; exact hlt 5 (by decide)
        rw [← hs0, ← hs1, ← hs2, ← hs3, ← hs4, ← hs5] at hsp6
        step with is_valid_scheme_range_spec bs 0#usize s0 as ⟨bsch, hbsch⟩
        have hdec_s : decide (0 ≤ s0.val ∧ s0.val ≤ bs.length) = true := by simp [show s0.val ≤ bs.length by omega]
        rw [hdec_s, Bool.true_and] at hbsch
        unfold parseChars
        rw [hsp6]
        unfold UPProtocol.Basics.UUri.fields?
        cases bsch with
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
          have hns : ¬ (asciiChars (absRange bs 0 s0.val) = [] ∨
              (asciiChars (absRange bs 0 s0.val)).map Char.toLower = ['u', 'p', ':']) := by
            have := hbsch.symm; simpa using this
          cases hmid : asciiChars (absRange bs (s0.val + 1) s1.val) <;> simp [hns]
        | true =>
          simp only [↓reduceIte, lift, bind_ok]
          have hsch : asciiChars (absRange bs 0 s0.val) = [] ∨
              (asciiChars (absRange bs 0 s0.val)).map Char.toLower = ['u', 'p', ':'] := by
            have := hbsch.symm; simpa using this
          set p0 := core.num.Usize.wrapping_add s0 1#usize
          have hp0 : p0.val = s0.val + 1 := by simpa [p0, hu1] using wrapping_add_usize_val s0 1#usize (by omega)
          by_cases hmid_eq : s0.val + 1 = s1.val
          · have hmid_eq' : (p0 != s1) = false := by
              have : p0 = s1 := UScalar.eq_of_val_eq (by omega)
              simp [this]
            have hmid_nil : asciiChars (absRange bs (s0.val + 1) s1.val) = [] := by
              rw [hmid_eq, absRange_empty, asciiChars_nil]
            simp only [hmid_eq', Bool.false_eq_true, ↓reduceIte, hmid_nil, lift, bind_ok]
            set host_start := core.num.Usize.wrapping_add s1 1#usize
            have hhs : host_start.val = s1.val + 1 := by
              simpa [host_start, hu1] using wrapping_add_usize_val s1 1#usize (by omega)
            by_cases hhost_emp : s1.val + 1 ≥ s2.val
            · have hhe' : host_start ≥ s2 := by scalar_tac
              have hhnil : asciiChars (absRange bs (s1.val + 1) s2.val) = [] := by
                rw [show s1.val + 1 = s2.val by omega, absRange_empty, asciiChars_nil]
              simp [hhe', hhnil]
            · have hhe' : ¬ host_start ≥ s2 := by scalar_tac
              have hhost_ne : asciiChars (absRange bs (s1.val + 1) s2.val) ≠ [] := by
                intro h
                have hlen := congrArg List.length h
                rw [asciiChars_length, absRange_length bs (s1.val + 1) s2.val (by omega) (by omega)] at hlen
                simp at hlen; omega
              simp only [hhe', ↓reduceIte, hsch, hhost_ne, ne_eq, not_false_eq_true, and_self, lift, bind_ok]
              set host_len := core.num.Usize.wrapping_sub s2 host_start
              have hhl : host_len.val = s2.val - (s1.val + 1) := by
                simpa [host_len, hhs] using wrapping_sub_usize_val s2 host_start (by omega)
              have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
              have hstr_len : (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))).length =
                  s2.val - (s1.val + 1) := by
                change (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))).toList.length = _
                rw [String.toList_ofList, asciiChars_length, absRange_length bs (s1.val + 1) s2.val (by omega) (by omega)]
              by_cases hgt128 : s2.val - (s1.val + 1) > 128
              · have hgt128' : host_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
                  change host_len.val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
                simp only [hgt128', ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
                refine ⟨?_, fun _ h => by cases h⟩
                symm; cases hpath : UPProtocol.Basics.UUri.path? (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val)))
                    (asciiChars (absRange bs (s2.val + 1) s3.val)) (asciiChars (absRange bs (s3.val + 1) s4.val))
                    (asciiChars (absRange bs (s4.val + 1) s5.val)) (asciiChars (absRange bs (s5.val + 1) bs.length)) with
                | none => rfl
                | some u =>
                  have hau : u.authorityName = String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val)) :=
                    path?_authorityName _ _ _ _ _ _ hpath
                  simp only [Option.filter, UPProtocol.Basics.UUri.wellFormed, hau, hstr_len,
                    show ¬ s2.val - (s1.val + 1) ≤ 128 by omega, decide_false, Bool.false_and]
                  rfl
              · have hgt128' : ¬ host_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
                  change ¬ host_len.val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
                simp only [hgt128', ↓reduceIte]
                step with is_valid_host_range_spec bs host_start s2 as ⟨bho, hbho⟩
                have hdec_h : decide (host_start.val ≤ s2.val ∧ s2.val ≤ bs.length) = true := by
                  simp [show host_start.val ≤ s2.val by omega, show s2.val ≤ bs.length by omega]
                rw [hdec_h, Bool.true_and, hhs] at hbho
                have hho_str : UPProtocol.Basics.UUri.hostOnly (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))) =
                    hostOnlyChars (asciiChars (absRange bs (s1.val + 1) s2.val)) := by
                  rw [hostOnly_eq_hostOnlyChars, String.toList_ofList]
                cases bho with
                | false =>
                  simp only [Bool.false_eq_true, ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
                  refine ⟨?_, fun _ h => by cases h⟩
                  have hhof : UPProtocol.Basics.UUri.hostOnly (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))) = false := by
                    rw [hho_str, ← hbho]
                  have hne_s : (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))).isEmpty = false := by
                    cases hl : asciiChars (absRange bs (s1.val + 1) s2.val) with
                    | nil => exact absurd hl hhost_ne
                    | cons ch cs =>
                      have hlen := utf8Len_eq_utf8ByteSize (String.ofList (ch :: cs))
                      rw [String.toList_ofList] at hlen; have := char_utf8Size_pos ch
                      simp only [utf8Len_cons] at hlen; simp only [String.isEmpty, beq_eq_false_iff_ne]; omega
                  symm; cases hpath : UPProtocol.Basics.UUri.path? (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val)))
                      (asciiChars (absRange bs (s2.val + 1) s3.val)) (asciiChars (absRange bs (s3.val + 1) s4.val))
                      (asciiChars (absRange bs (s4.val + 1) s5.val)) (asciiChars (absRange bs (s5.val + 1) bs.length)) with
                  | none => rfl
                  | some u =>
                    have hau : u.authorityName = String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val)) :=
                      path?_authorityName _ _ _ _ _ _ hpath
                    simp only [Option.filter, UPProtocol.Basics.UUri.wellFormed, hau, hne_s, hhof, Bool.false_or,
                      Bool.and_false, Bool.false_and]
                    rfl
                | true =>
                  simp only [↓reduceIte, lift, bind_ok]
                  have hhot : UPProtocol.Basics.UUri.hostOnly (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))) = true := by
                    rw [hho_str, ← hbho]
                  have hasc_h : isAsciiBytes (absRange bs (s1.val + 1) s2.val) := by
                    intro b hb
                    have hc := hostOnlyChars_ascii _ hbho.symm (Char.ofNat b.toNat) (List.mem_map.mpr ⟨b, hb, rfl⟩)
                    rwa [char_ofNat_toNat_of_lt b.toNat (by have := b.toBitVec.isLt; exact this)] at hc
                  have hp2 : (core.num.Usize.wrapping_add s2 1#usize).val = s2.val + 1 := by
                    simpa [hu1] using wrapping_add_usize_val s2 1#usize (by omega)
                  have hp3 : (core.num.Usize.wrapping_add s3 1#usize).val = s3.val + 1 := by
                    simpa [hu1] using wrapping_add_usize_val s3 1#usize (by omega)
                  have hp4 : (core.num.Usize.wrapping_add s4 1#usize).val = s4.val + 1 := by
                    simpa [hu1] using wrapping_add_usize_val s4 1#usize (by omega)
                  have hp5 : (core.num.Usize.wrapping_add s5 1#usize).val = s5.val + 1 := by
                    simpa [hu1] using wrapping_add_usize_val s5 1#usize (by omega)
                  step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s2 1#usize) s3 4#usize as ⟨ot, hot⟩
                  rw [hp2] at hot
                  simp only [show s2.val + 1 ≤ s3.val by omega, show s3.val ≤ bs.length by omega,
                    show (4 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hot
                  unfold UPProtocol.Basics.UUri.path?
                  rw [← hot]
                  cases ot with
                  | none => simp
                  | some tid =>
                    simp only [Bind.bind, Option.map_some, Option.bind_some, lift, bind_ok]
                    step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s3 1#usize) s4 4#usize as ⟨oi, hoi⟩
                    rw [hp3] at hoi
                    simp only [show s3.val + 1 ≤ s4.val by omega, show s4.val ≤ bs.length by omega,
                      show (4 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hoi
                    rw [← hoi]
                    cases oi with
                    | none => simp
                    | some iid =>
                      simp only [Bind.bind, Option.map_some, Option.bind_some, lift, bind_ok]
                      step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s4 1#usize) s5 2#usize as ⟨ov, hov⟩
                      rw [hp4] at hov
                      simp only [show s4.val + 1 ≤ s5.val by omega, show s5.val ≤ bs.length by omega,
                        show (2 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hov
                      rw [← hov]
                      cases ov with
                      | none => simp
                      | some maj =>
                        simp only [Bind.bind, Option.map_some, Option.bind_some, lift, bind_ok]
                        step with parse_hex_u16_range_spec bs (core.num.Usize.wrapping_add s5 1#usize) (Slice.len bs) 4#usize as ⟨or_, hor⟩
                        rw [hp5] at hor
                        simp only [slice_len_val, show s5.val + 1 ≤ bs.length by omega, le_refl,
                          show (4 : Nat) ≤ 4 by decide, and_self, ↓reduceIte] at hor
                        rw [← hor]
                        cases or_ with
                        | none => simp
                        | some rid =>
                          simp only [Bind.bind, Option.map_some, Option.bind_some]
                          have hm_lt : maj.val < 256 := hex_read2_lt_256 _ maj.val (by simpa using hov.symm)
                          have ht_lt : tid.val < 65536 := by have := tid.hBounds; simp at this; omega
                          have hi_lt : iid.val < 65536 := by have := iid.hBounds; simp at this; omega
                          have hr_lt : rid.val < 65536 := by have := rid.hBounds; simp at this; omega
                          unfold UPProtocol.Basics.UUri.fromFields?
                          simp only [ht_lt, hi_lt, hm_lt, hr_lt, and_self, ↓reduceDIte]
                          by_cases hiz : iid = 0#u16
                          · subst hiz
                            simp only [↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
                            refine ⟨?_, fun _ h => by cases h⟩
                            unfold Option.filter UPProtocol.Basics.UUri.wellFormed
                            simp
                          · have hiz_nat : iid.val ≠ 0 := fun h => hiz (UScalar.eq_of_val_eq h)
                            simp only [hiz, ↓reduceIte]
                            step with copy_authority_range_spec bs host_start s2 as ⟨ra, hra⟩
                            rw [hhs] at hra
                            simp only [show ¬ s1.val + 1 > s2.val by omega, show ¬ s2.val > bs.length by omega,
                              or_self, ↓reduceIte, hgt128] at hra
                            obtain ⟨auth, hra_eq, halen, hab_auth⟩ := hra
                            subst hra_eq
                            step with EntityId.from_parts_spec tid iid as ⟨eid, he1, he2⟩
                            step with UUri.from_packed_fields_spec auth eid (UScalar.cast .U8 maj) rid as ⟨u, hu⟩
                            subst hu
                            simp only [bind_ok, WP.spec_ok, resultToOption_ok, Option.map_some]
                            have hwf_auth : AuthorityWf auth :=
                              ⟨by omega, by rw [hab_auth]; exact isValidUTF8_of_ascii _ hasc_h⟩
                            have habs_auth : absAuthority auth = String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val)) := by
                              unfold absAuthority
                              rw [hab_auth, fromUTF8?_ascii _ hasc_h]
                              simp [show auth.byte_len.val ≤ 128 by omega, asciiString]
                            refine ⟨?_, fun _ h => by cases h; exact hwf_auth⟩
                            have hcm : (UScalar.cast .U8 maj).val = maj.val := by
                              rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by scalar_tac)
                            have hns : (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))).toList.contains '/' = false := by
                              have := hostOnly_no_slash _ hhot
                              cases hc : (String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val))).toList.contains '/'
                              · rfl
                              · rw [hc] at this; simp at this
                            have hwf_res : UPProtocol.Basics.UUri.wellFormed
                                { authorityName := String.ofList (asciiChars (absRange bs (s1.val + 1) s2.val)),
                                  typeId := ⟨tid.val, ht_lt⟩, instanceId := ⟨iid.val, hi_lt⟩,
                                  major := ⟨maj.val, hm_lt⟩, resourceId := ⟨rid.val, hr_lt⟩ } = true := by
                              unfold UPProtocol.Basics.UUri.wellFormed
                              rw [hstr_len, hhot, hns]
                              simp [show s2.val - (s1.val + 1) ≤ 128 by omega, Fin.ext_iff, hiz_nat]
                            simp only [Option.filter, hwf_res, ↓reduceIte]
                            congr 1; unfold absUUri; simp only [habs_auth]; congr 1
                            · exact Fin.ext he1
                            · exact Fin.ext he2
                            · exact Fin.ext hcm
          · have hmid_ne' : (p0 != s1) = true := by
              apply bne_iff_ne.mpr; intro h; have := congrArg UScalar.val h; omega
            have hmid_ne : asciiChars (absRange bs (s0.val + 1) s1.val) ≠ [] := by
              intro h; have hlen := congrArg List.length h
              rw [asciiChars_length, absRange_length bs (s0.val + 1) s1.val (by omega) (by omega)] at hlen
              simp at hlen; omega
            simp only [hmid_ne', ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
            cases hm : asciiChars (absRange bs (s0.val + 1) s1.val) with
            | nil => exact absurd hm hmid_ne
            | cons _ _ => simp
      · simp only [hsc6, ↓reduceIte, bind_ok, WP.spec_ok, resultToOption_err, Option.map_none]
        refine ⟨?_, fun _ h => by cases h⟩
        have hcnt := slashRecord_count bs slashes slash_count.val bs.length le_rfl hrec
        rw [absRange_full] at hcnt
        have hne4 : slash_count.val ≠ 4 := fun h => hsc4 (UScalar.eq_of_val_eq (by rw [h, hu4]))
        have hne6 : slash_count.val ≠ 6 := fun h => hsc6 (UScalar.eq_of_val_eq (by rw [h, hu6]))
        have hlen_sp : ((asciiChars (absBytes bs)).splitOn '/').length = slash_count.val + 1 := by
          rw [splitOn_length_eq_count_succ, hcnt]
        unfold parseChars
        cases hsp : (asciiChars (absBytes bs)).splitOn '/' with
        | nil => rfl
        | cons a0 tl0 =>
          unfold UPProtocol.Basics.UUri.fields?
          rcases tl0 with _ | ⟨a1, _ | ⟨a2, _ | ⟨a3, _ | ⟨a4, _ | ⟨a5, _ | ⟨a6, _ | ⟨a7, tl⟩⟩⟩⟩⟩⟩⟩ <;>
            (first | (rw [hsp] at hlen_sp; simp at hlen_sp; omega) | rfl)

private theorem utf8_match_opt_eq_ascii_chars_poly {α : Type}
    (bs : List UInt8)
    (spec : String → Option α)
    (hspec_ascii : ∀ s v, spec s = some v → ∀ c ∈ s.toList, c.toNat < 128)
    (cspec : List Char → Option α)
    (heq : ∀ s, spec s = cspec s.toList)
    (hcspec_ascii : ∀ l v, cspec l = some v → ∀ c ∈ l, c.toNat < 128) :
    (match String.fromUTF8? (toByteArray bs) with
     | some s => spec s
     | none => none) = cspec (asciiChars bs) := by
  by_cases ha : isAsciiBytes bs
  · rw [fromUTF8?_ascii bs ha]; dsimp only; rw [heq, asciiString_toList]
  · have hright : cspec (asciiChars bs) = none := by
      cases hc : cspec (asciiChars bs) with
      | none => rfl
      | some v =>
        exfalso; apply ha
        intro b hb
        have hc1 := hcspec_ascii (asciiChars bs) v hc (Char.ofNat b.toNat) (List.mem_map.mpr ⟨b, hb, rfl⟩)
        rwa [char_ofNat_toNat_of_lt b.toNat (by have := b.toBitVec.isLt; exact this)] at hc1
    rw [hright]
    cases hutf : String.fromUTF8? (toByteArray bs) with
    | none => rfl
    | some s =>
      cases hs : spec s with
      | none => simpa using hs
      | some v =>
        exfalso; apply ha
        have hbytes := toUTF8_toList_eq_bytes s bs hutf
        rw [← hbytes]
        exact (string_isAscii_iff s).mpr (hspec_ascii s v hs)

@[step]
theorem parse_bytes_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.parse.parse_bytes bs ⦃ r =>
      (resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes bs)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field) ⦄ := by
  unfold UpCoreStatusHex.uri.parse.parse_bytes
  have hrec0 : slashRecord bs (Array.repeat 6#usize 0#usize) (0#usize).val (0#usize).val := by
    refine ⟨by scalar_tac, fun j hj => by scalar_tac, fun _ _ _ h2 => by scalar_tac,
      fun j hj => by scalar_tac, fun idx hi _ _ => by scalar_tac⟩
  have hloop := parse_bytes_loop_spec bs bs.length (Array.repeat 6#usize 0#usize) 0#usize 0#usize
    (by scalar_tac) (by scalar_tac) hrec0
  exact WP.spec_mono hloop fun r ⟨h1, h2⟩ => by
    refine ⟨?_, h2⟩
    rw [h1]
    exact (utf8_match_opt_eq_ascii_chars_poly (absBytes bs) UPProtocol.Basics.UUri.parse?
      parse?_ascii parseChars parse?_eq_parseChars parseChars_ascii).symm

@[step]
theorem parse.UUri.parse_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.parse.UUri.impl.parse bs ⦃ r =>
      (resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes bs)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field) ⦄ := by
  unfold UpCoreStatusHex.uri.parse.UUri.impl.parse
  exact parse_bytes_spec bs

/-- `FromStr for UUri` is `UUri::parse` on the text's bytes. -/
@[step]
theorem UUri.from_str_spec (text : Str) :
    UpCoreStatusHex.uri.UUri.Insts.CoreStrTraitsFromStrUUriError.from_str text ⦃ r =>
      (resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes text)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.Insts.CoreStrTraitsFromStrUUriError.from_str
  step with str_as_bytes_spec text as ⟨bs, hbs⟩
  subst hbs
  exact parse.UUri.parse_spec _

end UpCoreUri
