-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Loan

/-!
# Split `Tx`/`Rx` zero-copy traits, borrowed-header submission, and `RoutePort`

Exact specifications covering:
* `Loopback` borrowed-metadata submission (`admit_route_ref`, `set_meta_ref`, `reserve_frame_ref`,
  `described_ref`, `RouteEntry::accepts_frame_ref`, `payload_bytes`) and its `UZeroCopyRefSubmit`,
  `UZeroCopyTx`, and `UZeroCopyRx` instances.
* Direction-checked route preparation (`prepare_tx_route`, `prepare_rx_route`,
  `prepare_bidi_route`) and `write_tx_at`.
* Scoped helpers (`publish_ref_with`, `finish_tx_publish`, `publish_tx_with`, `inspect_loan_ref`,
  `receive_rx_with`) and `RoutePort`.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

variable {S B N M : Usize}

/-! ## `Loopback` borrowed-metadata operations -/

theorem loopback_payload_bytes_spec (len : Option U32) :
    loopback.payload_bytes len =
      ok (match len with | none => 0#usize | some n => UScalar.cast .Usize n) := by
  unfold loopback.payload_bytes; cases len <;> rfl

def MatchesRef (e : loopback.RouteEntry) (m : frame.FrameMetaRef) : Prop :=
  e.format = m.format ∧ OptRel UUriSame e.source m.attributes.source ∧
    OptRel UUriSame e.sink m.attributes.sink

theorem accepts_frame_ref_spec (e : loopback.RouteEntry) (m : frame.FrameMetaRef) :
    ∃ r, loopback.RouteEntry.impl.accepts_frame_ref e m = ok r ∧ (r = true ↔ MatchesRef e m) := by
  unfold loopback.RouteEntry.impl.accepts_frame_ref MatchesRef
  obtain ⟨b1, h1, i1⟩ := same_uuri_spec e.source m.attributes.source
  obtain ⟨b2, h2, i2⟩ := same_uuri_spec e.sink m.attributes.sink
  simp only [frame_ref_wire_format_spec, frame_ref_attributes_spec, wire_format_eq_spec,
    address_ref_spec, h1, h2, bind_ok]
  exact chain_step decide_eq_true_iff (chain_step i1 ⟨b2, rfl, i2⟩)

theorem admit_route_ref_spec (lb : LB S B N M) (m : frame.FrameMetaRef) (st : frame.RouteSetup) :
    ∃ r lb', loopback.Loopback.impl.admit_route_ref lb m st = ok (r, lb') ∧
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
          h.origin = lb.lanes.origin ∧
          openRoute lb' h = some (openEntry h.generation st m.format m.attributes.source m.attributes.sink) ∧
          ∃ i : Usize, i.val = h.index.val ∧
            (∃ e, lb.routes.val[i.val]? = some e ∧ Closed e ∧ h.generation = e.generation) ∧
            ∃ pr, lb' = { lb with routes := lb.routes.set i (openEntry h.generation st m.format m.attributes.source m.attributes.sink),
                                  peak_routes := pr } := by
  unfold loopback.Loopback.impl.admit_route_ref
  simp only [frame_ref_attributes_spec, frame_ref_wire_format_spec, bind_ok]
  exact admit_route_parts_spec lb m.attributes.source m.attributes.sink m.format st

/-- Frame written into slot `i` when copying a fitting borrowed view `m`. -/
def writtenMetaRef (lb : LB S B N M) (i : Usize) (m : frame.FrameMetaRef)
    (ht : TokenFits N m.attributes) (hp : TraceFits M m.attributes) : frame.FrameMeta N M :=
  { attributes := canonFromView (lb.metas.val.getD i.val (emptyFrame N M)).attributes m.attributes ht hp,
    payload_len := m.payload_len, format := m.format }

theorem set_meta_ref_spec (lb : LB S B N M) (i : Usize) (m : frame.FrameMetaRef)
    (ht : TokenFits N m.attributes) (hp : TraceFits M m.attributes) :
    loopback.Loopback.impl.set_meta_ref lb i m = ok (withMeta lb i (writtenMetaRef lb i m ht hp)) := by
  unfold loopback.Loopback.impl.set_meta_ref
  simp only [lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
    core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair]
  have hlen_m : (Array.to_slice lb.metas).val.length = S.val := by simp [Array.to_slice]
  have hlen_p : (Array.to_slice lb.meta_present).val.length = S.val := by simp [Array.to_slice]
  by_cases hi : i.val < S.val
  · have hm_lt : i.val < lb.metas.val.length := by rw [array_len]; exact hi
    have hp_lt : i.val < lb.meta_present.val.length := by rw [array_len]; exact hi
    have hm : (Array.to_slice lb.metas).val[i.val]? = some (lb.metas.val[i.val]'hm_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hm_lt]
    have hp' : (Array.to_slice lb.meta_present).val[i.val]? =
        some (lb.meta_present.val[i.val]'hp_lt) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hp_lt]
    have hgetd : lb.metas.val.getD i.val (emptyFrame N M) = lb.metas.val[i.val]'hm_lt :=
      List.getD_eq_getElem _ _ hm_lt
    rw [hm, hp']
    simp only [frame_write_slot_ref_spec m _ _ ht hp, bind_ok, from_slice_set, withMeta,
      writtenMetaRef, hgetd]; rfl
  · have hm : (Array.to_slice lb.metas).val[i.val]? = none :=
      List.getElem?_eq_none (by rw [hlen_m]; omega)
    have hp' : (Array.to_slice lb.meta_present).val[i.val]? = none :=
      List.getElem?_eq_none (by rw [hlen_p]; omega)
    have hm' : lb.metas.val[i.val]? = none := by simpa [Array.to_slice] using hm
    have hp'' : lb.meta_present.val[i.val]? = none := by simpa [Array.to_slice] using hp'
    rw [hm, hp']
    simp only [from_slice_same, withMeta, array_set_out _ _ _ hm', array_set_out _ _ _ hp'']

/-- Reserved length of a borrowed frame view: its payload length, or zero when absent. -/
def frameRefLen (m : frame.FrameMetaRef) : Usize :=
  match m.payload_len with | none => 0#usize | some l => UScalar.cast .Usize l

theorem reserve_frame_ref_spec (lb : LB S B N M) (h : frame.RouteHandle) (m : frame.FrameMetaRef) :
    ∃ r, loopback.Loopback.impl.reserve_frame_ref lb h m = ok r ∧
      match sendRoute lb h with
      | .Err x => r = (.Err x, lb)
      | .Ok e =>
        ((¬ MatchesRef e m ∨ ¬ SendOKRef m ∨ e.max_payload_len.val < (frameRefLen m).val) →
          r = (.Err (codeOf .InvalidArgument), lb)) ∧
        (MatchesRef e m → SendOKRef m → (frameRefLen m).val ≤ e.max_payload_len.val →
          ((¬ TokenFits N m.attributes ∨ ¬ TraceFits M m.attributes) →
            r = (.Err (codeOf .ResourceExhausted), lb)) ∧
          (∀ (ht : TokenFits N m.attributes) (hp : TraceFits M m.attributes),
            ∃ rr lb1, loopback.Loopback.impl.claim lb h e.max_payload_len (frameRefLen m) = ok (rr, lb1) ∧
              match rr with
              | .Err x => r = (.Err x, lb1)
              | .Ok res => r = (.Ok res, withMeta lb1 (UScalar.cast .Usize res.slot)
                  (writtenMetaRef lb1 (UScalar.cast .Usize res.slot) m ht hp)))) := by
  unfold loopback.Loopback.impl.reserve_frame_ref
  rw [sending_spec, bind_ok]
  cases sendRoute lb h with
  | Err x => exact ⟨_, rfl, rfl⟩
  | Ok e =>
    obtain ⟨b, hb, pb⟩ := accepts_frame_ref_spec e m
    simp only [hb, bind_ok]
    by_cases hf : MatchesRef e m
    swap
    · exact ⟨(.Err (codeOf .InvalidArgument), lb), by simp [pb, hf, status_eq],
        ⟨fun _ => rfl, fun hfm => absurd hfm hf⟩⟩
    rw [pb.mpr hf]
    simp only [↓reduceIte, frame_ref_validate_for_send_spec, bind_ok]
    by_cases hv : SendOKRef m
    swap
    · exact ⟨(.Err (codeOf .InvalidArgument), lb), by simp [ite_eq_right hv],
        ⟨fun _ => rfl, fun _ hvm => absurd hvm hv⟩⟩
    simp only [ite_eq_left hv, frame_ref_payload_len_spec, loopback_payload_bytes_spec, lift, bind_ok]
    have hfl : (match m.payload_len with | none => 0#usize | some n => UScalar.cast .Usize n) =
        frameRefLen m := rfl
    rw [hfl]
    have hcm := cast_u32_usize e.max_payload_len
    by_cases hlen : frameRefLen m > UScalar.cast .Usize e.max_payload_len
    · have hlt : e.max_payload_len.val < (frameRefLen m).val := by scalar_tac
      exact ⟨(.Err (codeOf .InvalidArgument), lb), by simp [hlen, status_eq],
        ⟨fun _ => rfl, fun _ _ hle => absurd hle (Nat.not_le.mpr hlt)⟩⟩
    · have hle : (frameRefLen m).val ≤ e.max_payload_len.val := by scalar_tac
      simp only [hlen, ↓reduceIte, frame_ref_attributes_spec, text_too_long_spec, bind_ok]
      by_cases ht : TokenFits N m.attributes
      swap
      · have hxt : ∃ s ∈ m.attributes.token, ¬ TextFits N s := by
          by_contra hall; exact ht (fun s hs => by by_contra hb; exact hall ⟨s, hs, hb⟩)
        refine ⟨(.Err (codeOf .ResourceExhausted), lb), ?_,
          ⟨fun hbad => by rcases hbad with h1 | h2 | h3; exact absurd hf h1; exact absurd hv h2; omega,
           fun _ _ _ => ⟨fun _ => rfl, fun htt _ => absurd htt ht⟩⟩⟩
        rw [decide_eq_true hxt]; simp [status_eq]
      have hnt : ¬ ∃ s ∈ m.attributes.token, ¬ TextFits N s := by
        rintro ⟨s, hs, hb⟩; exact hb (ht s hs)
      by_cases hp : TraceFits M m.attributes
      swap
      · have hxp : ∃ s ∈ m.attributes.traceparent, ¬ TextFits M s := by
          by_contra hall; exact hp (fun s hs => by by_contra hb; exact hall ⟨s, hs, hb⟩)
        refine ⟨(.Err (codeOf .ResourceExhausted), lb), ?_,
          ⟨fun hbad => by rcases hbad with h1 | h2 | h3; exact absurd hf h1; exact absurd hv h2; omega,
           fun _ _ _ => ⟨fun _ => rfl, fun _ hpp => absurd hpp hp⟩⟩⟩
        rw [decide_eq_false hnt, decide_eq_true hxp]; simp [status_eq]
      have hnp : ¬ ∃ s ∈ m.attributes.traceparent, ¬ TextFits M s := by
        rintro ⟨s, hs, hb⟩; exact hb (hp s hs)
      obtain ⟨⟨rr, lb1⟩, hc, -⟩ := claim_spec lb h e.max_payload_len (frameRefLen m)
      simp only [decide_eq_false hnt, decide_eq_false hnp, Bool.false_eq_true, ↓reduceIte,
        hc, bind_ok]
      cases rr with
      | Err err =>
        exact ⟨(.Err err, lb1), rfl,
          ⟨fun hbad => by rcases hbad with h1 | h2 | h3; exact absurd hf h1; exact absurd hv h2; omega,
           fun _ _ _ => ⟨fun hbad => by rcases hbad with h1 | h2; exact absurd ht h1; exact absurd hp h2,
            fun _ _ => ⟨.Err err, lb1, rfl, rfl⟩⟩⟩⟩
      | Ok res =>
        refine ⟨(.Ok res, withMeta lb1 (UScalar.cast .Usize res.slot)
            (writtenMetaRef lb1 (UScalar.cast .Usize res.slot) m ht hp)), ?_,
          ⟨fun hbad => by rcases hbad with h1 | h2 | h3; exact absurd hf h1; exact absurd hv h2; omega,
           fun _ _ _ => ⟨fun hbad => by rcases hbad with h1 | h2; exact absurd ht h1; exact absurd hp h2,
            fun _ _ => ⟨.Ok res, lb1, rfl, rfl⟩⟩⟩⟩
        simp [tx_slot_spec, set_meta_ref_spec lb1 _ m ht hp]

theorem described_ref_spec (lb : LB S B N M) (loan : lease.RxLease) :
    loopback.Loopback.impl.described_ref lb loan =
      ok (match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | none => .Err (codeOf .FailedPrecondition)
          | some _ => match slotMeta lb loan.slot.val with
            | some m => .Ok (frameMetaRefView m)
            | none => .Err (codeOf .Internal)) := by
  unfold loopback.Loopback.impl.described_ref
  rw [described_spec, bind_ok]
  cases liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rfl
  | some _ =>
    cases slotMeta lb loan.slot.val with
    | none => rfl
    | some m => simp [as_frame_ref_eq]

/-! ## `Loopback` `UZeroCopyRefSubmit`, `UZeroCopyTx`, and `UZeroCopyRx` instances -/

theorem loopback_ref_submit_prepare_eq (lb : LB S B N M) (m : frame.FrameMetaRef)
    (st : frame.RouteSetup) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRefSubmit S B N M).prepare_loan_route_ref lb m st =
      loopback.Loopback.impl.admit_route_ref lb m st ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRefSubmit.prepare_loan_route_ref lb m st =
      loopback.Loopback.impl.admit_route_ref lb m st := ⟨rfl, rfl⟩

theorem loopback_ref_submit_reserve_eq (lb : LB S B N M) (h : frame.RouteHandle)
    (m : frame.FrameMetaRef) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRefSubmit S B N M).reserve_loan_ref lb h m =
      loopback.Loopback.impl.reserve_frame_ref lb h m ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRefSubmit.reserve_loan_ref lb h m =
      loopback.Loopback.impl.reserve_frame_ref lb h m := ⟨rfl, rfl⟩

theorem loopback_tx_reserve_eq (lb : LB S B N M) (r : frame.TxRoute) (m : frame.FrameMetaRef) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx S B N M).reserve_tx_ref lb r m =
      loopback.Loopback.impl.reserve_frame_ref lb r m ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx.reserve_tx_ref lb r m =
      loopback.Loopback.impl.reserve_frame_ref lb r m := by
  have h : loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx.reserve_tx_ref lb r m =
      loopback.Loopback.impl.reserve_frame_ref lb r m := by
    simp [loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx.reserve_tx_ref,
      frame.TxRoute.impl.handle]
  exact ⟨h, h⟩

theorem loopback_tx_slot_mut_eq (lb : LB S B N M) (tx : lease.TxReservation) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx S B N M).tx_slot_mut lb tx =
      loopback.Loopback.impl.writable lb tx ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx.tx_slot_mut lb tx =
      loopback.Loopback.impl.writable lb tx := ⟨rfl, rfl⟩

theorem loopback_tx_commit_eq (lb : LB S B N M) (tx : lease.TxReservation) (w : Option U32) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx S B N M).commit_tx lb tx w =
      loopback.Loopback.impl.publish lb tx w ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx.commit_tx lb tx w =
      loopback.Loopback.impl.publish lb tx w := ⟨rfl, rfl⟩

theorem loopback_tx_abort_eq (lb : LB S B N M) (tx : lease.TxReservation) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx S B N M).abort_tx lb tx =
      loopback.Loopback.impl.give_up lb tx ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyTx.abort_tx lb tx =
      loopback.Loopback.impl.give_up lb tx := ⟨rfl, rfl⟩

theorem loopback_rx_drain_mark_eq (lb : LB S B N M) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx S B N M).rx_drain_mark lb =
      lease.LeaseTable.impl.drain_mark lb.lanes ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.rx_drain_mark lb =
      lease.LeaseTable.impl.drain_mark lb.lanes := ⟨rfl, rfl⟩

theorem loopback_rx_try_receive_eq (lb : LB S B N M) (r : frame.RxRoute) (mark : frame.DrainMark) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx S B N M).try_receive_rx lb r mark =
      (do
        let (res, lb1) ← loopback.Loopback.impl.take lb r mark
        match res with
        | .Ok none => ok (.Ok .Empty, lb1)
        | .Ok (some loan) => ok (.Ok (.Frame loan), lb1)
        | .Err e => ok (.Err e, lb1)) ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.try_receive_rx lb r mark =
      (do
        let (res, lb1) ← loopback.Loopback.impl.take lb r mark
        match res with
        | .Ok none => ok (.Ok .Empty, lb1)
        | .Ok (some loan) => ok (.Ok (.Frame loan), lb1)
        | .Err e => ok (.Err e, lb1)) := by
  have h : loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.try_receive_rx lb r mark =
      (do
        let (res, lb1) ← loopback.Loopback.impl.take lb r mark
        match res with
        | .Ok none => ok (.Ok .Empty, lb1)
        | .Ok (some loan) => ok (.Ok (.Frame loan), lb1)
        | .Err e => ok (.Err e, lb1)) := by
    simp only [loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.try_receive_rx,
      frame.RxRoute.impl.handle, bind_ok]
    congr 1; funext ⟨res, lb1⟩
    cases res with
    | Err _ => rfl
    | Ok o => cases o <;> rfl
  exact ⟨h, h⟩

theorem loopback_rx_view_eq (lb : LB S B N M) (loan : lease.RxLease) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx S B N M).rx_view lb loan =
      loopback.Loopback.impl.readable lb loan ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.rx_view lb loan =
      loopback.Loopback.impl.readable lb loan := ⟨rfl, rfl⟩

theorem loopback_rx_meta_ref_eq (lb : LB S B N M) (loan : lease.RxLease) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx S B N M).rx_meta_ref lb loan =
      loopback.Loopback.impl.described_ref lb loan ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.rx_meta_ref lb loan =
      loopback.Loopback.impl.described_ref lb loan := ⟨rfl, rfl⟩

theorem loopback_rx_return_eq (lb : LB S B N M) (loan : lease.RxLease) :
    (loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx S B N M).return_rx lb loan =
      loopback.Loopback.impl.give_back lb loan ∧
    loopback.Loopback.Insts.Up_coreTransportUZeroCopyRx.return_rx lb loan =
      loopback.Loopback.impl.give_back lb loan := ⟨rfl, rfl⟩

/-! ## Direction-checked route preparation and `write_tx_at` -/

theorem prepare_tx_route_spec {P : Type} (rs : transport.UZeroCopyRefSubmit P)
    (port : P) (m : frame.FrameMetaRef) (st : frame.RouteSetup) :
    if (directionAllows st.direction).1 then
      (∀ h port', rs.prepare_loan_route_ref port m st = ok (.Ok h, port') →
        transport.prepare_tx_route rs port m st = ok (.Ok h, port')) ∧
      (∀ (e : status.UStatusCode) port', rs.prepare_loan_route_ref port m st = ok (.Err e, port') →
        transport.prepare_tx_route rs port m st = ok (.Err (refusalStatus e), port'))
    else transport.prepare_tx_route rs port m st = ok (.Err (codeOf .FailedPrecondition), port) := by
  unfold transport.prepare_tx_route
  simp only [setup_direction_spec, allows_send_spec, bind_ok]
  cases (directionAllows st.direction).1 with
  | false => simp [from_code_eq]
  | true =>
    constructor
    · intro h p hr; simp [hr, tx_route_new_spec]
    · intro e p hr; simp [hr, not_exposed_spec, commit_status_spec, notExposed]

theorem prepare_rx_route_spec {P : Type} (rs : transport.UZeroCopyRefSubmit P)
    (port : P) (m : frame.FrameMetaRef) (st : frame.RouteSetup) :
    if (directionAllows st.direction).2 then
      (∀ h port', rs.prepare_loan_route_ref port m st = ok (.Ok h, port') →
        transport.prepare_rx_route rs port m st = ok (.Ok h, port')) ∧
      (∀ (e : status.UStatusCode) port', rs.prepare_loan_route_ref port m st = ok (.Err e, port') →
        transport.prepare_rx_route rs port m st = ok (.Err (refusalStatus e), port'))
    else transport.prepare_rx_route rs port m st = ok (.Err (codeOf .FailedPrecondition), port) := by
  unfold transport.prepare_rx_route
  simp only [setup_direction_spec, allows_receive_spec, bind_ok]
  cases (directionAllows st.direction).2 with
  | false => simp [from_code_eq]
  | true =>
    constructor
    · intro h p hr; simp [hr, rx_route_new_spec]
    · intro e p hr; simp [hr, not_exposed_spec, commit_status_spec, notExposed]

theorem prepare_bidi_route_spec {P : Type} (rs : transport.UZeroCopyRefSubmit P)
    (port : P) (m : frame.FrameMetaRef) (st : frame.RouteSetup) :
    if (directionAllows st.direction).1 && (directionAllows st.direction).2 then
      (∀ h port', rs.prepare_loan_route_ref port m st = ok (.Ok h, port') →
        transport.prepare_bidi_route rs port m st = ok (.Ok h, port')) ∧
      (∀ (e : status.UStatusCode) port', rs.prepare_loan_route_ref port m st = ok (.Err e, port') →
        transport.prepare_bidi_route rs port m st = ok (.Err (refusalStatus e), port'))
    else transport.prepare_bidi_route rs port m st = ok (.Err (codeOf .FailedPrecondition), port) := by
  unfold transport.prepare_bidi_route
  simp only [setup_direction_spec, allows_send_spec, allows_receive_spec, bind_ok]
  cases (directionAllows st.direction).1 with
  | false => simp [from_code_eq]
  | true =>
    cases (directionAllows st.direction).2 with
    | false => simp [from_code_eq]
    | true =>
      constructor
      · intro h p hr; simp [hr, bidi_route_new_spec]
      · intro e p hr; simp [hr, not_exposed_spec, commit_status_spec, notExposed]

theorem write_tx_at_spec {T : Type} (txi : transport.UZeroCopyTx T)
    (hslot : ∀ p tx, ∃ r back, txi.tx_slot_mut p tx = ok (r, back))
    (port : T) (tx : lease.TxReservation) (offset : Usize) (bytes : Slice U8) :
    ∃ r port', transport.write_tx_at txi port tx offset bytes = ok (r, port') ∧
      ∃ sr back, txi.tx_slot_mut port tx = ok (sr, back) ∧
        match sr with
        | .Err e => r = .Err (refusalStatus e) ∧ port' = back (.Err e)
        | .Ok slot =>
          ∃ b slot1, transport.copy_into slot offset bytes = ok (b, slot1) ∧
            port' = back (.Ok slot1) ∧
            r = if b then .Ok () else .Err (codeOf .OutOfRange) := by
  unfold transport.write_tx_at
  obtain ⟨sr, back, hsl⟩ := hslot port tx
  simp only [hsl, bind_ok]
  cases sr with
  | Err e =>
    exact ⟨.Err (refusalStatus e), back (.Err e),
      by simp [not_exposed_spec, commit_status_spec, notExposed], .Err e, back, rfl, rfl, rfl⟩
  | Ok slot =>
    obtain ⟨⟨b, slot1⟩, hcp, -⟩ := copy_into_spec slot offset bytes
    cases b with
    | true =>
      exact ⟨.Ok (), back (.Ok slot1), by simp [hcp], .Ok slot, back, rfl, true, slot1, hcp, rfl, rfl⟩
    | false =>
      exact ⟨.Err (codeOf .OutOfRange), back (.Ok slot1), by simp [hcp, from_code_eq],
        .Ok slot, back, rfl, false, slot1, hcp, rfl, rfl⟩

/-! ## Scoped helpers: `publish_ref_with`, `publish_tx_with`, `receive_rx_with`, and `RoutePort` -/

/-- Totality bundle for `UZeroCopyTx`. -/
structure TxTotal {P : Type} (t : transport.UZeroCopyTx P) : Prop where
  reserve : ∀ p r m, ∃ out, t.reserve_tx_ref p r m = ok out
  slot_mut : ∀ p tx, ∃ out, t.tx_slot_mut p tx = ok out
  commit : ∀ p tx w, ∃ out, t.commit_tx p tx w = ok out
  abort : ∀ p tx, ∃ out, t.abort_tx p tx = ok out

/-- Totality bundle for `UZeroCopyRx`. -/
structure RxTotal {P : Type} (r : transport.UZeroCopyRx P) : Prop where
  drain_mark : ∀ p, ∃ m, r.rx_drain_mark p = ok m
  try_receive : ∀ p rt m, ∃ out, r.try_receive_rx p rt m = ok out
  view : ∀ p l, ∃ out, r.rx_view p l = ok out
  meta_ref : ∀ p l, ∃ out, r.rx_meta_ref p l = ok out
  return_rx : ∀ p l, ∃ out, r.return_rx p l = ok out

theorem publish_ref_with_refuses_wrong_format {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (rs : transport.UZeroCopyRefSubmit P)
    (a : loan.LoanWriter W) (port : P) (route : frame.RouteHandle) (m : frame.FrameMetaRef)
    (writer : W) {n : U32} {fmt : frame.WireFormatId} (hp : m.payload_len = some n)
    (hf : a.required_wire_format writer = ok (some fmt)) (hne : fmt ≠ m.format) :
    loan.cursor.publish_ref_with z rs a port route m writer =
      ok (.Err (.Reserve (codeOf .InvalidArgument)), port, writer) := by
  simp [loan.cursor.publish_ref_with, frame_ref_payload_len_spec, frame_ref_wire_format_spec, hp,
    check_writer_format_spec a writer _ _ hf, writerFormatConflict_of_ne hne]

theorem publish_ref_with_spec {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit P)
    (hrs : ∀ p h m, ∃ rr p1, rs.reserve_loan_ref p h m = ok (rr, p1))
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (port : P) (route : frame.RouteHandle) (m : frame.FrameMetaRef) (writer : W)
    {required : Option frame.WireFormatId} (hf : a.required_wire_format writer = ok required) :
    ∃ r port' writer', loan.cursor.publish_ref_with z rs a port route m writer = ok (r, port', writer') ∧
      if m.payload_len.isSome ∧ writerFormatConflict required m.format then
        r = .Err (.Reserve (codeOf .InvalidArgument)) ∧ port' = port ∧ writer' = writer
      else ∃ rr port1, rs.reserve_loan_ref port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = .Err (.Reserve (refusalStatus e)) ∧ port' = port1 ∧ writer' = writer
        | .Ok tx => loan.cursor.finish_publish z a port1 tx m.payload_len writer = ok (r, port', writer') := by
  unfold loan.cursor.publish_ref_with
  rw [frame_ref_payload_len_spec, bind_ok, frame_ref_wire_format_spec, bind_ok,
    check_writer_format_spec a writer _ _ hf, bind_ok]
  by_cases h : m.payload_len.isSome ∧ writerFormatConflict required m.format
  · simp only [ite_eq_left h]
    exact ⟨_, port, writer, rfl, rfl, rfl, rfl⟩
  simp only [ite_eq_right h]
  obtain ⟨rr, port1, hres⟩ := hrs port route m
  simp only [hres, bind_ok]
  cases rr with
  | Err e =>
    exact ⟨.Err (.Reserve (refusalStatus e)), port1, writer,
      by simp [not_exposed_spec, commit_status_spec, notExposed], .Err e, port1, rfl, rfl, rfl, rfl⟩
  | Ok tx =>
    cases hm : m.payload_len with
    | none =>
      obtain ⟨⟨cr, port2⟩, hcom⟩ := hz.commit port1 tx none
      cases cr with
      | Ok _ =>
        exact ⟨.Ok (), port2, writer, by simp [loan.cursor.finish_publish, hcom],
          .Ok tx, port1, rfl, by simp [loan.cursor.finish_publish, hcom]⟩
      | Err d =>
        exact ⟨.Err (.Commit d), port2, writer, by simp [loan.cursor.finish_publish, hcom],
          .Ok tx, port1, rfl, by simp [loan.cursor.finish_publish, hcom]⟩
    | some cap =>
      obtain ⟨⟨sr, back⟩, hslot⟩ := hz.slot_mut port1 tx
      cases sr with
      | Err e =>
        obtain ⟨⟨ar, port3⟩, hab⟩ := hz.abort (back (.Err e)) tx
        cases ar with
        | Ok _ =>
          exact ⟨.Err (.Write (.Slot (refusalStatus e)) none), port3, writer,
            by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, not_exposed_spec, commit_status_spec, notExposed, hab],
            .Ok tx, port1, rfl,
            by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, not_exposed_spec, commit_status_spec, notExposed, hab]⟩
        | Err d =>
          exact ⟨.Err (.Write (.Slot (refusalStatus e)) (some d)), port3, writer,
            by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, not_exposed_spec, commit_status_spec, notExposed, hab],
            .Ok tx, port1, rfl,
            by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, not_exposed_spec, commit_status_spec, notExposed, hab]⟩
      | Ok slot =>
        obtain ⟨outcome, writer1, slot1, hws, -⟩ := write_into_slot_spec a writer slot cap (ha writer slot)
        cases outcome with
        | Ok n =>
          obtain ⟨⟨cr, port3⟩, hcom⟩ := hz.commit (back (.Ok slot1)) tx (some n)
          cases cr with
          | Ok _ =>
            exact ⟨.Ok (), port3, writer1, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hcom],
              .Ok tx, port1, rfl, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hcom]⟩
          | Err d =>
            exact ⟨.Err (.Commit d), port3, writer1, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hcom],
              .Ok tx, port1, rfl, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hcom]⟩
        | Err fault =>
          obtain ⟨⟨ar, port3⟩, hab⟩ := hz.abort (back (.Ok slot1)) tx
          cases ar with
          | Ok _ =>
            exact ⟨.Err (.Write fault none), port3, writer1, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hab],
              .Ok tx, port1, rfl, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hab]⟩
          | Err d =>
            exact ⟨.Err (.Write fault (some d)), port3, writer1, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hab],
              .Ok tx, port1, rfl, by simp [loan.cursor.finish_publish, loan.cursor.settle_publish_outcome, hslot, hws, hab]⟩

theorem finish_tx_publish_spec {P W : Type}
    (t : transport.UZeroCopyTx P) (ht : TxTotal t)
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (port : P) (tx : lease.TxReservation) (plen : Option U32) (writer : W) :
    ∃ r port' writer', loan.cursor.finish_tx_publish t a port tx plen writer = ok (r, port', writer') ∧
      match plen with
      | none => ∃ cr, t.commit_tx port tx none = ok (cr, port') ∧ writer' = writer ∧
          r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
      | some cap =>
        ∃ sr back, t.tx_slot_mut port tx = ok (sr, back) ∧
          ∃ port2 outcome,
            (match sr with
             | .Err e =>
               outcome = .Err (.Slot (refusalStatus e)) ∧ port2 = back sr ∧ writer' = writer
             | .Ok slot =>
               ∃ slot1, loan.write_into_slot a writer slot cap = ok (outcome, writer', slot1) ∧
                 port2 = back (.Ok slot1)) ∧
            match outcome with
            | .Ok n => ∃ cr, t.commit_tx port2 tx (some n) = ok (cr, port') ∧
                r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
            | .Err fault => ∃ ar, t.abort_tx port2 tx = ok (ar, port') ∧
                r = .Err (.Write fault (match ar with | .Ok _ => none | .Err d => some d)) := by
  unfold loan.cursor.finish_tx_publish loan.cursor.settle_tx_publish_outcome
  cases plen with
  | none =>
    obtain ⟨⟨cr, port2⟩, hcom⟩ := ht.commit port tx none
    cases cr <;> exact ⟨_, port2, writer, by simp [hcom], _, hcom, rfl, rfl⟩
  | some cap =>
    obtain ⟨⟨sr, back⟩, hslot⟩ := ht.slot_mut port tx
    simp only [hslot, bind_ok, uncurry_apply_pair]
    cases sr with
    | Err e =>
      obtain ⟨⟨ar, port3⟩, hab⟩ := ht.abort (back (.Err e)) tx
      cases ar with
      | Ok _ =>
        exact ⟨.Err (.Write (.Slot (refusalStatus e)) none), port3, writer,
          by simp [not_exposed_spec, commit_status_spec, notExposed, hab],
          .Err e, back, rfl, back (.Err e), .Err (.Slot (refusalStatus e)), ⟨rfl, rfl, rfl⟩,
          .Ok (), hab, rfl⟩
      | Err d =>
        exact ⟨.Err (.Write (.Slot (refusalStatus e)) (some d)), port3, writer,
          by simp [not_exposed_spec, commit_status_spec, notExposed, hab],
          .Err e, back, rfl, back (.Err e), .Err (.Slot (refusalStatus e)), ⟨rfl, rfl, rfl⟩,
          .Err d, hab, rfl⟩
    | Ok slot =>
      obtain ⟨outcome, writer1, slot1, hws, -⟩ := write_into_slot_spec a writer slot cap (ha writer slot)
      simp only [hws, bind_ok, uncurry_apply_pair]
      cases outcome with
      | Ok n =>
        obtain ⟨⟨cr, port3⟩, hcom⟩ := ht.commit (back (.Ok slot1)) tx (some n)
        cases cr with
        | Ok _ =>
          exact ⟨.Ok (), port3, writer1, by simp [hcom], .Ok slot, back, rfl,
            back (.Ok slot1), .Ok n, ⟨slot1, hws, rfl⟩, .Ok (), hcom, rfl⟩
        | Err d =>
          exact ⟨.Err (.Commit d), port3, writer1, by simp [hcom], .Ok slot, back, rfl,
            back (.Ok slot1), .Ok n, ⟨slot1, hws, rfl⟩, .Err d, hcom, rfl⟩
      | Err fault =>
        obtain ⟨⟨ar, port3⟩, hab⟩ := ht.abort (back (.Ok slot1)) tx
        cases ar with
        | Ok _ =>
          exact ⟨.Err (.Write fault none), port3, writer1, by simp [hab], .Ok slot, back, rfl,
            back (.Ok slot1), .Err fault, ⟨slot1, hws, rfl⟩, .Ok (), hab, rfl⟩
        | Err d =>
          exact ⟨.Err (.Write fault (some d)), port3, writer1, by simp [hab], .Ok slot, back, rfl,
            back (.Ok slot1), .Err fault, ⟨slot1, hws, rfl⟩, .Err d, hab, rfl⟩

theorem publish_tx_with_refuses_wrong_format {P W : Type}
    (t : transport.UZeroCopyTx P) (a : loan.LoanWriter W) (port : P) (route : frame.TxRoute)
    (m : frame.FrameMetaRef) (writer : W) {n : U32} {fmt : frame.WireFormatId}
    (hp : m.payload_len = some n) (hf : a.required_wire_format writer = ok (some fmt))
    (hne : fmt ≠ m.format) :
    loan.cursor.publish_tx_with t a port route m writer =
      ok (.Err (.Reserve (codeOf .InvalidArgument)), port, writer) := by
  simp [loan.cursor.publish_tx_with, frame_ref_payload_len_spec, frame_ref_wire_format_spec, hp,
    check_writer_format_spec a writer _ _ hf, writerFormatConflict_of_ne hne]

theorem publish_tx_with_spec {P W : Type}
    (t : transport.UZeroCopyTx P) (ht : TxTotal t)
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (port : P) (route : frame.TxRoute) (m : frame.FrameMetaRef) (writer : W)
    {required : Option frame.WireFormatId} (hf : a.required_wire_format writer = ok required) :
    ∃ r port' writer', loan.cursor.publish_tx_with t a port route m writer = ok (r, port', writer') ∧
      if m.payload_len.isSome ∧ writerFormatConflict required m.format then
        r = .Err (.Reserve (codeOf .InvalidArgument)) ∧ port' = port ∧ writer' = writer
      else ∃ rr port1, t.reserve_tx_ref port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = .Err (.Reserve (refusalStatus e)) ∧ port' = port1 ∧ writer' = writer
        | .Ok tx => loan.cursor.finish_tx_publish t a port1 tx m.payload_len writer = ok (r, port', writer') := by
  unfold loan.cursor.publish_tx_with
  rw [frame_ref_payload_len_spec, bind_ok, frame_ref_wire_format_spec, bind_ok,
    check_writer_format_spec a writer _ _ hf, bind_ok]
  by_cases h : m.payload_len.isSome ∧ writerFormatConflict required m.format
  · simp only [ite_eq_left h]
    exact ⟨_, port, writer, rfl, rfl, rfl, rfl⟩
  simp only [ite_eq_right h]
  obtain ⟨⟨rr, port1⟩, hres⟩ := ht.reserve port route m
  simp only [hres, bind_ok]
  cases rr with
  | Err e =>
    exact ⟨.Err (.Reserve (refusalStatus e)), port1, writer,
      by simp [not_exposed_spec, commit_status_spec, notExposed], .Err e, port1, rfl, rfl, rfl, rfl⟩
  | Ok tx =>
    obtain ⟨r, port', writer', hfin, -⟩ := finish_tx_publish_spec t ht a ha port1 tx m.payload_len writer
    exact ⟨r, port', writer', by simp [hfin], .Ok tx, port1, rfl, hfin⟩

theorem inspect_loan_ref_spec {R : Type}
    (lr : loan.LoanReader R)
    (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (reader : R)
    (meta_ : core.result.Result frame.FrameMetaRef status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode) :
    ∃ out reader', loan.cursor.inspect_loan_ref lr reader meta_ payload = ok (out, reader') ∧
      match meta_, payload with
      | .Err e, _ => out = .AccessFailed (refusalStatus e) ∧ reader' = reader
      | .Ok _, .Err e => out = .AccessFailed (refusalStatus e) ∧ reader' = reader
      | .Ok h, .Ok p =>
        (DescribesRef h p →
          ∃ rr, lr.read reader h p = ok (rr, reader') ∧
            out = match rr with | .Ok _ => .Frame | .Err e => .ReaderFailed (refusalStatus e)) ∧
        (¬ DescribesRef h p → out = .AccessFailed (codeOf .Internal) ∧ reader' = reader) := by
  unfold loan.cursor.inspect_loan_ref
  cases meta_ with
  | Err e =>
    exact ⟨_, reader, by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl⟩
  | Ok h =>
    cases payload with
    | Err e =>
      exact ⟨_, reader, by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl⟩
    | Ok p =>
      obtain ⟨b, hb, hiff⟩ := frame_ref_describes_spec h p
      simp only [hb, bind_ok]
      cases b with
      | false =>
        have hnd : ¬ DescribesRef h p := by intro hd; have := hiff.mpr hd; cases this
        exact ⟨.AccessFailed (codeOf .Internal), reader, by simp [from_code_eq],
          fun hd => absurd hd hnd, fun _ => ⟨rfl, rfl⟩⟩
      | true =>
        have hd : DescribesRef h p := hiff.mp rfl
        obtain ⟨rr, r', hread⟩ := hlr reader h p
        cases rr with
        | Ok _ =>
          exact ⟨.Frame, r', by simp [hread], fun _ => ⟨.Ok (), hread, rfl⟩,
            fun hnd => absurd hd hnd⟩
        | Err e =>
          exact ⟨.ReaderFailed (refusalStatus e), r',
            by simp [hread, not_exposed_spec, commit_status_spec, notExposed],
            fun _ => ⟨.Err e, hread, rfl⟩, fun hnd => absurd hd hnd⟩

theorem receive_rx_with_spec {P R : Type}
    (rx_inst : transport.UZeroCopyRx P) (hrx : RxTotal rx_inst)
    (lr : loan.LoanReader R)
    (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (port : P) (route : frame.RxRoute) (mark : frame.DrainMark) (reader : R) :
    ∃ r port' reader', loan.cursor.receive_rx_with rx_inst lr port route mark reader = ok (r, port', reader') ∧
      ∃ pr port1, rx_inst.try_receive_rx port route mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Ok (.Failed (.Poll (refusalStatus e))) ∧ port' = port1 ∧ reader' = reader
        | .Ok .Empty => r = .Ok .Empty ∧ port' = port1 ∧ reader' = reader
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ port' = port1 ∧ reader' = reader
        | .Ok (.Frame rx) =>
          ∃ dm dv outcome rr, rx_inst.rx_meta_ref port1 rx = ok dm ∧
            rx_inst.rx_view port1 rx = ok dv ∧
            loan.cursor.inspect_loan_ref lr reader dm dv = ok (outcome, reader') ∧
            rx_inst.return_rx port1 rx = ok (rr, port') ∧
            match rr with
            | .Err d => r = .Err ⟨outcome, d⟩
            | .Ok _ => r = .Ok (match outcome with
                | .Frame => .Frame
                | .AccessFailed c => .Failed (.Access c)
                | .ReaderFailed c => .Failed (.Reader c)) := by
  unfold loan.cursor.receive_rx_with loan.cursor.finish_return_outcome
  obtain ⟨⟨pr, port1⟩, hpoll⟩ := hrx.try_receive port route mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, port1, reader, by simp [not_exposed_spec, commit_status_spec, notExposed],
      _, _, rfl, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty => exact ⟨_, port1, reader, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | WorkLimit => exact ⟨_, port1, reader, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨dm, hdm⟩ := hrx.meta_ref port1 rx
      obtain ⟨dv, hdv⟩ := hrx.view port1 rx
      obtain ⟨outcome, reader', hins, -⟩ := inspect_loan_ref_spec lr hlr reader dm dv
      obtain ⟨⟨rr, port2⟩, hret⟩ := hrx.return_rx port1 rx
      simp only [hdm, hdv, hins, hret, bind_ok, uncurry_apply_pair]
      cases rr with
      | Err d =>
        exact ⟨.Err ⟨outcome, d⟩, port2, reader', by simp, _, _, rfl, dm, dv, outcome, .Err d,
          hdm, hdv, hins, hret, rfl⟩
      | Ok _ =>
        cases outcome <;>
          exact ⟨_, port2, reader', by simp, _, _, rfl, dm, dv, _, .Ok (), hdm, hdv, hins, hret, rfl⟩

/-! ## `RoutePort` -/

theorem route_port_new_spec {P : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (port : P) (route : frame.RouteHandle) :
    loan.cursor.RoutePort.impl.new z port route = ok ({ port, route }, fun rp => rp.port) := rfl

theorem route_port_route_spec {P : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (rp : loan.cursor.RoutePort P N M) :
    loan.cursor.RoutePort.impl.route z rp = ok rp.route := rfl

theorem route_port_drain_mark_spec {P : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (rp : loan.cursor.RoutePort P N M) :
    loan.cursor.RoutePort.impl.drain_mark z rp = z.loan_drain_mark rp.port := rfl

theorem route_port_publish_with_refuses_wrong_format {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (a : loan.LoanWriter W)
    (rp : loan.cursor.RoutePort P N M) (m : frame.FrameMeta N M) (writer : W)
    {n : U32} {fmt : frame.WireFormatId} (hp : m.payload_len = some n)
    (hf : a.required_wire_format writer = ok (some fmt)) (hne : fmt ≠ m.format) :
    loan.cursor.RoutePort.impl.publish_with z a rp m writer =
      ok (.Err (.Reserve (codeOf .InvalidArgument)), rp, fun r => { rp with port := r.port }, writer) := by
  simp [loan.cursor.RoutePort.impl.publish_with,
    publish_with_refuses_wrong_format z a rp.port rp.route m writer hp hf hne]

theorem route_port_publish_with_spec {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (rp : loan.cursor.RoutePort P N M) (m : frame.FrameMeta N M) (writer : W)
    {required : Option frame.WireFormatId} (hf : a.required_wire_format writer = ok required) :
    ∃ r port' writer',
      loan.publish_with z a rp.port rp.route m writer = ok (r, port', writer') ∧
      loan.cursor.RoutePort.impl.publish_with z a rp m writer =
        ok (r, { rp with port := port' }, fun rp1 => { rp with port := rp1.port }, writer') := by
  obtain ⟨r, port', writer', hpub, -⟩ := publish_with_spec z hz a ha rp.port rp.route m writer hf
  exact ⟨r, port', writer', hpub, by simp [loan.cursor.RoutePort.impl.publish_with, hpub]⟩

theorem route_port_receive_with_spec {P Rd : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (lr : loan.LoanReader Rd) (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (rp : loan.cursor.RoutePort P N M) (mark : frame.DrainMark) (reader : Rd) :
    ∃ r port' reader',
      loan.receive_with z lr rp.port rp.route mark reader = ok (r, port', reader') ∧
      loan.cursor.RoutePort.impl.receive_with z lr rp mark reader =
        ok (r, { rp with port := port' }, fun rp1 => { rp with port := rp1.port }, reader') := by
  obtain ⟨r, port', reader', hrec, -⟩ := receive_with_spec z hz lr hlr rp.port rp.route mark reader
  exact ⟨r, port', reader', hrec, by simp [loan.cursor.RoutePort.impl.receive_with, hrec]⟩

theorem route_port_publish_ref_with_refuses_wrong_format {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (rs : transport.UZeroCopyRefSubmit P)
    (a : loan.LoanWriter W) (rp : loan.cursor.RoutePort P N M) (m : frame.FrameMetaRef)
    (writer : W) {n : U32} {fmt : frame.WireFormatId} (hp : m.payload_len = some n)
    (hf : a.required_wire_format writer = ok (some fmt)) (hne : fmt ≠ m.format) :
    loan.cursor.RoutePort.impl.publish_ref_with z rs a rp m writer =
      ok (.Err (.Reserve (codeOf .InvalidArgument)), rp, fun r => { rp with port := r.port }, writer) := by
  simp [loan.cursor.RoutePort.impl.publish_ref_with,
    publish_ref_with_refuses_wrong_format z rs a rp.port rp.route m writer hp hf hne]

theorem route_port_publish_ref_with_spec {P W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit P)
    (hrs : ∀ p h m, ∃ rr p1, rs.reserve_loan_ref p h m = ok (rr, p1))
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (rp : loan.cursor.RoutePort P N M) (m : frame.FrameMetaRef) (writer : W)
    {required : Option frame.WireFormatId} (hf : a.required_wire_format writer = ok required) :
    ∃ r port' writer',
      loan.cursor.publish_ref_with z rs a rp.port rp.route m writer = ok (r, port', writer') ∧
      loan.cursor.RoutePort.impl.publish_ref_with z rs a rp m writer =
        ok (r, { rp with port := port' }, fun rp1 => { rp with port := rp1.port }, writer') := by
  obtain ⟨r, port', writer', hpub, -⟩ :=
    publish_ref_with_spec z hz rs hrs a ha rp.port rp.route m writer hf
  exact ⟨r, port', writer', hpub, by simp [loan.cursor.RoutePort.impl.publish_ref_with, hpub]⟩

end UpCoreTransport
