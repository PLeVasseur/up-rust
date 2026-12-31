-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.LoopbackSlots

/-!
# `up_core::loopback`: closing routes, handoffs and the three transport cores

The trait implementations are the private steps, and `loopback_zc_total` instantiates the generic
laws of `UpCoreTransport.Generic` for the loopback.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

variable {S B N M : Usize}

/-! ## Closing a route -/

/-- Slot `k` is the same in both states. -/
def SameAt (lb lb' : LB S B N M) (k : Nat) : Prop :=
  lb'.lanes.cells.val[k]? = lb.lanes.cells.val[k]? ∧ lb'.slots.val[k]? = lb.slots.val[k]? ∧
    slotMeta lb' k = slotMeta lb k

/-- A frame waits in slot `k` on route `h`. -/
def QueuedAt (lb : LB S B N M) (h : frame.RouteHandle) (k : Nat) : Prop :=
  ∃ c, lb.lanes.cells.val[k]? = some c ∧ c.state = .Ready ∧ c.route = h

/-- The frame in slot `k` was dropped: the slot is recycled, zeroed and without metadata. -/
def DroppedAt (lb lb' : LB S B N M) (k : Nat) : Prop :=
  ∃ c c', lb.lanes.cells.val[k]? = some c ∧ Recycled c c' ∧ lb'.lanes.cells.val[k]? = some c' ∧
    lb'.slots.val[k]? = some (zeroSlot B) ∧ slotMeta lb' k = none

/-- Every frame queued on `h` at index `i` or later was dropped, and nothing else changed. Slots
beyond the 32-bit index range are never reserved, so no frame waits there. -/
def EmptiedFrom (i : Nat) (h : frame.RouteHandle) (lb lb' : LB S B N M) : Prop :=
  lb'.routes = lb.routes ∧ lb'.lanes.origin = lb.lanes.origin ∧
    lb'.lanes.next_sequence = lb.lanes.next_sequence ∧
    ∀ k, ((i ≤ k ∧ k ≤ 4294967295 ∧ QueuedAt lb h k) → DroppedAt lb lb' k) ∧
      (¬ (i ≤ k ∧ k ≤ 4294967295 ∧ QueuedAt lb h k) → SameAt lb lb' k)

theorem discard_queued_loop_unfold (lb : LB S B N M) (h : frame.RouteHandle) (i : Usize) :
    loopback.Loopback.impl.discard_queued_loop lb h i =
      (do let r ← loopback.Loopback.impl.discard_queued_loop.body h lb i
          match r with
          | ControlFlow.cont (l, j) => loopback.Loopback.impl.discard_queued_loop l h j
          | ControlFlow.done x => ok x) := by
  rw [loopback.Loopback.impl.discard_queued_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨l, j⟩ | x <;> rfl

/-- One step of the loop changes slot `i` only. -/
theorem discard_step (lb : LB S B N M) (h : frame.RouteHandle) (i : Usize) (hi : i.val < S.val) :
    ∃ lb1, loopback.Loopback.impl.discard_queued_loop.body h lb i =
        ok (ControlFlow.cont (lb1, core.num.Usize.wrapping_add i 1#usize)) ∧
      lb1.routes = lb.routes ∧ lb1.lanes.origin = lb.lanes.origin ∧
      lb1.lanes.next_sequence = lb.lanes.next_sequence ∧
      (∀ k, k ≠ i.val → SameAt lb lb1 k) ∧
      ((i.val ≤ 4294967295 ∧ QueuedAt lb h i.val) → DroppedAt lb lb1 i.val) ∧
      (¬ (i.val ≤ 4294967295 ∧ QueuedAt lb h i.val) → SameAt lb lb1 i.val) := by
  unfold loopback.Loopback.impl.discard_queued_loop.body
  have hi' : i < S := by scalar_tac
  have refl : ∀ k, SameAt lb lb k := fun k => ⟨rfl, rfl, rfl⟩
  simp only [hi', ↓reduceIte]
  by_cases hb : i ≤ 4294967295#usize
  · have hb' : i.val ≤ 4294967295 := by scalar_tac
    have hcast := cast_usize_u32 i hb'
    obtain ⟨r, lt, hd, hseq, horig, hp⟩ := discard_spec lb.lanes (UScalar.cast .U32 i) h
    rw [hcast] at hp
    have hcl : i.val < lb.lanes.cells.val.length := by rw [array_len]; exact hi
    have hsl : i.val < lb.slots.val.length := by rw [array_len]; exact hi
    have hml : i.val < lb.metas.val.length := by rw [array_len]; exact hi
    have hg : lb.lanes.cells.val[i.val]? = some (lb.lanes.cells.val[i.val]'hcl) :=
      List.getElem?_eq_getElem hcl
    generalize lb.lanes.cells.val[i.val]'hcl = c at hg
    rw [hg] at hp; dsimp only at hp
    simp only [hb, ↓reduceIte, lift, bind_ok, hd, uncurry_apply_pair]
    by_cases hq : c.state = .Ready ∧ c.route = h
    · rw [ite_eq_left hq] at hp
      obtain ⟨rfl, c', hrc, hcells⟩ := hp
      refine ⟨wiped { lb with lanes := lt, frames_discarded := core.num.U32.saturating_add lb.frames_discarded 1#u32 } i,
        by simp only [↓reduceIte, wipe_spec, bind_ok], rfl,
        horig, hseq, ?_, ?_, ?_⟩
      · intro k hk
        refine ⟨?_, ?_, ?_⟩
        · simp only [wiped, hcells]; exact List.getElem?_set_ne (Ne.symm hk)
        · simp only [wiped, Array.set_val_eq]; exact List.getElem?_set_ne (Ne.symm hk)
        · exact slotMeta_wiped_ne hk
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
  · have hb' : ¬ i.val ≤ 4294967295 := by scalar_tac
    simp only [hb, ↓reduceIte, bind_ok, lift]
    exact ⟨lb, rfl, rfl, rfl, rfl, fun k _ => refl k, fun hh => absurd hh.1 hb', fun _ => refl _⟩

theorem discard_queued_loop_spec (h : frame.RouteHandle) :
    ∀ (n : Nat) (i : Usize) (lb : LB S B N M), S.val - i.val = n → i.val ≤ S.val →
      ∃ lb', loopback.Loopback.impl.discard_queued_loop lb h i = ok lb' ∧ EmptiedFrom i.val h lb lb' := by
  intro n
  induction n with
  | zero =>
    intro i lb hn hle
    rw [discard_queued_loop_unfold]
    unfold loopback.Loopback.impl.discard_queued_loop.body
    have hi : ¬ i < S := by scalar_tac
    refine ⟨lb, by simp only [hi, ↓reduceIte, bind_ok], rfl, rfl, rfl, ?_⟩
    intro k
    refine ⟨?_, fun _ => ⟨rfl, rfl, rfl⟩⟩
    rintro ⟨hk, -, c, hc, -⟩
    have := getElem?_lt hc; rw [array_len] at this; omega
  | succ n ih =>
    intro i lb hn hle
    rw [discard_queued_loop_unfold]
    obtain ⟨lb1, h1, hr, ho, hs, hoth, hq, hnq⟩ := discard_step lb h i (by omega)
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    obtain ⟨lb', h2, hr2, ho2, hs2, hk2⟩ := ih (core.num.Usize.wrapping_add i 1#usize) lb1 (by omega) (by omega)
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

/-- `discard_queued` drops exactly the frames queued on the route. Reservations and loans stay. -/
theorem discard_queued_spec (lb : LB S B N M) (h : frame.RouteHandle) :
    ∃ lb', loopback.Loopback.impl.discard_queued lb h = ok lb' ∧ EmptiedFrom 0 h lb lb' := by
  obtain ⟨lb', h1, h2⟩ := discard_queued_loop_spec h _ 0#usize lb rfl (by simp)
  exact ⟨lb', h1, by simpa using h2⟩

/-- A handle that this loopback issued for an index whose generation has moved on. -/
def ClosedBefore (lb : LB S B N M) (h : frame.RouteHandle) : Prop :=
  h.origin = lb.lanes.origin ∧
    ∃ e, lb.routes.val[h.index.val]? = some e ∧ h.generation.val < e.generation.val

/-- `retire_route` (`close_route`). An open route is closed for good: its index moves to the next
generation, so the handle never opens again, and its queued frames are dropped. Closing again
changes nothing and succeeds. Any other handle is `NotFound`. (`Internal` needs a route at the last
generation, which `admit_route` never opens.) -/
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
    origin_ne_eq, bind_ok, lift, array_get_eq, cast_u32_usize, status_eq]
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
        obtain ⟨lb', hd, hem⟩ := discard_queued_spec
          { lb with routes := lb.routes.set (UScalar.cast .Usize h.index) (closedEntry g2) } h
        have hent : lb'.routes.val[h.index.val]? = some (closedEntry g2) := by
          rw [hem.1]; simp only [Array.set_val_eq, cast_u32_usize]
          exact List.getElem?_set_self hib
        have hor : h.origin = lb'.lanes.origin := by rw [hem.2.1]; exact ho
        refine ⟨.Ok (), lb', by
          simp only [route_entry_closed_spec, set_route_spec, bind_ok]; rw [hd]; simp, fun hh => absurd hh h1, ?_,
          fun _ hh => by rw [h2] at hh; cases hh⟩
        intro _ _
        have hne : g2 ≠ h.generation := by intro hh; rw [hh] at hg2'; omega
        exact ⟨rfl, by simp [openRoute, ← hor, hent, closedEntry, freshEntry],
          ⟨hor, _, hent, by simp [closedEntry, hg2']⟩,
          _, g2, cast_u32_usize _, hg2', hem⟩

/-! ## Owned handoff -/

/-- What `accepts` checks before a handoff touches the slot. -/
def Acceptable (e : loopback.RouteEntry) (cap : U32) (m : frame.FrameMeta N M) (p : Option (Slice U8)) :
    Prop :=
  (∀ l, m.payload_len = some l → Admits e.sizing (some cap) (some l)) ∧
    Matches e m ∧ Describes m p ∧ SendOK m

theorem accepts_spec (lb : LB S B N M) (h : frame.RouteHandle) (cap : U32) (m : frame.FrameMeta N M)
    (p : Option (Slice U8)) :
    ∃ r, loopback.Loopback.impl.accepts lb h cap m p = ok r ∧
      match openRoute lb h with
      | none => r = .Err (codeOf .NotFound)
      | some e => (Acceptable e cap m p → r = .Ok ()) ∧
          (¬ Acceptable e cap m p → r = .Err (codeOf .InvalidArgument)) := by
  unfold loopback.Loopback.impl.accepts
  rw [route_spec, bind_ok]
  cases openRoute lb h with
  | none => exact ⟨_, rfl, rfl⟩
  | some e =>
    simp only [frame_payload_len_spec, bind_ok, status_eq]
    obtain ⟨b,hm,hmi⟩ := matches_spec e m
    obtain ⟨d, hd, hdi⟩ := describes_spec m p
    unfold Acceptable
    have key : ∀ fits : Bool, (fits = true ↔ ∀ l, m.payload_len = some l → Admits e.sizing (some cap) (some l)) →
        ∃ r, (if fits = true then
            if b = true then do
              let b1 ← frame.FrameMeta.impl.describes m p
              if b1 = true then frame.FrameMeta.impl.validate_for_send m
              else ok (core.result.Result.Err (codeOf .InvalidArgument))
            else ok (core.result.Result.Err (codeOf .InvalidArgument))
          else ok (core.result.Result.Err (codeOf .InvalidArgument))) = ok r ∧
          (((∀ l, m.payload_len = some l → Admits e.sizing (some cap) (some l)) ∧
            Matches e m ∧ Describes m p ∧ SendOK m) → r = .Ok ()) ∧
          (¬ ((∀ l, m.payload_len = some l → Admits e.sizing (some cap) (some l)) ∧
            Matches e m ∧ Describes m p ∧ SendOK m) → r = .Err (codeOf .InvalidArgument)) := by
      intro fits hf
      rw [← hf, ← hdi, ← hmi]
      cases fits <;> cases b <;> cases d <;> by_cases hv : SendOK m <;> simp [hd, validate_for_send_spec,hv]
    cases hl : m.payload_len with
    | none =>
      have := key true (by simp [hl])
      rw [hl] at this
      simpa only [hm,bind_ok, uncurry_apply_pair, ↓reduceIte] using this
    | some l =>
      obtain ⟨b, hb, hbi⟩ := admits_total e.sizing (some cap) (some l)
      have := key b (by rw [hbi, hl]; simp)
      rw [hl] at this
      simpa only [hm,hb, bind_ok, uncurry_apply_pair] using this

/-- `fill` copies a payload to the front of a live reservation's bytes. It fails, with nothing
changed, only when the reservation is not live. Only slot bytes change. -/
theorem fill_spec (lb : LB S B N M) (res : lease.TxReservation) (p : Option (Slice U8)) :
    ∃ b lb', loopback.Loopback.impl.fill lb res p = ok (b, lb') ∧
      lb'.lanes = lb.lanes ∧ lb'.metas = lb.metas ∧ lb'.meta_present = lb.meta_present ∧
      lb'.routes = lb.routes ∧
      (p = none → b = true ∧ lb' = lb) ∧
      ∀ bytes c slot, p = some bytes →
        liveTx lb.lanes res = some c →
        lb.slots.val[res.slot.val]? = some slot → c.capacity.val ≤ B.val →
        bytes.val.length ≤ c.capacity.val →
          b = true ∧ ∃ slot', lb'.slots.val = lb.slots.val.set res.slot.val slot' ∧
            slot'.bytes.val = bytes.val ++ slot.bytes.val.drop bytes.val.length := by
  unfold loopback.Loopback.impl.fill
  cases p with
  | none =>
    exact ⟨true, lb, rfl, rfl, rfl, rfl, rfl, fun _ => ⟨rfl, rfl⟩, fun _ _ _ h => by cases h⟩
  | some bytes =>
    obtain ⟨sr, back, hw, hb, hp⟩ := writable_spec lb res
    simp only [hw, bind_ok, uncurry_apply_pair]
    cases sr with
    | Err e =>
      obtain ⟨h1, h2, h2p, h3⟩ := hb (.Err e)
      refine ⟨false, back (.Err e), rfl, h1, h2, h2p, h3, (fun h => by cases h), ?_⟩
      intro bs c slot _ hl hs hc _
      rw [hl] at hp
      obtain ⟨b, hh, -⟩ := hp slot hs hc; cases hh
    | Ok s =>
      obtain ⟨⟨cb, s'⟩, hc, hcp⟩ := copy_into_spec s 0#usize bytes
      obtain ⟨h1, h2, h2p, h3⟩ := hb (.Ok s')
      refine ⟨cb, back (.Ok s'), by simp only [hc, bind_ok, uncurry_apply_pair], h1, h2, h2p, h3,
        (fun h => by cases h), ?_⟩
      intro bs c slot hbs hl hs hcap hfit
      cases hbs
      rw [hl] at hp
      obtain ⟨b, hh, hbv, hbk⟩ := hp slot hs hcap
      cases hh
      have hsl : slot.bytes.val.length = B.val := array_len _
      have hslen : s.val.length = c.capacity.val := by rw [hbv, List.length_take]; omega
      simp only [show (0#usize).val = 0 from rfl, Nat.zero_add] at hcp
      rw [ite_eq_left (by omega)] at hcp
      obtain ⟨rfl, hs'⟩ := hcp
      have hov : s'.val = bytes.val ++ s.val.drop bytes.val.length := by
        rw [hs']; simp [overwrite]
      have hs'len : s'.val.length = c.capacity.val := by
        rw [hs', overwrite_length _ _ _ (by omega), hslen]
      obtain ⟨slot', hsets, hsb⟩ := hbk s' hs'len
      refine ⟨rfl, slot', hsets, ?_⟩
      rw [hsb, hov, hbv, List.append_assoc]
      congr 1
      rw [List.drop_take]
      have := List.take_append_drop (c.capacity.val - bytes.val.length) (slot.bytes.val.drop bytes.val.length)
      rwa [List.drop_drop, Nat.add_sub_cancel' hfit] at this

theorem kept_spec (e : status.UStatusCode) (res : lease.TxReservation) :
    loopback.kept e res = ok ⟨refusalStatus e, .NotExposed, some res⟩ :=
  handoff_not_exposed_spec e (some res)

/-- An occupied metadata slot is a loan, even when the header or length happens to match. -/
def ownedCheck (lb : LB S B N M) (i : Nat) (present : Bool) :
    core.result.Result Unit status.UStatusCode :=
  match lb.meta_present.val[i]? with
  | some false =>
    match lb.owned_present.val[i]? with
    | none => .Err (codeOf .Internal)
    | some expected => if expected = present then .Ok () else .Err (codeOf .InvalidArgument)
  | _ => .Err (codeOf .FailedPrecondition)

theorem check_owned_spec (lb : LB S B N M) (i : Usize) (present : Bool) :
    loopback.Loopback.impl.check_owned lb i present = ok (ownedCheck lb i.val present) := by
  unfold loopback.Loopback.impl.check_owned ownedCheck
  simp only [lift,array_get_eq,bind_ok,status_eq]
  cases lb.meta_present.val[i.val]? with
  | none => rfl
  | some b =>
    cases b with
    | true => rfl
    | false =>
      cases lb.owned_present.val[i.val]? with
      | none => rfl
      | some e => by_cases he : e = present <;> simp [he]

/-- `hand_off` (`handoff` of the owned core). A refusal before the slot is written returns the
caller's reservation and changes nothing. Otherwise the payload and the metadata are stored, and
`publish` commits the described length. A refusal of that commit says that the reservation was
consumed. No refusal exposes the frame. -/
theorem hand_off_spec (lb : LB S B N M) (res : lease.TxReservation) (m : frame.FrameMeta N M)
    (p : Option (Slice U8)) :
    ∃ r, loopback.Loopback.impl.hand_off lb res m p = ok r ∧
      match liveTx lb.lanes res with
      | none => r = (.Err ⟨codeOf .FailedPrecondition, .NotExposed, some res⟩, lb)
      | some c =>
        match ownedCheck lb res.slot.val p.isSome with
        | .Err e => r = (.Err ⟨refusalStatus e, .NotExposed, some res⟩, lb)
        | .Ok _ => ∃ a, loopback.Loopback.impl.accepts lb c.route c.capacity m p = ok a ∧
          match a with
          | .Err e => r = (.Err ⟨refusalStatus e, .NotExposed, some res⟩, lb)
          | .Ok _ => ∃ s b lb1, SameFrame s m ∧ SendOK s ∧
            loopback.Loopback.impl.fill lb res p = ok (b, lb1) ∧
            if b = true then ∃ q lb2, loopback.Loopback.impl.publish
                  (withMeta lb1 (UScalar.cast .Usize res.slot) s) res
                  m.payload_len = ok (q, lb2) ∧
                r = ((match q with
                  | .Ok _ => .Ok ()
                  | .Err e => .Err ⟨refusalStatus e.status, .NotExposed, none⟩), lb2)
            else r = (.Err ⟨codeOf .Internal, .NotExposed, some res⟩, lb1) := by
  unfold loopback.Loopback.impl.hand_off
  rw [reserved_spec, bind_ok]
  cases liveTx lb.lanes res with
  | none =>
    simp only [kept_spec, bind_ok]
    exact ⟨_, rfl, rfl⟩
  | some c =>
    simp only [tx_slot_spec, lift, is_some_eq, check_owned_spec, cast_u32_usize, bind_ok]
    cases ownedCheck lb res.slot.val p.isSome with
    | Err e => exact ⟨_, by simp [kept_spec], rfl⟩
    | Ok u =>
      obtain ⟨a, ha, had⟩ := accepts_spec lb c.route c.capacity m p
      simp only [uncurry_apply_pair, ha, bind_ok]
      cases a with
      | Err e =>
        simp only [kept_spec, bind_ok]
        exact ⟨_, rfl, _, rfl, rfl⟩
      | Ok u =>
        have hv : SendOK m := by
          cases ho : openRoute lb c.route with
          | none => rw [ho] at had; cases had
          | some e =>
            rw [ho] at had
            by_contra hn
            have he := had.2 (fun h => hn h.2.2.2)
            cases he
        obtain ⟨b, lb1, hf, -⟩ := fill_spec lb res p
        have he : SameFrame (writtenMeta lb1 (UScalar.cast .Usize res.slot) m) m :=
          SameFrame_canonFrame _ m
        have hv' : SendOK (writtenMeta lb1 (UScalar.cast .Usize res.slot) m) := he.admitted hv
        simp only [hf, bind_ok, uncurry_apply_pair]
        cases b with
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte, status_eq, kept_spec, bind_ok]
          exact ⟨_, rfl, _, rfl, writtenMeta lb1 (UScalar.cast .Usize res.slot) m, _, _, he, hv', rfl, rfl⟩
        | true =>
          obtain ⟨⟨q, lb2⟩, hq, -⟩ := publish_spec
            (withMeta lb1 (UScalar.cast .Usize res.slot)
              (writtenMeta lb1 (UScalar.cast .Usize res.slot) m)) res m.payload_len
          simp only [↓reduceIte, bind_ok, set_meta_spec,
            frame_payload_len_spec, hq, uncurry_apply_pair, commit_status_spec, handoff_not_exposed_spec]
          cases q <;> exact ⟨_, rfl, _, rfl, writtenMeta lb1 (UScalar.cast .Usize res.slot) m, _, _,
            he, hv', rfl, _, _, hq, rfl⟩

/-- A live ticket for an open route survives every invalid-header refusal,
with the original metadata, payload, queue and generation untouched. -/
theorem hand_off_rejected (lb : LB S B N M) (res : lease.TxReservation)
    (m : frame.FrameMeta N M) (p : Option (Slice U8)) (c : lease.Cell) (e : loopback.RouteEntry)
    (hl : liveTx lb.lanes res = some c)
    (own : ownedCheck lb res.slot.val p.isSome = .Ok ())
    (ho : openRoute lb c.route = some e) (bad : ¬ SendOK m) :
    loopback.Loopback.impl.hand_off lb res m p =
      ok (.Err ⟨codeOf .InvalidArgument,.NotExposed,some res⟩,lb) := by
  obtain ⟨a,ha,hp⟩ := accepts_spec lb c.route c.capacity m p
  rw [ho] at hp
  rw [hp.2 (fun h => bad h.2.2.2)] at ha
  simp only [loopback.Loopback.impl.hand_off,reserved_spec,hl,bind_ok,uncurry_apply_pair,
    tx_slot_spec,lift,is_some_eq,check_owned_spec,cast_u32_usize,own,ha,kept_spec]
  rfl

theorem loan_handoff_refused (lb : LB S B N M) (res : lease.TxReservation)
    (m old : frame.FrameMeta N M) (p : Option (Slice U8)) (c : lease.Cell)
    (hl : liveTx lb.lanes res = some c)
    (bound : slotMeta lb res.slot.val = some old) :
    loopback.Loopback.impl.hand_off lb res m p =
      ok (.Err ⟨codeOf .FailedPrecondition,.NotExposed,some res⟩,lb) := by
  have hpres : lb.meta_present.val[res.slot.val]? = some true := by
    unfold slotMeta at bound
    cases hp : lb.meta_present.val[res.slot.val]? with
    | none => rw [hp] at bound; cases bound
    | some b => cases b with | false => rw [hp] at bound; cases bound | true => rfl
  obtain ⟨r,hr,hp⟩ := hand_off_spec lb res m p
  rw [hr]
  simp [hl,ownedCheck,hpres] at hp
  rw [hp]
  rfl

/-! ## The trait implementations -/

abbrev zc (S B N M : Usize) : transport.UZeroCopyTransportCore (LB S B N M) N M :=
  loopback.Loopback.Insts.Up_coreTransportUZeroCopyTransportCore S B N M
abbrev classic (S B N M : Usize) : transport.UTransportCore (LB S B N M) N M :=
  loopback.Loopback.Insts.Up_coreTransportUTransportCore S B N M
abbrev owned (S B N M : Usize) : transport.UOwnedTransportCore (LB S B N M) N M :=
  loopback.Loopback.Insts.Up_coreTransportUOwnedTransportCore S B N M

open loopback.Loopback.Insts

theorem zc_prepare_route_eq (lb : LB S B N M) (m st) :
    Up_coreTransportUZeroCopyTransportCore.prepare_loan_route lb m st =
      loopback.Loopback.impl.admit_route lb m st := rfl
theorem classic_prepare_route_eq (lb : LB S B N M) (m st) :
    Up_coreTransportUTransportCore.prepare_classic_route lb m st =
      loopback.Loopback.impl.admit_route lb m st := rfl
theorem owned_prepare_route_eq (lb : LB S B N M) (m st) :
    Up_coreTransportUOwnedTransportCore.prepare_owned_route lb m st =
      loopback.Loopback.impl.admit_route lb m st := rfl

/-- `admission` reports the path of an open route, and `NotFound` for any other handle. -/
theorem zc_admission_spec (lb : LB S B N M) (h : frame.RouteHandle) :
    Up_coreTransportUZeroCopyTransportCore.admission lb h =
      ok (match openRoute lb h with
          | some e => .Ok e.path
          | none => .Err (codeOf .NotFound)) := by
  unfold Up_coreTransportUZeroCopyTransportCore.admission
  rw [route_spec, bind_ok]
  cases openRoute lb h <;> rfl

theorem zc_slot_mut_eq (lb : LB S B N M) (t) :
    Up_coreTransportUZeroCopyTransportCore.slot_mut lb t = loopback.Loopback.impl.writable lb t := rfl

/-- `commit` is `publish`, and no refusal exposes the frame. -/
theorem zc_commit_spec (lb : LB S B N M) (res : lease.TxReservation) (w : Option U32) :
    ∃ r lb', loopback.Loopback.impl.publish lb res w = ok (r, lb') ∧
      Up_coreTransportUZeroCopyTransportCore.commit_loan lb res w = ok (r, lb') := by
  obtain ⟨⟨r, lb'⟩, h, -⟩ := publish_spec lb res w
  exact ⟨r, lb', h, h⟩

/-- `try_receive` is `take`. The loopback never runs out of work, so it never answers `WorkLimit`. -/
theorem zc_try_receive_spec (lb : LB S B N M) (h : frame.RouteHandle) (mark : frame.DrainMark) :
    ∃ r lb', loopback.Loopback.impl.take lb h mark = ok (r, lb') ∧
      Up_coreTransportUZeroCopyTransportCore.try_receive_loan lb h mark = ok ((match r with
        | .Ok (some loan) => .Ok (.Frame loan)
        | .Ok none => .Ok .Empty
        | .Err e => .Err e), lb') := by
  obtain ⟨⟨r, lb'⟩, h1, -⟩ := take_spec lb h mark
  refine ⟨r, lb', h1, ?_⟩
  unfold Up_coreTransportUZeroCopyTransportCore.try_receive_loan
  rw [h1]
  rcases r with o | e
  · cases o <;> simp
  · simp

theorem zc_view_eq (lb : LB S B N M) (l) :
    Up_coreTransportUZeroCopyTransportCore.view lb l = loopback.Loopback.impl.readable lb l := rfl
theorem zc_lease_meta_eq (lb : LB S B N M) (l) :
    Up_coreTransportUZeroCopyTransportCore.lease_meta lb l = loopback.Loopback.impl.described lb l := rfl

/-- `service` has nothing to do: a returned slot is free at once. -/
theorem zc_service_spec (lb : LB S B N M) (n : U32) :
    Up_coreTransportUZeroCopyTransportCore.service lb n = ok (.Ok ⟨0#u32, 0#u32, false⟩, lb) := rfl

theorem zc_drain_mark_spec (lb : LB S B N M) :
    Up_coreTransportUZeroCopyTransportCore.loan_drain_mark lb = ok lb.lanes.next_sequence := rfl
theorem classic_drain_mark_spec (lb : LB S B N M) :
    Up_coreTransportUTransportCore.classic_drain_mark lb = ok lb.lanes.next_sequence := rfl
theorem owned_drain_mark_spec (lb : LB S B N M) :
    Up_coreTransportUOwnedTransportCore.owned_drain_mark lb = ok lb.lanes.next_sequence := rfl

/-- Classic `send` is `publish_copy` through the loopback's own zero-copy core, settling any
refusal into `SettledCommitError`. -/
theorem classic_send_eq (lb : LB S B N M) (h m p) :
    Up_coreTransportUTransportCore.send lb h m p =
      (do let (r, lb1) ← transport.publish_copy (zc S B N M) lb h m p
          match r with
          | .Ok _ => ok (.Ok (), lb1)
          | .Err refusal =>
            match refusal.reservation with
            | none => ok (.Err ⟨refusalNonZero refusal.status, refusal.exposure⟩, lb1)
            | some _ => ok (.Err (settledNotExposed refusal.status), lb1)) := by
  unfold Up_coreTransportUTransportCore.send
  congr 1
  funext ⟨r, lb1⟩
  cases r with
  | Ok _ => rfl
  | Err refusal =>
    simp only [commit_into_settled_spec, bind_ok]
    rcases refusal with ⟨st, ex, res⟩
    cases res <;> simp [commit_status_spec, settled_commit_not_exposed_spec]
theorem classic_try_receive_eq (lb : LB S B N M) (h mark mo po) :
    Up_coreTransportUTransportCore.try_receive_classic lb h mark mo po =
      loopback.Loopback.impl.receive_copy lb h mark mo po := rfl
theorem owned_try_receive_eq (lb : LB S B N M) (h mark mo po) :
    Up_coreTransportUOwnedTransportCore.try_receive_owned lb h mark mo po =
      loopback.Loopback.impl.receive_copy lb h mark mo po := rfl
theorem owned_reserve_eq (lb : LB S B N M) (h len) :
    Up_coreTransportUOwnedTransportCore.reserve_owned lb h len =
      loopback.Loopback.impl.reserve_room lb h len := rfl
theorem owned_handoff_eq (lb : LB S B N M) (res m p) :
    Up_coreTransportUOwnedTransportCore.handoff lb res m p =
      loopback.Loopback.impl.hand_off lb res m p := rfl
theorem owned_abort_eq (lb : LB S B N M) (res) :
    Up_coreTransportUOwnedTransportCore.abort_owned lb res = loopback.Loopback.impl.give_up lb res := rfl

/-- Capacity is checked before route lookup, byte access and any state transition.
The entire returned transport is unchanged, including its drain mark, grant,
metadata and slot contents. This also covers a previously closed route. -/
theorem wrong_capacity_unchanged (lb : LB S B N M) (res : lease.TxReservation)
    (len : Option U32) (m : frame.FrameMeta N M) (p : Option (Slice U8)) {c : lease.Cell}
    (found : liveCell lb.lanes res.is_local res.origin res.slot.val res.generation .Reserved = some c)
    (wrong : res.capacity ≠ c.capacity) :
    let refused := codeOf .FailedPrecondition
    (∃ back, Up_coreTransportUZeroCopyTransportCore.slot_mut lb res = ok (.Err refused, back) ∧
      ∀ x, back x = lb) ∧
    Up_coreTransportUZeroCopyTransportCore.commit_loan lb res len =
      ok (.Err (rejectTx lb.lanes.origin res), lb) ∧
    Up_coreTransportUZeroCopyTransportCore.abort_loan lb res = ok (.Err (rejectTx lb.lanes.origin res), lb) ∧
    Up_coreTransportUOwnedTransportCore.abort_owned lb res = ok (.Err (rejectTx lb.lanes.origin res), lb) ∧
    Up_coreTransportUOwnedTransportCore.handoff lb res m p =
      ok (.Err ⟨refused, .NotExposed, some res⟩, lb) := by
  have missing : liveTx lb.lanes res = none := by simp [liveTx, found, wrong]
  obtain ⟨sr,back,hs,_,hslot⟩ := writable_spec lb res
  rw [missing] at hslot
  obtain ⟨rfl,hback⟩ := hslot
  obtain ⟨r,hp,hpost⟩ := publish_spec lb res len
  rw [missing] at hpost
  obtain ⟨q,hh,hbefore⟩ := hand_off_spec lb res m p
  rw [missing] at hbefore
  have abort := (capacity_refused lb.lanes res (writtenLen len) found wrong).2.2
  have give : loopback.Loopback.impl.give_up lb res = ok (.Err (rejectTx lb.lanes.origin res), lb) := by
    simp only [loopback.Loopback.impl.give_up, tx_slot_spec, lift, abort, bind_ok, uncurry_apply_pair]
  refine ⟨⟨back, hs, hback⟩, ?_, give, give, hh.trans (congrArg ok hbefore)⟩
  exact hp.trans (congrArg ok hpost)

end UpCoreTransport
