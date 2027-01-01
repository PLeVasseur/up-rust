-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.LoopbackCores

/-!
# `up_core::loopback`: the invariant and what it gives callers

`Wf` holds for a new or cleared loopback and is preserved by every `Tx` and `Rx` operation. Under it:

* `reserve_lends_zeros`: a granted slot lends exactly the reserved length, all zero, whatever the
  slot held before.
* `unwritten_commit_reads_zeros`: committing a freshly reserved slot without writing shows only
  zeros to any receiver.
* `commit_tail_wiped`: committing zeroes all trailing bytes `[writtenLen..MTU]`, so
  `verify_loan_tail_wiped` returns `true` for the delivered loan.
* `view_of_loan`: a live loan always has borrowed metadata and payload views that agree in presence
  and length; `Internal` is never returned.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes
open loopback.Loopback.Insts

namespace UpCoreTransport

variable {S B N M : Usize}

/-- The committed length of a frame, zero for an absent payload. -/
def metaLen (m : frame.FrameMeta N M) : Nat := (m.payload_len.map (·.val)).getD 0

theorem metaLen_eq_writtenLen (m : frame.FrameMeta N M) (w : Option U32) :
    metaLen { m with payload_len := w } = (writtenLen w).val := by
  cases w <;> rfl

theorem admits_preserves_sendOK {m : frame.FrameMeta N M} {s : frame.PayloadSizing}
    {w : Option U32} (hm : SendOK m) (ha : Admits s m.payload_len w) :
    SendOK { m with payload_len := w } := by
  have hpres : w.isSome = m.payload_len.isSome := by
    cases hp : m.payload_len <;> cases w <;> simp [Admits, hp] at ha ⊢
  unfold SendOK at hm ⊢
  simpa [hpres] using hm

theorem allZeroFrom_zeroTailList (xs : List U8) (k : Nat) :
    AllZeroFrom (zeroTailList xs k) k := by
  intro j x hj hx
  unfold zeroTailList at hx
  have hlen : (xs.take k).length ≤ j := by simp [List.length_take]; omega
  rw [List.getElem?_append_right hlen] at hx
  exact List.eq_of_mem_replicate (List.mem_of_getElem? hx)

theorem zeroTailList_replicate_zero (n k : Nat) :
    zeroTailList (List.replicate n 0#u8) k = List.replicate n 0#u8 := by
  unfold zeroTailList
  rw [List.take_replicate, List.length_replicate, ← List.replicate_add]
  congr 1; omega

/-- What the bookkeeping of one slot promises about its capacity, length, and metadata. -/
def SlotWf (B : Usize) (c : lease.Cell) (mo : Option (frame.FrameMeta N M)) : Prop :=
  (c.state = .Reserved ∨ c.state = .Ready ∨ c.state = .Loaned → c.capacity.val ≤ B.val) ∧
  (c.state = .Ready ∨ c.state = .Loaned →
    c.len.val ≤ c.capacity.val ∧ ∃ m, mo = some m ∧ metaLen m = c.len.val ∧ SendOK m) ∧
  (c.state = .Reserved → ∃ m, mo = some m ∧ SendOK m)

/-- The invariant of a loopback. -/
def Wf (lb : LB S B N M) : Prop :=
  (∀ (k : Nat) e, lb.routes.val[k]? = some e → e.active = true →
    e.max_payload_len.val ≤ B.val) ∧
  ∀ (k : Nat) c, lb.lanes.cells.val[k]? = some c → SlotWf B c (slotMeta lb k)

theorem exposed_admitted {lb : LB S B N M} (hw : Wf lb) (i : Nat) (c : lease.Cell)
    (hc : lb.lanes.cells.val[i]? = some c)
    (state : c.state = .Ready ∨ c.state = .Loaned) :
    ∃ m, slotMeta lb i = some m ∧ SendOK m := by
  obtain ⟨-, m, hm, -, hv⟩ := (hw.2 i c hc).2.1 state
  exact ⟨m, hm, hv⟩

theorem reserved_admitted {lb : LB S B N M} (hw : Wf lb) (i : Nat) (c : lease.Cell)
    (hc : lb.lanes.cells.val[i]? = some c) (state : c.state = .Reserved) :
    ∃ m, slotMeta lb i = some m ∧ SendOK m :=
  (hw.2 i c hc).2.2 state

theorem slotWf_recycled {c c' : lease.Cell} (h : Recycled c c')
    (mo : Option (frame.FrameMeta N M)) : SlotWf B c' mo := by
  obtain ⟨h1, h2, h3⟩ := h.not_live
  exact ⟨fun hh => by simp_all, fun hh => by simp_all, fun hh => by simp_all⟩

/-- Changing one slot preserves `Wf` when that slot is well formed afterwards. -/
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

theorem openRoute_max {lb : LB S B N M} (hw : Wf lb) {h : frame.RouteHandle}
    {e : loopback.RouteEntry} (he : openRoute lb h = some e) : e.max_payload_len.val ≤ B.val := by
  unfold openRoute at he
  split_ifs at he with ho
  split at he
  · rename_i x hx
    split_ifs at he with hact
    cases he
    exact hw.1 _ e hx hact.1
  · cases he

/-! ## Construction, reset, and routes -/

theorem new_loopback_wf (S B N M : Usize) (o : frame.TransportOrigin) :
    ∃ lb : LB S B N M, loopback.Loopback.impl.new S B N M o = ok lb ∧ Wf lb := by
  obtain ⟨lb, h, hl, -, -, -, -, -, hr, -⟩ := loopback_new_spec S B N M o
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

theorem clear_all_wf (lb : LB S B N M) :
    ∃ lb', loopback.Loopback.impl.clear_all lb = ok lb' ∧ Wf lb' := by
  obtain ⟨lb', h, -, -, -, hcells, -, -, -, -, hroutes, -⟩ := loopback_clear_all_spec lb
  refine ⟨lb', h, ?_, ?_⟩
  · intro k e hk hx
    exact absurd (hroutes k e hk) (by simp [hx])
  · intro k c hc
    have hlt : k < lb.lanes.cells.val.length := by
      have := getElem?_lt hc; rw [array_len] at this ⊢; exact this
    obtain ⟨c', hc', hrc⟩ := hcells k (lb.lanes.cells.val[k]'hlt) (List.getElem?_eq_getElem hlt)
    rw [hc] at hc'; cases hc'
    exact slotWf_recycled hrc _

theorem bind_origin_wf {lb lb' : LB S B N M} {o : frame.TransportOrigin} {r} (hw : Wf lb)
    (hh : loopback.Loopback.impl.bind_origin lb o = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, lb2, h2, hok, herr⟩ := loopback_bind_origin_spec lb o
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  by_cases hp : LoopbackPristine lb
  · rw [(hok hp).2]; exact hw
  · rw [(herr hp).2]; exact hw

theorem admit_route_wf {lb lb' : LB S B N M} {spec : frame.RouteSpec} {st : frame.RouteSetup} {r}
    (hw : Wf lb) (h : loopback.Loopback.impl.admit_route lb spec st = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, lb2, h2, hp⟩ := admit_route_spec lb spec st
  rw [h] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases r with
  | Err e => rw [hp.1]; exact hw
  | Ok hd =>
    obtain ⟨-, -, hmax, -, -, -, i, -, -, rfl⟩ := hp
    refine ⟨?_, hw.2⟩
    intro k e hk hx
    simp only [Array.set_val_eq] at hk
    by_cases hki : k = i.val
    · subst hki; have := set_self hk; subst this; exact hmax
    · rw [set_ne _ _ hki] at hk; exact hw.1 k e hk hx

theorem prepare_tx_wf {lb lb' : LB S B N M} {spec : frame.RouteSpec} {st : frame.RouteSetup} {r}
    (hw : Wf lb) (h : Up_coreTransportTx.prepare_tx lb spec st = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, lb2, h2, hno, hyes⟩ := lb_prepare_tx_spec lb spec st
  rw [h] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases hd : (directionAllows st.direction).1 with
  | false => rw [(hno hd).2]; exact hw
  | true => exact admit_route_wf hw (hyes hd)

theorem prepare_rx_wf {lb lb' : LB S B N M} {spec : frame.RouteSpec} {st : frame.RouteSetup} {r}
    (hw : Wf lb) (h : Up_coreTransportRx.prepare_rx lb spec st = ok (r, lb')) : Wf lb' := by
  obtain ⟨r2, lb2, h2, hno, hyes⟩ := lb_prepare_rx_spec lb spec st
  rw [h] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases hd : (directionAllows st.direction).2 with
  | false => rw [(hno hd).2]; exact hw
  | true => exact admit_route_wf hw (hyes hd)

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

/-! ## Reservation, writing, abort, commit, poll, and release -/

/-- What a grant leaves behind: a live reservation of the requested length on a zeroed slot. -/
def Granted (lb' : LB S B N M) (h : frame.RouteHandle) (res : lease.TxReservation) (len : Nat) : Prop :=
  res.capacity.val = len ∧ len ≤ B.val ∧
    (∃ c, liveTx lb'.lanes res = some c ∧ c.capacity = res.capacity ∧ c.route = h) ∧
    lb'.slots.val[res.slot.val]? = some (zeroSlot B)

theorem reserve_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {m : frame.FrameMetaRef}
    {encoded_meta : Option (Slice U8)} {r}
    (hw : Wf lb) (hh : Up_coreTransportTx.reserve lb h m encoded_meta = ok (r, lb')) :
    Wf lb' ∧ ∀ res, r = .Ok res → Granted lb' h res (m.payload_len.getD 0#u32).val ∧
      ∃ mf, slotMeta lb' res.slot.val = some mf ∧ frameMetaRefView mf = m ∧ SendOK mf := by
  obtain ⟨r2, lb2, h2, rchk, hrchk, hpost⟩ := lb_reserve_spec lb h m encoded_meta
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases rchk with
  | Err e =>
    obtain ⟨rfl, rfl⟩ := hpost
    exact ⟨hw, fun _ hr => by cases hr⟩
  | Ok info =>
    rcases info with ⟨cap, acc⟩
    obtain ⟨rchk2, hrchk2, hchk⟩ := check_send_route_spec lb h m encoded_meta
    rw [hrchk] at hrchk2; simp only [ok.injEq] at hrchk2; subst hrchk2
    have hprops : cap = m.payload_len.getD 0#u32 ∧ SendOKRef m ∧ cap.val ≤ B.val := by
      cases ho : openRoute lb h with
      | none => rw [ho] at hchk; cases hchk
      | some e =>
        rw [ho] at hchk
        obtain ⟨hcap_eq, -, -, hsend, -, -, hleB, -⟩ := hchk.2.2.2.2.2.2 cap acc rfl
        exact ⟨hcap_eq, hsend, hleB⟩
    obtain ⟨rr, lt, hres, hpost⟩ := hpost
    cases rr with
    | Err e =>
      obtain ⟨rfl, rfl⟩ := hpost
      exact ⟨hw, fun _ hr => by cases hr⟩
    | Ok tok =>
      obtain ⟨rfl, hlanes, hroutes, -, hslots, -, hmeta_ne, hmeta_self, -, -⟩ := hpost
      obtain ⟨rr2, lt2, hres2, hresp⟩ := reserve_spec lb.lanes h cap
      rw [hres] at hres2; simp only [ok.injEq, Prod.mk.injEq] at hres2; obtain ⟨rfl, rfl⟩ := hres2
      obtain ⟨c, hc, -, -, ho, hg, hlocal, hrc, hcells, -, horig⟩ := hresp
      have hb : tok.slot.val < lb.lanes.cells.val.length := getElem?_lt hc
      have hltS : tok.slot.val < S.val := by rwa [array_len] at hb
      have hsb : tok.slot.val < lb.slots.val.length := by rw [array_len]; exact hltS
      obtain ⟨mf, hmf, hview⟩ := hmeta_self hltS
      have hmf_send : SendOK mf := by
        unfold SendOK
        have ha : ownedView mf.attributes = m.attributes := congrArg frame.FrameMetaRef.attributes hview
        have hp : mf.payload_len = m.payload_len := congrArg frame.FrameMetaRef.payload_len hview
        rw [ha, hp]; exact hprops.2.1
      have hself : (lb.lanes.cells.val.set tok.slot.val (reservedCell c h cap))[tok.slot.val]? =
          some (reservedCell c h cap) := List.getElem?_set_self hb
      constructor
      · refine hw.update hroutes tok.slot.val ?_ ?_
        · intro k hk
          exact ⟨by rw [hlanes, hcells]; exact set_ne _ _ hk, hmeta_ne k hk⟩
        · intro c' hc'
          rw [hlanes, hcells] at hc'
          have := set_self hc'; subst this
          exact ⟨fun _ => by simp only [reservedCell]; exact hprops.2.2,
            fun hh => by simp [reservedCell] at hh,
            fun _ => ⟨mf, hmf, hmf_send⟩⟩
      · intro res hr; cases hr
        refine ⟨⟨by rw [hrc, hprops.1], by rw [← hprops.1]; exact hprops.2.2,
          ⟨reservedCell c h cap, ?_, hrc.symm, rfl⟩, ?_⟩, mf, hmf, hview, hmf_send⟩
        · simp only [liveTx, liveCell, hlanes, ho, horig, hcells, hlocal, and_self, ↓reduceIte]
          rw [hself]; simp [reservedCell, hg, hrc]
        · rw [hslots, Array.set_val_eq, cast_u32_usize]
          exact List.getElem?_set_self hsb

/-- **No byte of an earlier frame is visible to a sender.** After a successful `reserve`, whatever
the loopback held before, `slot_mut` lends exactly the described length, all zero. -/
theorem reserve_lends_zeros {lb lb' : LB S B N M} {h : frame.RouteHandle} {m : frame.FrameMetaRef}
    {encoded_meta : Option (Slice U8)} {res : lease.TxReservation} (hw : Wf lb)
    (hh : Up_coreTransportTx.reserve lb h m encoded_meta = ok (.Ok res, lb')) :
    ∃ b back, Up_coreTransportTx.slot_mut lb' res = ok (.Ok b, back) ∧
      b.val = List.replicate (m.payload_len.getD 0#u32).val 0#u8 := by
  obtain ⟨-, hg⟩ := reserve_wf hw hh
  obtain ⟨⟨h1, h2, ⟨c, hc1, hc2, -⟩, h4⟩, -⟩ := hg res rfl
  obtain ⟨sr, back, hsm, -, hp⟩ := lb_slot_mut_spec lb' res
  rw [hc1] at hp
  obtain ⟨b, rfl, hb, -⟩ := hp _ h4 (by rw [hc2, h1]; exact h2)
  refine ⟨b, back, hsm, ?_⟩
  rw [hb, hc2, h1]
  simp only [zeroSlot, Array.repeat_val, List.take_replicate]
  congr 1; omega

theorem slot_mut_wf {lb : LB S B N M} {res : lease.TxReservation} {sr back} (hw : Wf lb)
    (hh : Up_coreTransportTx.slot_mut lb res = ok (sr, back)) (x) : Wf (back x) := by
  obtain ⟨sr2, back2, h2, hb, -⟩ := lb_slot_mut_spec lb res
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  obtain ⟨h1, h3, h3p, -, -, h4, -⟩ := hb x
  unfold Wf slotMeta; rw [h1, h3, h3p, h4]; exact hw

theorem abort_wf {lb lb' : LB S B N M} {res : lease.TxReservation} {r} (hw : Wf lb)
    (hh : Up_coreTransportTx.abort lb res = ok (r, lb')) : Wf lb' := by
  obtain ⟨rr, lt, ha, h2⟩ := lb_abort_spec lb res
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  obtain ⟨r3, t3, h3, hp⟩ := abort_spec lb.lanes res
  rw [ha] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
  cases hl : liveTx lb.lanes res with
  | none =>
    rw [hl] at hp
    obtain ⟨rfl, rfl⟩ := hp
    exact hw
  | some c =>
    rw [hl] at hp; dsimp only at hp
    obtain ⟨rfl, c', hrc, hcells, -⟩ := hp
    refine hw.update rfl res.slot.val ?_ ?_
    · intro k hk
      refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
      simp only [wiped, hcells]; exact set_ne _ _ hk
    · intro x hx
      simp only [wiped, hcells] at hx
      have := set_self hx; subst this; exact slotWf_recycled hrc _

theorem release_wf {lb lb' : LB S B N M} {loan : lease.RxLease} {r} (hw : Wf lb)
    (hh : Up_coreTransportRx.release lb loan = ok (r, lb')) : Wf lb' := by
  obtain ⟨rr, lt, ha, h2⟩ := lb_release_spec lb loan
  obtain ⟨r3, t3, h3, hp⟩ := release_spec lb.lanes loan
  rw [ha] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none =>
    rw [hl] at hp
    obtain ⟨rfl, rfl⟩ := hp
    rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨-, rfl⟩ := h2
    exact hw
  | some c =>
    rw [hl] at hp; dsimp only at hp
    obtain ⟨rfl, c', hrc, hcells, -⟩ := hp
    rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨-, rfl⟩ := h2
    refine hw.update rfl loan.slot.val ?_ ?_
    · intro k hk
      refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
      simp only [wiped, hcells]; exact set_ne _ _ hk
    · intro x hx
      simp only [wiped, hcells] at hx
      have := set_self hx; subst this; exact slotWf_recycled hrc _

/-- What a successful commit does:
* On a receiving route the slot is queued as `.Ready` with `len = writtenLen w`, its tail
  `[writtenLen w .. MTU]` is zeroed via `zero_tail`, and its metadata is updated to `w`.
* On a `SendOnly` route (no local receiver) the slot is immediately reclaimed to `.Free`, zeroed,
  and stripped of metadata. -/
theorem lb_commit_wf {lb lb' : LB S B N M} {res : lease.TxReservation} {w : Option U32} {r}
    (hw : Wf lb) (hh : Up_coreTransportTx.commit lb res w = ok (r, lb')) :
    Wf lb' ∧ (r = .Ok () → ∃ c e, liveTx lb.lanes res = some c ∧ openRoute lb c.route = some e ∧
      if (directionAllows e.direction).2 = true then
        (∀ s0, lb.slots.val[res.slot.val]? = some s0 →
          ∃ s1, lb'.slots.val[res.slot.val]? = some s1 ∧
            s1.bytes.val = zeroTailList s0.bytes.val (writtenLen w).val) ∧
        (∃ m, slotMeta lb res.slot.val = some m ∧
          slotMeta lb' res.slot.val = some { m with payload_len := w }) ∧
        (∃ c', lb'.lanes.cells.val[res.slot.val]? = some c' ∧ c'.state = .Ready ∧
          c'.len = writtenLen w ∧ c'.generation = res.generation)
      else
        lb'.slots.val = lb.slots.val.set res.slot.val (zeroSlot B) ∧
          slotMeta lb' res.slot.val = none ∧
          ∃ c', lb'.lanes.cells.val[res.slot.val]? = some c' ∧ c'.state = .Free ∧
            c'.generation.val = (res.generation.val + 1) % cycleSize) := by
  obtain ⟨r2, lb2, h2, hp⟩ := lb_commit_spec lb res w
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases hl : liveTx lb.lanes res with
  | none =>
    rw [hl] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨hw, fun h => by cases h⟩
  | some c =>
    rw [hl] at hp; dsimp only at hp
    obtain ⟨-, hcell, hst, hgen⟩ := liveCell_some (liveTx_some hl).1
    have hcl := getElem?_lt hcell
    have hml : res.slot.val < lb.metas.val.length := by rw [array_len] at hcl ⊢; exact hcl
    cases ho : openRoute lb c.route with
    | none =>
      rw [ho] at hp
      obtain ⟨lt, hab, rfl, rfl⟩ := hp
      obtain ⟨r3, t3, h3, habp⟩ := abort_spec lb.lanes res
      rw [hab] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
      rw [hl] at habp; obtain ⟨-, c', hrc, hcells, -⟩ := habp
      refine ⟨hw.update rfl res.slot.val ?_ ?_, fun h => by cases h⟩
      · intro k hk
        refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
        simp only [wiped, hcells]; exact set_ne _ _ hk
      · intro x hx
        simp only [wiped, hcells] at hx
        have := set_self hx; subst this; exact slotWf_recycled hrc _
    | some e =>
      rw [ho] at hp
      obtain ⟨m, hm_raw, had_ok, had_err⟩ := hp
      by_cases had : Admits e.sizing m.payload_len w
      swap
      · obtain ⟨lt, hab, rfl, rfl⟩ := had_err had
        obtain ⟨r3, t3, h3, habp⟩ := abort_spec lb.lanes res
        rw [hab] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
        rw [hl] at habp; obtain ⟨-, c', hrc, hcells, -⟩ := habp
        refine ⟨hw.update rfl res.slot.val ?_ ?_, fun h => by cases h⟩
        · intro k hk
          refine ⟨?_, slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)⟩
          simp only [wiped, hcells]; exact set_ne _ _ hk
        · intro x hx
          simp only [wiped, hcells] at hx
          have := set_self hx; subst this; exact slotWf_recycled hrc _
      · obtain ⟨slots1, hslots1_ne, hslots1_self, rc, lt, hcm, hpost⟩ := had_ok had
        obtain ⟨r3, t3, h3, hcp⟩ := commit_spec lb.lanes res (writtenLen w)
        rw [hcm] at h3; simp only [ok.injEq, Prod.mk.injEq] at h3; obtain ⟨rfl, rfl⟩ := h3
        rw [hl] at hcp; dsimp only at hcp
        obtain ⟨m_live, hmlive, hm_send⟩ := reserved_admitted hw res.slot.val c hcell hst
        have hpres : lb.meta_present.val[res.slot.val]? = some true ∧ m_live = m := by
          unfold slotMeta at hmlive
          rw [hm_raw] at hmlive
          cases hp0 : lb.meta_present.val[res.slot.val]? with
          | none => rw [hp0] at hmlive; cases hmlive
          | some b => cases b with
            | false => rw [hp0] at hmlive; cases hmlive
            | true => rw [hp0] at hmlive; cases hmlive; exact ⟨rfl, rfl⟩
        obtain ⟨hpres, rfl⟩ := hpres
        split_ifs at hcp with h1 h2
        · obtain ⟨rfl, c', hrc, hcells, -⟩ := hcp
          obtain ⟨rfl, rfl⟩ := hpost
          simp only [leaseConsumed, Option.isNone_none, ↓reduceIte]
          refine ⟨hw.update rfl res.slot.val ?_ ?_, fun h => by cases h⟩
          · intro k hk
            refine ⟨?_, ?_⟩
            · simp only [wiped, hcells]; exact set_ne _ _ hk
            · rw [slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)]
              simp only [slotMeta, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]
          · intro x hx
            simp only [wiped, hcells] at hx
            have := set_self hx; subst this; exact slotWf_recycled hrc _
        · obtain ⟨rfl, c', hrc, hcells, -⟩ := hcp
          obtain ⟨rfl, rfl⟩ := hpost
          simp only [leaseConsumed, Option.isNone_none, ↓reduceIte]
          refine ⟨hw.update rfl res.slot.val ?_ ?_, fun h => by cases h⟩
          · intro k hk
            refine ⟨?_, ?_⟩
            · simp only [wiped, hcells]; exact set_ne _ _ hk
            · rw [slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)]
              simp only [slotMeta, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]
          · intro x hx
            simp only [wiped, hcells] at hx
            have := set_self hx; subst this; exact slotWf_recycled hrc _
        · obtain ⟨rfl, hcells, -⟩ := hcp
          have hcap := (hw.2 _ c hcell).1 (Or.inl hst)
          have hlen_le : (writtenLen w).val ≤ c.capacity.val := by omega
          by_cases hack : lb.next_commit_ack_loss = 0#i32
          · simp only [hack, ne_eq, not_true_eq_false, ↓reduceIte] at hpost
            cases hdir : (directionAllows e.direction).2 with
            | true =>
              simp only [hdir, ↓reduceIte] at hpost
              obtain ⟨rfl, rfl⟩ := hpost
              let m' : frame.FrameMeta N M := { m_live with payload_len := w }
              let metas1 := lb.metas.set (UScalar.cast .Usize res.slot) m'
              let lb1 : LB S B N M := { lb with lanes := lt, slots := slots1, metas := metas1 }
              have hsm_ok : slotMeta lb1 res.slot.val = some m' := by
                simp only [slotMeta, lb1, metas1, Array.set_val_eq, cast_u32_usize, hpres,
                  List.getElem?_set_self hml]
              constructor
              · refine hw.update rfl res.slot.val ?_ ?_
                · intro k hk
                  exact ⟨by simp only [hcells]; exact set_ne _ _ hk,
                    by simp only [slotMeta, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]⟩
                · intro x hx
                  simp only [hcells] at hx
                  have := set_self hx; subst this
                  change SlotWf B _ (slotMeta lb1 res.slot.val)
                  rw [hsm_ok]
                  exact ⟨fun _ => hcap,
                    fun _ => ⟨hlen_le, m', rfl, metaLen_eq_writtenLen m_live w,
                      admits_preserves_sendOK hm_send had⟩,
                    fun hs => by cases hs⟩
              · intro _
                refine ⟨c, e, rfl, ho, ?_⟩
                simp only [hdir, ↓reduceIte]
                refine ⟨hslots1_self, ⟨m_live, hmlive, hsm_ok⟩,
                  { c with state := .Ready, len := writtenLen w, sequence := lb.lanes.next_sequence },
                  ?_, rfl, rfl, hgen⟩
                simp only [hcells]; exact List.getElem?_set_self hcl
            | false =>
              simp only [hdir, Bool.false_eq_true, ↓reduceIte] at hpost
              obtain ⟨d, lt', hd, rfl, rfl⟩ := hpost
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
              have hslots_set : slots1.val.set res.slot.val (zeroSlot B) =
                  lb.slots.val.set res.slot.val (zeroSlot B) := by
                apply List.ext_getElem
                · simp
                · intro k hk1 hk2
                  have hks1 : k < slots1.val.length := by simpa using hk1
                  have hks2 : k < lb.slots.val.length := by simpa using hk2
                  by_cases hki : k = res.slot.val
                  · subst hki; simp [List.getElem_set_self]
                  · simp only [List.getElem_set_ne (Ne.symm hki)]
                    have hopt := hslots1_ne k hki
                    rw [List.getElem?_eq_getElem hks1, List.getElem?_eq_getElem hks2] at hopt
                    exact Option.some.inj hopt
              constructor
              · refine hw.update rfl res.slot.val ?_ ?_
                · intro k hk
                  refine ⟨?_, ?_⟩
                  · simp only [wiped, hcells2]; exact set_ne _ _ hk
                  · rw [slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)]
                    simp only [slotMeta, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]
                · intro x hx
                  simp only [wiped, hcells2] at hx
                  have := set_self hx; subst this; exact slotWf_recycled hrc _
              · intro _
                refine ⟨c, e, rfl, ho, ?_⟩
                simp only [hdir, Bool.false_eq_true, ↓reduceIte]
                refine ⟨by simp only [wiped, Array.set_val_eq, cast_u32_usize]; exact hslots_set,
                  by let m' : frame.FrameMeta N M := { m_live with payload_len := w }
                     let metas1 := lb.metas.set (UScalar.cast .Usize res.slot) m'
                     let lb_w : LB S B N M := { lb with lanes := lt', slots := slots1, metas := metas1 }
                     simpa [cast_u32_usize, lb_w, metas1, m', hack] using
                       slotMeta_wiped_self lb_w (UScalar.cast .Usize res.slot),
                  c', by simp only [wiped, hcells2]; exact List.getElem?_set_self hcl,
                  hrc.2.2.2.2.1, by rw [hrc.2.2.2.2.2, hgen]⟩
          · simp only [ne_eq, hack, not_false_eq_true, ↓reduceIte] at hpost
            obtain ⟨rfl, hpost⟩ := hpost
            cases hdir : (directionAllows e.direction).2 with
            | true =>
              simp only [hdir, ↓reduceIte] at hpost
              subst hpost
              let m' : frame.FrameMeta N M := { m_live with payload_len := w }
              let metas1 := lb.metas.set (UScalar.cast .Usize res.slot) m'
              let lb1 : LB S B N M :=
                { lb with lanes := lt, slots := slots1, metas := metas1, next_commit_ack_loss := 0#i32 }
              have hsm_ok : slotMeta lb1 res.slot.val = some m' := by
                simp only [slotMeta, lb1, metas1, Array.set_val_eq, cast_u32_usize, hpres,
                  List.getElem?_set_self hml]
              refine ⟨?_, fun h => by cases h⟩
              refine hw.update rfl res.slot.val ?_ ?_
              · intro k hk
                exact ⟨by simp only [hcells]; exact set_ne _ _ hk,
                  by simp only [slotMeta, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]⟩
              · intro x hx
                simp only [hcells] at hx
                have := set_self hx; subst this
                change SlotWf B _ (slotMeta lb1 res.slot.val)
                rw [hsm_ok]
                exact ⟨fun _ => hcap,
                  fun _ => ⟨hlen_le, m', rfl, metaLen_eq_writtenLen m_live w,
                    admits_preserves_sendOK hm_send had⟩,
                  fun hs => by cases hs⟩
            | false =>
              simp only [hdir, Bool.false_eq_true, ↓reduceIte] at hpost
              obtain ⟨d, lt', hd, rfl⟩ := hpost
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
              refine ⟨?_, fun h => by cases h⟩
              refine hw.update rfl res.slot.val ?_ ?_
              · intro k hk
                refine ⟨?_, ?_⟩
                · simp only [wiped, hcells2]; exact set_ne _ _ hk
                · rw [slotMeta_wiped_ne (by rw [cast_u32_usize]; exact hk)]
                  simp only [slotMeta, Array.set_val_eq, cast_u32_usize, set_ne _ _ hk]
              · intro x hx
                simp only [wiped, hcells2] at hx
                have := set_self hx; subst this; exact slotWf_recycled hrc _

theorem poll_wf {lb lb' : LB S B N M} {h : frame.RouteHandle} {mark : frame.DrainMark} {r}
    (hw : Wf lb) (hh : Up_coreTransportRx.poll lb h mark = ok (r, lb')) :
    Wf lb' ∧ ∀ loan, r = .Ok (some loan) → ∃ c,
      liveCell lb'.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c ∧
      Eligible { c with state := .Ready } h mark ∧ lb'.slots = lb.slots ∧ lb'.metas = lb.metas ∧
      lb'.meta_present = lb.meta_present := by
  obtain ⟨r2, lb2, h2, hp⟩ := lb_poll_spec lb h mark
  rw [hh] at h2; simp only [ok.injEq, Prod.mk.injEq] at h2; obtain ⟨rfl, rfl⟩ := h2
  cases ho : openRoute lb h with
  | none =>
    rw [ho] at hp; obtain ⟨rfl, rfl⟩ := hp
    exact ⟨hw, fun _ h => by cases h⟩
  | some e =>
    rw [ho] at hp; dsimp only at hp
    split_ifs at hp with hd
    · obtain ⟨o, lt, ht, rfl, rfl⟩ := hp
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
          simp only [liveCell, hlocal, hlo, horig, ↓reduceIte, hcells, List.getElem?_set_self hb,
            hg, and_self]
    · obtain ⟨rfl, rfl⟩ := hp
      exact ⟨hw, fun _ h => by cases h⟩

/-- **A live `Held` loan always has borrowed metadata and payload views**, and they agree: an
absent payload views as `None`, and a present one as exactly `payload_len` bytes of the slot. -/
theorem view_of_loan {lb : LB S B N M} {loan : lease.RxLease} {c : lease.Cell} (hw : Wf lb)
    (hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (hheld : lb.slot_access.val[loan.slot.val]? = some .Held) :
    ∃ (m : frame.FrameMeta N M) (slot : loopback.Slot B), lb.slots.val[loan.slot.val]? = some slot ∧
      Up_coreTransportRx.meta lb loan = ok (.Ok (frameMetaRefView m)) ∧
      ∃ v, Up_coreTransportRx.payload lb loan = ok (.Ok v) ∧
        v.map (·.val) = m.payload_len.map (fun l => slot.bytes.val.take l.val) ∧
        v.map (·.val.length) = m.payload_len.map (·.val) := by
  obtain ⟨-, hcell, hst, -⟩ := liveCell_some hl
  have hb := getElem?_lt hcell; rw [array_len] at hb
  have hs : lb.slots.val[loan.slot.val]? = some (lb.slots.val[loan.slot.val]'(by rw [array_len]; exact hb)) :=
    List.getElem?_eq_getElem _
  generalize lb.slots.val[loan.slot.val]'(by rw [array_len]; exact hb) = slot at hs
  obtain ⟨w1, w2, _⟩ := hw.2 _ c hcell
  obtain ⟨hclen, m, hm, hlen, _⟩ := w2 (Or.inr hst)
  have hcap := w1 (Or.inr (Or.inr hst))
  refine ⟨m, slot, hs, by rw [lb_meta_spec, hl, hm], ?_⟩
  obtain ⟨r, hr, hp⟩ := lb_payload_spec lb loan
  rw [hl, hheld, hm] at hp; dsimp only at hp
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

/-- **A live `SourceAccess` loan refuses direct `payload` borrowing** with `FailedPrecondition`. -/
theorem source_access_payload_refused {lb : LB S B N M} {loan : lease.RxLease} {c : lease.Cell}
    (hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (hsrc : lb.slot_access.val[loan.slot.val]? = some .SourceAccess) :
    Up_coreTransportRx.payload lb loan = ok (.Err (codeOf .FailedPrecondition)) := by
  obtain ⟨r, hr, hp⟩ := lb_payload_spec lb loan
  rw [hl, hsrc] at hp
  subst hp
  exact hr

/-- **A live loan always yields valid `LeaseEvidence`** whose `initialized_len ≤ extent`. -/
theorem evidence_of_loan {lb : LB S B N M} {loan : lease.RxLease} {c : lease.Cell} (hw : Wf lb)
    (hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c) :
    ∃ ev, Up_coreTransportRx.lease_evidence lb loan = ok (.Ok ev) ∧
      frame.LeaseEvidence.impl.is_valid ev = ok true ∧
      ev.payload_align = loopback.LOOPBACK_ALIGN ∧
      ev.extent = c.capacity ∧ ev.initialized_len = c.len ∧ ev.generation = loan.generation := by
  obtain ⟨-, hcell, hst, -⟩ := liveCell_some hl
  have hb : loan.slot.val < lb.slot_access.val.length := by
    have := getElem?_lt hcell; rw [array_len] at this ⊢; exact this
  have ha : lb.slot_access.val[loan.slot.val]? = some (lb.slot_access.val[loan.slot.val]'hb) :=
    List.getElem?_eq_getElem hb
  have hle : c.len.val ≤ c.capacity.val := ((hw.2 _ c hcell).2.1 (Or.inr hst)).1
  have hle_u : c.len ≤ c.capacity := by scalar_tac
  let ev : frame.LeaseEvidence :=
    { payload_align := loopback.LOOPBACK_ALIGN, extent := c.capacity,
      initialized_len := c.len, generation := loan.generation,
      access_class := lb.slot_access.val[loan.slot.val]'hb }
  refine ⟨ev, by rw [lb_lease_evidence_spec, hl, ha], ?_, rfl, rfl, rfl, rfl⟩
  rw [lease_evidence_is_valid_spec]
  simp only [evidenceValid, ev, loopback.LOOPBACK_ALIGN, hle_u, decide_true, Bool.and_true]
  rfl

/-- **Committing without a write shows only zeros.** Reserve on any route of any well-formed
loopback, whatever its slots held before, and commit. As long as nobody writes to the slot,
every received payload view on a `Held` loan consists of zeros. -/
theorem unwritten_commit_reads_zeros {lb0 lb1 lb2 lb3 : LB S B N M} {h : frame.RouteHandle}
    {m : frame.FrameMetaRef} {encoded_meta : Option (Slice U8)} {res : lease.TxReservation}
    {w : Option U32} {loan : lease.RxLease} {c : lease.Cell} (hw : Wf lb0)
    (hr : Up_coreTransportTx.reserve lb0 h m encoded_meta = ok (.Ok res, lb1))
    (hc : Up_coreTransportTx.commit lb1 res w = ok (.Ok (), lb2))
    (hw3 : Wf lb3) (hs : lb3.slots.val[res.slot.val]? = lb2.slots.val[res.slot.val]?)
    (hslot : loan.slot = res.slot)
    (hl : liveCell lb3.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (hheld : lb3.slot_access.val[loan.slot.val]? = some .Held) :
    ∃ v, Up_coreTransportRx.payload lb3 loan = ok (.Ok v) ∧ ∀ b ∈ v, ∀ x ∈ b.val, x = 0#u8 := by
  obtain ⟨hw1, hg⟩ := reserve_wf hw hr
  obtain ⟨⟨-, -, -, hz⟩, -⟩ := hg res rfl
  obtain ⟨_, _, _, _, hpub⟩ := (lb_commit_wf hw1 hc).2 rfl
  have hz2 : ∃ s2, lb2.slots.val[res.slot.val]? = some s2 ∧ s2.bytes.val = List.replicate B.val 0#u8 := by
    split_ifs at hpub with hdir
    · obtain ⟨s1, hs1, hbytes⟩ := hpub.1 (zeroSlot B) hz
      refine ⟨s1, hs1, ?_⟩
      rw [hbytes]; simp only [zeroSlot, Array.repeat_val, zeroTailList_replicate_zero]
    · refine ⟨zeroSlot B, ?_, by simp [zeroSlot]⟩
      rw [hpub.1]; exact List.getElem?_set_self (getElem?_lt hz)
  obtain ⟨s2, hs2, hs2_zero⟩ := hz2
  rw [hs2, ← hslot] at hs
  obtain ⟨md, slot, hs', -, v, hv, hbytes, -⟩ := view_of_loan hw3 hl hheld
  rw [hs] at hs'; cases hs'
  refine ⟨v, hv, ?_⟩
  intro b hb x hx
  cases hb
  cases hp : md.payload_len with
  | none => rw [hp] at hbytes; cases hbytes
  | some l =>
    rw [hp] at hbytes
    simp only [Option.map_some, Option.some.injEq] at hbytes
    rw [hbytes, hs2_zero] at hx
    exact List.eq_of_mem_replicate (List.mem_of_mem_take hx)

/-- **Committing zeroes every trailing byte `[writtenLen..MTU]`.** After any successful commit on
a receiving route, once the queued slot is polled into a live loan, `verify_loan_tail_wiped`
returns `true`. -/
theorem commit_tail_wiped {lb1 lb2 lb3 : LB S B N M} {res : lease.TxReservation}
    {w : Option U32} {loan : lease.RxLease} {c : lease.Cell} (hw1 : Wf lb1)
    (hc : Up_coreTransportTx.commit lb1 res w = ok (.Ok (), lb2))
    (hw3 : Wf lb3) (hs : lb3.slots.val[res.slot.val]? = lb2.slots.val[res.slot.val]?)
    (hslot : loan.slot = res.slot)
    (hl : liveCell lb3.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (hlen : c.len = writtenLen w)
    (hrecv : ∀ c0 e, liveTx lb1.lanes res = some c0 → openRoute lb1 c0.route = some e →
      (directionAllows e.direction).2 = true) :
    loopback.Loopback.impl.verify_loan_tail_wiped lb3 loan = ok true := by
  obtain ⟨c0, e, hlive0, hopen0, hpub⟩ := (lb_commit_wf hw1 hc).2 rfl
  have hd := hrecv c0 e hlive0 hopen0
  simp only [hd, ↓reduceIte] at hpub
  obtain ⟨-, hcell0, -, -⟩ := liveCell_some (liveTx_some hlive0).1
  have hsl0 : res.slot.val < lb1.slots.val.length := by
    have := getElem?_lt hcell0; rw [array_len] at this ⊢; exact this
  obtain ⟨s1, hs1, hs1_bytes⟩ := hpub.1 (lb1.slots.val[res.slot.val]'hsl0) (List.getElem?_eq_getElem hsl0)
  obtain ⟨-, hcell3, hst3, -⟩ := liveCell_some hl
  obtain ⟨w1, w2, _⟩ := hw3.2 _ c hcell3
  have hleB : c.len.val ≤ B.val := le_trans (w2 (Or.inr hst3)).1 (w1 (Or.inr (Or.inr hst3)))
  obtain ⟨b, hb, hb_iff⟩ := verify_loan_tail_wiped_spec lb3 loan
  have htrue : b = true := hb_iff.mpr ⟨c, s1, hl, hleB, by rw [hslot, hs, hs1],
    by rw [hs1_bytes, hlen]; exact allZeroFrom_zeroTailList _ _⟩
  rw [htrue] at hb; exact hb

end UpCoreTransport