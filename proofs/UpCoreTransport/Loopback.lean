-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Wire

/-!
# `up_core::loopback`: slots, wiping, routes, and pristine initialization

Each helper and private step of `Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>` is given an exact
specification:

* `slice_all_zero`, `free_slot_is_wiped`, `verify_free_slots_wiped`, and `verify_loan_tail_wiped`
  characterize zeroed payload bytes, cleared metadata, cleared encoded metadata, and default
  `Held` slot access.
* `wipe_bytes`, `wipe`, `set_meta_ref`, `set_encoded_meta`, `set_slot_access`,
  `arm_commit_ack_loss`, and `clear_all` keep slot bytes, metadata, and access classes canonical.
* `admit_route`, `check_send_route`, and `retire_route` enforce endpoint, alignment, sizing,
  metadata-length, capacity, and generation-stamped retirement laws.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

theorem loopback_align_val : loopback.LOOPBACK_ALIGN.val = 64 := by simp [loopback.LOOPBACK_ALIGN]
theorem loopback_meta_cap_val : loopback.LOOPBACK_META_CAP.val = 256 := by
  simp [loopback.LOOPBACK_META_CAP]
theorem last_generation_val : loopback.LAST_GENERATION.val = U32.max := by
  simp [loopback.LAST_GENERATION, U32.max, U32.numBits_def]

abbrev LB (S B N M : Usize) := loopback.Loopback S B N M

/-! ## Array and slice helpers -/

theorem from_slice_set {α} {N : Usize} (a : Std.Array α N) (i : Usize) (x : α) :
    Array.from_slice a ((Array.to_slice a).set_opt i (some x)) = a.set i x := by
  apply Std.Array.ext
  simp [Array.from_slice, Array.to_slice, Slice.set_opt, set_opt_some]

theorem from_slice_same {α} {N : Usize} (a : Std.Array α N) (i : Usize) :
    Array.from_slice a ((Array.to_slice a).set_opt i none) = a := by
  apply Std.Array.ext
  simp [Array.from_slice, Array.to_slice, Slice.set_opt, set_opt_none]

theorem array_set_out {α} {N : Usize} (a : Std.Array α N) (i : Usize) (x : α)
    (h : a.val[i.val]? = none) : a.set i x = a := by
  apply Std.Array.ext
  simp [List.set_eq_of_length_le (List.getElem?_eq_none_iff.mp h)]

variable {S B N M : Usize}

/-- A slot with every byte zero. -/
def zeroSlot (B : Usize) : loopback.Slot B := ⟨Array.repeat B 0#u8⟩

theorem slot_empty_eq (B : Usize) : loopback.Slot.impl.EMPTY B = zeroSlot B := by
  simp [loopback.Slot.impl.EMPTY, zeroSlot]

/-- An empty encoded-metadata slot (all bytes zero, length 0, absent). -/
def emptyEncodedMeta : loopback.EncodedMetaSlot := ⟨Array.repeat 256#usize 0#u8, 0#u32, false⟩

theorem encoded_meta_empty_eq : loopback.EncodedMetaSlot.impl.EMPTY = emptyEncodedMeta := by
  simp [loopback.EncodedMetaSlot.impl.EMPTY, emptyEncodedMeta]

theorem encoded_meta_clear_spec (e : loopback.EncodedMetaSlot) :
    loopback.EncodedMetaSlot.impl.clear e = ok emptyEncodedMeta := by
  unfold loopback.EncodedMetaSlot.impl.clear emptyEncodedMeta
  simp only [lift, Array.to_slice_mut, slice_fill_u8_eq, bind_ok]
  have helen : (Array.to_slice e.bytes).val.length = (256#usize).val := by
    simp only [Array.to_slice, Slice.from_val, array_len]
  have hlen : (Slice.from (List.replicate (Array.to_slice e.bytes).val.length 0#u8)
      (by rw [List.length_replicate, helen]; scalar_tac)).val.length = (256#usize).val := by
    rw [Slice.from_val, List.length_replicate, helen]
  have hbytes : Array.from_slice e.bytes
      (Slice.from (List.replicate (Array.to_slice e.bytes).val.length 0#u8)
        (by rw [List.length_replicate, helen]; scalar_tac)) = Array.repeat 256#usize 0#u8 := by
    apply Std.Array.ext
    rw [Array.from_slice_val _ _ hlen, Slice.from_val, Array.repeat_val, helen]
  simp only [uncurry_apply_pair]
  rw [hbytes]

/-- The all-zero `FrameMeta` produced by `FrameMeta::empty_raw` and `FrameMeta::EMPTY`. -/
def emptyFrame (N M : Usize) : frame.FrameMeta N M :=
  ⟨⟨none, none, none, none, 0#i32, 0#u32, none, emptyTokenSlot N, none, none, none, none⟩, none, 0#u16⟩

theorem frame_empty_raw_eq (N M : Usize) :
    frame.FrameMeta.impl.empty_raw N M = ok (emptyFrame N M) := by
  simp [frame.FrameMeta.impl.empty_raw, attributes.owned.UAttributes.impl.empty_raw,
    token_slot_empty_eq, emptyFrame]

theorem frame_empty_eq (N M : Usize) :
    frame.FrameMeta.impl.EMPTY N M = ok (emptyFrame N M) := by
  rw [frame_empty_const_spec, frame_empty_raw_eq]

/-- The logical metadata stored in slot `k`: `some m` when `meta_present[k]` is `true`. -/
def slotMeta (lb : LB S B N M) (k : Nat) : Option (frame.FrameMeta N M) :=
  match lb.meta_present.val[k]?, lb.metas.val[k]? with
  | some true, some m => some m
  | _, _ => none

/-- Metadata array after clearing slot `i` in place. -/
def clearedMetas (lb : LB S B N M) (i : Usize) : Std.Array (frame.FrameMeta N M) S :=
  match lb.metas.val[i.val]? with
  | some m => lb.metas.set i (clearedFrame m)
  | none => lb.metas

/-- Slot `i` with its bytes zeroed, metadata cleared, encoded metadata cleared, and access reset to
`Held`. -/
def wiped (lb : LB S B N M) (i : Usize) : LB S B N M :=
  { lb with
    slots := lb.slots.set i (zeroSlot B),
    metas := clearedMetas lb i,
    meta_present := lb.meta_present.set i false,
    encoded_metas := lb.encoded_metas.set i emptyEncodedMeta,
    slot_access := lb.slot_access.set i .Held }

/-- Store metadata `m` in slot `i` and mark `meta_present[i] = true`. -/
def withMeta (lb : LB S B N M) (i : Usize) (m : frame.FrameMeta N M) : LB S B N M :=
  { lb with metas := lb.metas.set i m, meta_present := lb.meta_present.set i true }

theorem slotMeta_withMeta_self {lb : LB S B N M} {i : Usize} {m : frame.FrameMeta N M}
    (hi : i.val < S.val) : slotMeta (withMeta lb i m) i.val = some m := by
  have hp : i.val < lb.meta_present.val.length := by rw [array_len]; exact hi
  have hm : i.val < lb.metas.val.length := by rw [array_len]; exact hi
  simp [slotMeta, withMeta, Array.set_val_eq, List.getElem?_set_self hp, List.getElem?_set_self hm]

theorem slotMeta_withMeta_ne {lb : LB S B N M} {i : Usize} {m : frame.FrameMeta N M} {k : Nat}
    (hk : k ≠ i.val) : slotMeta (withMeta lb i m) k = slotMeta lb k := by
  simp [slotMeta, withMeta, Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)]

theorem slotMeta_wiped_self (lb : LB S B N M) (i : Usize) :
    slotMeta (wiped lb i) i.val = none := by
  unfold slotMeta wiped
  simp only [Array.set_val_eq]
  by_cases hi : i.val < lb.meta_present.val.length
  · rw [List.getElem?_set_self hi]
  · rw [List.getElem?_eq_none (by rw [List.length_set]; omega)]

theorem slotMeta_wiped_ne {lb : LB S B N M} {i : Usize} {k : Nat} (hk : k ≠ i.val) :
    slotMeta (wiped lb i) k = slotMeta lb k := by
  unfold slotMeta wiped clearedMetas
  cases lb.metas.val[i.val]? <;> simp [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)]

/-! ## Scalar helpers and `slice_all_zero` -/

theorem address_ref_spec (a : Option uri.UUri) : loopback.address_ref a = ok a := by
  cases a <;> rfl

theorem payload_len_or_zero_spec (len : Option U32) :
    loopback.payload_len_or_zero len = ok (len.getD 0#u32) := by
  cases len <;> rfl

/-- Address checks: source must be well-formed and concrete; optional sink must be well-formed. -/
def validEndpoints (source : uri.UUri) (sink : Option uri.UUri) : Bool :=
  (UpCoreUri.absUUri source).wellFormed && decide (UpCoreUri.absUUri source).concrete &&
  sink.all (fun u => (UpCoreUri.absUUri u).wellFormed)

theorem valid_endpoints_spec (source : uri.UUri) (sink : Option uri.UUri) :
    loopback.valid_endpoints source sink = ok (validEndpoints source sink) := by
  cases sink <;>
    simp only [loopback.valid_endpoints, validEndpoints, uuri_is_valid_eq, uuri_is_concrete_eq,
      Option.all, bind_ok] <;>
    cases (UpCoreUri.absUUri source).wellFormed <;>
    cases (decide (UpCoreUri.absUUri source).concrete) <;> rfl

private theorem u8_or_eq_zero_iff (a b : U8) : (a ||| b) = 0#u8 ↔ a = 0#u8 ∧ b = 0#u8 := by
  constructor
  · intro h
    have hbv : a.bv ||| b.bv = 0#8 := congrArg UScalar.bv h
    have ⟨ha, hb⟩ : a.bv = 0#8 ∧ b.bv = 0#8 := by bv_decide
    exact ⟨UScalar.eq_of_val_eq (congrArg BitVec.toNat ha),
      UScalar.eq_of_val_eq (congrArg BitVec.toNat hb)⟩
  · rintro ⟨rfl, rfl⟩; rfl

theorem slice_all_zero_loop_unfold (bytes : Slice U8) (diff : U8) (idx : Usize) :
    loopback.slice_all_zero_loop bytes diff idx =
      (do let r ← loopback.slice_all_zero_loop.body bytes diff idx
          match r with
          | ControlFlow.cont (d, j) => loopback.slice_all_zero_loop bytes d j
          | ControlFlow.done b => ok b) := by
  rw [loopback.slice_all_zero_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨d, j⟩ | b <;> rfl

/-- Every byte in `l` at index `k ≥ start` is zero. -/
def AllZeroFrom (l : List U8) (start : Nat) : Prop :=
  ∀ (k : Nat) (x : U8), start ≤ k → l[k]? = some x → x = 0#u8

theorem slice_all_zero_loop_spec (bytes : Slice U8) :
    ∀ (m : Nat) (diff : U8) (idx : Usize), bytes.val.length - idx.val = m →
      ∃ b, loopback.slice_all_zero_loop bytes diff idx = ok b ∧
        (b = true ↔ diff = 0#u8 ∧ AllZeroFrom bytes.val idx.val) := by
  intro m
  induction m with
  | zero =>
    intro diff idx hm
    rw [slice_all_zero_loop_unfold]; unfold loopback.slice_all_zero_loop.body
    have hge : ¬ idx < Slice.len bytes := by have := Slice.len_val bytes; scalar_tac
    refine ⟨decide (diff = 0#u8), by simp [hge], ?_⟩
    simp only [decide_eq_true_eq, iff_self_and]
    intro _ k x hk hx
    have hlt := getElem?_lt hx; omega
  | succ m ih =>
    intro diff idx hm
    rw [slice_all_zero_loop_unfold]; unfold loopback.slice_all_zero_loop.body
    have hlt_nat : idx.val < bytes.val.length := by omega
    have hlt : idx < Slice.len bytes := by have := Slice.len_val bytes; scalar_tac
    have hg : bytes.val[idx.val]? = some (bytes.val[idx.val]'hlt_nat) :=
      List.getElem?_eq_getElem hlt_nat
    have hmax : bytes.val.length ≤ Usize.max := slice_len_le_max bytes
    have hw : (core.num.Usize.wrapping_add idx 1#usize).val = idx.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    obtain ⟨b, hb, hbp⟩ :=
      ih (diff ||| bytes.val[idx.val]'hlt_nat) (core.num.Usize.wrapping_add idx 1#usize)
        (by rw [hw]; omega)
    refine ⟨b, by simp only [hlt, ↓reduceIte, slice_get_eq, hg, lift, bind_ok, hb], ?_⟩
    rw [hbp, hw, u8_or_eq_zero_iff]
    constructor
    · rintro ⟨⟨hd, hcur⟩, hrest⟩
      refine ⟨hd, fun k x hk hx => ?_⟩
      by_cases hki : k = idx.val
      · subst hki; rw [hg] at hx; cases hx; exact hcur
      · exact hrest k x (by omega) hx
    · rintro ⟨hd, hall⟩
      exact ⟨⟨hd, hall idx.val _ (le_refl _) hg⟩, fun k x hk hx => hall k x (by omega) hx⟩

theorem slice_all_zero_spec (bytes : Slice U8) (start : Usize) :
    ∃ b, loopback.slice_all_zero bytes start = ok b ∧
      (b = true ↔ AllZeroFrom bytes.val start.val) := by
  obtain ⟨b, hb, hbp⟩ := slice_all_zero_loop_spec bytes (bytes.val.length - start.val) 0#u8 start rfl
  exact ⟨b, hb, by simpa using hbp⟩

/-! ## Wiping and setting slot metadata -/

theorem wipe_bytes_spec (lb : LB S B N M) (i : Usize) :
    loopback.Loopback.impl.wipe_bytes lb i =
      ok { lb with slots := lb.slots.set i (zeroSlot B) } := by
  unfold loopback.Loopback.impl.wipe_bytes
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
  cases h : (Array.to_slice lb.slots).val[i.val]? with
  | none =>
    have h' : lb.slots.val[i.val]? = none := by simpa [Array.to_slice] using h
    simp only [uncurry_apply_pair, h]
    rw [from_slice_same, array_set_out _ _ _ h']
  | some x =>
    simp only [uncurry_apply_pair, h, slice_fill_u8_eq, bind_ok]
    have hlen : (Slice.from (List.replicate (Array.to_slice x.bytes).val.length 0#u8)
        (by simp [Array.to_slice]; scalar_tac)).val.length = B.val := by
      simp [Array.to_slice]
    have hbytes : Array.from_slice x.bytes
        (Slice.from (List.replicate (Array.to_slice x.bytes).val.length 0#u8)
          (by simp [Array.to_slice]; scalar_tac)) = Array.repeat B 0#u8 := by
      apply Std.Array.ext
      rw [Array.from_slice_val _ _ hlen]
      simp [Array.to_slice, Array.repeat]
    rw [hbytes, from_slice_set]; rfl

theorem wipe_spec (lb : LB S B N M) (i : Usize) :
    loopback.Loopback.impl.wipe lb i = ok (wiped lb i) := by
  unfold loopback.Loopback.impl.wipe wiped clearedMetas
  simp only [wipe_bytes_spec, lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  by_cases hi : i.val < S.val
  · have hm_lt : i.val < lb.metas.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < lb.meta_present.val.length := by rw [array_len]; exact hi
    have he_lt : i.val < lb.encoded_metas.val.length := by rw [array_len]; exact hi
    have ha_lt : i.val < lb.slot_access.val.length := by rw [array_len]; exact hi
    have hm : (Array.to_slice lb.metas).val[i.val]? = some (lb.metas.val[i.val]'hm_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hm_lt]
    have hp : (Array.to_slice lb.meta_present).val[i.val]? =
        some (lb.meta_present.val[i.val]'hp_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hp_lt]
    have he : (Array.to_slice lb.encoded_metas).val[i.val]? =
        some (lb.encoded_metas.val[i.val]'he_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem he_lt]
    have ha : (Array.to_slice lb.slot_access).val[i.val]? =
        some (lb.slot_access.val[i.val]'ha_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem ha_lt]
    have hm' : lb.metas.val[i.val]? = some (lb.metas.val[i.val]'hm_lt) :=
      List.getElem?_eq_getElem hm_lt
    simp only [hm, hm', hp, he, ha, frame_clear_spec, encoded_meta_clear_spec, bind_ok,
      from_slice_set]
  · have hm_none : lb.metas.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have hp_none : lb.meta_present.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have he_none : lb.encoded_metas.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have ha_none : lb.slot_access.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have hm : (Array.to_slice lb.metas).val[i.val]? = none := by
      simpa [Array.to_slice] using hm_none
    have hp : (Array.to_slice lb.meta_present).val[i.val]? = none := by
      simpa [Array.to_slice] using hp_none
    have he : (Array.to_slice lb.encoded_metas).val[i.val]? = none := by
      simpa [Array.to_slice] using he_none
    have ha : (Array.to_slice lb.slot_access).val[i.val]? = none := by
      simpa [Array.to_slice] using ha_none
    simp only [hm, hm_none, hp, he, ha, bind_ok, from_slice_same,
      array_set_out _ _ _ hp_none, array_set_out _ _ _ he_none, array_set_out _ _ _ ha_none]

theorem set_meta_ref_spec (lb : LB S B N M) (i : Usize) (src : frame.FrameMetaRef)
    (ht : TokenFits N src.attributes) (hp : TraceFits M src.attributes) :
    ∃ lb', loopback.Loopback.impl.set_meta_ref lb i src = ok lb' ∧
      lb'.lanes = lb.lanes ∧ lb'.slots = lb.slots ∧
      lb'.encoded_metas = lb.encoded_metas ∧ lb'.slot_access = lb.slot_access ∧
      lb'.routes = lb.routes ∧ lb'.next_commit_ack_loss = lb.next_commit_ack_loss ∧
      (∀ k, k ≠ i.val → slotMeta lb' k = slotMeta lb k) ∧
      (i.val < S.val → ∃ m, slotMeta lb' i.val = some m ∧ frameMetaRefView m = src) := by
  unfold loopback.Loopback.impl.set_meta_ref
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  by_cases hi : i.val < S.val
  · have hm_lt : i.val < lb.metas.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < lb.meta_present.val.length := by rw [array_len]; exact hi
    have hm : (Array.to_slice lb.metas).val[i.val]? = some (lb.metas.val[i.val]'hm_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hm_lt]
    have hpr : (Array.to_slice lb.meta_present).val[i.val]? =
        some (lb.meta_present.val[i.val]'hp_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hp_lt]
    let dst := lb.metas.val[i.val]'hm_lt
    let m : frame.FrameMeta N M :=
      ⟨canonFromView dst.attributes src.attributes ht hp, src.payload_len, src.format⟩
    have hview : frameMetaRefView m = src := by
      rcases src with ⟨sa, sl, sf⟩
      simp only [frameMetaRefView, m, ownedView_canonFromView]
    refine ⟨withMeta lb i m, ?_, rfl, rfl, rfl, rfl, rfl, rfl,
      fun k hk => slotMeta_withMeta_ne hk,
      fun _ => ⟨m, slotMeta_withMeta_self hi, hview⟩⟩
    simp only [hm, hpr,
      frame_write_slot_ref_spec src (lb.metas.val[i.val]'hm_lt) (lb.meta_present.val[i.val]'hp_lt) ht hp,
      bind_ok, uncurry_apply_pair, from_slice_set, withMeta, m, dst]
  · have hm_none : lb.metas.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have hp_none : lb.meta_present.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have hm : (Array.to_slice lb.metas).val[i.val]? = none := by
      simpa [Array.to_slice] using hm_none
    have hpr : (Array.to_slice lb.meta_present).val[i.val]? = none := by
      simpa [Array.to_slice] using hp_none
    refine ⟨lb, ?_, rfl, rfl, rfl, rfl, rfl, rfl, fun _ _ => rfl, fun h => absurd h hi⟩
    simp only [hm, hpr, from_slice_same]

/-- What an encoded-metadata slot holds after `set_encoded_meta`. -/
def EncodedMetaStored (em : loopback.EncodedMetaSlot) (encoded_meta : Option (Slice U8)) : Prop :=
  match encoded_meta with
  | none => em = emptyEncodedMeta
  | some raw =>
    if raw.val.length ≤ 256 then
      em.present = true ∧ em.len.val = raw.val.length ∧ em.bytes.val.take em.len.val = raw.val
    else
      em = emptyEncodedMeta

theorem set_encoded_meta_spec (lb : LB S B N M) (i : Usize) (encoded_meta : Option (Slice U8)) :
    ∃ lb', loopback.Loopback.impl.set_encoded_meta lb i encoded_meta = ok lb' ∧
      lb'.lanes = lb.lanes ∧ lb'.slots = lb.slots ∧ lb'.metas = lb.metas ∧
      lb'.meta_present = lb.meta_present ∧ lb'.slot_access = lb.slot_access ∧
      lb'.routes = lb.routes ∧ lb'.next_commit_ack_loss = lb.next_commit_ack_loss ∧
      (∀ k, k ≠ i.val → lb'.encoded_metas.val[k]? = lb.encoded_metas.val[k]?) ∧
      (i.val < S.val → ∃ em, lb'.encoded_metas.val[i.val]? = some em ∧
        EncodedMetaStored em encoded_meta) := by
  unfold loopback.Loopback.impl.set_encoded_meta
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  by_cases hi : i.val < S.val
  · have he_lt : i.val < lb.encoded_metas.val.length := by rw [array_len]; exact hi
    have he : (Array.to_slice lb.encoded_metas).val[i.val]? =
        some (lb.encoded_metas.val[i.val]'he_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem he_lt]
    simp only [he, encoded_meta_clear_spec, bind_ok]
    cases encoded_meta with
    | none =>
      refine ⟨{ lb with encoded_metas := lb.encoded_metas.set i emptyEncodedMeta },
        by simp [from_slice_set], rfl, rfl, rfl, rfl, rfl, rfl, rfl,
        fun k hk => by simp [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)],
        fun _ => ⟨emptyEncodedMeta, by simp [Array.set_val_eq, List.getElem?_set_self he_lt], rfl⟩⟩
    | some raw =>
      have hrl : (Slice.len raw).val = raw.val.length := Slice.len_val raw
      have h256 : (Array.to_slice emptyEncodedMeta.bytes).val.length = 256 := by
        simp only [Array.to_slice, Slice.from_val, array_len]; rfl
      by_cases hfit : raw.val.length ≤ 256
      · have hle32 : (Slice.len raw).val ≤ 4294967295 := by omega
        have hcast := cast_usize_u32 (Slice.len raw) hle32
        have hlen_raw : (UScalar.cast .U32 (Slice.len raw)).val = raw.val.length := by
          rw [hcast, hrl]
        obtain ⟨⟨b, s2⟩, hcp, hcpp⟩ :=
          copy_into_spec (Array.to_slice emptyEncodedMeta.bytes) 0#usize raw
        have hcond : (0#usize).val + raw.val.length ≤ (Array.to_slice emptyEncodedMeta.bytes).val.length := by
          rw [h256]; simp; exact hfit
        rw [ite_eq_left hcond] at hcpp
        obtain ⟨rfl, hs2⟩ := hcpp
        have hs2_len : s2.val.length = (256#usize).val := by
          rw [hs2, overwrite_length _ _ _ hcond, h256]; rfl
        let arr : Std.Array U8 256#usize := Array.from_slice emptyEncodedMeta.bytes s2
        let em : loopback.EncodedMetaSlot := ⟨arr, UScalar.cast .U32 (Slice.len raw), true⟩
        have htake : em.bytes.val.take em.len.val = raw.val := by
          have harr := Array.from_slice_val emptyEncodedMeta.bytes s2 hs2_len
          change arr.val.take (UScalar.cast .U32 (Slice.len raw)).val = raw.val
          rw [harr, hs2, hlen_raw, overwrite]
          simp
        refine ⟨{ lb with encoded_metas := lb.encoded_metas.set i em }, ?_,
          rfl, rfl, rfl, rfl, rfl, rfl, rfl,
          fun k hk => by simp [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)],
          fun _ => ⟨em, by simp [Array.set_val_eq, List.getElem?_set_self he_lt],
            by simp only [EncodedMetaStored, hfit, ↓reduceIte]; exact ⟨rfl, hlen_raw, htake⟩⟩⟩
        simp only [usize_to_u32_of_le (Slice.len raw) hle32, bind_ok]
        rw [hcp]
        simp only [bind_ok, uncurry_apply_pair, ↓reduceIte, from_slice_set, em, arr]
      · by_cases hbig : 4294967295 < (Slice.len raw).val
        · refine ⟨{ lb with encoded_metas := lb.encoded_metas.set i emptyEncodedMeta },
            by simp [usize_to_u32_of_gt (Slice.len raw) hbig, from_slice_set],
            rfl, rfl, rfl, rfl, rfl, rfl, rfl,
            fun k hk => by simp [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)],
            fun _ => ⟨emptyEncodedMeta, by simp [Array.set_val_eq, List.getElem?_set_self he_lt],
              by simp [EncodedMetaStored, hfit]⟩⟩
        · have hle32 : (Slice.len raw).val ≤ 4294967295 := by omega
          obtain ⟨⟨b, s2⟩, hcp, hcpp⟩ :=
            copy_into_spec (Array.to_slice emptyEncodedMeta.bytes) 0#usize raw
          have hcond : ¬ (0#usize).val + raw.val.length ≤ (Array.to_slice emptyEncodedMeta.bytes).val.length := by
            rw [h256]; simp; omega
          rw [ite_eq_right hcond] at hcpp
          simp only [Prod.mk.injEq] at hcpp
          obtain ⟨rfl, rfl⟩ := hcpp
          have hfrom : Array.from_slice emptyEncodedMeta.bytes (Array.to_slice emptyEncodedMeta.bytes) =
              emptyEncodedMeta.bytes := by
            apply Std.Array.ext
            rw [Array.from_slice_val _ _ (by rw [h256]; rfl)]
            simp only [Array.to_slice, Slice.from_val]
          refine ⟨{ lb with encoded_metas := lb.encoded_metas.set i emptyEncodedMeta }, ?_,
            rfl, rfl, rfl, rfl, rfl, rfl, rfl,
            fun k hk => by simp [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)],
            fun _ => ⟨emptyEncodedMeta, by simp [Array.set_val_eq, List.getElem?_set_self he_lt],
              by simp [EncodedMetaStored, hfit]⟩⟩
          simp only [usize_to_u32_of_le (Slice.len raw) hle32, bind_ok]
          rw [hcp]
          simp only [bind_ok, uncurry_apply_pair, Bool.false_eq_true, ↓reduceIte, hfrom, from_slice_set]
  · have he_none : lb.encoded_metas.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have he : (Array.to_slice lb.encoded_metas).val[i.val]? = none := by
      simpa [Array.to_slice] using he_none
    refine ⟨lb, by simp only [he, from_slice_same], rfl, rfl, rfl, rfl, rfl, rfl, rfl,
      fun _ _ => rfl, fun h => absurd h hi⟩

theorem set_slot_access_spec (lb : LB S B N M) (i : Usize) (access : frame.LoanAccessClass) :
    loopback.Loopback.impl.set_slot_access lb i access =
      ok { lb with slot_access := lb.slot_access.set i access } := by
  unfold loopback.Loopback.impl.set_slot_access
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  by_cases hi : i.val < S.val
  · have ha_lt : i.val < lb.slot_access.val.length := by rw [array_len]; exact hi
    have ha : (Array.to_slice lb.slot_access).val[i.val]? =
        some (lb.slot_access.val[i.val]'ha_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem ha_lt]
    simp only [ha, from_slice_set]
  · have ha_none : lb.slot_access.val[i.val]? = none :=
      List.getElem?_eq_none (by rw [array_len]; omega)
    have ha : (Array.to_slice lb.slot_access).val[i.val]? = none := by
      simpa [Array.to_slice] using ha_none
    simp only [ha, from_slice_same, array_set_out _ _ _ ha_none]

theorem arm_commit_ack_loss_spec (lb : LB S B N M) (code : status.UStatusCode) :
    loopback.Loopback.impl.arm_commit_ack_loss lb code =
      ok { lb with next_commit_ack_loss := (refusalStatus code).raw } ∧
      (refusalStatus code).raw ≠ 0#i32 := by
  refine ⟨?_, refusal_nonzero code⟩
  by_cases h : code.raw = 0#i32 <;>
    simp [loopback.Loopback.impl.arm_commit_ack_loss, status.UStatusCode.impl.is_ok,
      status.UStatusCode.impl.INTERNAL, status.UStatusCode.impl.raw_code,
      from_code_eq, refusalStatus, h]

/-! ## Free-slot wipe verification and loan tail wipe verification -/

/-- A `FrameMeta` whose observable header fields are all cleared to empty/zero. -/
def MetaCleared (m : frame.FrameMeta N M) : Prop :=
  m.payload_len = none ∧ m.format = 0#u16 ∧
  m.attributes.kind = none ∧ m.attributes.id = none ∧
  m.attributes.source = none ∧ m.attributes.sink = none ∧
  m.attributes.priority = 0#i32 ∧ m.attributes.ttl = 0#u32 ∧
  m.attributes.permission_level = none ∧ tokenSlotBytes m.attributes.token = none ∧
  m.attributes.request_id = none ∧ m.attributes.commstatus = none ∧
  m.attributes.traceparent = none ∧ m.attributes.encoding = none

theorem clearedFrame_metaCleared (m : frame.FrameMeta N M) : MetaCleared (clearedFrame m) := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, ?_, rfl, rfl, rfl, rfl⟩
  cases hp : m.attributes.token.present <;>
    simp [clearedFrame, clearedAttrs, tokenSlotBytes, emptyTokenSlot, hp]

theorem emptyFrame_metaCleared (N M : Usize) : MetaCleared (emptyFrame N M) := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, ?_, rfl, rfl, rfl, rfl⟩
  simp [emptyFrame, tokenSlotBytes, emptyTokenSlot]

/-- An `EncodedMetaSlot` that is absent, zero-length, and all-zero bytes. -/
def EncodedMetaCleared (em : loopback.EncodedMetaSlot) : Prop :=
  em.present = false ∧ em.len = 0#u32 ∧ AllZeroFrom em.bytes.val 0

theorem emptyEncodedMeta_cleared : EncodedMetaCleared emptyEncodedMeta := by
  refine ⟨rfl, rfl, ?_⟩
  intro j x _ hx
  simp only [emptyEncodedMeta, Array.repeat_val] at hx
  exact List.eq_of_mem_replicate (List.mem_of_getElem? hx)

/-- Slot `k` is either not `Free`, or its payload is all-zero, its metadata and encoded metadata
are absent & cleared, and its access class is reset to `Held`. -/
def FreeSlotWiped (lb : LB S B N M) (k : Nat) : Prop :=
  ∀ c, lb.lanes.cells.val[k]? = some c → c.state = .Free →
    (∃ slot, lb.slots.val[k]? = some slot ∧ AllZeroFrom slot.bytes.val 0) ∧
    lb.meta_present.val[k]? = some false ∧
    (∃ em, lb.encoded_metas.val[k]? = some em ∧ EncodedMetaCleared em) ∧
    lb.slot_access.val[k]? = some .Held ∧
    (∃ entry, lb.metas.val[k]? = some entry ∧ MetaCleared entry)

private theorem is_none_eq_true_iff {α : Type} (o : Option α) :
    core.option.Option.is_none o = true ↔ o = none := by
  cases o <;> simp [core.option.Option.is_none]

theorem free_slot_is_wiped_spec (lb : LB S B N M) (idx : Usize) :
    ∃ b, loopback.Loopback.impl.free_slot_is_wiped lb idx = ok b ∧
      (b = true ↔ FreeSlotWiped lb idx.val) := by
  unfold loopback.Loopback.impl.free_slot_is_wiped FreeSlotWiped
  rw [state_spec, bind_ok]
  cases hc : lb.lanes.cells.val[idx.val]? with
  | none => exact ⟨true, rfl, by simp⟩
  | some c =>
    cases hs : c.state with
    | Reserved | Ready | Loaned =>
      exact ⟨true, by simp [hs], by simp [hs]⟩
    | Free =>
      have hi : idx.val < S.val := by have := getElem?_lt hc; rwa [array_len] at this
      have hsl : idx.val < lb.slots.val.length := by rw [array_len]; exact hi
      have hpl : idx.val < lb.meta_present.val.length := by rw [array_len]; exact hi
      have hel : idx.val < lb.encoded_metas.val.length := by rw [array_len]; exact hi
      have hal : idx.val < lb.slot_access.val.length := by rw [array_len]; exact hi
      have hml : idx.val < lb.metas.val.length := by rw [array_len]; exact hi
      have hsg : lb.slots.val[idx.val]? = some (lb.slots.val[idx.val]'hsl) :=
        List.getElem?_eq_getElem hsl
      have hpg : lb.meta_present.val[idx.val]? = some (lb.meta_present.val[idx.val]'hpl) :=
        List.getElem?_eq_getElem hpl
      have heg : lb.encoded_metas.val[idx.val]? = some (lb.encoded_metas.val[idx.val]'hel) :=
        List.getElem?_eq_getElem hel
      have hag : lb.slot_access.val[idx.val]? = some (lb.slot_access.val[idx.val]'hal) :=
        List.getElem?_eq_getElem hal
      have hmg : lb.metas.val[idx.val]? = some (lb.metas.val[idx.val]'hml) :=
        List.getElem?_eq_getElem hml
      set slot := lb.slots.val[idx.val]'hsl
      set pres := lb.meta_present.val[idx.val]'hpl
      set em := lb.encoded_metas.val[idx.val]'hel
      set acc := lb.slot_access.val[idx.val]'hal
      set entry := lb.metas.val[idx.val]'hml
      obtain ⟨bz, hbz, hbz_iff⟩ := slice_all_zero_spec (Array.to_slice slot.bytes) 0#usize
      have hbz_iff' : bz = true ↔ AllZeroFrom slot.bytes.val 0 := by
        simpa [Array.to_slice] using hbz_iff
      obtain ⟨bez, hbez, hbez_iff⟩ := slice_all_zero_spec (Array.to_slice em.bytes) 0#usize
      have hbez_iff' : bez = true ↔ AllZeroFrom em.bytes.val 0 := by
        simpa [Array.to_slice] using hbez_iff
      have htp_none : (entry.attributes.traceparent.map traceBytes = none) ↔
          entry.attributes.traceparent = none := by
        cases entry.attributes.traceparent <;> simp
      simp only [Option.map_some, hs, lift, array_get_eq, hsg, hpg, heg, hag, hmg, hbz, hbez,
        bind_ok]
      cases hacc : acc with
      | SourceAccess =>
        exact ⟨false, rfl, by simp [hs]⟩
      | Held =>
        simp only [frame_attributes_spec, frame_payload_len_spec, frame_wire_format_spec,
          attributes.owned.UAttributes.impl.kind, attributes.owned.UAttributes.impl.id,
          source_eq, sink_eq, attributes.owned.UAttributes.impl.priority,
          attributes.owned.UAttributes.impl.ttl, attributes.owned.UAttributes.impl.permission_level,
          token_eq, attributes.owned.UAttributes.impl.request_id,
          attributes.owned.UAttributes.impl.commstatus, traceparent_eq,
          attributes.owned.UAttributes.impl.encoding, bind_ok]
        have hite_ok : ∀ (p : Prop) [Decidable p] (t f : Bool),
            (if p then ok t else ok f) = ok (if p then t else f) := by
          intro p _ t f; split_ifs <;> rfl
        simp only [hite_ok]
        refine ⟨_, rfl, ?_⟩
        simp only [MetaCleared, EncodedMetaCleared, hs, hbz_iff'.symm, hbez_iff'.symm,
          Option.some.injEq, forall_eq', exists_eq_left', htp_none.symm]
        cases bz
        · simp
        cases pres
        swap
        · simp
        cases em.present
        swap
        · simp
        by_cases hemlen : em.len = 0#u32
        swap
        · simp [hemlen]
        cases bez
        · simp [hemlen]
        cases entry.payload_len
        swap
        · simp [core.option.Option.is_none, hemlen]
        by_cases hfmt : entry.format = 0#u16
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt]
        cases entry.attributes.kind
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt]
        cases entry.attributes.id
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt]
        cases entry.attributes.source
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt]
        cases entry.attributes.sink
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt]
        by_cases hpr : entry.attributes.priority = 0#i32
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr]
        by_cases httl : entry.attributes.ttl = 0#u32
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]
        cases entry.attributes.permission_level
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]
        cases htok : tokenSlotBytes entry.attributes.token
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]
        cases entry.attributes.request_id
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]
        cases entry.attributes.commstatus
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]
        cases htr : entry.attributes.traceparent.map traceBytes
        swap
        · simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]
        cases entry.attributes.encoding <;>
          simp [core.option.Option.is_none, hemlen, hfmt, hpr, httl]

theorem verify_free_slots_wiped_loop_unfold (lb : LB S B N M) (clean : Bool) (idx : Usize) :
    loopback.Loopback.impl.verify_free_slots_wiped_loop lb clean idx =
      (do let r ← loopback.Loopback.impl.verify_free_slots_wiped_loop.body lb clean idx
          match r with
          | ControlFlow.cont (c, j) => loopback.Loopback.impl.verify_free_slots_wiped_loop lb c j
          | ControlFlow.done b => ok b) := by
  rw [loopback.Loopback.impl.verify_free_slots_wiped_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨c, j⟩ | b <;> rfl

theorem verify_free_slots_wiped_loop_spec (lb : LB S B N M) :
    ∀ (m : Nat) (clean : Bool) (idx : Usize), S.val - idx.val = m → idx.val ≤ S.val →
      ∃ b, loopback.Loopback.impl.verify_free_slots_wiped_loop lb clean idx = ok b ∧
        (b = true ↔ clean = true ∧ ∀ k, idx.val ≤ k → k < S.val → FreeSlotWiped lb k) := by
  intro m
  induction m with
  | zero =>
    intro clean idx hm hle
    rw [verify_free_slots_wiped_loop_unfold]
    unfold loopback.Loopback.impl.verify_free_slots_wiped_loop.body
    have hge : ¬ idx < S := by scalar_tac
    exact ⟨clean, by simp [hge], by simp; intro _ k hk1 hk2; omega⟩
  | succ m ih =>
    intro clean idx hm hle
    rw [verify_free_slots_wiped_loop_unfold]
    unfold loopback.Loopback.impl.verify_free_slots_wiped_loop.body
    have hlt : idx < S := by scalar_tac
    obtain ⟨bi, hbi, hbi_iff⟩ := free_slot_is_wiped_spec lb idx
    have hw : (core.num.Usize.wrapping_add idx 1#usize).val = idx.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    let clean1 := if bi = true then clean else false
    obtain ⟨b, hb, hbp⟩ := ih clean1 (core.num.Usize.wrapping_add idx 1#usize)
      (by rw [hw]; omega) (by rw [hw]; omega)
    refine ⟨b, ?_, ?_⟩
    · simp only [hlt, ↓reduceIte, hbi, lift, bind_ok]
      cases bi <;> simpa [clean1] using hb
    · rw [hbp, hw]
      constructor
      · intro ⟨hc1, hrest⟩
        have hbi_t : bi = true := by cases bi; simp [clean1] at hc1; rfl
        have hc_t : clean = true := by simpa [clean1, hbi_t] using hc1
        refine ⟨hc_t, fun k hk1 hk2 => ?_⟩
        by_cases hki : k = idx.val
        · subst hki; exact hbi_iff.mp hbi_t
        · exact hrest k (by omega) hk2
      · intro ⟨hc_t, hall⟩
        have hbi_t : bi = true := hbi_iff.mpr (hall idx.val (le_refl _) (by omega))
        exact ⟨by simp [clean1, hbi_t, hc_t], fun k hk1 hk2 => hall k (by omega) hk2⟩

theorem verify_free_slots_wiped_spec (lb : LB S B N M) :
    ∃ b, loopback.Loopback.impl.verify_free_slots_wiped lb = ok b ∧
      (b = true ↔ ∀ k, k < S.val → FreeSlotWiped lb k) := by
  obtain ⟨b, hb, hbp⟩ := verify_free_slots_wiped_loop_spec lb S.val true 0#usize (by simp) (by simp)
  exact ⟨b, hb, by simpa using hbp⟩

theorem verify_loan_tail_wiped_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ b, loopback.Loopback.impl.verify_loan_tail_wiped lb loan = ok b ∧
      (b = true ↔ ∃ c slot,
        liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c ∧
        c.len.val ≤ B.val ∧ lb.slots.val[loan.slot.val]? = some slot ∧
        AllZeroFrom slot.bytes.val c.len.val) := by
  unfold loopback.Loopback.impl.verify_loan_tail_wiped
  rw [ready_len_spec, bind_ok]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨false, rfl, by simp⟩
  | some c =>
    simp only [lift, bind_ok]
    by_cases hgt : UScalar.cast .Usize c.len > B
    · have hgt' : ¬ c.len.val ≤ B.val := by have := cast_u32_usize c.len; scalar_tac
      exact ⟨false, by simp [hgt], by simp [hgt']⟩
    · have hle : c.len.val ≤ B.val := by have := cast_u32_usize c.len; scalar_tac
      obtain ⟨-, hcell, -, -⟩ := liveCell_some hl
      have hsl : loan.slot.val < lb.slots.val.length := by
        have := getElem?_lt hcell; rw [array_len] at this ⊢; exact this
      have hsg : lb.slots.val[loan.slot.val]? = some (lb.slots.val[loan.slot.val]'hsl) :=
        List.getElem?_eq_getElem hsl
      set slot := lb.slots.val[loan.slot.val]'hsl
      obtain ⟨bz, hbz, hbz_iff⟩ :=
        slice_all_zero_spec (Array.to_slice slot.bytes) (UScalar.cast .Usize c.len)
      refine ⟨bz,
        by simp only [hgt, ↓reduceIte, rx_slot_spec, array_get_eq, cast_u32_usize, hsg, hbz,
          bind_ok], ?_⟩
      simpa [Array.to_slice, cast_u32_usize, hle, hsg] using hbz_iff

/-! ## Construction, pristine binding, and `clear_all` -/

/-- A route index that was never used (all-zero `.bss` representation). -/
def freshEntry : loopback.RouteEntry :=
  ⟨0#u32, false, .DirectTrustedSealed, .SendOnly, 0#u32, none, .Bounded, 0#u16, none, none⟩

theorem route_entry_empty_eq : loopback.RouteEntry.impl.EMPTY = freshEntry := by
  simp [loopback.RouteEntry.impl.EMPTY, freshEntry]

/-- A closed route entry at generation `g`. -/
def closedEntry (g : U32) : loopback.RouteEntry :=
  { freshEntry with generation := g }

theorem route_entry_closed_spec (g : U32) :
    loopback.RouteEntry.impl.closed g = ok (closedEntry g) := by
  simp [loopback.RouteEntry.impl.closed, route_entry_empty_eq, closedEntry]

/-- An open route entry at generation `g` carrying `st`, `fmt`, `src`, and `dst`. -/
def openEntry (g : U32) (st : frame.RouteSetup) (fmt : frame.WireFormatId)
    (src dst : Option uri.UUri) : loopback.RouteEntry :=
  ⟨g, true, st.path, st.direction, st.max_payload_len, st.max_metadata_len, st.sizing, fmt, src, dst⟩

theorem loopback_new_spec (S B N M : Usize) (o : frame.TransportOrigin) :
    ∃ lb : LB S B N M, loopback.Loopback.impl.new S B N M o = ok lb ∧
      lease.LeaseTable.impl.new S o = ok lb.lanes ∧
      lb.slots.val = List.replicate S.val (zeroSlot B) ∧
      lb.metas.val = List.replicate S.val (emptyFrame N M) ∧
      lb.meta_present.val = List.replicate S.val false ∧
      lb.encoded_metas.val = List.replicate S.val emptyEncodedMeta ∧
      lb.slot_access.val = List.replicate S.val .Held ∧
      lb.routes.val = List.replicate S.val freshEntry ∧
      lb.next_commit_ack_loss = 0#i32 := by
  unfold loopback.Loopback.impl.new
  obtain ⟨t, ht, -⟩ := new_spec S o
  let : Inhabited (loopback.Slot B) := ⟨zeroSlot B⟩
  obtain ⟨s, hs, hsp⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure.Insts.CoreOpsFunctionFnMutTupleUsizeSlot S B N M) ()
    (fun _ v => v = zeroSlot B) (by
      intro i hi
      simp [loopback.Loopback.new.closure.Insts.CoreOpsFunctionFnMutTupleUsizeSlot.call_mut,
        slot_empty_eq]))
  let : Inhabited (frame.FrameMeta N M) := ⟨emptyFrame N M⟩
  obtain ⟨a, ha, hap⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure_1.Insts.CoreOpsFunctionFnMutTupleUsizeFrameMeta S B N M) ()
    (fun _ v => v = emptyFrame N M) (by
      intro i hi
      simp [loopback.Loopback.new.closure_1.Insts.CoreOpsFunctionFnMutTupleUsizeFrameMeta.call_mut,
        frame_empty_eq]))
  let : Inhabited loopback.EncodedMetaSlot := ⟨emptyEncodedMeta⟩
  obtain ⟨em, hem, hemp⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure_2.Insts.CoreOpsFunctionFnMutTupleUsizeEncodedMetaSlot S B N M) ()
    (fun _ v => v = emptyEncodedMeta) (by
      intro i hi
      simp [loopback.Loopback.new.closure_2.Insts.CoreOpsFunctionFnMutTupleUsizeEncodedMetaSlot.call_mut,
        encoded_meta_empty_eq]))
  let : Inhabited loopback.RouteEntry := ⟨freshEntry⟩
  obtain ⟨d, hd, hdp⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure_3.Insts.CoreOpsFunctionFnMutTupleUsizeRouteEntry S B N M) ()
    (fun _ v => v = freshEntry) (by
      intro i hi
      simp [loopback.Loopback.new.closure_3.Insts.CoreOpsFunctionFnMutTupleUsizeRouteEntry.call_mut,
        route_entry_empty_eq]))
  refine ⟨⟨t, s, a, Array.repeat S false, em, Array.repeat S .Held, d, 0#i32⟩,
    by simp only [ht, bind_ok, hs, ha, hem, hd], ht, ?_, ?_, by simp [Array.repeat], ?_,
    by simp [Array.repeat], ?_, rfl⟩
  · apply List.ext_getElem (by simp)
    intro k h1 _
    have hk : k < S.val := by simpa [array_len] using h1
    have := hsp k hk
    simp only [List.getElem_replicate]
    rw [← this]; simp [List.getElem?_eq_getElem h1]
  · apply List.ext_getElem (by simp)
    intro k h1 _
    have hk : k < S.val := by simpa [array_len] using h1
    have := hap k hk
    simp only [List.getElem_replicate]
    rw [← this]; simp [List.getElem?_eq_getElem h1]
  · apply List.ext_getElem (by simp)
    intro k h1 _
    have hk : k < S.val := by simpa [array_len] using h1
    have := hemp k hk
    simp only [List.getElem_replicate]
    rw [← this]; simp [List.getElem?_eq_getElem h1]
  · apply List.ext_getElem (by simp)
    intro k h1 _
    have hk : k < S.val := by simpa [array_len] using h1
    have := hdp k hk
    simp only [List.getElem_replicate]
    rw [← this]; simp [List.getElem?_eq_getElem h1]

theorem loopback_origin_spec (lb : LB S B N M) :
    loopback.Loopback.impl.origin lb = ok lb.lanes.origin := rfl

theorem loopback_free_slots_spec (lb : LB S B N M) :
    ∃ r, loopback.Loopback.impl.free_slots lb = ok r ∧ r.val = freeCount lb.lanes.cells.val :=
  free_slots_spec lb.lanes

/-- Every route entry at index `k ≥ i` is untouched (`active = false`, generation zero). -/
def RoutesPristineFrom {S : Usize} (a : Std.Array loopback.RouteEntry S) (i : Nat) : Prop :=
  ∀ (k : Nat) (e : loopback.RouteEntry), i ≤ k → a.val[k]? = some e →
    e.active = false ∧ e.generation = 0#u32

/-- A virgin `.bss` loopback: pristine lease table, no armed ack-loss fault, and every route untouched. -/
def LoopbackPristine (lb : LB S B N M) : Prop :=
  TablePristine lb.lanes ∧ lb.next_commit_ack_loss = 0#i32 ∧ RoutesPristineFrom lb.routes 0

theorem loopback_is_pristine_loop_unfold {S : Usize} (a : Std.Array loopback.RouteEntry S) (i : Usize) :
    loopback.Loopback.impl.is_pristine_loop a i =
      (do let r ← loopback.Loopback.impl.is_pristine_loop.body a i
          match r with
          | ControlFlow.cont j => loopback.Loopback.impl.is_pristine_loop a j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.is_pristine_loop, loop.eq_1]
  congr 1; funext r; rcases r with j | x <;> rfl

theorem loopback_is_pristine_loop_spec {S : Usize} (a : Std.Array loopback.RouteEntry S) :
    ∀ (n : Nat) (i : Usize), S.val - i.val = n → i.val ≤ S.val →
      ∃ b, loopback.Loopback.impl.is_pristine_loop a i = ok b ∧
        (b = true ↔ RoutesPristineFrom a i.val) := by
  intro n
  induction n with
  | zero =>
    intro i hn hle
    rw [loopback_is_pristine_loop_unfold]
    unfold loopback.Loopback.impl.is_pristine_loop.body
    have h : ¬ i < S := by scalar_tac
    refine ⟨true, by simp [h], by
      constructor
      · intro _ k e hk hget
        have : a.val.length ≤ k := by rw [array_len]; omega
        rw [List.getElem?_eq_none this] at hget; cases hget
      · intro _; rfl⟩
  | succ n ih =>
    intro i hn hle
    rw [loopback_is_pristine_loop_unfold]
    unfold loopback.Loopback.impl.is_pristine_loop.body
    have h : i < S := by scalar_tac
    have hb : i.val < a.val.length := by rw [array_len]; scalar_tac
    have hg : a.val[i.val]? = some (a.val[i.val]'hb) := List.getElem?_eq_getElem hb
    generalize a.val[i.val]'hb = entry at hg
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    simp only [h, ↓reduceIte, lift, bind_ok, array_get_eq, hg]
    cases ha : entry.active with
    | true =>
      simp only [↓reduceIte, bind_ok]
      refine ⟨false, rfl, by
        constructor
        · intro hf; cases hf
        · intro hall; exact absurd (hall i.val entry (le_refl _) hg).1 (by simp [ha])⟩
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      by_cases hgen : entry.generation = 0#u32
      · simp only [hgen, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, bind_ok]
        obtain ⟨b, hb_eq, hbp⟩ := ih (core.num.Usize.wrapping_add i 1#usize) (by omega) (by omega)
        refine ⟨b, hb_eq, ?_⟩
        rw [hbp, hw]
        constructor
        · intro hrest k e hk hke
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hke; cases hke; exact ⟨ha, hgen⟩
          · exact hrest k e (by omega) hke
        · intro hall k e hk hke
          exact hall k e (by omega) hke
      · simp only [bne_iff_ne, ne_eq, hgen, not_false_eq_true, ↓reduceIte, bind_ok]
        refine ⟨false, rfl, by
          constructor
          · intro hf; cases hf
          · intro hall; exact absurd (hall i.val entry (le_refl _) hg).2 hgen⟩

theorem loopback_is_pristine_spec (lb : LB S B N M) :
    ∃ b, loopback.Loopback.impl.is_pristine lb = ok b ∧ (b = true ↔ LoopbackPristine lb) := by
  unfold loopback.Loopback.impl.is_pristine LoopbackPristine
  obtain ⟨b1, hb1, hp1⟩ := lease_is_pristine_spec lb.lanes
  rw [hb1, bind_ok]
  cases b1 with
  | false =>
    exact ⟨false, rfl, by
      constructor
      · intro hf; cases hf
      · rintro ⟨h1, -⟩; exact absurd (hp1.mpr h1) (by decide)⟩
  | true =>
    by_cases hack : lb.next_commit_ack_loss = 0#i32
    · simp only [hack, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
      obtain ⟨b2, hb2, hp2⟩ := loopback_is_pristine_loop_spec lb.routes _ 0#usize rfl (by simp)
      refine ⟨b2, hb2, ?_⟩
      simp only [hp1.mp rfl, true_and]
      simpa using hp2
    · simp only [bne_iff_ne, ne_eq, hack, not_false_eq_true, ↓reduceIte]
      exact ⟨false, rfl, by
        constructor
        · intro hf; cases hf
        · rintro ⟨-, h2, -⟩; exact h2.elim⟩

theorem loopback_bind_origin_spec (lb : LB S B N M) (o : frame.TransportOrigin) :
    ∃ r lb', loopback.Loopback.impl.bind_origin lb o = ok (r, lb') ∧
      (LoopbackPristine lb → r = .Ok () ∧ lb' = { lb with lanes := { lb.lanes with origin := o } }) ∧
      (¬ LoopbackPristine lb → r = .Err (codeOf .FailedPrecondition) ∧ lb' = lb) := by
  unfold loopback.Loopback.impl.bind_origin
  obtain ⟨b, hb, hp⟩ := loopback_is_pristine_spec lb
  rw [hb, bind_ok]
  by_cases hpr : LoopbackPristine lb
  · rw [hp.mpr hpr]
    obtain ⟨r, lt, hlt, hok, -⟩ := lease_bind_origin_pristine_spec lb.lanes o
    obtain ⟨rfl, rfl⟩ := hok hpr.1
    exact ⟨.Ok (), { lb with lanes := { lb.lanes with origin := o } }, by simp [hlt],
      fun _ => ⟨rfl, rfl⟩, fun hn => absurd hpr hn⟩
  · have hbf : b = false := by cases b <;> [rfl; exact absurd (hp.mp rfl) hpr]
    rw [hbf]
    exact ⟨.Err (codeOf .FailedPrecondition), lb,
      by simp [status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq],
      fun hp' => absurd hp' hpr, fun _ => ⟨rfl, rfl⟩⟩

theorem loopback_empty_1_spec (B N M : Usize) :
    ∃ lb : LB 1#usize B N M, loopback.Loopback1MTUTOKEN_CAPTRACE_CAP.impl.EMPTY B N M = ok lb ∧
      LoopbackPristine lb ∧ lb.meta_present.val = [false] := by
  unfold loopback.Loopback1MTUTOKEN_CAPTRACE_CAP.impl.EMPTY
  obtain ⟨t, ht, ho, hs, hc, -⟩ := new_spec 1#usize 0#u32
  simp only [frame_empty_eq, lease_empty_const_spec, ht, bind_ok]
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, rfl, ?_⟩, rfl⟩
  · intro k c _ hget
    rw [hc] at hget
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hget)
    subst this; exact ⟨rfl, rfl⟩
  · intro k e _ hget
    match k with
    | 0 => cases hget; simp [loopback.RouteEntry.impl.EMPTY]
    | n + 1 => cases hget

theorem loopback_empty_2_spec (B N M : Usize) :
    ∃ lb : LB 2#usize B N M, loopback.Loopback2MTUTOKEN_CAPTRACE_CAP.impl.EMPTY B N M = ok lb ∧
      LoopbackPristine lb ∧ lb.meta_present.val = [false, false] := by
  unfold loopback.Loopback2MTUTOKEN_CAPTRACE_CAP.impl.EMPTY
  obtain ⟨t, ht, ho, hs, hc, -⟩ := new_spec 2#usize 0#u32
  simp only [frame_empty_eq, lease_empty_const_spec, ht, bind_ok]
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, rfl, ?_⟩, rfl⟩
  · intro k c _ hget
    rw [hc] at hget
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hget)
    subst this; exact ⟨rfl, rfl⟩
  · intro k e _ hget
    match k with
    | 0 | 1 => cases hget; simp [loopback.RouteEntry.impl.EMPTY]
    | n + 2 => cases hget

theorem loopback_empty_4_spec (B N M : Usize) :
    ∃ lb : LB 4#usize B N M, loopback.Loopback4MTUTOKEN_CAPTRACE_CAP.impl.EMPTY B N M = ok lb ∧
      LoopbackPristine lb ∧ lb.meta_present.val = [false, false, false, false] := by
  unfold loopback.Loopback4MTUTOKEN_CAPTRACE_CAP.impl.EMPTY
  obtain ⟨t, ht, ho, hs, hc, -⟩ := new_spec 4#usize 0#u32
  simp only [frame_empty_eq, lease_empty_const_spec, ht, bind_ok]
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, rfl, ?_⟩, rfl⟩
  · intro k c _ hget
    rw [hc] at hget
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hget)
    subst this; exact ⟨rfl, rfl⟩
  · intro k e _ hget
    match k with
    | 0 | 1 | 2 | 3 => cases hget; simp [loopback.RouteEntry.impl.EMPTY]
    | n + 4 => cases hget

theorem loopback_empty_8_spec (B N M : Usize) :
    ∃ lb : LB 8#usize B N M, loopback.Loopback8MTUTOKEN_CAPTRACE_CAP.impl.EMPTY B N M = ok lb ∧
      LoopbackPristine lb ∧ lb.meta_present.val = List.replicate 8 false := by
  unfold loopback.Loopback8MTUTOKEN_CAPTRACE_CAP.impl.EMPTY
  obtain ⟨t, ht, ho, hs, hc, -⟩ := new_spec 8#usize 0#u32
  simp only [frame_empty_eq, lease_empty_const_spec, ht, bind_ok]
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, rfl, ?_⟩, rfl⟩
  · intro k c _ hget
    rw [hc] at hget
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hget)
    subst this; exact ⟨rfl, rfl⟩
  · intro k e _ hget
    match k with
    | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 => cases hget; simp [loopback.RouteEntry.impl.EMPTY]
    | n + 8 => cases hget

theorem loopback_clear_all_loop_unfold
    (lt : lease.LeaseTable S) (a : Std.Array (loopback.Slot B) S)
    (a1 : Std.Array (frame.FrameMeta N M) S) (a2 : Std.Array Bool S)
    (a3 : Std.Array loopback.EncodedMetaSlot S) (a4 : Std.Array frame.LoanAccessClass S)
    (a5 : Std.Array loopback.RouteEntry S) (ack : I32) (i : Usize) :
    loopback.Loopback.impl.clear_all_loop lt a a1 a2 a3 a4 a5 ack i =
      (do let r ← loopback.Loopback.impl.clear_all_loop.body lt a a1 a2 a3 a4 a5 ack i
          match r with
          | ControlFlow.cont (lt1, b, b1, b2, b3, b4, b5, ack1, j) =>
              loopback.Loopback.impl.clear_all_loop lt1 b b1 b2 b3 b4 b5 ack1 j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.clear_all_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨lt1, b, b1, b2, b3, b4, b5, ack1, j⟩ | x <;> rfl

theorem loopback_clear_all_loop_spec :
    ∀ (n : Nat) (i : Usize)
      (lt : lease.LeaseTable S) (a : Std.Array (loopback.Slot B) S)
      (a1 : Std.Array (frame.FrameMeta N M) S) (a2 : Std.Array Bool S)
      (a3 : Std.Array loopback.EncodedMetaSlot S) (a4 : Std.Array frame.LoanAccessClass S)
      (a5 : Std.Array loopback.RouteEntry S) (ack : I32),
      S.val - i.val = n → i.val ≤ S.val →
      ∃ lt' a' a1' a2' a3' a4' a5' ack',
        loopback.Loopback.impl.clear_all_loop lt a a1 a2 a3 a4 a5 ack i =
          ok (lt', a', a1', a2', a3', a4', a5', ack') ∧
        lt' = lt ∧ ack' = ack ∧
        (∀ (k : Nat), k < i.val →
          a'.val[k]? = a.val[k]? ∧ a1'.val[k]? = a1.val[k]? ∧
          a2'.val[k]? = a2.val[k]? ∧ a3'.val[k]? = a3.val[k]? ∧
          a4'.val[k]? = a4.val[k]? ∧ a5'.val[k]? = a5.val[k]?) ∧
        (∀ (k : Nat), i.val ≤ k → k < S.val →
          a'.val[k]? = some (zeroSlot B) ∧
          (∃ m', a1'.val[k]? = some m' ∧ MetaCleared m') ∧
          a2'.val[k]? = some false ∧
          a3'.val[k]? = some emptyEncodedMeta ∧
          a4'.val[k]? = some .Held ∧
          ∃ e', a5'.val[k]? = some e' ∧ e'.active = false) := by
  intro n
  induction n with
  | zero =>
    intro i lt a a1 a2 a3 a4 a5 ack hn hle
    rw [loopback_clear_all_loop_unfold]; unfold loopback.Loopback.impl.clear_all_loop.body
    have h : ¬ i < S := by scalar_tac
    exact ⟨lt, a, a1, a2, a3, a4, a5, ack, by simp [h], rfl, rfl,
      fun _ _ => ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩, fun k hk1 hk2 => by omega⟩
  | succ n ih =>
    intro i lt a a1 a2 a3 a4 a5 ack hn hle
    rw [loopback_clear_all_loop_unfold]
    have h : i < S := by scalar_tac
    have hi : i.val < S.val := by scalar_tac
    have hr_lt : i.val < a5.val.length := by rw [array_len]; exact hi
    have hs_lt : i.val < a.val.length := by rw [array_len]; exact hi
    have hm_lt : i.val < a1.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < a2.val.length := by rw [array_len]; exact hi
    have he_lt : i.val < a3.val.length := by rw [array_len]; exact hi
    have ha_lt : i.val < a4.val.length := by rw [array_len]; exact hi
    have hr_get : (Array.to_slice a5).val[i.val]? = some (a5.val[i.val]'hr_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hr_lt]
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    let lb0 : LB S B N M := ⟨lt, a, a1, a2, a3, a4, a5, ack⟩
    let entry := a5.val[i.val]'hr_lt
    let nextGen := if entry.active then core.num.U32.saturating_add entry.generation 1#u32
      else entry.generation
    let nextEntry := closedEntry nextGen
    have hnext_inactive : nextEntry.active = false := rfl
    let a1_1 := clearedMetas lb0 i
    have ha1_self : a1_1.val[i.val]? = some (clearedFrame (a1.val[i.val]'hm_lt)) := by
      simp only [a1_1, clearedMetas, lb0, List.getElem?_eq_getElem hm_lt, Array.set_val_eq,
        List.getElem?_set_self hm_lt]
    have ha1_ne : ∀ k, k ≠ i.val → a1_1.val[k]? = a1.val[k]? := by
      intro k hk
      simp only [a1_1, clearedMetas, lb0, List.getElem?_eq_getElem hm_lt, Array.set_val_eq,
        List.getElem?_set_ne (Ne.symm hk)]
    let a5_1 := a5.set i nextEntry
    have hbody : loopback.Loopback.impl.clear_all_loop.body lt a a1 a2 a3 a4 a5 ack i =
        ok (ControlFlow.cont (lt, a.set i (zeroSlot B), a1_1, a2.set i false,
          a3.set i emptyEncodedMeta, a4.set i .Held, a5_1, ack,
          core.num.Usize.wrapping_add i 1#usize)) := by
      unfold loopback.Loopback.impl.clear_all_loop.body
      simp only [h, ↓reduceIte, wipe_spec, wiped, bind_ok, lift, Array.to_slice_mut,
        core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq,
        uncurry_apply_pair, hr_get]
      cases ha : entry.active with
      | false =>
        simp only [entry] at ha
        simp only [ha, Bool.false_eq_true, ↓reduceIte, route_entry_closed_spec, bind_ok,
          from_slice_set, a1_1, a5_1, nextEntry, nextGen, entry, lb0]
      | true =>
        simp only [entry] at ha
        simp only [ha, ↓reduceIte, route_entry_closed_spec, bind_ok,
          from_slice_set, a1_1, a5_1, nextEntry, nextGen, entry, lb0]
    obtain ⟨lt', a', a1', a2', a3', a4', a5', ack', hrec, hlt', hack', hprev, hge⟩ :=
      ih (core.num.Usize.wrapping_add i 1#usize) lt (a.set i (zeroSlot B))
        a1_1 (a2.set i false) (a3.set i emptyEncodedMeta) (a4.set i .Held) a5_1 ack
        (by rw [hw]; omega) (by rw [hw]; omega)
    refine ⟨lt', a', a1', a2', a3', a4', a5', ack', by rw [hbody, bind_ok]; exact hrec,
      hlt', hack', ?_, ?_⟩
    · intro k hk
      obtain ⟨p1, p2, p3, p4, p5, p6⟩ := hprev k (by rw [hw]; omega)
      have hne : k ≠ i.val := by omega
      simp only [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hne), a5_1, ha1_ne k hne] at p1 p2 p3 p4 p5 p6
      exact ⟨p1, p2, p3, p4, p5, p6⟩
    · intro k hk1 hk2
      by_cases hki : k = i.val
      · subst hki
        obtain ⟨p1, p2, p3, p4, p5, p6⟩ := hprev i.val (by rw [hw]; omega)
        simp only [Array.set_val_eq, List.getElem?_set_self hs_lt, ha1_self,
          List.getElem?_set_self hp_lt, List.getElem?_set_self he_lt,
          List.getElem?_set_self ha_lt, List.getElem?_set_self hr_lt, a5_1] at p1 p2 p3 p4 p5 p6
        exact ⟨p1, ⟨clearedFrame (a1.val[i.val]'hm_lt), p2, clearedFrame_metaCleared _⟩,
          p3, p4, p5, nextEntry, p6, hnext_inactive⟩
      · exact hge k (by rw [hw]; omega) hk2

/-- `Loopback::clear_all` recycles all leases, zeroes every slot, clears every metadata and encoded
metadata buffer, resets slot access to `Held`, clears any armed ack-loss fault, closes every route,
and makes `verify_free_slots_wiped` hold. -/
theorem loopback_clear_all_spec (lb : LB S B N M) :
    ∃ lb', loopback.Loopback.impl.clear_all lb = ok lb' ∧
      lb'.lanes.origin = lb.lanes.origin ∧ lb'.lanes.next_sequence = lb.lanes.next_sequence ∧
      lb'.next_commit_ack_loss = 0#i32 ∧
      (∀ (k : Nat) c, lb.lanes.cells.val[k]? = some c →
        ∃ c', lb'.lanes.cells.val[k]? = some c' ∧ Recycled c c') ∧
      (∀ (k : Nat), k < S.val → lb'.slots.val[k]? = some (zeroSlot B)) ∧
      (∀ (k : Nat), slotMeta lb' k = none) ∧
      (∀ (k : Nat), k < S.val → lb'.encoded_metas.val[k]? = some emptyEncodedMeta) ∧
      (∀ (k : Nat), k < S.val → lb'.slot_access.val[k]? = some .Held) ∧
      (∀ (k : Nat) e, lb'.routes.val[k]? = some e → e.active = false) ∧
      loopback.Loopback.impl.verify_free_slots_wiped lb' = ok true := by
  unfold loopback.Loopback.impl.clear_all
  obtain ⟨lt, hlt, horig, hseq, hcells⟩ := lease_clear_all_spec lb.lanes
  obtain ⟨lt', a', a1', a2', a3', a4', a5', ack', hloop, rfl, rfl, -, hge⟩ :=
    loopback_clear_all_loop_spec S.val 0#usize lt lb.slots lb.metas lb.meta_present
      lb.encoded_metas lb.slot_access lb.routes 0#i32 (by simp) (by simp)
  let lb' : LB S B N M := ⟨lt', a', a1', a2', a3', a4', a5', 0#i32⟩
  have hwiped : ∀ k, k < S.val → FreeSlotWiped lb' k := by
    intro k hk _ _ _
    obtain ⟨hs, ⟨m', hm', hmc⟩, hp, hem, hacc, -⟩ := hge k (Nat.zero_le _) hk
    refine ⟨⟨zeroSlot B, hs, ?_⟩, hp, ⟨emptyEncodedMeta, hem, emptyEncodedMeta_cleared⟩,
      hacc, ⟨m', hm', hmc⟩⟩
    intro j x _ hx
    simp only [zeroSlot, Array.repeat_val] at hx
    exact List.eq_of_mem_replicate (List.mem_of_getElem? hx)
  obtain ⟨bv, hbv, hbv_iff⟩ := verify_free_slots_wiped_spec lb'
  have hbt : bv = true := hbv_iff.mpr hwiped
  subst hbt
  refine ⟨lb', by simp [hlt, hloop, lb'], horig, hseq, rfl, hcells,
    fun k hk => (hge k (Nat.zero_le _) hk).1, ?_,
    fun k hk => (hge k (Nat.zero_le _) hk).2.2.2.1,
    fun k hk => (hge k (Nat.zero_le _) hk).2.2.2.2.1, ?_, hbv⟩
  · intro k
    unfold slotMeta
    by_cases hk : k < S.val
    · rw [(hge k (Nat.zero_le _) hk).2.2.1]
    · have hlen : a2'.val.length ≤ k := by rw [array_len]; omega
      rw [List.getElem?_eq_none hlen]
  · intro k e he
    have hk : k < S.val := by have := getElem?_lt he; rwa [array_len] at this
    obtain ⟨e', he', ha⟩ := (hge k (Nat.zero_le _) hk).2.2.2.2.2
    rw [he] at he'; cases he'; exact ha

/-! ## Routes: lookup, admission, send validation, and retirement -/

/-- The open route that a handle names: same origin, a known index, and the current generation. -/
def openRoute (lb : LB S B N M) (h : frame.RouteHandle) : Option loopback.RouteEntry :=
  if h.origin = lb.lanes.origin then
    match lb.routes.val[h.index.val]? with
    | some e => if e.active = true ∧ e.generation = h.generation then some e else none
    | none => none
  else none

theorem route_spec (lb : LB S B N M) (h : frame.RouteHandle) :
    loopback.Loopback.impl.route lb h =
      ok (match openRoute lb h with
          | some e => .Ok e
          | none => .Err (codeOf .NotFound)) := by
  unfold loopback.Loopback.impl.route openRoute
  simp only [handle_origin_spec, table_origin_spec, handle_index_spec, handle_generation_spec,
    origin_ne_eq, bind_ok, lift, array_get_eq, cast_u32_usize,
    status.UStatusCode.impl.NOT_FOUND, from_code_eq]
  by_cases ho : h.origin = lb.lanes.origin
  · simp only [ho, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte]
    cases lb.routes.val[h.index.val]? with
    | none => rfl
    | some e =>
      cases ha : e.active <;> by_cases hg : e.generation = h.generation <;> simp [ha, hg]
  · simp [ho]

/-- An index that can be opened: closed, and with a generation left. -/
def Closed (e : loopback.RouteEntry) : Prop :=
  e.active = false ∧ e.generation ≠ loopback.LAST_GENERATION

/-- `r` is the first index at or after `i` that can be opened, or `none`. -/
def FirstClosed (l : List loopback.RouteEntry) (i : Nat) (r : Option Usize) : Prop :=
  match r with
  | some j => i ≤ j.val ∧ (∃ e, l[j.val]? = some e ∧ Closed e) ∧
      ∀ k e, i ≤ k → k < j.val → l[k]? = some e → ¬ Closed e
  | none => ∀ k e, i ≤ k → l[k]? = some e → ¬ Closed e

theorem first_closed_route_loop_unfold (lb : LB S B N M) (i : Usize) :
    loopback.Loopback.impl.first_closed_route_loop lb i =
      (do let r ← loopback.Loopback.impl.first_closed_route_loop.body lb i
          match r with
          | ControlFlow.cont j => loopback.Loopback.impl.first_closed_route_loop lb j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.first_closed_route_loop, loop.eq_1]
  congr 1; funext r; rcases r with j | x <;> rfl

theorem first_closed_route_loop_spec (lb : LB S B N M) :
    ∀ (n : Nat) (i : Usize), S.val - i.val = n → i.val ≤ S.val →
      ∃ r, loopback.Loopback.impl.first_closed_route_loop lb i = ok r ∧
        FirstClosed lb.routes.val i.val r := by
  intro n
  induction n with
  | zero =>
    intro i hn hle
    rw [first_closed_route_loop_unfold]
    unfold loopback.Loopback.impl.first_closed_route_loop.body
    have h : ¬ i < S := by scalar_tac
    refine ⟨none, by simp [h], ?_⟩
    intro k e hk hc
    have : lb.routes.val.length ≤ k := by rw [array_len]; omega
    rw [List.getElem?_eq_none this] at hc; cases hc
  | succ n ih =>
    intro i hn hle
    rw [first_closed_route_loop_unfold]
    unfold loopback.Loopback.impl.first_closed_route_loop.body
    have h : i < S := by scalar_tac
    have hb : i.val < lb.routes.val.length := by rw [array_len]; scalar_tac
    have hg : lb.routes.val[i.val]? = some (lb.routes.val[i.val]'hb) := List.getElem?_eq_getElem hb
    generalize lb.routes.val[i.val]'hb = x at hg
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    simp only [h, ↓reduceIte, lift, bind_ok, array_get_eq, hg]
    by_cases hx : Closed x
    · refine ⟨some i, ?_, le_refl _, ⟨x, hg, hx⟩, fun k e hk hk2 => by omega⟩
      obtain ⟨h1, h2⟩ := hx
      simp [h1, h2]
    · obtain ⟨r, hr, hp⟩ := ih (core.num.Usize.wrapping_add i 1#usize) (by omega) (by omega)
      refine ⟨r, ?_, ?_⟩
      · cases ha : x.active with
        | false =>
          have : x.generation = loopback.LAST_GENERATION := by
            by_contra hh; exact hx ⟨ha, hh⟩
          simp [this, hr]
        | true =>
          simp [hr]
      · have step : ∀ k e, i.val ≤ k → lb.routes.val[k]? = some e →
            (i.val + 1 ≤ k → ¬ Closed e) → ¬ Closed e := by
          intro k e hk hke hlater
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hke; cases hke; exact hx
          · exact hlater (by omega)
        cases r with
        | none => exact fun k e hk hke => step k e hk hke (fun h => hp k e (by omega) hke)
        | some jj =>
          obtain ⟨h1, h2, h3⟩ := hp
          exact ⟨by omega, h2, fun k e hk hk2 hke =>
            step k e hk hke (fun h => h3 k e (by omega) hk2 hke)⟩

theorem first_closed_route_spec (lb : LB S B N M) :
    ∃ r, loopback.Loopback.impl.first_closed_route lb = ok r ∧ FirstClosed lb.routes.val 0 r := by
  obtain ⟨r, hr, hp⟩ := first_closed_route_loop_spec lb _ 0#usize rfl (by simp)
  exact ⟨r, hr, by simpa using hp⟩

/-- `admit_route`: validates endpoints, alignment (`≤ 64`), payload ceiling (`≤ MTU`), optional
encoded-metadata ceiling (`≤ 256`), and opens the first closed route slot at its current
generation. -/
theorem admit_route_spec (lb : LB S B N M) (spec : frame.RouteSpec) (st : frame.RouteSetup) :
    ∃ r lb', loopback.Loopback.impl.admit_route lb spec st = ok (r, lb') ∧
      match r with
      | .Err e => lb' = lb ∧
          ((e = codeOf .InvalidArgument ∧ validEndpoints spec.source spec.sink = false) ∨
           (e = codeOf .FailedPrecondition ∧ 64 < st.align.val) ∨
           (e = codeOf .ResourceExhausted ∧ st.align.val ≤ 64 ∧
              (B.val < st.max_payload_len.val ∨
               (∃ mm, st.max_metadata_len = some mm ∧ 256 < mm.val) ∨
               ∀ (k : Nat) e, lb.routes.val[k]? = some e → ¬ Closed e)) ∨
           (e = codeOf .OutOfRange ∧ 4294967295 < S.val))
      | .Ok h => validEndpoints spec.source spec.sink = true ∧
          st.align.val ≤ 64 ∧ st.max_payload_len.val ≤ B.val ∧
          (∀ mm, st.max_metadata_len = some mm → mm.val ≤ 256) ∧
          h.origin = lb.lanes.origin ∧
          openRoute lb' h = some (openEntry h.generation st spec.format (some spec.source) spec.sink) ∧
          ∃ i : Usize, i.val = h.index.val ∧
            (∃ e, lb.routes.val[i.val]? = some e ∧ Closed e ∧ h.generation = e.generation) ∧
            lb' = { lb with routes := lb.routes.set i (openEntry h.generation st spec.format (some spec.source) spec.sink) } := by
  unfold loopback.Loopback.impl.admit_route
  simp only [valid_endpoints_spec, bind_ok]
  by_cases hend : validEndpoints spec.source spec.sink = true
  case neg =>
    exact ⟨.Err (codeOf .InvalidArgument), lb,
      by simp [hend, status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq], rfl,
      Or.inl ⟨rfl, Bool.eq_false_iff.mpr hend⟩⟩
  simp only [hend, ↓reduceIte, setup_align_spec, setup_max_payload_len_spec,
    setup_max_metadata_len_spec, bind_ok, lift]
  have hal := loopback_align_val
  have hcm := cast_u32_usize st.max_payload_len
  by_cases ha : st.align > loopback.LOOPBACK_ALIGN
  · exact ⟨.Err (codeOf .FailedPrecondition), lb,
      by simp [ha, status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq], rfl,
      Or.inr (Or.inl ⟨rfl, by scalar_tac⟩)⟩
  have ha' : st.align.val ≤ 64 := by scalar_tac
  simp only [ha, ↓reduceIte]
  by_cases hm : UScalar.cast .Usize st.max_payload_len > B
  · exact ⟨.Err (codeOf .ResourceExhausted), lb,
      by simp [hm, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq], rfl,
      Or.inr (Or.inr (Or.inl ⟨rfl, ha', Or.inl (by scalar_tac)⟩))⟩
  have hm' : st.max_payload_len.val ≤ B.val := by scalar_tac
  simp only [hm, ↓reduceIte]
  have hopen_tail : ∀ (o : Option U32), st.max_metadata_len = o →
      (∀ mm, o = some mm → mm.val ≤ 256) →
      ∃ r lb',
        (do
          let o1 ← loopback.Loopback.impl.first_closed_route lb
          match o1 with
          | none =>
            let uc ← status.UStatusCode.impl.RESOURCE_EXHAUSTED
            ok (core.result.Result.Err uc, lb)
          | some index =>
            let o2 ← platform.usize_to_u32 index
            match o2 with
            | none =>
              let uc ← status.UStatusCode.impl.OUT_OF_RANGE
              ok (core.result.Result.Err uc, lb)
            | some idx =>
              let o3 ←
                core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice loopback.RouteEntry)
                  lb.routes.to_slice index
              match o3 with
              | none =>
                let uc ← status.UStatusCode.impl.RESOURCE_EXHAUSTED
                ok (core.result.Result.Err uc, lb)
              | some entry =>
                let (s1, to_slice_mut_back) := lb.routes.to_slice_mut
                do
                let (o4, get_mut_back) ←
                  core.slice.Slice.get_mut (core.slice.index.SliceIndexUsizeSlice loopback.RouteEntry) s1 index
                let a ←
                  match o4 with
                  | none => ok (to_slice_mut_back (get_mut_back none))
                  | some _ => do
                    let ap ← frame.RouteSetup.impl.path st
                    let rd ← frame.RouteSetup.impl.direction st
                    let ps ← frame.RouteSetup.impl.sizing st
                    let o5 ← attributes.owned.copy_uuri (some spec.source)
                    let o6 ← attributes.owned.copy_uuri spec.sink
                    ok (to_slice_mut_back (get_mut_back (some
                      { entry with
                        active := true, path := ap, direction := rd,
                        max_payload_len := st.max_payload_len,
                        max_metadata_len := o,
                        sizing := ps, format := spec.format, source := o5, sink := o6 })))
                let «to» ← lease.LeaseTable.impl.origin lb.lanes
                let rh ← frame.RouteHandle.impl.new «to» idx entry.generation
                ok (core.result.Result.Ok rh, { lb with routes := a })) = ok (r, lb') ∧
        match r with
        | .Err e => lb' = lb ∧
            ((e = codeOf .InvalidArgument ∧ true = false) ∨
             (e = codeOf .FailedPrecondition ∧ 64 < st.align.val) ∨
             (e = codeOf .ResourceExhausted ∧ st.align.val ≤ 64 ∧
                (B.val < st.max_payload_len.val ∨
                 (∃ mm, o = some mm ∧ 256 < mm.val) ∨
                 ∀ (k : Nat) e, lb.routes.val[k]? = some e → ¬ Closed e)) ∨
             (e = codeOf .OutOfRange ∧ 4294967295 < S.val))
        | .Ok h => True ∧
            st.align.val ≤ 64 ∧ st.max_payload_len.val ≤ B.val ∧
            (∀ mm, o = some mm → mm.val ≤ 256) ∧
            h.origin = lb.lanes.origin ∧
            openRoute lb' h = some (openEntry h.generation st spec.format (some spec.source) spec.sink) ∧
            ∃ i : Usize, i.val = h.index.val ∧
              (∃ e, lb.routes.val[i.val]? = some e ∧ Closed e ∧ h.generation = e.generation) ∧
              lb' = { lb with routes := lb.routes.set i (openEntry h.generation st spec.format (some spec.source) spec.sink) } := by
    intro o ho_mm hmm_ok
    obtain ⟨o1, ho1, hp⟩ := first_closed_route_spec lb
    cases o1 with
    | none =>
      exact ⟨.Err (codeOf .ResourceExhausted), lb,
        by simp [ho1, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq], rfl,
        Or.inr (Or.inr (Or.inl ⟨rfl, ha', Or.inr (Or.inr (fun k e hk => hp k e (Nat.zero_le _) hk))⟩))⟩
    | some j =>
      obtain ⟨-, ⟨e, he, hcl⟩, -⟩ := hp
      have hjb : j.val < lb.routes.val.length := getElem?_lt he
      by_cases hbig : 4294967295 < j.val
      · refine ⟨.Err (codeOf .OutOfRange), lb,
          by simp [ho1, usize_to_u32_of_gt j hbig, status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
          rfl, Or.inr (Or.inr (Or.inr ⟨rfl, ?_⟩))⟩
        rw [array_len] at hjb; omega
      have hj' : j.val ≤ 4294967295 := by omega
      have hcast := cast_usize_u32 j hj'
      have hj_slice : (Array.to_slice lb.routes).val[j.val]? = some e := by
        simpa [Array.to_slice] using he
      let opened := openEntry e.generation st spec.format (some spec.source) spec.sink
      refine ⟨.Ok ⟨lb.lanes.origin, UScalar.cast .U32 j, e.generation⟩,
        { lb with routes := lb.routes.set j opened }, ?_, trivial, ha', hm', hmm_ok, rfl,
        ?_, j, hcast.symm, ⟨e, he, hcl, rfl⟩, rfl⟩
      · simp only [ho1, usize_to_u32_of_le j hj', array_get_eq, he, Array.to_slice_mut,
          core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq,
          uncurry_apply_pair, hj_slice, setup_path_spec, setup_direction_spec, setup_sizing_spec,
          copy_uuri_eq, from_slice_set, table_origin_spec, handle_new_spec, bind_ok, opened,
          openEntry, ← ho_mm]
      · simp [openRoute, opened, openEntry, hcast, List.getElem?_set_self hjb]
  cases hmm : st.max_metadata_len with
  | none =>
    exact hopen_tail none hmm (by intro mm h; cases h)
  | some max_meta =>
    have hmc := loopback_meta_cap_val
    have hcm2 := cast_u32_usize max_meta
    by_cases hgt : UScalar.cast .Usize max_meta > loopback.LOOPBACK_META_CAP
    · exact ⟨.Err (codeOf .ResourceExhausted), lb,
        by simp [hgt, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq], rfl,
        Or.inr (Or.inr (Or.inl ⟨rfl, ha', Or.inr (Or.inl ⟨max_meta, rfl, by scalar_tac⟩)⟩))⟩
    · simp only [hgt, ↓reduceIte]
      exact hopen_tail (some max_meta) hmm (by intro mm h; cases h; scalar_tac)

/-- Whether a route entry accepts a borrowed frame metadata view (wire format + source + sink). -/
def MatchesRef (e : loopback.RouteEntry) (m : frame.FrameMetaRef) : Prop :=
  e.format = m.format ∧ OptRel UUriSame e.source m.attributes.source ∧
    OptRel UUriSame e.sink m.attributes.sink

theorem accepts_frame_ref_spec (e : loopback.RouteEntry) (m : frame.FrameMetaRef) :
    ∃ b, loopback.RouteEntry.impl.accepts_frame_ref e m = ok b ∧ (b = true ↔ MatchesRef e m) := by
  unfold loopback.RouteEntry.impl.accepts_frame_ref MatchesRef
  obtain ⟨s, hs, ps⟩ := same_uuri_spec e.source m.attributes.source
  obtain ⟨d, hd, pd⟩ := same_uuri_spec e.sink m.attributes.sink
  simp only [frame_ref_wire_format_spec, wire_format_eq_spec, address_ref_spec,
    frame_ref_attributes_spec, hs, hd, bind_ok, ← ps, ← pd]
  by_cases h : e.format = m.format <;> cases s <;> simp [h]

private theorem fits_ref_local_spec (N M : Usize) (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.owned.UAttributes.impl.fits_ref N M v = ok r ∧
      (TokenFits N v → TraceFits M v → r = .Ok ()) ∧
      (¬ TokenFits N v → r = .Err .TokenTooLong) ∧
      (TokenFits N v → ¬ TraceFits M v → r = .Err .TraceParentTooLong) := by
  by_cases ht : TokenFits N v
  · have hnt : ¬ ∃ s ∈ v.token, ¬ TextFits N s := by
      rintro ⟨s, hs, hbad⟩; exact hbad (ht s hs)
    by_cases hp : TraceFits M v
    · have hnp : ¬ ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        rintro ⟨s, hs, hbad⟩; exact hbad (hp s hs)
      refine ⟨.Ok (), ?_, fun _ _ => rfl, fun h => absurd ht h, fun _ h => absurd hp h⟩
      unfold attributes.owned.UAttributes.impl.fits_ref
      rw [text_too_long_spec, text_too_long_spec]
      simp only [decide_eq_false hnt, decide_eq_false hnp, bind_ok, Bool.false_eq_true, ↓reduceIte]
    · have hxp : ∃ s ∈ v.traceparent, ¬ TextFits M s := by
        by_contra hall
        exact hp (fun s hs => by by_contra hbad; exact hall ⟨s, hs, hbad⟩)
      refine ⟨.Err .TraceParentTooLong, ?_, fun _ h => absurd h hp, fun h => absurd ht h, fun _ _ => rfl⟩
      unfold attributes.owned.UAttributes.impl.fits_ref
      rw [text_too_long_spec, text_too_long_spec]
      simp only [decide_eq_false hnt, decide_eq_true hxp, bind_ok, Bool.false_eq_true, ↓reduceIte]
  · have hxt : ∃ s ∈ v.token, ¬ TextFits N s := by
      by_contra hall
      exact ht (fun s hs => by by_contra hbad; exact hall ⟨s, hs, hbad⟩)
    refine ⟨.Err .TokenTooLong, ?_, fun h _ => absurd h ht, fun _ => rfl, fun h _ => absurd h ht⟩
    unfold attributes.owned.UAttributes.impl.fits_ref
    rw [text_too_long_spec]
    simp only [decide_eq_true hxt, bind_ok, ↓reduceIte]

/-- Whether an optional encoded-metadata byte slice fits a route's metadata ceiling and `LOOPBACK_META_CAP`. -/
def EncodedMetaOk (e : loopback.RouteEntry) (encoded_meta : Option (Slice U8)) : Prop :=
  match encoded_meta with
  | none => True
  | some raw =>
    0 < raw.val.length ∧ raw.val.length ≤ 256 ∧
      (∀ mm, e.max_metadata_len = some mm → raw.val.length ≤ mm.val)

/-- `check_send_route`: checks route existence (`NotFound`), send direction (`FailedPrecondition`),
spec validation (`InvalidArgument`), route endpoint/format match (`InvalidArgument`), payload size
against `entry.max_payload_len` and `MTU` (`OutOfRange`), header text budgets (`ResourceExhausted`),
and optional encoded-metadata bytes (`InvalidArgument`/`OutOfRange`/`ResourceExhausted`), returning
`(capacity, pathAccessClass entry.path)`. -/
theorem check_send_route_spec (lb : LB S B N M) (h : frame.RouteHandle) (m : frame.FrameMetaRef)
    (encoded_meta : Option (Slice U8)) :
    ∃ r, loopback.Loopback.impl.check_send_route lb h m encoded_meta = ok r ∧
      match openRoute lb h with
      | none => r = .Err (codeOf .NotFound)
      | some e =>
        ((directionAllows e.direction).1 = false → r = .Err (codeOf .FailedPrecondition)) ∧
        ((directionAllows e.direction).1 = true → ¬ SendOKRef m →
          r = .Err (codeOf .InvalidArgument)) ∧
        ((directionAllows e.direction).1 = true → SendOKRef m → ¬ MatchesRef e m →
          r = .Err (codeOf .InvalidArgument)) ∧
        ((directionAllows e.direction).1 = true → SendOKRef m → MatchesRef e m →
          (e.max_payload_len.val < (m.payload_len.getD 0#u32).val ∨
            B.val < (m.payload_len.getD 0#u32).val) →
          r = .Err (codeOf .OutOfRange)) ∧
        ((directionAllows e.direction).1 = true → SendOKRef m → MatchesRef e m →
          (m.payload_len.getD 0#u32).val ≤ e.max_payload_len.val →
          (m.payload_len.getD 0#u32).val ≤ B.val →
          ¬ (TokenFits N m.attributes ∧ TraceFits M m.attributes) →
          r = .Err (codeOf .ResourceExhausted)) ∧
        ((directionAllows e.direction).1 = true → SendOKRef m → MatchesRef e m →
          (m.payload_len.getD 0#u32).val ≤ e.max_payload_len.val →
          (m.payload_len.getD 0#u32).val ≤ B.val →
          TokenFits N m.attributes → TraceFits M m.attributes →
          EncodedMetaOk e encoded_meta →
          r = .Ok (m.payload_len.getD 0#u32, pathAccessClass e.path)) ∧
        (∀ cap acc, r = .Ok (cap, acc) →
          cap = m.payload_len.getD 0#u32 ∧
          acc = pathAccessClass e.path ∧
          (directionAllows e.direction).1 = true ∧
          SendOKRef m ∧ MatchesRef e m ∧
          cap.val ≤ e.max_payload_len.val ∧ cap.val ≤ B.val ∧
          TokenFits N m.attributes ∧ TraceFits M m.attributes ∧
          EncodedMetaOk e encoded_meta) := by
  unfold loopback.Loopback.impl.check_send_route
  rw [route_spec, bind_ok]
  cases ho : openRoute lb h with
  | none => exact ⟨.Err (codeOf .NotFound), rfl, rfl⟩
  | some e =>
    simp only [allows_send_spec, bind_ok]
    cases hd : (directionAllows e.direction).1 with
    | false =>
      exact ⟨.Err (codeOf .FailedPrecondition),
        by simp [status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq],
        fun _ => rfl, by simp, by simp, by simp, by simp, by simp, by simp⟩
    | true =>
      simp only [↓reduceIte, frame_ref_validate_for_send_spec, bind_ok]
      by_cases hv : SendOKRef m
      case neg =>
        exact ⟨.Err (codeOf .InvalidArgument), by simp [hv],
          by simp, fun _ _ => rfl, fun _ h => absurd h hv, fun _ h => absurd h hv,
          fun _ h => absurd h hv, fun _ h => absurd h hv, by simp⟩
      simp only [ite_eq_left hv]
      obtain ⟨bm, hbm, hbmi⟩ := accepts_frame_ref_spec e m
      rw [hbm, bind_ok]
      by_cases hm : MatchesRef e m
      case neg =>
        have hbf : bm = false := by cases bm <;> [rfl; exact absurd (hbmi.mp rfl) hm]
        exact ⟨.Err (codeOf .InvalidArgument),
          by simp [hbf, status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq],
          by simp, fun _ hn => absurd hv hn, fun _ _ _ => rfl, fun _ _ h => absurd h hm,
          fun _ _ h => absurd h hm, fun _ _ h => absurd h hm, by simp⟩
      rw [hbmi.mpr hm]
      simp only [↓reduceIte, frame_ref_payload_len_spec, payload_len_or_zero_spec,
        bind_ok, lift]
      set cap := m.payload_len.getD 0#u32
      by_cases hmax : cap > e.max_payload_len
      · have hmax_nat : e.max_payload_len.val < cap.val := by scalar_tac
        exact ⟨.Err (codeOf .OutOfRange),
          by simp [hmax, status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
          by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
          fun _ _ _ _ => rfl, fun _ _ _ hle => by omega, fun _ _ _ hle => by omega, by simp⟩
      have hle_max : cap.val ≤ e.max_payload_len.val := by scalar_tac
      by_cases hmtu : UScalar.cast .Usize cap > B
      · have hmtu_nat : B.val < cap.val := by have := cast_u32_usize cap; scalar_tac
        exact ⟨.Err (codeOf .OutOfRange),
          by simp [hmax, hmtu, status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
          by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
          fun _ _ _ _ => rfl, fun _ _ _ _ hle => by omega, fun _ _ _ _ hle => by omega, by simp⟩
      have hle_mtu : cap.val ≤ B.val := by have := cast_u32_usize cap; scalar_tac
      simp only [ite_eq_right hmax, ite_eq_right hmtu, frame_ref_attributes_spec, bind_ok]
      obtain ⟨rf, hrf, hfok, hftok, hftr⟩ := fits_ref_local_spec N M m.attributes
      rw [hrf, bind_ok]
      by_cases htok : TokenFits N m.attributes
      · by_cases htr : TraceFits M m.attributes
        · rw [hfok htok htr]
          cases encoded_meta with
          | none =>
            exact ⟨.Ok (cap, pathAccessClass e.path),
              by simp [admission_path_loan_access_class_spec],
              by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
              fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
              fun _ _ _ _ _ _ _ _ => rfl,
              fun cap' acc' hc => by
                cases hc
                exact ⟨rfl, rfl, trivial, hv, hm, hle_max, hle_mtu, htok, htr, trivial⟩⟩
          | some raw =>
            have hmc := loopback_meta_cap_val
            have hempty : core.slice.Slice.is_empty raw = ok (decide (raw.val.length = 0)) := by
              unfold core.slice.Slice.is_empty
              simp [Slice.length]
            simp only [hempty, bind_ok]
            by_cases hlen0 : raw.val.length = 0
            · exact ⟨.Err (codeOf .InvalidArgument),
                by simp [hlen0, status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq],
                by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                fun _ _ _ _ _ _ _ hok => by simp [EncodedMetaOk, hlen0] at hok, by simp⟩
            simp only [hlen0, decide_false, Bool.false_eq_true, ↓reduceIte]
            by_cases hbig32 : 4294967295 < (Slice.len raw).val
            · have hbig_len : 4294967295 < raw.val.length := by rwa [Slice.len_val] at hbig32
              exact ⟨.Err (codeOf .OutOfRange),
                by simp [usize_to_u32_of_gt (Slice.len raw) hbig32,
                  status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
                by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                fun _ _ _ _ _ _ _ hok => by simp [EncodedMetaOk] at hok; omega, by simp⟩
            have hle32 : (Slice.len raw).val ≤ 4294967295 := by omega
            have hcast := cast_usize_u32 (Slice.len raw) hle32
            have hraw_u32 : (UScalar.cast .U32 (Slice.len raw)).val = raw.val.length := by
              rw [hcast, Slice.len_val]
            simp only [usize_to_u32_of_le (Slice.len raw) hle32, bind_ok]
            cases hmm : e.max_metadata_len with
            | none =>
              by_cases hcap256 : Slice.len raw > loopback.LOOPBACK_META_CAP
              · have hgt256 : 256 < raw.val.length := by
                  have := Slice.len_val raw; scalar_tac
                exact ⟨.Err (codeOf .ResourceExhausted),
                  by simp [hcap256, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
                  by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                  fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                  fun _ _ _ _ _ _ _ hok => by simp [EncodedMetaOk] at hok; omega, by simp⟩
              · have hle256 : raw.val.length ≤ 256 := by
                  have := Slice.len_val raw; scalar_tac
                have hok_em : EncodedMetaOk e (some raw) := by
                  refine ⟨by omega, hle256, fun mm h => by rw [hmm] at h; cases h⟩
                exact ⟨.Ok (cap, pathAccessClass e.path),
                  by simp [hcap256, admission_path_loan_access_class_spec],
                  by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                  fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                  fun _ _ _ _ _ _ _ _ => rfl,
                  fun cap' acc' hc => by
                    cases hc
                    exact ⟨rfl, rfl, trivial, hv, hm, hle_max, hle_mtu, htok, htr, hok_em⟩⟩
            | some max_meta =>
              by_cases hgtmm : UScalar.cast .U32 (Slice.len raw) > max_meta
              · have hgt_nat : max_meta.val < raw.val.length := by scalar_tac
                exact ⟨.Err (codeOf .OutOfRange),
                  by simp [hgtmm, status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
                  by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                  fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                  fun _ _ _ _ _ _ _ hok => by
                    have := hok.2.2 max_meta hmm; omega, by simp⟩
              have hlemm : raw.val.length ≤ max_meta.val := by scalar_tac
              by_cases hcap256 : Slice.len raw > loopback.LOOPBACK_META_CAP
              · have hgt256 : 256 < raw.val.length := by
                  have := Slice.len_val raw; scalar_tac
                exact ⟨.Err (codeOf .ResourceExhausted),
                  by simp [hgtmm, hcap256, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
                  by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                  fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                  fun _ _ _ _ _ _ _ hok => by simp [EncodedMetaOk] at hok; omega, by simp⟩
              · have hle256 : raw.val.length ≤ 256 := by
                  have := Slice.len_val raw; scalar_tac
                have hok_em : EncodedMetaOk e (some raw) := by
                  refine ⟨by omega, hle256, fun mm h => by rw [hmm] at h; cases h; exact hlemm⟩
                exact ⟨.Ok (cap, pathAccessClass e.path),
                  by simp [hgtmm, hcap256, admission_path_loan_access_class_spec],
                  by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
                  fun _ _ _ hor => by omega, fun _ _ _ _ _ hn => absurd ⟨htok, htr⟩ hn,
                  fun _ _ _ _ _ _ _ _ => rfl,
                  fun cap' acc' hc => by
                    cases hc
                    exact ⟨rfl, rfl, trivial, hv, hm, hle_max, hle_mtu, htok, htr, hok_em⟩⟩
        · rw [hftr htok htr]
          exact ⟨.Err (codeOf .ResourceExhausted),
            by simp [status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
            by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
            fun _ _ _ hor => by omega, fun _ _ _ _ _ _ => rfl,
            fun _ _ _ _ _ _ h => absurd h htr, by simp⟩
      · rw [hftok htok]
        exact ⟨.Err (codeOf .ResourceExhausted),
          by simp [status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
          by simp, fun _ hn => absurd hv hn, fun _ _ hn => absurd hm hn,
          fun _ _ _ hor => by omega, fun _ _ _ _ _ _ => rfl,
          fun _ _ _ _ _ h => absurd h htok, by simp⟩

/-! ## Retiring a route -/

/-- Slot `k` is the same in both states. -/
def SameAt (lb lb' : LB S B N M) (k : Nat) : Prop :=
  lb'.lanes.cells.val[k]? = lb.lanes.cells.val[k]? ∧ lb'.slots.val[k]? = lb.slots.val[k]? ∧
    slotMeta lb' k = slotMeta lb k

/-- A frame waits in slot `k` on route `h`. -/
def QueuedAt (lb : LB S B N M) (h : frame.RouteHandle) (k : Nat) : Prop :=
  ∃ c, lb.lanes.cells.val[k]? = some c ∧ c.state = .Ready ∧ c.route = h

/-- The frame in slot `k` was dropped: the slot is recycled, zeroed, and without metadata. -/
def DroppedAt (lb lb' : LB S B N M) (k : Nat) : Prop :=
  ∃ c c', lb.lanes.cells.val[k]? = some c ∧ Recycled c c' ∧ lb'.lanes.cells.val[k]? = some c' ∧
    lb'.slots.val[k]? = some (zeroSlot B) ∧ slotMeta lb' k = none

/-- Every frame queued on `h` at index `i` or later was dropped, and nothing else changed. -/
def EmptiedFrom (i : Nat) (h : frame.RouteHandle) (lb lb' : LB S B N M) : Prop :=
  lb'.routes = lb.routes ∧ lb'.lanes.origin = lb.lanes.origin ∧
    lb'.lanes.next_sequence = lb.lanes.next_sequence ∧
    ∀ k, ((i ≤ k ∧ k ≤ 4294967295 ∧ QueuedAt lb h k) → DroppedAt lb lb' k) ∧
      (¬ (i ≤ k ∧ k ≤ 4294967295 ∧ QueuedAt lb h k) → SameAt lb lb' k)

theorem retire_route_loop_unfold (lb : LB S B N M) (h : frame.RouteHandle) (i : Usize) :
    loopback.Loopback.impl.retire_route_loop lb h i =
      (do let r ← loopback.Loopback.impl.retire_route_loop.body h lb i
          match r with
          | ControlFlow.cont (l, j) => loopback.Loopback.impl.retire_route_loop l h j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.retire_route_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨l, j⟩ | x <;> rfl

theorem retire_route_step (lb : LB S B N M) (h : frame.RouteHandle) (i : Usize) (hi : i.val < S.val) :
    ∃ lb1, loopback.Loopback.impl.retire_route_loop.body h lb i =
        ok (ControlFlow.cont (lb1, core.num.Usize.wrapping_add i 1#usize)) ∧
      lb1.routes = lb.routes ∧ lb1.lanes.origin = lb.lanes.origin ∧
      lb1.lanes.next_sequence = lb.lanes.next_sequence ∧
      (∀ k, k ≠ i.val → SameAt lb lb1 k) ∧
      ((i.val ≤ 4294967295 ∧ QueuedAt lb h i.val) → DroppedAt lb lb1 i.val) ∧
      (¬ (i.val ≤ 4294967295 ∧ QueuedAt lb h i.val) → SameAt lb lb1 i.val) := by
  unfold loopback.Loopback.impl.retire_route_loop.body
  have hi' : i < S := by scalar_tac
  have refl : ∀ k, SameAt lb lb k := fun k => ⟨rfl, rfl, rfl⟩
  simp only [hi', ↓reduceIte]
  by_cases hb' : i.val ≤ 4294967295
  · have hcast := cast_usize_u32 i hb'
    obtain ⟨r, lt, hd, hseq, horig, hp⟩ := discard_spec lb.lanes (UScalar.cast .U32 i) h
    rw [hcast] at hp
    have hcl : i.val < lb.lanes.cells.val.length := by rw [array_len]; exact hi
    have hsl : i.val < lb.slots.val.length := by rw [array_len]; exact hi
    have hg : lb.lanes.cells.val[i.val]? = some (lb.lanes.cells.val[i.val]'hcl) :=
      List.getElem?_eq_getElem hcl
    generalize lb.lanes.cells.val[i.val]'hcl = c at hg
    rw [hg] at hp; dsimp only at hp
    simp only [usize_to_u32_of_le i hb', lift, bind_ok, hd, uncurry_apply_pair]
    by_cases hq : c.state = .Ready ∧ c.route = h
    · rw [ite_eq_left hq] at hp
      obtain ⟨rfl, c', hrc, hcells⟩ := hp
      refine ⟨wiped { lb with lanes := lt } i,
        by simp only [↓reduceIte, wipe_spec, bind_ok], rfl, horig, hseq, ?_, ?_, ?_⟩
      · intro k hk
        refine ⟨?_, ?_, slotMeta_wiped_ne hk⟩
        · simp only [wiped, hcells]; exact List.getElem?_set_ne (Ne.symm hk)
        · simp only [wiped, Array.set_val_eq]; exact List.getElem?_set_ne (Ne.symm hk)
      · intro _
        refine ⟨c, c', hg, hrc, ?_, ?_, slotMeta_wiped_self _ _⟩
        · simp only [wiped, hcells]; exact List.getElem?_set_self hcl
        · simp only [wiped, Array.set_val_eq]; exact List.getElem?_set_self hsl
      · intro hn; exact absurd ⟨hb', c, hg, hq⟩ hn
    · rw [ite_eq_right hq] at hp
      obtain ⟨rfl, rfl⟩ := hp
      refine ⟨lb, by simp only [Bool.false_eq_true, ↓reduceIte, bind_ok], rfl, rfl, rfl,
        fun k _ => refl k, ?_, fun _ => refl _⟩
      rintro ⟨-, c2, hc2, h2⟩
      rw [hg] at hc2; cases hc2; exact absurd h2 hq
  · have hgt : 4294967295 < i.val := by omega
    simp only [usize_to_u32_of_gt i hgt, bind_ok, lift]
    exact ⟨lb, rfl, rfl, rfl, rfl, fun k _ => refl k, fun hh => absurd hh.1 hb', fun _ => refl _⟩

theorem retire_route_loop_spec (h : frame.RouteHandle) :
    ∀ (n : Nat) (i : Usize) (lb : LB S B N M), S.val - i.val = n → i.val ≤ S.val →
      ∃ lb', loopback.Loopback.impl.retire_route_loop lb h i = ok lb' ∧ EmptiedFrom i.val h lb lb' := by
  intro n
  induction n with
  | zero =>
    intro i lb hn hle
    rw [retire_route_loop_unfold]
    unfold loopback.Loopback.impl.retire_route_loop.body
    have hi : ¬ i < S := by scalar_tac
    refine ⟨lb, by simp only [hi, ↓reduceIte, bind_ok], rfl, rfl, rfl, ?_⟩
    intro k
    refine ⟨?_, fun _ => ⟨rfl, rfl, rfl⟩⟩
    rintro ⟨hk, -, c, hc, -⟩
    have := getElem?_lt hc; rw [array_len] at this; omega
  | succ n ih =>
    intro i lb hn hle
    rw [retire_route_loop_unfold]
    obtain ⟨lb1, h1, hr, ho, hs, hoth, hq, hnq⟩ := retire_route_step lb h i (by omega)
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    obtain ⟨lb', h2, hr2, ho2, hs2, hk2⟩ :=
      ih (core.num.Usize.wrapping_add i 1#usize) lb1 (by omega) (by omega)
    refine ⟨lb', by simp only [h1, bind_ok, h2], hr2.trans hr, ho2.trans ho, hs2.trans hs, ?_⟩
    rw [hw] at hk2
    intro k
    by_cases hki : k = i.val
    · subst hki
      obtain ⟨e1, e2, e3⟩ := (hk2 i.val).2 (by omega)
      constructor
      · rintro ⟨-, hm, hqq⟩
        obtain ⟨c, c', a1, a2, a3, a4, a5⟩ := hq ⟨hm, hqq⟩
        exact ⟨c, c', a1, a2, e1.trans a3, e2.trans a4, e3.trans a5⟩
      · intro hn2
        obtain ⟨a1, a2, a3⟩ := hnq (fun hh => hn2 ⟨le_refl _, hh⟩)
        exact ⟨e1.trans a1, e2.trans a2, e3.trans a3⟩
    · obtain ⟨a1, a2, a3⟩ := hoth k hki
      have hqe : QueuedAt lb1 h k ↔ QueuedAt lb h k := by unfold QueuedAt; rw [a1]
      constructor
      · rintro ⟨hk, hm, hqq⟩
        obtain ⟨c, c', b1, b2, b3, b4, b5⟩ := (hk2 k).1 ⟨by omega, hm, hqe.mpr hqq⟩
        exact ⟨c, c', a1.symm.trans b1, b2, b3, b4, b5⟩
      · intro hn2
        obtain ⟨b1, b2, b3⟩ := (hk2 k).2 (fun hh => hn2 ⟨by omega, hh.2.1, hqe.mp hh.2.2⟩)
        exact ⟨b1.trans a1, b2.trans a2, b3.trans a3⟩

/-- A handle that this loopback issued for an index whose generation has moved on. -/
def ClosedBefore (lb : LB S B N M) (h : frame.RouteHandle) : Prop :=
  h.origin = lb.lanes.origin ∧
    ∃ e, lb.routes.val[h.index.val]? = some e ∧ h.generation.val < e.generation.val

/-- `retire_route`: an open route is closed for good (generation advances, queued frames are
discarded and wiped); retiring an already-closed route succeeds idempotently; unknown handles return
`NotFound`. -/
theorem retire_route_spec (lb : LB S B N M) (h : frame.RouteHandle) :
    ∃ r lb', loopback.Loopback.impl.retire_route lb h = ok (r, lb') ∧
      (ClosedBefore lb h → r = .Ok () ∧ lb' = lb) ∧
      (openRoute lb h ≠ none → h.generation ≠ loopback.LAST_GENERATION →
        r = .Ok () ∧ openRoute lb' h = none ∧ ClosedBefore lb' h ∧
          ∃ (i : Usize) (g : U32), i.val = h.index.val ∧ g.val = h.generation.val + 1 ∧
            EmptiedFrom 0 h { lb with routes := lb.routes.set i (closedEntry g) } lb') ∧
      (¬ ClosedBefore lb h → openRoute lb h = none → r = .Err (codeOf .NotFound) ∧ lb' = lb) := by
  unfold loopback.Loopback.impl.retire_route
  simp only [handle_origin_spec, table_origin_spec, handle_index_spec, handle_generation_spec,
    origin_ne_eq, bind_ok, lift, array_get_eq, cast_u32_usize,
    status.UStatusCode.impl.NOT_FOUND, status.UStatusCode.impl.INTERNAL, from_code_eq]
  by_cases ho : h.origin = lb.lanes.origin
  swap
  · have h1 : ¬ ClosedBefore lb h := fun hh => ho hh.1
    have h2 : openRoute lb h = none := by simp [openRoute, ho]
    exact ⟨.Err (codeOf .NotFound), lb, by simp [ho], fun hh => absurd hh h1,
      fun hh => absurd h2 hh, fun _ _ => ⟨rfl, rfl⟩⟩
  simp only [ho, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte]
  cases he : lb.routes.val[h.index.val]? with
  | none =>
    have h1 : ¬ ClosedBefore lb h := by rintro ⟨-, e, h2, -⟩; rw [he] at h2; cases h2
    have h2 : openRoute lb h = none := by simp [openRoute, he]
    exact ⟨.Err (codeOf .NotFound), lb, rfl, fun hh => absurd hh h1, fun hh => absurd h2 hh,
      fun _ _ => ⟨rfl, rfl⟩⟩
  | some e =>
    dsimp only
    by_cases hlt : h.generation < e.generation
    · have hlt' : h.generation.val < e.generation.val := by scalar_tac
      have h1 : ClosedBefore lb h := ⟨ho, e, he, hlt'⟩
      have h2 : openRoute lb h = none := by
        have : e.generation ≠ h.generation := by intro hh; rw [hh] at hlt'; omega
        simp [openRoute, he, this]
      exact ⟨.Ok (), lb, by simp only [hlt, ↓reduceIte], fun _ => ⟨rfl, rfl⟩,
        fun hh => absurd h2 hh, fun hh => absurd h1 hh⟩
    have hlt' : ¬ h.generation.val < e.generation.val := by scalar_tac
    have h1 : ¬ ClosedBefore lb h := by
      rintro ⟨-, e2, h2, h3⟩; rw [he] at h2; cases h2; exact hlt' h3
    simp only [hlt, ↓reduceIte]
    by_cases hgt : h.generation > e.generation
    · have h2 : openRoute lb h = none := by
        have : e.generation ≠ h.generation := by intro hh; rw [hh] at hgt; scalar_tac
        simp [openRoute, he, this]
      exact ⟨.Err (codeOf .NotFound), lb, by simp only [hgt, ↓reduceIte], fun hh => absurd hh h1,
        fun hh => absurd h2 hh, fun _ _ => ⟨rfl, rfl⟩⟩
    have hge : e.generation = h.generation := by
      apply UScalar.eq_of_val_eq; scalar_tac
    simp only [hgt, ↓reduceIte]
    cases ha : e.active with
    | false =>
      have h2 : openRoute lb h = none := by simp [openRoute, he, ha]
      exact ⟨.Err (codeOf .NotFound), lb, by simp, fun hh => absurd hh h1,
        fun hh => absurd h2 hh, fun _ _ => ⟨rfl, rfl⟩⟩
    | true =>
      have h2 : openRoute lb h = some e := by simp [openRoute, he, ho, ha, hge]
      simp only [↓reduceIte, hge]
      have hadd := U32.checked_add_bv_spec h.generation 1#u32
      cases hc : U32.checked_add h.generation 1#u32 with
      | none =>
        rw [hc] at hadd; simp only at hadd
        have hlast : h.generation = loopback.LAST_GENERATION := by
          apply UScalar.eq_of_val_eq; rw [last_generation_val]
          have := h.generation.hBounds; scalar_tac
        exact ⟨.Err (codeOf .Internal), lb, rfl, fun hh => absurd hh h1,
          fun _ hh => absurd hlast hh, fun _ hh => by rw [h2] at hh; cases hh⟩
      | some g2 =>
        rw [hc] at hadd
        obtain ⟨-, hg2, -⟩ := hadd
        have hg2' : g2.val = h.generation.val + 1 := by simpa using hg2
        have hib : h.index.val < lb.routes.val.length := getElem?_lt he
        have he_slice : (Array.to_slice lb.routes).val[h.index.val]? = some e := by
          simpa [Array.to_slice] using he
        obtain ⟨lb', hd, hem⟩ := retire_route_loop_spec h S.val 0#usize
          { lb with routes := lb.routes.set (UScalar.cast .Usize h.index) (closedEntry g2) }
          (by simp) (by simp)
        have hem0 : EmptiedFrom 0 h
            { lb with routes := lb.routes.set (UScalar.cast .Usize h.index) (closedEntry g2) } lb' := by
          simpa using hem
        have hent : lb'.routes.val[h.index.val]? = some (closedEntry g2) := by
          rw [hem0.1]; simp only [Array.set_val_eq, cast_u32_usize]
          exact List.getElem?_set_self hib
        have hor : h.origin = lb'.lanes.origin := by rw [hem0.2.1]; exact ho
        refine ⟨.Ok (), lb', ?_, fun hh => absurd hh h1, ?_, fun _ hh => by rw [h2] at hh; cases hh⟩
        · simp only [Array.to_slice_mut, core.slice.Slice.get_mut,
            core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
            uncurry_apply_pair, he_slice, route_entry_closed_spec, from_slice_set,
            bind_ok, hd]
        · intro _ _
          exact ⟨rfl, by simp [openRoute, ← hor, hent, closedEntry, freshEntry],
            ⟨hor, _, hent, by simp [closedEntry, hg2']⟩,
            _, g2, cast_u32_usize _, hg2', hem0⟩

end UpCoreTransport
