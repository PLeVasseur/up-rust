-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.LoopbackCores

/-!
# `up_core::loopback`: the invariant and what it gives callers

`Wf` holds for a new loopback and is kept by every operation of the three cores. Under it:

* `reserve_lends_zeros`: a granted slot lends exactly the reserved length, all zero, whatever the slot
  held before.
* `unwritten_commit_reads_zeros`: a commit does not touch the bytes, so what was never written reads
  as zero.
* `view_of_loan`: a live loan always has a view and metadata, with the presence and length that were
  committed. `Internal` is never the answer.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

variable {S B N M : Usize}

/-- The committed length of a frame, zero for an absent payload. -/
def metaLen (m : frame.FrameMeta N M) : Nat := (m.payload_len.map (·.val)).getD 0

/-- What the bookkeeping of one slot promises about its bytes and metadata. -/
def SlotWf (B : Usize) (c : lease.Cell) (mo : Option (frame.FrameMeta N M)) : Prop :=
  (c.state = .Reserved ∨ c.state = .Ready ∨ c.state = .Loaned → c.capacity.val ≤ B.val) ∧
  (c.state = .Ready ∨ c.state = .Loaned → ∃ m, mo = some m ∧ metaLen m ≤ c.capacity.val ∧ SendOK m) ∧
  (c.state = .Reserved → ∀ m, mo = some m → SendOK m)

/-- The invariant of a loopback. -/
def Wf (lb : LB S B N M) : Prop :=
  (∀ (k : Nat) e, lb.routes.val[k]? = some e → e.active = true →
    e.max_payload_len.val ≤ B.val) ∧
  ∀ (k : Nat) c, lb.lanes.cells.val[k]? = some c → SlotWf B c (slotMeta lb k)

/-- This applies to every queued or loaned slot, including after unloan.
A length-only reservation may still lack metadata. -/
theorem exposed_admitted {lb : LB S B N M} (hw : Wf lb) (i : Nat) (c : lease.Cell)
    (hc : lb.lanes.cells.val[i]? = some c)
    (state : c.state = .Ready ∨ c.state = .Loaned) :
    ∃ m, slotMeta lb i = some m ∧ SendOK m := by
  obtain ⟨m, h, _, hv⟩ := (hw.2 i c hc).2.1 state
  exact ⟨m,h,hv⟩

/-- A length reservation is allowed to have no header. As soon as a header
is present, it must already have passed the send check. -/
theorem reserved_admitted {lb : LB S B N M} (hw : Wf lb) (i : Nat) (c : lease.Cell)
    (m : frame.FrameMeta N M) (hc : lb.lanes.cells.val[i]? = some c)
    (hm : slotMeta lb i = some m) (state : c.state = .Reserved) : SendOK m :=
  (hw.2 i c hc).2.2 state m hm

theorem slotWf_recycled {c c' : lease.Cell} (h : Recycled c c') (mo : Option (frame.FrameMeta N M)) :
    SlotWf B c' mo := by
  obtain ⟨h1, h2, h3⟩ := h.not_live
  exact ⟨fun hh => by simp_all, fun hh => by simp_all, fun hh => by simp_all⟩

/-- Changing one slot keeps the invariant when that slot is well formed afterwards. -/
theorem Wf.update {lb lb' : LB S B N M} (hw : Wf lb) (hr : lb'.routes = lb.routes) (i : Nat)
    (hoth : ∀ k, k ≠ i → lb'.lanes.cells.val[k]? = lb.lanes.cells.val[k]? ∧
      slotMeta lb' k = slotMeta lb k)
    (hi : ∀ c, lb'.lanes.cells.val[i]? = some c → SlotWf B c (slotMeta lb' i)) :
    Wf lb' := by
  refine ⟨by rw [hr]; exact hw.1, ?_⟩
  intro k c hc
  by_cases hk : k = i
  · subst hk; exact hi c hc
  · obtain ⟨h1, h2⟩ := hoth k hk
    rw [h1] at hc; rw [h2]; exact hw.2 k c hc

theorem set_ne {α} (l : List α) {i k : Nat} (x : α) (h : k ≠ i) : (l.set i x)[k]? = l[k]? :=
  List.getElem?_set_ne (Ne.symm h)

theorem set_self {α} {l : List α} {i : Nat} {x y : α} (h : (l.set i x)[i]? = some y) : y = x := by
  by_cases hb : i < l.length
  · rw [List.getElem?_set_self hb] at h; cases h; rfl
  · rw [List.getElem?_eq_none (by rw [List.length_set]; omega)] at h; cases h

theorem openRoute_max {lb : LB S B N M} (hw : Wf lb) {h : frame.RouteHandle} {e : loopback.RouteEntry}
    (he : openRoute lb h = some e) : e.max_payload_len.val ≤ B.val := by
  unfold openRoute at he
  split_ifs at he with ho
  split at he
  · rename_i x hx
    split_ifs at he with hact
    cases he
    exact hw.1 _ e hx hact.1
  · cases he

theorem new_loopback_wf (S B N M : Usize) (o : frame.TransportOrigin) :
    ∃ lb : LB S B N M, loopback.Loopback.impl.new S B N M o = ok lb ∧ Wf lb := by
  obtain ⟨lb, h, hl, -, -, -, hr⟩ := loopback_new_spec S B N M o
  refine ⟨lb, h, ?_, ?_⟩
  · intro k e hk hx
    rw [hr] at hk
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hk)
    subst this; simp [freshEntry] at hx
  · intro k c hc
    obtain ⟨t, ht, -, -, hcells, -⟩ := new_spec S o
    rw [hl] at ht; simp only [ok.injEq] at ht; subst ht
    rw [hcells] at hc
    have := List.eq_of_mem_replicate (List.mem_of_getElem? hc)
    subst this
    simp [SlotWf, freshCell]

theorem admit_route_wf {lb lb' : LB S B N M} {m : frame.FrameMeta N M} {st : frame.RouteSetup} {r}
    (hw : Wf lb) (h : loopback.Loopback.impl.admit_route lb m st = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, lb2, h2, hp⟩ := admit_route_spec lb m st
  rw [h] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases r with
  | Err e => rw [hp.1]; exact hw
  | Ok hd =>
    obtain ⟨-, -, hmax, -, -, i, -, -, pr, rfl⟩ := hp
    refine ⟨?_, hw.2⟩
    intro k e hk hx
    simp only [Array.set_val_eq] at hk
    by_cases hki : k = i.val
    · subst hki; have := set_self hk; subst this; exact hmax
    · rw [set_ne _ _ hki] at hk; exact hw.1 k e hk hx

theorem emptied_wf {lb lb' : LB S B N M} {i : Nat} {h : frame.RouteHandle} (hw : Wf lb)
    (he : EmptiedFrom i h lb lb') : Wf lb' := by
  obtain ⟨hr, -, -, hk⟩ := he
  refine ⟨by rw [hr]; exact hw.1, ?_⟩
  intro k c hc
  by_cases hq : i ≤ k ∧ k ≤ 4294967295 ∧ QueuedAt lb h k
  · obtain ⟨c0, c1, -, hrc, h3, -, -⟩ := (hk k).1 hq
    rw [hc] at h3; cases h3; exact slotWf_recycled hrc _
  · obtain ⟨h1, -, h3⟩ := (hk k).2 hq
    rw [h1] at hc; rw [h3]; exact hw.2 k c hc

theorem retire_route_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {r} (hw : Wf lb)
    (hg : h.generation ≠ loopback.LAST_GENERATION)
    (hh : loopback.Loopback.impl.retire_route lb h = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, lb2, h2, h3, h4, h5⟩ := retire_route_spec lb h
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  by_cases ho : openRoute lb h = none
  · by_cases hc : ClosedBefore lb h
    · rw [(h3 hc).2]; exact hw
    · rw [(h5 hc ho).2]; exact hw
  · obtain ⟨-, -, -, i, g, -, -, he⟩ := h4 ho hg
    refine emptied_wf ?_ he
    refine ⟨?_, hw.2⟩
    intro k e hk hx
    simp only [Array.set_val_eq] at hk
    by_cases hki : k = i.val
    · subst hki; have := set_self hk; subst this
      simp [closedEntry, freshEntry] at hx
    · rw [set_ne _ _ hki] at hk; exact hw.1 k e hk hx

/-- What a grant leaves behind: a live reservation of the requested length on a zeroed slot. -/
def Granted (lb' : LB S B N M) (h : frame.RouteHandle) (res : lease.TxReservation) (len : Nat) : Prop :=
  res.capacity.val = len ∧ len ≤ B.val ∧
    (∃ c, liveTx lb'.lanes res = some c ∧
      c.capacity = res.capacity ∧ c.route = h) ∧
    lb'.slots.val[res.slot.val]? = some (zeroSlot B)

theorem claim_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {maxLen : U32} {len : Usize} {r}
    (hw : Wf lb) (he : maxLen.val ≤ B.val)
    (hh : loopback.Loopback.impl.claim lb h maxLen len = ok (r, lb')) :
    Wf lb' ∧ ∀ res, r = .Ok res → Granted lb' h res len.val ∧ lb'.routes = lb.routes := by
  obtain ⟨r2, h2, hp⟩ := claim_spec lb h maxLen len
  rw [hh] at h2; simp only [ok.injEq] at h2; subst h2
  split_ifs at hp with hl
  · simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨hw, fun res hr => by cases hr⟩
  · obtain ⟨cap, hcap, rr, lt, hres, hp⟩ := hp
    obtain ⟨rr2, lt2, hres2, hsp⟩ := reserve_spec lb.lanes h cap
    rw [hres] at hres2; simp only [ok.injEq, Prod.mk.injEq] at hres2; obtain ⟨rfl, rfl⟩ := hres2
    cases rr with
    | Err x =>
      obtain ⟨re, hpe⟩ := hp
      simp only [Prod.mk.injEq] at hpe; obtain ⟨rfl, rfl⟩ := hpe
      exact ⟨hw, fun res hr => by cases hr⟩
    | Ok res =>
      obtain ⟨pi, hpe⟩ := hp
      simp only [Prod.mk.injEq] at hpe; obtain ⟨rfl, rfl⟩ := hpe
      obtain ⟨c, hc, -, -, ho, hg, hlocal, hrc, hcells, -, horig⟩ := hsp
      have hb : res.slot.val < lb.lanes.cells.val.length := getElem?_lt hc
      have hself : (lb.lanes.cells.val.set res.slot.val (reservedCell c h cap))[res.slot.val]? =
          some (reservedCell c h cap) := List.getElem?_set_self hb
      have hsb : res.slot.val < lb.slots.val.length := by rw [array_len] at hb ⊢; exact hb
      constructor
      · refine hw.update rfl res.slot.val ?_ ?_
        · intro k hk
          refine ⟨?_, ?_⟩
          · simp only [wiped, hcells]; exact set_ne _ _ hk
          · exact slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)
        · intro c' hc'
          simp only [wiped, hcells] at hc'
          have := set_self hc'; subst this
          have hnone : slotMeta (wiped { lb with lanes := lt, peak_in_use := pi } (UScalar.cast .Usize res.slot)) res.slot.val = none := by
            simpa [cast_u32_usize] using slotMeta_wiped_self { lb with lanes := lt, peak_in_use := pi } (UScalar.cast .Usize res.slot)
          rw [hnone]
          exact ⟨fun _ => by simp only [reservedCell]; omega, fun hh => by simp [reservedCell] at hh,
            fun _ _ impossible => by cases impossible⟩
      · intro res2 hr; cases hr
        refine ⟨⟨by rw [hrc]; exact hcap, by omega, ⟨reservedCell c h cap, ?_, hrc.symm, rfl⟩, ?_⟩, rfl⟩
        · simp only [liveTx, liveCell, wiped, ho, horig, hcells, hlocal, and_self]
          simp only [↓reduceIte]; rw [hself]; simp [reservedCell, hg, hrc]
        · simp only [wiped, Array.set_val_eq, cast_u32_usize]
          exact List.getElem?_set_self hsb

theorem reserve_frame_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {m : frame.FrameMeta N M} {r}
    (hw : Wf lb) (hh : loopback.Loopback.impl.reserve_frame lb h m = ok (r, lb')) :
    Wf lb' ∧ ∀ res, r = .Ok res → Granted lb' h res (metaLen m) ∧
      ∃ s, slotMeta lb' res.slot.val = some s ∧ SameFrame s m ∧ SendOK s := by
  obtain ⟨r2, h2, hp⟩ := reserve_frame_spec lb h m
  rw [hh] at h2; simp only [ok.injEq] at h2; subst h2
  cases hs : sendRoute lb h with
  | Err x =>
    rw [hs] at hp; simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨hw, fun res hr => by cases hr⟩
  | Ok e =>
    rw [hs] at hp; dsimp only at hp
    have hmax : e.max_payload_len.val ≤ B.val := by
      unfold sendRoute at hs
      split at hs
      · cases hs
      · rename_i e' ho
        split_ifs at hs; cases hs; exact openRoute_max hw ho
    split_ifs at hp with hf
    · simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
      exact ⟨hw, fun res hr => by cases hr⟩
    · obtain ⟨snap, rr, lb1, heq, had, hc, hp⟩ := hp
      obtain ⟨hw1, hg⟩ := claim_wf hw hmax hc
      cases rr with
      | Err x =>
        simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
        exact ⟨hw1, fun res hr => by cases hr⟩
      | Ok res =>
        simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
        obtain ⟨hgr, -⟩ := hg res rfl
        rw [frameLen_val] at hgr
        obtain ⟨h1, h2, ⟨c, hc1, hc2, hc3⟩, h4⟩ := hgr
        obtain ⟨-, hcell, hst, -⟩ := liveCell_some (liveTx_some hc1).1
        have hltS : res.slot.val < S.val := by
          have := getElem?_lt hcell; rwa [array_len] at this
        have hsm : slotMeta (withMeta lb1 (UScalar.cast .Usize res.slot) snap) res.slot.val = some snap := by
          simpa [cast_u32_usize] using
            slotMeta_withMeta_self (lb := lb1) (i := UScalar.cast .Usize res.slot) (m := snap) (by rw [cast_u32_usize]; exact hltS)
        constructor
        · refine hw1.update rfl res.slot.val ?_ ?_
          · intro k hk
            exact ⟨rfl, slotMeta_withMeta_ne (by rw [cast_u32_usize]; exact hk)⟩
          · intro c' hc'
            simp only [withMeta] at hc'
            rw [hcell] at hc'; cases hc'
            rw [hsm]
            exact ⟨fun _ => by rw [hc2, h1]; exact h2, fun hh => by simp [hst] at hh,
              fun _ _ hs => by cases hs; exact had⟩
        · intro res2 hr; cases hr
          exact ⟨⟨h1, h2, ⟨c, hc1, hc2, hc3⟩, h4⟩, snap, hsm, heq, had⟩

/-- **No byte of an earlier frame is visible to a sender.** After a successful `reserve`, whatever
the loopback held before, `slot_mut` lends exactly the described length, all zero. -/
theorem reserve_lends_zeros {lb lb' : LB S B N M} {h : frame.RouteHandle} {m : frame.FrameMeta N M}
    {res : lease.TxReservation} (hw : Wf lb)
    (hh : loopback.Loopback.impl.reserve_frame lb h m = ok (.Ok res, lb')) :
    ∃ b back, loopback.Loopback.impl.writable lb' res = ok (.Ok b, back) ∧
      b.val = List.replicate (metaLen m) 0#u8 := by
  obtain ⟨-, hg⟩ := reserve_frame_wf hw hh
  obtain ⟨⟨h1, h2, ⟨c, hc1, hc2, -⟩, h4⟩, -⟩ := hg res rfl
  obtain ⟨sr, back, hwr, -, hp⟩ := writable_spec lb' res
  rw [hc1] at hp
  obtain ⟨b, rfl, hb, -⟩ := hp _ h4 (by rw [hc2, h1]; exact h2)
  refine ⟨b, back, hwr, ?_⟩
  rw [hb, hc2, h1]
  simp only [zeroSlot, Array.repeat_val, List.take_replicate]
  congr 1; omega

theorem give_up_wf {lb lb' : LB S B N M} {res : lease.TxReservation} {r} (hw : Wf lb)
    (hh : loopback.Loopback.impl.give_up lb res = ok (r, lb')) : Wf lb' := by
  obtain ⟨rr, lt, ha, h2⟩ := give_up_spec lb res
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases r with
  | Err e => exact hw
  | Ok u =>
    obtain ⟨r3, t3, h3, hp⟩ := abort_spec lb.lanes res
    rw [ha] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
    cases hl : liveTx lb.lanes res with
    | none => rw [hl] at hp; cases hp.1
    | some c =>
      rw [hl] at hp
      obtain ⟨-, c', hrc, hcells, -⟩ := hp
      refine hw.update rfl res.slot.val ?_ ?_
      · intro k hk
        refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
        simp only [wiped, hcells]; exact set_ne _ _ hk
      · intro x hx
        simp only [wiped, hcells] at hx
        have := set_self hx; subst this; exact slotWf_recycled hrc _

theorem give_back_wf {lb lb' : LB S B N M} {loan : lease.RxLease} {r} (hw : Wf lb)
    (hh : loopback.Loopback.impl.give_back lb loan = ok (r, lb')) : Wf lb' := by
  obtain ⟨rr, lt, ha, h2⟩ := give_back_spec lb loan
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases r with
  | Err e => exact hw
  | Ok u =>
    obtain ⟨r3, t3, h3, hp⟩ := release_spec lb.lanes loan
    rw [ha] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
    cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
    | none => rw [hl] at hp; cases hp.1
    | some c =>
      rw [hl] at hp
      obtain ⟨-, c', hrc, hcells, -⟩ := hp
      refine hw.update rfl loan.slot.val ?_ ?_
      · intro k hk
        refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
        simp only [wiped, hcells]; exact set_ne _ _ hk
      · intro x hx
        simp only [wiped, hcells] at hx
        have := set_self hx; subst this; exact slotWf_recycled hrc _

/-- What a successful commit does: on a receiving route the slot is queued with the written length
and **its bytes are untouched**, so a byte that nobody wrote still reads as zero; on a `SendOnly`
route (no local receiver) the slot is immediately reclaimed to `.Free`, zeroed, and stripped of
metadata. -/
theorem publish_wf {lb lb' : LB S B N M} {res : lease.TxReservation} {w : Option U32} {r}
    (hw : Wf lb) (hh : loopback.Loopback.impl.publish lb res w = ok (r, lb')) :
    Wf lb' ∧ (r = .Ok () → ∃ c e, liveTx lb.lanes res = some c ∧ openRoute lb c.route = some e ∧
      if (directionAllows e.direction).2 = true then
        lb'.slots = lb.slots ∧ ∃ m, slotMeta lb res.slot.val = some m ∧
          slotMeta lb' res.slot.val = some { m with payload_len := w } ∧
          ∃ c', lb'.lanes.cells.val[res.slot.val]? = some c' ∧ c'.state = .Ready ∧
            c'.generation = res.generation
      else
        lb'.slots.val = lb.slots.val.set res.slot.val (zeroSlot B) ∧
          slotMeta lb' res.slot.val = none ∧
          ∃ c', lb'.lanes.cells.val[res.slot.val]? = some c' ∧ c'.state = .Free ∧
            c'.generation.val = (res.generation.val + 1) % cycleSize) := by
  obtain ⟨r2, h2, hp⟩ := publish_spec lb res w
  rw [hh] at h2; simp only [ok.injEq] at h2; subst h2
  cases hl : liveTx lb.lanes res with
  | none =>
    rw [hl] at hp; simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨hw, fun h => by cases h⟩
  | some c =>
    rw [hl] at hp; dsimp only at hp
    cases ho : openRoute lb c.route with
    | none =>
      rw [ho] at hp; obtain ⟨h1, h2⟩ := hp; subst h1
      exact ⟨give_up_wf hw h2, fun h => by cases h⟩
    | some e =>
      rw [ho] at hp; obtain ⟨hn, hy⟩ := hp
      by_cases ha : ∃ m, slotMeta lb res.slot.val = some m ∧ CanPublish e m w
      swap
      · push Not at ha
        obtain ⟨h1, h2⟩ := hn ha; subst h1
        exact ⟨give_up_wf hw h2, fun h => by cases h⟩
      obtain ⟨m, hm, ha⟩ := ha
      obtain ⟨rr, lt, hc, hr⟩ := hy m hm ha
      obtain ⟨r3, t3, h3, hcp⟩ := commit_spec lb.lanes res (writtenLen w)
      rw [hc] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
      rw [hl] at hcp; dsimp only at hcp
      obtain ⟨-, hcell, hst, hgen⟩ := liveCell_some (liveTx_some hl).1
      have hcl := getElem?_lt hcell
      have hml : res.slot.val < lb.metas.val.length := by rw [array_len] at hcl ⊢; exact hcl
      have hpres : lb.meta_present.val[res.slot.val]? = some true := by
        unfold slotMeta at hm
        cases hp : lb.meta_present.val[res.slot.val]? with
        | none => rw [hp] at hm; cases hm
        | some b => cases b with | false => rw [hp] at hm; cases hm | true => rfl
      split_ifs at hcp with h1 h2
      · obtain ⟨rfl, c', hrc, hcells, -⟩ := hcp
        simp only [reduceCtorEq, false_and, ↓reduceIte, Prod.mk.injEq] at hr
        obtain ⟨rfl, rfl⟩ := hr
        refine ⟨hw.update rfl res.slot.val ?_ ?_, fun h => by cases h⟩
        · intro k hk
          refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
          simp only [afterCommit, wiped, hcells]; exact set_ne _ _ hk
        · intro x hx
          simp only [afterCommit, wiped, hcells] at hx
          have := set_self hx; subst this; exact slotWf_recycled hrc _
      · obtain ⟨rfl, c', hrc, hcells, -⟩ := hcp
        simp only [reduceCtorEq, false_and, ↓reduceIte, Prod.mk.injEq] at hr
        obtain ⟨rfl, rfl⟩ := hr
        refine ⟨hw.update rfl res.slot.val ?_ ?_, fun h => by cases h⟩
        · intro k hk
          refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
          simp only [afterCommit, wiped, hcells]; exact set_ne _ _ hk
        · intro x hx
          simp only [afterCommit, wiped, hcells] at hx
          have := set_self hx; subst this; exact slotWf_recycled hrc _
      · obtain ⟨rfl, hcells, -⟩ := hcp
        have hcap := (hw.2 _ c hcell).1 (Or.inl hst)
        cases hdir : (directionAllows e.direction).2 with
        | true =>
          simp only [hdir, Bool.true_eq_false, and_false, ↓reduceIte, Prod.mk.injEq] at hr
          obtain ⟨rfl, rfl⟩ := hr
          have hsm_ok : slotMeta (afterCommit lb lt (UScalar.cast .Usize res.slot) { m with payload_len := w } (.Ok ())) res.slot.val =
              some { m with payload_len := w } := by
            simp only [slotMeta, afterCommit, Array.set_val_eq, cast_u32_usize, hpres, List.getElem?_set_self hml]
          constructor
          · refine hw.update rfl res.slot.val ?_ ?_
            · intro k hk
              refine ⟨?_, ?_⟩
              · simp only [afterCommit, hcells]; exact set_ne _ _ hk
              · simp only [slotMeta, afterCommit, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]
            · intro x hx
              simp only [afterCommit, hcells] at hx
              have := set_self hx; subst this
              rw [hsm_ok]
              refine ⟨fun _ => hcap, fun _ => ⟨_, rfl, ?_,
                admits_preserves_sendOK (reserved_admitted hw res.slot.val c m hcell hm hst) ha.2⟩,
                fun hs => by cases hs⟩
              unfold metaLen; unfold writtenLen at h1
              cases w <;> simp_all
          · intro _
            refine ⟨c, e, rfl, ho, ?_⟩
            simp only [hdir, ↓reduceIte]
            refine ⟨rfl, m, hm, hsm_ok, { c with state := .Ready, len := writtenLen w, sequence := lb.lanes.next_sequence }, ?_, rfl, hgen⟩
            · simp only [afterCommit, hcells]; exact List.getElem?_set_self hcl
        | false =>
          simp only [hdir, and_self, ↓reduceIte] at hr
          obtain ⟨d, lt', hd, hr⟩ := hr
          simp only [Prod.mk.injEq] at hr; obtain ⟨rfl, rfl⟩ := hr
          obtain ⟨d2, lt2, hd2, -, -, hdp⟩ := discard_spec lt res.slot c.route
          rw [hd] at hd2; simp only [ok.injEq, Prod.mk.injEq] at hd2; obtain ⟨rfl, rfl⟩ := hd2
          have hltcell : lt.cells.val[res.slot.val]? =
              some { c with state := .Ready, len := writtenLen w, sequence := lb.lanes.next_sequence } := by
            rw [hcells]; exact List.getElem?_set_self hcl
          rw [hltcell] at hdp
          simp only [and_self, ↓reduceIte] at hdp
          obtain ⟨rfl, c', hrc, hcells'⟩ := hdp
          have hcells2 : lt'.cells.val = lb.lanes.cells.val.set res.slot.val c' := by
            rw [hcells', hcells, List.set_set]
          constructor
          · refine hw.update rfl res.slot.val ?_ ?_
            · intro k hk
              refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
              simp only [wiped, hcells2]; exact set_ne _ _ hk
            · intro x hx
              simp only [wiped, hcells2] at hx
              have := set_self hx; subst this; exact slotWf_recycled hrc _
          · intro _
            refine ⟨c, e, rfl, ho, ?_⟩
            simp only [hdir, Bool.false_eq_true, ↓reduceIte]
            refine ⟨by simp only [wiped, Array.set_val_eq, cast_u32_usize],
              by simpa [cast_u32_usize] using slotMeta_wiped_self { lb with lanes := lt' } (UScalar.cast .Usize res.slot),
              c', by simp only [wiped, hcells2]; exact List.getElem?_set_self hcl,
              hrc.2.2.2.2.1, by rw [hrc.2.2.2.2.2, hgen]⟩

theorem take_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {mark : frame.DrainMark} {r} (hw : Wf lb)
    (hh : loopback.Loopback.impl.take lb h mark = ok (r, lb')) :
    Wf lb' ∧ ∀ loan, r = .Ok (some loan) → ∃ c,
      liveCell lb'.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c ∧
      Eligible { c with state := .Ready } h mark ∧ lb'.slots = lb.slots ∧ lb'.metas = lb.metas ∧
      lb'.meta_present = lb.meta_present := by
  obtain ⟨r2, h2, hp⟩ := take_spec lb h mark
  rw [hh] at h2; simp only [ok.injEq] at h2; subst h2
  cases ho : openRoute lb h with
  | none =>
    rw [ho] at hp; simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨hw, fun _ h => by cases h⟩
  | some e =>
    rw [ho] at hp; dsimp only at hp
    split_ifs at hp with hd
    · obtain ⟨o, lt, ht, hp⟩ := hp
      simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
      obtain ⟨o2, t2, h2, -, horig, hsp⟩ := take_ready_spec lb.lanes h mark
      rw [ht] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
      cases o with
      | none => rw [hsp.1]; exact ⟨hw, fun _ h => by cases h⟩
      | some loan =>
        obtain ⟨c, hc, hel, hlo, hg, hlocal, -, hcells⟩ := hsp
        have hb := getElem?_lt hc
        constructor
        · refine hw.update rfl loan.slot.val ?_ ?_
          · intro k hk; simp only [hcells]; exact ⟨set_ne _ _ hk, rfl⟩
          · intro x hx
            simp only [hcells] at hx
            have := set_self hx; subst this
            obtain ⟨w1, w2, _⟩ := hw.2 _ c hc
            exact ⟨fun _ => w1 (Or.inr (Or.inl hel.1)), fun _ => w2 (Or.inl hel.1),
              fun hs => by cases hs⟩
        · intro l hl; cases hl
          refine ⟨{ c with state := .Loaned }, ?_, ⟨rfl, hel.2⟩, rfl, rfl, rfl⟩
          simp only [liveCell, hlocal, hlo, horig, ↓reduceIte, hcells, List.getElem?_set_self hb, hg, and_self]
    · simp only [Prod.mk.injEq] at hp; obtain ⟨rfl, rfl⟩ := hp
      exact ⟨hw, fun _ h => by cases h⟩

theorem unloan_wf {lb : LB S B N M} {loan : lease.RxLease} {r lt} (hw : Wf lb)
    (hh : lease.LeaseTable.impl.unloan lb.lanes loan = ok (r, lt)) : Wf { lb with lanes := lt } := by
  obtain ⟨r2, t2, h2, hp⟩ := unloan_spec lb.lanes loan
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rw [hl] at hp; rw [hp.2]; exact hw
  | some c =>
    rw [hl] at hp
    obtain ⟨-, hcells, -⟩ := hp
    obtain ⟨-, hcell, hst, -⟩ := liveCell_some hl
    refine hw.update rfl loan.slot.val ?_ ?_
    · intro k hk; simp only [hcells]; exact ⟨set_ne _ _ hk, rfl⟩
    · intro x hx
      simp only [hcells] at hx
      have := set_self hx; subst this
      obtain ⟨w1, w2, _⟩ := hw.2 _ c hcell
      exact ⟨fun _ => w1 (Or.inr (Or.inr hst)), fun _ => w2 (Or.inr hst), fun hs => by cases hs⟩

/-- **A live loan always has a view and metadata**, and they agree: an absent payload views as `None`,
and a present one as exactly `payload_len` bytes of the slot. -/
theorem view_of_loan {lb : LB S B N M} {loan : lease.RxLease} {c : lease.Cell} (hw : Wf lb)
    (hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c) :
    ∃ m slot, lb.slots.val[loan.slot.val]? = some slot ∧
      loopback.Loopback.impl.described lb loan = ok (.Ok m) ∧
      ∃ v, loopback.Loopback.impl.readable lb loan = ok (.Ok v) ∧
        v.map (·.val) = m.payload_len.map (fun l => slot.bytes.val.take l.val) ∧
        v.map (·.val.length) = m.payload_len.map (·.val) := by
  obtain ⟨-, hcell, hst, -⟩ := liveCell_some hl
  have hb := getElem?_lt hcell; rw [array_len] at hb
  have hs : lb.slots.val[loan.slot.val]? = some (lb.slots.val[loan.slot.val]'(by rw [array_len]; exact hb)) :=
    List.getElem?_eq_getElem _
  generalize lb.slots.val[loan.slot.val]'(by rw [array_len]; exact hb) = slot at hs
  obtain ⟨w1, w2, _⟩ := hw.2 _ c hcell
  obtain ⟨m, hm, hlen, _⟩ := w2 (Or.inr hst)
  have hcap := w1 (Or.inr (Or.inr hst))
  refine ⟨m, slot, hs, by rw [described_spec, hl, hm], ?_⟩
  obtain ⟨r, hr, hp⟩ := readable_spec lb loan
  rw [hl, hm] at hp; dsimp only at hp
  unfold metaLen at hlen
  cases hpl : m.payload_len with
  | none => rw [hpl] at hp; subst hp; exact ⟨none, hr, by simp, by simp⟩
  | some l =>
    rw [hpl] at hp hlen
    simp only [Option.map_some, Option.getD_some] at hlen
    obtain ⟨b, rfl, hbv⟩ := hp slot hs (by omega)
    refine ⟨some b, hr, by simp [hbv], ?_⟩
    have : slot.bytes.val.length = B.val := array_len _
    simp only [Option.map_some, hbv, List.length_take, Option.some.injEq]; omega

/-- **Committing without a write shows only zeros.** Reserve on any route of any well-formed loopback,
whatever its slots held before, and commit. As long as nobody writes to the slot, every view of it
consists of zeros. -/
theorem unwritten_commit_reads_zeros {lb0 lb1 lb2 lb3 : LB S B N M} {h : frame.RouteHandle}
    {m : frame.FrameMeta N M} {res : lease.TxReservation} {w : Option U32} {loan : lease.RxLease}
    {c : lease.Cell} (hw : Wf lb0)
    (hr : loopback.Loopback.impl.reserve_frame lb0 h m = ok (.Ok res, lb1))
    (hc : loopback.Loopback.impl.publish lb1 res w = ok (.Ok (), lb2))
    (hw3 : Wf lb3) (hs : lb3.slots.val[res.slot.val]? = lb2.slots.val[res.slot.val]?)
    (hslot : loan.slot = res.slot)
    (hl : liveCell lb3.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c) :
    ∃ v, loopback.Loopback.impl.readable lb3 loan = ok (.Ok v) ∧ ∀ b ∈ v, ∀ x ∈ b.val, x = 0#u8 := by
  obtain ⟨hw1, hg⟩ := reserve_frame_wf hw hr
  obtain ⟨⟨-, -, -, hz⟩, -⟩ := hg res rfl
  obtain ⟨_, _, _, _, hpub⟩ := (publish_wf hw1 hc).2 rfl
  have hz2 : lb2.slots.val[res.slot.val]? = some (zeroSlot B) := by
    split_ifs at hpub with hdir
    · rw [hpub.1, hz]
    · rw [hpub.1]; exact List.getElem?_set_self (getElem?_lt hz)
  rw [hz2, ← hslot] at hs
  obtain ⟨md, slot, hs', -, v, hv, hbytes, -⟩ := view_of_loan hw3 hl
  rw [hs] at hs'; cases hs'
  refine ⟨v, hv, ?_⟩
  intro b hb x hx
  cases hb
  cases hp : md.payload_len with
  | none => rw [hp] at hbytes; cases hbytes
  | some l =>
    rw [hp] at hbytes
    simp only [Option.map_some, Option.some.injEq] at hbytes
    rw [hbytes] at hx
    have := List.mem_of_mem_take hx
    simp only [zeroSlot, Array.repeat_val] at this
    exact List.eq_of_mem_replicate this

theorem receive_copy_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {mark : frame.DrainMark}
    {mo m' : frame.FrameMeta N M} {po p' : Slice U8} {r} (hw : Wf lb)
    (hh : loopback.Loopback.impl.receive_copy lb h mark mo po = ok (r, lb', m', p')) : Wf lb' := by
  obtain ⟨r2, h2, t, lb1, ht, hp⟩ := receive_copy_spec lb h mark mo po
  rw [hh] at h2; simp only [ok.injEq] at h2; subst h2
  have hw1 := (take_wf hw ht).1
  rcases t with o | e
  swap
  · simp only [Prod.mk.injEq] at hp; rw [hp.2.1]; exact hw1
  cases o with
  | none => simp only [Prod.mk.injEq] at hp; rw [hp.2.1]; exact hw1
  | some loan =>
    obtain ⟨v, d, ⟨c1, c2⟩, -, -, -, hc⟩ := hp
    cases c1 with
    | Ok f =>
      obtain ⟨rr, lb2, hg, hr⟩ := hc
      simp only [Prod.mk.injEq] at hr; rw [hr.2.1]; exact give_back_wf hw1 hg
    | Err e =>
      obtain ⟨u, lt, hu, hr⟩ := hc
      simp only [Prod.mk.injEq] at hr; rw [hr.2.1]; exact unloan_wf hw1 hu

theorem writable_wf {lb : LB S B N M} {res : lease.TxReservation} {sr back} (hw : Wf lb)
    (hh : loopback.Loopback.impl.writable lb res = ok (sr, back)) (x) : Wf (back x) := by
  obtain ⟨sr2, back2, h2, hb, -⟩ := writable_spec lb res
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  obtain ⟨h1, h3, h3p, h4⟩ := hb x
  unfold Wf slotMeta; rw [h1, h3, h3p, h4]; exact hw

theorem hand_off_wf {lb lb' : LB S B N M} {res : lease.TxReservation} {m : frame.FrameMeta N M}
    {p : Option (Slice U8)} {r} (hw : Wf lb)
    (hh : loopback.Loopback.impl.hand_off lb res m p = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, h2, hp⟩ := hand_off_spec lb res m p
  rw [hh] at h2; simp only [ok.injEq] at h2; subst h2
  cases hl : liveTx lb.lanes res with
  | none => rw [hl] at hp; simp only [Prod.mk.injEq] at hp; rw [hp.2]; exact hw
  | some c =>
    rw [hl] at hp
    cases own : ownedCheck lb res.slot.val p.isSome with
    | Err e => rw [own] at hp; simp only [Prod.mk.injEq] at hp; rw [hp.2]; exact hw
    | Ok u =>
      rw [own] at hp
      obtain ⟨a, -, hp⟩ := hp
      cases a with
      | Err e => simp only [Prod.mk.injEq] at hp; rw [hp.2]; exact hw
      | Ok u =>
        obtain ⟨snap, b, lb1, heq, had, hf, hp⟩ := hp
        obtain ⟨b2, lb2, hf2, e1, e2, e2p, e3, -⟩ := fill_spec lb res p
        rw [hf] at hf2; simp only [ok.injEq, Prod.mk.injEq] at hf2; obtain ⟨rfl, rfl⟩ := hf2
        have hw1 : Wf lb1 := by unfold Wf slotMeta; rw [e1, e2, e2p, e3]; exact hw
        split_ifs at hp with hb
        · obtain ⟨q, lb3, hq, hr⟩ := hp
          simp only [Prod.mk.injEq] at hr; rw [hr.2]
          refine (publish_wf ?_ hq).1
          obtain ⟨-, hcell, hst, -⟩ := liveCell_some (liveTx_some hl).1
          rw [← e1] at hcell
          have hltS : res.slot.val < S.val := by
            have := getElem?_lt hcell; rwa [array_len] at this
          have hsm : slotMeta (withMeta lb1 (UScalar.cast .Usize res.slot) snap) res.slot.val = some snap := by
            simpa [cast_u32_usize] using
              slotMeta_withMeta_self (lb := lb1) (i := UScalar.cast .Usize res.slot) (m := snap) (by rw [cast_u32_usize]; exact hltS)
          refine hw1.update rfl res.slot.val ?_ ?_
          · intro k hk; exact ⟨rfl, slotMeta_withMeta_ne (by rw [cast_u32_usize]; exact hk)⟩
          · intro x hx
            simp only [withMeta] at hx
            rw [hcell] at hx; cases hx
            have := (hw1.2 _ c hcell).1 (Or.inl hst)
            rw [hsm]
            exact ⟨fun _ => this, fun hh => by simp [hst] at hh,
              fun _ _ he => by cases he; exact had⟩
        · simp only [Prod.mk.injEq] at hp; rw [hp.2]; exact hw1

/-! ## The generic laws apply to the loopback -/

/-- Every method that the generic helpers use returns, so `publish_copy_spec` and
`deliver_copy_spec` hold for the loopback. Classic `send` is `publish_copy` by definition. -/
theorem loopback_zc_total (S B N M : Usize) : ZcTotal (zc S B N M) where
  reserve lb h m := let ⟨r, hr, _⟩ := reserve_frame_spec lb h m; ⟨r, hr⟩
  slot_mut lb t := let ⟨sr, back, hr, _⟩ := writable_spec lb t; ⟨(sr, back), hr⟩
  commit lb t w := let ⟨r, hr, _⟩ := publish_spec lb t w; ⟨r, hr⟩
  abort lb t := let ⟨rr, _, _, hr⟩ := give_up_spec lb t; ⟨_, hr⟩
  try_receive lb h mark := by
    obtain ⟨⟨r, lb'⟩, hr, -⟩ := take_spec lb h mark
    simp only [loopback.Loopback.Insts.Up_coreTransportUZeroCopyTransportCore.try_receive_loan, hr,
      bind_ok, uncurry_apply_pair]
    rcases r with _ | e
    · rename_i o; cases o <;> exact ⟨_, rfl⟩
    · exact ⟨_, rfl⟩
  view lb l := let ⟨r, hr, _⟩ := readable_spec lb l; ⟨r, hr⟩
  lease_meta lb l := ⟨_, described_spec lb l⟩
  return_loan lb l := let ⟨rr, _, _, hr⟩ := give_back_spec lb l; ⟨_, hr⟩

end UpCoreTransport
