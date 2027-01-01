-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Refine
import UpCoreAttributes.Witness

/-!
# Concrete values that satisfy the premises of the transport and wire theorems

A table with one reservation, one queued frame and one loan each, the pool that the specification
has in the same state, a clean 5-field loopback around them, and a concrete `WireCodec` paired with
`NoEnvelope`. The specification's route handle passes `setup`, so these are states that the
specification itself admits.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Transport
open UpCoreStatusHex UpCoreAttributes
open loopback.Loopback.Insts

namespace UpCoreTransport.NonVacuity

/-! ## The specification's side -/

/-- A Publish on a zero-copy route of two slots of eight bytes. -/
def specRoute : Transport.Route :=
  { number := 7, source := ⟨"", 10, 1, 1, 32769⟩, storage := .zeroCopy, maxBytes := 8 }
def specCap : Capability := { storage := .zeroCopy }
def specHandle : Transport.Handle := ⟨specRoute, specCap, by decide⟩
def attrs : Transport.Message :=
  { id := ⟨0x0189c7a68a3c7123, 0xb456789abcdef012⟩, kind := .publish, source := specRoute.source,
    encoding := some 1, payload := some [65, 66, 67, 68] }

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

open UpCoreAttributes.NonVacuity (topicUri replyUri methodUri row gherkinRows gherkinRows_not_v7)
open UpCoreUuid.Witness (idA)

def setup : frame.RouteSetup :=
  ⟨.DirectTrustedSealed, .Bidirectional, 8#u32, 8#u32, none, .Bounded⟩
def routeSpec : frame.RouteSpec := ⟨topicUri, none, 3#u16⟩
def openedRoute : loopback.RouteEntry :=
  openEntry 0#u32 setup 3#u16 (some topicUri) none
/-- This fixture is a structurally valid four-byte description with a bad trace. -/
def badTrace : frame.FrameMeta 4#usize 4#usize :=
  ⟨UpCoreAttributes.Witness.ownedHeader, some 4#u32, 3#u16⟩

def body4 : Slice U8 := Slice.from [65#u8, 66#u8, 67#u8, 68#u8] (by scalar_tac)

def publish4 (id : uuid.UUID) : frame.FrameMeta 4#usize 4#usize :=
  ⟨⟨some .Publish, some id, some topicUri, none, 0#i32, 0#u32, none, emptyTokenSlot 4#usize,
    none, none, none, some 1#u16⟩, some 4#u32, 3#u16⟩

def meta4 := publish4 idA
def meta4Ref : frame.FrameMetaRef := frameMetaRefView meta4
def msg4 : attributes.header.UMessage := ⟨some meta4Ref.attributes, some body4⟩
def badId := publish4 (row 0x60#u8 0x80#u8)
def badIdRef : frame.FrameMetaRef := frameMetaRefView badId
def badTraceRef : frame.FrameMetaRef := frameMetaRefView badTrace

def badCorrelation : frame.FrameMeta 4#usize 4#usize :=
  ⟨⟨some .Response, some idA, some methodUri, some replyUri, 5#i32, 1000#u32, none,
    emptyTokenSlot 4#usize, some (row 0x60#u8 0x80#u8), none, none, some 1#u16⟩, some 4#u32, 3#u16⟩
def badCorrelationRef : frame.FrameMetaRef := frameMetaRefView badCorrelation

private theorem absUUri_topicUri :
    UpCoreUri.absUUri topicUri = ⟨"", 10, 1, 1, 32769⟩ := by
  decide

private theorem absUuid_idA :
    UpCoreUuid.absUuid idA = ⟨0x0189c7a68a3c7123, 0xb456789abcdef012⟩ := by
  decide

private theorem badId_uuid_not_v7 : (UpCoreUuid.absUuid (row 0x60#u8 0x80#u8)).isV7 = false :=
  gherkinRows_not_v7 _ (by simp [gherkinRows])

private theorem transportId_valid_eq (x : UPProtocol.Basics.UUID) :
    (transportId x).valid = x.isV7 := by
  simp [transportId, Transport.Id.valid, UPProtocol.Basics.UUID.isV7,
    UPProtocol.Basics.UUID.version, UPProtocol.Basics.UUID.variant]

theorem meta4_admitted : SendOK meta4 := by
  unfold SendOK
  have h1 : absView (ownedView meta4.attributes) =
      { kind := .publish, id := some ⟨0x0189c7a68a3c7123, 0xb456789abcdef012⟩,
        source := some ⟨"", 10, 1, 1, 32769⟩, sink := none, priority := 0, ttl := 0,
        permissionLevel := none, token := none, requestId := none, commstatus := none,
        traceparent := none, encoding := some 1 } := by
    simp [meta4, publish4, ownedView, absView, absKind, absI32, absU32, absU16,
      emptyTokenSlot, tokenSlotBytes, absUuid_idA, absUUri_topicUri]
  rw [h1]
  simp only [meta4, publish4, Option.isSome_some, UPProtocol.Basics.valid]
  decide

theorem meta4Ref_admitted : SendOKRef meta4Ref := meta4_admitted

theorem meta4_agrees : MessageAgrees meta4 attrs := by
  unfold MessageAgrees MessageAgreesRef
  simp only [meta4, publish4, absView, absKind, absI32, absU32, emptyTokenSlot, attrs, specRoute]
  decide

theorem meta4Ref_agrees : MessageAgreesRef meta4Ref attrs := meta4_agrees
theorem meta4Ref_token : TokenFits 4#usize meta4Ref.attributes := by intro s hs; cases hs
theorem meta4Ref_trace : TraceFits 4#usize meta4Ref.attributes := by intro s hs; cases hs
theorem projected_publish_valid : attrs.valid = true := by decide
theorem projected_bad_ids_invalid : ∀ u ∈ gherkinRows,
    ({ attrs with id := transportId (UpCoreUuid.absUuid u) } :
        Transport.Message).valid = false := by
  intro u hu
  simp only [Transport.Message.valid, transportId_valid_eq, gherkinRows_not_v7 u hu, Bool.false_and]
theorem meta4_shape : Describes meta4 (some body4) := rfl
theorem badId_shape : FrameWf badId ∧ Describes badId (some body4) := ⟨rfl, rfl⟩
theorem badId_refused : ¬ SendOK badId := by
  intro h
  unfold SendOK UPProtocol.Basics.valid at h
  have hID := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp h).1).1
  have yes : (UpCoreUuid.absUuid (row 0x60#u8 0x80#u8)).isV7 = true := (Bool.and_eq_true_iff.mp hID).2
  rw [badId_uuid_not_v7] at yes; cases yes
theorem badIdRef_refused : ¬ SendOKRef badIdRef := badId_refused
theorem badTrace_refused : ¬ SendOK badTrace := by
  unfold SendOK UPProtocol.Basics.valid
  simp only [badTrace, UpCoreAttributes.Witness.ownedHeader, ownedView, absView,
    UpCoreAttributes.Witness.trace4, UpCoreAttributes.Witness.text4]
  decide
theorem badTraceRef_refused : ¬ SendOKRef badTraceRef := badTrace_refused
theorem badCorrelation_refused : ¬ SendOK badCorrelation := by
  intro h
  unfold SendOK UPProtocol.Basics.valid at h
  have hshape := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp h).1).1).1).2
  simp only [badCorrelation, ownedView, absView, absKind, UPProtocol.Basics.shape,
    Bool.and_eq_true] at hshape
  have hreq : (UpCoreUuid.absUuid (row 0x60#u8 0x80#u8)).isV7 = true := hshape.2
  rw [badId_uuid_not_v7] at hreq
  cases hreq
theorem badCorrelationRef_refused : ¬ SendOKRef badCorrelationRef := badCorrelation_refused
theorem badId_is_only_difference :
    { badId.attributes with id := meta4.attributes.id } = meta4.attributes ∧
      badId.payload_len = meta4.payload_len ∧ badId.format = meta4.format := ⟨rfl, rfl, rfl⟩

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
    Array.make 2#usize [true, false],
    Array.make 2#usize [emptyEncodedMeta, emptyEncodedMeta],
    Array.make 2#usize [.Held, .Held],
    Array.make 2#usize [entry, freshEntry]⟩
def opened : loopback.RouteEntry := openedRoute
def closed : loopback.RouteEntry := closedEntry 1#u32

def sourceSetup : frame.RouteSetup :=
  ⟨.SnapshotUntrustedWriter, .Bidirectional, 8#u32, 8#u32, none, .Bounded⟩
def openedSource : loopback.RouteEntry :=
  openEntry 0#u32 sourceSetup 3#u16 (some topicUri) none

def sourceAccessBus : LB 2#usize 8#usize 4#usize 4#usize :=
  ⟨tableIn .Loaned, Array.make 2#usize [zeros, zeros],
    Array.make 2#usize [meta4, emptyFrame 4#usize 4#usize],
    Array.make 2#usize [true, false],
    Array.make 2#usize [emptyEncodedMeta, emptyEncodedMeta],
    Array.make 2#usize [.SourceAccess, .Held],
    Array.make 2#usize [openedSource, freshEntry]⟩

theorem bus_loaned_wf : Wf (busIn .Loaned opened) := by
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
      exact ⟨fun _ => by decide,
        fun _ => ⟨by decide, meta4, rfl, rfl, meta4_admitted⟩,
        fun h => by simp [cellIn] at h⟩
    | 1 => cases hc; simp [SlotWf, freshCell]
    | n + 2 => cases hc

/-! ## The premises hold -/

theorem rel_free : PoolRel (tableIn .Free) (poolOf {}) :=
  .cons ⟨rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)
theorem rel_reserved (c : Bool) : PoolRel (tableIn .Reserved) (poolOf ⟨1, .writer specSlot⟩ c) :=
  .cons ⟨⟨by decide, rfl⟩, _, rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)
theorem rel_loaned : PoolRel (tableIn .Loaned) (poolOf ⟨1, .shared attrs⟩) :=
  .cons ⟨⟨by decide, rfl⟩, _, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil)

theorem tx_live : liveTx (tableIn .Reserved) tx = some (cellIn .Reserved) := rfl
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
        fun _ => ⟨meta4, rfl, meta4_admitted⟩⟩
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

/-! ## Concrete branches and end-to-end execution witnesses -/

theorem valid_guard :
    frame.FrameMeta.impl.validate_for_send meta4 = ok (.Ok ()) :=
  (validate_for_send_iff _).2 meta4_admitted

theorem invalid_direct :
    Up_coreTransportTx.reserve (busIn .Free opened) route badIdRef none =
      ok (.Err (codeOf .InvalidArgument), busIn .Free opened) := by
  obtain ⟨r, lb', hr, rchk, hrchk, hpost⟩ := lb_reserve_spec (busIn .Free opened) route badIdRef none
  obtain ⟨rchk2, hrchk2, hchk⟩ := check_send_route_spec (busIn .Free opened) route badIdRef none
  rw [hrchk] at hrchk2; simp only [ok.injEq] at hrchk2; subst hrchk2
  have ho : openRoute (busIn .Free opened) route = some openedRoute := rfl
  rw [ho] at hchk
  have herr : rchk = .Err (codeOf .InvalidArgument) := hchk.2.1 rfl badIdRef_refused
  subst herr; obtain ⟨rfl, rfl⟩ := hpost; exact hr

theorem closed_precedes_invalid :
    Up_coreTransportTx.reserve (busIn .Free closed) route badIdRef none =
      ok (.Err (codeOf .NotFound), busIn .Free closed) := by
  obtain ⟨r, lb', hr, rchk, hrchk, hpost⟩ := lb_reserve_spec (busIn .Free closed) route badIdRef none
  obtain ⟨rchk2, hrchk2, hchk⟩ := check_send_route_spec (busIn .Free closed) route badIdRef none
  rw [hrchk] at hrchk2; simp only [ok.injEq] at hrchk2; subst hrchk2
  have ho : openRoute (busIn .Free closed) route = none := rfl
  rw [ho] at hchk; subst hchk; obtain ⟨rfl, rfl⟩ := hpost; exact hr

theorem meta4Ref_matches : MatchesRef openedRoute meta4Ref := ⟨rfl, rfl, trivial⟩

theorem meta4_wellformed : EndpointsWf meta4.attributes.source meta4.attributes.sink := by
  constructor
  · intro u hu
    change u ∈ some topicUri at hu
    have hu' : u = topicUri := (Option.some.inj (Option.mem_def.mp hu)).symm
    subst hu'
    refine ⟨?_, ?_⟩
    · change (0#u8).val ≤ 128
      decide
    · have h0 : UpCoreUri.absAuthorityBytes topicUri.authority_field = [] := by
        unfold UpCoreUri.absAuthorityBytes UpCoreUri.absArrayBytes
        have hlen : topicUri.authority_field.byte_len.val = 0 := rfl
        rw [hlen, List.take_zero, List.map_nil]
      rw [h0]
      exact UpCoreUri.isValidUTF8_of_ascii [] (fun _ h => by cases h)
  · intro u hu
    cases hu

theorem prepared : Prepared openedRoute specRoute := ⟨meta4_wellformed, rfl, rfl, rfl, rfl, rfl⟩

def written : ZeroCopy.Slot :=
  { requested := 4, extent := 4, length := some 4, surrendered := [0, 0, 0, 0]
    sample := { message := attrs, owned := some 4, library := [(0, .wire), (1, .wire), (2, .wire), (3, .wire)] } }

/-- Execute the entire open-success refinement with an initialized serialized writer,
a valid published header and a real receiver. -/
theorem actual_commit_and_submit :
    let p := poolOf ⟨1, .writer written⟩
    let k := poolKey specHandle p tx.slot tx.generation
    ∃ b, Up_coreTransportTx.commit (busIn .Reserved opened) tx (some 4#u32) = ok (.Ok (), b) ∧
      (ZeroCopy.submit specHandle p k k.route .normal).1 = .ok := by
  let p := poolOf ⟨1, .writer written⟩
  obtain ⟨b, hb, -, -, -, -, hs⟩ := tx_commit_and_submit (lb := busIn .Reserved opened)
    (p := p) (h := specHandle) tx (some 4#u32) .normal (cellIn .Reserved) openedRoute meta4
    written tx_live rfl rfl rfl meta4_admitted meta4Ref_matches (by simp [Admits, meta4, publish4])
    (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def]) (bound _ _) rfl
    ⟨by decide, rfl, rfl⟩ meta4_agrees rfl prepared meta4_wellformed projected_publish_valid rfl rfl rfl
  exact ⟨b, hb, congrArg Prod.fst hs⟩

theorem actual_grant :
    ∃ r b, Up_coreTransportTx.reserve (busIn .Free opened) route meta4Ref none = ok (.Ok r, b) := by
  obtain ⟨r, b, hr, _, hp⟩ := tx_reserve_refines_grant (lb := busIn .Free opened) (p := poolOf {})
    (h := specHandle) rel_free (bound _ _) (by decide) route meta4Ref none attrs meta4Ref_admitted
    meta4Ref_agrees meta4Ref_token meta4Ref_trace (by simp [route_open, poolOf])
    (by intro e he; rw [route_open] at he; cases he; exact ⟨rfl, meta4Ref_matches, rfl, by decide, trivial⟩)
  cases r with
  | Ok t => exact ⟨t, b, hr⟩
  | Err e =>
    have g : ZeroCopy.grant specHandle (poolOf {}) (meta4Ref.payload_len.getD 0#u32).val attrs =
        .ok (keyOf specHandle 0#u32 0#u64, poolOf ⟨1, .writer specSlot⟩) := rfl
    rcases hp.2 with ⟨c, _, hc⟩ | ⟨_, _, hc⟩ <;> (rw [g] at hc; cases hc)

theorem actual_abort :
    ∃ b, Up_coreTransportTx.abort (busIn .Reserved opened) tx = ok (.Ok (), b) := by
  obtain ⟨r, t, ha, hg⟩ := lb_abort_spec (busIn .Reserved opened) tx
  obtain ⟨r', t', ha', hp⟩ := abort_spec (tableIn .Reserved) tx
  change lease.LeaseTable.impl.abort (tableIn .Reserved) tx = _ at ha
  rw [ha] at ha'
  simp only [ok.injEq, Prod.mk.injEq] at ha'
  obtain ⟨rfl, rfl⟩ := ha'
  rw [tx_live] at hp
  obtain ⟨rfl, _⟩ := hp
  exact ⟨_, hg⟩

theorem actual_commit :
    ∃ b, Up_coreTransportTx.commit (busIn .Reserved opened) tx (some 4#u32) = ok (.Ok (), b) := by
  obtain ⟨b, hb, _⟩ := actual_commit_and_submit
  exact ⟨b, hb⟩

def sendOnlySetup : frame.RouteSetup :=
  ⟨.DirectTrustedSealed, .SendOnly, 8#u32, 8#u32, none, .Bounded⟩
def sendOnlyRoute : loopback.RouteEntry :=
  openEntry 0#u32 sendOnlySetup 3#u16 (some topicUri) none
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
        fun _ => ⟨meta4, rfl, meta4_admitted⟩⟩
    | 1 => cases hc; simp [SlotWf, freshCell]
    | n + 2 => cases hc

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

/-- Concrete non-vacuous witness for `SendOnly` commit: committing on a `SendOnly` route with
dirty payload bytes succeeds, preserves `Wf`, immediately reclaims the slot to `.Free` at the next
generation, wipes its payload and metadata, and restores all free slots. -/
theorem actual_send_only_reclaim :
    ∃ b, Up_coreTransportTx.commit dirtySendOnlyBus tx (some 4#u32) = ok (.Ok (), b) ∧
      Wf b ∧
      b.slots.val[0]? = some zeros ∧
      slotMeta b 0 = none ∧
      (∃ c, b.lanes.cells.val[0]? = some c ∧ c.state = .Free ∧ c.generation.val = 1) := by
  obtain ⟨b, hb, -, -, hslots, hmetas⟩ := tx_send_only_commit_refines_submit
    (lb := dirtySendOnlyBus) (p := sendOnlyPool) (h := specSendOnlyHandle)
    sendOnlyPool_rel tx (some 4#u32) .normal (cellIn .Reserved) sendOnlyRoute meta4 written
    tx_live rfl rfl rfl ⟨rfl, rfl, trivial⟩ (by simp [Admits, meta4, publish4])
    (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def])
    ⟨rfl, rfl⟩ rfl sendOnlyPool_writer meta4_agrees rfl sendOnly_prepared
    meta4_wellformed projected_publish_valid rfl sendOnly_publish_code sendOnly_publish_unexposed
  obtain ⟨hw', hpost⟩ := lb_commit_wf dirtySendOnlyBus_wf hb
  obtain ⟨c0, e0, hl0, ho0, hrec⟩ := hpost rfl
  have hl1 : liveTx dirtySendOnlyBus.lanes tx = some (cellIn .Reserved) := tx_live
  rw [hl1] at hl0; cases hl0
  have ho1 : openRoute dirtySendOnlyBus (cellIn .Reserved).route = some sendOnlyRoute := rfl
  rw [ho1] at ho0; cases ho0
  have hdir : (directionAllows sendOnlyRoute.direction).2 = false := rfl
  simp only [hdir, Bool.false_eq_true, ↓reduceIte] at hrec
  obtain ⟨-, -, c', hc', hfree, hgen⟩ := hrec
  refine ⟨b, hb, hw', ?_, hmetas, c', hc', hfree, by simpa [tx, cycleSize] using hgen⟩
  rw [hslots]; rfl

theorem actual_poll :
    ∃ (l : lease.RxLease) (b : LB 2#usize 8#usize 4#usize 4#usize),
      Up_coreTransportRx.poll (busIn .Ready opened) route 5#u64 = ok (.Ok (some l), b) := by
  obtain ⟨o, b, hr, k, s, ht, hk⟩ := rx_poll_refines_takeNext (lb := busIn .Ready opened)
    route 5#u64 (by decide) specHandle port 0 (route_open _) rfl rfl rfl rfl rfl queue_rel
  have ht' : (takeNext specHandle port 0 false).toOption.map Prod.fst = some (some ticket) := rfl
  rw [ht] at ht'
  change some k = some (some ticket) at ht'
  cases ht'
  cases o with
  | some l => exact ⟨l, b, hr⟩
  | none => cases hk

/-- Same origin, slot and generation. The key continues to denote the original writer. -/
def ticket8 (n : U32) : lease.TxReservation := { tx with capacity := n }
def table8 : lease.LeaseTable 2#usize :=
  { tableIn .Reserved with
    cells := Array.make 2#usize [{ cellIn .Reserved with capacity := 8#u32, len := 0#u32 }, freshCell] }
def writer8 : ZeroCopy.Slot := { specSlot with requested := 8 }
def pool8 : ZeroCopy.Pool := poolOf ⟨1, .writer writer8⟩

theorem granted_eight :
    PoolRel table8 pool8 ∧ CheckedWriter specHandle pool8 (ticket8 8#u32) writer8 ∧
    lease.LeaseTable.impl.reserved table8 (ticket8 8#u32) = ok (.Ok (route, 8#u32)) := by
  refine ⟨.cons ⟨⟨by decide, rfl⟩, writer8, rfl, rfl⟩ (.cons ⟨rfl, rfl⟩ .nil), ⟨rfl, rfl, rfl⟩, ?_⟩
  rw [reserved_spec]
  rfl

/-- Even a fitting commit must validate capacity before touching a live or closed route. -/
theorem mismatch_preserves_writer (n : U32) (bad : n ≠ 8#u32) :
    let res := ticket8 n
    ZeroCopy.lookup specHandle pool8 (poolKey specHandle pool8 res.slot res.generation) = some (.writer writer8) ∧
    (∀ w, ¬ CheckedWriter specHandle pool8 res w) ∧ checkedGiveBack specHandle pool8 res = pool8 ∧
    lease.LeaseTable.impl.reserved table8 res = ok (.Err (codeOf .FailedPrecondition)) ∧
    lease.LeaseTable.impl.commit table8 res 4#u32 = ok (.Err (rejectTx table8.origin res), table8) ∧
    lease.LeaseTable.impl.abort table8 res = ok (.Err (rejectTx table8.origin res), table8) ∧
    ∀ entry : loopback.RouteEntry,
      let b := { busIn .Reserved entry with lanes := table8 }
      Up_coreTransportTx.commit b res (some 4#u32) =
        ok (.Err (rejectTx table8.origin res), b) ∧
      Up_coreTransportTx.abort b res =
        ok (.Err (rejectTx table8.origin res), b) := by
  let res := ticket8 n
  let c := { cellIn .Reserved with capacity := 8#u32, len := 0#u32 }
  have key : liveCell table8 res.is_local res.origin res.slot.val res.generation .Reserved = some c := rfl
  have diff : res.capacity ≠ c.capacity := bad
  have raw : ZeroCopy.lookup specHandle pool8 (poolKey specHandle pool8 res.slot res.generation) =
      some (.writer writer8) := by
    change ZeroCopy.lookup specHandle pool8 (poolKey specHandle pool8 tx.slot tx.generation) = _
    decide
  have refused : ∀ w, ¬ CheckedWriter specHandle pool8 res w := by
    intro w h
    obtain ⟨hw, hreq, -⟩ := h
    rw [raw] at hw
    cases hw
    exact bad (UScalar.eq_of_val_eq hreq.symm)
  obtain ⟨hr, hc, ha⟩ := capacity_refused table8 res 4#u32 key diff
  refine ⟨raw, refused, unchecked_preserves_pool _ _ _ refused, hr, hc, ha, ?_⟩
  intro entry
  let b := { busIn .Reserved entry with lanes := table8 }
  have hw := wrong_capacity_unchanged b res (some 4#u32) key diff
  exact ⟨hw.2.1, hw.2.2⟩

theorem smaller_ticket : type_of% (mismatch_preserves_writer 4#u32 (by decide)) :=
  mismatch_preserves_writer 4#u32 (by decide)
theorem larger_ticket : type_of% (mismatch_preserves_writer 16#u32 (by decide)) :=
  mismatch_preserves_writer 16#u32 (by decide)

/-- The public trait calls reject both malformed grants in the open and closed states. -/
theorem rejected_public_calls (entry : loopback.RouteEntry) (n : U32) (wrong : n ≠ 8#u32) :
    type_of% (wrong_capacity_unchanged { busIn .Reserved entry with lanes := table8 }
      (ticket8 n) (some 4#u32)
      (c := { cellIn .Reserved with capacity := 8#u32, len := 0#u32 }) rfl wrong) :=
  wrong_capacity_unchanged { busIn .Reserved entry with lanes := table8 }
    (ticket8 n) (some 4#u32)
    (c := { cellIn .Reserved with capacity := 8#u32, len := 0#u32 }) rfl wrong

/-! ## Concrete `WireCodec` + `NoEnvelope` witness -/

/-- A 1-byte codec for `U8` that preserves output slice length. -/
def byteCodec : wire.WireCodec Unit U8 where
  wire_format _ := ok 1#u16
  encode _ val out :=
    if h : 1 ≤ out.val.length then
      ok (.Ok 1#usize, Slice.from (out.val.set 0 val) (by rw [List.length_set]; exact slice_len_le_max out))
    else
      ok (.Err (codeOf .ResourceExhausted), out)
  decode_into _ bytes out :=
    match bytes.val[0]? with
    | some b => ok (.Ok (), b)
    | none => ok (.Err (codeOf .InvalidArgument), out)

theorem byteCodec_pair_total :
    WirePairTotal byteCodec wire.NoEnvelope.Insts.Up_coreWireWireEnvelope () () :=
  wire_pair_no_envelope byteCodec ()
    (fun val out => by
      dsimp only [byteCodec]
      by_cases h : 1 ≤ out.val.length
      · exact ⟨.Ok 1#usize, Slice.from (out.val.set 0 val) (by rw [List.length_set]; exact slice_len_le_max out),
          by simp [h], by simp⟩
      · exact ⟨.Err (codeOf .ResourceExhausted), out, by simp [h], rfl⟩)
    (fun bytes out => by
      dsimp only [byteCodec]
      cases bytes.val[0]? with
      | some b => exact ⟨.Ok (), b, rfl⟩
      | none => exact ⟨.Err (codeOf .InvalidArgument), out, rfl⟩)

def wireBuf1 : Slice U8 := Slice.from [0#u8] (by scalar_tac)
def wireBuf4 : Slice U8 := Slice.from [0#u8, 0#u8, 0#u8, 0#u8] (by scalar_tac)

/-- Concrete exact-fit encode + decode round-trip through `encode_framed` and `decode_framed`
with `NoEnvelope`. -/
theorem actual_wire_roundtrip :
    ∃ out' frameSlice,
      wire.encode_framed byteCodec wire.NoEnvelope.Insts.Up_coreWireWireEnvelope () () 0x5A#u8 wireBuf1 =
        ok (.Ok 1#usize, out') ∧
      frameSlice.val = out'.val.take 1 ∧
      wire.decode_framed byteCodec wire.NoEnvelope.Insts.Up_coreWireWireEnvelope () () frameSlice 0#u8 =
        ok (.Ok (), 0x5A#u8) := by
  obtain ⟨r, out', rc, body1, henc_c, hcall, -, hpost⟩ :=
    encode_framed_no_envelope_spec byteCodec () 0x5A#u8 wireBuf1 byteCodec_pair_total
  have h1 : byteCodec.encode () 0x5A#u8 wireBuf1 =
      ok (.Ok 1#usize, Slice.from [0x5A#u8] (by scalar_tac)) := by
    simp [byteCodec, wireBuf1]
  rw [h1] at henc_c; simp only [ok.injEq, Prod.mk.injEq] at henc_c
  obtain ⟨rfl, rfl⟩ := henc_c
  simp only [wireBuf1, Slice.from_val, List.length_cons, List.length_nil, Nat.zero_add,
    show ¬ 1 < (1#usize).val by decide, ↓reduceIte] at hpost
  obtain ⟨rfl, -⟩ := hpost
  obtain ⟨frameSlice, htake, hdec⟩ :=
    encode_decode_framed_roundtrip byteCodec wire.NoEnvelope.Insts.Up_coreWireWireEnvelope
      () () 0x5A#u8 0#u8 wireBuf1 byteCodec_pair_total hcall
      (fun head tail hdr1 body trl1 fs hhd htl hhl htl' _ hfs => by
        change ok 0#usize = ok head at hhd; simp only [ok.injEq] at hhd; subst hhd
        change ok 0#usize = ok tail at htl; simp only [ok.injEq] at htl; subst htl
        have he1 : hdr1.val = [] := List.eq_nil_of_length_eq_zero hhl
        have he2 : trl1.val = [] := List.eq_nil_of_length_eq_zero htl'
        change ok (core.result.Result.Ok fs) = ok (core.result.Result.Ok body)
        congr 2; apply Slice.ext
        simpa [he1, he2] using hfs)
      (fun body hbody => by
        obtain ⟨body_room, body1, written, -, henc_b, hbody_eq⟩ := hbody
        dsimp only [byteCodec] at henc_b ⊢
        split_ifs at henc_b with hle
        · simp only [ok.injEq, Prod.mk.injEq, core.result.Result.Ok.injEq] at henc_b
          obtain ⟨rfl, rfl⟩ := henc_b
          have h0 : body.val[0]? = some 0x5A#u8 := by
            rw [hbody_eq]
            simp only [show (1#usize).val = 1 from rfl, Slice.from_val]
            cases hbr : body_room.val with
            | nil => rw [hbr] at hle; simp at hle
            | cons x xs => simp
          rw [h0]
        · simp at henc_b)
  exact ⟨out', frameSlice, hcall, htake, hdec⟩

/-- A concrete non-empty `WireEnvelope` with 2-byte header `[0xAA, 0xBB]` and 1-byte trailer `[0xCC]`. -/
def taggedEnvelope : wire.WireEnvelope Unit where
  header_len _ := ok 2#usize
  trailer_len _ := ok 1#usize
  «seal» _ header _ trailer :=
    if h1 : header.val.length = 2 then
      if h2 : trailer.val.length = 1 then
        ok (.Ok (),
          Slice.from [0xAA#u8, 0xBB#u8] (by scalar_tac),
          Slice.from [0xCC#u8] (by scalar_tac))
      else ok (.Err (codeOf .InvalidArgument), header, trailer)
    else ok (.Err (codeOf .InvalidArgument), header, trailer)
  verify _ f :=
    if h : 3 ≤ f.val.length then
      if f.val[0]? = some 0xAA#u8 ∧ f.val[1]? = some 0xBB#u8 ∧
          f.val[f.val.length - 1]? = some 0xCC#u8 then
        ok (.Ok (Slice.from ((f.val.drop 2).take (f.val.length - 3))
          (by
            have hle : ((f.val.drop 2).take (f.val.length - 3)).length ≤ f.val.length := by
              simp [List.length_take, List.length_drop]
            exact Nat.le_trans hle (slice_len_le_max f))))
      else ok (.Err (codeOf .InvalidArgument))
    else ok (.Err (codeOf .InvalidArgument))

theorem taggedPair_total : WirePairTotal byteCodec taggedEnvelope () () := by
  refine ⟨⟨2#usize, rfl⟩, ⟨1#usize, rfl⟩, ?_, ?_, ?_, ?_⟩
  · intro val out
    dsimp only [byteCodec]
    by_cases h : 1 ≤ out.val.length
    · exact ⟨.Ok 1#usize, Slice.from (out.val.set 0 val)
        (by rw [List.length_set]; exact slice_len_le_max out), by simp [h], by simp⟩
    · exact ⟨.Err (codeOf .ResourceExhausted), out, by simp [h], rfl⟩
  · intro hdr body trl
    dsimp only [taggedEnvelope]
    by_cases h1 : hdr.val.length = 2
    · by_cases h2 : trl.val.length = 1
      · exact ⟨.Ok (), Slice.from [0xAA#u8, 0xBB#u8] (by scalar_tac),
          Slice.from [0xCC#u8] (by scalar_tac), by simp [h1, h2], by simp [h1], by simp [h2]⟩
      · exact ⟨.Err (codeOf .InvalidArgument), hdr, trl, by simp [h1, h2], rfl, rfl⟩
    · exact ⟨.Err (codeOf .InvalidArgument), hdr, trl, by simp [h1], rfl, rfl⟩
  · intro f
    dsimp only [taggedEnvelope]
    split_ifs <;> exact ⟨_, rfl⟩
  · intro bytes out
    dsimp only [byteCodec]
    cases bytes.val[0]? with
    | some b => exact ⟨.Ok (), b, rfl⟩
    | none => exact ⟨.Err (codeOf .InvalidArgument), out, rfl⟩

/-- Concrete non-empty envelope round-trip exercising `encode_framed`, `decode_framed`, and
`encode_decode_framed_roundtrip` with 2-byte header `[0xAA, 0xBB]` and 1-byte trailer `[0xCC]`. -/
theorem actual_framed_envelope_roundtrip :
    ∃ out' frameSlice,
      wire.encode_framed byteCodec taggedEnvelope () () 0x5A#u8 wireBuf4 =
        ok (.Ok 4#usize, out') ∧
      frameSlice.val = [0xAA#u8, 0xBB#u8, 0x5A#u8, 0xCC#u8] ∧
      wire.decode_framed byteCodec taggedEnvelope () () frameSlice 0#u8 =
        ok (.Ok (), 0x5A#u8) := by
  obtain ⟨r, out', head, tail, hh, ht, hcall, hlen, -, hpost⟩ :=
    encode_framed_spec byteCodec taggedEnvelope () () 0x5A#u8 wireBuf4 taggedPair_total
  have hhd : head = 2#usize := by
    change ok 2#usize = ok head at hh; simp only [ok.injEq] at hh; exact hh.symm
  have htl : tail = 1#usize := by
    change ok 1#usize = ok tail at ht; simp only [ok.injEq] at ht; exact ht.symm
  subst hhd; subst htl
  have hbuf4 : wireBuf4.val.length = 4 := rfl
  simp only [hbuf4, show (2#usize).val = 2 from rfl, show (1#usize).val = 1 from rfl,
    show ¬ (4 < 2 + 1) by decide, ↓reduceIte] at hpost
  obtain ⟨body_room, rc, body1, hbr_val, hbr_len, henc_c, hrc⟩ := hpost
  have hbr1 : body_room.val = [0#u8] := by
    rw [hbr_val]; rfl
  have henc_val : byteCodec.encode () 0x5A#u8 body_room =
      ok (.Ok 1#usize, Slice.from [0x5A#u8] (by scalar_tac)) := by
    dsimp only [byteCodec]
    simp [hbr1]
  rw [henc_val] at henc_c; simp only [ok.injEq, Prod.mk.injEq] at henc_c
  obtain ⟨rfl, rfl⟩ := henc_c
  simp only [show (1#usize).val = 1 from rfl, show ¬ (4 - 2 - 1 < 1) by decide, ↓reduceIte] at hrc
  obtain ⟨hdr, body, trl, rs, hdr1, trl1, -, hhl, hbd, htl', hseal, hrs⟩ := hrc
  have hseal_val : taggedEnvelope.«seal» () hdr body trl =
      ok (.Ok (), Slice.from [0xAA#u8, 0xBB#u8] (by scalar_tac), Slice.from [0xCC#u8] (by scalar_tac)) := by
    dsimp only [taggedEnvelope]; simp [hhl, htl']
  rw [hseal_val] at hseal; simp only [ok.injEq, Prod.mk.injEq] at hseal
  obtain ⟨rfl, rfl, rfl⟩ := hseal
  obtain ⟨total, rfl, htv, hout'⟩ := hrs
  have htot4 : total = 4#usize := UScalar.eq_of_val_eq (by simpa using htv)
  subst htot4
  have hout_eq : out'.val = [0xAA#u8, 0xBB#u8, 0x5A#u8, 0xCC#u8] := by
    rw [hout']; simp
  obtain ⟨frameSlice, htake, hdec⟩ :=
    encode_decode_framed_roundtrip byteCodec taggedEnvelope () () 0x5A#u8 0#u8 wireBuf4
      taggedPair_total hcall
      (fun head2 tail2 hdr2 body2 trl2 fs hh2 ht2 _ _ hsealed hfs => by
        change ok 2#usize = ok head2 at hh2; simp only [ok.injEq] at hh2; subst hh2
        change ok 1#usize = ok tail2 at ht2; simp only [ok.injEq] at ht2; subst ht2
        obtain ⟨hdr0, trl0, hhl0, htl0, hseal0⟩ := hsealed
        dsimp only [taggedEnvelope] at hseal0 ⊢
        simp only [show (2#usize).val = 2 from rfl, show (1#usize).val = 1 from rfl] at hhl0 htl0
        simp only [hhl0, htl0, ↓reduceDIte, ok.injEq, Prod.mk.injEq] at hseal0
        obtain ⟨-, rfl, rfl⟩ := hseal0
        have hfl : fs.val.length = 2 + body2.val.length + 1 := by
          rw [hfs]; simp [List.length_append]; omega
        have h3 : 3 ≤ fs.val.length := by omega
        have h0 : fs.val[0]? = some 0xAA#u8 := by rw [hfs]; rfl
        have h1 : fs.val[1]? = some 0xBB#u8 := by rw [hfs]; rfl
        have hlast : fs.val[fs.val.length - 1]? = some 0xCC#u8 := by
          rw [hfl, show 2 + body2.val.length + 1 - 1 =
            ((Slice.from [0xAA#u8, 0xBB#u8] (by scalar_tac)).val ++ body2.val).length by
            simp; omega, hfs, List.getElem?_append_right (Nat.le_refl _)]
          simp
        simp only [h3, h0, h1, hlast, and_self, ↓reduceDIte, ↓reduceIte]
        congr 2; apply Slice.ext
        simp only [Slice.from_val]
        rw [hfl, hfs]
        simp [show 2 + body2.val.length + 1 - 3 = body2.val.length by omega])
      (fun body2 hbody2 => by
        obtain ⟨body_room2, body12, written2, -, henc_b, hbody_eq⟩ := hbody2
        dsimp only [byteCodec] at henc_b ⊢
        split_ifs at henc_b with hle
        · simp only [ok.injEq, Prod.mk.injEq, core.result.Result.Ok.injEq] at henc_b
          obtain ⟨rfl, rfl⟩ := henc_b
          have h0 : body2.val[0]? = some 0x5A#u8 := by
            rw [hbody_eq]
            simp only [show (1#usize).val = 1 from rfl, Slice.from_val]
            cases hbr : body_room2.val with
            | nil => rw [hbr] at hle; simp at hle
            | cons x xs => simp
          rw [h0]
        · simp at henc_b)
  exact ⟨out', frameSlice, hcall, by rw [htake, hout_eq]; rfl, hdec⟩

end UpCoreTransport.NonVacuity