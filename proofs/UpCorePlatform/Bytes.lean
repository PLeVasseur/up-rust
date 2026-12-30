-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.Common
import UpCoreTransport.Generic
import UpCoreUuid.Bytes

open Aeneas Aeneas.Std Result UpCoreStatusHex UpCoreTransport
open UPProtocol.Platform

namespace UpCorePlatform

/-- Byte order on a list. The value model uses least-significant octets first. -/
def ordered (e : Endian) (xs : List U8) : List U8 :=
  match e with
  | .littleEndian => xs
  | .bigEndian => xs.reverse

def encode {w : Nat} (e : Endian) (x : BitVec w) : List U8 :=
  ordered e (x.toLEBytes.map (@UScalar.mk .U8))

def octetsNat (xs : List (BitVec 8)) : Nat := (BitVec.fromLEBytes xs).toNat

def decode (e : Endian) (xs : List U8) : Nat :=
  octetsNat ((ordered e xs).map U8.bv)

theorem decode_encode {w : Nat} (h : w % 8 = 0) (e : Endian) (x : BitVec w) :
    decode e (encode e x) = x.toNat := by
  have i : U8.bv ∘ (@UScalar.mk .U8) = id := rfl
  cases e <;> simp only [decode, encode, ordered, List.reverse_reverse, List.map_map, i, List.map_id] <;>
    unfold octetsNat <;> rw [BitVec.fromLEBytes_toLEBytes h, BitVec.toNat_cast]

theorem encode_length {w : Nat} (e : Endian) (x : BitVec w) :
    (encode e x).length = (w + 7) / 8 := by
  cases e <;> simp [encode, ordered, BitVec.toLEBytes_length]

/-- A write preserves both surrounding regions. Failure preserves the entire destination. -/
def Written (dst : Slice U8) (pos : Usize) (bytes : List U8) (r : Bool × Slice U8) : Prop :=
  if pos.val + bytes.length ≤ dst.val.length then
    r.1 = true ∧ r.2.val = overwrite dst.val bytes pos.val
  else r = (false, dst)

theorem just_written {d : Slice U8} {pos : Usize} {bs : List U8} {r : Bool × Slice U8}
    (hw : Written d pos bs r) (yes : r.1 = true) :
    pos.val + bs.length ≤ r.2.val.length ∧ (r.2.val.drop pos.val).take bs.length = bs := by
  unfold Written at hw
  split at hw
  · next h =>
    rw [hw.2, overwrite_length _ _ _ h]
    refine ⟨h, ?_⟩
    have hl : (d.val.take pos.val).length = pos.val := by simp; omega
    unfold overwrite
    rw [List.append_assoc, List.drop_append_of_le_length (by omega), List.drop_eq_nil_of_le (by omega),
      List.nil_append, List.take_left]
  · simp [hw] at yes

theorem checked_window (src : Slice U8) (pos k : Usize) :
    (match Usize.checked_add pos k with
     | none => false
     | some last => decide (last ≤ Slice.len src)) =
      decide (pos.val + k.val ≤ src.val.length) := by
  have ha := Usize.checked_add_bv_spec pos k
  have hl := src.property
  cases h : Usize.checked_add pos k with
  | none =>
    rw [h] at ha
    change Usize.max < pos.val + k.val at ha
    simp [show ¬pos.val + k.val ≤ src.val.length by omega]
  | some last =>
    rw [h] at ha
    simp only [UScalar.le_equiv, ha.2.1, Slice.len_val]

theorem get_byte (s : Slice U8) (p i : Usize) (h : p.val + i.val < s.val.length) :
    core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice U8) s
        (core.num.Usize.wrapping_add p i) = ok (some s.val[p.val + i.val]) := by
  have hl := s.property
  simp only [slice_get_eq, UpCoreStatusHex.usize_wadd p i (by omega), List.getElem?_eq_getElem h]

/-- Reading a field of 2 bytes needs the whole region and never wraps the index. -/
theorem read_u16_spec (e : platform.Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u16 e s p = ok r ∧
      r.map UScalar.val = (if p.val + 2 ≤ s.val.length then
        some (decode (absEndian e) ((s.val.drop p.val).take 2)) else none) := by
  have hw := checked_window s p 2#usize
  simp only [show (2#usize).val = 2 from rfl] at hw
  unfold platform.read_u16
  cases h : Usize.checked_add p 2#usize with
  | none =>
    rw [h] at hw
    simp at hw
    exact ⟨none, by simp [lift], by simp [hw]⟩
  | some last =>
    rw [h] at hw
    by_cases hlast : last > Slice.len s
    · have no : ¬p.val + 2 ≤ s.val.length := by
        simp at hw; exact fun h => hlast.not_ge (hw.mpr h)
      exact ⟨none, by simp only [lift, bind_ok, hlast, ↓reduceIte], by simp [no]⟩
    have fit : p.val + 2 ≤ s.val.length := by
      simp at hw; exact hw.mp (le_of_not_gt hlast)
    have field : (s.val.drop p.val).take 2 =
        [s.val[p.val]'(by omega), s.val[p.val + 1]'(by omega)] := by
      apply List.ext_getElem
      · simp; omega
      · intro i hi _
        have : i < 2 := by simp at hi; omega
        rcases i with _ | (_ | i) <;>
          first | omega | simp [List.getElem_drop]
    have h0 : p.val < s.val.length := by omega
    have h1 := get_byte s p 1#usize (by change p.val + 1 < s.val.length; omega)
    simp only [lift, bind_ok, hlast, ↓reduceIte, fit, field, slice_get_eq s p, List.getElem?_eq_getElem h0,
      h1]
    cases e <;> refine ⟨_, rfl, ?_⟩ <;>
      simp [decode, octetsNat, ordered, absEndian, core.num.U16.from_le_bytes, core.num.U16.from_be_bytes,
        UScalar.val, BitVec.fromBEBytes] <;> rfl

/-- Reading a field of 4 bytes needs the whole region and never wraps the index. -/
theorem read_u32_spec (e : platform.Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u32 e s p = ok r ∧
      r.map UScalar.val = (if p.val + 4 ≤ s.val.length then
        some (decode (absEndian e) ((s.val.drop p.val).take 4)) else none) := by
  have hw := checked_window s p 4#usize
  simp only [show (4#usize).val = 4 from rfl] at hw
  unfold platform.read_u32
  cases h : Usize.checked_add p 4#usize with
  | none =>
    rw [h] at hw
    simp at hw
    exact ⟨none, by simp [lift], by simp [hw]⟩
  | some last =>
    rw [h] at hw
    by_cases hlast : last > Slice.len s
    · have no : ¬p.val + 4 ≤ s.val.length := by
        simp at hw; exact fun h => hlast.not_ge (hw.mpr h)
      exact ⟨none, by simp only [lift, bind_ok, hlast, ↓reduceIte], by simp [no]⟩
    have fit : p.val + 4 ≤ s.val.length := by
      simp at hw; exact hw.mp (le_of_not_gt hlast)
    have field : (s.val.drop p.val).take 4 =
        [s.val[p.val]'(by omega), s.val[p.val + 1]'(by omega),
         s.val[p.val + 2]'(by omega), s.val[p.val + 3]'(by omega)] := by
      apply List.ext_getElem
      · simp; omega
      · intro i hi _
        have : i < 4 := by simp at hi; omega
        rcases i with _ | (_ | (_ | (_ | i))) <;>
          first | omega | simp [List.getElem_drop]
    have h0 : p.val < s.val.length := by omega
    have h1 := get_byte s p 1#usize (by change p.val + 1 < s.val.length; omega)
    have h2 := get_byte s p 2#usize (by change p.val + 2 < s.val.length; omega)
    have h3 := get_byte s p 3#usize (by change p.val + 3 < s.val.length; omega)
    simp only [lift, bind_ok, hlast, ↓reduceIte, fit, field, slice_get_eq s p, List.getElem?_eq_getElem h0,
      h1, h2, h3]
    cases e <;> refine ⟨_, rfl, ?_⟩ <;>
      simp [decode, octetsNat, ordered, absEndian, core.num.U32.from_le_bytes, core.num.U32.from_be_bytes,
        UScalar.val, BitVec.fromBEBytes] <;> rfl

/-- Reading a field of 8 bytes needs the whole region and never wraps the index. -/
theorem read_u64_spec (e : platform.Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u64 e s p = ok r ∧
      r.map UScalar.val = (if p.val + 8 ≤ s.val.length then
        some (decode (absEndian e) ((s.val.drop p.val).take 8)) else none) := by
  have hw := checked_window s p 8#usize
  simp only [show (8#usize).val = 8 from rfl] at hw
  unfold platform.read_u64
  cases h : Usize.checked_add p 8#usize with
  | none =>
    rw [h] at hw
    simp at hw
    exact ⟨none, by simp [lift], by simp [hw]⟩
  | some last =>
    rw [h] at hw
    by_cases hlast : last > Slice.len s
    · have no : ¬p.val + 8 ≤ s.val.length := by
        simp at hw; exact fun h => hlast.not_ge (hw.mpr h)
      exact ⟨none, by simp only [lift, bind_ok, hlast, ↓reduceIte], by simp [no]⟩
    have fit : p.val + 8 ≤ s.val.length := by
      simp at hw; exact hw.mp (le_of_not_gt hlast)
    have field : (s.val.drop p.val).take 8 =
        [s.val[p.val]'(by omega), s.val[p.val + 1]'(by omega),
         s.val[p.val + 2]'(by omega), s.val[p.val + 3]'(by omega),
         s.val[p.val + 4]'(by omega), s.val[p.val + 5]'(by omega),
         s.val[p.val + 6]'(by omega), s.val[p.val + 7]'(by omega)] := by
      apply List.ext_getElem
      · simp; omega
      · intro i hi _
        have : i < 8 := by simp at hi; omega
        rcases i with _ | (_ | (_ | (_ | (_ | (_ | (_ | (_ | i))))))) <;>
          first | omega | simp [List.getElem_drop]
    have h0 : p.val < s.val.length := by omega
    have h1 := get_byte s p 1#usize (by change p.val + 1 < s.val.length; omega)
    have h2 := get_byte s p 2#usize (by change p.val + 2 < s.val.length; omega)
    have h3 := get_byte s p 3#usize (by change p.val + 3 < s.val.length; omega)
    have h4 := get_byte s p 4#usize (by change p.val + 4 < s.val.length; omega)
    have h5 := get_byte s p 5#usize (by change p.val + 5 < s.val.length; omega)
    have h6 := get_byte s p 6#usize (by change p.val + 6 < s.val.length; omega)
    have h7 := get_byte s p 7#usize (by change p.val + 7 < s.val.length; omega)
    simp only [lift, bind_ok, hlast, ↓reduceIte, fit, field, slice_get_eq s p, List.getElem?_eq_getElem h0,
      h1, h2, h3, h4, h5, h6, h7]
    cases e <;> refine ⟨_, rfl, ?_⟩ <;>
      simp [decode, octetsNat, ordered, absEndian, core.num.U64.from_le_bytes, core.num.U64.from_be_bytes,
        UScalar.val, BitVec.fromBEBytes] <;> rfl

/-- Reading a field of 6 bytes needs the whole region and never wraps the index. -/
theorem read_u48_spec (e : platform.Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u48 e s p = ok r ∧
      r.map UScalar.val = (if p.val + 6 ≤ s.val.length then
        some (decode (absEndian e) ((s.val.drop p.val).take 6)) else none) := by
  have hw := checked_window s p 6#usize
  simp only [show (6#usize).val = 6 from rfl] at hw
  unfold platform.read_u48
  cases h : Usize.checked_add p 6#usize with
  | none =>
    rw [h] at hw
    simp at hw
    exact ⟨none, by simp [lift], by simp [hw]⟩
  | some last =>
    rw [h] at hw
    by_cases hlast : last > Slice.len s
    · have no : ¬p.val + 6 ≤ s.val.length := by
        simp at hw; exact fun h => hlast.not_ge (hw.mpr h)
      exact ⟨none, by simp only [lift, bind_ok, hlast, ↓reduceIte], by simp [no]⟩
    have fit : p.val + 6 ≤ s.val.length := by
      simp at hw; exact hw.mp (le_of_not_gt hlast)
    have field : (s.val.drop p.val).take 6 =
        [s.val[p.val]'(by omega), s.val[p.val + 1]'(by omega),
         s.val[p.val + 2]'(by omega), s.val[p.val + 3]'(by omega),
         s.val[p.val + 4]'(by omega), s.val[p.val + 5]'(by omega)] := by
      apply List.ext_getElem
      · simp; omega
      · intro i hi _
        have : i < 6 := by simp at hi; omega
        rcases i with _ | (_ | (_ | (_ | (_ | (_ | i))))) <;>
          first | omega | simp [List.getElem_drop]
    have h0 : p.val < s.val.length := by omega
    have h1 := get_byte s p 1#usize (by change p.val + 1 < s.val.length; omega)
    have h2 := get_byte s p 2#usize (by change p.val + 2 < s.val.length; omega)
    have h3 := get_byte s p 3#usize (by change p.val + 3 < s.val.length; omega)
    have h4 := get_byte s p 4#usize (by change p.val + 4 < s.val.length; omega)
    have h5 := get_byte s p 5#usize (by change p.val + 5 < s.val.length; omega)
    simp only [lift, bind_ok, hlast, ↓reduceIte, fit, field, slice_get_eq s p, List.getElem?_eq_getElem h0,
      h1, h2, h3, h4, h5]
    have little (a : Std.Array U8 8#usize) :
        (core.num.U64.from_le_bytes a).val = UpCoreUuid.leVal (a.val.map fun x => UInt8.ofNat x.val) := by
      rw [← UpCoreUuid.fromLEBytes_toNat]
      simp only [core.num.U64.from_le_bytes, UScalar.val, BitVec.toNat_cast]
    cases e <;> refine ⟨_, rfl, ?_⟩ <;>
      simp [decode, octetsNat, ordered, absEndian, little, UpCoreUuid.from_be_bytes64_val,
        UpCoreUuid.fromLEBytes_toNat, UpCoreUuid.leVal]

theorem write_u16_spec (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U16) :
    ∃ r, platform.write_u16 e dst p x = ok r ∧ Written dst p (encode (absEndian e) x.bv) r := by
  cases e
  · obtain ⟨r, hr, h⟩ := copy_into_spec dst p (Array.to_slice (core.num.U16.to_le_bytes x))
    exact ⟨r, by simp only [platform.write_u16, bind_ok, lift, hr],
      by simpa [Written, encode, ordered, absEndian, Array.to_slice, core.num.U16.to_le_bytes] using h⟩
  · obtain ⟨r, hr, h⟩ := copy_into_spec dst p (Array.to_slice (core.num.U16.to_be_bytes x))
    exact ⟨r, by simp only [platform.write_u16, bind_ok, lift, hr],
      by simpa [Written, encode, ordered, absEndian, Array.to_slice, core.num.U16.to_be_bytes,
        BitVec.toBEBytes] using h⟩

theorem roundtrip_u16 (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U16)
    (out : Slice U8) (h : platform.write_u16 e dst p x = ok (true, out)) :
    platform.read_u16 e out p = ok (some x) := by
  obtain ⟨r, hr, hw⟩ := write_u16_spec e dst p x
  rw [h, ok.injEq] at hr
  subst r
  obtain ⟨fit,field⟩ := just_written hw rfl
  rw [encode_length] at fit field
  obtain ⟨r, hr, hv⟩ := read_u16_spec e out p
  rw [hr]
  rw [ite_eq_left fit, field, decode_encode (by decide)] at hv
  cases r with
  | none => contradiction
  | some z => exact congrArg (fun a => ok (some a)) (UScalar.eq_of_val_eq (Option.some.inj hv))

theorem write_u32_spec (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U32) :
    ∃ r, platform.write_u32 e dst p x = ok r ∧ Written dst p (encode (absEndian e) x.bv) r := by
  cases e
  · obtain ⟨r, hr, h⟩ := copy_into_spec dst p (Array.to_slice (core.num.U32.to_le_bytes x))
    exact ⟨r, by simp only [platform.write_u32, bind_ok, lift, hr],
      by simpa [Written, encode, ordered, absEndian, Array.to_slice, core.num.U32.to_le_bytes] using h⟩
  · obtain ⟨r, hr, h⟩ := copy_into_spec dst p (Array.to_slice (core.num.U32.to_be_bytes x))
    exact ⟨r, by simp only [platform.write_u32, bind_ok, lift, hr],
      by simpa [Written, encode, ordered, absEndian, Array.to_slice, core.num.U32.to_be_bytes,
        BitVec.toBEBytes] using h⟩

theorem roundtrip_u32 (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U32)
    (out : Slice U8) (h : platform.write_u32 e dst p x = ok (true, out)) :
    platform.read_u32 e out p = ok (some x) := by
  obtain ⟨r, hr, hw⟩ := write_u32_spec e dst p x
  rw [h, ok.injEq] at hr
  subst r
  obtain ⟨fit,field⟩ := just_written hw rfl
  rw [encode_length] at fit field
  obtain ⟨r, hr, hv⟩ := read_u32_spec e out p
  rw [hr]
  rw [ite_eq_left fit, field, decode_encode (by decide)] at hv
  cases r with
  | none => contradiction
  | some z => exact congrArg (fun a => ok (some a)) (UScalar.eq_of_val_eq (Option.some.inj hv))

theorem write_u64_spec (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U64) :
    ∃ r, platform.write_u64 e dst p x = ok r ∧ Written dst p (encode (absEndian e) x.bv) r := by
  cases e
  · obtain ⟨r, hr, h⟩ := copy_into_spec dst p (Array.to_slice (core.num.U64.to_le_bytes x))
    exact ⟨r, by simp only [platform.write_u64, bind_ok, lift, hr],
      by simpa [Written, encode, ordered, absEndian, Array.to_slice, core.num.U64.to_le_bytes] using h⟩
  · obtain ⟨r, hr, h⟩ := copy_into_spec dst p (Array.to_slice (core.num.U64.to_be_bytes x))
    exact ⟨r, by simp only [platform.write_u64, bind_ok, lift, hr],
      by simpa [Written, encode, ordered, absEndian, Array.to_slice, core.num.U64.to_be_bytes,
        BitVec.toBEBytes] using h⟩

theorem roundtrip_u64 (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U64)
    (out : Slice U8) (h : platform.write_u64 e dst p x = ok (true, out)) :
    platform.read_u64 e out p = ok (some x) := by
  obtain ⟨r, hr, hw⟩ := write_u64_spec e dst p x
  rw [h, ok.injEq] at hr
  subst r
  obtain ⟨fit,field⟩ := just_written hw rfl
  rw [encode_length] at fit field
  obtain ⟨r, hr, hv⟩ := read_u64_spec e out p
  rw [hr]
  rw [ite_eq_left fit, field, decode_encode (by decide)] at hv
  cases r with
  | none => contradiction
  | some z => exact congrArg (fun a => ok (some a)) (UScalar.eq_of_val_eq (Option.some.inj hv))

/-- Low 48 bits, in the requested order. -/
def sixBytes (e : Endian) (x : U64) : List U8 :=
  ordered e ((x.bv.toLEBytes.map (@UScalar.mk .U8)).take 6)

theorem six_length (e : Endian) (x : U64) : (sixBytes e x).length = 6 := by
  cases e <;> simp [sixBytes, ordered, BitVec.toLEBytes_length]

def sixArray (e : Endian) (x : U64) : Std.Array U8 6#usize :=
  Array.from (sixBytes e x) (six_length e x)

theorem decode_six (e : Endian) (x : U64) (h : x.val < 2^48) :
    decode e (sixBytes e x) = x.val := by
  have size : (UpCoreUuid.leBytes 6 x.val).length = 6 := by
    simp [UpCoreUuid.leBytes]
  have hl : (x.bv.toLEBytes.map (@UScalar.mk .U8)).map (fun b => UInt8.ofNat b.val) =
      UpCoreUuid.leBytes 8 x.val := by
    rw [List.map_map]
    exact UpCoreUuid.toLEBytes_leBytes 8 64 x.bv rfl
  have ht := congrArg (List.take 6) hl
  rw [show 8 = 6 + 2 from rfl, UpCoreUuid.leBytes_add, List.take_append_of_le_length (le_of_eq size.symm),
    List.take_of_length_le (le_of_eq size)] at ht
  have ho : ordered e (sixBytes e x) = (x.bv.toLEBytes.map (@UScalar.mk .U8)).take 6 := by
    cases e <;> simp [sixBytes, ordered]
  rw [decode, ho, octetsNat, UpCoreUuid.fromLEBytes_toNat, List.map_take, ht,
    UpCoreUuid.leVal_leBytes, Nat.mod_eq_of_lt (show x.val < 256^6 from h)]

private theorem index8 (a : Std.Array U8 8#usize) (i : Usize) (h : i.val < 8) :
    Array.index_usize a i = ok (a.val[i.val]'(by rw [a.property]; exact h)) := by
  simp only [Array.index_usize, Array.getElem?_Usize_eq,
    List.getElem?_eq_getElem (show i.val < a.val.length by rw [a.property]; exact h)]

theorem write_u48_spec (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U64) :
    ∃ r, platform.write_u48 e dst p x = ok r ∧
      if x.val < 2^48 then Written dst p (sixBytes (absEndian e) x) r else r = (false, dst) := by
  have hlim : x ≥ platform.U48_LIMIT ↔ ¬ x.val < 2^48 := by unfold platform.U48_LIMIT; change 2^48 ≤ x.val ↔ _; exact not_lt.symm
  by_cases h : x.val < 2^48
  · have hm : ¬ x ≥ platform.U48_LIMIT := fun he => (hlim.mp he) h
    obtain ⟨r, hr, hw⟩ := copy_into_spec dst p (Array.to_slice (sixArray (absEndian e) x))
    refine ⟨r, ?_, by rw [ite_eq_left h]; simpa [Written, sixArray, Array.to_slice] using hw⟩
    rw [← hr]
    cases e <;> simp only [platform.write_u48, hm, ↓reduceIte, bind_ok, lift, index8 _ 0#usize (by decide),
      index8 _ 1#usize (by decide),
      index8 _ 2#usize (by decide),
      index8 _ 3#usize (by decide),
      index8 _ 4#usize (by decide),
      index8 _ 5#usize (by decide),
      index8 _ 6#usize (by decide),
      index8 _ 7#usize (by decide)]
    all_goals
      apply congrArg (fun a : Std.Array U8 6#usize => transport.copy_into dst p (Array.to_slice a))
      apply Std.Array.ext
      simp only [Array.make_val, sixArray, Array.from_val, core.num.U64.to_le_bytes,
        core.num.U64.to_be_bytes, BitVec.toBEBytes, sixBytes, absEndian, ordered]
      simp [BitVec.toLEBytes]
  · exact ⟨(false, dst), by simp only [platform.write_u48, hlim.mpr h, ↓reduceIte], by rw [ite_eq_right h]⟩

theorem roundtrip_u48 (e : platform.Endian) (dst : Slice U8) (p : Usize) (x : U64)
    (out : Slice U8) (h : platform.write_u48 e dst p x = ok (true, out)) :
    platform.read_u48 e out p = ok (some x) := by
  obtain ⟨r, hr, hw⟩ := write_u48_spec e dst p x
  rw [h, ok.injEq] at hr
  subst r
  split at hw
  · next small =>
    obtain ⟨fit,field⟩ := just_written hw rfl
    rw [six_length] at fit field
    obtain ⟨r, hr, hv⟩ := read_u48_spec e out p
    rw [hr]
    rw [ite_eq_left fit, field, decode_six _ x small] at hv
    cases r with
    | none => contradiction
    | some z => exact congrArg (fun a => ok (some a)) (UScalar.eq_of_val_eq (Option.some.inj hv))
  · simp at hw

end UpCorePlatform
