-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Refine
import UpCoreTransport.Loan
import UpCoreAttributes.Witness

/-!
# Concrete values that satisfy the premises of the transport theorems

A table with one reservation, one queued frame and one loan each, the pool that the specification has
in the same state, and a loopback around them. The specification's route handle passes `setup`, so
these are states that the specification itself admits.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Transport
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport.NonVacuity

/-! ## The specification's side -/

/-- A Publish on a zero-copy route of two slots of eight bytes. -/
def specRoute : Transport.Route :=
  { number := 7, source := ⟨"", 10, 1, 1, 32769⟩, storage := .zeroCopy, maxBytes := 8 }
def specCap : Capability := { storage := .zeroCopy }
def specHandle : Transport.Handle := ⟨specRoute, specCap, by decide⟩
def attrs : Transport.Message :=
  { id := ⟨0x0189c7a68a3c7123, 0xb456789abcdef012⟩, kind := .publish, source := specRoute.source,
    encoding := some 1, payload := some [65,66,67,68] }

/-- The slot that `grant` creates for four bytes. -/
def specSlot : ZeroCopy.Slot :=
  { requested := 4, extent := 8, sample := { message := { attrs with payload := none }, owned := some 8 } }
def poolOf (first : ZeroCopy.Cell) (closed : Bool := false) : ZeroCopy.Pool :=
  { bound := (specRoute, specCap), cells := [first, {}], port := { closed } }

theorem bound (first : ZeroCopy.Cell) (closed : Bool) : Bound specHandle (poolOf first closed) :=
  ⟨rfl, rfl⟩

/-! ## The Rust side -/

def route : frame.RouteHandle := ⟨1#u32, 0#u32, 0#u32⟩
def cellIn (st : lease.LeaseState) : lease.Cell := ⟨st, 0#u64, route, 4#u32, 4#u32, 0#u64⟩
/-- A table of origin 1 with slot 0 in state `st` and slot 1 never used. -/
def tableIn (st : lease.LeaseState) : lease.LeaseTable 2#usize :=
  ⟨1#u32, Array.make 2#usize [cellIn st, freshCell], 1#u64⟩
def tx : lease.TxReservation := ⟨true, 1#u32, 0#u32, 0#u64, 4#u32⟩
def loan : lease.RxLease := ⟨true, 1#u32, 0#u32, 0#u64⟩

def setup : frame.RouteSetup :=
  ⟨.DirectTrustedSealed, .Bidirectional, 8#u32, 8#u32, none, .Bounded⟩
def openedRoute : loopback.RouteEntry :=
  openEntry 0#u32 setup 3#u16 (some UpCoreAttributes.NonVacuity.topicUri) none
/-- This fixture is a structurally valid four-byte description with a bad trace. -/
def badTrace : frame.FrameMeta 4#usize 4#usize :=
  ⟨UpCoreAttributes.Witness.ownedHeader, some 4#u32, 3#u16⟩

open UpCoreAttributes.NonVacuity (topicUri replyUri methodUri row gherkinRows gherkinRows_not_v7)
open UpCoreUuid.Witness (idA)

def body4 : Slice U8 := Slice.from [65#u8,66#u8,67#u8,68#u8] (by scalar_tac)

def publish4 (id : uuid.UUID) : frame.FrameMeta 4#usize 4#usize :=
  ⟨⟨some .Publish, some id, some topicUri, none, 0#i32, 0#u32, none, emptyTokenSlot 4#usize,
    none, none, none, some 1#u16⟩, some 4#u32, 3#u16⟩

def meta4 := publish4 idA
def badId := publish4 (row 0x60#u8 0x80#u8)

def badCorrelation : frame.FrameMeta 4#usize 4#usize :=
  ⟨⟨some .Response, some idA, some methodUri, some replyUri, 5#i32, 1000#u32, none,
    emptyTokenSlot 4#usize, some (row 0x60#u8 0x80#u8), none, none, some 1#u16⟩, some 4#u32, 3#u16⟩

set_option maxRecDepth 8000
set_option maxHeartbeats 4000000

theorem meta4_admitted : SendOK meta4 := by decide
theorem meta4_agrees : MessageAgrees meta4 attrs := by unfold MessageAgrees; decide
theorem projected_publish_valid : attrs.valid = true := by decide
theorem projected_bad_ids_invalid : ∀ u ∈ gherkinRows,
    ({ attrs with id := transportId (UpCoreUuid.absUuid u) } :
        Transport.Message).valid = false := by decide
theorem meta4_shape : Describes meta4 (some body4) := rfl
theorem badId_shape : FrameWf badId ∧ Describes badId (some body4) := ⟨rfl,rfl⟩
theorem badId_refused : ¬ SendOK badId := by decide
theorem badTrace_refused : ¬ SendOK badTrace := by decide
theorem badCorrelation_refused : ¬ SendOK badCorrelation := by decide
theorem badId_is_only_difference :
    {badId.attributes with id := meta4.attributes.id} = meta4.attributes ∧
      badId.payload_len = meta4.payload_len ∧ badId.format = meta4.format := ⟨rfl,rfl,rfl⟩

theorem all_bad_ids_refused (u : uuid.UUID) (hu : u ∈ gherkinRows) :
    frame.FrameMeta.impl.validate_for_send (publish4 u) = ok (.Err (codeOf .InvalidArgument)) := by
  have bad : ¬ SendOK (publish4 u) := by
    intro h
    unfold SendOK UPProtocol.Basics.valid at h
    have hID := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp h).1).1
    have yes : (UpCoreUuid.absUuid u).isV7 = true := (Bool.and_eq_true_iff.mp hID).2
    rw [gherkinRows_not_v7 u hu] at yes; cases yes
  rw [validate_for_send_spec, ite_eq_right bad]

def zeros : loopback.Slot 8#usize := zeroSlot 8#usize

/-- A loopback whose slot 0 is in state `st`, with route 0 as given. -/
def busIn (st : lease.LeaseState) (entry : loopback.RouteEntry) : LB 2#usize 8#usize 4#usize 4#usize :=
  ⟨tableIn st, Array.make 2#usize [zeros, zeros], Array.make 2#usize [meta4, emptyFrame 4#usize 4#usize],
    Array.make 2#usize [true, false], Array.make 2#usize [true, false], Array.make 2#usize [entry, freshEntry],
    0#u16, 0#u16, 0#u32, 0#u32⟩
def opened : loopback.RouteEntry := openedRoute
def closed : loopback.RouteEntry := closedEntry 1#u32

/-! ## The premises hold -/

theorem rel_free : PoolRel (tableIn .Free) (poolOf {}) :=
  .cons ⟨rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)
theorem rel_reserved (c : Bool) : PoolRel (tableIn .Reserved) (poolOf ⟨1, .writer specSlot⟩ c) :=
  .cons ⟨⟨by decide,rfl⟩, _, rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)
theorem rel_loaned : PoolRel (tableIn .Loaned) (poolOf ⟨1, .shared attrs⟩) :=
  .cons ⟨⟨by decide,rfl⟩, _, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)

theorem tx_live : liveTx (tableIn .Reserved) tx =
    some (cellIn .Reserved) := rfl
theorem loan_live : liveCell (tableIn .Loaned) loan.is_local loan.origin loan.slot.val loan.generation .Loaned =
    some (cellIn .Loaned) := rfl
theorem route_open (st) : openRoute (busIn st opened) route = some openedRoute := rfl
theorem route_closed (st) : openRoute (busIn st closed) route = none := rfl
theorem closed_before (st) : ClosedBefore (busIn st closed) route := ⟨rfl, closed, rfl, by decide⟩

theorem meta4_wf : FrameWf meta4 := rfl
theorem bounded_route : specRoute.fixed = true ↔ frame.PayloadSizing.Bounded = .Fixed := by
  simp [specRoute]

/-- The queue of the specification's receiver when slot 0 waits on `route`. -/
def ticket : Ticket := ⟨keyOf specHandle 0#u32 0#u64, 0⟩
def port : Port := { queued := [ticket] }

theorem queue_rel : QueueRel specHandle (tableIn .Ready) route 5#u64 (port.queue 0) where
  sound := by
    intro k hk
    have : k = ticket := by simpa [port, Port.queue, ticket] using hk
    subst this
    exact ⟨0#u32, cellIn .Ready, rfl, rfl, rfl, rfl, by decide⟩
  complete := by
    intro i c hc he
    match i with
    | 0 => exact ⟨ticket, by simp [port, Port.queue, ticket], rfl⟩
    | 1 =>
      have : c = freshCell := by
        have h : (tableIn .Ready).cells.val[1]? = some freshCell := rfl
        rw [h] at hc; cases hc; rfl
      subst this; exact absurd he.1 (by simp [freshCell])
    | n + 2 =>
      have h : (tableIn .Ready).cells.val[n + 2]? = none := rfl
      rw [h] at hc; cases hc
  ordered := by
    have : port.queue 0 = [ticket] := by simp [port, Port.queue, ticket]
    rw [this]; exact List.pairwise_singleton _ _

/-- The invariant holds for a loopback that holds a reservation. -/
theorem bus_wf : Wf (busIn .Reserved opened) := by
  constructor
  · intro k e hk hx
    match k with
    | 0 => cases hk; decide
    | 1 => cases hk; simp [freshEntry] at hx
    | n + 2 => cases hk
  · intro k c hc
    match k with
    | 0 =>
      cases hc
      exact ⟨fun _ => by decide, fun h => by simp [cellIn] at h,
        fun _ _ he => by cases he; exact meta4_admitted⟩
    | 1 => cases hc; simp [SlotWf, freshCell]
    | n + 2 => cases hc

/-- Two fresh tables of different origin reserve the same slot at the same generation, and neither
accepts the other's token. -/
theorem fresh_tables_do_not_share_tokens (len : U32) :
    ∃ a b ta tb, lease.LeaseTable.impl.reserve (tableIn .Free) route 4#u32 = ok (.Ok a, ta) ∧
      lease.LeaseTable.impl.reserve { tableIn .Free with origin := 2#u32 } route 4#u32 = ok (.Ok b, tb) ∧
      a.slot.val = b.slot.val ∧ a.generation = b.generation ∧
      lease.LeaseTable.impl.commit ta b len = ok (.Err (rejectTx ta.origin b), ta) ∧
      lease.LeaseTable.impl.commit tb a len = ok (.Err (rejectTx tb.origin a), tb) := by
  have key : ∀ o : U32, ∃ r t, lease.LeaseTable.impl.reserve { tableIn .Free with origin := o } route 4#u32 =
      ok (.Ok r, t) ∧ r.slot.val = 0 ∧ r.generation = 0#u64 ∧ r.origin = o ∧ t.origin = o := by
    intro o
    obtain ⟨r, t, h, hp⟩ := reserve_spec { tableIn .Free with origin := o } route 4#u32
    have h0 : ({ tableIn .Free with origin := o } : lease.LeaseTable 2#usize).cells.val[0]? =
        some (cellIn .Free) := rfl
    cases r with
    | Err e =>
      exfalso
      obtain ⟨-, ⟨-, hn⟩ | ⟨-, hn⟩⟩ := hp
      · exact hn 0 _ h0 rfl
      · exact absurd hn (by decide)
    | Ok r =>
      obtain ⟨c, hc, -, hfirst, ho, hg, -, -, -, -, hot⟩ := hp
      have hz : r.slot.val = 0 := by
        by_contra hne
        exact hfirst 0 _ (by omega) h0 rfl
      rw [hz, h0] at hc; cases hc
      exact ⟨r, t, h, hz, hg, ho, hot⟩
  obtain ⟨a, ta, ha, sa, ga, oa, ota⟩ := key 1#u32
  obtain ⟨b, tb, hb, sb, gb, ob, otb⟩ := key 2#u32
  refine ⟨a, b, ta, tb, ha, hb, by rw [sa, sb], by rw [ga, gb], ?_, ?_⟩
  · exact (foreign_reservation_refused ta b len (by rw [ob, ota]; decide)).2.1
  · exact (foreign_reservation_refused tb a len (by rw [oa, otb]; decide)).2.1

/-! ## Concrete branches, in addition to the per-declaration witness applications -/

theorem valid_guard :
    frame.FrameMeta.impl.validate_for_send meta4 = ok (.Ok ()) :=
  (validate_for_send_iff _).2 meta4_admitted

theorem invalid_direct :
    loopback.Loopback.impl.reserve_frame (busIn .Free opened) route badId =
      ok (.Err (codeOf .InvalidArgument), busIn .Free opened) :=
  reserve_rejected _ _ _ badId_refused

theorem closed_precedes_invalid :
    loopback.Loopback.impl.reserve_frame (busIn .Free closed) route badId =
      ok (.Err (codeOf .NotFound), busIn .Free closed) :=
  reserve_rejected _ _ _ badId_refused

/-- A length-only grant has no frame to seal until the handoff succeeds. -/
def heldRoom : LB 2#usize 8#usize 4#usize 4#usize :=
  { busIn .Reserved opened with meta_present := Array.make 2#usize [false, false] }

theorem room_cannot_seal :
    loopback.Loopback.impl.seal heldRoom 0#usize .Bounded true (some 4#u32) =
      ok (false,heldRoom) := by
  apply (seal_spec heldRoom 0#usize .Bounded (some 4#u32)).2
  intro m hm
  change none = some m at hm
  cases hm

theorem invalid_owned :
    loopback.Loopback.impl.hand_off heldRoom tx badId (some body4) =
      ok (.Err ⟨codeOf .InvalidArgument, .NotExposed, some tx⟩,heldRoom) :=
  hand_off_rejected _ _ _ _ (cellIn .Reserved) openedRoute tx_live rfl rfl badId_refused

theorem invalid_copy (m : frame.FrameMeta 4#usize 4#usize) (bad : ¬ SendOK m) :
    transport.publish_copy (zc 2#usize 8#usize 4#usize 4#usize) (busIn .Free opened)
        route m (some body4) = ok (.Err (notExposed (codeOf .InvalidArgument)),busIn .Free opened) :=
  publish_rejected _ (loopback_zc_total _ _ _ _) _ _ _ _ (.inr bad)

theorem wrong_correlation_copy : type_of% (invalid_copy badCorrelation badCorrelation_refused) :=
  invalid_copy badCorrelation badCorrelation_refused
theorem wrong_trace_copy : type_of% (invalid_copy badTrace badTrace_refused) :=
  invalid_copy badTrace badTrace_refused

theorem mismatch_copy :
    transport.publish_copy (zc 2#usize 8#usize 4#usize 4#usize) (busIn .Free opened)
        route meta4 none = ok (.Err (notExposed (codeOf .InvalidArgument)),busIn .Free opened) :=
  publish_rejected _ (loopback_zc_total _ _ _ _) _ _ _ _ (.inl (by simp [Describes,meta4,publish4]))

theorem meta4_matches : Matches openedRoute meta4 := ⟨rfl,rfl,trivial⟩

theorem meta4_wellformed : EndpointsWf meta4.attributes.source meta4.attributes.sink := by
  constructor
  · intro u hu
    change u ∈ some topicUri at hu
    cases hu
    constructor <;> decide
  · intro u hu
    cases hu

theorem prepared : Prepared openedRoute specRoute := ⟨meta4_wellformed,rfl,rfl,rfl,rfl,rfl⟩

def written : ZeroCopy.Slot :=
  { requested := 4, extent := 4, length := some 4, surrendered := [0,0,0,0]
    sample := { message := attrs, owned := some 4, library := [(0,.wire),(1,.wire),(2,.wire),(3,.wire)] } }

/-- Execute the entire open-success refinement with an initialized serialized writer,
a valid published header and a real receiver. -/
theorem actual_commit_and_submit :
    let p := poolOf ⟨1,.writer written⟩
    let k := poolKey specHandle p tx.slot tx.generation
    ∃ b, loopback.Loopback.Insts.Up_coreTransportUZeroCopyTransportCore.commit_loan
        (busIn .Reserved opened) tx (some 4#u32) = ok (.Ok (),b) ∧
      (ZeroCopy.submit specHandle p k k.route .normal).1 = .ok := by
  let p := poolOf ⟨1,.writer written⟩
  obtain ⟨b,hb,-,-,-,-,hs⟩ := zc_commit_and_submit (lb := busIn .Reserved opened)
    (p := p) (h := specHandle) tx (some 4#u32) .normal (cellIn .Reserved) openedRoute meta4
    written tx_live rfl rfl rfl meta4_admitted ⟨meta4_matches, by simp [SealOK, Admits, meta4, publish4]⟩
    (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def]) (bound _ _) rfl ⟨by decide,rfl,rfl⟩ meta4_agrees rfl
    prepared meta4_wellformed projected_publish_valid rfl rfl rfl
  exact ⟨b,hb,congrArg Prod.fst hs⟩

theorem actual_grant :
    ∃ r b, loopback.Loopback.impl.reserve_frame (busIn .Free opened) route meta4 = ok (.Ok r,b) := by
  obtain ⟨r,b,hr,_,hp⟩ := zc_reserve_refines_grant (lb := busIn .Free opened) (p := poolOf {})
    (h := specHandle) rel_free (bound _ _) (by decide) route meta4 attrs meta4_admitted
    meta4_agrees (by simp [route_open, poolOf])
    (by intro e he; rw [route_open] at he; cases he; exact ⟨rfl,meta4_matches,rfl⟩)
  cases r with
  | Ok t => exact ⟨t,b,hr⟩
  | Err e =>
    obtain ⟨_, _, _, _, _, _, c, _, hc⟩ := hp
    have g : ZeroCopy.grant specHandle (poolOf {}) (metaLen meta4) attrs =
        .ok (keyOf specHandle 0#u32 0#u64, poolOf ⟨1,.writer specSlot⟩) := rfl
    rw [g] at hc; cases hc

theorem actual_write :
    ∃ b, loopback.Loopback.impl.fill (busIn .Reserved opened) tx (some body4) = ok (true,b) := by
  obtain ⟨f,b,hf,_,_,_,_,_,hp⟩ := fill_spec (busIn .Reserved opened) tx (some body4)
  obtain ⟨rfl,_⟩ := hp body4 (cellIn .Reserved) zeros rfl tx_live rfl (by decide) (by decide)
  exact ⟨b,hf⟩

theorem actual_abort :
    ∃ b, loopback.Loopback.impl.give_up (busIn .Reserved opened) tx = ok (.Ok (),b) := by
  obtain ⟨r,t,ha,hg⟩ := give_up_spec (busIn .Reserved opened) tx
  obtain ⟨r',t',ha',hp⟩ := abort_spec (tableIn .Reserved) tx
  change lease.LeaseTable.impl.abort (tableIn .Reserved) tx = _ at ha
  rw [ha] at ha'
  simp only [ok.injEq, Prod.mk.injEq] at ha'
  obtain ⟨rfl,rfl⟩ := ha'
  rw [tx_live] at hp
  obtain ⟨rfl,_⟩ := hp
  exact ⟨_,hg⟩

theorem actual_commit :
    ∃ b, loopback.Loopback.impl.publish (busIn .Reserved opened) tx (some 4#u32) = ok (.Ok (),b) := by
  obtain ⟨r,hr,hp⟩ := publish_spec (busIn .Reserved opened) tx (some 4#u32)
  have hl : liveTx (busIn .Reserved opened).lanes tx =
      some (cellIn .Reserved) := tx_live
  rw [hl] at hp
  dsimp only at hp
  have ho : openRoute (busIn .Reserved opened) (cellIn .Reserved).route = some openedRoute := rfl
  rw [ho] at hp
  obtain ⟨q,t,hc,hq⟩ := hp.2 meta4 rfl ⟨meta4_matches, by simp [SealOK, Admits, meta4, publish4]⟩
  obtain ⟨q',t',hc',h⟩ := commit_spec (tableIn .Reserved) tx 4#u32
  change lease.LeaseTable.impl.commit (tableIn .Reserved) tx 4#u32 = _ at hc
  rw [hc] at hc'
  simp only [ok.injEq, Prod.mk.injEq] at hc'
  obtain ⟨rfl,rfl⟩ := hc'
  rw [tx_live] at h
  simp only [show ¬ (cellIn .Reserved).capacity.val < (4#u32).val from by decide,
    show (tableIn .Reserved).next_sequence.val ≠ U64.max from by
      change 1 ≠ U64.max
      simp [U64.max, U64.numBits_def], ↓reduceIte] at h
  have hrecv : (directionAllows openedRoute.direction).2 = true := rfl
  rw [h.1, hrecv] at hq
  simp only [Bool.true_eq_false, and_false, ↓reduceIte] at hq
  rw [hq] at hr
  exact ⟨_,hr⟩

def sendOnlySetup : frame.RouteSetup :=
  ⟨.DirectTrustedSealed, .SendOnly, 8#u32, 8#u32, none, .Bounded⟩
def sendOnlyRoute : loopback.RouteEntry :=
  openEntry 0#u32 sendOnlySetup 3#u16 (some UpCoreAttributes.NonVacuity.topicUri) none
def openedSendOnly : loopback.RouteEntry := sendOnlyRoute
def dirtySlot : loopback.Slot 8#usize := ⟨Array.repeat 8#usize 0xA5#u8⟩
def dirtySendOnlyBus : LB 2#usize 8#usize 4#usize 4#usize :=
  { busIn .Reserved openedSendOnly with slots := Array.make 2#usize [dirtySlot, zeros] }

theorem dirtySendOnlyBus_wf : Wf dirtySendOnlyBus := by
  constructor
  · intro k e hk hx
    match k with
    | 0 => cases hk; decide
    | 1 => cases hk; simp [freshEntry] at hx
    | n + 2 => cases hk
  · intro k c hc
    match k with
    | 0 =>
      cases hc
      exact ⟨fun _ => by decide, fun h => by simp [cellIn] at h,
        fun _ _ he => by cases he; exact meta4_admitted⟩
    | 1 => cases hc; simp [SlotWf, freshCell]
    | n + 2 => cases hc

/-- Concrete non-vacuous witness for `SendOnly` publication: publishing on a `SendOnly`
route with dirty payload bytes succeeds, preserves `Wf`, immediately reclaims the slot
to `.Free` at the next generation, wipes its payload and metadata, and restores all
free slots. -/
theorem actual_send_only_reclaim :
    ∃ b, loopback.Loopback.impl.publish dirtySendOnlyBus tx (some 4#u32) = ok (.Ok (), b) ∧
      Wf b ∧
      b.slots.val[0]? = some zeros ∧
      slotMeta b 0 = none ∧
      (∃ c, b.lanes.cells.val[0]? = some c ∧ c.state = .Free ∧ c.generation.val = 1) ∧
      loopback.Loopback.impl.free_slots b = ok 2#usize := by
  obtain ⟨r, hr, hp⟩ := publish_spec dirtySendOnlyBus tx (some 4#u32)
  have hl : liveTx dirtySendOnlyBus.lanes tx = some (cellIn .Reserved) := tx_live
  rw [hl] at hp
  dsimp only at hp
  have ho : openRoute dirtySendOnlyBus (cellIn .Reserved).route = some sendOnlyRoute := rfl
  rw [ho] at hp
  have hmatch : Matches sendOnlyRoute meta4 := ⟨rfl, rfl, trivial⟩
  obtain ⟨q, t, hc, hq⟩ := hp.2 meta4 rfl ⟨hmatch, by simp [SealOK, Admits, meta4, publish4]⟩
  obtain ⟨q', t', hc', hcp⟩ := commit_spec (tableIn .Reserved) tx 4#u32
  change lease.LeaseTable.impl.commit (tableIn .Reserved) tx 4#u32 = _ at hc
  rw [hc] at hc'
  simp only [ok.injEq, Prod.mk.injEq] at hc'
  obtain ⟨rfl, rfl⟩ := hc'
  rw [tx_live] at hcp
  simp only [show ¬ (cellIn .Reserved).capacity.val < (4#u32).val from by decide,
    show (tableIn .Reserved).next_sequence.val ≠ U64.max from by
      change 1 ≠ U64.max
      simp [U64.max, U64.numBits_def], ↓reduceIte] at hcp
  obtain ⟨rfl, hcells, -⟩ := hcp
  have hdir : (directionAllows sendOnlyRoute.direction).2 = false := rfl
  simp only [hdir, and_self, ↓reduceIte] at hq
  obtain ⟨d, lt', hd, hreq⟩ := hq
  rw [hreq] at hr
  obtain ⟨hw', hpost⟩ := publish_wf dirtySendOnlyBus_wf hr
  obtain ⟨c0, e0, hl0, ho0, hrec⟩ := hpost rfl
  rw [hl] at hl0; cases hl0
  rw [ho] at ho0; cases ho0
  simp only [hdir, Bool.false_eq_true, ↓reduceIte] at hrec
  obtain ⟨hslots, hmetas, c', hc', hfree, hgen⟩ := hrec
  obtain ⟨d2, lt2, hd2, -, -, hdp⟩ := discard_spec t tx.slot (cellIn .Reserved).route
  rw [hd] at hd2; simp only [ok.injEq, Prod.mk.injEq] at hd2; obtain ⟨rfl, rfl⟩ := hd2
  have hcell0 : t.cells.val[tx.slot.val]? =
      some { cellIn .Reserved with state := .Ready, len := 4#u32, sequence := 1#u64 } := by
    rw [hcells]; rfl
  rw [hcell0] at hdp
  simp only [and_self, ↓reduceIte] at hdp
  obtain ⟨rfl, c1, hrc, hcells'⟩ := hdp
  have hlt' : lt'.cells.val = [c1, freshCell] := by
    rw [hcells', hcells]; rfl
  obtain ⟨n, hn, hnv⟩ := loopback_free_slots_spec (wiped { dirtySendOnlyBus with lanes := lt' } (UScalar.cast .Usize tx.slot))
  have hfree2 : n = 2#usize := by
    apply UScalar.eq_of_val_eq
    rw [hnv]
    change freeCount lt'.cells.val = 2
    rw [hlt']
    simp [freeCount, hrc.2.2.2.2.1, freshCell]
  subst hfree2
  refine ⟨_, hr, hw', ?_, hmetas, ⟨c', hc', hfree, by simpa [tx, cycleSize] using hgen⟩, hn⟩
  rw [hslots]; rfl

theorem actual_receive :
    ∃ (l : lease.RxLease) (b : LB 2#usize 8#usize 4#usize 4#usize),
      loopback.Loopback.Insts.Up_coreTransportUZeroCopyTransportCore.try_receive_loan
        (busIn .Ready opened) route 5#u64 = ok (.Ok (.Frame l), b) := by
  obtain ⟨r,b,hr,k,s,ht,hk⟩ := zc_try_receive_refines_takeNext (lb := busIn .Ready opened)
    route 5#u64 (by decide) specHandle port 0 (route_open _) rfl rfl rfl rfl rfl queue_rel
  have ht' : (takeNext specHandle port 0 false).toOption.map Prod.fst = some (some ticket) := rfl
  rw [ht] at ht'
  change some k = some (some ticket) at ht'
  cases ht'
  cases r with
  | Frame l => exact ⟨l,b,hr⟩
  | Empty => cases hk
  | WorkLimit => cases hk

/-- Same origin, slot and generation. The key continues to denote the original writer. -/
def ticket8 (n : U32) : lease.TxReservation := { tx with capacity := n }
def table8 : lease.LeaseTable 2#usize :=
  { tableIn .Reserved with
    cells := Array.make 2#usize [{ cellIn .Reserved with capacity := 8#u32, len := 0#u32 }, freshCell] }
def writer8 : ZeroCopy.Slot := { specSlot with requested := 8 }
def pool8 : ZeroCopy.Pool := poolOf ⟨1, .writer writer8⟩

theorem granted_eight :
    PoolRel table8 pool8 ∧ CheckedWriter specHandle pool8 (ticket8 8#u32) writer8 ∧
    lease.LeaseTable.impl.reserved table8 (ticket8 8#u32) = ok (.Ok (route,8#u32)) := by
  refine ⟨.cons ⟨⟨by decide,rfl⟩, writer8, rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil), ⟨rfl,rfl,rfl⟩, ?_⟩
  rw [reserved_spec]
  rfl

/-- Even a fitting commit must validate capacity before touching a live or closed route. -/
theorem mismatch_preserves_writer (n : U32) (bad : n ≠ 8#u32) :
    let res := ticket8 n
    ZeroCopy.lookup specHandle pool8 (poolKey specHandle pool8 res.slot res.generation) = some (.writer writer8) ∧
    (∀ w, ¬ CheckedWriter specHandle pool8 res w) ∧ checkedGiveBack specHandle pool8 res = pool8 ∧
    lease.LeaseTable.impl.reserved table8 res = ok (.Err (codeOf .FailedPrecondition)) ∧
    lease.LeaseTable.impl.commit table8 res 4#u32 = ok (.Err (rejectTx table8.origin res),table8) ∧
    lease.LeaseTable.impl.abort table8 res = ok (.Err (rejectTx table8.origin res),table8) ∧
    ∀ entry : loopback.RouteEntry,
      let b := { busIn .Reserved entry with lanes := table8 }
      loopback.Loopback.impl.publish b res (some 4#u32) =
        ok (.Err (rejectTx table8.origin res),b) ∧
      loopback.Loopback.impl.hand_off b res meta4 (some body4) =
        ok (.Err ⟨codeOf .FailedPrecondition,.NotExposed,some res⟩,b) := by
  let res := ticket8 n
  let c := { cellIn .Reserved with capacity := 8#u32, len := 0#u32 }
  have key : liveCell table8 res.is_local res.origin res.slot.val res.generation .Reserved = some c := rfl
  have diff : res.capacity ≠ c.capacity := bad
  have missing : liveTx table8 res = none := by simp [liveTx,key,diff]
  have raw : ZeroCopy.lookup specHandle pool8 (poolKey specHandle pool8 res.slot res.generation) =
      some (.writer writer8) := by
    change ZeroCopy.lookup specHandle pool8 (poolKey specHandle pool8 tx.slot tx.generation) = _
    decide
  have refused : ∀ w, ¬ CheckedWriter specHandle pool8 res w := by
    intro w h
    obtain ⟨hw,hreq,-⟩ := h
    rw [raw] at hw
    cases hw
    exact bad (UScalar.eq_of_val_eq hreq.symm)
  obtain ⟨hr,hc,ha⟩ := capacity_refused table8 res 4#u32 key diff
  refine ⟨raw, refused, unchecked_preserves_pool _ _ _ refused, hr, hc, ha, ?_⟩
  intro entry
  let b := { busIn .Reserved entry with lanes := table8 }
  have noTx : liveTx b.lanes res = none := missing
  obtain ⟨r,hp,hpost⟩ := publish_spec b res (some 4#u32)
  obtain ⟨q,hh,hbefore⟩ := hand_off_spec b res meta4 (some body4)
  rw [noTx] at hpost hbefore
  exact ⟨hp.trans (congrArg ok hpost), hh.trans (congrArg ok hbefore)⟩

theorem smaller_ticket : type_of% (mismatch_preserves_writer 4#u32 (by decide)) :=
  mismatch_preserves_writer 4#u32 (by decide)
theorem larger_ticket : type_of% (mismatch_preserves_writer 16#u32 (by decide)) :=
  mismatch_preserves_writer 16#u32 (by decide)

/-- The public trait calls reject both malformed grants in the open and closed states. -/
theorem rejected_public_calls (entry : loopback.RouteEntry) (n : U32) (wrong : n ≠ 8#u32) :
    type_of% (wrong_capacity_unchanged { busIn .Reserved entry with lanes := table8 }
      (ticket8 n) (some 4#u32) meta4 (some body4)
      (c := { cellIn .Reserved with capacity := 8#u32, len := 0#u32 }) rfl wrong) :=
  wrong_capacity_unchanged { busIn .Reserved entry with lanes := table8 }
    (ticket8 n) (some 4#u32) meta4 (some body4)
    (c := { cellIn .Reserved with capacity := 8#u32, len := 0#u32 }) rfl wrong

theorem cannot_replace_bound_header (m : frame.FrameMeta 4#usize 4#usize) :
    loopback.Loopback.impl.hand_off (busIn .Reserved opened) tx m (some body4) =
      ok (.Err ⟨codeOf .FailedPrecondition,.NotExposed,some tx⟩,busIn .Reserved opened) :=
  loan_handoff_refused _ _ m meta4 _ (cellIn .Reserved) tx_live rfl

theorem absent_and_empty_differ :
    ownedCheck heldRoom 0 false = .Err (codeOf .InvalidArgument) ∧
    ownedCheck heldRoom 0 true = .Ok () := ⟨rfl,rfl⟩

/-! ## `SendOnly` pool refinement fixture -/

def specSendOnlyRoute : Transport.Route := { specRoute with receivers := [] }
def specSendOnlyHandle : Transport.Handle := ⟨specSendOnlyRoute, specCap, by decide⟩
def sendOnlyPool : ZeroCopy.Pool :=
  { bound := (specSendOnlyRoute, specCap), cells := [⟨1, .writer written⟩, {}],
    port := { closed := false } }

theorem sendOnlyPool_rel : PoolRel dirtySendOnlyBus.lanes sendOnlyPool :=
  .cons ⟨⟨by decide, rfl⟩, written, rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)

theorem sendOnlyPool_writer : CheckedWriter specSendOnlyHandle sendOnlyPool tx written := by
  refine ⟨?_, rfl, rfl⟩
  rw [lookup_eq sendOnlyPool_rel ⟨rfl, rfl⟩ tx.slot tx.generation]
  simp only [dirtySendOnlyBus, busIn, tableIn, sendOnlyPool, tx,
    show (0#u32).val = 0 from rfl, show (0#u64).val = 0 from rfl,
    Array.make_val, List.getElem?_cons_zero, Nat.sub_self, Nat.zero_mod, Nat.zero_lt_one,
    and_self, ↓reduceIte]

theorem sendOnly_prepared : Prepared sendOnlyRoute specSendOnlyRoute :=
  ⟨meta4_wellformed, rfl, rfl, rfl, rfl, rfl⟩

theorem sendOnly_publish_code :
    (Transport.publish specSendOnlyHandle.route sendOnlyPool.port
      (poolKey specSendOnlyHandle sendOnlyPool tx.slot tx.generation) .normal).code = .ok := rfl

theorem sendOnly_publish_unexposed :
    (Transport.publish specSendOnlyHandle.route sendOnlyPool.port
      (poolKey specSendOnlyHandle sendOnlyPool tx.slot tx.generation) .normal).exposed.isEmpty = true := rfl

/-! ## Disjoint live `(rx, tx)` loopbacks and live transform success witnesses -/

def tx1 : lease.TxReservation := ⟨true, 1#u32, 1#u32, 0#u64, 4#u32⟩
def loan1 : lease.RxLease := ⟨true, 1#u32, 1#u32, 0#u64⟩

def tableRxTx : lease.LeaseTable 2#usize :=
  ⟨1#u32, Array.make 2#usize [cellIn .Loaned, cellIn .Reserved], 1#u64⟩
def tableTxRx : lease.LeaseTable 2#usize :=
  ⟨1#u32, Array.make 2#usize [cellIn .Reserved, cellIn .Loaned], 1#u64⟩

/-- A `Wf` 2-slot loopback with slot 0 loaned (`rx`) and slot 1 reserved (`tx`). -/
def busRxTx : LB 2#usize 8#usize 4#usize 4#usize :=
  ⟨tableRxTx, Array.make 2#usize [zeros, zeros], Array.make 2#usize [meta4, meta4],
    Array.make 2#usize [true, true], Array.make 2#usize [true, true], Array.make 2#usize [opened, freshEntry],
    0#u16, 0#u16, 0#u32, 0#u32⟩

/-- A `Wf` 2-slot loopback with slot 0 reserved (`tx`) and slot 1 loaned (`rx`). -/
def busTxRx : LB 2#usize 8#usize 4#usize 4#usize :=
  ⟨tableTxRx, Array.make 2#usize [zeros, zeros], Array.make 2#usize [meta4, meta4],
    Array.make 2#usize [true, true], Array.make 2#usize [true, true], Array.make 2#usize [opened, freshEntry],
    0#u16, 0#u16, 0#u32, 0#u32⟩

theorem busRxTx_wf : Wf busRxTx := by
  constructor
  · intro k e hk hx
    match k with
    | 0 => cases hk; decide
    | 1 => cases hk; simp [freshEntry] at hx
    | n + 2 => cases hk
  · intro k c hc
    match k with
    | 0 =>
      cases hc
      exact ⟨fun _ => by decide, fun _ => ⟨meta4, rfl, by decide, meta4_admitted⟩,
        fun h => by simp [cellIn] at h⟩
    | 1 =>
      cases hc
      exact ⟨fun _ => by decide, fun h => by simp [cellIn] at h,
        fun _ _ he => by cases he; exact meta4_admitted⟩
    | n + 2 => cases hc

theorem busTxRx_wf : Wf busTxRx := by
  constructor
  · intro k e hk hx
    match k with
    | 0 => cases hk; decide
    | 1 => cases hk; simp [freshEntry] at hx
    | n + 2 => cases hk
  · intro k c hc
    match k with
    | 0 =>
      cases hc
      exact ⟨fun _ => by decide, fun h => by simp [cellIn] at h,
        fun _ _ he => by cases he; exact meta4_admitted⟩
    | 1 =>
      cases hc
      exact ⟨fun _ => by decide, fun _ => ⟨meta4, rfl, by decide, meta4_admitted⟩,
        fun h => by simp [cellIn] at h⟩
    | n + 2 => cases hc

def passTransform : loan.LoanTransform Unit where
  apply _ _ _ out := ok (.Ok 4#u32, (), out)

private theorem actual_transform_rx_lt_tx_state :
    ∃ lb' : loopback.Loopback 2#usize 8#usize 4#usize 4#usize,
      loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore.transform_into
        passTransform busRxTx loan tx1 () = ok (core.result.Result.Ok 4#u32, lb', ()) ∧
      lb'.lanes = busRxTx.lanes ∧ lb'.metas = busRxTx.metas ∧
      lb'.meta_present = busRxTx.meta_present ∧ lb'.routes = busRxTx.routes := by
  obtain ⟨r, lb', op', h, hlanes, hmetas, hpres, hroutes, hpost⟩ :=
    loopback_transform_into_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
      busRxTx loan tx1 () busRxTx_wf
  cases op'
  have hrx : liveCell busRxTx.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned =
      some (cellIn .Loaned) := rfl
  have htx : liveTx busRxTx.lanes tx1 = some (cellIn .Reserved) := rfl
  rw [hrx, htx] at hpost
  obtain ⟨-, -, _, _, _, cbRes, bytes1, _, -, -, -, hcb, hr, -⟩ := hpost
  simp only [passTransform, ok.injEq, Prod.mk.injEq] at hcb
  obtain ⟨rfl, -, rfl⟩ := hcb
  simp only [transformResultBytes, show (4#u32).val ≤ (cellIn .Reserved).capacity.val by decide,
    ↓reduceIte] at hr
  subst hr
  exact ⟨lb', h, hlanes, hmetas, hpres, hroutes⟩

theorem actual_transform_rx_lt_tx :
    ∃ lb',
      (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize).transform_into
        passTransform busRxTx loan tx1 () = ok (core.result.Result.Ok 4#u32, lb', ()) := by
  obtain ⟨lb', h, -⟩ := actual_transform_rx_lt_tx_state
  exact ⟨lb', h⟩

theorem actual_transform_tx_lt_rx :
    ∃ lb',
      (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize).transform_into
        passTransform busTxRx loan1 tx () = ok (core.result.Result.Ok 4#u32, lb', ()) := by
  obtain ⟨r, lb', op', h, -, -, -, -, hpost⟩ :=
    loopback_transform_into_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
      busTxRx loan1 tx () busTxRx_wf
  cases op'
  have hrx : liveCell busTxRx.lanes loan1.is_local loan1.origin loan1.slot.val loan1.generation .Loaned =
      some (cellIn .Loaned) := rfl
  have htx : liveTx busTxRx.lanes tx = some (cellIn .Reserved) := rfl
  rw [hrx, htx] at hpost
  obtain ⟨-, -, _, _, _, cbRes, bytes1, _, -, -, -, hcb, hr, -⟩ := hpost
  simp only [passTransform, ok.injEq, Prod.mk.injEq] at hcb
  obtain ⟨rfl, -, rfl⟩ := hcb
  simp only [transformResultBytes, show (4#u32).val ≤ (cellIn .Reserved).capacity.val by decide,
    ↓reduceIte] at hr
  subst hr
  exact ⟨lb', h⟩

theorem actual_transform_with :
    ∃ lb',
      loan.transform_with
        (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize)
        passTransform busRxTx loan tx1 true () = ok (core.result.Result.Ok 4#u32, lb', ()) := by
  obtain ⟨lb1, htr, hlanes, hmetas, hpres, hroutes⟩ := actual_transform_rx_lt_tx_state
  have htx : liveTx busRxTx.lanes tx1 = some (cellIn .Reserved) := rfl
  obtain ⟨r, lb', op', htw, ans, p1, htr2, p2, cause, written, txRef, rxRef, htx_set, hrx_set, hr_eq⟩ :=
    transform_with_spec
      (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize)
      (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
      passTransform busRxTx loan tx1 true () ⟨.Ok 4#u32, lb1, (), htr⟩
  cases op'
  change loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore.transform_into
    passTransform busRxTx loan tx1 () = _ at htr2
  rw [htr] at htr2; simp only [ok.injEq, Prod.mk.injEq] at htr2
  obtain ⟨rfl, rfl, -⟩ := htr2
  obtain ⟨rfl, rfl, cr, hcom, htxRef⟩ := htx_set
  obtain ⟨rr, hret, hrxRef⟩ := hrx_set
  obtain ⟨rcom, hpub, hpub_post⟩ := publish_spec lb1 tx1 (some 4#u32)
  have hlive1 : liveTx lb1.lanes tx1 = some (cellIn .Reserved) := by rw [hlanes]; exact htx
  have hopen1 : openRoute lb1 (cellIn .Reserved).route = some openedRoute := by
    simp only [openRoute, hlanes, hroutes]; rfl
  have hmeta1 : slotMeta lb1 tx1.slot.val = some meta4 := by
    simp only [slotMeta, hpres, hmetas]; rfl
  rw [hlive1] at hpub_post; dsimp only at hpub_post; rw [hopen1] at hpub_post
  obtain ⟨qc, tc, hlc, hq⟩ := hpub_post.2 meta4 hmeta1
    ⟨meta4_matches, by simp [SealOK, Admits, meta4, publish4]⟩
  obtain ⟨qc', tc', hlc', hcpost⟩ := commit_spec lb1.lanes tx1 4#u32
  change lease.LeaseTable.impl.commit lb1.lanes tx1 4#u32 = _ at hlc
  rw [hlc] at hlc'; simp only [ok.injEq, Prod.mk.injEq] at hlc'; obtain ⟨rfl, rfl⟩ := hlc'
  rw [hlive1] at hcpost
  have hseq1 : lb1.lanes.next_sequence.val ≠ U64.max := by
    rw [hlanes]; change 1 ≠ U64.max; simp [U64.max, U64.numBits_def]
  simp only [show ¬ (cellIn .Reserved).capacity.val < (4#u32).val from by decide, hseq1,
    ↓reduceIte] at hcpost
  obtain ⟨rfl, htc_cells, -, htc_orig⟩ := hcpost
  have hrecv : (directionAllows openedRoute.direction).2 = true := rfl
  rw [hrecv] at hq
  simp only [Bool.true_eq_false, and_false, ↓reduceIte] at hq
  rw [hq] at hpub
  change loopback.Loopback.impl.publish lb1 tx1 (some 4#u32) = _ at hcom
  rw [hpub] at hcom; simp only [ok.injEq, Prod.mk.injEq] at hcom
  obtain ⟨rfl, rfl⟩ := hcom
  subst htxRef
  obtain ⟨rrel, lt3, hrel, hgb⟩ :=
    give_back_spec (afterCommit lb1 tc (UScalar.cast .Usize tx1.slot) { meta4 with payload_len := some 4#u32 } (.Ok ())) loan
  obtain ⟨rrel', lt3', hrel', hrel_post⟩ := release_spec tc loan
  change lease.LeaseTable.impl.release tc loan = _ at hrel
  rw [hrel] at hrel'; simp only [ok.injEq, Prod.mk.injEq] at hrel'; obtain ⟨rfl, rfl⟩ := hrel'
  have hloan2 : liveCell tc loan.is_local loan.origin loan.slot.val loan.generation .Loaned =
      some (cellIn .Loaned) := by
    simp only [liveCell, htc_orig, htc_cells, hlanes]
    rfl
  rw [hloan2] at hrel_post
  obtain ⟨rfl, -⟩ := hrel_post
  change loopback.Loopback.impl.give_back
      (afterCommit lb1 tc (UScalar.cast .Usize tx1.slot) { meta4 with payload_len := some 4#u32 } (.Ok ())) loan = _ at hret
  rw [hgb] at hret; simp only [ok.injEq, Prod.mk.injEq] at hret
  obtain ⟨rfl, rfl⟩ := hret
  subst hrxRef
  simp only [Option.isNone_none, Bool.and_self, ↓reduceIte] at hr_eq
  subst hr_eq
  exact ⟨_, htw⟩

end UpCoreTransport.NonVacuity
