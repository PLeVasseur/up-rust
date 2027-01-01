-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Frame
import UpCorePlatform.Headline

/-!
# `up_core::profiles`: capacity profiles, sizing bounds, and lossless widening

Exact specifications covering:
* `align4`, `max_attributes_bytes`, `max_frame_meta_bytes`, and `STACK_VALUE_LIMIT`.
* All six named profile modules (`compact`, `traced`, `narrow`, `ecu`, `standard`, `large_token`).
* `HeaderProfile` implementation on `Custom<TOKEN_CAP, TRACE_CAP>`.
* `capacity_profile`, `widen_attributes_into`, `widen_frame_into`, and all 21 `WidensTo` pairs.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreAttributes UpCoreTransport

namespace UpCoreProfiles

/-! ## Sizing arithmetic and constants -/

theorem stack_value_limit_val : profiles.STACK_VALUE_LIMIT = 512#usize := by
  simp [profiles.STACK_VALUE_LIMIT]

theorem align4_spec (n : Usize) :
    ∃ r, profiles.align4 n = ok r ∧
      let rounded := core.num.Usize.saturating_add n 3#usize
      r = core.num.Usize.wrapping_sub rounded (rounded &&& 3#usize) ∧
      r.val % 4 = 0 := by
  unfold profiles.align4
  simp only [lift, bind_ok]
  refine ⟨_, rfl, rfl, ?_⟩
  set rounded := core.num.Usize.saturating_add n 3#usize
  have hmask : (rounded &&& 3#usize).val = rounded.val % 4 := by
    rw [UScalar.val_and]
    change rounded.val &&& 3 = rounded.val % 4
    exact Nat.and_two_pow_sub_one_eq_mod rounded.val 2
  have hle : (rounded &&& 3#usize).val ≤ rounded.val := by rw [hmask]; exact Nat.mod_le _ _
  have hsub : (core.num.Usize.wrapping_sub rounded (rounded &&& 3#usize)).val =
      rounded.val - (rounded &&& 3#usize).val := by
    rw [core.num.Usize.wrapping_sub_val_eq]
    have hb : rounded.val < UScalar.size UScalarTy.Usize := by
      have := rounded.hBounds
      simp only [UScalar.size, UScalarTy.Usize_numBits_eq] at this ⊢
      exact this
    have hsplit : rounded.val + (UScalar.size UScalarTy.Usize - (rounded &&& 3#usize).val) =
        (rounded.val - (rounded &&& 3#usize).val) + UScalar.size UScalarTy.Usize := by omega
    rw [hsplit, Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]
  rw [hsub, hmask]
  omega

theorem max_attributes_bytes_spec (tok tr : Usize) :
    ∃ a1 a2 r, profiles.align4 tok = ok a1 ∧ profiles.align4 tr = ok a2 ∧
      profiles.max_attributes_bytes tok tr = ok r ∧
      r = core.num.Usize.saturating_add (core.num.Usize.saturating_add 368#usize a1) a2 := by
  unfold profiles.max_attributes_bytes
  obtain ⟨a1, h1, -⟩ := align4_spec tok
  obtain ⟨a2, h2, -⟩ := align4_spec tr
  exact ⟨a1, a2, _, h1, h2, by simp [h1, h2, lift], rfl⟩

theorem max_frame_meta_bytes_spec (tok tr : Usize) :
    ∃ a r, profiles.max_attributes_bytes tok tr = ok a ∧
      profiles.max_frame_meta_bytes tok tr = ok r ∧
      r = core.num.Usize.saturating_add a 16#usize := by
  unfold profiles.max_frame_meta_bytes
  obtain ⟨_, _, a, _, _, ha, -⟩ := max_attributes_bytes_spec tok tr
  exact ⟨a, _, ha, by simp [ha], rfl⟩

/-! ## Named profile capacity constants -/

theorem named_profile_caps :
    profiles.compact.TOKEN_CAP = 0#usize ∧ profiles.compact.TRACE_CAP = 0#usize ∧
    profiles.traced.TOKEN_CAP = 0#usize ∧ profiles.traced.TRACE_CAP = 55#usize ∧
    profiles.narrow.TOKEN_CAP = 256#usize ∧ profiles.narrow.TRACE_CAP = 128#usize ∧
    profiles.ecu.TOKEN_CAP = 512#usize ∧ profiles.ecu.TRACE_CAP = 128#usize ∧
    profiles.standard.TOKEN_CAP = 2048#usize ∧ profiles.standard.TRACE_CAP = 128#usize ∧
    profiles.large_token.TOKEN_CAP = 4096#usize ∧ profiles.large_token.TRACE_CAP = 128#usize := by
  simp [profiles.compact.TOKEN_CAP, profiles.compact.TRACE_CAP,
    profiles.traced.TOKEN_CAP, profiles.traced.TRACE_CAP,
    profiles.narrow.TOKEN_CAP, profiles.narrow.TRACE_CAP,
    profiles.ecu.TOKEN_CAP, profiles.ecu.TRACE_CAP,
    profiles.standard.TOKEN_CAP, profiles.standard.TRACE_CAP,
    profiles.large_token.TOKEN_CAP, profiles.large_token.TRACE_CAP]

/-! ## `HeaderProfile` on `Custom<TOKEN_CAP, TRACE_CAP>` -/

private abbrev customHP (N M : Usize) :=
  profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent N M

theorem custom_header_profile_consts (N M : Usize) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TOKEN_CAP N M = N ∧
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TRACE_CAP N M = M ∧
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.MAX_ATTRIBUTES_BYTES N M =
      profiles.max_attributes_bytes N M ∧
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.MAX_FRAME_META_BYTES N M =
      profiles.max_frame_meta_bytes N M ∧
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.STACK_SAFE_BY_VALUE N M =
      (do let n ← profiles.max_frame_meta_bytes N M
          ok (n <= profiles.STACK_VALUE_LIMIT)) := by
  simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TOKEN_CAP,
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TRACE_CAP,
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.MAX_ATTRIBUTES_BYTES,
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.MAX_FRAME_META_BYTES,
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.STACK_SAFE_BY_VALUE]

theorem custom_header_profile_as_attributes_ref {N M : Usize}
    (a : attributes.owned.UAttributes N M) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.as_attributes_ref a =
      ok (ownedView a) := as_attributes_ref_eq a

theorem custom_header_profile_as_frame_ref {N M : Usize} (m : frame.FrameMeta N M) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.as_frame_ref m =
      ok (frameMetaRefView m) := as_frame_ref_eq m

theorem custom_header_profile_copy_attributes_from_ref {N M : Usize}
    (dst : attributes.owned.UAttributes N M) (v : attributes.header.UAttributesRef) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.copy_attributes_from_ref dst v =
      attributes.owned.UAttributes.impl.copy_from_ref_budget dst v := rfl

theorem custom_header_profile_copy_frame_from_ref {N M : Usize}
    (dst : frame.FrameMeta N M) (m : frame.FrameMetaRef) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.copy_frame_from_ref dst m =
      frame.FrameMeta.impl.copy_from_meta_ref dst m := rfl

theorem custom_header_profile_clear_attributes {N M : Usize}
    (a : attributes.owned.UAttributes N M) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.clear_attributes a =
      ok (clearedAttrs a) := clear_spec a

theorem custom_header_profile_clear_frame {N M : Usize} (m : frame.FrameMeta N M) :
    profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.clear_frame m =
      ok (clearedFrame m) := frame_clear_spec m

/-! ## `capacity_profile` -/

theorem capacity_profile_spec {P A F T Tr : Type}
    (hp : profiles.HeaderProfile P A F T Tr) (tok tr : Usize)
    (htok : hp.TOKEN_CAP = ok tok) (htr : hp.TRACE_CAP = ok tr)
    (slots slot_bytes listeners waiters stack_bytes : U32) :
    profiles.capacity_profile hp slots slot_bytes listeners waiters stack_bytes =
      ok (if tok.val ≤ 4294967295 ∧ tr.val ≤ 4294967295 then
            some { token := UScalar.cast .U32 tok, trace := UScalar.cast .U32 tr,
                   slots, slot_bytes, listeners, waiters, stack_bytes }
          else none) := by
  unfold profiles.capacity_profile
  simp only [htok, bind_ok]
  by_cases h1 : tok.val ≤ 4294967295
  · simp only [usize_to_u32_of_le tok h1, bind_ok, htr]
    by_cases h2 : tr.val ≤ 4294967295
    · simp [usize_to_u32_of_le tr h2, h1, h2]
    · have h2' : 4294967295 < tr.val := by omega
      simp [usize_to_u32_of_gt tr h2', h1, h2]
  · have h1' : 4294967295 < tok.val := by omega
    simp [usize_to_u32_of_gt tok h1', h1]

theorem custom_capacity_profile_spec (N M : Usize)
    (slots slot_bytes listeners waiters stack_bytes : U32) :
    profiles.capacity_profile
      (profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent N M)
      slots slot_bytes listeners waiters stack_bytes =
      ok (if N.val ≤ 4294967295 ∧ M.val ≤ 4294967295 then
            some { token := UScalar.cast .U32 N, trace := UScalar.cast .U32 M,
                   slots, slot_bytes, listeners, waiters, stack_bytes }
          else none) := by
  apply capacity_profile_spec
  · simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TOKEN_CAP]
  · simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TRACE_CAP]

/-! ## Lossless widening (`widen_attributes_into`, `widen_frame_into`, and all 21 `WidensTo` pairs) -/

theorem widen_attributes_into_spec {ST SR DT DR : Usize}
    (w : profiles.WidensTo (profiles.Custom ST SR) (profiles.Custom DT DR))
    (src : attributes.owned.UAttributes ST SR) (dst : attributes.owned.UAttributes DT DR)
    (ht : ST.val ≤ DT.val) (hr : SR.val ≤ DR.val) :
    ∃ out, profiles.widen_attributes_into (customHP ST SR) w (customHP DT DR) src dst = ok out ∧
      ownedView out = ownedView src ∧
      ∀ hasPayload,
        valid (absView (ownedView out)) hasPayload =
          valid (absView (ownedView src)) hasPayload := by
  unfold profiles.widen_attributes_into
  simp only [custom_header_profile_as_attributes_ref,
    custom_header_profile_copy_attributes_from_ref, bind_ok]
  obtain ⟨r, out, hcp, hok, -⟩ := copy_from_ref_budget_spec dst (ownedView src)
  obtain ⟨rfl, -, hview⟩ := hok (owned_token_fits_of_le src ht) (owned_trace_fits_of_le src hr)
  exact ⟨out, by simp [hcp], hview, fun _ => by rw [hview]⟩

theorem widen_frame_into_spec {ST SR DT DR : Usize}
    (w : profiles.WidensTo (profiles.Custom ST SR) (profiles.Custom DT DR))
    (src : frame.FrameMeta ST SR) (dst : frame.FrameMeta DT DR)
    (ht : ST.val ≤ DT.val) (hr : SR.val ≤ DR.val) :
    ∃ out, profiles.widen_frame_into (customHP ST SR) w (customHP DT DR) src dst = ok out ∧
      frameMetaRefView out = frameMetaRefView src ∧
      (bodyOf (absView (ownedView out.attributes)).encoding
        (out.payload_len.map (·.val))).bodyValid =
      (bodyOf (absView (ownedView src.attributes)).encoding
        (src.payload_len.map (·.val))).bodyValid := by
  unfold profiles.widen_frame_into
  simp only [custom_header_profile_as_frame_ref,
    custom_header_profile_copy_frame_from_ref, bind_ok]
  obtain ⟨r, out, hcp, hok, -⟩ := frame_copy_from_meta_ref_spec dst (frameMetaRefView src)
  obtain ⟨rfl, -, hview⟩ := hok (owned_token_fits_of_le src.attributes ht)
    (owned_trace_fits_of_le src.attributes hr)
  refine ⟨out, by simp [hcp], hview, ?_⟩
  have ha : ownedView out.attributes = ownedView src.attributes :=
    congrArg frame.FrameMetaRef.attributes hview
  have hl : out.payload_len = src.payload_len :=
    congrArg frame.FrameMetaRef.payload_len hview
  rw [ha, hl]

private abbrev WidensAttrs {ST SR DT DR : Usize}
    (w : profiles.WidensTo (profiles.Custom ST SR) (profiles.Custom DT DR)) : Prop :=
  ∀ (src : attributes.owned.UAttributes ST SR) (dst : attributes.owned.UAttributes DT DR),
    ∃ out, profiles.widen_attributes_into (customHP ST SR) w (customHP DT DR) src dst = ok out ∧
      ownedView out = ownedView src ∧
      ∀ hasPayload,
        valid (absView (ownedView out)) hasPayload =
          valid (absView (ownedView src)) hasPayload

/-- Every one of the 21 compile-time `WidensTo` pairs among the six named profiles preserves the
borrowed header view losslessly. -/
theorem named_profiles_widening_matrix :
    WidensAttrs profiles.Custom00.Insts.Up_coreProfilesWidensToCustom00 ∧
    WidensAttrs profiles.Custom00.Insts.Up_coreProfilesWidensToCustom055 ∧
    WidensAttrs profiles.Custom00.Insts.Up_coreProfilesWidensToCustom256128 ∧
    WidensAttrs profiles.Custom00.Insts.Up_coreProfilesWidensToCustom512128 ∧
    WidensAttrs profiles.Custom00.Insts.Up_coreProfilesWidensToCustom2048128 ∧
    WidensAttrs profiles.Custom00.Insts.Up_coreProfilesWidensToCustom4096128 ∧
    WidensAttrs profiles.Custom055.Insts.Up_coreProfilesWidensToCustom055 ∧
    WidensAttrs profiles.Custom055.Insts.Up_coreProfilesWidensToCustom256128 ∧
    WidensAttrs profiles.Custom055.Insts.Up_coreProfilesWidensToCustom512128 ∧
    WidensAttrs profiles.Custom055.Insts.Up_coreProfilesWidensToCustom2048128 ∧
    WidensAttrs profiles.Custom055.Insts.Up_coreProfilesWidensToCustom4096128 ∧
    WidensAttrs profiles.Custom256128.Insts.Up_coreProfilesWidensToCustom256128 ∧
    WidensAttrs profiles.Custom256128.Insts.Up_coreProfilesWidensToCustom512128 ∧
    WidensAttrs profiles.Custom256128.Insts.Up_coreProfilesWidensToCustom2048128 ∧
    WidensAttrs profiles.Custom256128.Insts.Up_coreProfilesWidensToCustom4096128 ∧
    WidensAttrs profiles.Custom512128.Insts.Up_coreProfilesWidensToCustom512128 ∧
    WidensAttrs profiles.Custom512128.Insts.Up_coreProfilesWidensToCustom2048128 ∧
    WidensAttrs profiles.Custom512128.Insts.Up_coreProfilesWidensToCustom4096128 ∧
    WidensAttrs profiles.Custom2048128.Insts.Up_coreProfilesWidensToCustom2048128 ∧
    WidensAttrs profiles.Custom2048128.Insts.Up_coreProfilesWidensToCustom4096128 ∧
    WidensAttrs profiles.Custom4096128.Insts.Up_coreProfilesWidensToCustom4096128 :=
  ⟨fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide),
   fun s d => widen_attributes_into_spec _ s d (by decide) (by decide)⟩

theorem custom_clone_spec {N M : Usize} (c : profiles.Custom N M) :
    profiles.Custom.Insts.CoreCloneClone.clone c = ok c := rfl

/-! ## Concrete non-vacuity witnesses for `up_core::profiles` -/

namespace Witness

def compactAttrs : attributes.owned.UAttributes 0#usize 0#usize :=
  ⟨none, none, none, none, 0#i32, 0#u32, none, emptyTokenSlot 0#usize, none, none, none, none⟩
def standardAttrs : attributes.owned.UAttributes 2048#usize 128#usize :=
  ⟨none, none, none, none, 0#i32, 0#u32, none, emptyTokenSlot 2048#usize, none, none, none, none⟩
def compactFrame : frame.FrameMeta 0#usize 0#usize := ⟨compactAttrs, none, 0#u16⟩
def standardFrame : frame.FrameMeta 2048#usize 128#usize := ⟨standardAttrs, none, 0#u16⟩

theorem stack_value_limit_val_w : type_of% stack_value_limit_val := stack_value_limit_val

theorem align4_spec_w : type_of% (align4_spec 55#usize) := align4_spec 55#usize

theorem max_attributes_bytes_spec_w : type_of% (max_attributes_bytes_spec 512#usize 128#usize) :=
  max_attributes_bytes_spec 512#usize 128#usize

theorem max_frame_meta_bytes_spec_w : type_of% (max_frame_meta_bytes_spec 512#usize 128#usize) :=
  max_frame_meta_bytes_spec 512#usize 128#usize

theorem named_profile_caps_w : type_of% named_profile_caps := named_profile_caps

theorem custom_header_profile_consts_w :
    type_of% (custom_header_profile_consts 512#usize 128#usize) :=
  custom_header_profile_consts 512#usize 128#usize

theorem custom_header_profile_as_attributes_ref_w :
    type_of% (custom_header_profile_as_attributes_ref compactAttrs) :=
  custom_header_profile_as_attributes_ref compactAttrs

theorem custom_header_profile_as_frame_ref_w :
    type_of% (custom_header_profile_as_frame_ref compactFrame) :=
  custom_header_profile_as_frame_ref compactFrame

theorem custom_header_profile_copy_attributes_from_ref_w :
    type_of% (custom_header_profile_copy_attributes_from_ref standardAttrs (ownedView compactAttrs)) :=
  custom_header_profile_copy_attributes_from_ref standardAttrs (ownedView compactAttrs)

theorem custom_header_profile_copy_frame_from_ref_w :
    type_of% (custom_header_profile_copy_frame_from_ref standardFrame (frameMetaRefView compactFrame)) :=
  custom_header_profile_copy_frame_from_ref standardFrame (frameMetaRefView compactFrame)

theorem custom_header_profile_clear_attributes_w :
    type_of% (custom_header_profile_clear_attributes compactAttrs) :=
  custom_header_profile_clear_attributes compactAttrs

theorem custom_header_profile_clear_frame_w :
    type_of% (custom_header_profile_clear_frame compactFrame) :=
  custom_header_profile_clear_frame compactFrame

theorem capacity_profile_spec_w :
    type_of% (capacity_profile_spec
      (profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent 512#usize 128#usize)
      512#usize 128#usize
      (by simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TOKEN_CAP])
      (by simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TRACE_CAP])
      2#u32 32#u32 0#u32 0#u32 4096#u32) :=
  capacity_profile_spec
    (profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent 512#usize 128#usize)
    512#usize 128#usize
    (by simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TOKEN_CAP])
    (by simp [profiles.Custom.Insts.Up_coreProfilesHeaderProfileUAttributesFrameMetaTokenBufTraceParent.TRACE_CAP])
    2#u32 32#u32 0#u32 0#u32 4096#u32

theorem custom_capacity_profile_spec_w :
    type_of% (custom_capacity_profile_spec 512#usize 128#usize 2#u32 32#u32 0#u32 0#u32 4096#u32) :=
  custom_capacity_profile_spec 512#usize 128#usize 2#u32 32#u32 0#u32 0#u32 4096#u32

theorem widen_attributes_into_spec_w :
    type_of% (widen_attributes_into_spec
      profiles.Custom00.Insts.Up_coreProfilesWidensToCustom2048128
      compactAttrs standardAttrs (by decide) (by decide)) :=
  widen_attributes_into_spec
    profiles.Custom00.Insts.Up_coreProfilesWidensToCustom2048128
    compactAttrs standardAttrs (by decide) (by decide)

theorem widen_frame_into_spec_w :
    type_of% (widen_frame_into_spec
      profiles.Custom00.Insts.Up_coreProfilesWidensToCustom2048128
      compactFrame standardFrame (by decide) (by decide)) :=
  widen_frame_into_spec
    profiles.Custom00.Insts.Up_coreProfilesWidensToCustom2048128
    compactFrame standardFrame (by decide) (by decide)

theorem named_profiles_widening_matrix_w : type_of% named_profiles_widening_matrix :=
  named_profiles_widening_matrix

theorem custom_clone_spec_w : type_of% (custom_clone_spec (N := 0#usize) (M := 0#usize) ()) :=
  custom_clone_spec (N := 0#usize) (M := 0#usize) ()

end Witness

end UpCoreProfiles
