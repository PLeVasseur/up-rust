-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHexAllProofs
import UpCoreUuid.Headline
import UpCoreUri.Headline
import UpCoreAttributes.Endpoint
import UpCoreAttributes.Scalars
import UpCoreAttributes.Text
import UpCoreAttributes.Trace
import UpCoreAttributes.Validate
import UpCoreAttributes.Header
import UpCoreAttributes.Owned
import UpCoreAttributes.Eq
import UpCoreTransport.Refine
import UpCoreTransport.Wire
import UpCoreTransport.Witness
import UpCorePlatform.Headline
import UpCorePlatform.NonVacuity
import UpCoreProfiles
import UpCoreBootDeadline
import UpCoreTime
import UpCoreUuid.SafetyIssuer

/-! # `up-core` release root

This root aggregates the refinement headlines covering the extracted `up-core` operations,
anchored to the pinned `UPProtocol.Spec` definitions with concrete non-vacuity witnesses and
local implementation contracts for internal helpers and modeled library calls. The URI parse,
checked-match and canonical-render relations establish success, value and refusal at the spec's
Option granularity. Directed Rust tests additionally distinguish Rust error variants and
ordering.

`UpCoreStatusHexAllProofs`, `UpCoreUuid.Headline`, `UpCoreUri.Headline` and the
`UpCoreAttributes.*` modules provide the proof roots. `UpCoreTransport.Wire` covers
`encode_framed`, `decode_framed`, and `NoEnvelope`, `UpCoreTransport.Refine` relates the lease
table and clean `Loopback` `Tx`/`Rx` operations to the pinned transport model,
`UpCorePlatform.Headline` covers geometry, native descriptors, capacity and byte order,
and `UpCoreTransport.Witness`, `UpCorePlatform.NonVacuity`, `UpCoreProfiles.Witness`,
`UpCoreBootDeadline.Witness`, `UpCoreTime.Witness`, and `UpCoreUuid.SafetyIssuer.Witness`
aggregate concrete non-vacuity witnesses across every slice into this root. -/

/-! ## `lake comparator` solution bindings (`proofs/comparator.json`)

Each theorem below discharges the identically named frozen statement in
`proofs/contract/UpCoreContract.lean` directly from the proved headline modules, without
importing `UpCoreContract` or introducing any `sorry` into `UpCoreAllProofs`. -/
namespace UpCoreContract

section StatusHex
open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex

theorem status_from_i32_refines (raw : I32) :
    ∃ r, status.UCode.impl.from_i32 raw = ok r ∧ (r.map absUCode =
      ({ code := absI32 raw } : UStatus).ucode?) :=
  UpCoreStatusHex.Headline.from_i32_refines raw

theorem status_refusal_from_code_refines (c : status.UCode) :
    ∃ r, status.RefusalCode.impl.from_code c = ok r ∧ (r.map (fun x => absUCode x.refused_code) =
      (refusal? (absUCode c)).map Subtype.val) :=
  UpCoreStatusHex.Headline.refusal_from_code_refines c

theorem status_ustatus_with_message_refines (c : status.UCode) (message : Str) :
    ∃ r, status.UStatus.impl.with_message c message = ok r ∧ ((∀ m : String, absBytes message = utf8 m →
        Rel r { code := ofUCode (absUCode c), message := some m }) ∧
      r.developer_message = some message ∧ r.detail_payloads.val = []) :=
  UpCoreStatusHex.Headline.ustatus_with_message_refines c message

theorem status_ustatus_into_result_refines (s : status.UStatus) :
    ∃ r, status.UStatus.impl.into_result s = ok r ∧ (∀ S, Rel s S →
      (S.ucode? = some .ok → r = .Ok ()) ∧ (S.ucode? ≠ some .ok → r = .Err s)) :=
  UpCoreStatusHex.Headline.ustatus_into_result_refines s

theorem hex_decode_u16_refines (text : Slice U8) :
    ∃ r, hex.decode_u16 text = ok r ∧ ((okValue r).map (·.val) = Hex.read? 4 (absChars text.val) ∧
      errValue r = fieldError 4 (absChars text.val)) :=
  UpCoreStatusHex.Headline.decode_u16_refines text

theorem hex_encode_lower_into_refines (bytes out : Slice U8) :
    ∃ r, hex.encode_lower_into bytes out = ok r ∧ (errValue r.1 = (if out.length / 2 < bytes.length then some .OutputTooSmall else none) ∧
      (out.length / 2 < bytes.length → r.2 = out) ∧
      (bytes.length ≤ out.length / 2 →
        (okValue r.1).map (·.val) = some (2 * bytes.length) ∧
        absChars (r.2.val.take (2 * bytes.length)) = bytes.val.flatMap (fun b => Hex.digits true 2 b.val) ∧
        r.2.val.drop (2 * bytes.length) = out.val.drop (2 * bytes.length))) :=
  UpCoreStatusHex.Headline.encode_lower_into_refines bytes out

theorem hex_encode_u16_short_upper_refines (v : U16) :
    ∃ r, hex.encode_u16_short_upper v = ok r ∧ (absChars (r.1.val.take r.2.val) = Hex.short v.val ∧
      r.2.val = Hex.width v.val ∧ ∀ x ∈ r.1.val.drop r.2.val, x.val = 0) :=
  UpCoreStatusHex.Headline.encode_u16_short_upper_refines v

end StatusHex

section Uuid
open Aeneas Aeneas.Std Result
open UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

theorem uuid_is_uprotocol_refines (u : uuid.UUID) :
    ∃ b, uuid.UUID.impl.is_uprotocol u = ok b ∧ (b = (absUuid u).isV7) :=
  UpCoreUuid.Headline.is_uprotocol_refines u

theorem uuid_is_expired_refines (u : uuid.UUID) (ttl : Option U32) (now : U64) :
    ∃ b, uuid.UUID.impl.is_expired u ttl now = ok b ∧ (b = (absUuid u).expired (ttl.map absTtl) now.val) :=
  UpCoreUuid.Headline.is_expired_refines u ttl now

theorem uuid_parse_uprotocol_refines (text : Slice U8) :
    ∃ r, uuid.UUID.impl.parse_uprotocol text = ok r ∧ (okUuid r = (UUID.parse? (String.ofList (absChars text.val))).filter UUID.isV7 ∧
      errValue r = uprotocolError (absChars text.val)) :=
  UpCoreUuid.Headline.parse_uprotocol_refines text

theorem uuid_to_hyphenated_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.to_hyphenated u = ok r ∧ (String.ofList (absChars r.val) = (absUuid u).text) :=
  UpCoreUuid.Headline.to_hyphenated_refines u

theorem uuid_issue_full_refines (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log)
    (rev now entropy : U64) :
    ∃ p, uuid.issuer.UuidIssuer.impl.issue s rev now entropy = ok p ∧ ((match p.1 with
      | .Ok u => ∃ x, issue? log rev.val now.val entropy.val = some x ∧
          absUuid u = V7.pack x ∧ Represents p.2 (commit log rev.val now.val entropy.val)
      | .Err _ => p.2 = s ∧
          (issue? log rev.val now.val entropy.val = none ∨ s.issued_count.val = 2 ^ 64 - 1)) ∧
      errValue p.1 = issueError log rev.val now.val entropy.val) :=
  UpCoreUuid.Headline.issue_full_refines s log hs rev now entropy

end Uuid

section UUri
open Aeneas Aeneas.Std Result
open UpCoreUri

theorem uuri_new_refines (a : UpCoreStatusHex.uri.AuthorityName) (e : UpCoreStatusHex.uri.EntityId) (ver : U8) (res : U16) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.new a e ver res = ok r ∧ (match validity (decide (128 < a.byte_len.val)) (absUUri ⟨a, e, ver, res⟩) with
      | .Ok _ => r = .Ok ⟨a, e, ver, res⟩ ∧ (absUUri ⟨a, e, ver, res⟩).wellFormed = true ∧ AuthorityWf a
      | .Err err => r = .Err err ∧ (absUUri ⟨a, e, ver, res⟩).wellFormed = false) :=
  UpCoreUri.Headline.UUri.new_refines a e ver res

theorem uuri_checked_match_refines (p c : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.filter.UUri.impl.checked_match p c = ok r ∧ (match r with
      | .Ok b =>
        (absUUri p).wellFormed = true ∧ (absUUri c).wellFormed = true ∧
        some b = (absUUri p).checkedMatch (absUUri c)
      | .Err _ =>
        ((absUUri p).wellFormed = false ∨ (absUUri c).wellFormed = false) ∧
        (absUUri p).checkedMatch (absUUri c) = none) :=
  UpCoreUri.Headline.filter.UUri.checked_match_refines p c

theorem uuri_parse_refines (bs : Slice U8) :
    ∃ r, UpCoreStatusHex.uri.parse.UUri.impl.parse bs = ok r ∧ ((resultToOption r).map absUUri =
        (match String.fromUTF8? (toByteArray (absBytes bs)) with
         | some s => UPProtocol.Basics.UUri.parse? s
         | none => none) ∧
      (∀ u, r = .Ok u → AuthorityWf u.authority_field)) :=
  UpCoreUri.Headline.parse.UUri.parse_refines bs

theorem uuri_to_uri_text_refines (u : UpCoreStatusHex.uri.UUri) :
    ∃ r, UpCoreStatusHex.uri.render.UUri.impl.to_uri_text u = ok r ∧ ((resultToOption r).map absUriText = (absUUri u).canonical?.map (fun s => s.toUTF8.toList) ∧
      (u.authority_field.byte_len.val > 128 → r = .Err .AuthorityTooLong) ∧
      (∀ ru, r = .Ok ru → ru.byte_len.val ≤ 151 ∧ UriTextWf ru ∧
        String.fromUTF8? (toByteArray (absUriText ru)) = (absUUri u).canonical?)) :=
  UpCoreUri.Headline.UUri.to_uri_text_refines u

end UUri

section Attributes
open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreAttributes

theorem attributes_is_valid_eq (v : attributes.header.UAttributesRef) (hasPayload : Bool) :
    attributes.validate.UAttributesRef.impl.is_valid v hasPayload =
      ok (valid (absView v) hasPayload) :=
  UpCoreAttributes.is_valid_eq v hasPayload

theorem attributes_can_send_eq (m : attributes.header.UMessage) :
    attributes.validate.UMessage.impl.can_send m = ok (canSend (absMessage m)) :=
  UpCoreAttributes.can_send_eq m

theorem attributes_owned_init_validated_spec {N M : Usize}
    (self : attributes.owned.UAttributes N M) (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) (has_payload : Bool) :
    ∃ r out, attributes.owned.UAttributes.impl.init_validated self v rules has_payload = ok (r, out) ∧
      (verdict rules v has_payload = .Ok () → ∀ (ht : TokenFits N v) (hp : TraceFits M v),
        r = .Ok () ∧ out = canonFromView self v ht hp ∧ ownedView out = v ∧
          validWith (absRules rules) (absView (ownedView out)) has_payload = true) ∧
      (verdict rules v has_payload ≠ .Ok () →
        r = .Err ⟨3#i32⟩ ∧ out = self) ∧
      (verdict rules v has_payload = .Ok () → ¬ (TokenFits N v ∧ TraceFits M v) →
        r = .Err ⟨8#i32⟩ ∧ out = self) :=
  UpCoreAttributes.owned_init_validated_spec self v rules has_payload

end Attributes

section Wire
open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreTransport

theorem wire_no_envelope_seal_spec (e : wire.NoEnvelope) (header payload trailer : Slice U8) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.seal e header payload trailer =
      ok ((if header.val.isEmpty ∧ trailer.val.isEmpty then .Ok ()
           else .Err (codeOf .InvalidArgument)), header, trailer) :=
  UpCoreTransport.no_envelope_seal_spec e header payload trailer

theorem wire_no_envelope_verify_spec (e : wire.NoEnvelope) (f : Slice U8) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.verify e f = ok (.Ok f) :=
  UpCoreTransport.no_envelope_verify_spec e f

theorem wire_encode_framed_spec {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E)
    (codec : C) (envelope : E) (msg : M) (out : Slice U8)
    (htot : WirePairTotal ci ei codec envelope) :
    ∃ r out' head tail,
      ei.header_len envelope = ok head ∧
      ei.trailer_len envelope = ok tail ∧
      wire.encode_framed ci ei codec envelope msg out = ok (r, out') ∧
      out'.val.length = out.val.length ∧
      (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
      if out.val.length < head.val + tail.val then
        r = .Err (codeOf .ResourceExhausted) ∧ out' = out
      else
        ∃ body_room rc body1,
          body_room.val = (out.val.take (out.val.length - tail.val)).drop head.val ∧
          body_room.val.length = out.val.length - head.val - tail.val ∧
          ci.encode codec msg body_room = ok (rc, body1) ∧
          match rc with
          | .Err code =>
            r = .Err (refusalStatus code) ∧ out'.val = List.replicate out.val.length 0#u8
          | .Ok written =>
            if out.val.length - head.val - tail.val < written.val then
              r = .Err (codeOf .Internal) ∧ out'.val = List.replicate out.val.length 0#u8
            else
              ∃ hdr body trl rs hdr1 trl1,
                hdr.val = out.val.take head.val ∧
                hdr.val.length = head.val ∧
                body.val = body1.val.take written.val ∧
                trl.val.length = tail.val ∧
                ei.«seal» envelope hdr body trl = ok (rs, hdr1, trl1) ∧
                match rs with
                | .Err code =>
                  r = .Err (refusalStatus code) ∧ out'.val = List.replicate out.val.length 0#u8
                | .Ok () =>
                  ∃ total, r = .Ok total ∧ total.val = head.val + written.val + tail.val ∧
                    out'.val = hdr1.val ++ body1.val.take written.val ++ trl1.val ++
                      List.replicate (out.val.length - total.val) 0#u8 :=
  UpCoreTransport.encode_framed_spec ci ei codec envelope msg out htot

theorem wire_decode_framed_spec {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E)
    (codec : C) (envelope : E) (f : Slice U8) (out : M)
    (htot : WirePairTotal ci ei codec envelope) :
    ∃ r out' head tail,
      ei.header_len envelope = ok head ∧
      ei.trailer_len envelope = ok tail ∧
      wire.decode_framed ci ei codec envelope f out = ok (r, out') ∧
      (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
      if Usize.max < head.val + tail.val then
        r = .Err (codeOf .OutOfRange) ∧ out' = out
      else if f.val.length < head.val + tail.val then
        r = .Err (codeOf .InvalidArgument) ∧ out' = out
      else
        ∃ rv, ei.verify envelope f = ok rv ∧
          match rv with
          | .Err code => r = .Err (refusalStatus code) ∧ out' = out
          | .Ok payload =>
            ∃ rd, ci.decode_into codec payload out = ok (rd, out') ∧
              match rd with
              | .Ok () => r = .Ok ()
              | .Err code => r = .Err (refusalStatus code) :=
  UpCoreTransport.decode_framed_spec ci ei codec envelope f out htot

theorem wire_encode_decode_framed_roundtrip {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E)
    (codec : C) (envelope : E) (msg init : M) (out : Slice U8)
    (htot : WirePairTotal ci ei codec envelope)
    {total : Usize} {out' : Slice U8}
    (henc : wire.encode_framed ci ei codec envelope msg out = ok (.Ok total, out'))
    (hverify : ∀ (head tail : Usize) (hdr1 body trl1 : Slice U8) (frameSlice : Slice U8),
      ei.header_len envelope = ok head → ei.trailer_len envelope = ok tail →
      hdr1.val.length = head.val → trl1.val.length = tail.val →
      (∃ hdr trl, hdr.val.length = head.val ∧ trl.val.length = tail.val ∧
        ei.«seal» envelope hdr body trl = ok (.Ok (), hdr1, trl1)) →
      frameSlice.val = hdr1.val ++ body.val ++ trl1.val →
      ei.verify envelope frameSlice = ok (.Ok body))
    (hdecode : ∀ (body : Slice U8),
      (∃ body_room body1 written,
        body_room.val.length ≤ out.val.length ∧
        ci.encode codec msg body_room = ok (.Ok written, body1) ∧
        body.val = body1.val.take written.val) →
      ci.decode_into codec body init = ok (.Ok (), msg)) :
    ∃ (frameSlice : Slice U8),
      frameSlice.val = out'.val.take total.val ∧
      wire.decode_framed ci ei codec envelope frameSlice init = ok (.Ok (), msg) :=
  UpCoreTransport.encode_decode_framed_roundtrip ci ei codec envelope msg init out htot henc hverify hdecode

end Wire

section Loopback
open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Transport
open UpCoreStatusHex UpCoreAttributes UpCoreTransport
open loopback.Loopback.Insts

theorem loopback_tx_reserve_refines_grant {S B N M : Usize} {lb : LB S B N M} {p : ZeroCopy.Pool}
    {h : Transport.Handle}
    (hr : PoolRel lb.lanes p) (hb : Bound h p) (hS : S.val ≤ 4294967295) (route : frame.RouteHandle)
    (m : frame.FrameMetaRef) (encoded_meta : Option (Slice U8)) (attrs : Transport.Message)
    (admitted : SendOKRef m) (agrees : MessageAgreesRef m attrs)
    (htok : TokenFits N m.attributes) (htrace : TraceFits M m.attributes)
    (hclosed : openRoute lb route = none ↔ p.port.closed = true)
    (he : ∀ e, openRoute lb route = some e → (directionAllows e.direction).1 = true ∧
      MatchesRef e m ∧ e.max_payload_len.val = h.route.maxBytes ∧ e.max_payload_len.val ≤ B.val ∧
      EncodedMetaOk e encoded_meta) :
    ∃ r lb', Up_coreTransportTx.reserve lb route m encoded_meta = ok (r, lb') ∧
      MessageAgreesRef m attrs ∧
      match r with
      | .Ok res => ∃ p', ZeroCopy.grant h p (m.payload_len.getD 0#u32).val attrs =
          .ok (poolKey h p' res.slot res.generation, p') ∧ PoolRel lb'.lanes p'
      | .Err e => lb' = lb ∧
          ((∃ code, e = codeOf code ∧
              ZeroCopy.grant h p (m.payload_len.getD 0#u32).val attrs = .error (absUCode code)) ∨
           (e = codeOf .OutOfRange ∧ h.route.maxBytes < (m.payload_len.getD 0#u32).val ∧
              ZeroCopy.grant h p (m.payload_len.getD 0#u32).val attrs = .error .invalidArgument)) :=
  UpCoreTransport.tx_reserve_refines_grant hr hb hS route m encoded_meta attrs admitted agrees htok
    htrace hclosed he

theorem loopback_tx_commit_and_submit {S B N M : Usize} {lb : LB S B N M} {p : ZeroCopy.Pool}
    {h : Transport.Handle}
    (res : lease.TxReservation) (len : Option U32) (ev : Signal)
    (c : lease.Cell) (e : loopback.RouteEntry) (m : frame.FrameMeta N M)
    (slot : ZeroCopy.Slot)
    (live : liveTx lb.lanes res = some c)
    (opened : openRoute lb c.route = some e)
    (hrecv : (directionAllows e.direction).2 = true)
    (stored : slotMeta lb res.slot.val = some m)
    (hsend : SendOK m)
    (hmatch : MatchesRef e (frameMetaRefView m))
    (had : Admits e.sizing m.payload_len len)
    (fits : (writtenLen len).val ≤ c.capacity.val)
    (seq : lb.lanes.next_sequence.val ≠ U64.max)
    (noAckLoss : lb.next_commit_ack_loss = 0#i32)
    (bound : Bound h p) (openPort : p.port.closed = false)
    (writer : CheckedWriter h p res slot)
    (agrees : MessageAgrees { m with payload_len := len } (ZeroCopy.materialize slot))
    (size : ZeroCopy.exactSize h.route slot = true)
    (prepared : Prepared e h.route) (wf : EndpointsWf m.attributes.source m.attributes.sink)
    (valid : (ZeroCopy.materialize slot).valid = true)
    (ready : (consume h (ZeroCopy.physical slot) .send).isNone = false)
    (signal : (Transport.publish h.route p.port (poolKey h p res.slot res.generation) ev).code = .ok)
    (exposed : (Transport.publish h.route p.port (poolKey h p res.slot res.generation) ev).exposed.isEmpty = false) :
    let k := poolKey h p res.slot res.generation
    let result := Transport.publish h.route p.port k ev
    let msg := ZeroCopy.materialize slot
    ∃ lb', Up_coreTransportTx.commit lb res len = ok (.Ok (), lb') ∧
      slotMeta lb' res.slot.val = some { m with payload_len := len } ∧
      SendOK { m with payload_len := len } ∧ MessageAgrees { m with payload_len := len } msg ∧
      msg.valid = true ∧
      ZeroCopy.submit h p k k.route ev =
        (.ok, ZeroCopy.reconcile { p with cells := p.cells.set k.index ⟨k.generation, .shared msg⟩ } result.port) :=
  UpCoreTransport.tx_commit_and_submit res len ev c e m slot live opened hrecv stored hsend hmatch
    had fits seq noAckLoss bound openPort writer agrees size prepared wf valid ready signal exposed

theorem loopback_rx_poll_refines_takeNext {S B N M : Usize} {lb : LB S B N M}
    (route : frame.RouteHandle) (mark : frame.DrainMark) (hS : S.val ≤ 4294967295)
    (h : Transport.Handle) (s : Port) (receiver : Nat)
    {e : loopback.RouteEntry} (he : openRoute lb route = some e)
    (hdir : (directionAllows e.direction).2 = true) (hopen : s.closed = false)
    (hrec : h.route.receivers.contains receiver = true)
    (hpull : h.capability.methods.contains .pull = true) (hdel : h.route.delivery = .pull)
    {high : Nat → Nat} (hq : QueueRel h lb.lanes route mark (s.queue receiver) high) :
    ∃ o lb', Up_coreTransportRx.poll lb route mark = ok (.Ok o, lb') ∧
      ∃ k s', takeNext h s receiver false = .ok (k, s') ∧
        o.map (fun l => keyOf h l.slot l.generation (high l.slot.val)) = k.map Ticket.key :=
  UpCoreTransport.rx_poll_refines_takeNext route mark hS h s receiver he hdir hopen hrec hpull hdel hq

theorem loopback_rx_release_refines_reclaim {S B N M : Usize} {lb : LB S B N M}
    {p : ZeroCopy.Pool} (hr : PoolRel lb.lanes p)
    (loan : lease.RxLease) {c : lease.Cell}
    (hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned = some c)
    (port : Port)
    (hnt : port.tickets.any (·.key.index == loan.slot.val) = false) :
    ∃ lb' z, Up_coreTransportRx.release lb loan = ok (.Ok .ExclusiveScrubbed, lb') ∧
      p.cells[loan.slot.val]? = some z ∧
      PoolRel lb'.lanes
        { p with cells := p.cells.set loan.slot.val (ZeroCopy.reclaim port (z, loan.slot.val)) } ∧
      lb'.slots.val = lb.slots.val.set loan.slot.val (zeroSlot B) :=
  UpCoreTransport.rx_release_refines_reclaim hr loan hl port hnt

end Loopback

end UpCoreContract
