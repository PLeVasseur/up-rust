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

/-- Slot `i` with its bytes zeroed and its metadata dropped. -/
def wiped (lb : LB S B N M) (i : Usize) : LB S B N M :=
  { lb with slots := lb.slots.set i (zeroSlot B), metas := lb.metas.set i none }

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

theorem set_meta_spec (lb : LB S B N M) (i : Usize) (e : Option (frame.FrameMeta N M)) :
    loopback.Loopback.impl.set_meta lb i e =
      ok { lb with metas := lb.metas.set i (e.map canonFrame) } := by
  unfold loopback.Loopback.impl.set_meta
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
  cases h : (Array.to_slice lb.metas).val[i.val]? with
  | none =>
    have h' : lb.metas.val[i.val]? = none := by simpa [Array.to_slice] using h
    simp only [uncurry_apply_pair, h]
    rw [from_slice_same, array_set_out _ _ _ h']
  | some x =>
    simp only [uncurry_apply_pair, h]
    cases e with
    | none =>
      cases x with
      | none =>
        simp only [Option.map_none, from_slice_set]
      | some existing =>
        obtain ⟨em, hem, -⟩ := frame_empty_raw_spec N M
        simp only [Option.map_none, frame_clear_spec, hem, bind_ok, from_slice_set]
    | some metadata =>
      simp only [Option.map_some, write_slot_spec, bind_ok, from_slice_set]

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
    simp only [uncurry_apply_pair, h, slice_fill_u8_eq, core.hint.black_box,
      core.sync.atomic.compiler_fence, bind_ok]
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
  simp only [wipe_bytes_spec, bind_ok, set_meta_spec, Option.map_none]

/-! ## Construction and routes -/

/-- A route index that was never used. -/
def freshEntry : loopback.RouteEntry := ⟨0#u32, none⟩

/-- A new loopback: a new lease table with this origin, zeroed slots, no metadata and no route. -/
theorem loopback_new_spec (S B N M : Usize) (o : frame.TransportOrigin) :
    ∃ lb : LB S B N M, loopback.Loopback.impl.new S B N M o = ok lb ∧
      lease.LeaseTable.impl.new S o = ok lb.lanes ∧
      lb.slots.val = List.replicate S.val (zeroSlot B) ∧
      lb.metas.val = List.replicate S.val none ∧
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
  obtain ⟨a, ha, hap⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure_1.Insts.CoreOpsFunctionFnMutTupleUsizeOptionFrameMeta S B N M) ()
    (fun _ v => v = none) (by
      intro i hi
      simp [loopback.Loopback.new.closure_1.Insts.CoreOpsFunctionFnMutTupleUsizeOptionFrameMeta.call_mut]))
  let : Inhabited loopback.RouteEntry := ⟨freshEntry⟩
  obtain ⟨d, hd, hdp⟩ := ok_of_spec (core.array.from_fn.spec_stateless_getElem! S
    (loopback.Loopback.new.closure_2.Insts.CoreOpsFunctionFnMutTupleUsizeRouteEntry S B N M) ()
    (fun _ v => v = freshEntry) (by
      intro i hi
      simp [loopback.Loopback.new.closure_2.Insts.CoreOpsFunctionFnMutTupleUsizeRouteEntry.call_mut, freshEntry]))
  refine ⟨⟨t, s, a, Array.repeat S false, d⟩, ?_, ht, ?_, ?_, ?_⟩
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

theorem loopback_free_slots_spec (lb : LB S B N M) :
    ∃ r, loopback.Loopback.impl.free_slots lb = ok r ∧ r.val = freeCount lb.lanes.cells.val :=
  free_slots_spec lb.lanes

/-- The open route that a handle names: same origin, a known index and the current generation. -/
def openRoute (lb : LB S B N M) (h : frame.RouteHandle) : Option loopback.Route :=
  if h.origin = lb.lanes.origin then
    match lb.routes.val[h.index.val]? with
    | some e => if e.generation = h.generation then e.admitted else none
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
      rcases e with ⟨g, _ | x⟩
      · by_cases hg : g = h.generation <;> simp [hg]
      · by_cases hg : g = h.generation <;> simp [hg]
  · simp [ho]

/-- An index that can be opened: closed, and with a generation left. -/
def Closed (e : loopback.RouteEntry) : Prop :=
  e.admitted = none ∧ e.generation ≠ loopback.LAST_GENERATION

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
        rcases x with ⟨g, a⟩
        obtain ⟨h1, h2⟩ := hx
        simp only at h1 h2; subst h1
        simp [core.option.Option.is_none, h2]
      · obtain ⟨r, hr, hp⟩ := ih j (by omega) (by omega)
        refine ⟨r, ?_, ?_⟩
        · rcases x with ⟨g, _ | a⟩
          · have : g = loopback.LAST_GENERATION := by
              by_contra hh; exact hx ⟨rfl, hh⟩
            simp [core.option.Option.is_none, this, hr]
          · simp [core.option.Option.is_none, hr]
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

/-- `admit_route` (`prepare_route` of all three cores). An invalid address is refused
with `InvalidArgument` before checking capacity. An alignment above 64 bytes is refused with
`FailedPrecondition`, and a payload above `MTU` bytes or a full route table with
`ResourceExhausted`; nothing changes. Otherwise the first closed index is opened at its current
generation, with the setup and the frame's wire format, and only the route table changes. -/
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
          h.origin = lb.lanes.origin ∧ openRoute lb' h = some ⟨st, m.format, m.attributes.source, m.attributes.sink⟩ ∧
          ∃ i : Usize, i.val = h.index.val ∧
            (∃ e, lb.routes.val[i.val]? = some e ∧ Closed e ∧ h.generation = e.generation) ∧
            lb' = { lb with routes := lb.routes.set i ⟨h.generation, some ⟨st, m.format, m.attributes.source, m.attributes.sink⟩⟩ } := by
  unfold loopback.Loopback.impl.admit_route
  simp only [frame_attributes_spec, source_eq, sink_eq, valid_endpoints_spec, bind_ok]
  by_cases hend : validEndpoints m.attributes.source m.attributes.sink = true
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
    refine ⟨.Ok ⟨lb.lanes.origin, UScalar.cast .U32 j, e.generation⟩,
      { lb with routes := lb.routes.set j ⟨e.generation, some ⟨st, m.format, m.attributes.source, m.attributes.sink⟩⟩ }, ?_, trivial, ha', hm', rfl,
      ?_, j, hcast.symm, ⟨e, he, hcl, rfl⟩, rfl⟩
    · simp [hbig, he, frame_wire_format_spec, set_route_spec, table_origin_spec,
        handle_new_spec, copy_uuri_eq]
    · simp [openRoute, hcast, List.getElem?_set_self hjb]

theorem address_ref_spec (a : Option uri.UUri) : loopback.address_ref a = ok a := by
  cases a <;> rfl

def Matches (e : loopback.Route) (m : frame.FrameMeta N M) : Prop :=
  e.format = m.format ∧ OptRel UUriSame e.source m.attributes.source ∧
    OptRel UUriSame e.sink m.attributes.sink

theorem matches_spec (e : loopback.Route) (m : frame.FrameMeta N M) :
    ∃ b, loopback.Route.impl.matches e m = ok b ∧ (b = true ↔ Matches e m) := by
  unfold loopback.Route.impl.matches Matches
  obtain ⟨s, hs, ps⟩ := same_uuri_spec e.source m.attributes.source
  obtain ⟨d, hd, pd⟩ := same_uuri_spec e.sink m.attributes.sink
  simp only [frame_wire_format_spec, wire_format_eq_spec, address_ref_spec, frame_attributes_spec,
    source_eq, sink_eq, hs, hd, bind_ok, ← ps, ← pd]
  by_cases h : e.format = m.format <;> cases s <;> simp [h]

end UpCoreTransport
