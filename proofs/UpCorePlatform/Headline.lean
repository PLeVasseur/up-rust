-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.Bytes
import UpCorePlatform.Capacity

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform

namespace UpCorePlatform

/-- The compile-time host target profile pairs the extracted host width and byte order. -/
theorem host_profile_spec :
    platform.TargetProfile.impl.HOST = ⟨platform.HOST_WIDTH, platform.HOST_ENDIAN⟩ ∧
      absWidth platform.HOST_WIDTH = .bits64 ∧
      absEndian platform.HOST_ENDIAN = .littleEndian := by
  refine ⟨?_, ?_, ?_⟩
  · simp [platform.TargetProfile.impl.HOST]
  · simp [platform.HOST_WIDTH, absWidth]
  · simp [platform.HOST_ENDIAN, absEndian]

/-- The alignment test is precisely divisibility,
even when the mathematical sum exceeds the address width. -/
theorem aligned_spec (a : U32) (ha : isPow2 a.val = true) (x y : U64) :
    platform.PowerOfTwoAlign.impl.sum_is_aligned_u64 a x y =
      ok (decide ((x.val + y.val) % a.val = 0)) :=
  sum_is_aligned_u64_eq_mod a ((power_of_two_new_spec a).2.mp ha) x y

theorem aligned_round_u64_spec (a : U32) (ha : isPow2 a.val = true) (n : U64) :
    ∃ r, platform.PowerOfTwoAlign.impl.round_up_u64 a n = ok r ∧
      r.map UScalar.val = rounded n.val a.val U64.max :=
  round_up_u64_spec a ((power_of_two_new_spec a).2.mp ha) n

theorem aligned_round_usize_spec (a : U32) (ha : isPow2 a.val = true) (n : Usize) :
    ∃ r, platform.PowerOfTwoAlign.impl.round_up_usize a n = ok r ∧
      r.map UScalar.val = rounded n.val a.val Usize.max :=
  round_up_usize_spec a ((power_of_two_new_spec a).2.mp ha) n

/-- Byte-order refinement for either spec order, independently of the host. -/
def order : Endian → platform.Endian
  | .littleEndian => .Little
  | .bigEndian => .Big

theorem abs_order (e : Endian) : absEndian (order e) = e := by cases e <;> rfl

theorem read_u16_order (e : Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u16 (order e) s p = ok r ∧
      r.map UScalar.val = (if p.val + 2 ≤ s.val.length then
        some (decode e ((s.val.drop p.val).take 2)) else none) := by
  simpa only [abs_order] using read_u16_spec (order e) s p

theorem write_u16_order (e : Endian) (dst : Slice U8) (p : Usize) (x : U16) :
    ∃ r, platform.write_u16 (order e) dst p x = ok r ∧
      Written dst p (encode e x.bv) r := by
  simpa only [abs_order] using write_u16_spec (order e) dst p x

theorem read_u32_order (e : Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u32 (order e) s p = ok r ∧
      r.map UScalar.val = (if p.val + 4 ≤ s.val.length then
        some (decode e ((s.val.drop p.val).take 4)) else none) := by
  simpa only [abs_order] using read_u32_spec (order e) s p

theorem write_u32_order (e : Endian) (dst : Slice U8) (p : Usize) (x : U32) :
    ∃ r, platform.write_u32 (order e) dst p x = ok r ∧
      Written dst p (encode e x.bv) r := by
  simpa only [abs_order] using write_u32_spec (order e) dst p x

theorem read_u48_order (e : Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u48 (order e) s p = ok r ∧
      r.map UScalar.val = (if p.val + 6 ≤ s.val.length then
        some (decode e ((s.val.drop p.val).take 6)) else none) := by
  simpa only [abs_order] using read_u48_spec (order e) s p

theorem write_u48_order (e : Endian) (dst : Slice U8) (p : Usize) (x : U64) :
    ∃ r, platform.write_u48 (order e) dst p x = ok r ∧
      if x.val < 2^48 then Written dst p (sixBytes e x) r else r = (false, dst) := by
  simpa only [abs_order] using write_u48_spec (order e) dst p x

theorem read_u64_order (e : Endian) (s : Slice U8) (p : Usize) :
    ∃ r, platform.read_u64 (order e) s p = ok r ∧
      r.map UScalar.val = (if p.val + 8 ≤ s.val.length then
        some (decode e ((s.val.drop p.val).take 8)) else none) := by
  simpa only [abs_order] using read_u64_spec (order e) s p

theorem write_u64_order (e : Endian) (dst : Slice U8) (p : Usize) (x : U64) :
    ∃ r, platform.write_u64 (order e) dst p x = ok r ∧
      Written dst p (encode e x.bv) r := by
  simpa only [abs_order] using write_u64_spec (order e) dst p x

/-- The expected read is defined on lists, without a machine width. An invalid
window gives the ordinary refusal, and a valid window decodes the entire field. -/
def fieldValue (e : Endian) (pos bytes : Nat) (s : List U8) : Option Nat :=
  if pos + bytes ≤ s.length then some (decode e ((s.drop pos).take bytes)) else none

/-- Non-empty acceptance domain for `read_u{16,32,48,64}`: every slice within `Usize.max`. -/
def ValidReadSlice (s : Slice U8) : Prop := s.val.length ≤ Usize.max

private theorem validReadSlice_inhabited : ∃ s : Slice U8, ValidReadSlice s :=
  ⟨Slice.from [0#u8, 1#u8, 2#u8, 3#u8, 4#u8, 5#u8, 6#u8, 7#u8] (by scalar_tac),
   by simp [ValidReadSlice]; scalar_tac⟩

open UPProtocol.Proof.Platform.AeneasBridge (TierATotal)

theorem read_u16_tierA (e : Endian) (p : Usize) :
    TierATotal (fun s : Slice U8 => ok (fieldValue e p.val 2 s.val)) ValidReadSlice
      (fun s => do
        let r ← platform.read_u16 (order e) s p
        ok (r.map UScalar.val)) where
  inhabited := validReadSlice_inhabited
  refine s _ := by
    obtain ⟨r, hr, hv⟩ := read_u16_order e s p
    simp only [hr, bind_ok, hv, fieldValue]

theorem read_u32_tierA (e : Endian) (p : Usize) :
    TierATotal (fun s : Slice U8 => ok (fieldValue e p.val 4 s.val)) ValidReadSlice
      (fun s => do
        let r ← platform.read_u32 (order e) s p
        ok (r.map UScalar.val)) where
  inhabited := validReadSlice_inhabited
  refine s _ := by
    obtain ⟨r, hr, hv⟩ := read_u32_order e s p
    simp only [hr, bind_ok, hv, fieldValue]

theorem read_u48_tierA (e : Endian) (p : Usize) :
    TierATotal (fun s : Slice U8 => ok (fieldValue e p.val 6 s.val)) ValidReadSlice
      (fun s => do
        let r ← platform.read_u48 (order e) s p
        ok (r.map UScalar.val)) where
  inhabited := validReadSlice_inhabited
  refine s _ := by
    obtain ⟨r, hr, hv⟩ := read_u48_order e s p
    simp only [hr, bind_ok, hv, fieldValue]

theorem read_u64_tierA (e : Endian) (p : Usize) :
    TierATotal (fun s : Slice U8 => ok (fieldValue e p.val 8 s.val)) ValidReadSlice
      (fun s => do
        let r ← platform.read_u64 (order e) s p
        ok (r.map UScalar.val)) where
  inhabited := validReadSlice_inhabited
  refine s _ := by
    obtain ⟨r, hr, hv⟩ := read_u64_order e s p
    simp only [hr, bind_ok, hv, fieldValue]

end UpCorePlatform
