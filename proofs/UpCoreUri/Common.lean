-- SPDX-License-Identifier: Apache-2.0
import UpCore.Types
import UpCore.Funs
import UPProtocol.Spec.Prelude
import UPProtocol.Spec.Basics.Hex
import UPProtocol.Spec.Basics.UUri
import UpCoreStatusHex.Hex

/-!
# Shared bridge vocabulary, abstractions, and low-level helper specs for `up-core::uri`
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

theorem ok_of_spec {α} {m : Result α} {p : α → Prop} (h : WP.spec m p) : ∃ r, m = ok r ∧ p r := by
  revert h
  refine Result.cases (motive := fun m => WP.spec m p → ∃ r, m = ok r ∧ p r) m ?_ ?_ ?_
  · intro r h; exact ⟨r, rfl, by simpa using h⟩
  · intro i k h; simp at h
  · intro h; simp at h

/-! ## Byte & buffer abstractions -/

def toUInt8 (x : U8) : UInt8 := UInt8.ofNat x.val

@[simp] theorem toUInt8_toNat (x : U8) : (toUInt8 x).toNat = x.val := by
  simp only [toUInt8, UInt8.toNat_ofNat']
  have := x.hBounds
  simp at this
  omega

@[simp] theorem toUInt8_toBitVec (x : U8) : (toUInt8 x).toBitVec = x.bv := by
  apply BitVec.eq_of_toNat_eq
  rw [← UInt8.toNat, toUInt8_toNat]; rfl

theorem toUInt8_inj {x y : U8} (h : toUInt8 x = toUInt8 y) : x = y := by
  have h1 : x.val = y.val := by
    have := congrArg UInt8.toNat h
    simpa using this
  exact UScalar.eq_of_val_eq h1

/-- Rust `&[u8]` as `List UInt8`. -/
def absBytes (s : Slice U8) : List UInt8 := s.val.map toUInt8

@[simp] theorem absBytes_length (s : Slice U8) : (absBytes s).length = s.length := by
  simp [absBytes, Slice.length]

theorem absBytes_getElem (s : Slice U8) (i : Nat) (h : i < s.length) :
    (absBytes s)[i]'(by simpa using h) = toUInt8 (s.val[i]'h) := by
  simp [absBytes]

theorem absBytes_getElem_toNat (s : Slice U8) (i : Nat) (h : i < s.length) :
    ((absBytes s)[i]'(by simpa using h)).toNat = (s.val[i]'h).val := by
  simp [absBytes]

/-- Slice subrange `[start..stop)` as `List UInt8`. -/
def absRange (s : Slice U8) (start stop : Nat) : List UInt8 :=
  ((absBytes s).drop start).take (stop - start)

theorem absRange_full (s : Slice U8) : absRange s 0 s.length = absBytes s := by
  simp [absRange]

theorem absRange_length (s : Slice U8) (start stop : Nat) (h1 : start ≤ stop) (h2 : stop ≤ s.length) :
    (absRange s start stop).length = stop - start := by
  simp only [absRange, List.length_take, List.length_drop, absBytes_length]
  omega

theorem absRange_getElem (s : Slice U8) (start stop k : Nat)
    (h1 : start + k < stop) (h2 : stop ≤ s.length) :
    (absRange s start stop)[k]'(by rw [absRange_length s start stop (by omega) h2]; omega) =
      toUInt8 (s.val[start + k]'(by simp only [Slice.length] at h2; omega)) := by
  have hsk : start + k < s.length := by omega
  simp only [absRange, List.getElem_take, List.getElem_drop]
  exact absBytes_getElem s (start + k) hsk

/-- Fixed-size array prefix `0..len` as `List UInt8`. -/
def absArrayBytes {n : Usize} (a : Array U8 n) (len : Nat) : List UInt8 :=
  (a.val.take len).map toUInt8

@[simp] theorem absArrayBytes_length {n : Usize} (a : Array U8 n) (len : Nat) (h : len ≤ n.val) :
    (absArrayBytes a len).length = len := by
  simp only [absArrayBytes, List.length_map, List.length_take, Array.property]
  omega

theorem absArrayBytes_getElem {n : Usize} (a : Array U8 n) (len i : Nat)
    (hi : i < len) (hlen : len ≤ n.val) :
    (absArrayBytes a len)[i]'(by rw [absArrayBytes_length a len hlen]; exact hi) =
      toUInt8 (a.val[i]'(by have := a.property; omega)) := by
  simp [absArrayBytes]

/-- `ByteArray` built from a `List UInt8`. -/
def toByteArray (bs : List UInt8) : ByteArray := ⟨bs.toArray⟩

@[simp] theorem toByteArray_size (bs : List UInt8) : (toByteArray bs).size = bs.length := by
  simp [toByteArray, ByteArray.size]

theorem toByteArray_getElem (bs : List UInt8) (i : Nat) (h : i < bs.length) :
    (toByteArray bs)[i]'(by simpa using h) = bs[i]'h := by
  rfl

/-- Active byte list of a Rust `AuthorityName`. -/
def absAuthorityBytes (a : UpCoreStatusHex.uri.AuthorityName) : List UInt8 :=
  absArrayBytes a.octets a.byte_len.val

/-- Representation invariant for a well-formed UTF-8 `AuthorityName` buffer. -/
def AuthorityWf (a : UpCoreStatusHex.uri.AuthorityName) : Prop :=
  a.byte_len.val ≤ 128 ∧ (toByteArray (absAuthorityBytes a)).IsValidUTF8

/-- Representation invariant for `UriTextBuf`. -/
def UriTextWf (r : UpCoreStatusHex.uri.render.UriTextBuf) : Prop :=
  r.byte_len.val ≤ 160 ∧ (toByteArray (absArrayBytes r.octets r.byte_len.val)).IsValidUTF8

/-- Abstraction of any Rust `AuthorityName` to Lean `String`.
Out-of-bounds (`byte_len > 128`) or invalid UTF-8 maps to `"/"`, which is never `wellFormed`
and never equals `"*"`. -/
def absAuthority (a : UpCoreStatusHex.uri.AuthorityName) : String :=
  if a.byte_len.val ≤ 128 then
    match String.fromUTF8? (toByteArray (absAuthorityBytes a)) with
    | some s => s
    | none => "/"
  else "/"

/-- Abstraction of any Rust `AuthorityName` slice (for `UUriRef`) to Lean `String`. -/
def absAuthoritySlice (bs : Slice U8) : String :=
  if bs.length ≤ 128 then
    match String.fromUTF8? (toByteArray (absBytes bs)) with
    | some s => s
    | none => "/"
  else "/"

/-- Abstraction of `EntityId` into `(typeId, instanceId)`. -/
def absEntityTypeId (e : UpCoreStatusHex.uri.EntityId) : Fin 65536 :=
  ⟨e.packed.val % 65536, Nat.mod_lt _ (by decide)⟩

def absEntityInstanceId (e : UpCoreStatusHex.uri.EntityId) : Fin 65536 :=
  ⟨e.packed.val / 65536, by have := e.packed.hBounds; simp at this; omega⟩

/-- Abstraction of any Rust `UUri` to `UPProtocol.Basics.UUri`. -/
def absUUri (u : UpCoreStatusHex.uri.UUri) : UPProtocol.Basics.UUri :=
  { authorityName := absAuthority u.authority_field
    typeId := absEntityTypeId u.entity_field
    instanceId := absEntityInstanceId u.entity_field
    major := ⟨u.major_field.val, by
      have := u.major_field.hBounds; simpa using this⟩
    resourceId := ⟨u.resource_field.val, by
      have := u.resource_field.hBounds; simpa using this⟩ }

/-- Abstraction of any Rust `UUriRef` to `UPProtocol.Basics.UUri`. -/
def absUUriRef (u : UpCoreStatusHex.uri.UUriRef) : UPProtocol.Basics.UUri :=
  { authorityName := absAuthoritySlice u.authority_slice
    typeId := absEntityTypeId u.entity_field
    instanceId := absEntityInstanceId u.entity_field
    major := ⟨u.major_field.val, by
      have := u.major_field.hBounds; simpa using this⟩
    resourceId := ⟨u.resource_field.val, by
      have := u.resource_field.hBounds; simpa using this⟩ }

def absUriText (r : UpCoreStatusHex.uri.render.UriTextBuf) : List UInt8 :=
  absArrayBytes r.octets r.byte_len.val

/-- Representation invariant for a `UUriRef`: `try_from_parts` and `to_uri_ref` establish it. -/
def ViewWf (v : UpCoreStatusHex.uri.UUriRef) : Prop :=
  v.authority_slice.length ≤ 128 ∧ (toByteArray (absBytes v.authority_slice)).IsValidUTF8

/-- The `core::str::from_utf8` model accepts exactly valid UTF-8 and keeps the bytes. -/
theorem from_utf8_spec (v : Slice U8) :
    core.str.converts.from_utf8 v ⦃ r =>
      if (toByteArray (absBytes v)).IsValidUTF8 then r = .Ok v else r = .Err () ⦄ := by
  unfold core.str.converts.from_utf8
  change (match String.fromUTF8? (toByteArray (absBytes v)) with
    | some _ => ok (core.result.Result.Ok v)
    | none => ok (core.result.Result.Err ())) ⦃ _ ⦄
  by_cases h : (toByteArray (absBytes v)).IsValidUTF8 <;>
    simp only [String.fromUTF8?, h, ↓reduceDIte, ↓reduceIte] <;> exact WP.spec_ok _ |>.mpr rfl

/-- The `str::as_bytes` model is the identity (`str` is modelled as its UTF-8 bytes). -/
theorem str_as_bytes_spec (s : Str) : core.str.Str.impl.as_bytes s ⦃ r => r = s ⦄ := by
  unfold core.str.Str.impl.as_bytes
  exact (WP.spec_ok _).mpr rfl

/-- The empty literal has no bytes. -/
theorem absBytes_empty_str : absBytes (toStr "") = [] := by
  have h : "".toByteArray.toList = [] := by decide +kernel
  simp only [absBytes, toStr, Slice.from_val, h, List.map_nil]

theorem absBytes_empty_slice : absBytes (Array.to_slice (Std.Array.empty U8)) = [] := by
  unfold absBytes; rfl

/-! ## Pure ASCII bridge between `List UInt8` and `String` -/

def isAsciiBytes (bs : List UInt8) : Prop := ∀ b ∈ bs, b.toNat < 128

def asciiChars (bs : List UInt8) : List Char := bs.map fun b => Char.ofNat b.toNat

def asciiString (bs : List UInt8) : String := String.ofList (asciiChars bs)

@[simp] theorem asciiChars_length (bs : List UInt8) : (asciiChars bs).length = bs.length := by
  simp [asciiChars]

@[simp] theorem asciiString_toList (bs : List UInt8) : (asciiString bs).toList = asciiChars bs := by
  simp [asciiString]

@[simp] theorem asciiString_length (bs : List UInt8) : (asciiString bs).length = bs.length := by
  simp [String.length, asciiString, asciiChars]

theorem char_ofNat_toNat_of_lt (n : Nat) (h : n < 256) : (Char.ofNat n).toNat = n := by
  rw [Char.toNat_ofNat]
  have hv : n.isValidChar := Or.inl (by omega)
  simp [hv]

theorem utf8EncodeChar_ascii (b : UInt8) (hb : b.toNat < 128) :
    String.utf8EncodeChar (Char.ofNat b.toNat) = [b] := by
  have htn : (Char.ofNat b.toNat).toNat = b.toNat := char_ofNat_toNat_of_lt b.toNat (by omega)
  unfold String.utf8EncodeChar
  dsimp only
  have hv : (Char.ofNat b.toNat).val.toNat = b.toNat := htn
  rw [hv]
  have hle : b.toNat ≤ 127 := by omega
  simp only [hle, ↓reduceIte]
  congr 1
  apply UInt8.eq_of_toBitVec_eq
  apply BitVec.eq_of_toNat_eq
  change (UInt8.ofNat b.toNat).toNat = b.toNat
  rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]

theorem list_toByteArray_loop_eq (bs : List UInt8) (acc : ByteArray) :
    (List.toByteArray.loop bs acc).data.toList = acc.data.toList ++ bs := by
  induction bs generalizing acc with
  | nil => simp [List.toByteArray.loop]
  | cons x xs ih =>
    simp only [List.toByteArray.loop, ih, ByteArray.push, _root_.Array.toList_push, List.append_assoc,
      List.singleton_append]

theorem list_toByteArray_eq (bs : List UInt8) : bs.toByteArray = toByteArray bs := by
  cases h : bs.toByteArray with | mk arr =>
  have h1 : arr.toList = bs := by
    have := list_toByteArray_loop_eq bs ByteArray.empty
    change (bs.toByteArray).data.toList = ByteArray.empty.data.toList ++ bs at this
    rw [h] at this
    have hempty : ByteArray.empty.data.toList = [] := rfl
    rw [hempty, List.nil_append] at this
    exact this
  simp only [toByteArray]
  congr 1
  exact _root_.Array.ext' (by simpa using h1)

theorem utf8Encode_ascii (bs : List UInt8) (h : isAsciiBytes bs) :
    (asciiChars bs).utf8Encode = toByteArray bs := by
  have hgo : ∀ (l : List UInt8), isAsciiBytes l →
      (l.map fun b => Char.ofNat b.toNat).flatMap String.utf8EncodeChar = l := by
    intro l hl
    induction l with
    | nil => rfl
    | cons x xs ih =>
      simp only [List.map_cons, List.flatMap_cons]
      rw [utf8EncodeChar_ascii x (hl x List.mem_cons_self)]
      rw [ih (fun b hb => hl b (List.mem_cons_of_mem x hb))]
      rfl
  simp only [List.utf8Encode, asciiChars]
  rw [hgo bs h, list_toByteArray_eq]

theorem isValidUTF8_of_ascii (bs : List UInt8) (h : isAsciiBytes bs) :
    (toByteArray bs).IsValidUTF8 := by
  exact ByteArray.IsValidUTF8.intro (asciiChars bs) (utf8Encode_ascii bs h).symm

theorem toByteArray_asciiString (bs : List UInt8) (h : isAsciiBytes bs) :
    (asciiString bs).toByteArray = toByteArray bs := by
  simp only [asciiString, String.toByteArray_ofList]
  exact utf8Encode_ascii bs h

theorem fromUTF8?_ascii (bs : List UInt8) (h : isAsciiBytes bs) :
    String.fromUTF8? (toByteArray bs) = some (asciiString bs) := by
  have hv := isValidUTF8_of_ascii bs h
  simp only [String.fromUTF8?, hv, ↓reduceDIte]
  congr 1
  apply String.toByteArray_inj.mp
  change toByteArray bs = (asciiString bs).toByteArray
  exact (toByteArray_asciiString bs h).symm

theorem byteArray_toList_eq_data (b : ByteArray) : b.toList = b.data.toList := by
  have hloop : ∀ (i : Nat) (r : List UInt8), i ≤ b.size →
      ByteArray.toList.loop b i r = r.reverse ++ b.data.toList.drop i := by
    intro i r hi
    induction hn : b.size - i generalizing i r with
    | zero =>
      rw [ByteArray.toList.loop.eq_def]
      have hge : ¬ (i < b.size) := by omega
      simp only [hge, ↓reduceIte]
      have hlen : b.data.toList.length ≤ i := by
        have : b.size = b.data.toList.length := by cases b; simp [ByteArray.size]
        omega
      rw [List.drop_eq_nil_of_le hlen, List.append_nil]
    | succ k ih =>
      rw [ByteArray.toList.loop.eq_def]
      have hlt : i < b.size := by omega
      simp only [hlt, ↓reduceIte]
      rw [ih (i + 1) (b.get! i :: r) (by omega) (by omega)]
      rw [List.reverse_cons, List.append_assoc, List.singleton_append]
      have hlen : i < b.data.toList.length := by cases b; simpa [ByteArray.size] using hlt
      have hget : b.get! i = b.data.toList[i]'hlen := by
        cases b with | mk a =>
        have ha : i < a.size := by simpa [ByteArray.size] using hlt
        simp [ByteArray.get!, ha]
      rw [hget, ← List.drop_eq_getElem_cons hlen]
  unfold ByteArray.toList
  simpa using hloop 0 [] (Nat.zero_le _)

theorem toUTF8_toList_eq_bytes (s : String) (bs : List UInt8)
    (h : String.fromUTF8? (toByteArray bs) = some s) :
    s.toUTF8.toList = bs := by
  simp only [String.fromUTF8?] at h
  split at h
  · cases h
    rw [byteArray_toList_eq_data]
    simp [String.toUTF8, toByteArray]
  · cases h

theorem string_toByteArray_eq_toByteArray (s : String) :
    s.toByteArray = toByteArray s.toUTF8.toList := by
  rw [byteArray_toList_eq_data]
  cases hb : s.toByteArray
  simp [toByteArray, String.toUTF8, hb]

theorem fromUTF8?_toUTF8_toList (s : String) :
    String.fromUTF8? (toByteArray s.toUTF8.toList) = some s := by
  rw [← string_toByteArray_eq_toByteArray]
  simp [String.fromUTF8?, s.isValidUTF8, String.fromUTF8]

theorem utf8EncodeChar_all_ge_128 (c : Char) (hc : 128 ≤ c.toNat) :
    ∀ b ∈ String.utf8EncodeChar c, 128 ≤ b.toNat := by
  intro b hb
  unfold String.utf8EncodeChar at hb
  dsimp only at hb
  have hgt : ¬ c.val.toNat ≤ 127 := by change ¬ c.toNat ≤ 127; omega
  simp only [hgt, ↓reduceIte] at hb
  by_cases h1 : c.val.toNat ≤ 2047
  · simp only [h1, ↓reduceIte, List.mem_cons, List.not_mem_nil, or_false] at hb
    rcases hb with rfl | rfl <;> (rw [UInt8.toNat_ofNat']; omega)
  · simp only [h1, ↓reduceIte] at hb
    by_cases h2 : c.val.toNat ≤ 65535
    · simp only [h2, ↓reduceIte, List.mem_cons, List.not_mem_nil, or_false] at hb
      rcases hb with rfl | rfl | rfl <;> (rw [UInt8.toNat_ofNat']; omega)
    · simp only [h2, ↓reduceIte, List.mem_cons, List.not_mem_nil, or_false] at hb
      rcases hb with rfl | rfl | rfl | rfl <;> (rw [UInt8.toNat_ofNat']; omega)

theorem utf8EncodeChar_ne_nil (c : Char) : String.utf8EncodeChar c ≠ [] := by
  unfold String.utf8EncodeChar; dsimp only
  split
  · simp
  · split
    · simp
    · split <;> simp

theorem string_isAscii_iff (s : String) :
    isAsciiBytes s.toUTF8.toList ↔ ∀ c ∈ s.toList, c.toNat < 128 := by
  have hutf : s.toUTF8.toList = s.toList.flatMap String.utf8EncodeChar := by
    have h1 : (String.ofList s.toList).toByteArray = List.utf8Encode s.toList :=
      String.toByteArray_ofList
    rw [String.ofList_toList] at h1
    rw [byteArray_toList_eq_data]
    simp only [String.toUTF8, h1, List.utf8Encode, list_toByteArray_eq, toByteArray, List.toList_toArray]
  rw [hutf]
  constructor
  · intro h c hc
    by_contra hge
    have hge' : 128 ≤ c.toNat := by omega
    obtain ⟨b, hb⟩ := List.exists_mem_of_ne_nil _ (utf8EncodeChar_ne_nil c)
    have hmem : b ∈ s.toList.flatMap String.utf8EncodeChar := List.mem_flatMap.mpr ⟨c, hc, hb⟩
    have h1 := h b hmem
    have h2 := utf8EncodeChar_all_ge_128 c hge' b hb
    omega
  · intro h b hb
    obtain ⟨c, hc, hbc⟩ := List.mem_flatMap.mp hb
    have hlt := h c hc
    have heq := utf8EncodeChar_ascii (UInt8.ofNat c.toNat) (by
      rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]; exact hlt)
    have hch : Char.ofNat (UInt8.ofNat c.toNat).toNat = c := by
      rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]
      exact Char.ofNat_toNat c
    rw [hch] at heq
    rw [heq] at hbc
    simp only [List.mem_singleton] at hbc
    subst hbc
    rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]
    exact hlt

theorem string_eq_asciiString_of_isAscii (s : String) (h : isAsciiBytes s.toUTF8.toList) :
    s = asciiString s.toUTF8.toList := by
  have h1 := fromUTF8?_toUTF8_toList s
  have h2 := fromUTF8?_ascii s.toUTF8.toList h
  rw [h1] at h2
  exact Option.some.inj h2

/-! ## `@[step]` lemmas for low-level array/slice & character helpers -/

@[step]
theorem byte_or_spec (bs : Slice U8) (idx : Usize) (d : U8) :
    UpCoreStatusHex.uri.byte_or bs idx d ⦃ r =>
      r = (if h : idx.val < bs.length then bs.val[idx.val]'h else d) ⦄ := by
  unfold UpCoreStatusHex.uri.byte_or
  simp only [core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get, Slice.getElem?_Usize_eq, bind_tc_ok]
  by_cases h : idx.val < bs.length
  · simp [List.getElem?_eq_getElem h, h]
  · have hle : bs.val.length ≤ idx.val := by simp only [Slice.length] at h; omega
    simp [List.getElem?_eq_none hle, h]

@[step]
theorem array_byte_or_spec {N : Usize} (buf : Array U8 N) (idx : Usize) (d : U8)
    (h : idx.val < N.val) :
    UpCoreStatusHex.uri.array_byte_or buf idx d ⦃ r =>
      r = buf.val[idx.val]'(by have := buf.property; omega) ⦄ := by
  unfold UpCoreStatusHex.uri.array_byte_or
  simp only [lift, Array.to_slice, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get, Slice.getElem?_Usize_eq, Slice.from_val, bind_tc_ok]
  have hb : idx.val < buf.val.length := by have := buf.property; omega
  simp [List.getElem?_eq_getElem hb]

@[step]
theorem read_usize_or_spec {N : Usize} (buf : Array Usize N) (idx : Usize)
    (h : idx.val < N.val) :
    UpCoreStatusHex.uri.read_usize_or buf idx ⦃ r =>
      r = buf.val[idx.val]'(by have := buf.property; omega) ⦄ := by
  unfold UpCoreStatusHex.uri.read_usize_or
  simp only [lift, Array.to_slice, core.slice.Slice.get, core.slice.index.SliceIndexUsizeSlice,
    core.slice.index.Usize.get, Slice.getElem?_Usize_eq, Slice.from_val, bind_tc_ok]
  have hb : idx.val < buf.val.length := by have := buf.property; omega
  simp [List.getElem?_eq_getElem hb]

private theorem list_set_opt_some {α} (l : List α) (i : Nat) (x : α) :
    l.set_opt i (some x) = l.set i x := by
  induction l generalizing i with
  | nil => rfl
  | cons a tl ih =>
    cases i with
    | zero => rfl
    | succ j => simp [List.set_opt, ih]

@[step]
theorem write_byte_spec {N : Usize} (buf : Array U8 N) (idx : Usize) (val : U8)
    (h : idx.val < N.val) :
    UpCoreStatusHex.uri.write_byte buf idx val ⦃ res =>
      res.1 = true ∧ res.2.val = buf.val.set idx.val val ⦄ := by
  unfold UpCoreStatusHex.uri.write_byte
  simp only [lift, Array.to_slice_mut, Array.to_slice, core.slice.Slice.get_mut,
    core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get_mut,
    Slice.getElem?_Usize_eq, Slice.from_val, bind_tc_ok]
  have hb : idx.val < buf.val.length := by have := buf.property; omega
  simp [List.getElem?_eq_getElem hb, Slice.set_opt, list_set_opt_some, Array.from_slice,
    Array.property]

@[step]
theorem write_usize_spec {N : Usize} (buf : Array Usize N) (idx : Usize) (val : Usize)
    (h : idx.val < N.val) :
    UpCoreStatusHex.uri.write_usize buf idx val ⦃ res =>
      res.1 = true ∧ res.2.val = buf.val.set idx.val val ⦄ := by
  unfold UpCoreStatusHex.uri.write_usize
  simp only [lift, Array.to_slice_mut, Array.to_slice, core.slice.Slice.get_mut,
    core.slice.index.SliceIndexUsizeSlice, core.slice.index.Usize.get_mut,
    Slice.getElem?_Usize_eq, Slice.from_val, bind_tc_ok]
  have hb : idx.val < buf.val.length := by have := buf.property; omega
  simp [List.getElem?_eq_getElem hb, Slice.set_opt, list_set_opt_some, Array.from_slice,
    Array.property]

/-! ## Character helper specs (exact over all 256 `U8` values via finite kernel decision) -/

@[step]
theorem is_ascii_digit_spec (b : U8) :
    UpCoreStatusHex.uri.host.is_ascii_digit b ⦃ r => r = (Char.ofNat b.val).isDigit ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_ascii_digit
  simp only [lift, bind_ok, WP.spec_ok]
  cases b with | mk bv =>
  revert bv; change ∀ bv : BitVec 8, _; decide

@[step]
theorem is_ascii_lower_spec (b : U8) :
    UpCoreStatusHex.uri.host.is_ascii_lower b ⦃ r => r = (Char.ofNat b.val).isLower ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_ascii_lower
  simp only [lift, bind_ok, WP.spec_ok]
  cases b with | mk bv =>
  revert bv; change ∀ bv : BitVec 8, _; decide

@[step]
theorem is_ascii_upper_spec (b : U8) :
    UpCoreStatusHex.uri.host.is_ascii_upper b ⦃ r => r = (Char.ofNat b.val).isUpper ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_ascii_upper
  simp only [lift, bind_ok, WP.spec_ok]
  cases b with | mk bv =>
  revert bv; change ∀ bv : BitVec 8, _; decide

/-- `Char.ofNat` of a byte is a hexadecimal digit exactly when `decode_nibble` accepts it. -/
theorem decode_nibble_ok_iff (b : U8) :
    ∃ r, UpCoreStatusHex.hex.decode_nibble b = ok r ∧
      (UpCoreStatusHex.okValue r).map (·.val) = (if (Char.ofNat b.val).isHexDigit then
        some (UPProtocol.Basics.Hex.value (Char.ofNat b.val)) else none) := by
  obtain ⟨r, hr, h1, _⟩ := ok_of_spec (UpCoreStatusHex.decode_nibble_spec b)
  exact ⟨r, hr, h1⟩

@[step]
theorem is_hex_digit_spec (b : U8) :
    UpCoreStatusHex.uri.host.is_hex_digit b ⦃ r => r = (Char.ofNat b.val).isHexDigit ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_hex_digit
  obtain ⟨r, hr, h1⟩ := decode_nibble_ok_iff b
  rw [hr, bind_ok]
  cases r with
  | Ok v =>
    by_cases hx : (Char.ofNat b.val).isHexDigit = true
    · simp [core.result.Result.is_ok, hx]
    · simp [hx, UpCoreStatusHex.okValue] at h1
  | Err e =>
    by_cases hx : (Char.ofNat b.val).isHexDigit = true
    · simp [hx, UpCoreStatusHex.okValue] at h1
    · simp [core.result.Result.is_ok, hx]

@[step]
theorem hex_nibble_value_spec (b : U8) (h : (Char.ofNat b.val).isHexDigit = true) :
    UpCoreStatusHex.uri.host.hex_nibble_value b ⦃ r =>
      r.val = UPProtocol.Basics.Hex.value (Char.ofNat b.val) ∧ r.val < 16 ⦄ := by
  unfold UpCoreStatusHex.uri.host.hex_nibble_value
  obtain ⟨r, hr, h1⟩ := decode_nibble_ok_iff b
  rw [hr, bind_ok]
  have hlt := UpCoreStatusHex.value_lt_of_byte b h
  cases r with
  | Ok v =>
    simp only [h, ↓reduceIte, UpCoreStatusHex.okValue, Option.map_some, Option.some.injEq] at h1
    simp only [core.result.Result.unwrap_or, WP.spec_ok]
    exact ⟨h1, by omega⟩
  | Err e => simp [h, UpCoreStatusHex.okValue] at h1

@[step]
theorem upper_hex_byte_spec (nibble : U8) :
    UpCoreStatusHex.uri.host.upper_hex_byte nibble ⦃ r =>
      Char.ofNat r.val = UPProtocol.Basics.Hex.digit false (Fin.ofNat 16 nibble.val) ∧
      r.val < 128 ⦄ := by
  unfold UpCoreStatusHex.uri.host.upper_hex_byte
  have hm : (nibble &&& 15#u8).val = nibble.val % 16 := by
    simp only [UScalar.val_and]; exact Nat.and_two_pow_sub_one_eq_mod nibble.val 4
  have hlt : (nibble &&& 15#u8).val < 16 := by rw [hm]; exact Nat.mod_lt _ (by decide)
  simp only [lift, bind_ok]
  obtain ⟨r, hr, h1, _⟩ := ok_of_spec (UpCoreStatusHex.encode_nibble_upper_spec (nibble &&& 15#u8))
  rw [hr, bind_ok]
  have hfin : (⟨(nibble &&& 15#u8).val, hlt⟩ : Fin 16) = Fin.ofNat 16 nibble.val :=
    Fin.ext (by simp [Fin.ofNat, hm])
  cases r with
  | Ok d =>
    simp only [hlt, ↓reduceDIte, UpCoreStatusHex.okValue, Option.map_some, Option.some.injEq] at h1
    simp only [core.result.Result.unwrap_or, WP.spec_ok]
    rw [h1, hfin]
    have hd := UpCoreStatusHex.digit_toNat false (Fin.ofNat 16 nibble.val)
    refine ⟨Char.ofNat_toNat _, ?_⟩
    revert hd; generalize Fin.ofNat 16 nibble.val = k; revert k; decide
  | Err e =>
    simp only [hlt, ↓reduceDIte, UpCoreStatusHex.okValue, Option.map_none] at h1
    exact absurd h1 (by simp)

@[step]
theorem is_host_char_spec (b : U8) :
    UpCoreStatusHex.uri.host.is_host_char b ⦃ r =>
      r = UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_host_char
  step with is_ascii_lower_spec as ⟨d1, hd1⟩
  subst hd1
  by_cases h1 : (Char.ofNat b.val).isLower = true
  · simp only [h1, ↓reduceIte, WP.spec_ok, UPProtocol.Basics.UUri.hostChar, Bool.true_or]
  · simp only [h1, ↓reduceIte, Bool.false_eq_true]
    step with is_ascii_digit_spec as ⟨d2, hd2⟩
    subst hd2
    by_cases h2 : (Char.ofNat b.val).isDigit = true
    · simp only [h2, ↓reduceIte, WP.spec_ok, UPProtocol.Basics.UUri.hostChar, Bool.true_or, Bool.or_true]
    · simp only [h2, ↓reduceIte, Bool.false_eq_true]
      cases b with | mk bv =>
      revert h1 h2; revert bv; change ∀ bv : BitVec 8, _
      intro bv h1 h2
      split <;> simp only [WP.spec_ok] <;>
        (revert h1 h2; revert bv; decide)

def ipvFutureTailCharSpec (c : Char) : Bool :=
  UPProtocol.Basics.UUri.hostChar c || c.isUpper || "!$&'()*+,;=:".toList.contains c

@[step]
theorem is_ipv_future_tail_char_spec (b : U8) :
    UpCoreStatusHex.uri.host.is_ipv_future_tail_char b ⦃ r =>
      r = ipvFutureTailCharSpec (Char.ofNat b.val) ⦄ := by
  unfold UpCoreStatusHex.uri.host.is_ipv_future_tail_char
  step with is_host_char_spec as ⟨d1, hd1⟩
  subst hd1
  by_cases h1 : UPProtocol.Basics.UUri.hostChar (Char.ofNat b.val) = true
  · simp only [h1, ↓reduceIte, WP.spec_ok, ipvFutureTailCharSpec, Bool.true_or]
  · simp only [h1, ↓reduceIte, Bool.false_eq_true]
    step with is_ascii_upper_spec as ⟨d2, hd2⟩
    subst hd2
    by_cases h2 : (Char.ofNat b.val).isUpper = true
    · simp only [h2, ↓reduceIte, WP.spec_ok, ipvFutureTailCharSpec, Bool.true_or, Bool.or_true]
    · simp only [h2, ↓reduceIte, Bool.false_eq_true]
      cases b with | mk bv =>
      revert h1 h2; revert bv; change ∀ bv : BitVec 8, _
      intro bv h1 h2
      split <;> simp only [WP.spec_ok] <;>
        (revert h1 h2; revert bv; decide)

@[step]
theorem is_utf8_cont_spec (b : U8) :
    UpCoreStatusHex.uri.authority.is_utf8_cont b ⦃ r =>
      r = (toUInt8 b).isUTF8ContinuationByte ⦄ := by
  unfold UpCoreStatusHex.uri.authority.is_utf8_cont
  simp only [lift, bind_ok, WP.spec_ok]
  cases b with | mk bv =>
  revert bv; change ∀ bv : BitVec 8, _; decide

theorem hostChar_ascii (c : Char) (h : UPProtocol.Basics.UUri.hostChar c = true) : c.toNat < 128 := by
  unfold UPProtocol.Basics.UUri.hostChar at h
  simp only [Bool.or_eq_true, Char.isLower, Char.isDigit, Bool.and_eq_true, decide_eq_true_eq,
    List.contains_eq_mem] at h
  rcases h with (⟨_, h2⟩ | ⟨_, h2⟩) | hm
  · have : c.val.toNat ≤ ('z' : Char).val.toNat := h2
    have hz : ('z' : Char).val.toNat = 122 := rfl
    change c.val.toNat < 128; omega
  · have : c.val.toNat ≤ ('9' : Char).val.toNat := h2
    have h9 : ('9' : Char).val.toNat = 57 := rfl
    change c.val.toNat < 128; omega
  · have hlist : "-._~".toList = ['-', '.', '_', '~'] := rfl
    rw [hlist] at hm
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hm
    rcases hm with rfl | rfl | rfl | rfl <;> decide

theorem isHexDigit_ascii (c : Char) (h : c.isHexDigit = true) : c.toNat < 128 := by
  simp only [Char.isHexDigit, Char.isDigit, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq] at h
  rcases h with (⟨_, h2⟩ | ⟨_, h2⟩) | ⟨_, h2⟩
  · have : c.val.toNat ≤ ('9' : Char).val.toNat := h2
    have h9 : ('9' : Char).val.toNat = 57 := rfl
    change c.val.toNat < 128; omega
  · have : c.val.toNat ≤ ('f' : Char).val.toNat := h2
    have hf : ('f' : Char).val.toNat = 102 := rfl
    change c.val.toNat < 128; omega
  · have : c.val.toNat ≤ ('F' : Char).val.toNat := h2
    have hF : ('F' : Char).val.toNat = 70 := rfl
    change c.val.toNat < 128; omega

theorem ipvFutureTailCharSpec_ascii (c : Char) (h : ipvFutureTailCharSpec c = true) : c.toNat < 128 := by
  unfold ipvFutureTailCharSpec at h
  simp only [Bool.or_eq_true] at h
  rcases h with (hh | hu) | hs
  · exact hostChar_ascii c hh
  · simp only [Char.isUpper, decide_eq_true_eq] at hu
    have : c.val.toNat ≤ ('Z' : Char).val.toNat := hu.2
    have hZ : ('Z' : Char).val.toNat = 90 := rfl
    change c.val.toNat < 128; omega
  · have hlist : "!$&'()*+,;=:".toList =
        ['!', '$', '&', '\'', '(', ')', '*', '+', ',', ';', '=', ':'] := rfl
    rw [hlist] at hs
    have hmem : c ∈ ['!', '$', '&', '\'', '(', ')', '*', '+', ',', ';', '=', ':'] :=
      List.contains_iff_mem.mp hs
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hmem
    rcases hmem with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> decide

end UpCoreUri
