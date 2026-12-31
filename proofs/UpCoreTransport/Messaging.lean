-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Combinators
import UpCoreAttributes.ValuePack
import UpCoreUuid.SafetyIssuer

/-!
# Typed headers, `RxHeader`, `RouteSpec`, and `McuEndpoint` messaging surface

Exact behavioral specifications for:
* `attributes::header::{same_uuid_const, UAttributesRef::with_ucode}` and
  `attributes::endpoint::{AuthoritySink, RpcPriority, UAttributesRef::{response_to,
  response_from_header}, PublishHeader, NotificationHeader, RequestHeader, ResponseHeader}`,
  including the same-ID reply refusal guard in `response_from_header`.
* `frame::{RouteSpec, RX_FLAG_*, pack_rx_header, RxHeader}` with exact 6-bit flag round-trip
  isolation and fail-closed `EpochMs` expiry helpers.
* `messaging::{SendOpts, Publisher, Notifier, Subscriber, RpcServer, RpcClient,
  MessagingError, RpcServeError, check_rx_filter, inspect_copy_loan, inspect_wire_loan,
  route_setup_with_direction, McuEndpoint}`, including atomic dual-route rollback on
  `open_rpc_server` and `open_rpc_client`.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreAttributes UpCoreUuid UpCoreUuid.SafetyIssuer UpCoreTime
open UpCoreUri (absUUri)

namespace UpCoreTransport

/-! ## Totality bundle for `UZeroCopyRefSubmit` -/

/-- Every `UZeroCopyRefSubmit` method returns cleanly. -/
structure RefSubmitTotal {P : Type} (rs : transport.UZeroCopyRefSubmit P) : Prop where
  prepare_route : ∀ p m s, ∃ r p', rs.prepare_loan_route_ref p m s = ok (r, p')
  reserve_ref : ∀ p h m, ∃ r p', rs.reserve_loan_ref p h m = ok (r, p')

/-! ## `UStatusCode` constant helpers -/

private theorem status_ok_eq : status.UStatusCode.impl.OK = ok (codeOf .Ok) := by
  unfold status.UStatusCode.impl.OK; exact from_code_eq .Ok

private theorem status_invalid_arg_eq :
    status.UStatusCode.impl.INVALID_ARGUMENT = ok (codeOf .InvalidArgument) := by
  unfold status.UStatusCode.impl.INVALID_ARGUMENT; exact from_code_eq .InvalidArgument

private theorem status_unavailable_eq :
    status.UStatusCode.impl.UNAVAILABLE = ok (codeOf .Unavailable) := by
  unfold status.UStatusCode.impl.UNAVAILABLE; exact from_code_eq .Unavailable

private theorem status_internal_eq :
    status.UStatusCode.impl.INTERNAL = ok (codeOf .Internal) := by
  unfold status.UStatusCode.impl.INTERNAL; exact from_code_eq .Internal

private theorem status_resource_exhausted_eq :
    status.UStatusCode.impl.RESOURCE_EXHAUSTED = ok (codeOf .ResourceExhausted) := by
  unfold status.UStatusCode.impl.RESOURCE_EXHAUSTED; exact from_code_eq .ResourceExhausted

/-! ## `same_uuid_const`, `UAttributesRef::with_ucode`, `AuthoritySink`, and `RpcPriority` -/

theorem same_uuid_const_spec (left right : uuid.UUID) :
    ∃ b, attributes.header.same_uuid_const left right = ok b ∧
      (b = true ↔ absUuid left = absUuid right) ∧ (b = true ↔ left = right) := by
  unfold attributes.header.same_uuid_const
  obtain ⟨m1, hm1, hm1v⟩ := ok_of_spec (UpCoreUuid.msb_spec left)
  obtain ⟨m2, hm2, hm2v⟩ := ok_of_spec (UpCoreUuid.msb_spec right)
  obtain ⟨l1, hl1, hl1v⟩ := ok_of_spec (UpCoreUuid.lsb_spec left)
  obtain ⟨l2, hl2, hl2v⟩ := ok_of_spec (UpCoreUuid.lsb_spec right)
  simp only [hm1, hm2, bind_ok]
  have habs : absUuid left = absUuid right ↔ m1 = m2 ∧ l1 = l2 := by
    constructor
    · intro heq
      have hm : m1.val = m2.val := by rw [hm1v, hm2v, heq]
      have hl : l1.val = l2.val := by rw [hl1v, hl2v, heq]
      exact ⟨UScalar.eq_of_val_eq hm, UScalar.eq_of_val_eq hl⟩
    · rintro ⟨rfl, rfl⟩
      cases hL : absUuid left with
      | mk ml ll =>
        cases hR : absUuid right with
        | mk mr lr =>
          have hm : ml = mr := Fin.ext (by rw [hL] at hm1v; rw [hR] at hm2v; exact hm1v.symm.trans hm2v)
          have hl : ll = lr := Fin.ext (by rw [hL] at hl1v; rw [hR] at hl2v; exact hl1v.symm.trans hl2v)
          subst hm; subst hl; rfl
  by_cases hmeq : m1 = m2
  · simp only [hmeq, ↓reduceIte, hl1, hl2, bind_ok]
    refine ⟨decide (l1 = l2), rfl, ?_, ?_⟩
    · rw [decide_eq_true_iff, habs]; simp [hmeq]
    · rw [decide_eq_true_iff, ← absUuid_inj, habs]; simp [hmeq]
  · refine ⟨false, by simp [hmeq], ?_, ?_⟩
    · rw [habs]; simp [hmeq]
    · rw [← absUuid_inj, habs]; simp [hmeq]

theorem attributes_ref_with_ucode_spec (v : attributes.header.UAttributesRef) (c : status.UCode) :
    attributes.header.UAttributesRef.impl.with_ucode v c =
      ok { v with commstatus := some (codeOf c) } := by
  unfold attributes.header.UAttributesRef.impl.with_ucode
  rw [from_code_eq, bind_ok]

theorem authority_sink_new_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.AuthoritySink.impl.new u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ publishSinkCheck (some u) = .Ok ()) ∧
      (∀ a, r = .Ok a → a.address = u) ∧
      (∀ e, r = .Err e → publishSinkCheck (some u) = .Err e) := by
  unfold attributes.endpoint.AuthoritySink.impl.new
  obtain ⟨rc, hrc, hpeq, -⟩ := check_publish_sink_spec u
  rw [hrc, bind_ok]
  subst hpeq
  cases h : publishSinkCheck (some u) with
  | Ok x =>
    refine ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => rfl, fun _ => rfl⟩, ?_, by simp⟩
    intro a ha; cases ha; rfl
  | Err e =>
    refine ⟨.Err e, rfl, ⟨by simp, by simp⟩, by simp, ?_⟩
    intro e' he; cases he; rfl

theorem authority_sink_uri_spec (a : attributes.endpoint.AuthoritySink) :
    attributes.endpoint.AuthoritySink.impl.uri a = ok a.address := rfl

/-- Pure map from `RpcPriority` to `UPriority`. -/
def rpcToPriority : attributes.endpoint.RpcPriority → attributes.kind.UPriority
  | .CS4 => .CS4
  | .CS5 => .CS5
  | .CS6 => .CS6

theorem rpc_priority_to_priority_spec (p : attributes.endpoint.RpcPriority) :
    attributes.endpoint.RpcPriority.impl.to_priority p = ok (rpcToPriority p) := by
  cases p <;> rfl

theorem rpc_priority_to_i32_spec (p : attributes.endpoint.RpcPriority) :
    ∃ i, attributes.endpoint.RpcPriority.impl.to_i32 p = ok i ∧
      attributes.kind.UPriority.impl.to_i32 (rpcToPriority p) = ok i ∧
      rpcPriority (absI32 i) = true ∧ priorityInDomain (absI32 i) = true := by
  unfold attributes.endpoint.RpcPriority.impl.to_i32
  cases p with
  | CS4 =>
    have h : attributes.kind.UPriority.impl.to_i32 .CS4 = ok 5#i32 := by
      unfold attributes.kind.UPriority.impl.to_i32; rw [rank_eq, bind_ok]; rfl
    exact ⟨5#i32, by simp [attributes.endpoint.RpcPriority.impl.to_priority, h], h,
      by decide, by decide⟩
  | CS5 =>
    have h : attributes.kind.UPriority.impl.to_i32 .CS5 = ok 6#i32 := by
      unfold attributes.kind.UPriority.impl.to_i32; rw [rank_eq, bind_ok]; rfl
    exact ⟨6#i32, by simp [attributes.endpoint.RpcPriority.impl.to_priority, h], h,
      by decide, by decide⟩
  | CS6 =>
    have h : attributes.kind.UPriority.impl.to_i32 .CS6 = ok 7#i32 := by
      unfold attributes.kind.UPriority.impl.to_i32; rw [rank_eq, bind_ok]; rfl
    exact ⟨7#i32, by simp [attributes.endpoint.RpcPriority.impl.to_priority, h], h,
      by decide, by decide⟩

theorem rpc_priority_from_priority_spec (p : attributes.kind.UPriority) :
    attributes.endpoint.RpcPriority.impl.from_priority p =
      ok (match p with
          | .CS4 => some .CS4
          | .CS5 => some .CS5
          | .CS6 => some .CS6
          | _ => none) := by
  cases p <;> rfl

theorem rpc_priority_roundtrip (p : attributes.endpoint.RpcPriority) :
    attributes.endpoint.RpcPriority.impl.from_priority (rpcToPriority p) = ok (some p) := by
  cases p <;> rfl

/-! ## `RouteSpec` and `RxHeader` bitfield packing -/

theorem route_spec_new_spec (src : uri.UUri) (sink : Option uri.UUri) (fmt : frame.WireFormatId) :
    frame.RouteSpec.impl.new src sink fmt = ok { source := src, sink, format := fmt } := rfl

theorem route_spec_as_frame_meta_ref_spec (rs : frame.RouteSpec) :
    frame.RouteSpec.impl.as_frame_meta_ref rs =
      ok { attributes := { emptyRef with source := some rs.source, sink := rs.sink },
           payload_len := none, format := rs.format } := by
  unfold frame.RouteSpec.impl.as_frame_meta_ref
  rw [empty_eq, bind_ok]; rfl

theorem rx_flags_spec :
    frame.RX_FLAG_ID.val = 1 ∧
    frame.RX_FLAG_PERMISSION.val = 2 ∧
    frame.RX_FLAG_REQUEST_ID.val = 4 ∧
    frame.RX_FLAG_COMMSTATUS.val = 8 ∧
    frame.RX_FLAG_ENCODING.val = 16 ∧
    frame.RX_FLAG_PAYLOAD.val = 32 := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · unfold frame.RX_FLAG_ID; rfl
  · unfold frame.RX_FLAG_PERMISSION; rfl
  · unfold frame.RX_FLAG_REQUEST_ID; rfl
  · unfold frame.RX_FLAG_COMMSTATUS; rfl
  · unfold frame.RX_FLAG_ENCODING; rfl
  · unfold frame.RX_FLAG_PAYLOAD; rfl

theorem rx_header_empty_spec :
    ∃ h, frame.RxHeader.impl.EMPTY = ok h ∧
      h.kind = none ∧ h.priority = 0#i32 ∧ h.ttl = 0#u32 ∧ h.flags = 0#u8 ∧
      h.format = 0#u16 ∧ h.commstatus = codeOf .Ok ∧
      absUuid h.id = absWords 0#u64 0#u64 ∧
      absUuid h.request_id = absWords 0#u64 0#u64 := by
  unfold frame.RxHeader.impl.EMPTY
  obtain ⟨u, hu, hub⟩ := ok_of_spec (UpCoreUuid.from_words_spec 0#u64 0#u64)
  simp only [hu, status_ok_eq, bind_ok]
  exact ⟨_, rfl, rfl, rfl, rfl, rfl, rfl, rfl, hub, hub⟩

private def optFlag (b : Bool) (bit : U8) : U8 := if b then bit else 0#u8

private def packFlags (bId bPerm bReq bCs bEnc bLen : Bool) : U8 :=
  ((((optFlag bId frame.RX_FLAG_ID ||| optFlag bPerm frame.RX_FLAG_PERMISSION) |||
    optFlag bReq frame.RX_FLAG_REQUEST_ID) |||
    optFlag bCs frame.RX_FLAG_COMMSTATUS) |||
    optFlag bEnc frame.RX_FLAG_ENCODING) |||
    optFlag bLen frame.RX_FLAG_PAYLOAD

private theorem u8_val_or_and (a b : U8) (m : Nat) :
    (a ||| b).val &&& m = (a.val &&& m) ||| (b.val &&& m) := by
  rw [UScalar.val_or, Nat.and_or_distrib_right]

private theorem optFlag_and_val (b : Bool) (bit : U8) (m : Nat) :
    (optFlag b bit).val &&& m = if b then bit.val &&& m else 0 := by
  cases b <;> simp [optFlag]

private theorem u8_and_nz_iff (x m : U8) :
    ((x &&& m) != 0#u8) = true ↔ (x &&& m).val ≠ 0 := by
  constructor
  · intro h hz
    have h0 : x &&& m = 0#u8 := UScalar.eq_of_val_eq hz
    rw [h0] at h; cases h
  · intro hnz
    by_contra h
    have heq : x &&& m = 0#u8 := by
      by_contra hne; exact h (bne_iff_ne.mpr hne)
    exact hnz (by rw [heq]; rfl)

private theorem packFlags_bit_id (b1 b2 b3 b4 b5 b6 : Bool) :
    ((packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_ID) != 0#u8) = b1 := by
  have ⟨h1, h2, h3, h4, h5, h6⟩ := rx_flags_spec
  have hval : (packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_ID).val = if b1 then 1 else 0 := by
    unfold packFlags; rw [UScalar.val_and]
    simp only [u8_val_or_and, optFlag_and_val, h1, h2, h3, h4, h5, h6]
    simp
  cases b1
  · exact Bool.eq_false_iff.mpr (fun ht => by have := (u8_and_nz_iff _ _).mp ht; rw [hval] at this; exact this rfl)
  · exact (u8_and_nz_iff _ _).mpr (by rw [hval]; decide)

private theorem packFlags_bit_perm (b1 b2 b3 b4 b5 b6 : Bool) :
    ((packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_PERMISSION) != 0#u8) = b2 := by
  have ⟨h1, h2, h3, h4, h5, h6⟩ := rx_flags_spec
  have hval : (packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_PERMISSION).val = if b2 then 2 else 0 := by
    unfold packFlags; rw [UScalar.val_and]
    simp only [u8_val_or_and, optFlag_and_val, h1, h2, h3, h4, h5, h6]
    simp
  cases b2
  · exact Bool.eq_false_iff.mpr (fun ht => by have := (u8_and_nz_iff _ _).mp ht; rw [hval] at this; exact this rfl)
  · exact (u8_and_nz_iff _ _).mpr (by rw [hval]; decide)

private theorem packFlags_bit_req (b1 b2 b3 b4 b5 b6 : Bool) :
    ((packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_REQUEST_ID) != 0#u8) = b3 := by
  have ⟨h1, h2, h3, h4, h5, h6⟩ := rx_flags_spec
  have hval : (packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_REQUEST_ID).val = if b3 then 4 else 0 := by
    unfold packFlags; rw [UScalar.val_and]
    simp only [u8_val_or_and, optFlag_and_val, h1, h2, h3, h4, h5, h6]
    simp
  cases b3
  · exact Bool.eq_false_iff.mpr (fun ht => by have := (u8_and_nz_iff _ _).mp ht; rw [hval] at this; exact this rfl)
  · exact (u8_and_nz_iff _ _).mpr (by rw [hval]; decide)

private theorem packFlags_bit_cs (b1 b2 b3 b4 b5 b6 : Bool) :
    ((packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_COMMSTATUS) != 0#u8) = b4 := by
  have ⟨h1, h2, h3, h4, h5, h6⟩ := rx_flags_spec
  have hval : (packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_COMMSTATUS).val = if b4 then 8 else 0 := by
    unfold packFlags; rw [UScalar.val_and]
    simp only [u8_val_or_and, optFlag_and_val, h1, h2, h3, h4, h5, h6]
    simp
  cases b4
  · exact Bool.eq_false_iff.mpr (fun ht => by have := (u8_and_nz_iff _ _).mp ht; rw [hval] at this; exact this rfl)
  · exact (u8_and_nz_iff _ _).mpr (by rw [hval]; decide)

private theorem packFlags_bit_enc (b1 b2 b3 b4 b5 b6 : Bool) :
    ((packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_ENCODING) != 0#u8) = b5 := by
  have ⟨h1, h2, h3, h4, h5, h6⟩ := rx_flags_spec
  have hval : (packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_ENCODING).val = if b5 then 16 else 0 := by
    unfold packFlags; rw [UScalar.val_and]
    simp only [u8_val_or_and, optFlag_and_val, h1, h2, h3, h4, h5, h6]
    simp
  cases b5
  · exact Bool.eq_false_iff.mpr (fun ht => by have := (u8_and_nz_iff _ _).mp ht; rw [hval] at this; exact this rfl)
  · exact (u8_and_nz_iff _ _).mpr (by rw [hval]; decide)

private theorem packFlags_bit_len (b1 b2 b3 b4 b5 b6 : Bool) :
    ((packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_PAYLOAD) != 0#u8) = b6 := by
  have ⟨h1, h2, h3, h4, h5, h6⟩ := rx_flags_spec
  have hval : (packFlags b1 b2 b3 b4 b5 b6 &&& frame.RX_FLAG_PAYLOAD).val = if b6 then 32 else 0 := by
    unfold packFlags; rw [UScalar.val_and]
    simp only [u8_val_or_and, optFlag_and_val, h1, h2, h3, h4, h5, h6]
    simp
  cases b6
  · exact Bool.eq_false_iff.mpr (fun ht => by have := (u8_and_nz_iff _ _).mp ht; rw [hval] at this; exact this rfl)
  · exact (u8_and_nz_iff _ _).mpr (by rw [hval]; decide)

theorem rx_header_kind_spec (h : frame.RxHeader) : frame.RxHeader.impl.kind h = ok h.kind := rfl
theorem rx_header_priority_spec (h : frame.RxHeader) : frame.RxHeader.impl.priority h = ok h.priority := rfl
theorem rx_header_ttl_spec (h : frame.RxHeader) : frame.RxHeader.impl.ttl h = ok h.ttl := rfl
theorem rx_header_wire_format_spec (h : frame.RxHeader) : frame.RxHeader.impl.wire_format h = ok h.format := rfl

theorem rx_header_ttl_ms_spec (h : frame.RxHeader) :
    ∃ r, frame.RxHeader.impl.ttl_ms h = ok r ∧
      (r = none ↔ h.ttl.val = 0) ∧ (∀ t, r = some t → t = h.ttl ∧ 0 < t.val) :=
  ttl_ms_new_spec h.ttl

theorem rx_header_id_spec (h : frame.RxHeader) :
    frame.RxHeader.impl.id h =
      ok (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none) := by
  unfold frame.RxHeader.impl.id; simp only [lift, bind_ok]; cases ((h.flags &&& frame.RX_FLAG_ID) != 0#u8) <;> rfl

theorem rx_header_permission_level_spec (h : frame.RxHeader) :
    frame.RxHeader.impl.permission_level h =
      ok (if (h.flags &&& frame.RX_FLAG_PERMISSION) != 0#u8 then some h.permission_level else none) := by
  unfold frame.RxHeader.impl.permission_level; simp only [lift, bind_ok]; cases ((h.flags &&& frame.RX_FLAG_PERMISSION) != 0#u8) <;> rfl

theorem rx_header_request_id_spec (h : frame.RxHeader) :
    frame.RxHeader.impl.request_id h =
      ok (if (h.flags &&& frame.RX_FLAG_REQUEST_ID) != 0#u8 then some h.request_id else none) := by
  unfold frame.RxHeader.impl.request_id; simp only [lift, bind_ok]; cases ((h.flags &&& frame.RX_FLAG_REQUEST_ID) != 0#u8) <;> rfl

theorem rx_header_commstatus_spec (h : frame.RxHeader) :
    frame.RxHeader.impl.commstatus h =
      ok (if (h.flags &&& frame.RX_FLAG_COMMSTATUS) != 0#u8 then some h.commstatus else none) := by
  unfold frame.RxHeader.impl.commstatus; simp only [lift, bind_ok]; cases ((h.flags &&& frame.RX_FLAG_COMMSTATUS) != 0#u8) <;> rfl

theorem rx_header_encoding_spec (h : frame.RxHeader) :
    frame.RxHeader.impl.encoding h =
      ok (if (h.flags &&& frame.RX_FLAG_ENCODING) != 0#u8 then some h.encoding else none) := by
  unfold frame.RxHeader.impl.encoding; simp only [lift, bind_ok]; cases ((h.flags &&& frame.RX_FLAG_ENCODING) != 0#u8) <;> rfl

theorem rx_header_payload_len_spec (h : frame.RxHeader) :
    frame.RxHeader.impl.payload_len h =
      ok (if (h.flags &&& frame.RX_FLAG_PAYLOAD) != 0#u8 then some h.payload_len else none) := by
  unfold frame.RxHeader.impl.payload_len; simp only [lift, bind_ok]; cases ((h.flags &&& frame.RX_FLAG_PAYLOAD) != 0#u8) <;> rfl

theorem pack_rx_header_spec
    (kind : Option attributes.kind.UMessageType) (id : Option uuid.UUID) (prio : I32) (ttl : U32)
    (perm : Option U32) (reqId : Option uuid.UUID) (cs : Option status.UStatusCode)
    (enc : Option attributes.encoding.EncodingId) (plen : Option U32) (fmt : frame.WireFormatId) :
    ∃ h, frame.pack_rx_header (kind, id, prio, ttl, perm) (reqId, cs, enc, plen, fmt) = ok h ∧
      h.kind = kind ∧ h.priority = prio ∧ h.ttl = ttl ∧ h.format = fmt ∧
      h.flags = packFlags id.isSome perm.isSome reqId.isSome cs.isSome enc.isSome plen.isSome ∧
      frame.RxHeader.impl.id h = ok id ∧
      frame.RxHeader.impl.permission_level h = ok perm ∧
      frame.RxHeader.impl.request_id h = ok reqId ∧
      frame.RxHeader.impl.commstatus h = ok cs ∧
      frame.RxHeader.impl.encoding h = ok enc ∧
      frame.RxHeader.impl.payload_len h = ok plen := by
  unfold frame.pack_rx_header
  obtain ⟨u0, hu0, -⟩ := ok_of_spec (UpCoreUuid.from_words_spec 0#u64 0#u64)
  have hid : (match id with
      | none => Std.bind (uuid.UUID.impl.from_words 0#u64 0#u64) fun u => ok (u, 0#u8)
      | some v => ok (v, frame.RX_FLAG_ID)) =
      ok (id.getD u0, optFlag id.isSome frame.RX_FLAG_ID) := by
    cases id <;> simp [hu0, optFlag]
  have hperm : (match perm with
      | none => ok (0#u32, 0#u8)
      | some v => ok (v, frame.RX_FLAG_PERMISSION)) =
      ok (perm.getD 0#u32, optFlag perm.isSome frame.RX_FLAG_PERMISSION) := by
    cases perm <;> simp [optFlag]
  have hreq : (match reqId with
      | none => Std.bind (uuid.UUID.impl.from_words 0#u64 0#u64) fun u => ok (u, 0#u8)
      | some v => ok (v, frame.RX_FLAG_REQUEST_ID)) =
      ok (reqId.getD u0, optFlag reqId.isSome frame.RX_FLAG_REQUEST_ID) := by
    cases reqId <;> simp [hu0, optFlag]
  have hcs : (match cs with
      | none => Std.bind status.UStatusCode.impl.OK fun uc => ok (uc, 0#u8)
      | some v => ok (v, frame.RX_FLAG_COMMSTATUS)) =
      ok (cs.getD (codeOf .Ok), optFlag cs.isSome frame.RX_FLAG_COMMSTATUS) := by
    cases cs <;> simp [status_ok_eq, optFlag]
  have henc : (match enc with
      | none => ok (0#u16, 0#u8)
      | some v => ok (v, frame.RX_FLAG_ENCODING)) =
      ok (enc.getD 0#u16, optFlag enc.isSome frame.RX_FLAG_ENCODING) := by
    cases enc <;> simp [optFlag]
  have hplen : (match plen with
      | none => ok (0#u32, 0#u8)
      | some v => ok (v, frame.RX_FLAG_PAYLOAD)) =
      ok (plen.getD 0#u32, optFlag plen.isSome frame.RX_FLAG_PAYLOAD) := by
    cases plen <;> simp [optFlag]
  have hpack : frame.pack_rx_header (kind, id, prio, ttl, perm) (reqId, cs, enc, plen, fmt) =
      ok { id := id.getD u0, request_id := reqId.getD u0, priority := prio, ttl := ttl,
           permission_level := perm.getD 0#u32, commstatus := cs.getD (codeOf .Ok),
           payload_len := plen.getD 0#u32, encoding := enc.getD 0#u16, format := fmt,
           kind := kind, flags := packFlags id.isSome perm.isSome reqId.isSome cs.isSome enc.isSome plen.isSome } := by
    unfold frame.pack_rx_header
    change (Std.bind (match id with
        | none => Std.bind (uuid.UUID.impl.from_words 0#u64 0#u64) fun u => ok (u, 0#u8)
        | some v => ok (v, frame.RX_FLAG_ID)) fun p1 =>
      Std.bind (match perm with
        | none => ok (0#u32, 0#u8)
        | some v => ok (v, frame.RX_FLAG_PERMISSION)) fun p2 =>
      Std.bind (match reqId with
        | none => Std.bind (uuid.UUID.impl.from_words 0#u64 0#u64) fun u => ok (u, 0#u8)
        | some v => ok (v, frame.RX_FLAG_REQUEST_ID)) fun p3 =>
      Std.bind (match cs with
        | none => Std.bind status.UStatusCode.impl.OK fun uc => ok (uc, 0#u8)
        | some v => ok (v, frame.RX_FLAG_COMMSTATUS)) fun p4 =>
      Std.bind (match enc with
        | none => ok (0#u16, 0#u8)
        | some v => ok (v, frame.RX_FLAG_ENCODING)) fun p5 =>
      Std.bind (match plen with
        | none => ok (0#u32, 0#u8)
        | some v => ok (v, frame.RX_FLAG_PAYLOAD)) fun p6 =>
      Std.bind (lift (p1.2 ||| p2.2)) fun i2 =>
      Std.bind (lift (i2 ||| p3.2)) fun i3 =>
      Std.bind (lift (i3 ||| p4.2)) fun i4 =>
      Std.bind (lift (i4 ||| p5.2)) fun i5 =>
      Std.bind (lift (i5 ||| p6.2)) fun i6 =>
      ok ({ id := p1.1, request_id := p3.1, priority := prio, ttl := ttl,
            permission_level := p2.1, commstatus := p4.1, payload_len := p6.1,
            encoding := p5.1, format := fmt, kind := kind, flags := i6 } : frame.RxHeader)) = _
    rw [hid, bind_ok, hperm, bind_ok, hreq, bind_ok, hcs, bind_ok, henc, bind_ok, hplen, bind_ok,
      lift, bind_ok, lift, bind_ok, lift, bind_ok, lift, bind_ok, lift, bind_ok]
    rfl
  refine ⟨_, hpack, rfl, rfl, rfl, rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · rw [rx_header_id_spec, packFlags_bit_id]; cases id <;> rfl
  · rw [rx_header_permission_level_spec, packFlags_bit_perm]; cases perm <;> rfl
  · rw [rx_header_request_id_spec, packFlags_bit_req]; cases reqId <;> rfl
  · rw [rx_header_commstatus_spec, packFlags_bit_cs]; cases cs <;> rfl
  · rw [rx_header_encoding_spec, packFlags_bit_enc]; cases enc <;> rfl
  · rw [rx_header_payload_len_spec, packFlags_bit_len]; cases plen <;> rfl

theorem rx_header_from_meta_ref_spec (m : frame.FrameMetaRef) :
    ∃ h, frame.RxHeader.impl.from_meta_ref m = ok h ∧
      h.kind = m.attributes.kind ∧ h.priority = m.attributes.priority ∧
      h.ttl = m.attributes.ttl ∧ h.format = m.format ∧
      frame.RxHeader.impl.id h = ok m.attributes.id ∧
      frame.RxHeader.impl.permission_level h = ok m.attributes.permission_level ∧
      frame.RxHeader.impl.request_id h = ok m.attributes.request_id ∧
      frame.RxHeader.impl.commstatus h = ok m.attributes.commstatus ∧
      frame.RxHeader.impl.encoding h = ok m.attributes.encoding ∧
      frame.RxHeader.impl.payload_len h = ok m.payload_len := by
  unfold frame.RxHeader.impl.from_meta_ref
  obtain ⟨h, hp, hk, hpr, ht, hf, _, hi, hpe, hrq, hcs, he, hpl⟩ :=
    pack_rx_header_spec m.attributes.kind m.attributes.id m.attributes.priority m.attributes.ttl
      m.attributes.permission_level m.attributes.request_id m.attributes.commstatus
      m.attributes.encoding m.payload_len m.format
  exact ⟨h, by simp [frame_ref_attributes_spec, frame_ref_payload_len_spec, frame_ref_wire_format_spec, hp],
    hk, hpr, ht, hf, hi, hpe, hrq, hcs, he, hpl⟩

theorem rx_header_from_meta_spec {N M : Usize} (m : frame.FrameMeta N M) :
    ∃ h, frame.RxHeader.impl.from_meta m = ok h ∧
      h.kind = m.attributes.kind ∧ h.priority = m.attributes.priority ∧
      h.ttl = m.attributes.ttl ∧ h.format = m.format ∧
      frame.RxHeader.impl.id h = ok m.attributes.id ∧
      frame.RxHeader.impl.permission_level h = ok m.attributes.permission_level ∧
      frame.RxHeader.impl.request_id h = ok m.attributes.request_id ∧
      frame.RxHeader.impl.commstatus h = ok m.attributes.commstatus ∧
      frame.RxHeader.impl.encoding h = ok m.attributes.encoding ∧
      frame.RxHeader.impl.payload_len h = ok m.payload_len := by
  unfold frame.RxHeader.impl.from_meta
  obtain ⟨h, hp, hk, hpr, ht, hf, _, hi, hpe, hrq, hcs, he, hpl⟩ :=
    pack_rx_header_spec m.attributes.kind m.attributes.id m.attributes.priority m.attributes.ttl
      m.attributes.permission_level m.attributes.request_id m.attributes.commstatus
      m.attributes.encoding m.payload_len m.format
  have ha : frame.FrameMeta.impl.attributes m = ok m.attributes := rfl
  have hk0 : attributes.owned.UAttributes.impl.kind m.attributes = ok m.attributes.kind := rfl
  have hi0 : attributes.owned.UAttributes.impl.id m.attributes = ok m.attributes.id := rfl
  have hpr0 : attributes.owned.UAttributes.impl.priority m.attributes = ok m.attributes.priority := rfl
  have ht0 : attributes.owned.UAttributes.impl.ttl m.attributes = ok m.attributes.ttl := rfl
  have hpe0 : attributes.owned.UAttributes.impl.permission_level m.attributes = ok m.attributes.permission_level := rfl
  have hrq0 : attributes.owned.UAttributes.impl.request_id m.attributes = ok m.attributes.request_id := rfl
  have hcs0 : attributes.owned.UAttributes.impl.commstatus m.attributes = ok m.attributes.commstatus := rfl
  have he0 : attributes.owned.UAttributes.impl.encoding m.attributes = ok m.attributes.encoding := rfl
  have hwf0 : frame.FrameMeta.impl.wire_format m = ok m.format := rfl
  exact ⟨h, by simp [ha, hk0, hi0, hpr0, ht0, hpe0, hrq0, hcs0, he0, frame_payload_len_spec, hwf0, hp],
    hk, hpr, ht, hf, hi, hpe, hrq, hcs, he, hpl⟩

theorem rx_header_expiry_status_at_spec (h : frame.RxHeader) (now : time.EpochMs) :
    ∃ s, frame.RxHeader.impl.expiry_status_at h now = ok s ∧
      time.evaluate_expiry (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none)
        h.ttl now = ok s ∧
      (h.ttl.val = 0 → s = .Unbounded) ∧
      (0 < h.ttl.val → ((h.flags &&& frame.RX_FLAG_ID) != 0#u8) = false → s = .Expired) := by
  unfold frame.RxHeader.impl.expiry_status_at
  rw [rx_header_id_spec, bind_ok]
  obtain ⟨s, hs, hz, hnone, -⟩ :=
    evaluate_expiry_spec (if (h.flags &&& frame.RX_FLAG_ID) != 0#u8 then some h.id else none) h.ttl now
  refine ⟨s, hs, hs, hz, fun hpos hf => hnone hpos (by simp [hf])⟩

theorem rx_header_is_expired_at_spec (h : frame.RxHeader) (now : time.EpochMs) :
    ∃ b s, frame.RxHeader.impl.expiry_status_at h now = ok s ∧
      frame.RxHeader.impl.is_expired_at h now = ok b ∧
      time.ExpiryStatus.impl.is_expired s = ok b ∧
      (b = true ↔ s = .Expired) := by
  unfold frame.RxHeader.impl.is_expired_at
  obtain ⟨s, hs, -⟩ := rx_header_expiry_status_at_spec h now
  cases s with
  | Unbounded => exact ⟨false, .Unbounded, hs, by simp [hs, time.ExpiryStatus.impl.is_expired], rfl, by simp⟩
  | Live d r => exact ⟨false, .Live d r, hs, by simp [hs, time.ExpiryStatus.impl.is_expired], rfl, by simp⟩
  | Expired => exact ⟨true, .Expired, hs, by simp [hs, time.ExpiryStatus.impl.is_expired], rfl, by simp⟩

theorem rx_header_remaining_ttl_at_spec (h : frame.RxHeader) (now : time.EpochMs) :
    ∃ rem s, frame.RxHeader.impl.expiry_status_at h now = ok s ∧
      frame.RxHeader.impl.remaining_ttl_at h now = ok rem ∧
      rem = match s with | .Live _ d => some d | _ => none := by
  unfold frame.RxHeader.impl.remaining_ttl_at
  obtain ⟨s, hs, -⟩ := rx_header_expiry_status_at_spec h now
  cases s with
  | Unbounded => exact ⟨none, .Unbounded, hs, by simp [hs, time.ExpiryStatus.impl.remaining], rfl⟩
  | Live d r => exact ⟨some r, .Live d r, hs, by simp [hs, time.ExpiryStatus.impl.remaining], rfl⟩
  | Expired => exact ⟨none, .Expired, hs, by simp [hs, time.ExpiryStatus.impl.remaining], rfl⟩

/-! ## `response_to`, `response_from_header` (same-ID reply guard), and typed headers -/

theorem response_to_spec (req : attributes.header.UAttributesRef) (id : uuid.UUID) :
    attributes.endpoint.UAttributesRef.impl.response_to req id =
      attributes.endpoint.UAttributesRef.impl.response id req := rfl

/-- Pure response header constructed from an `RxHeader` request summary and typed addresses. -/
def responseFromHeaderRef (id : uuid.UUID) (req : frame.RxHeader)
    (method : attributes.endpoint.MethodAddress) (caller : attributes.endpoint.ReplyAddress) :
    attributes.header.UAttributesRef :=
  { emptyRef with
    kind := some .Response,
    id := some id,
    source := some method.address,
    sink := some caller.address,
    priority := req.priority,
    ttl := req.ttl,
    request_id := some req.id }

/-- `UAttributesRef::response_from_header` enforces every uProtocol reply invariant from a
compact `RxHeader`, including the same-ID reply guard (`id = req_id → Err InvalidId`). -/
theorem response_from_header_spec (id : uuid.UUID) (req : frame.RxHeader)
    (method : attributes.endpoint.MethodAddress) (caller : attributes.endpoint.ReplyAddress) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.response_from_header id req method caller = ok r ∧
      r = (match req.kind with
           | some .Request =>
             if ¬ rpcPriority (absI32 req.priority) then .Err .PriorityBelowRpc
             else if req.ttl.val = 0 then .Err .MissingTtl
             else if ((req.flags &&& frame.RX_FLAG_ID) != 0#u8) = false then .Err .MissingRequestId
             else if (absUuid req.id).isV7 = false then .Err .InvalidRequestId
             else if (absUuid id).isV7 = false then .Err .InvalidId
             else if absUuid id = absUuid req.id then .Err .InvalidId
             else .Ok (responseFromHeaderRef id req method caller)
           | _ => .Err .NotRequest) ∧
      ∀ v, r = .Ok v →
        (absView v).kind = .response ∧
        (absView v).id = some (absUuid id) ∧
        (absView v).requestId = some (absUuid req.id) ∧
        (absView v).id ≠ (absView v).requestId ∧
        (absView v).source = some (absUUri method.address) ∧
        (absView v).sink = some (absUUri caller.address) ∧
        (absView v).priority = absI32 req.priority ∧
        (absView v).ttl = absU32 req.ttl ∧
        (HoldsRole .Method method.address → HoldsRole .Reply caller.address →
          priorityInDomain (absI32 req.priority) = true →
          valid (absView v) false = true) := by
  have heq : attributes.endpoint.UAttributesRef.impl.response_from_header id req method caller =
      ok (match req.kind with
          | some .Request =>
            if ¬ rpcPriority (absI32 req.priority) then .Err .PriorityBelowRpc
            else if req.ttl.val = 0 then .Err .MissingTtl
            else if ((req.flags &&& frame.RX_FLAG_ID) != 0#u8) = false then .Err .MissingRequestId
            else if (absUuid req.id).isV7 = false then .Err .InvalidRequestId
            else if (absUuid id).isV7 = false then .Err .InvalidId
            else if absUuid id = absUuid req.id then .Err .InvalidId
            else .Ok (responseFromHeaderRef id req method caller)
          | _ => .Err .NotRequest) := by
    unfold attributes.endpoint.UAttributesRef.impl.response_from_header
    rw [rx_header_kind_spec, bind_ok]
    rcases hk : req.kind with _ | k
    · rfl
    · cases k <;> try rfl
      rw [rx_header_priority_spec, bind_ok, is_rpc_priority_eq, bind_ok]
      cases hrpc : rpcPriority (absI32 req.priority) with
      | false => simp
      | true =>
        simp only [↓reduceIte, not_true_eq_false]
        rw [rx_header_ttl_spec, bind_ok]
        simp only [UScalar.eq_equiv, show (0#u32).val = 0 from rfl]
        by_cases httl : req.ttl.val = 0
        · simp [httl]
        · simp only [httl, ↓reduceIte, rx_header_id_spec, bind_ok]
          cases hfid : ((req.flags &&& frame.RX_FLAG_ID) != 0#u8) with
          | false => simp
          | true =>
            simp only [↓reduceIte, Bool.true_eq_false, uuid_is_uprotocol_eq, bind_ok]
            cases hrv7 : (absUuid req.id).isV7 with
            | false => simp
            | true =>
              simp only [↓reduceIte, Bool.true_eq_false]
              cases hiv7 : (absUuid id).isV7 with
              | false => simp
              | true =>
                simp only [↓reduceIte, Bool.true_eq_false]
                obtain ⟨bs, hbs, habs_iff, -⟩ := same_uuid_const_spec id req.id
                rw [hbs, bind_ok]
                cases bs with
                | true =>
                  have hsame : absUuid id = absUuid req.id := habs_iff.mp rfl
                  simp [hsame]
                | false =>
                  have hne : absUuid id ≠ absUuid req.id := fun h => by
                    have := habs_iff.mpr h; cases this
                  simp only [hne, ↓reduceIte, empty_eq, bind_ok]
                  rfl
  refine ⟨_, heq, rfl, ?_⟩
  intro v hv
  cases hk : req.kind with
  | none => simp [hk] at hv
  | some k =>
    cases k with
    | Publish | Notification | Response => simp [hk] at hv
    | Request =>
      simp only [hk] at hv
      split_ifs at hv with h1 h2 h3 h4 h5 h6
      cases hv
      refine ⟨rfl, rfl, rfl, fun heq => h6 (Option.some.inj heq), rfl, rfl, rfl, rfl, ?_⟩
      intro hm hc hpdom
      have hv7i : (absUuid id).isV7 = true := by cases h : (absUuid id).isV7 <;> simp_all
      have hv7r : (absUuid req.id).isV7 = true := by cases h : (absUuid req.id).isV7 <;> simp_all
      have hverd : verdict .KnownPrefix (responseFromHeaderRef id req method caller) false = .Ok () := by
        have hs' : addressCheck .MissingSource .InvalidSource .Method (some method.address) = .Ok () :=
          addressCheck_holds hm _ _
        have ht' : addressCheck .MissingSink .InvalidSink .Reply (some caller.address) = .Ok () :=
          addressCheck_holds hc _ _
        simp only [verdict, shapeCheck, responseFromHeaderRef, emptyRef, absView, sourceRole,
          sinkCheck, hs', ht', fieldsCheck, noAuthCheck, hpdom, require, next, idCheck, encodingCheck,
          hv7i, hv7r, Option.map_none, Option.map_some, Option.isNone_none, ↓reduceIte]
        rfl
      exact (verdict_ok_iff .KnownPrefix _ false).mp hverd

theorem publish_header_new_spec (id : uuid.UUID) (src : attributes.endpoint.TopicAddress) :
    ∃ r, attributes.endpoint.PublishHeader.impl.new id src = ok r ∧
      ∃ rp, attributes.endpoint.UAttributesRef.impl.publish id src = ok rp ∧
        r = match rp with | .Ok ur => .Ok ⟨ur⟩ | .Err e => .Err e := by
  unfold attributes.endpoint.PublishHeader.impl.new
  have hdef : ∃ rp, attributes.endpoint.UAttributesRef.impl.publish id src = ok rp := by
    unfold attributes.endpoint.UAttributesRef.impl.publish
    rw [uuid_is_uprotocol_eq, bind_ok]
    cases (absUuid id).isV7
    · exact ⟨.Err .InvalidId, rfl⟩
    · simp only [↓reduceIte, empty_eq, bind_ok]; exact ⟨_, rfl⟩
  obtain ⟨rp, hrp⟩ := hdef
  cases rp <;> exact ⟨_, by simp [hrp], _, hrp, rfl⟩

theorem publish_header_builders_spec (h : attributes.endpoint.PublishHeader)
    (sink : attributes.endpoint.AuthoritySink) (prio : attributes.kind.UPriority)
    (ttl : time.TtlMs) (tp : Slice U8) (enc : attributes.encoding.EncodingId) :
    attributes.endpoint.PublishHeader.impl.with_authority_sink h sink =
      ok ⟨{ h.header with sink := some sink.address }⟩ ∧
    (∃ i r, attributes.kind.UPriority.impl.to_i32 prio = ok i ∧
      attributes.endpoint.PublishHeader.impl.with_priority h prio = ok r ∧
      r = ⟨{ h.header with priority := i }⟩) ∧
    attributes.endpoint.PublishHeader.impl.with_ttl h ttl = ok ⟨{ h.header with ttl := ttl }⟩ ∧
    attributes.endpoint.PublishHeader.impl.with_traceparent h tp =
      ok ⟨{ h.header with traceparent := some tp }⟩ ∧
    attributes.endpoint.PublishHeader.impl.with_encoding h enc =
      ok ⟨{ h.header with encoding := some enc }⟩ ∧
    attributes.endpoint.PublishHeader.impl.as_attributes_ref h = ok h.header ∧
    attributes.endpoint.PublishHeader.impl.into_attributes_ref h = ok h.header := by
  refine ⟨?_, ?_, ?_, ?_, ?_, rfl, rfl⟩
  · simp [attributes.endpoint.PublishHeader.impl.with_authority_sink,
      authority_sink_uri_spec, attributes.header.UAttributesRef.impl.with_sink]
  · obtain ⟨i, _, hi, hw, hweq, -⟩ := with_priority_spec h.header prio
    exact ⟨i, ⟨{ h.header with priority := i }⟩, hi,
      by simp [attributes.endpoint.PublishHeader.impl.with_priority, hw, hweq], rfl⟩
  · simp [attributes.endpoint.PublishHeader.impl.with_ttl,
      attributes.header.UAttributesRef.impl.with_ttl_ms, time.TtlMs.impl.as_millis]
  · simp [attributes.endpoint.PublishHeader.impl.with_traceparent,
      attributes.header.UAttributesRef.impl.with_traceparent]
  · simp [attributes.endpoint.PublishHeader.impl.with_encoding,
      attributes.header.UAttributesRef.impl.with_encoding]

theorem notification_header_new_spec (id : uuid.UUID) (src : attributes.endpoint.TopicAddress)
    (sink : attributes.endpoint.ReplyAddress) :
    ∃ r, attributes.endpoint.NotificationHeader.impl.new id src sink = ok r ∧
      ∃ rp, attributes.endpoint.UAttributesRef.impl.notification id src sink = ok rp ∧
        r = match rp with | .Ok ur => .Ok ⟨ur⟩ | .Err e => .Err e := by
  unfold attributes.endpoint.NotificationHeader.impl.new
  have hdef : ∃ rp, attributes.endpoint.UAttributesRef.impl.notification id src sink = ok rp := by
    unfold attributes.endpoint.UAttributesRef.impl.notification
    rw [uuid_is_uprotocol_eq, bind_ok]
    cases (absUuid id).isV7
    · exact ⟨.Err .InvalidId, rfl⟩
    · simp only [↓reduceIte, empty_eq, bind_ok]; exact ⟨_, rfl⟩
  obtain ⟨rp, hrp⟩ := hdef
  cases rp <;> exact ⟨_, by simp [hrp], _, hrp, rfl⟩

theorem notification_header_builders_spec (h : attributes.endpoint.NotificationHeader)
    (prio : attributes.kind.UPriority) (ttl : time.TtlMs) (tp : Slice U8)
    (enc : attributes.encoding.EncodingId) :
    (∃ i r, attributes.kind.UPriority.impl.to_i32 prio = ok i ∧
      attributes.endpoint.NotificationHeader.impl.with_priority h prio = ok r ∧
      r = ⟨{ h.header with priority := i }⟩) ∧
    attributes.endpoint.NotificationHeader.impl.with_ttl h ttl = ok ⟨{ h.header with ttl := ttl }⟩ ∧
    attributes.endpoint.NotificationHeader.impl.with_traceparent h tp =
      ok ⟨{ h.header with traceparent := some tp }⟩ ∧
    attributes.endpoint.NotificationHeader.impl.with_encoding h enc =
      ok ⟨{ h.header with encoding := some enc }⟩ ∧
    attributes.endpoint.NotificationHeader.impl.as_attributes_ref h = ok h.header ∧
    attributes.endpoint.NotificationHeader.impl.into_attributes_ref h = ok h.header := by
  refine ⟨?_, ?_, ?_, ?_, rfl, rfl⟩
  · obtain ⟨i, _, hi, hw, hweq, -⟩ := with_priority_spec h.header prio
    exact ⟨i, ⟨{ h.header with priority := i }⟩, hi,
      by simp [attributes.endpoint.NotificationHeader.impl.with_priority, hw, hweq], rfl⟩
  · simp [attributes.endpoint.NotificationHeader.impl.with_ttl,
      attributes.header.UAttributesRef.impl.with_ttl_ms, time.TtlMs.impl.as_millis]
  · simp [attributes.endpoint.NotificationHeader.impl.with_traceparent,
      attributes.header.UAttributesRef.impl.with_traceparent]
  · simp [attributes.endpoint.NotificationHeader.impl.with_encoding,
      attributes.header.UAttributesRef.impl.with_encoding]

theorem request_header_new_spec (id : uuid.UUID) (src : attributes.endpoint.ReplyAddress)
    (sink : attributes.endpoint.MethodAddress) (ttl : time.TtlMs) :
    ∃ r, attributes.endpoint.RequestHeader.impl.new id src sink ttl = ok r ∧
      ∃ rp, attributes.endpoint.UAttributesRef.impl.request_typed id src sink ttl = ok rp ∧
        r = match rp with | .Ok ur => .Ok ⟨ur⟩ | .Err e => .Err e := by
  unfold attributes.endpoint.RequestHeader.impl.new
  have hdef : ∃ rp, attributes.endpoint.UAttributesRef.impl.request_typed id src sink ttl = ok rp := by
    unfold attributes.endpoint.UAttributesRef.impl.request_typed time.TtlMs.impl.as_millis
    simp only [bind_ok]
    unfold attributes.endpoint.UAttributesRef.impl.request
    by_cases hz : ttl = 0#u32
    · exact ⟨.Err .MissingTtl, by simp [hz]⟩
    · rw [ite_eq_right hz, uuid_is_uprotocol_eq, bind_ok]
      cases (absUuid id).isV7
      · exact ⟨.Err .InvalidId, rfl⟩
      · have h1 : attributes.kind.UPriority.impl.originate none = ok .CS4 := rfl
        have h2 : attributes.kind.UPriority.impl.to_i32 .CS4 = ok 5#i32 := by
          unfold attributes.kind.UPriority.impl.to_i32; rw [rank_eq, bind_ok]; rfl
        simp only [↓reduceIte, h1, h2, empty_eq, bind_ok]; exact ⟨_, rfl⟩
  obtain ⟨rp, hrp⟩ := hdef
  cases rp <;> exact ⟨_, by simp [hrp], _, hrp, rfl⟩

theorem request_header_builders_spec (h : attributes.endpoint.RequestHeader)
    (prio : attributes.endpoint.RpcPriority) (lvl : U32) (tok tp : Slice U8)
    (enc : attributes.encoding.EncodingId) :
    (∃ i r, attributes.kind.UPriority.impl.to_i32 (rpcToPriority prio) = ok i ∧
      attributes.endpoint.RequestHeader.impl.with_priority h prio = ok r ∧
      r = ⟨{ h.header with priority := i }⟩) ∧
    attributes.endpoint.RequestHeader.impl.with_permission_level h lvl =
      ok ⟨{ h.header with permission_level := some lvl }⟩ ∧
    attributes.endpoint.RequestHeader.impl.with_token h tok =
      ok ⟨{ h.header with token := some tok }⟩ ∧
    attributes.endpoint.RequestHeader.impl.with_traceparent h tp =
      ok ⟨{ h.header with traceparent := some tp }⟩ ∧
    attributes.endpoint.RequestHeader.impl.with_encoding h enc =
      ok ⟨{ h.header with encoding := some enc }⟩ ∧
    attributes.endpoint.RequestHeader.impl.as_attributes_ref h = ok h.header ∧
    attributes.endpoint.RequestHeader.impl.into_attributes_ref h = ok h.header := by
  refine ⟨?_, ?_, ?_, ?_, ?_, rfl, rfl⟩
  · obtain ⟨i, _, hi, hw, hweq, -⟩ := with_priority_spec h.header (rpcToPriority prio)
    exact ⟨i, ⟨{ h.header with priority := i }⟩, hi,
      by simp [attributes.endpoint.RequestHeader.impl.with_priority, rpc_priority_to_priority_spec,
        hw, hweq], rfl⟩
  · simp [attributes.endpoint.RequestHeader.impl.with_permission_level,
      attributes.header.UAttributesRef.impl.with_permission_level]
  · simp [attributes.endpoint.RequestHeader.impl.with_token,
      attributes.header.UAttributesRef.impl.with_token]
  · simp [attributes.endpoint.RequestHeader.impl.with_traceparent,
      attributes.header.UAttributesRef.impl.with_traceparent]
  · simp [attributes.endpoint.RequestHeader.impl.with_encoding,
      attributes.header.UAttributesRef.impl.with_encoding]

theorem response_header_to_request_spec (req : attributes.header.UAttributesRef) (id : uuid.UUID) :
    ∃ r, attributes.endpoint.ResponseHeader.impl.to_request req id = ok r ∧
      ∃ rp, attributes.endpoint.UAttributesRef.impl.response id req = ok rp ∧
        r = match rp with | .Ok ur => .Ok ⟨ur⟩ | .Err e => .Err e := by
  unfold attributes.endpoint.ResponseHeader.impl.to_request
  rw [response_to_spec]
  obtain ⟨rp, hrp, -⟩ := response_spec id req
  cases rp <;> exact ⟨_, by simp [hrp], _, hrp, rfl⟩

theorem response_header_from_header_spec (id : uuid.UUID) (req : frame.RxHeader)
    (method : attributes.endpoint.MethodAddress) (caller : attributes.endpoint.ReplyAddress) :
    ∃ r, attributes.endpoint.ResponseHeader.impl.from_header id req method caller = ok r ∧
      ∃ rp, attributes.endpoint.UAttributesRef.impl.response_from_header id req method caller = ok rp ∧
        r = match rp with | .Ok ur => .Ok ⟨ur⟩ | .Err e => .Err e := by
  unfold attributes.endpoint.ResponseHeader.impl.from_header
  obtain ⟨rp, hrp, -⟩ := response_from_header_spec id req method caller
  cases rp <;> exact ⟨_, by simp [hrp], _, hrp, rfl⟩

theorem response_header_builders_spec (h : attributes.endpoint.ResponseHeader)
    (cs : status.UStatusCode) (code : status.UCode) (tp : Slice U8)
    (enc : attributes.encoding.EncodingId) :
    attributes.endpoint.ResponseHeader.impl.with_commstatus h cs =
      ok ⟨{ h.header with commstatus := some cs }⟩ ∧
    attributes.endpoint.ResponseHeader.impl.with_ucode h code =
      ok ⟨{ h.header with commstatus := some (codeOf code) }⟩ ∧
    attributes.endpoint.ResponseHeader.impl.with_traceparent h tp =
      ok ⟨{ h.header with traceparent := some tp }⟩ ∧
    attributes.endpoint.ResponseHeader.impl.with_encoding h enc =
      ok ⟨{ h.header with encoding := some enc }⟩ ∧
    attributes.endpoint.ResponseHeader.impl.as_attributes_ref h = ok h.header ∧
    attributes.endpoint.ResponseHeader.impl.into_attributes_ref h = ok h.header := by
  refine ⟨?_, ?_, ?_, ?_, rfl, rfl⟩
  · simp [attributes.endpoint.ResponseHeader.impl.with_commstatus,
      attributes.header.UAttributesRef.impl.with_commstatus]
  · simp [attributes.endpoint.ResponseHeader.impl.with_ucode, attributes_ref_with_ucode_spec]
  · simp [attributes.endpoint.ResponseHeader.impl.with_traceparent,
      attributes.header.UAttributesRef.impl.with_traceparent]
  · simp [attributes.endpoint.ResponseHeader.impl.with_encoding,
      attributes.header.UAttributesRef.impl.with_encoding]

/-! ## `SendOpts`, messaging handles, `MessagingError`, and `RpcServeError` -/

theorem send_opts_spec (s : messaging.SendOpts) (ttl : time.TtlMs)
    (prio : attributes.kind.UPriority) (tp : Slice U8) :
    messaging.SendOpts.impl.new = ok ⟨none, none, none⟩ ∧
    messaging.SendOpts.impl.with_ttl s ttl = ok { s with ttl := some ttl } ∧
    messaging.SendOpts.impl.with_priority s prio = ok { s with priority := some prio } ∧
    messaging.SendOpts.impl.with_traceparent s tp = ok { s with traceparent := some tp } :=
  ⟨rfl, rfl, rfl, rfl⟩

theorem publisher_handle_spec (route : frame.RouteHandle) (topic : attributes.endpoint.TopicAddress)
    (enc : attributes.encoding.EncodingId) (fmt : frame.WireFormatId)
    (p : messaging.Publisher) (sink : attributes.endpoint.AuthoritySink)
    (ttl : time.TtlMs) (prio : attributes.kind.UPriority) :
    messaging.Publisher.impl.from_route route topic enc fmt =
      ok ⟨route, topic, none, enc, fmt, none, .CS1⟩ ∧
    messaging.Publisher.impl.with_authority_sink p sink = ok { p with sink := some sink } ∧
    messaging.Publisher.impl.with_ttl p ttl = ok { p with default_ttl := some ttl } ∧
    messaging.Publisher.impl.with_priority p prio = ok { p with default_priority := prio } ∧
    messaging.Publisher.impl.route p = ok p.route ∧
    messaging.Publisher.impl.encoding p = ok p.encoding ∧
    messaging.Publisher.impl.wire_format p = ok p.format :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem notifier_handle_spec (route : frame.RouteHandle) (topic : attributes.endpoint.TopicAddress)
    (sink : attributes.endpoint.ReplyAddress) (enc : attributes.encoding.EncodingId)
    (fmt : frame.WireFormatId) (n : messaging.Notifier) (ttl : time.TtlMs)
    (prio : attributes.kind.UPriority) :
    messaging.Notifier.impl.from_route route topic sink enc fmt =
      ok ⟨route, topic, sink, enc, fmt, none, .CS1⟩ ∧
    messaging.Notifier.impl.with_ttl n ttl = ok { n with default_ttl := some ttl } ∧
    messaging.Notifier.impl.with_priority n prio = ok { n with default_priority := prio } ∧
    messaging.Notifier.impl.route n = ok n.route :=
  ⟨rfl, rfl, rfl, rfl⟩

theorem subscriber_handle_spec (route : frame.RouteHandle)
    (exp : Option attributes.encoding.EncodingId) (fmt : frame.WireFormatId)
    (s : messaging.Subscriber) :
    messaging.Subscriber.impl.from_route route exp fmt = ok ⟨route, exp, fmt⟩ ∧
    messaging.Subscriber.impl.route s = ok s.route ∧
    messaging.Subscriber.impl.expected_encoding s = ok s.expected_encoding ∧
    messaging.Subscriber.impl.wire_format s = ok s.format :=
  ⟨rfl, rfl, rfl, rfl⟩

theorem rpc_server_handle_spec (r1 r2 : frame.RouteHandle)
    (method : attributes.endpoint.MethodAddress) (caller : attributes.endpoint.ReplyAddress)
    (enc : attributes.encoding.EncodingId) (fmt : frame.WireFormatId) (s : messaging.RpcServer) :
    messaging.RpcServer.impl.from_routes (r1, r2) method caller enc fmt =
      ok ⟨r1, r2, method, caller, enc, fmt⟩ ∧
    messaging.RpcServer.impl.req_route s = ok s.req_route ∧
    messaging.RpcServer.impl.resp_route s = ok s.resp_route ∧
    messaging.RpcServer.impl.method s = ok s.method ∧
    messaging.RpcServer.impl.caller s = ok s.caller :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem rpc_client_handle_spec (r1 r2 : frame.RouteHandle)
    (caller : attributes.endpoint.ReplyAddress) (method : attributes.endpoint.MethodAddress)
    (enc : attributes.encoding.EncodingId) (fmt : frame.WireFormatId) (c : messaging.RpcClient)
    (ttl : time.TtlMs) (prio : attributes.endpoint.RpcPriority) :
    messaging.RpcClient.impl.from_routes (r1, r2) caller method enc fmt =
      ok ⟨r1, r2, caller, method, enc, fmt, time.TtlMs.impl.SEC_1, .CS4⟩ ∧
    messaging.RpcClient.impl.with_ttl c ttl = ok { c with default_ttl := ttl } ∧
    messaging.RpcClient.impl.with_priority c prio = ok { c with default_priority := prio } ∧
    messaging.RpcClient.impl.req_route c = ok c.req_route ∧
    messaging.RpcClient.impl.resp_route c = ok c.resp_route :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem messaging_error_status_spec (e : messaging.MessagingError) :
    ∃ c, messaging.MessagingError.impl.status e = ok c ∧
      match e with
      | .Uuid _ => c = codeOf .Unavailable
      | .Header _ => c = codeOf .InvalidArgument
      | .Frame code => c = refusalStatus code
      | .Transport f => loan.PublishFailure.impl.status f = ok c := by
  unfold messaging.MessagingError.impl.status
  cases e with
  | Uuid _ => exact ⟨codeOf .Unavailable, status_unavailable_eq, rfl⟩
  | Header _ => exact ⟨codeOf .InvalidArgument, status_invalid_arg_eq, rfl⟩
  | Frame code => exact ⟨refusalStatus code, refusal_status_spec code, rfl⟩
  | Transport f =>
    obtain ⟨c, hc, -⟩ := publish_failure_status_spec f
    exact ⟨c, hc, hc⟩

theorem messaging_error_exposure_spec (e : messaging.MessagingError) :
    ∃ ex, messaging.MessagingError.impl.exposure e = ok ex ∧
      match e with
      | .Uuid _ => ex = .NotExposed
      | .Header _ => ex = .NotExposed
      | .Frame _ => ex = .NotExposed
      | .Transport f => loan.PublishFailure.impl.exposure f = ok ex := by
  unfold messaging.MessagingError.impl.exposure
  cases e with
  | Uuid _ => exact ⟨.NotExposed, rfl, rfl⟩
  | Header _ => exact ⟨.NotExposed, rfl, rfl⟩
  | Frame _ => exact ⟨.NotExposed, rfl, rfl⟩
  | Transport f =>
    exact ⟨_, publish_failure_exposure_spec f, publish_failure_exposure_spec f⟩

theorem messaging_error_into_settled_spec (e : messaging.MessagingError) :
    ∃ r, messaging.MessagingError.impl.into_settled e = ok r ∧
      match e with
      | .Uuid _ => r = .Ok (settledNotExposed (codeOf .Unavailable))
      | .Header _ => r = .Ok (settledNotExposed (codeOf .InvalidArgument))
      | .Frame code => r = .Ok (settledNotExposed (refusalStatus code))
      | .Transport f =>
        ∃ sr, loan.PublishFailure.impl.into_settled f = ok sr ∧
          r = match sr with | .Ok s => .Ok s | .Err h => .Err (.Transport h) := by
  unfold messaging.MessagingError.impl.into_settled
  cases e with
  | Uuid u =>
    have hs : messaging.MessagingError.impl.status (.Uuid u) = ok (codeOf .Unavailable) :=
      status_unavailable_eq
    exact ⟨_, by simp [hs, settled_commit_not_exposed_spec], rfl⟩
  | Header h =>
    have hs : messaging.MessagingError.impl.status (.Header h) = ok (codeOf .InvalidArgument) :=
      status_invalid_arg_eq
    exact ⟨_, by simp [hs, settled_commit_not_exposed_spec], rfl⟩
  | Frame code =>
    have hs : messaging.MessagingError.impl.status (.Frame code) = ok (refusalStatus code) :=
      refusal_status_spec code
    exact ⟨_, by simp [hs, settled_commit_not_exposed_spec], rfl⟩
  | Transport f =>
    obtain ⟨sr, hsr, -⟩ := publish_failure_into_settled_spec f
    cases sr <;> exact ⟨_, by simp [hsr], _, hsr, rfl⟩

/-! ## Filter, copy/wire loan inspection, and route setup direction helper -/

private theorem msg_wire_format_ne_eq (a b : frame.WireFormatId) :
    core.cmp.PartialEq.ne.trait_default
      frame.WireFormatId.Insts.CoreCmpPartialEqWireFormatId a b = ok (decide (a ≠ b)) := by
  change (Std.bind (frame.WireFormatId.Insts.CoreCmpPartialEqWireFormatId.eq a b) fun eq =>
    ok (decide (¬ eq = true))) = _
  rw [wire_format_eq_spec, bind_ok]
  by_cases h : a = b <;> simp [h]

/-- Pure predicate matching `messaging::check_rx_filter`. -/
def RxFilterMatches (h : frame.RxHeader) (f : messaging.RxFilter) : Prop :=
  h.format = f.format ∧
  (∀ k, f.kind = some k → h.kind = some k) ∧
  (∀ e, f.encoding = some e →
    ((h.flags &&& frame.RX_FLAG_ENCODING) != 0#u8) = true ∧ h.encoding = e)

theorem check_rx_filter_spec (h : frame.RxHeader) (f : messaging.RxFilter) :
    ∃ b, messaging.check_rx_filter h f = ok b ∧ (b = true ↔ RxFilterMatches h f) := by
  unfold messaging.check_rx_filter RxFilterMatches
  rw [rx_header_wire_format_spec, bind_ok, msg_wire_format_ne_eq, bind_ok]
  by_cases hfmt : h.format = f.format
  · simp only [hfmt, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte, true_and]
    cases hfk : f.kind with
    | none =>
      cases hfe : f.encoding with
      | none => exact ⟨true, rfl, by simp⟩
      | some expEnc =>
        simp only [rx_header_encoding_spec, bind_ok]
        cases hfe_bit : ((h.flags &&& frame.RX_FLAG_ENCODING) != 0#u8) with
        | false => exact ⟨false, by simp, by simp⟩
        | true =>
          obtain ⟨be, hbe, hie, -⟩ := encoding_id_eq_spec h.encoding expEnc
          simp only [↓reduceIte, hbe, bind_ok]
          cases be with
          | true => exact ⟨true, rfl, by simp [hie.mp rfl]⟩
          | false =>
            have hne : h.encoding ≠ expEnc := fun heq => by have := hie.mpr heq; cases this
            exact ⟨false, rfl, by simp [hne]⟩
    | some expKind =>
      simp only [rx_header_kind_spec, bind_ok]
      cases hhk : h.kind with
      | none => exact ⟨false, rfl, by simp⟩
      | some actKind =>
        obtain ⟨bk, hbk, hik, -⟩ := message_type_eq_spec actKind expKind
        simp only [hbk, bind_ok]
        cases bk with
        | false =>
          have hne : actKind ≠ expKind := fun heq => by have := hik.mpr heq; cases this
          exact ⟨false, by simp, by simp [hne]⟩
        | true =>
          have hkeq : actKind = expKind := hik.mp rfl
          simp only [↓reduceIte, hkeq, Option.some.injEq, forall_eq', true_and]
          cases hfe : f.encoding with
          | none => exact ⟨true, rfl, by simp⟩
          | some expEnc =>
            simp only [rx_header_encoding_spec, bind_ok]
            cases hfe_bit : ((h.flags &&& frame.RX_FLAG_ENCODING) != 0#u8) with
            | false => exact ⟨false, by simp, by simp⟩
            | true =>
              obtain ⟨be, hbe, hie, -⟩ := encoding_id_eq_spec h.encoding expEnc
              simp only [↓reduceIte, hbe, bind_ok]
              cases be with
              | true => exact ⟨true, rfl, by simp [hie.mp rfl]⟩
              | false =>
                have hne : h.encoding ≠ expEnc := fun heq => by have := hie.mpr heq; cases this
                exact ⟨false, rfl, by simp [hne]⟩
  · exact ⟨false, by simp [hfmt], by simp [hfmt]⟩

theorem validate_rx_loan_spec {N M : Usize}
    (meta_ : core.result.Result (frame.FrameMeta N M) status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode)
    (filter : messaging.RxFilter) :
    ∃ r, messaging.validate_rx_loan meta_ payload filter = ok r ∧
      match meta_, payload with
      | .Err e, _ => r = .Err (.AccessFailed (refusalStatus e))
      | .Ok _, .Err e => r = .Err (.AccessFailed (refusalStatus e))
      | .Ok m, .Ok p =>
        (¬ Describes m p → r = .Err (.AccessFailed (codeOf .Internal))) ∧
        (Describes m p →
          ∃ sum, frame.RxHeader.impl.from_meta m = ok sum ∧
            (¬ RxFilterMatches sum filter → r = .Err (.ReaderFailed (codeOf .InvalidArgument))) ∧
            (RxFilterMatches sum filter → r = .Ok (sum, p))) := by
  unfold messaging.validate_rx_loan
  cases meta_ with
  | Err e =>
    exact ⟨_, by simp [not_exposed_spec, commit_status_spec, notExposed], rfl⟩
  | Ok m =>
    cases payload with
    | Err e =>
      exact ⟨_, by simp [not_exposed_spec, commit_status_spec, notExposed], rfl⟩
    | Ok p =>
      obtain ⟨b1, hb1, hiff1⟩ := describes_spec m p
      simp only [hb1, bind_ok]
      cases b1 with
      | false =>
        have hnd : ¬ Describes m p := fun hd => by have := hiff1.mpr hd; cases this
        exact ⟨.Err (.AccessFailed (codeOf .Internal)), by simp [status_internal_eq],
          fun _ => rfl, fun hd => absurd hd hnd⟩
      | true =>
        have hd : Describes m p := hiff1.mp rfl
        obtain ⟨sum, hsum, -⟩ := rx_header_from_meta_spec m
        obtain ⟨b2, hb2, hiff2⟩ := check_rx_filter_spec sum filter
        simp only [hsum, hb2, bind_ok]
        cases b2 with
        | false =>
          have hnf : ¬ RxFilterMatches sum filter := fun hf => by have := hiff2.mpr hf; cases this
          exact ⟨.Err (.ReaderFailed (codeOf .InvalidArgument)), by simp [status_invalid_arg_eq],
            fun hnd => absurd hd hnd, fun _ => ⟨sum, rfl, fun _ => rfl, fun hf => absurd hf hnf⟩⟩
        | true =>
          have hf : RxFilterMatches sum filter := hiff2.mp rfl
          exact ⟨.Ok (sum, p), rfl, fun hnd => absurd hd hnd,
            fun _ => ⟨sum, rfl, fun hnf => absurd hf hnf, fun _ => rfl⟩⟩

theorem finish_rx_bytes_return_spec
    (ret : core.result.Result Unit transport.ReturnRefused)
    (outcome : loan.AcquiredOutcome) (hdr : frame.RxHeader) :
    messaging.finish_rx_bytes_return ret outcome hdr =
      ok (match ret with
          | .Err d => .Err ⟨outcome, d⟩
          | .Ok _ => .Ok (match outcome with
              | .Frame => .Frame hdr
              | .AccessFailed c => .Failed (.Access c)
              | .ReaderFailed c => .Failed (.Reader c))) := by
  unfold messaging.finish_rx_bytes_return
  cases ret with
  | Err d => simp [receive_failure_new_spec]
  | Ok _ => cases outcome <;> rfl

theorem inspect_copy_loan_spec {N M : Usize}
    (meta_ : core.result.Result (frame.FrameMeta N M) status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode)
    (filter : messaging.RxFilter) (out : Slice U8) :
    ∃ outcome hdr out',
      messaging.inspect_copy_loan meta_ payload filter out = ok ((outcome, hdr), out') ∧
      ∃ vr, messaging.validate_rx_loan meta_ payload filter = ok vr ∧
        match vr with
        | .Err oc => outcome = oc ∧ out' = out
        | .Ok (sum, p) =>
          match p with
          | none => outcome = .Frame ∧ hdr = sum ∧ out' = out
          | some slice =>
            if slice.val.length ≤ out.val.length then
              outcome = .Frame ∧ hdr = sum ∧ out'.val = overwrite out.val slice.val 0
            else outcome = .ReaderFailed (codeOf .ResourceExhausted) ∧ out' = out := by
  unfold messaging.inspect_copy_loan
  obtain ⟨eh, heh, -⟩ := rx_header_empty_spec
  obtain ⟨vr, hvr, -⟩ := validate_rx_loan_spec meta_ payload filter
  simp only [hvr, bind_ok]
  cases vr with
  | Err oc =>
    exact ⟨oc, eh, out, by simp [heh], .Err oc, rfl, rfl, rfl⟩
  | Ok pair =>
    rcases pair with ⟨sum, p⟩
    cases p with
    | none =>
      exact ⟨.Frame, sum, out, rfl, .Ok (sum, none), rfl, rfl, rfl, rfl⟩
    | some slice =>
      obtain ⟨⟨b3, out1⟩, hcp, hspec⟩ := copy_into_spec out 0#usize slice
      simp only [show (0#usize).val = 0 from rfl, Nat.zero_add] at hspec
      by_cases hfit : slice.val.length ≤ out.val.length
      · rw [ite_eq_left hfit] at hspec
        obtain ⟨rfl, hout1⟩ := hspec
        exact ⟨.Frame, sum, out1, by simp [hcp], .Ok (sum, some slice), rfl,
          by dsimp only; rw [ite_eq_left hfit]; exact ⟨rfl, rfl, hout1⟩⟩
      · rw [ite_eq_right hfit] at hspec
        obtain ⟨rfl, rfl⟩ := Prod.mk.inj hspec
        exact ⟨.ReaderFailed (codeOf .ResourceExhausted), eh, out1,
          by simp [hcp, status_resource_exhausted_eq, heh], .Ok (sum, some slice), rfl,
          by dsimp only; rw [ite_eq_right hfit]; exact ⟨rfl, rfl⟩⟩

theorem inspect_wire_loan_spec {W Msg : Type} {N M : Usize}
    (w : wire.USerializedWireCore W Msg) (hw : WireCoreTotal w)
    (meta_ : core.result.Result (frame.FrameMeta N M) status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode)
    (filter : messaging.RxFilter) (codec : W) (out : Msg) :
    ∃ outcome hdr out',
      messaging.inspect_wire_loan w meta_ payload filter codec out = ok ((outcome, hdr), out') ∧
      ∃ vr, messaging.validate_rx_loan meta_ payload filter = ok vr ∧
        match vr with
        | .Err oc => outcome = oc ∧ out' = out
        | .Ok (sum, p) =>
          ∃ cfmt, w.wire_format codec = ok cfmt ∧
            (cfmt ≠ filter.format → outcome = .ReaderFailed (codeOf .InvalidArgument) ∧ out' = out) ∧
            (cfmt = filter.format →
              match p with
              | none => outcome = .ReaderFailed (codeOf .InvalidArgument) ∧ out' = out
              | some slice =>
                ∃ dr, wire.decode_into_checked w codec sum.format slice out = ok (dr, out') ∧
                  match dr with
                  | .Ok _ => outcome = .Frame ∧ hdr = sum
                  | .Err e => outcome = .ReaderFailed (refusalStatus e)) := by
  unfold messaging.inspect_wire_loan
  obtain ⟨eh, heh, -⟩ := rx_header_empty_spec
  obtain ⟨vr, hvr, -⟩ := validate_rx_loan_spec meta_ payload filter
  simp only [hvr, bind_ok]
  cases vr with
  | Err oc =>
    exact ⟨oc, eh, out, by simp [heh], .Err oc, rfl, rfl, rfl⟩
  | Ok pair =>
    rcases pair with ⟨sum, p⟩
    obtain ⟨cfmt, hcfmt⟩ := hw.wire_format codec
    simp only [hcfmt, msg_wire_format_ne_eq, bind_ok]
    by_cases hfeq : cfmt = filter.format
    · simp only [hfeq, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte]
      cases p with
      | none =>
        exact ⟨.ReaderFailed (codeOf .InvalidArgument), eh, out,
          by simp [status_invalid_arg_eq, heh], .Ok (sum, none), rfl,
          filter.format, by rw [← hfeq], fun hne => absurd rfl hne, fun _ => ⟨rfl, rfl⟩⟩
      | some slice =>
        obtain ⟨dr, out1, hdec, -⟩ :=
          decode_into_checked_spec w codec sum.format slice out cfmt hcfmt
            (hw.decode_into codec slice out)
        cases dr with
        | Ok _ =>
          exact ⟨.Frame, sum, out1, by simp [rx_header_wire_format_spec, hdec],
            .Ok (sum, some slice), rfl, filter.format, by rw [← hfeq],
            fun hne => absurd rfl hne, fun _ => ⟨.Ok (), hdec, rfl, rfl⟩⟩
        | Err e =>
          exact ⟨.ReaderFailed (refusalStatus e), eh, out1,
            by simp [rx_header_wire_format_spec, hdec, not_exposed_spec, commit_status_spec,
              notExposed, heh],
            .Ok (sum, some slice), rfl, filter.format, by rw [← hfeq],
            fun hne => absurd rfl hne, fun _ => ⟨.Err e, hdec, rfl⟩⟩
    · exact ⟨.ReaderFailed (codeOf .InvalidArgument), eh, out,
        by simp [hfeq, status_invalid_arg_eq, heh], .Ok (sum, p), rfl,
        cfmt, rfl, fun _ => ⟨rfl, rfl⟩, fun heq => absurd heq hfeq⟩

theorem route_setup_with_direction_spec (setup : frame.RouteSetup) (dir : frame.RouteDirection) :
    messaging.route_setup_with_direction setup dir =
      ok (if Transport.alignmentOk setup.align.val && decide (setup.align.val ≤ 4096) then
            .Ok { setup with direction := dir }
          else .Err (codeOf .InvalidArgument)) := by
  unfold messaging.route_setup_with_direction
  rw [setup_path_spec, bind_ok, setup_align_spec, bind_ok, setup_max_payload_len_spec, bind_ok,
    setup_new_spec, bind_ok]
  cases h : (Transport.alignmentOk setup.align.val && decide (setup.align.val ≤ 4096)) with
  | false => rfl
  | true =>
    simp only [setup_sizing_spec, with_sizing_spec, setup_max_metadata_len_spec, bind_ok]
    cases hm : setup.max_metadata_len with
    | none => simp
    | some ml => simp [with_max_metadata_len_spec]

/-! ## `McuEndpoint` accessors, receive paths, route openers (with atomic rollback), and sends -/

theorem mcu_endpoint_accessors_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (ep : messaging.McuEndpoint T N M) :
    messaging.McuEndpoint.impl.transport ep = ok ep.transport ∧
    messaging.McuEndpoint.impl.transport_mut ep =
      ok (ep.transport, fun t => { ep with transport := t }) ∧
    messaging.McuEndpoint.impl.issuer ep = ok ep.issuer ∧
    messaging.McuEndpoint.impl.issuer_mut ep =
      ok (ep.issuer, fun ui => { ep with issuer := ui }) ∧
    messaging.McuEndpoint.impl.drain_mark z ep = z.loan_drain_mark ep.transport :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem filtered_read_spec {R : Type} (lr : loan.LoanReader R)
    (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (f : messaging.RxFilter) (reader : R) (m : frame.FrameMetaRef) (p : Option (Slice U8)) :
    ∃ r reader', messaging.RxFilter.Insts.Up_coreLoanReadPolicy.read lr f reader m p = ok (r, reader') ∧
      ∃ h, frame.RxHeader.impl.from_meta_ref m = ok h ∧
        (RxFilterMatches h f → lr.read reader m p = ok (r, reader')) ∧
        (¬ RxFilterMatches h f → r = .Err (codeOf .InvalidArgument) ∧ reader' = reader) := by
  obtain ⟨h, hm, -⟩ := rx_header_from_meta_ref_spec m
  obtain ⟨b, hb, iff⟩ := check_rx_filter_spec h f
  simp only [messaging.RxFilter.Insts.Up_coreLoanReadPolicy.read, hm, hb, bind_ok]
  cases b with
  | false => exact ⟨_, reader, by simp [status_invalid_arg_eq], h, rfl, by simp [← iff], fun _ => ⟨rfl, rfl⟩⟩
  | true =>
    obtain ⟨r, reader', hr⟩ := hlr reader m p
    exact ⟨r, reader', hr, h, rfl, fun _ => hr, by simp [iff.mp rfl]⟩

theorem mcu_endpoint_receive_with_spec {T R : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (lr : loan.LoanReader R) (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (ep : messaging.McuEndpoint T N M) (sub : messaging.Subscriber)
    (mark : frame.DrainMark) (reader : R) :
    let f : messaging.RxFilter := ⟨none, sub.expected_encoding, sub.format⟩
    ∃ r t' reader',
      loan.receive_with_policy z (messaging.RxFilter.Insts.Up_coreLoanReadPolicy lr)
        ep.transport sub.route mark f reader = ok (r, t', reader') ∧
      messaging.McuEndpoint.impl.receive_with z lr ep sub mark reader =
        ok (r, { ep with transport := t' }, reader') := by
  intro f
  let filtered : loan.LoanReader R := ⟨messaging.RxFilter.Insts.Up_coreLoanReadPolicy.read lr f⟩
  obtain ⟨r, t', reader', hrec, -⟩ := receive_with_spec z hz filtered
    (fun a m p => by obtain ⟨r, a', h, -⟩ := filtered_read_spec lr hlr f a m p; exact ⟨r, a', h⟩)
    ep.transport sub.route mark reader
  change loan.receive_with_policy z (messaging.RxFilter.Insts.Up_coreLoanReadPolicy lr)
    ep.transport sub.route mark f reader = _ at hrec
  exact ⟨r, t', reader', hrec, by simp [messaging.McuEndpoint.impl.receive_with,
    messaging.Subscriber.impl.filter, hrec, f]⟩

theorem mcu_endpoint_receive_copy_checked_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (ep : messaging.McuEndpoint T N M) (route : frame.RouteHandle) (mark : frame.DrainMark)
    (filter : messaging.RxFilter) (out : Slice U8) :
    ∃ r t' out',
      messaging.McuEndpoint.impl.receive_copy_checked z ep route mark filter out =
        ok (r, { ep with transport := t' }, out') ∧
      ∃ pr t1, z.try_receive_loan ep.transport route mark = ok (pr, t1) ∧
        match pr with
        | .Err e => r = .Ok (.Failed (.Poll (refusalStatus e))) ∧ t' = t1 ∧ out' = out
        | .Ok .Empty => r = .Ok .Empty ∧ t' = t1 ∧ out' = out
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ t' = t1 ∧ out' = out
        | .Ok (.Frame rx) =>
          ∃ dm dv outcome hdr rr,
            z.lease_meta t1 rx = ok dm ∧ z.view t1 rx = ok dv ∧
            messaging.inspect_copy_loan dm dv filter out = ok ((outcome, hdr), out') ∧
            z.return_loan t1 rx = ok (rr, t') ∧
            match rr with
            | .Err d => r = .Err ⟨outcome, d⟩
            | .Ok _ => r = .Ok (match outcome with
                | .Frame => .Frame hdr
                | .AccessFailed c => .Failed (.Access c)
                | .ReaderFailed c => .Failed (.Reader c)) := by
  unfold messaging.McuEndpoint.impl.receive_copy_checked
  obtain ⟨⟨pr, t1⟩, hpoll⟩ := hz.try_receive ep.transport route mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, t1, out, by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, t1, rfl, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty => exact ⟨_, t1, out, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | WorkLimit => exact ⟨_, t1, out, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨dm, hdm⟩ := hz.lease_meta t1 rx
      obtain ⟨dv, hdv⟩ := hz.view t1 rx
      obtain ⟨outcome, hdr, out1, hins, -⟩ := inspect_copy_loan_spec dm dv filter out
      obtain ⟨⟨rr, t2⟩, hret⟩ := hz.return_loan t1 rx
      simp only [hdm, hdv, hins, hret, finish_rx_bytes_return_spec, bind_ok, uncurry_apply_pair]
      cases rr with
      | Err d =>
        exact ⟨.Err ⟨outcome, d⟩, t2, out1, rfl,
          _, _, rfl, dm, dv, outcome, hdr, .Err d, hdm, hdv, hins, hret, rfl⟩
      | Ok _ =>
        cases outcome <;>
          exact ⟨_, t2, out1, rfl, _, _, rfl, dm, dv, _, hdr, .Ok (), hdm, hdv, hins, hret, rfl⟩

theorem mcu_endpoint_receive_into_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (ep : messaging.McuEndpoint T N M)
    (sub : messaging.Subscriber) (mark : frame.DrainMark) (out : Slice U8) :
    messaging.McuEndpoint.impl.receive_into z ep sub mark out =
      messaging.McuEndpoint.impl.receive_copy_checked z ep sub.route mark
        ⟨none, sub.expected_encoding, sub.format⟩ out := by
  simp [messaging.McuEndpoint.impl.receive_into, messaging.Subscriber.impl.filter]

theorem mcu_endpoint_receive_wire_into_spec {T W Msg : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (w : wire.USerializedWireCore W Msg) (hw : WireCoreTotal w)
    (ep : messaging.McuEndpoint T N M) (sub : messaging.Subscriber)
    (mark : frame.DrainMark) (codec : W) (out : Msg) :
    ∃ r t' out',
      messaging.McuEndpoint.impl.receive_wire_into z w ep sub mark codec out =
        ok (r, { ep with transport := t' }, out') ∧
      ∃ pr t1, z.try_receive_loan ep.transport sub.route mark = ok (pr, t1) ∧
        match pr with
        | .Err e => r = .Ok (.Failed (.Poll (refusalStatus e))) ∧ t' = t1 ∧ out' = out
        | .Ok .Empty => r = .Ok .Empty ∧ t' = t1 ∧ out' = out
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ t' = t1 ∧ out' = out
        | .Ok (.Frame rx) =>
          ∃ dm dv outcome hdr rr,
            z.lease_meta t1 rx = ok dm ∧ z.view t1 rx = ok dv ∧
            messaging.inspect_wire_loan w dm dv ⟨none, sub.expected_encoding, sub.format⟩ codec out =
              ok ((outcome, hdr), out') ∧
            z.return_loan t1 rx = ok (rr, t') ∧
            match rr with
            | .Err d => r = .Err ⟨outcome, d⟩
            | .Ok _ => r = .Ok (match outcome with
                | .Frame => .Frame hdr
                | .AccessFailed c => .Failed (.Access c)
                | .ReaderFailed c => .Failed (.Reader c)) := by
  unfold messaging.McuEndpoint.impl.receive_wire_into messaging.Subscriber.impl.filter
  obtain ⟨⟨pr, t1⟩, hpoll⟩ := hz.try_receive ep.transport sub.route mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, t1, out, by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, t1, rfl, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty => exact ⟨_, t1, out, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | WorkLimit => exact ⟨_, t1, out, rfl, _, _, rfl, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨dm, hdm⟩ := hz.lease_meta t1 rx
      obtain ⟨dv, hdv⟩ := hz.view t1 rx
      obtain ⟨outcome, hdr, out1, hins, -⟩ :=
        inspect_wire_loan_spec w hw dm dv ⟨none, sub.expected_encoding, sub.format⟩ codec out
      obtain ⟨⟨rr, t2⟩, hret⟩ := hz.return_loan t1 rx
      simp only [hdm, hdv, hins, hret, finish_rx_bytes_return_spec, bind_ok, uncurry_apply_pair]
      cases rr with
      | Err d =>
        exact ⟨.Err ⟨outcome, d⟩, t2, out1, rfl,
          _, _, rfl, dm, dv, outcome, hdr, .Err d, hdm, hdv, hins, hret, rfl⟩
      | Ok _ =>
        cases outcome <;>
          exact ⟨_, t2, out1, rfl, _, _, rfl, dm, dv, _, hdr, .Ok (), hdm, hdv, hins, hret, rfl⟩

theorem mcu_endpoint_poll_request_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (ep : messaging.McuEndpoint T N M)
    (rpc : messaging.RpcServer) (mark : frame.DrainMark) (out : Slice U8) :
    messaging.McuEndpoint.impl.poll_request z ep rpc mark out =
      messaging.McuEndpoint.impl.receive_copy_checked z ep rpc.req_route mark
        ⟨some .Request, none, rpc.format⟩ out := rfl

theorem mcu_endpoint_poll_response_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (ep : messaging.McuEndpoint T N M)
    (rpc : messaging.RpcClient) (mark : frame.DrainMark) (out : Slice U8) :
    messaging.McuEndpoint.impl.poll_response z ep rpc mark out =
      messaging.McuEndpoint.impl.receive_copy_checked z ep rpc.resp_route mark
        ⟨some .Response, none, rpc.format⟩ out := rfl

theorem mcu_endpoint_open_publisher_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (topic : attributes.endpoint.TopicAddress)
    (enc : attributes.encoding.EncodingId) (fmt : frame.WireFormatId)
    (setup : frame.RouteSetup) :
    ∃ r t',
      messaging.McuEndpoint.impl.open_publisher z rs ep topic enc fmt setup =
        ok (r, { ep with transport := t' }) ∧
      ∃ pr, rs.prepare_loan_route_ref ep.transport
          { attributes := { emptyRef with source := some topic.address, sink := none },
            payload_len := none, format := fmt } setup = ok (pr, t') ∧
        r = match pr with
            | .Ok route => .Ok ⟨route, topic, none, enc, fmt, none, .CS1⟩
            | .Err code => .Err (refusalStatus code) := by
  unfold messaging.McuEndpoint.impl.open_publisher
  obtain ⟨pr, t', hpr⟩ := hrs.prepare_route ep.transport
    { attributes := { emptyRef with source := some topic.address, sink := none },
      payload_len := none, format := fmt } setup
  have hu : attributes.endpoint.TopicAddress.impl.uri topic = ok topic.address := rfl
  simp only [hu, route_spec_new_spec, route_spec_as_frame_meta_ref_spec, bind_ok, hpr,
    uncurry_apply_pair]
  cases pr with
  | Ok route => exact ⟨_, t', by simp [messaging.Publisher.impl.from_route], .Ok route, rfl, rfl⟩
  | Err code => exact ⟨_, t', by simp [refusal_status_spec], .Err code, rfl, rfl⟩

theorem mcu_endpoint_open_notifier_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (topic : attributes.endpoint.TopicAddress)
    (sink : attributes.endpoint.ReplyAddress) (enc : attributes.encoding.EncodingId)
    (fmt : frame.WireFormatId) (setup : frame.RouteSetup) :
    ∃ r t',
      messaging.McuEndpoint.impl.open_notifier z rs ep topic sink enc fmt setup =
        ok (r, { ep with transport := t' }) ∧
      ∃ pr, rs.prepare_loan_route_ref ep.transport
          { attributes := { emptyRef with source := some topic.address, sink := some sink.address },
            payload_len := none, format := fmt } setup = ok (pr, t') ∧
        r = match pr with
            | .Ok route => .Ok ⟨route, topic, sink, enc, fmt, none, .CS1⟩
            | .Err code => .Err (refusalStatus code) := by
  unfold messaging.McuEndpoint.impl.open_notifier
  obtain ⟨pr, t', hpr⟩ := hrs.prepare_route ep.transport
    { attributes := { emptyRef with source := some topic.address, sink := some sink.address },
      payload_len := none, format := fmt } setup
  have hu1 : attributes.endpoint.TopicAddress.impl.uri topic = ok topic.address := rfl
  have hu2 : attributes.endpoint.ReplyAddress.impl.uri sink = ok sink.address := rfl
  simp only [hu1, hu2, route_spec_new_spec, route_spec_as_frame_meta_ref_spec, bind_ok, hpr,
    uncurry_apply_pair]
  cases pr with
  | Ok route => exact ⟨_, t', by simp [messaging.Notifier.impl.from_route], .Ok route, rfl, rfl⟩
  | Err code => exact ⟨_, t', by simp [refusal_status_spec], .Err code, rfl, rfl⟩

theorem mcu_endpoint_open_subscriber_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (spec : frame.RouteSpec)
    (exp : Option attributes.encoding.EncodingId) (setup : frame.RouteSetup) :
    ∃ r t',
      messaging.McuEndpoint.impl.open_subscriber z rs ep spec exp setup =
        ok (r, { ep with transport := t' }) ∧
      ∃ pr, rs.prepare_loan_route_ref ep.transport
          { attributes := { emptyRef with source := some spec.source, sink := spec.sink },
            payload_len := none, format := spec.format } setup = ok (pr, t') ∧
        r = match pr with
            | .Ok route => .Ok ⟨route, exp, spec.format⟩
            | .Err code => .Err (refusalStatus code) := by
  unfold messaging.McuEndpoint.impl.open_subscriber
  obtain ⟨pr, t', hpr⟩ := hrs.prepare_route ep.transport
    { attributes := { emptyRef with source := some spec.source, sink := spec.sink },
      payload_len := none, format := spec.format } setup
  simp only [route_spec_as_frame_meta_ref_spec, bind_ok, hpr, uncurry_apply_pair]
  cases pr with
  | Ok route => exact ⟨_, t', by simp [messaging.Subscriber.impl.from_route], .Ok route, rfl, rfl⟩
  | Err code => exact ⟨_, t', by simp [refusal_status_spec], .Err code, rfl, rfl⟩

/-- `McuEndpoint::open_rpc_routes` opens request + response routes with atomic rollback of the
request route via `close_route` whenever opening the response route fails, normalizing any
raw-`0` refusal status via `refusal_status`. -/
theorem mcu_endpoint_open_rpc_routes_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M)
    (hclose : ∀ s h, ∃ cr s', z.close_route s h = ok (cr, s'))
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (caller : attributes.endpoint.ReplyAddress)
    (method : attributes.endpoint.MethodAddress) (fmt : frame.WireFormatId)
    (setup : frame.RouteSetup) (serverSide : Bool) :
    ∃ r t',
      messaging.McuEndpoint.impl.open_rpc_routes z rs ep caller method fmt setup serverSide =
        ok (r, { ep with transport := t' }) ∧
      let reqDir := match setup.direction with
        | .Bidirectional => .Bidirectional
        | _ => if serverSide then .ReceiveOnly else .SendOnly
      let respDir := match setup.direction with
        | .Bidirectional => .Bidirectional
        | _ => if serverSide then .SendOnly else .ReceiveOnly
      if (Transport.alignmentOk setup.align.val && decide (setup.align.val ≤ 4096)) = false then
        r = .Err (codeOf .InvalidArgument) ∧ t' = ep.transport
      else
        let reqMeta : frame.FrameMetaRef :=
          { attributes := { emptyRef with source := some caller.address, sink := some method.address },
            payload_len := none, format := fmt }
        let respMeta : frame.FrameMetaRef :=
          { attributes := { emptyRef with source := some method.address, sink := some caller.address },
            payload_len := none, format := fmt }
        ∃ pr1 t1, rs.prepare_loan_route_ref ep.transport reqMeta { setup with direction := reqDir } = ok (pr1, t1) ∧
          match pr1 with
          | .Err code => r = .Err (refusalStatus code) ∧ t' = t1
          | .Ok reqRoute =>
            ∃ pr2 t2, rs.prepare_loan_route_ref t1 respMeta { setup with direction := respDir } = ok (pr2, t2) ∧
              match pr2 with
              | .Ok respRoute => r = .Ok (reqRoute, respRoute) ∧ t' = t2
              | .Err code =>
                r = .Err (refusalStatus code) ∧ ∃ cr, z.close_route t2 reqRoute = ok (cr, t') := by
  unfold messaging.McuEndpoint.impl.open_rpc_routes
  rw [setup_direction_spec, bind_ok]
  cases setup.direction <;> cases serverSide <;>
  · simp only [↓reduceIte, Bool.false_eq_true, bind_ok, uncurry_apply_pair,
      route_setup_with_direction_spec]
    cases hal : (Transport.alignmentOk setup.align.val && decide (setup.align.val ≤ 4096)) with
    | false =>
      exact ⟨.Err (codeOf .InvalidArgument), ep.transport, rfl, rfl, rfl⟩
    | true =>
      simp only [↓reduceIte, Bool.true_eq_false]
      have hu1 : attributes.endpoint.ReplyAddress.impl.uri caller = ok caller.address := rfl
      have hu2 : attributes.endpoint.MethodAddress.impl.uri method = ok method.address := rfl
      let reqMeta : frame.FrameMetaRef :=
        { attributes := { emptyRef with source := some caller.address, sink := some method.address },
          payload_len := none, format := fmt }
      let respMeta : frame.FrameMetaRef :=
        { attributes := { emptyRef with source := some method.address, sink := some caller.address },
          payload_len := none, format := fmt }
      obtain ⟨pr1, t1, hpr1⟩ := hrs.prepare_route ep.transport reqMeta _
      simp only [hu1, hu2, route_spec_new_spec, route_spec_as_frame_meta_ref_spec, bind_ok]
      rw [show rs.prepare_loan_route_ref ep.transport reqMeta _ = ok (pr1, t1) from hpr1,
        bind_ok, uncurry_apply_pair]
      cases pr1 with
      | Err code =>
        exact ⟨.Err (refusalStatus code), t1, by simp [refusal_status_spec], .Err code, t1, rfl, rfl, rfl⟩
      | Ok reqRoute =>
        obtain ⟨pr2, t2, hpr2⟩ := hrs.prepare_route t1 respMeta _
        dsimp only
        rw [show rs.prepare_loan_route_ref t1 respMeta _ = ok (pr2, t2) from hpr2,
          bind_ok, uncurry_apply_pair]
        cases pr2 with
        | Ok respRoute =>
          exact ⟨.Ok (reqRoute, respRoute), t2, rfl,
            .Ok reqRoute, t1, rfl, .Ok respRoute, t2, hpr2, rfl, rfl⟩
        | Err code =>
          obtain ⟨cr, t3, hcl⟩ := hclose t2 reqRoute
          exact ⟨.Err (refusalStatus code), t3, by simp [hcl, refusal_status_spec, uncurry_apply_pair],
            .Ok reqRoute, t1, rfl, .Err code, t2, hpr2, rfl, cr, hcl⟩

/-- `McuEndpoint::open_rpc_server` opens request + response routes and rolls back the request
route via `close_route` whenever opening the response route fails. -/
theorem mcu_endpoint_open_rpc_server_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M)
    (hclose : ∀ s h, ∃ cr s', z.close_route s h = ok (cr, s'))
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (method : attributes.endpoint.MethodAddress)
    (caller : attributes.endpoint.ReplyAddress) (enc : attributes.encoding.EncodingId)
    (fmt : frame.WireFormatId) (setup : frame.RouteSetup) :
    ∃ r t',
      messaging.McuEndpoint.impl.open_rpc_server z rs ep method caller enc fmt setup =
        ok (r, { ep with transport := t' }) ∧
      ∃ rr, messaging.McuEndpoint.impl.open_rpc_routes z rs ep caller method fmt setup true =
          ok (rr, { ep with transport := t' }) ∧
        r = match rr with
            | .Ok (reqR, respR) => .Ok ⟨reqR, respR, method, caller, enc, fmt⟩
            | .Err code => .Err code := by
  unfold messaging.McuEndpoint.impl.open_rpc_server
  obtain ⟨rr, t', hrr, -⟩ :=
    mcu_endpoint_open_rpc_routes_spec z hclose rs hrs ep caller method fmt setup true
  simp only [hrr, bind_ok]
  cases rr with
  | Err code => exact ⟨.Err code, t', rfl, .Err code, rfl, rfl⟩
  | Ok routes =>
    rcases routes with ⟨reqR, respR⟩
    exact ⟨.Ok ⟨reqR, respR, method, caller, enc, fmt⟩, t',
      by simp [messaging.RpcServer.impl.from_routes], .Ok (reqR, respR), rfl, rfl⟩

/-- `McuEndpoint::open_rpc_client` opens request + response routes and rolls back the request
route via `close_route` whenever opening the response route fails. -/
theorem mcu_endpoint_open_rpc_client_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M)
    (hclose : ∀ s h, ∃ cr s', z.close_route s h = ok (cr, s'))
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (caller : attributes.endpoint.ReplyAddress)
    (method : attributes.endpoint.MethodAddress) (enc : attributes.encoding.EncodingId)
    (fmt : frame.WireFormatId) (setup : frame.RouteSetup) :
    ∃ r t',
      messaging.McuEndpoint.impl.open_rpc_client z rs ep caller method enc fmt setup =
        ok (r, { ep with transport := t' }) ∧
      ∃ rr, messaging.McuEndpoint.impl.open_rpc_routes z rs ep caller method fmt setup false =
          ok (rr, { ep with transport := t' }) ∧
        r = match rr with
            | .Ok (reqR, respR) => .Ok ⟨reqR, respR, caller, method, enc, fmt, time.TtlMs.impl.SEC_1, .CS4⟩
            | .Err code => .Err code := by
  unfold messaging.McuEndpoint.impl.open_rpc_client
  obtain ⟨rr, t', hrr, -⟩ :=
    mcu_endpoint_open_rpc_routes_spec z hclose rs hrs ep caller method fmt setup false
  simp only [hrr, bind_ok]
  cases rr with
  | Err code => exact ⟨.Err code, t', rfl, .Err code, rfl, rfl⟩
  | Ok routes =>
    rcases routes with ⟨reqR, respR⟩
    exact ⟨.Ok ⟨reqR, respR, caller, method, enc, fmt, time.TtlMs.impl.SEC_1, .CS4⟩, t',
      by simp [messaging.RpcClient.impl.from_routes], .Ok (reqR, respR), rfl, rfl⟩

theorem mcu_endpoint_send_frame_writer_refuses_wrong_format {T W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (rs : transport.UZeroCopyRefSubmit T)
    (a : loan.LoanWriter W) (ep : messaging.McuEndpoint T N M) (route : frame.RouteHandle)
    (hdr : attributes.header.UAttributesRef) (maxLen : Usize) (fmt : frame.WireFormatId)
    (writer : W) {m : frame.FrameMetaRef} {n : U32} {required : frame.WireFormatId}
    (hm : frame.FrameMetaRef.impl.for_len hdr (some maxLen) fmt = ok (.Ok m))
    (hp : m.payload_len = some n) (hf : a.required_wire_format writer = ok (some required))
    (hne : required ≠ m.format) :
    messaging.McuEndpoint.impl.send_frame_writer z rs a ep route hdr maxLen fmt writer =
      ok (.Err (.Transport (.Reserve (codeOf .InvalidArgument))), ep, writer) := by
  simp [messaging.McuEndpoint.impl.send_frame_writer, hm,
    publish_ref_with_refuses_wrong_format z rs a ep.transport route m writer hp hf hne]

theorem mcu_endpoint_send_frame_writer_spec {T W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (ep : messaging.McuEndpoint T N M) (route : frame.RouteHandle)
    (hdr : attributes.header.UAttributesRef) (maxLen : Usize) (fmt : frame.WireFormatId)
    (writer : W) {required : Option frame.WireFormatId} (hf : a.required_wire_format writer = ok required) :
    ∃ r t' writer',
      messaging.McuEndpoint.impl.send_frame_writer z rs a ep route hdr maxLen fmt writer =
        ok (r, { ep with transport := t' }, writer') ∧
      ∃ fr, frame.FrameMetaRef.impl.for_len hdr (some maxLen) fmt = ok fr ∧
        match fr with
        | .Err code => r = .Err (.Frame code) ∧ t' = ep.transport ∧ writer' = writer
        | .Ok fmr =>
          ∃ pr, loan.cursor.publish_ref_with z rs a ep.transport route fmr writer = ok (pr, t', writer') ∧
            r = match pr with | .Ok _ => .Ok () | .Err f => .Err (.Transport f) := by
  unfold messaging.McuEndpoint.impl.send_frame_writer
  obtain ⟨fr, _, hfr, -⟩ := frame_ref_for_len_spec hdr (some maxLen) fmt
  simp only [hfr, bind_ok]
  cases fr with
  | Err code => exact ⟨_, ep.transport, writer, rfl, .Err code, rfl, rfl, rfl, rfl⟩
  | Ok fmr =>
    obtain ⟨pr, t', writer', hpub, -⟩ :=
      publish_ref_with_spec z hz rs hrs.reserve_ref a ha ep.transport route fmr writer hf
    cases pr <;> exact ⟨_, t', writer', by simp [hpub], .Ok fmr, rfl, _, hpub, rfl⟩

theorem mcu_endpoint_send_frame_empty_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (route : frame.RouteHandle)
    (hdr : attributes.header.UAttributesRef) (fmt : frame.WireFormatId) :
    ∃ r t',
      messaging.McuEndpoint.impl.send_frame_empty z rs ep route hdr fmt =
        ok (r, { ep with transport := t' }) ∧
      ∃ fr, frame.FrameMetaRef.impl.for_len hdr none fmt = ok fr ∧
        match fr with
        | .Err code => r = .Err (.Frame code) ∧ t' = ep.transport
        | .Ok fmr =>
          ∃ pr s', loan.cursor.publish_ref_with z rs loan.SliceWriter.Insts.Up_coreLoanLoanWriter
              ep.transport route fmr (Array.to_slice (Std.Array.empty U8)) = ok (pr, t', s') ∧
            r = match pr with | .Ok _ => .Ok () | .Err f => .Err (.Transport f) := by
  unfold messaging.McuEndpoint.impl.send_frame_empty
  obtain ⟨fr, _, hfr, -⟩ := frame_ref_for_len_spec hdr none fmt
  simp only [hfr, bind_ok, lift]
  cases fr with
  | Err code => exact ⟨_, ep.transport, rfl, .Err code, rfl, rfl, rfl⟩
  | Ok fmr =>
    have hsw : ∀ w s, ∃ out w' s',
        loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write w s = ok (out, w', s') := fun w s => by
      obtain ⟨r, out, hw, -⟩ := slice_writer_spec w s
      exact ⟨r, w, out, hw⟩
    obtain ⟨pr, t', s', hpub, -⟩ :=
      publish_ref_with_spec z hz rs hrs.reserve_ref loan.SliceWriter.Insts.Up_coreLoanLoanWriter
        hsw ep.transport route fmr (Array.to_slice (Std.Array.empty U8)) (slice_writer_format_spec _)
    cases pr <;> exact ⟨_, t', by simp [hpub], .Ok fmr, rfl, _, s', hpub, rfl⟩

theorem mcu_endpoint_build_publish_header_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (rs : transport.UZeroCopyRefSubmit T)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (handle : messaging.Publisher) (stamp : time.EpochMs × time.Entropy62)
    (opts : messaging.SendOpts) (enc : Option attributes.encoding.EncodingId) :
    ∃ r ui,
      messaging.McuEndpoint.impl.build_publish_header z rs ep handle stamp opts enc =
        ok (r, { ep with issuer := ui }) ∧
      ∃ ir, uuid.issuer.UuidIssuer.impl.issue_next ep.issuer stamp.1 stamp.2 = ok (ir, ui) ∧
        match ir with
        | .Err err => r = .Err (.Uuid err)
        | .Ok id =>
          ∃ pr, attributes.endpoint.UAttributesRef.impl.publish id handle.topic = ok pr ∧
            match pr with
            | .Err err => r = .Err (.Header err)
            | .Ok base =>
              ∃ prioI, attributes.kind.UPriority.impl.to_i32
                  (opts.priority.getD handle.default_priority) = ok prioI ∧
                r = .Ok { base with
                  sink := match handle.sink with | none => none | some a => some a.address,
                  priority := prioI,
                  ttl := match opts.ttl.orElse (fun _ => handle.default_ttl) with
                         | none => 0#u32 | some t => t,
                  traceparent := opts.traceparent,
                  encoding := enc } := by
  unfold messaging.McuEndpoint.impl.build_publish_header
  rcases stamp with ⟨em, ent⟩
  rcases opts with ⟨ottl, oprio, otp⟩
  rcases handle with ⟨hroute, htopic, hsink, henc, hfmt, hdt, hdp⟩
  dsimp only
  obtain ⟨⟨ir, ui⟩, hir, -⟩ := ok_of_spec (uuid_issuer_issue_next_refines ep.issuer log hs em ent)
  simp only [hir, bind_ok, uncurry_apply_pair]
  cases ir with
  | Err err =>
    exact ⟨.Err (.Uuid err), ui, rfl, .Err err, rfl, rfl⟩
  | Ok id =>
    have hpub : ∃ pr, attributes.endpoint.UAttributesRef.impl.publish id htopic = ok pr := by
      unfold attributes.endpoint.UAttributesRef.impl.publish
      rw [uuid_is_uprotocol_eq, bind_ok]
      cases (absUuid id).isV7
      · exact ⟨.Err .InvalidId, rfl⟩
      · simp only [↓reduceIte, empty_eq, bind_ok]; exact ⟨_, rfl⟩
    obtain ⟨pr, hpr⟩ := hpub
    simp only [hpr, bind_ok]
    cases pr with
    | Err err =>
      exact ⟨.Err (.Header err), ui, rfl, .Ok id, rfl, .Err err, hpr, rfl⟩
    | Ok base =>
      cases oprio <;>
      · dsimp only [Option.getD]
        obtain ⟨prioI, _, hpi, -, -⟩ := with_priority_spec base _
        cases ottl <;> cases hdt <;> cases hsink <;>
          exact ⟨_, ui,
            by simp [hpi, time.TtlMs.impl.as_millis, authority_sink_uri_spec],
            .Ok id, rfl, .Ok base, hpr, prioI, hpi, rfl⟩

theorem mcu_endpoint_send_bytes_opts_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (handle : messaging.Publisher) (stamp : time.EpochMs × time.Entropy62)
    (opts : messaging.SendOpts) (bytes : Slice U8) :
    ∃ r ep',
      messaging.McuEndpoint.impl.send_bytes_opts z rs ep handle stamp opts bytes = ok (r, ep') ∧
      ∃ hr ep1,
        messaging.McuEndpoint.impl.build_publish_header z rs ep handle stamp opts (some handle.encoding) =
          ok (hr, ep1) ∧
        match hr with
        | .Err err => r = .Err err ∧ ep' = ep1
        | .Ok ur =>
          ∃ b', messaging.McuEndpoint.impl.send_frame_writer z rs
              loan.SliceWriter.Insts.Up_coreLoanLoanWriter ep1 handle.route ur (Slice.len bytes)
              handle.format bytes = ok (r, ep', b') := by
  unfold messaging.McuEndpoint.impl.send_bytes_opts
  obtain ⟨hr, ui, hbh, -⟩ :=
    mcu_endpoint_build_publish_header_spec z rs ep log hs handle stamp opts (some handle.encoding)
  simp only [hbh, bind_ok, uncurry_apply_pair]
  cases hr with
  | Err err =>
    exact ⟨.Err err, { ep with issuer := ui }, rfl, .Err err, { ep with issuer := ui }, rfl, rfl, rfl⟩
  | Ok ur =>
    have hsw : ∀ w s, ∃ out w' s',
        loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write w s = ok (out, w', s') := fun w s => by
      obtain ⟨r, out, hw, -⟩ := slice_writer_spec w s
      exact ⟨r, w, out, hw⟩
    obtain ⟨r, t', b', hsf, -⟩ :=
      mcu_endpoint_send_frame_writer_spec z hz rs hrs loan.SliceWriter.Insts.Up_coreLoanLoanWriter
        hsw { ep with issuer := ui } handle.route ur (Slice.len bytes) handle.format bytes
        (slice_writer_format_spec bytes)
    exact ⟨r, { ep with transport := t', issuer := ui }, by simp [hsf, uncurry_apply_pair],
      .Ok ur, { ep with issuer := ui }, rfl, b', hsf⟩

theorem mcu_endpoint_send_bytes_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (rs : transport.UZeroCopyRefSubmit T)
    (ep : messaging.McuEndpoint T N M) (handle : messaging.Publisher)
    (stamp : time.EpochMs × time.Entropy62) (bytes : Slice U8) :
    messaging.McuEndpoint.impl.send_bytes z rs ep handle stamp bytes =
      messaging.McuEndpoint.impl.send_bytes_opts z rs ep handle stamp ⟨none, none, none⟩ bytes := by
  simp [messaging.McuEndpoint.impl.send_bytes, messaging.SendOpts.impl.new]

theorem mcu_endpoint_send_empty_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (handle : messaging.Publisher) (stamp : time.EpochMs × time.Entropy62) :
    ∃ r ep',
      messaging.McuEndpoint.impl.send_empty z rs ep handle stamp = ok (r, ep') ∧
      ∃ hr ep1,
        messaging.McuEndpoint.impl.build_publish_header z rs ep handle stamp ⟨none, none, none⟩ none =
          ok (hr, ep1) ∧
        match hr with
        | .Err err => r = .Err err ∧ ep' = ep1
        | .Ok ur =>
          messaging.McuEndpoint.impl.send_frame_empty z rs ep1 handle.route ur handle.format =
            ok (r, ep') := by
  unfold messaging.McuEndpoint.impl.send_empty
  obtain ⟨hr, ui, hbh, -⟩ :=
    mcu_endpoint_build_publish_header_spec z rs ep log hs handle stamp ⟨none, none, none⟩ none
  simp only [messaging.SendOpts.impl.new, hbh, bind_ok, uncurry_apply_pair]
  cases hr with
  | Err err =>
    exact ⟨.Err err, { ep with issuer := ui }, rfl, .Err err, { ep with issuer := ui }, rfl, rfl, rfl⟩
  | Ok ur =>
    obtain ⟨r, t', hsf, -⟩ :=
      mcu_endpoint_send_frame_empty_spec z hz rs hrs { ep with issuer := ui } handle.route ur handle.format
    exact ⟨r, { ep with transport := t', issuer := ui }, hsf,
      .Ok ur, { ep with issuer := ui }, rfl, hsf⟩

theorem mcu_endpoint_send_with_refuses_wrong_format {T W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (rs : transport.UZeroCopyRefSubmit T)
    (a : loan.LoanWriter W) (ep : messaging.McuEndpoint T N M) (handle : messaging.Publisher)
    (stamp : time.EpochMs × time.Entropy62) (maxLen : Usize) (writer : W)
    {fmt : frame.WireFormatId} (hf : a.required_wire_format writer = ok (some fmt))
    (hne : fmt ≠ handle.format) :
    messaging.McuEndpoint.impl.send_with z rs a ep handle stamp maxLen writer =
      ok (.Err (.Frame (codeOf .InvalidArgument)), ep, writer) := by
  simp [messaging.McuEndpoint.impl.send_with, writer_format_mismatch_spec a writer _ hf,
    writerFormatConflict_of_ne hne, status_invalid_arg_eq]

theorem mcu_endpoint_send_with_spec {T W : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (a : loan.LoanWriter W) (ha : ∀ w s, ∃ out w' s', a.write w s = ok (out, w', s'))
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (handle : messaging.Publisher) (stamp : time.EpochMs × time.Entropy62)
    (maxLen : Usize) (writer : W) {required : Option frame.WireFormatId}
    (hf : a.required_wire_format writer = ok required) :
    ∃ r ep' writer',
      messaging.McuEndpoint.impl.send_with z rs a ep handle stamp maxLen writer =
        ok (r, ep', writer') ∧
      if writerFormatConflict required handle.format then
        r = .Err (.Frame (codeOf .InvalidArgument)) ∧ ep' = ep ∧ writer' = writer
      else ∃ hr ep1,
        messaging.McuEndpoint.impl.build_publish_header z rs ep handle stamp
          ⟨none, none, none⟩ (some handle.encoding) = ok (hr, ep1) ∧
        match hr with
        | .Err err => r = .Err err ∧ ep' = ep1 ∧ writer' = writer
        | .Ok ur =>
          messaging.McuEndpoint.impl.send_frame_writer z rs a ep1 handle.route ur maxLen
            handle.format writer = ok (r, ep', writer') := by
  unfold messaging.McuEndpoint.impl.send_with
  rw [writer_format_mismatch_spec a writer _ hf, bind_ok]
  by_cases h : writerFormatConflict required handle.format
  · simp only [ite_eq_left h, status_invalid_arg_eq, bind_ok]
    exact ⟨_, ep, writer, rfl, rfl, rfl, rfl⟩
  simp only [ite_eq_right h]
  obtain ⟨hr, ui, hbh, -⟩ :=
    mcu_endpoint_build_publish_header_spec z rs ep log hs handle stamp
      ⟨none, none, none⟩ (some handle.encoding)
  simp only [messaging.SendOpts.impl.new, hbh, bind_ok, uncurry_apply_pair]
  cases hr with
  | Err err =>
    exact ⟨.Err err, { ep with issuer := ui }, writer, rfl,
      .Err err, { ep with issuer := ui }, rfl, rfl, rfl, rfl⟩
  | Ok ur =>
    obtain ⟨r, t', writer', hsf, -⟩ :=
      mcu_endpoint_send_frame_writer_spec z hz rs hrs a ha { ep with issuer := ui }
        handle.route ur maxLen handle.format writer hf
    exact ⟨r, { ep with transport := t', issuer := ui }, writer', hsf,
      .Ok ur, { ep with issuer := ui }, rfl, hsf⟩

theorem mcu_endpoint_send_wire_refuses_wrong_format {T W Msg : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (rs : transport.UZeroCopyRefSubmit T)
    (w : wire.USerializedWireCore W Msg) (ep : messaging.McuEndpoint T N M)
    (handle : messaging.Publisher) (stamp : time.EpochMs × time.Entropy62)
    (maxLen : Usize) (codec : W) (msg : Msg) {fmt : frame.WireFormatId}
    (hf : w.wire_format codec = ok fmt) (hne : fmt ≠ handle.format) :
    messaging.McuEndpoint.impl.send_wire z rs w ep handle stamp maxLen codec msg =
      ok (.Err (.Frame (codeOf .InvalidArgument)), ep) := by
  have hw := (wire_writer_required_wire_format_spec w ⟨codec, msg⟩ hf).1
  simp [messaging.McuEndpoint.impl.send_wire, wire_writer_new_spec,
    mcu_endpoint_send_with_refuses_wrong_format z rs _ ep handle stamp maxLen _ hw hne]

theorem mcu_endpoint_send_wire_spec {T W Msg : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (w : wire.USerializedWireCore W Msg) (hw : WireCoreTotal w)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (handle : messaging.Publisher) (stamp : time.EpochMs × time.Entropy62)
    (maxLen : Usize) (codec : W) (msg : Msg) :
    ∃ r ep',
      messaging.McuEndpoint.impl.send_wire z rs w ep handle stamp maxLen codec msg = ok (r, ep') ∧
      ∃ cfmt, w.wire_format codec = ok cfmt ∧
        (cfmt ≠ handle.format → r = .Err (.Frame (codeOf .InvalidArgument)) ∧ ep' = ep) ∧
        (cfmt = handle.format →
          ∃ w', messaging.McuEndpoint.impl.send_with z rs
              (loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter w) ep handle stamp maxLen
              ⟨codec, msg⟩ = ok (r, ep', w')) := by
  obtain ⟨cfmt, hcfmt⟩ := hw.wire_format codec
  by_cases hfeq : cfmt = handle.format
  · have hww : ∀ ww s, ∃ out ww' s',
        (loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter w).write ww s = ok (out, ww', s') := fun ww s => by
      obtain ⟨r, out, hw1, -⟩ := wire_writer_write_spec w ww s (hw.encode ww.codec ww.message s)
      exact ⟨r, ww, out, hw1⟩
    obtain ⟨r, ep', w', hsw, -⟩ :=
      mcu_endpoint_send_with_spec z hz rs hrs
        (loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter w) hww ep log hs handle stamp maxLen
        ⟨codec, msg⟩ (wire_writer_required_wire_format_spec w ⟨codec, msg⟩ hcfmt).1
    exact ⟨r, ep', by simp [messaging.McuEndpoint.impl.send_wire, wire_writer_new_spec, hsw],
      cfmt, hcfmt, fun hne => absurd hfeq hne, fun _ => ⟨w', hsw⟩⟩
  · exact ⟨.Err (.Frame (codeOf .InvalidArgument)), ep,
      mcu_endpoint_send_wire_refuses_wrong_format z rs w ep handle stamp maxLen codec msg hcfmt hfeq,
      cfmt, hcfmt, fun _ => ⟨rfl, rfl⟩, fun heq => absurd heq hfeq⟩

theorem mcu_endpoint_notify_bytes_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (handle : messaging.Notifier) (stamp : time.EpochMs × time.Entropy62) (bytes : Slice U8) :
    ∃ r ep',
      messaging.McuEndpoint.impl.notify_bytes z rs ep handle stamp bytes = ok (r, ep') ∧
      ∃ ir ui, uuid.issuer.UuidIssuer.impl.issue_next ep.issuer stamp.1 stamp.2 = ok (ir, ui) ∧
        match ir with
        | .Err err => r = .Err (.Uuid err) ∧ ep' = { ep with issuer := ui }
        | .Ok id =>
          ∃ nr, attributes.endpoint.UAttributesRef.impl.notification id handle.topic handle.sink = ok nr ∧
            match nr with
            | .Err err => r = .Err (.Header err) ∧ ep' = { ep with issuer := ui }
            | .Ok base =>
              ∃ prioI b',
                attributes.kind.UPriority.impl.to_i32 handle.default_priority = ok prioI ∧
                messaging.McuEndpoint.impl.send_frame_writer z rs
                  loan.SliceWriter.Insts.Up_coreLoanLoanWriter { ep with issuer := ui }
                  handle.route
                  { base with
                    priority := prioI,
                    ttl := match handle.default_ttl with | none => 0#u32 | some t => t,
                    encoding := some handle.encoding }
                  (Slice.len bytes) handle.format bytes = ok (r, ep', b') := by
  unfold messaging.McuEndpoint.impl.notify_bytes
  rcases stamp with ⟨em, ent⟩
  dsimp only
  obtain ⟨⟨ir, ui⟩, hir, -⟩ := ok_of_spec (uuid_issuer_issue_next_refines ep.issuer log hs em ent)
  simp only [hir, bind_ok, uncurry_apply_pair]
  cases ir with
  | Err err =>
    exact ⟨.Err (.Uuid err), { ep with issuer := ui }, rfl, .Err err, ui, rfl, rfl, rfl⟩
  | Ok id =>
    have hnot : ∃ nr, attributes.endpoint.UAttributesRef.impl.notification id handle.topic handle.sink = ok nr := by
      unfold attributes.endpoint.UAttributesRef.impl.notification
      rw [uuid_is_uprotocol_eq, bind_ok]
      cases (absUuid id).isV7
      · exact ⟨.Err .InvalidId, rfl⟩
      · simp only [↓reduceIte, empty_eq, bind_ok]; exact ⟨_, rfl⟩
    obtain ⟨nr, hnr⟩ := hnot
    simp only [hnr, bind_ok]
    cases nr with
    | Err err =>
      exact ⟨.Err (.Header err), { ep with issuer := ui }, rfl, .Ok id, ui, rfl, .Err err, hnr, rfl, rfl⟩
    | Ok base =>
      obtain ⟨prioI, _, hpi, -, -⟩ := with_priority_spec base handle.default_priority
      have hsw : ∀ w s, ∃ out w' s',
          loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write w s = ok (out, w', s') := fun w s => by
        obtain ⟨r, out, hw, -⟩ := slice_writer_spec w s
        exact ⟨r, w, out, hw⟩
      let hdr : attributes.header.UAttributesRef :=
        { base with
          priority := prioI,
          ttl := match handle.default_ttl with | none => 0#u32 | some t => t,
          encoding := some handle.encoding }
      obtain ⟨r, t', b', hsf, -⟩ :=
        mcu_endpoint_send_frame_writer_spec z hz rs hrs loan.SliceWriter.Insts.Up_coreLoanLoanWriter
          hsw { ep with issuer := ui } handle.route hdr (Slice.len bytes) handle.format bytes
          (slice_writer_format_spec bytes)
      cases ht : handle.default_ttl <;>
      · simp only [hdr, ht] at hsf
        exact ⟨r, { ep with transport := t', issuer := ui },
          by simp [hpi, time.TtlMs.impl.as_millis, hsf, bind_ok, uncurry_apply_pair],
          .Ok id, ui, rfl, .Ok base, hnr, prioI, b', hpi, hsf⟩

theorem mcu_endpoint_build_response_header_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (rs : transport.UZeroCopyRefSubmit T)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (rpc : messaging.RpcServer) (req : frame.RxHeader)
    (stamp : time.EpochMs × time.Entropy62) (st : status.UStatusCode)
    (enc : Option attributes.encoding.EncodingId) :
    ∃ r ui,
      messaging.McuEndpoint.impl.build_response_header z rs ep rpc req stamp st enc =
        ok (r, { ep with issuer := ui }) ∧
      ∃ ir, uuid.issuer.UuidIssuer.impl.issue_next ep.issuer stamp.1 stamp.2 = ok (ir, ui) ∧
        match ir with
        | .Err err => r = .Err (.Uuid err)
        | .Ok id =>
          ∃ rr, attributes.endpoint.UAttributesRef.impl.response_from_header id req rpc.method rpc.caller = ok rr ∧
            match rr with
            | .Err err => r = .Err (.Header err)
            | .Ok base => r = .Ok { base with commstatus := some st, encoding := enc } := by
  unfold messaging.McuEndpoint.impl.build_response_header
  rcases stamp with ⟨em, ent⟩
  dsimp only
  obtain ⟨⟨ir, ui⟩, hir, -⟩ := ok_of_spec (uuid_issuer_issue_next_refines ep.issuer log hs em ent)
  simp only [hir, bind_ok, uncurry_apply_pair]
  cases ir with
  | Err err =>
    exact ⟨.Err (.Uuid err), ui, rfl, .Err err, rfl, rfl⟩
  | Ok id =>
    obtain ⟨rr, hrr, -⟩ := response_from_header_spec id req rpc.method rpc.caller
    simp only [hrr, bind_ok]
    cases rr with
    | Err err =>
      exact ⟨.Err (.Header err), ui, rfl, .Ok id, rfl, .Err err, hrr, rfl⟩
    | Ok base =>
      exact ⟨.Ok { base with commstatus := some st, encoding := enc }, ui, rfl,
        .Ok id, rfl, .Ok base, hrr, rfl⟩

theorem mcu_endpoint_reply_ok_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (rpc : messaging.RpcServer) (req : frame.RxHeader)
    (stamp : time.EpochMs × time.Entropy62) (bytes : Slice U8) :
    ∃ r ep',
      messaging.McuEndpoint.impl.reply_ok z rs ep rpc req stamp bytes = ok (r, ep') ∧
      ∃ hr ep1,
        messaging.McuEndpoint.impl.build_response_header z rs ep rpc req stamp
          (codeOf .Ok) (some rpc.encoding) = ok (hr, ep1) ∧
        match hr with
        | .Err err => r = .Err err ∧ ep' = ep1
        | .Ok ur =>
          ∃ b', messaging.McuEndpoint.impl.send_frame_writer z rs
              loan.SliceWriter.Insts.Up_coreLoanLoanWriter ep1 rpc.resp_route ur
              (Slice.len bytes) rpc.format bytes = ok (r, ep', b') := by
  unfold messaging.McuEndpoint.impl.reply_ok
  obtain ⟨hr, ui, hbh, -⟩ :=
    mcu_endpoint_build_response_header_spec z rs ep log hs rpc req stamp (codeOf .Ok) (some rpc.encoding)
  simp only [from_code_eq, hbh, bind_ok, uncurry_apply_pair]
  cases hr with
  | Err err =>
    exact ⟨.Err err, { ep with issuer := ui }, rfl, .Err err, { ep with issuer := ui }, rfl, rfl, rfl⟩
  | Ok ur =>
    have hsw : ∀ w s, ∃ out w' s',
        loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write w s = ok (out, w', s') := fun w s => by
      obtain ⟨r, out, hw, -⟩ := slice_writer_spec w s
      exact ⟨r, w, out, hw⟩
    obtain ⟨r, t', b', hsf, -⟩ :=
      mcu_endpoint_send_frame_writer_spec z hz rs hrs loan.SliceWriter.Insts.Up_coreLoanLoanWriter
        hsw { ep with issuer := ui } rpc.resp_route ur (Slice.len bytes) rpc.format bytes
        (slice_writer_format_spec bytes)
    exact ⟨r, { ep with transport := t', issuer := ui }, by simp [hsf, uncurry_apply_pair],
      .Ok ur, { ep with issuer := ui }, rfl, b', hsf⟩

theorem mcu_endpoint_reply_status_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (rpc : messaging.RpcServer) (req : frame.RxHeader)
    (stamp : time.EpochMs × time.Entropy62) (st : status.UStatusCode) :
    ∃ r ep',
      messaging.McuEndpoint.impl.reply_status z rs ep rpc req stamp st = ok (r, ep') ∧
      ∃ hr ep1,
        messaging.McuEndpoint.impl.build_response_header z rs ep rpc req stamp st none = ok (hr, ep1) ∧
        match hr with
        | .Err err => r = .Err err ∧ ep' = ep1
        | .Ok ur =>
          messaging.McuEndpoint.impl.send_frame_empty z rs ep1 rpc.resp_route ur rpc.format =
            ok (r, ep') := by
  unfold messaging.McuEndpoint.impl.reply_status
  obtain ⟨hr, ui, hbh, -⟩ :=
    mcu_endpoint_build_response_header_spec z rs ep log hs rpc req stamp st none
  simp only [hbh, bind_ok, uncurry_apply_pair]
  cases hr with
  | Err err =>
    exact ⟨.Err err, { ep with issuer := ui }, rfl, .Err err, { ep with issuer := ui }, rfl, rfl, rfl⟩
  | Ok ur =>
    obtain ⟨r, t', hsf, -⟩ :=
      mcu_endpoint_send_frame_empty_spec z hz rs hrs { ep with issuer := ui } rpc.resp_route ur rpc.format
    exact ⟨r, { ep with transport := t', issuer := ui }, hsf,
      .Ok ur, { ep with issuer := ui }, rfl, hsf⟩

theorem mcu_endpoint_call_bytes_spec {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit T) (hrs : RefSubmitTotal rs)
    (ep : messaging.McuEndpoint T N M) (log : History) (hs : Represents ep.issuer log)
    (rpc : messaging.RpcClient) (stamp : time.EpochMs × time.Entropy62) (bytes : Slice U8) :
    ∃ r ep',
      messaging.McuEndpoint.impl.call_bytes z rs ep rpc stamp bytes = ok (r, ep') ∧
      ∃ ir ui, uuid.issuer.UuidIssuer.impl.issue_next ep.issuer stamp.1 stamp.2 = ok (ir, ui) ∧
        match ir with
        | .Err err => r = .Err (.Uuid err) ∧ ep' = { ep with issuer := ui }
        | .Ok id =>
          ∃ qr, attributes.endpoint.UAttributesRef.impl.request_typed id rpc.caller rpc.method rpc.default_ttl = ok qr ∧
            match qr with
            | .Err err => r = .Err (.Header err) ∧ ep' = { ep with issuer := ui }
            | .Ok base =>
              ∃ prioI sr b',
                attributes.kind.UPriority.impl.to_i32 (rpcToPriority rpc.default_priority) = ok prioI ∧
                messaging.McuEndpoint.impl.send_frame_writer z rs
                  loan.SliceWriter.Insts.Up_coreLoanLoanWriter { ep with issuer := ui }
                  rpc.req_route { base with priority := prioI, encoding := some rpc.encoding }
                  (Slice.len bytes) rpc.format bytes = ok (sr, ep', b') ∧
                r = match sr with | .Ok _ => .Ok id | .Err err => .Err err := by
  unfold messaging.McuEndpoint.impl.call_bytes
  rcases stamp with ⟨em, ent⟩
  dsimp only
  obtain ⟨⟨ir, ui⟩, hir, -⟩ := ok_of_spec (uuid_issuer_issue_next_refines ep.issuer log hs em ent)
  simp only [hir, bind_ok, uncurry_apply_pair]
  cases ir with
  | Err err =>
    exact ⟨.Err (.Uuid err), { ep with issuer := ui }, rfl, .Err err, ui, rfl, rfl, rfl⟩
  | Ok id =>
    obtain ⟨_, _, qr, hqr, -⟩ := request_header_new_spec id rpc.caller rpc.method rpc.default_ttl
    simp only [hqr, bind_ok]
    cases qr with
    | Err err =>
      exact ⟨.Err (.Header err), { ep with issuer := ui }, rfl, .Ok id, ui, rfl, .Err err, hqr, rfl, rfl⟩
    | Ok base =>
      obtain ⟨prioI, _, hpi, -, -⟩ :=
        with_priority_spec base (rpcToPriority rpc.default_priority)
      have hsw : ∀ w s, ∃ out w' s',
          loan.SliceWriter.Insts.Up_coreLoanLoanWriter.write w s = ok (out, w', s') := fun w s => by
        obtain ⟨r, out, hw, -⟩ := slice_writer_spec w s
        exact ⟨r, w, out, hw⟩
      obtain ⟨sr, t', b', hsf, -⟩ :=
        mcu_endpoint_send_frame_writer_spec z hz rs hrs loan.SliceWriter.Insts.Up_coreLoanLoanWriter
          hsw { ep with issuer := ui } rpc.req_route
          { base with priority := prioI, encoding := some rpc.encoding }
          (Slice.len bytes) rpc.format bytes (slice_writer_format_spec bytes)
      cases sr with
      | Ok _ =>
        exact ⟨.Ok id, { ep with transport := t', issuer := ui },
          by simp [rpc_priority_to_priority_spec, hpi, hsf, uncurry_apply_pair],
          .Ok id, ui, rfl, .Ok base, hqr, prioI, .Ok (), b', hpi, hsf, rfl⟩
      | Err err =>
        exact ⟨.Err err, { ep with transport := t', issuer := ui },
          by simp [rpc_priority_to_priority_spec, hpi, hsf, uncurry_apply_pair],
          .Ok id, ui, rfl, .Ok base, hqr, prioI, .Err err, b', hpi, hsf, rfl⟩

end UpCoreTransport
