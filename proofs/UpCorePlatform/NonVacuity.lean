-- SPDX-License-Identifier: Apache-2.0
import UpCorePlatform.Headline

open Aeneas Aeneas.Std Result UpCoreStatusHex
open UPProtocol.Platform UPProtocol.Proof.Platform.AeneasBridge

namespace UpCorePlatform.NonVacuity

def local32 : platform.TargetProfile := ⟨.Bits32, .Little⟩

def realizedTarget : TargetParams :=
  geometry (if UScalarTy.Usize.numBits = 32 then .Bits32 else .Bits64)

theorem realized : Matches realizedTarget UScalarTy.Usize.numBits := by
  unfold realizedTarget Matches
  rw [UScalarTy.Usize_numBits_eq]
  rcases System.Platform.numBits_eq with h | h <;> rw [h] <;> rfl

def grantedTarget : TargetParams := { realizedTarget with routeAlignMax := 4096 }

theorem alignment_granted :
    (64#u32).val ≤ min grantedTarget.routeAlignMax (min 64 grantedTarget.alignmentMax) := by
  unfold grantedTarget realizedTarget
  split <;>
    simp [geometry, TargetParams.alignmentMax, absWidth, UPProtocol.Platform.WordWidth.bits]

theorem address_edges :
    platform.extent_fits .Bits32 4294967280#u64 16#u64 = ok true ∧
    platform.extent_fits .Bits32 4294967280#u64 17#u64 = ok false ∧
    platform.extent_fits .Bits32 1#u64 2147483648#u64 = ok false ∧
    platform.extent_fits .Bits64 1#u64 2147483648#u64 = ok true ∧
    platform.extent_fits .Bits64 0#u64 0#u64 = ok false := by
  simp only [extent_fits_spec]
  exact ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem alignment_edges :
    platform.PowerOfTwoAlign.impl.new 0#u32 = ok none ∧
    platform.PowerOfTwoAlign.impl.new 3#u32 = ok none ∧
    platform.PowerOfTwoAlign.impl.new 64#u32 = ok (some 64#u32) := by
  simp only [(power_of_two_new_spec _).1]
  exact ⟨rfl, rfl, rfl⟩

def word : platform.NativeAbiDescriptor :=
  ⟨1#u32, 1#u32, 8#u32, 8#u32, 8#u32, .Big, .Bits32, none⟩

def wide : platform.NativeAbiDescriptor :=
  ⟨1#u32, 1#u32, 8192#u32, 8192#u32, 8192#u32, .Little, .Bits32, none⟩

theorem word_alignment : PowerOfTwoWf word.align := ⟨3, by decide, rfl⟩

def zstWord : platform.NativeAbiDescriptor :=
  ⟨1#u32, 1#u32, 0#u32, 0#u32, 8#u32, .Big, .Bits32, none⟩

theorem admission_edges :
    platform.NativeAbiDescriptor.impl.admits_on word local32 8#u64 8#u32 8#u32 = ok false ∧
    platform.NativeAbiDescriptor.impl.admits_on word ⟨.Bits32, .Big⟩ 8#u64 8#u32 4#u32 = ok false ∧
    platform.NativeAbiDescriptor.impl.admits_on word ⟨.Bits32, .Big⟩ 8#u64 8#u32 8#u32 = ok true ∧
    platform.NativeAbiDescriptor.impl.admits_on zstWord ⟨.Bits32, .Big⟩ 0#u64 8#u32 8#u32 = ok true ∧
    platform.NativeAbiDescriptor.impl.admits_on zstWord ⟨.Bits32, .Big⟩ 8#u64 8#u32 8#u32 = ok true ∧
    platform.NativeAbiDescriptor.impl.admits_on wide local32 8192#u64 8192#u32 4096#u32 = ok false ∧
    platform.NativeAbiDescriptor.impl.admits_on wide local32 8192#u64 8192#u32 8192#u32 = ok true := by
  have hw : PowerOfTwoWf wide.align := ⟨13, by decide, rfl⟩
  have hz : PowerOfTwoWf zstWord.align := ⟨3, by decide, rfl⟩
  simp only [admits_on_spec word _ _ _ _ word_alignment,
    admits_on_spec zstWord _ _ _ _ hz, admits_on_spec wide _ _ _ _ hw]
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

def capacity : platform.CapacityProfile :=
  ⟨512#u32, 128#u32, 2#u32, 32#u32, 0#u32, 0#u32, 4096#u32⟩

theorem capacity_edges :
    platform.CapacityProfile.impl.fits_on capacity local32 = ok true ∧
    platform.CapacityProfile.impl.fits_on { capacity with stack_bytes := 0#u32 } local32 = ok false ∧
    platform.CapacityProfile.impl.fits_on { capacity with slots := 0#u32 } local32 = ok false ∧
    platform.CapacityProfile.impl.fits_on { capacity with token := 2147483647#u32 } local32 = ok false ∧
    platform.CapacityProfile.impl.fits_on { capacity with slots := 67108864#u32 } local32 = ok false ∧
    platform.CapacityProfile.impl.fits_on { capacity with waiters := 2147483648#u32 } local32 = ok false := by
  simp only [fits_on_spec]
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

def speed : Slice U8 :=
  Slice.from [6#u8, 4#u8, 0#u8, 0#u8, 0#u8, 0#u8, 0#u8, 0#u8] (by scalar_tac)

theorem speed_orders :
    encode .littleEndian (1030#u64).bv = speed.val ∧
    encode .bigEndian (1030#u64).bv =
      [0#u8, 0#u8, 0#u8, 0#u8, 0#u8, 0#u8, 4#u8, 6#u8] ∧
    platform.write_u48 .Little speed 0#usize 281474976710656#u64 = ok (false, speed) := by
  obtain ⟨r, hr, he⟩ := write_u48_spec .Little speed 0#usize 281474976710656#u64
  rw [ite_eq_right (by decide)] at he
  refine ⟨?_, ?_, he ▸ hr⟩
  · simp [encode, ordered, speed, BitVec.toLEBytes]; exact ⟨rfl, rfl, rfl⟩
  · simp [encode, ordered, BitVec.toLEBytes]; exact ⟨rfl, rfl, rfl⟩

theorem round_up_and_cast_edges :
    type_of% (round_up_on_spec grantedTarget realized 64#u32 rfl 64 alignment_granted 65#usize) ∧
    type_of% (u64_to_usize_spec realizedTarget realized 4294967296#u64) :=
  ⟨round_up_on_spec grantedTarget realized 64#u32 rfl 64 alignment_granted 65#usize,
   u64_to_usize_spec realizedTarget realized 4294967296#u64⟩

theorem read_u16_tierA_w : type_of% (read_u16_tierA .littleEndian 0#usize) :=
  read_u16_tierA .littleEndian 0#usize

theorem read_u32_tierA_w : type_of% (read_u32_tierA .littleEndian 0#usize) :=
  read_u32_tierA .littleEndian 0#usize

theorem read_u48_tierA_w : type_of% (read_u48_tierA .littleEndian 0#usize) :=
  read_u48_tierA .littleEndian 0#usize

theorem read_u64_tierA_w : type_of% (read_u64_tierA .bigEndian 0#usize) :=
  read_u64_tierA .bigEndian 0#usize

theorem word_width_clone_spec_w : type_of% (word_width_clone_spec .Bits32) :=
  word_width_clone_spec .Bits32

theorem endian_clone_spec_w : type_of% (endian_clone_spec .Little) :=
  endian_clone_spec .Little

theorem target_profile_clone_spec_w : type_of% (target_profile_clone_spec local32) :=
  target_profile_clone_spec local32

theorem power_of_two_align_clone_spec_w : type_of% (power_of_two_align_clone_spec 64#u32) :=
  power_of_two_align_clone_spec 64#u32

theorem native_abi_descriptor_clone_spec_w : type_of% (native_abi_descriptor_clone_spec word) :=
  native_abi_descriptor_clone_spec word

theorem capacity_profile_clone_spec_w : type_of% (capacity_profile_clone_spec capacity) :=
  capacity_profile_clone_spec capacity

end UpCorePlatform.NonVacuity
