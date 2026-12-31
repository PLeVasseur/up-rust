-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Generic

/-!
# `up_core::loopback`: the reference transport

Each private step is given as an exact equation. The slot custody of every step is exactly one
`LeaseTable` transition of `lanes`, so the custody laws of `UpCoreTransport.Lease` hold for all three
transport cores.

* A slot is all zero when it is granted (`claim_spec`), and wiped again when it is given back.
* `writable` lends exactly the reserved bytes, and `readable` exactly the written ones.
* `Wf` is the invariant that every operation keeps. Under it, `slot_mut`, `view` and `lease_meta`
  never answer `Internal` for a live token.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

theorem loopback_align_val : loopback.LOOPBACK_ALIGN.val = 64 := by simp [loopback.LOOPBACK_ALIGN]
theorem last_generation_val : loopback.LAST_GENERATION.val = U32.max := by
  simp [loopback.LAST_GENERATION, U32.max, U32.numBits_def]

theorem status_eq (c : status.UCode) : loopback.status c = ok (codeOf c) := from_code_eq c

abbrev LB (S B N M : Usize) := loopback.Loopback S B N M

/-! ## Storing one element -/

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

/-- Metadata stored in slot `i` when writing `m` in place. -/
def writtenMeta (lb : LB S B N M) (i : Usize) (m : frame.FrameMeta N M) : frame.FrameMeta N M :=
  canonFrame (lb.metas.val.getD i.val (emptyFrame N M)) m

/-- Metadata storage after clearing slot `i`: clears `metas[i]` when `meta_present[i]` was true. -/
def clearedMetas (lb : LB S B N M) (i : Usize) : Std.Array (frame.FrameMeta N M) S :=
  if lb.meta_present.val[i.val]? = some true then
    lb.metas.set i (clearedFrame (lb.metas.val.getD i.val (emptyFrame N M)))
  else lb.metas

/-- Slot `i` with its bytes zeroed and its metadata dropped. -/
def wiped (lb : LB S B N M) (i : Usize) : LB S B N M :=
  { lb with
    slots := lb.slots.set i (zeroSlot B),
    metas := clearedMetas lb i,
    meta_present := lb.meta_present.set i false }

/-- Store a canonical frame in slot `i` and mark `meta_present[i] = true`. -/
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
  split_ifs <;> simp [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hk)]

theorem set_route_spec (lb : LB S B N M) (i : Usize) (e : loopback.RouteEntry) :
    loopback.Loopback.impl.set_route lb i e = ok { lb with routes := lb.routes.set i e } := by
  unfold loopback.Loopback.impl.set_route
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
  cases h : (Array.to_slice lb.routes).val[i.val]? with
  | none =>
    have h' : lb.routes.val[i.val]? = none := by simpa [Array.to_slice] using h
    simp only [uncurry_apply_pair, h]
    rw [from_slice_same, array_set_out _ _ _ h']
  | some x =>
    simp only [uncurry_apply_pair, h]
    rw [from_slice_set]

theorem set_meta_spec (lb : LB S B N M) (i : Usize) (m : frame.FrameMeta N M) :
    loopback.Loopback.impl.set_meta lb i m = ok (withMeta lb i (writtenMeta lb i m)) := by
  unfold loopback.Loopback.impl.set_meta
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  have hlen_m : (Array.to_slice lb.metas).val.length = S.val := by simp [Array.to_slice]
  have hlen_p : (Array.to_slice lb.meta_present).val.length = S.val := by simp [Array.to_slice]
  by_cases hi : i.val < S.val
  · have hm_lt : i.val < lb.metas.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < lb.meta_present.val.length := by rw [array_len]; exact hi
    have hm : (Array.to_slice lb.metas).val[i.val]? = some (lb.metas.val[i.val]'hm_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hm_lt]
    have hp : (Array.to_slice lb.meta_present).val[i.val]? =
        some (lb.meta_present.val[i.val]'hp_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hp_lt]
    have hgetd : lb.metas.val.getD i.val (emptyFrame N M) = lb.metas.val[i.val]'hm_lt :=
      List.getD_eq_getElem _ _ hm_lt
    rw [hm, hp]
    simp only [write_slot_spec, bind_ok, from_slice_set, withMeta, writtenMeta, hgetd]; rfl
  · have hm : (Array.to_slice lb.metas).val[i.val]? = none :=
      List.getElem?_eq_none (by rw [hlen_m]; omega)
    have hp : (Array.to_slice lb.meta_present).val[i.val]? = none :=
      List.getElem?_eq_none (by rw [hlen_p]; omega)
    have hm' : lb.metas.val[i.val]? = none := by simpa [Array.to_slice] using hm
    have hp' : lb.meta_present.val[i.val]? = none := by simpa [Array.to_slice] using hp
    rw [hm, hp]
    simp only [from_slice_same, withMeta, array_set_out _ _ _ hm', array_set_out _ _ _ hp']

theorem clear_meta_spec (lb : LB S B N M) (i : Usize) :
    loopback.Loopback.impl.clear_meta lb i =
      ok { lb with metas := clearedMetas lb i, meta_present := lb.meta_present.set i false } := by
  unfold loopback.Loopback.impl.clear_meta
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  have hlen_m : (Array.to_slice lb.metas).val.length = S.val := by simp [Array.to_slice]
  have hlen_p : (Array.to_slice lb.meta_present).val.length = S.val := by simp [Array.to_slice]
  by_cases hi : i.val < S.val
  · have hm_lt : i.val < lb.metas.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < lb.meta_present.val.length := by rw [array_len]; exact hi
    have hm : (Array.to_slice lb.metas).val[i.val]? = some (lb.metas.val[i.val]'hm_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hm_lt]
    have hp : (Array.to_slice lb.meta_present).val[i.val]? =
        some (lb.meta_present.val[i.val]'hp_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hp_lt]
    have hp' : lb.meta_present.val[i.val]? = some (lb.meta_present.val[i.val]'hp_lt) :=
      List.getElem?_eq_getElem hp_lt
    have hgetd : lb.metas.val.getD i.val (emptyFrame N M) = lb.metas.val[i.val]'hm_lt :=
      List.getD_eq_getElem _ _ hm_lt
    rw [hm, hp]
    cases hpf : lb.meta_present.val[i.val]'hp_lt with
    | true =>
      rw [hpf] at hp'
      simp only [frame_clear_spec, bind_ok, from_slice_set, clearedMetas, hp', hgetd, ↓reduceIte]
    | false =>
      rw [hpf] at hp'
      have hpsame : lb.meta_present.set i false = lb.meta_present := by
        apply Std.Array.ext
        rw [Array.set_val_eq]
        have hget : lb.meta_present.val[i.val]'hp_lt = false := hpf
        rw [← hget]; exact List.set_getElem_self hp_lt
      have hmsame : lb.metas.set i (lb.metas.val[i.val]'hm_lt) = lb.metas := by
        apply Std.Array.ext
        rw [Array.set_val_eq]; exact List.set_getElem_self hm_lt
      simp only [Bool.false_eq_true, ↓reduceIte, from_slice_set, clearedMetas, hp', hmsame, hpsame]; rfl
  · have hm : (Array.to_slice lb.metas).val[i.val]? = none :=
      List.getElem?_eq_none (by rw [hlen_m]; omega)
    have hp : (Array.to_slice lb.meta_present).val[i.val]? = none :=
      List.getElem?_eq_none (by rw [hlen_p]; omega)
    have hp' : lb.meta_present.val[i.val]? = none := by simpa [Array.to_slice] using hp
    rw [hm, hp]
    simp only [from_slice_same, clearedMetas, hp', reduceCtorEq, ↓reduceIte, array_set_out _ _ _ hp']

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
    simp only [uncurry_apply_pair, h, wipe_slice_spec, bind_ok]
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
  unfold loopback.Loopback.impl.wipe wiped
  simp only [wipe_bytes_spec, bind_ok, clear_meta_spec, clearedMetas]

/-! ## Construction and routes -/

/-- A route index that was never used (all-zero `.bss` representation). -/
def freshEntry : loopback.RouteEntry :=
  ⟨0#u32, false, .DirectTrustedSealed, .SendOnly, 0#u32, .Bounded, 0#u16, none, none⟩

theorem route_entry_empty_eq : loopback.RouteEntry.impl.EMPTY = freshEntry := by
  simp [loopback.RouteEntry.impl.EMPTY, freshEntry]

/-- A closed route entry at generation `g`. -/
def closedEntry (g : U32) : loopback.RouteEntry :=
  { freshEntry with generation := g }

theorem route_entry_closed_spec (g : U32) :
    loopback.RouteEntry.impl.closed g = ok (closedEntry g) := by
  simp [loopback.RouteEntry.impl.closed, route_entry_empty_eq, closedEntry]

/-- An open route entry at generation `g` carrying `st`, `fmt`, `src` and `dst`. -/
def openEntry (g : U32) (st : frame.RouteSetup) (fmt : frame.WireFormatId)
    (src dst : Option uri.UUri) : loopback.RouteEntry :=
  ⟨g, true, st.path, st.direction, st.max_payload_len, st.sizing, fmt, src, dst⟩

/-- A new loopback: a new lease table with this origin, zeroed slots, no metadata and no route. -/
theorem loopback_new_spec (S B N M : Usize) (o : frame.TransportOrigin) :
    ∃ lb : LB S B N M, loopback.Loopback.impl.new S B N M o = ok lb ∧
      lease.LeaseTable.impl.new S o = ok lb.lanes ∧
      lb.slots.val = List.replicate S.val (zeroSlot B) ∧
      lb.metas.val = List.replicate S.val (emptyFrame N M) ∧
      lb.meta_present.val = List.replicate S.val false ∧
      lb.routes.val = List.replicate S.val freshEntry := by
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
  let : Inhabited loopback.RouteEntry := ⟨freshEntry⟩
  obtain ⟨d, hd, hdp⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure_2.Insts.CoreOpsFunctionFnMutTupleUsizeRouteEntry S B N M) ()
    (fun _ v => v = freshEntry) (by
      intro i hi
      simp [loopback.Loopback.new.closure_2.Insts.CoreOpsFunctionFnMutTupleUsizeRouteEntry.call_mut,
        route_entry_empty_eq]))
  refine ⟨⟨t, s, a, Array.repeat S false, Array.repeat S false, d, 0#u16, 0#u16, 0#u32, 0#u32⟩,
    ?_, ht, ?_, ?_, by simp [Array.repeat], ?_⟩
  · simp only [ht, bind_ok, hs, ha, hd]
  · apply List.ext_getElem (by simp)
    intro k h1 h2
    have hk : k < S.val := by simpa [array_len] using h1
    have := hsp k hk
    simp only [List.getElem_replicate]
    rw [← this]
    simp [List.getElem?_eq_getElem h1]
  · apply List.ext_getElem (by simp)
    intro k h1 h2
    have hk : k < S.val := by simpa [array_len] using h1
    have := hap k hk
    simp only [List.getElem_replicate]
    rw [← this]
    simp [List.getElem?_eq_getElem h1]
  · apply List.ext_getElem (by simp)
    intro k h1 h2
    have hk : k < S.val := by simpa [array_len] using h1
    have := hdp k hk
    simp only [List.getElem_replicate]
    rw [← this]
    simp [List.getElem?_eq_getElem h1]

theorem loopback_origin_spec (lb : LB S B N M) :
    loopback.Loopback.impl.origin lb = ok lb.lanes.origin := rfl

/-- Every route entry at index `k ≥ i` is untouched (`active = false`, generation zero). -/
def RoutesPristineFrom {S : Usize} (a : Std.Array loopback.RouteEntry S) (i : Nat) : Prop :=
  ∀ (k : Nat) (e : loopback.RouteEntry), i ≤ k → a.val[k]? = some e →
    e.active = false ∧ e.generation = 0#u32

/-- A virgin `.bss` loopback: pristine lease table and every route untouched. -/
def LoopbackPristine (lb : LB S B N M) : Prop :=
  TablePristine lb.lanes ∧ RoutesPristineFrom lb.routes 0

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
    obtain ⟨b2, hb2, hp2⟩ := loopback_is_pristine_loop_spec lb.routes _ 0#usize rfl (by simp)
    refine ⟨b2, hb2, ?_⟩
    simp only [hp1.mp rfl, true_and]
    simpa using hp2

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
    exact ⟨.Err (codeOf .FailedPrecondition), lb, by simp [status_eq],
      fun hp' => absurd hp' hpr, fun _ => ⟨rfl, rfl⟩⟩

theorem loopback_empty_1_spec (B N M : Usize) :
    ∃ lb : LB 1#usize B N M, loopback.Loopback1MTUTOKEN_CAPTRACE_CAP.impl.EMPTY B N M = ok lb ∧
      LoopbackPristine lb ∧ lb.meta_present.val = [false] := by
  unfold loopback.Loopback1MTUTOKEN_CAPTRACE_CAP.impl.EMPTY
  obtain ⟨t, ht, ho, hs, hc, -⟩ := new_spec 1#usize 0#u32
  simp only [frame_empty_eq, lease_empty_const_spec, ht, bind_ok]
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, ?_⟩, rfl⟩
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
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, ?_⟩, rfl⟩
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
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, ?_⟩, rfl⟩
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
  refine ⟨_, rfl, ⟨⟨ho, hs, ?_⟩, ?_⟩, rfl⟩
  · intro k c _ hget
    rw [hc] at hget
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hget)
    subst this; exact ⟨rfl, rfl⟩
  · intro k e _ hget
    match k with
    | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 => cases hget; simp [loopback.RouteEntry.impl.EMPTY]
    | n + 8 => cases hget

theorem loopback_free_slots_spec (lb : LB S B N M) :
    ∃ r, loopback.Loopback.impl.free_slots lb = ok r ∧ r.val = freeCount lb.lanes.cells.val :=
  free_slots_spec lb.lanes

/-- The open route that a handle names: same origin, a known index and the current generation. -/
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
    origin_ne_eq, bind_ok, lift, array_get_eq, cast_u32_usize, status_eq]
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
    simp only [h, ↓reduceIte, lift, bind_ok, array_get_eq, hg]
    have hadd := Usize.checked_add_bv_spec i 1#usize
    cases hc : Usize.checked_add i 1#usize with
    | none => rw [hc] at hadd; simp only at hadd; scalar_tac
    | some j =>
      rw [hc] at hadd
      obtain ⟨_, hj, _⟩ := hadd
      have hj' : j.val = i.val + 1 := by simpa using hj
      by_cases hx : Closed x
      · refine ⟨some i, ?_, le_refl _, ⟨x, hg, hx⟩, fun k e hk hk2 => by omega⟩
        obtain ⟨h1, h2⟩ := hx
        simp [h1, h2]
      · obtain ⟨r, hr, hp⟩ := ih j (by omega) (by omega)
        refine ⟨r, ?_, ?_⟩
        · cases ha : x.active with
          | false =>
            have : x.generation = loopback.LAST_GENERATION := by
              by_contra hh; exact hx ⟨ha, hh⟩
            simp [this, hr]
          | true =>
            simp [hr]
        · have step : ∀ k e, i.val ≤ k → lb.routes.val[k]? = some e → (i.val + 1 ≤ k → ¬ Closed e) →
              ¬ Closed e := by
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

/-- Address checks are separate from send validation. In particular a wildcard
sink is allowed, but a source must be present and concrete. -/
def validEndpoints (source sink : Option uri.UUri) : Bool :=
  source.any (fun u => (UpCoreUri.absUUri u).wellFormed && decide (UpCoreUri.absUUri u).concrete) &&
  sink.all (fun u => (UpCoreUri.absUUri u).wellFormed)

theorem valid_endpoints_spec (source sink : Option uri.UUri) :
    loopback.valid_endpoints source sink = ok (validEndpoints source sink) := by
  cases source with
  | none => rfl
  | some u =>
    cases sink <;>
      simp only [loopback.valid_endpoints, validEndpoints, uuri_is_valid_eq, uuri_is_concrete_eq,
        Option.any, Option.all, bind_ok] <;>
      cases (UpCoreUri.absUUri u).wellFormed <;>
      cases (decide (UpCoreUri.absUUri u).concrete) <;> rfl

theorem route_is_open_spec (lb : LB S B N M) (i : Usize) :
    loopback.Loopback.impl.route_is_open lb i =
      ok (match lb.routes.val[i.val]? with | some e => e.active | none => false) := by
  unfold loopback.Loopback.impl.route_is_open
  simp only [lift, bind_ok, array_get_eq]
  cases lb.routes.val[i.val]? <;> rfl

theorem open_route_count_loop_unfold (lb : LB S B N M) (count : U16) (i : Usize) :
    loopback.Loopback.impl.open_route_count_loop lb count i =
      (do let r ← loopback.Loopback.impl.open_route_count_loop.body lb count i
          match r with
          | ControlFlow.cont (c1, j) => loopback.Loopback.impl.open_route_count_loop lb c1 j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.open_route_count_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨c1, j⟩ | x <;> rfl

theorem open_route_count_loop_spec (lb : LB S B N M) :
    ∀ (n : Nat) (i : Usize) (count : U16), S.val - i.val = n → i.val ≤ S.val →
      ∃ c, loopback.Loopback.impl.open_route_count_loop lb count i = ok c ∧
        c.val = min 65535 (count.val + (lb.routes.val.drop i.val).countP (·.active)) := by
  intro n
  induction n with
  | zero =>
    intro i count hn hle
    rw [open_route_count_loop_unfold]; unfold loopback.Loopback.impl.open_route_count_loop.body
    have hge : ¬ i < S := by scalar_tac
    have hdrop : lb.routes.val.drop i.val = [] := by
      rw [List.drop_eq_nil_iff, array_len]; omega
    refine ⟨count, by simp [hge], ?_⟩
    have hb := count.hBounds
    simp only [UScalarTy.U16_numBits_eq] at hb
    rw [hdrop]; simp; omega
  | succ n ih =>
    intro i count hn hle
    rw [open_route_count_loop_unfold]; unfold loopback.Loopback.impl.open_route_count_loop.body
    have hlt : i < S := by scalar_tac
    have hi : i.val < lb.routes.val.length := by rw [array_len]; omega
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    have hdrop : lb.routes.val.drop i.val = (lb.routes.val[i.val]'hi) :: lb.routes.val.drop (i.val + 1) :=
      List.drop_eq_getElem_cons hi
    rw [route_is_open_spec, List.getElem?_eq_getElem hi]
    cases ha : (lb.routes.val[i.val]'hi).active with
    | false =>
      obtain ⟨c, hc, hval⟩ := ih (core.num.Usize.wrapping_add i 1#usize) count (by rw [hw]; omega) (by rw [hw]; omega)
      refine ⟨c, by simp [hlt, ha, lift, hc], ?_⟩
      rw [hval, hw, hdrop, List.countP_cons, ha]; simp
    | true =>
      let c1 := core.num.U16.saturating_add count 1#u16
      have hc1 : c1.val = min 65535 (count.val + 1) := by
        change (BitVec.ofNat 16 (min (UScalar.max .U16) (count.val + (1#u16).val))).toNat =
          min 65535 (count.val + 1)
        rw [BitVec.toNat_ofNat]
        have h1 : UScalar.max .U16 = 65535 := by scalar_tac
        rw [h1, show (1#u16).val = 1 from rfl]; omega
      obtain ⟨c, hc, hval⟩ := ih (core.num.Usize.wrapping_add i 1#usize) c1 (by rw [hw]; omega) (by rw [hw]; omega)
      refine ⟨c, by simp [hlt, ha, c1, lift, hc], ?_⟩
      rw [hval, hc1, hw, hdrop, List.countP_cons, ha]; simp; omega

theorem open_route_count_spec (lb : LB S B N M) :
    ∃ c, loopback.Loopback.impl.open_route_count lb = ok c ∧
      c.val = min 65535 (lb.routes.val.countP (·.active)) := by
  unfold loopback.Loopback.impl.open_route_count
  obtain ⟨c, hc, hv⟩ := open_route_count_loop_spec lb S.val 0#usize 0#u16 (by simp) (by simp)
  exact ⟨c, hc, by simpa using hv⟩

theorem admit_route_parts_spec (lb : LB S B N M) (source sink : Option uri.UUri)
    (format : frame.WireFormatId) (st : frame.RouteSetup) :
    ∃ r lb', loopback.Loopback.impl.admit_route_parts lb source sink format st = ok (r, lb') ∧
      match r with
      | .Err e => lb' = lb ∧
          ((e = codeOf .InvalidArgument ∧ validEndpoints source sink = false) ∨
           (e = codeOf .FailedPrecondition ∧ 64 < st.align.val) ∨
           (e = codeOf .ResourceExhausted ∧ st.align.val ≤ 64 ∧
              (B.val < st.max_payload_len.val ∨
                ∀ (k : Nat) e, lb.routes.val[k]? = some e → ¬ Closed e)) ∨
           (e = codeOf .OutOfRange ∧ 4294967295 < S.val))
      | .Ok h => validEndpoints source sink = true ∧
          st.align.val ≤ 64 ∧ st.max_payload_len.val ≤ B.val ∧
          h.origin = lb.lanes.origin ∧ openRoute lb' h = some (openEntry h.generation st format source sink) ∧
          ∃ i : Usize, i.val = h.index.val ∧
            (∃ e, lb.routes.val[i.val]? = some e ∧ Closed e ∧ h.generation = e.generation) ∧
            ∃ pr, lb' = { lb with routes := lb.routes.set i (openEntry h.generation st format source sink),
                                  peak_routes := pr } := by
  unfold loopback.Loopback.impl.admit_route_parts
  simp only [valid_endpoints_spec, bind_ok]
  by_cases hend : validEndpoints source sink = true
  case neg => exact ⟨.Err (codeOf .InvalidArgument), lb, by simp [hend, status_eq], rfl,
      Or.inl ⟨rfl, Bool.eq_false_iff.mpr hend⟩⟩
  simp only [hend, ↓reduceIte, setup_align_spec, setup_max_payload_len_spec, bind_ok, lift]
  have hal := loopback_align_val
  have hcm := cast_u32_usize st.max_payload_len
  by_cases ha : st.align > loopback.LOOPBACK_ALIGN
  · exact ⟨.Err (codeOf .FailedPrecondition), lb, by simp [ha, status_eq], rfl,
      Or.inr (Or.inl ⟨rfl, by scalar_tac⟩)⟩
  have ha' : st.align.val ≤ 64 := by scalar_tac
  simp only [ha, ↓reduceIte]
  by_cases hm : UScalar.cast .Usize st.max_payload_len > B
  · exact ⟨.Err (codeOf .ResourceExhausted), lb, by simp [hm, status_eq], rfl,
      Or.inr (Or.inr (Or.inl ⟨rfl, ha', Or.inl (by scalar_tac)⟩))⟩
  have hm' : st.max_payload_len.val ≤ B.val := by scalar_tac
  simp only [hm, ↓reduceIte]
  obtain ⟨o, ho, hp⟩ := first_closed_route_spec lb
  simp only [ho, bind_ok]
  cases o with
  | none =>
    exact ⟨.Err (codeOf .ResourceExhausted), lb, by simp [status_eq], rfl,
      Or.inr (Or.inr (Or.inl ⟨rfl, ha', Or.inr (fun k e hk => hp k e (Nat.zero_le _) hk)⟩))⟩
  | some j =>
    obtain ⟨-, ⟨e, he, hcl⟩, -⟩ := hp
    have hjb : j.val < lb.routes.val.length := getElem?_lt he
    by_cases hbig : j > 4294967295#usize
    · refine ⟨.Err (codeOf .OutOfRange), lb, by simp [hbig, status_eq], rfl, Or.inr (Or.inr (Or.inr ⟨rfl, ?_⟩))⟩
      rw [array_len] at hjb; scalar_tac
    have hj' : j.val ≤ 4294967295 := by scalar_tac
    have hcast := cast_usize_u32 j hj'
    let lb1 : LB S B N M := { lb with routes := lb.routes.set j (openEntry e.generation st format source sink) }
    obtain ⟨oc, hoc, -⟩ := open_route_count_spec lb1
    let pr := if oc > lb.peak_routes then oc else lb.peak_routes
    refine ⟨.Ok ⟨lb.lanes.origin, UScalar.cast .U32 j, e.generation⟩,
      { lb with routes := lb.routes.set j (openEntry e.generation st format source sink),
                peak_routes := pr }, ?_, trivial, ha', hm', rfl,
      ?_, j, hcast.symm, ⟨e, he, hcl, rfl⟩, pr, rfl⟩
    · simp only [hbig, ↓reduceIte, array_get_eq, he, setup_path_spec, setup_direction_spec,
        setup_sizing_spec, set_route_spec, copy_uuri_eq, bind_ok]
      have hlb1 : ({ lb with routes := lb.routes.set j { e with active := true, path := st.path, direction := st.direction, max_payload_len := st.max_payload_len, sizing := st.sizing, format := format, source := source, sink := sink } } : LB S B N M) = lb1 := rfl
      rw [hlb1, hoc]
      simp only [table_origin_spec, handle_new_spec, bind_ok]
      by_cases hpr : oc > lb.peak_routes <;> simp [hpr, pr, openEntry]
    · simp [openRoute, openEntry, hcast, List.getElem?_set_self hjb]

/-- `admit_route` (`prepare_route` of all three cores). An invalid address is refused
with `InvalidArgument` before checking capacity. An alignment above 64 bytes is refused with
`FailedPrecondition`, and a payload above `MTU` bytes or a full route table with
`ResourceExhausted`; nothing changes. Otherwise the first closed index is opened at its current
generation, with the setup and the frame's wire format, and only the route table and peak route
counter change. -/
theorem admit_route_spec (lb : LB S B N M) (m : frame.FrameMeta N M) (st : frame.RouteSetup) :
    ∃ r lb', loopback.Loopback.impl.admit_route lb m st = ok (r, lb') ∧
      match r with
      | .Err e => lb' = lb ∧
          ((e = codeOf .InvalidArgument ∧ validEndpoints m.attributes.source m.attributes.sink = false) ∨
           (e = codeOf .FailedPrecondition ∧ 64 < st.align.val) ∨
           (e = codeOf .ResourceExhausted ∧ st.align.val ≤ 64 ∧
              (B.val < st.max_payload_len.val ∨
                ∀ (k : Nat) e, lb.routes.val[k]? = some e → ¬ Closed e)) ∨
           (e = codeOf .OutOfRange ∧ 4294967295 < S.val))
      | .Ok h => validEndpoints m.attributes.source m.attributes.sink = true ∧
          st.align.val ≤ 64 ∧ st.max_payload_len.val ≤ B.val ∧
          h.origin = lb.lanes.origin ∧ openRoute lb' h = some (openEntry h.generation st m.format m.attributes.source m.attributes.sink) ∧
          ∃ i : Usize, i.val = h.index.val ∧
            (∃ e, lb.routes.val[i.val]? = some e ∧ Closed e ∧ h.generation = e.generation) ∧
            ∃ pr, lb' = { lb with routes := lb.routes.set i (openEntry h.generation st m.format m.attributes.source m.attributes.sink),
                                  peak_routes := pr } := by
  unfold loopback.Loopback.impl.admit_route
  simp only [frame_attributes_spec, source_eq, sink_eq, frame_wire_format_spec, bind_ok]
  exact admit_route_parts_spec lb m.attributes.source m.attributes.sink m.format st

theorem address_ref_spec (a : Option uri.UUri) : loopback.address_ref a = ok a := by
  cases a <;> rfl

def Matches (e : loopback.RouteEntry) (m : frame.FrameMeta N M) : Prop :=
  e.format = m.format ∧ OptRel UUriSame e.source m.attributes.source ∧
    OptRel UUriSame e.sink m.attributes.sink

theorem matches_spec (e : loopback.RouteEntry) (m : frame.FrameMeta N M) :
    ∃ b, loopback.RouteEntry.impl.accepts_frame e m = ok b ∧ (b = true ↔ Matches e m) := by
  unfold loopback.RouteEntry.impl.accepts_frame Matches
  obtain ⟨s, hs, ps⟩ := same_uuri_spec e.source m.attributes.source
  obtain ⟨d, hd, pd⟩ := same_uuri_spec e.sink m.attributes.sink
  simp only [frame_wire_format_spec, wire_format_eq_spec, address_ref_spec, frame_attributes_spec,
    source_eq, sink_eq, hs, hd, bind_ok, ← ps, ← pd]
  by_cases h : e.format = m.format <;> cases s <;> simp [h]

theorem loopback_clear_all_loop_unfold
    (lt : lease.LeaseTable S) (a : Std.Array (loopback.Slot B) S)
    (a1 : Std.Array (frame.FrameMeta N M) S) (a2 a3 : Std.Array Bool S)
    (a4 : Std.Array loopback.RouteEntry S) (p1 p2 : U16) (p3 p4 : U32) (i : Usize) :
    loopback.Loopback.impl.clear_all_loop lt a a1 a2 a3 a4 p1 p2 p3 p4 i =
      (do let r ← loopback.Loopback.impl.clear_all_loop.body lt a a1 a2 a3 a4 p1 p2 p3 p4 i
          match r with
          | ControlFlow.cont (lt1, b, b1, b2, b3, b4, q1, q2, q3, q4, j) =>
              loopback.Loopback.impl.clear_all_loop lt1 b b1 b2 b3 b4 q1 q2 q3 q4 j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.clear_all_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨lt1, b, b1, b2, b3, b4, q1, q2, q3, q4, j⟩ | x <;> rfl

theorem loopback_clear_all_loop_spec :
    ∀ (n : Nat) (i : Usize)
      (lt : lease.LeaseTable S) (a : Std.Array (loopback.Slot B) S)
      (a1 : Std.Array (frame.FrameMeta N M) S) (a2 a3 : Std.Array Bool S)
      (a4 : Std.Array loopback.RouteEntry S) (p1 p2 : U16) (p3 p4 : U32),
      S.val - i.val = n → i.val ≤ S.val →
      ∃ lt' a' a1' a2' a3' a4',
        loopback.Loopback.impl.clear_all_loop lt a a1 a2 a3 a4 p1 p2 p3 p4 i =
          ok (lt', a', a1', a2', a3', a4') ∧
        lt' = lt ∧
        (∀ (k : Nat), k < i.val →
          a'.val[k]? = a.val[k]? ∧ a2'.val[k]? = a2.val[k]? ∧
          a3'.val[k]? = a3.val[k]? ∧ a4'.val[k]? = a4.val[k]?) ∧
        (∀ (k : Nat), i.val ≤ k → k < S.val →
          a'.val[k]? = some (zeroSlot B) ∧ a2'.val[k]? = some false ∧
          a3'.val[k]? = some false ∧
          ∃ e', a4'.val[k]? = some e' ∧ e'.active = false) := by
  intro n
  induction n with
  | zero =>
    intro i lt a a1 a2 a3 a4 p1 p2 p3 p4 hn hle
    rw [loopback_clear_all_loop_unfold]; unfold loopback.Loopback.impl.clear_all_loop.body
    have h : ¬ i < S := by scalar_tac
    exact ⟨lt, a, a1, a2, a3, a4, by simp [h], rfl,
      fun _ _ => ⟨rfl, rfl, rfl, rfl⟩, fun k hk1 hk2 => by omega⟩
  | succ n ih =>
    intro i lt a a1 a2 a3 a4 p1 p2 p3 p4 hn hle
    rw [loopback_clear_all_loop_unfold]
    have h : i < S := by scalar_tac
    have hi : i.val < S.val := by scalar_tac
    have ho_lt : i.val < a3.val.length := by rw [array_len]; exact hi
    have hr_lt : i.val < a4.val.length := by rw [array_len]; exact hi
    have hs_lt : i.val < a.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < a2.val.length := by rw [array_len]; exact hi
    have ho_get : (Array.to_slice a3).val[i.val]? = some (a3.val[i.val]'ho_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem ho_lt]
    have hr_get : (Array.to_slice a4).val[i.val]? = some (a4.val[i.val]'hr_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hr_lt]
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    let lb0 : LB S B N M := ⟨lt, a, a1, a2, a3, a4, p1, p2, p3, p4⟩
    let entry := a4.val[i.val]'hr_lt
    let nextEntry : loopback.RouteEntry :=
      if entry.active then
        closedEntry (match U32.checked_add entry.generation 1#u32 with
          | none => entry.generation | some g => g)
      else entry
    have hnext_inactive : nextEntry.active = false := by
      unfold nextEntry
      cases ha : entry.active with
      | true => simp [closedEntry, freshEntry]
      | false => simp [ha]
    let a4_1 := a4.set i nextEntry
    have hbody : loopback.Loopback.impl.clear_all_loop.body lt a a1 a2 a3 a4 p1 p2 p3 p4 i =
        ok (ControlFlow.cont (lt, a.set i (zeroSlot B), clearedMetas lb0 i, a2.set i false,
          a3.set i false, a4_1, p1, p2, p3, p4, core.num.Usize.wrapping_add i 1#usize)) := by
      unfold loopback.Loopback.impl.clear_all_loop.body
      simp only [h, ↓reduceIte, wipe_spec, wiped, lb0, bind_ok, lift, Array.to_slice_mut,
        core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq,
        uncurry_apply_pair, ho_get, hr_get, from_slice_set]
      cases ha : entry.active with
      | false =>
        simp only [entry] at ha
        simp only [ha, Bool.false_eq_true, ↓reduceIte, bind_ok, a4_1, nextEntry, entry]
      | true =>
        simp only [entry] at ha
        cases hadd : U32.checked_add (a4.val[i.val]'hr_lt).generation 1#u32 with
        | none =>
          simp only [ha, ↓reduceIte, hadd, route_entry_closed_spec, bind_ok,
            a4_1, nextEntry, entry]
        | some g =>
          simp only [ha, ↓reduceIte, hadd, route_entry_closed_spec, bind_ok,
            a4_1, nextEntry, entry]
    obtain ⟨lt', a', a1', a2', a3', a4', hrec, hlt', hprev, hge⟩ :=
      ih (core.num.Usize.wrapping_add i 1#usize) lt (a.set i (zeroSlot B))
        (clearedMetas lb0 i) (a2.set i false) (a3.set i false) a4_1 p1 p2 p3 p4
        (by rw [hw]; omega) (by rw [hw]; omega)
    refine ⟨lt', a', a1', a2', a3', a4', by rw [hbody, bind_ok]; exact hrec, hlt', ?_, ?_⟩
    · intro k hk
      obtain ⟨p1, p2, p3, p4⟩ := hprev k (by rw [hw]; omega)
      have hne : k ≠ i.val := by omega
      simp only [Array.set_val_eq, List.getElem?_set_ne (Ne.symm hne), a4_1] at p1 p2 p3 p4
      exact ⟨p1, p2, p3, p4⟩
    · intro k hk1 hk2
      by_cases hki : k = i.val
      · subst hki
        obtain ⟨p1, p2, p3, p4⟩ := hprev i.val (by rw [hw]; omega)
        simp only [Array.set_val_eq, List.getElem?_set_self hs_lt, List.getElem?_set_self hp_lt,
          List.getElem?_set_self ho_lt, List.getElem?_set_self hr_lt, a4_1] at p1 p2 p3 p4
        exact ⟨p1, p2, p3, nextEntry, p4, hnext_inactive⟩
      · exact hge k (by rw [hw]; omega) hk2

/-- `Loopback::clear_all` recycles all leases, zeroes every slot and metadata buffer, clears
all metadata/owned flags, closes every active route, and zeroes all diagnostic counters. -/
theorem loopback_clear_all_spec (lb : LB S B N M) :
    ∃ lb', loopback.Loopback.impl.clear_all lb = ok lb' ∧
      lb'.lanes.origin = lb.lanes.origin ∧ lb'.lanes.next_sequence = lb.lanes.next_sequence ∧
      (∀ (k : Nat) c, lb.lanes.cells.val[k]? = some c →
        ∃ c', lb'.lanes.cells.val[k]? = some c' ∧ Recycled c c') ∧
      (∀ (k : Nat), k < S.val → lb'.slots.val[k]? = some (zeroSlot B)) ∧
      (∀ (k : Nat), slotMeta lb' k = none) ∧
      (∀ (k : Nat), k < S.val → lb'.owned_present.val[k]? = some false) ∧
      (∀ (k : Nat) e, lb'.routes.val[k]? = some e → e.active = false) ∧
      lb'.peak_in_use = 0#u16 ∧ lb'.peak_routes = 0#u16 ∧
      lb'.reserve_exhausted = 0#u32 ∧ lb'.frames_discarded = 0#u32 := by
  unfold loopback.Loopback.impl.clear_all
  obtain ⟨lt, hlt, horig, hseq, hcells⟩ := lease_clear_all_spec lb.lanes
  obtain ⟨lt', a', a1', a2', a3', a4', hloop, rfl, -, hge⟩ :=
    loopback_clear_all_loop_spec S.val 0#usize lt lb.slots lb.metas lb.meta_present
      lb.owned_present lb.routes lb.peak_in_use lb.peak_routes lb.reserve_exhausted
      lb.frames_discarded (by simp) (by simp)
  refine ⟨⟨lt', a', a1', a2', a3', a4', 0#u16, 0#u16, 0#u32, 0#u32⟩, by simp [hlt, hloop],
    horig, hseq, hcells,
    fun k hk => (hge k (Nat.zero_le _) hk).1, ?_,
    fun k hk => (hge k (Nat.zero_le _) hk).2.2.1, ?_, rfl, rfl, rfl, rfl⟩
  · intro k
    unfold slotMeta
    by_cases hk : k < S.val
    · rw [(hge k (Nat.zero_le _) hk).2.1]
    · have hlen : a2'.val.length ≤ k := by rw [array_len]; omega
      rw [List.getElem?_eq_none hlen]
  · intro k e he
    have hk : k < S.val := by have := getElem?_lt he; rwa [array_len] at this
    obtain ⟨e', he', ha⟩ := (hge k (Nat.zero_le _) hk).2.2.2
    rw [he] at he'; cases he'; exact ha

end UpCoreTransport
