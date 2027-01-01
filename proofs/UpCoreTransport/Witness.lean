-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.NonVacuity

/-!
# Non-vacuity witnesses for `up-core`

This is the slice's witness module. It imports the witnesses of the earlier modules and adds one per
headline of `frame`, `lease`, `wire`, `transport`, and `loopback`: each proof term is the headline
applied to concrete values, with every premise discharged on them.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Transport

namespace UpCoreTransport.Witness
open UpCoreStatusHex UpCoreAttributes UpCoreTransport UpCoreTransport.NonVacuity
open loopback.Loopback.Insts
open UpCoreUri.Witness (bsHost)

/-- A header without text, with an encoding. -/
def noText : attributes.header.UAttributesRef :=
  ownedView meta4.attributes
theorem noText_token : TokenFits 4#usize noText := by intro s hs; cases hs
theorem noText_trace : TraceFits 4#usize noText := by intro s hs; cases hs
theorem short : ∀ n ∈ (some 4#usize : Option Usize), n.val ≤ 4294967295 := by
  intro n hn; cases hn; decide

/-- A `WireCodec` decoding `UAttributes 4 4` via `empty_raw`. -/
def attrCodec : wire.WireCodec Unit (attributes.owned.UAttributes 4#usize 4#usize) where
  wire_format _ := ok 3#u16
  encode _ _ out := ok (.Ok 0#usize, out)
  decode_into _ _ _ := ok (.Ok (), meta4.attributes)

/-- An `Rx::recv` visitor that accepts any message with `Ok ()`. -/
def okVisitor : core.ops.function.FnOnce Unit attributes.header.UMessage
    (core.result.Result Unit status.UStatusCode) where
  call_once _ _ := ok (.Ok ())

/-! ## `frame` witnesses -/

theorem wire_format_clone_spec_w : type_of% (wire_format_clone_spec 3#u16) :=
  wire_format_clone_spec 3#u16

theorem path_clone_spec_w : type_of% (path_clone_spec .DirectTrustedSealed) :=
  path_clone_spec .DirectTrustedSealed

theorem direction_clone_spec_w : type_of% (direction_clone_spec .SendOnly) :=
  direction_clone_spec .SendOnly

theorem sizing_clone_spec_w : type_of% (sizing_clone_spec .Fixed) :=
  sizing_clone_spec .Fixed

theorem setup_clone_spec_w : type_of% (setup_clone_spec setup) :=
  setup_clone_spec setup

theorem origin_clone_spec_w : type_of% (origin_clone_spec 1#u32) :=
  origin_clone_spec 1#u32

theorem handle_clone_spec_w : type_of% (handle_clone_spec route) :=
  handle_clone_spec route

theorem mark_clone_spec_w : type_of% (mark_clone_spec 5#u64) :=
  mark_clone_spec 5#u64

theorem frame_meta_ref_clone_spec_w : type_of% (frame_meta_ref_clone_spec meta4Ref) :=
  frame_meta_ref_clone_spec meta4Ref

theorem tx_route_clone_spec_w : type_of% (tx_route_clone_spec route) :=
  tx_route_clone_spec route

theorem rx_route_clone_spec_w : type_of% (rx_route_clone_spec route) :=
  rx_route_clone_spec route

theorem bidi_route_clone_spec_w : type_of% (bidi_route_clone_spec route) :=
  bidi_route_clone_spec route

theorem route_spec_clone_spec_w : type_of% (route_spec_clone_spec routeSpec) :=
  route_spec_clone_spec routeSpec

theorem wire_format_eq_spec_w : type_of% (wire_format_eq_spec 3#u16 4#u16) :=
  wire_format_eq_spec 3#u16 4#u16

theorem frame_eq_spec_w : type_of% (frame_eq_spec meta4 meta4) :=
  frame_eq_spec meta4 meta4

theorem origin_eq_eq_w : type_of% (origin_eq_eq 1#u32 2#u32) :=
  origin_eq_eq 1#u32 2#u32

theorem route_handle_eq_eq_w : type_of% (route_handle_eq_eq route route) :=
  route_handle_eq_eq route route

theorem checked_len_spec_w : type_of% (checked_len_spec (some 4#usize) none) :=
  checked_len_spec (some 4#usize) none

theorem is_route_align_spec_w : type_of% (is_route_align_spec 64#u32) :=
  is_route_align_spec 64#u32

theorem check_attributes_len_spec_w : type_of% (check_attributes_len_spec meta4.attributes (some 4#usize) 3#u16) :=
  check_attributes_len_spec meta4.attributes (some 4#usize) 3#u16

theorem validate_for_send_spec_w : type_of% (validate_for_send_spec meta4) :=
  validate_for_send_spec meta4

theorem for_len_iff_bodyValid_w : type_of% (for_len_iff_bodyValid 4#usize 4#usize noText (some 4#usize) 3#u16 noText_token noText_trace short) :=
  for_len_iff_bodyValid 4#usize 4#usize noText (some 4#usize) 3#u16 noText_token noText_trace short

theorem from_attributes_iff_bodyValid_w : type_of% (from_attributes_iff_bodyValid meta4.attributes (some 4#usize) 3#u16 short) :=
  from_attributes_iff_bodyValid meta4.attributes (some 4#usize) 3#u16 short

theorem describe_spec_w : type_of% (describe_spec 4#usize 4#usize noText (some body4) 3#u16) :=
  describe_spec 4#usize 4#usize noText (some body4) 3#u16

theorem record_written_refines_w : type_of% (record_written_refines meta4 .Bounded (some 2#u32) meta4_wf) :=
  record_written_refines meta4 .Bounded (some 2#u32) meta4_wf

theorem frame_attributes_spec_w : type_of% (frame_attributes_spec meta4) :=
  frame_attributes_spec meta4

theorem frame_payload_len_spec_w : type_of% (frame_payload_len_spec meta4) :=
  frame_payload_len_spec meta4

theorem frame_wire_format_spec_w : type_of% (frame_wire_format_spec meta4) :=
  frame_wire_format_spec meta4

theorem describes_spec_w : type_of% (describes_spec meta4 (some body4)) :=
  describes_spec meta4 (some body4)

theorem frame_empty_const_spec_w : type_of% (frame_empty_const_spec 4#usize 4#usize) :=
  frame_empty_const_spec 4#usize 4#usize

theorem frame_ref_describe_spec_w : type_of% (frame_ref_describe_spec noText (some body4) 3#u16) :=
  frame_ref_describe_spec noText (some body4) 3#u16

theorem frame_ref_describes_spec_w : type_of% (frame_ref_describes_spec meta4Ref (some body4)) :=
  frame_ref_describes_spec meta4Ref (some body4)

theorem frame_ref_validate_for_send_spec_w : type_of% (frame_ref_validate_for_send_spec meta4Ref) :=
  frame_ref_validate_for_send_spec meta4Ref

theorem frame_ref_eq_spec_w : type_of% (frame_ref_eq_spec meta4Ref meta4Ref) :=
  frame_ref_eq_spec meta4Ref meta4Ref

theorem frame_init_validated_spec_w : type_of% (frame_init_validated_spec meta4 noText (some 4#usize) 3#u16) :=
  frame_init_validated_spec meta4 noText (some 4#usize) 3#u16

theorem frame_copy_from_meta_ref_spec_w : type_of% (frame_copy_from_meta_ref_spec meta4 meta4Ref) :=
  frame_copy_from_meta_ref_spec meta4 meta4Ref

theorem frame_copy_from_profile_spec_w : type_of% (frame_copy_from_profile_spec meta4 meta4) :=
  frame_copy_from_profile_spec meta4 meta4

theorem frame_write_slot_ref_spec_w : type_of% (frame_write_slot_ref_spec meta4Ref (emptyFrame 4#usize 4#usize) false meta4Ref_token meta4Ref_trace) :=
  frame_write_slot_ref_spec meta4Ref (emptyFrame 4#usize 4#usize) false meta4Ref_token meta4Ref_trace

theorem umessage_to_frame_meta_ref_spec_w : type_of% (umessage_to_frame_meta_ref_spec msg4 3#u16) :=
  umessage_to_frame_meta_ref_spec msg4 3#u16

theorem route_spec_new_spec_w : type_of% (route_spec_new_spec UpCoreAttributes.NonVacuity.topicUri none 3#u16) :=
  route_spec_new_spec UpCoreAttributes.NonVacuity.topicUri none 3#u16

theorem route_spec_as_frame_meta_ref_spec_w : type_of% (route_spec_as_frame_meta_ref_spec routeSpec) :=
  route_spec_as_frame_meta_ref_spec routeSpec

theorem rx_header_empty_spec_w : type_of% rx_header_empty_spec := rx_header_empty_spec

theorem rx_header_from_meta_ref_spec_w : type_of% (rx_header_from_meta_ref_spec meta4Ref) :=
  rx_header_from_meta_ref_spec meta4Ref

theorem rx_header_from_meta_spec_w : type_of% (rx_header_from_meta_spec meta4) :=
  rx_header_from_meta_spec meta4

def sampleRxHeader : frame.RxHeader :=
  { id := UpCoreUuid.Witness.idA, request_id := UpCoreUuid.Witness.idA, priority := 0#i32,
    ttl := 1000#u32, permission_level := 0#u32, commstatus := codeOf .Ok, payload_len := 4#u32,
    encoding := 1#u16, format := 3#u16, kind := some .Publish,
    flags := rxFlags true false false false true true }

theorem rx_header_clone_spec_w : type_of% (rx_header_clone_spec sampleRxHeader) :=
  rx_header_clone_spec sampleRxHeader

theorem rx_header_expiry_status_at_spec_w : type_of% (rx_header_expiry_status_at_spec sampleRxHeader 1000#u64) :=
  rx_header_expiry_status_at_spec sampleRxHeader 1000#u64

theorem rx_header_is_expired_at_spec_w : type_of% (rx_header_is_expired_at_spec sampleRxHeader 1000#u64) :=
  rx_header_is_expired_at_spec sampleRxHeader 1000#u64

theorem rx_header_remaining_ttl_at_spec_w : type_of% (rx_header_remaining_ttl_at_spec sampleRxHeader 1000#u64) :=
  rx_header_remaining_ttl_at_spec sampleRxHeader 1000#u64

theorem frame_decode_attributes_into_spec_w :
    type_of% (frame_decode_attributes_into_spec attrCodec meta4 () body4 (some 4#usize)
      ⟨.Ok (), meta4.attributes, rfl⟩ ⟨3#u16, rfl⟩) :=
  frame_decode_attributes_into_spec attrCodec meta4 () body4 (some 4#usize)
    ⟨.Ok (), meta4.attributes, rfl⟩ ⟨3#u16, rfl⟩

theorem allows_send_spec_w : type_of% (allows_send_spec .SendOnly) :=
  allows_send_spec .SendOnly

theorem allows_receive_spec_w : type_of% (allows_receive_spec .SendOnly) :=
  allows_receive_spec .SendOnly

theorem admits_spec_w : type_of% (admits_spec .Bounded 8#u32 5#u32 specRoute attrs rfl bounded_route) :=
  admits_spec .Bounded 8#u32 5#u32 specRoute attrs rfl bounded_route

theorem fixed_request_48 (len : U32) :
    frame.PayloadSizing.impl.admits .Fixed (some 48#u32) (some len) =
      ok (ZeroCopy.exactSize { specRoute with fixed := true, maxBytes := 64 }
        (slotFor { specRoute with fixed := true, maxBytes := 64 } attrs 48 (some len.val))) :=
  fixed_request_spec 48#u32 len { specRoute with fixed := true, maxBytes := 64 }
    attrs (by decide) rfl

theorem setup_new_spec_w : type_of% (setup_new_spec .DirectTrustedSealed .SendOnly 64#u32 1500#u32) :=
  setup_new_spec .DirectTrustedSealed .SendOnly 64#u32 1500#u32

theorem with_max_metadata_len_spec_w : type_of% (with_max_metadata_len_spec setup 9#u32) :=
  with_max_metadata_len_spec setup 9#u32

theorem with_sizing_spec_w : type_of% (with_sizing_spec setup .Fixed) :=
  with_sizing_spec setup .Fixed

theorem setup_path_spec_w : type_of% (setup_path_spec setup) :=
  setup_path_spec setup

theorem setup_direction_spec_w : type_of% (setup_direction_spec setup) :=
  setup_direction_spec setup

theorem setup_align_spec_w : type_of% (setup_align_spec setup) :=
  setup_align_spec setup

theorem setup_max_payload_len_spec_w : type_of% (setup_max_payload_len_spec setup) :=
  setup_max_payload_len_spec setup

theorem setup_max_metadata_len_spec_w : type_of% (setup_max_metadata_len_spec setup) :=
  setup_max_metadata_len_spec setup

theorem setup_sizing_spec_w : type_of% (setup_sizing_spec setup) :=
  setup_sizing_spec setup

theorem handle_new_spec_w : type_of% (handle_new_spec 1#u32 2#u32 3#u32) :=
  handle_new_spec 1#u32 2#u32 3#u32

theorem handle_origin_spec_w : type_of% (handle_origin_spec route) :=
  handle_origin_spec route

theorem handle_index_spec_w : type_of% (handle_index_spec route) :=
  handle_index_spec route

theorem handle_generation_spec_w : type_of% (handle_generation_spec route) :=
  handle_generation_spec route

theorem tx_route_from_setup_spec_w : type_of% (tx_route_from_setup_spec route setup) :=
  tx_route_from_setup_spec route setup

theorem rx_route_from_setup_spec_w : type_of% (rx_route_from_setup_spec route setup) :=
  rx_route_from_setup_spec route setup

theorem bidi_route_from_setup_spec_w : type_of% (bidi_route_from_setup_spec route setup) :=
  bidi_route_from_setup_spec route setup

theorem loan_access_class_clone_spec_w : type_of% (loan_access_class_clone_spec .Held) :=
  loan_access_class_clone_spec .Held

def sampleEvidence : frame.LeaseEvidence :=
  { payload_base := 0#usize, payload_align := 64#u32, extent := 8#u32, initialized_len := 4#u32,
    generation := 0#u64, access_class := .Held }

theorem lease_evidence_clone_spec_w : type_of% (lease_evidence_clone_spec sampleEvidence) :=
  lease_evidence_clone_spec sampleEvidence

theorem drain_profile_clone_spec_w : type_of% (drain_profile_clone_spec .CommitOrdered) :=
  drain_profile_clone_spec .CommitOrdered

theorem admission_path_loan_access_class_spec_w :
    type_of% (admission_path_loan_access_class_spec .SnapshotUntrustedWriter) :=
  admission_path_loan_access_class_spec .SnapshotUntrustedWriter

theorem route_setup_loan_access_class_spec_w :
    type_of% (route_setup_loan_access_class_spec setup) :=
  route_setup_loan_access_class_spec setup

theorem lease_evidence_is_valid_spec_w : type_of% (lease_evidence_is_valid_spec sampleEvidence) :=
  lease_evidence_is_valid_spec sampleEvidence

/-! ## `lease` witnesses -/

theorem lease_state_clone_spec_w : type_of% (lease_state_clone_spec .Ready) :=
  lease_state_clone_spec .Ready

theorem cell_clone_spec_w : type_of% (cell_clone_spec freshCell) :=
  cell_clone_spec freshCell

theorem lease_state_eq_eq_w : type_of% (lease_state_eq_eq .Free .Ready) :=
  lease_state_eq_eq .Free .Ready

theorem refused_eq_w : type_of% refused_eq := refused_eq

theorem normalize_refusal_spec_w : type_of% (normalize_refusal_spec (codeOf .Ok)) :=
  normalize_refusal_spec (codeOf .Ok)

theorem lease_error_new_spec_w : type_of% (lease_error_new_spec (codeOf .Ok) (some tx)) :=
  lease_error_new_spec (codeOf .Ok) (some tx)

theorem lease_error_consumed_spec_w : type_of% (lease_error_consumed_spec lease.TxReservation (codeOf .Internal)) :=
  lease_error_consumed_spec lease.TxReservation (codeOf .Internal)

theorem lease_error_returned_spec_w : type_of% (lease_error_returned_spec (codeOf .FailedPrecondition) tx) :=
  lease_error_returned_spec (codeOf .FailedPrecondition) tx

theorem commit_exposure_clone_spec_w : type_of% (commit_exposure_clone_spec .Uncertain) :=
  commit_exposure_clone_spec .Uncertain

theorem release_outcome_clone_spec_w : type_of% (release_outcome_clone_spec .SharedRelinquished) :=
  release_outcome_clone_spec .SharedRelinquished

theorem lease_error_uncertain_spec_w :
    type_of% (lease_error_uncertain_spec lease.TxReservation (codeOf .Unavailable)) :=
  lease_error_uncertain_spec lease.TxReservation (codeOf .Unavailable)

theorem lease_error_exposure_spec_w :
    type_of% (lease_error_exposure_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))) :=
  lease_error_exposure_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))

theorem lease_error_is_uncertain_spec_w :
    type_of% (lease_error_is_uncertain_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))) :=
  lease_error_is_uncertain_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))

def sampleSettledUncertain : lease.SettledCommitError :=
  settledUncertain (codeOf .Unavailable)

theorem settled_commit_error_clone_spec_w :
    type_of% (settled_commit_error_clone_spec sampleSettledUncertain) :=
  settled_commit_error_clone_spec sampleSettledUncertain

theorem settled_commit_error_new_spec_w :
    type_of% (settled_commit_error_new_spec (codeOf .Unavailable) .Uncertain) :=
  settled_commit_error_new_spec (codeOf .Unavailable) .Uncertain

theorem settled_commit_error_from_nonzero_spec_w :
    type_of% (settled_commit_error_from_nonzero_spec sampleSettledUncertain.status .Uncertain) :=
  settled_commit_error_from_nonzero_spec sampleSettledUncertain.status .Uncertain

theorem settled_commit_error_not_exposed_spec_w :
    type_of% (settled_commit_error_not_exposed_spec (codeOf .Unavailable)) :=
  settled_commit_error_not_exposed_spec (codeOf .Unavailable)

theorem settled_commit_error_uncertain_spec_w :
    type_of% (settled_commit_error_uncertain_spec (codeOf .Unavailable)) :=
  settled_commit_error_uncertain_spec (codeOf .Unavailable)

theorem settled_commit_error_status_spec_w :
    type_of% (settled_commit_error_status_spec sampleSettledUncertain) :=
  settled_commit_error_status_spec sampleSettledUncertain

theorem settled_commit_error_nonzero_status_spec_w :
    type_of% (settled_commit_error_nonzero_status_spec sampleSettledUncertain) :=
  settled_commit_error_nonzero_status_spec sampleSettledUncertain

theorem settled_commit_error_raw_status_for_diagnostics_spec_w :
    type_of% (settled_commit_error_raw_status_for_diagnostics_spec sampleSettledUncertain) :=
  settled_commit_error_raw_status_for_diagnostics_spec sampleSettledUncertain

theorem settled_commit_error_exposure_spec_w :
    type_of% (settled_commit_error_exposure_spec sampleSettledUncertain) :=
  settled_commit_error_exposure_spec sampleSettledUncertain

theorem settled_commit_error_is_uncertain_spec_w :
    type_of% (settled_commit_error_is_uncertain_spec sampleSettledUncertain) :=
  settled_commit_error_is_uncertain_spec sampleSettledUncertain

theorem settled_commit_error_is_safe_to_retry_spec_w :
    type_of% (settled_commit_error_is_safe_to_retry_spec sampleSettledUncertain) :=
  settled_commit_error_is_safe_to_retry_spec sampleSettledUncertain

theorem uncertain_never_safe_to_retry_w :
    type_of% (uncertain_never_safe_to_retry sampleSettledUncertain rfl) :=
  uncertain_never_safe_to_retry sampleSettledUncertain rfl

theorem settled_commit_error_fault_class_spec_w :
    type_of% (settled_commit_error_fault_class_spec sampleSettledUncertain) :=
  settled_commit_error_fault_class_spec sampleSettledUncertain

theorem status_from_settled_commit_error_spec_w :
    type_of% (status_from_settled_commit_error_spec sampleSettledUncertain) :=
  status_from_settled_commit_error_spec sampleSettledUncertain

theorem lease_error_settled_spec_w :
    type_of% (lease_error_settled_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))) :=
  lease_error_settled_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))

theorem lease_error_into_settled_spec_w :
    type_of% (lease_error_into_settled_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))) :=
  lease_error_into_settled_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))

theorem settled_from_lease_error_spec_w :
    type_of% (settled_from_lease_error_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))) :=
  settled_from_lease_error_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))

theorem unknown_not_retryable_w : type_of% unknown_not_retryable := unknown_not_retryable

theorem nonzero_unknown_not_retryable_w : type_of% nonzero_unknown_not_retryable :=
  nonzero_unknown_not_retryable

theorem uncertain_accessors_never_retryable_w :
    type_of% (uncertain_accessors_never_retryable sampleSettledUncertain rfl
      (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable)) rfl) :=
  uncertain_accessors_never_retryable sampleSettledUncertain rfl
    (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable)) rfl

theorem loaned_spec_w : type_of% (loaned_spec (tableIn .Loaned) loan) :=
  loaned_spec (tableIn .Loaned) loan

theorem lease_error_status_spec_w : type_of% (lease_error_status_spec (rejectTx 2#u32 tx)) :=
  lease_error_status_spec (rejectTx 2#u32 tx)

theorem lease_error_token_spec_w : type_of% (lease_error_token_spec (rejectTx 2#u32 tx)) :=
  lease_error_token_spec (rejectTx 2#u32 tx)

theorem lease_error_into_token_spec_w : type_of% (lease_error_into_token_spec (rejectRx 2#u32 loan)) :=
  lease_error_into_token_spec (rejectRx 2#u32 loan)

theorem lease_error_from_spec_w :
    type_of% (lease_error_from_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))) :=
  lease_error_from_spec (leaseUncertain (T := lease.TxReservation) (codeOf .Unavailable))

theorem recycled_spec_w : type_of% (recycled_spec (cellIn .Loaned)) :=
  recycled_spec (cellIn .Loaned)

theorem ready_sequence_spec_w : type_of% (ready_sequence_spec (cellIn .Ready) route 5#u64) :=
  ready_sequence_spec (cellIn .Ready) route 5#u64

theorem reject_tx_spec_w : type_of% (reject_tx_spec 2#u32 tx) :=
  reject_tx_spec 2#u32 tx

theorem reject_rx_spec_w : type_of% (reject_rx_spec 2#u32 loan) :=
  reject_rx_spec 2#u32 loan

theorem tx_issue_spec_w : type_of% (tx_issue_spec 1#u32 0#u32 0#u64 4#u32) :=
  tx_issue_spec 1#u32 0#u32 0#u64 4#u32

theorem tx_origin_spec_w : type_of% (tx_origin_spec tx) :=
  tx_origin_spec tx

theorem tx_slot_spec_w : type_of% (tx_slot_spec tx) :=
  tx_slot_spec tx

theorem tx_generation_spec_w : type_of% (tx_generation_spec tx) :=
  tx_generation_spec tx

theorem tx_capacity_spec_w : type_of% (tx_capacity_spec tx) :=
  tx_capacity_spec tx

theorem rx_issue_spec_w : type_of% (rx_issue_spec 1#u32 0#u32 0#u64) :=
  rx_issue_spec 1#u32 0#u32 0#u64

theorem rx_origin_spec_w : type_of% (rx_origin_spec loan) :=
  rx_origin_spec loan

theorem rx_slot_spec_w : type_of% (rx_slot_spec loan) :=
  rx_slot_spec loan

theorem rx_generation_spec_w : type_of% (rx_generation_spec loan) :=
  rx_generation_spec loan

theorem new_refines_initial_w : type_of% (new_refines_initial 2#usize 1#u32 specHandle rfl rfl) :=
  new_refines_initial 2#usize 1#u32 specHandle rfl rfl

theorem state_refines_w : type_of% (state_refines rel_free 0#usize) :=
  state_refines rel_free 0#usize

theorem table_origin_spec_w : type_of% (table_origin_spec (tableIn .Free)) :=
  table_origin_spec (tableIn .Free)

theorem drain_mark_spec_w : type_of% (drain_mark_spec (tableIn .Free)) :=
  drain_mark_spec (tableIn .Free)

theorem free_slots_refines_w : type_of% (free_slots_refines rel_free (bound _ _)) :=
  free_slots_refines rel_free (bound _ _)

theorem reserve_refines_grant_w : type_of% (reserve_refines_grant rel_free (bound _ _) rfl (by decide) route 4#u32 (by decide) attrs) :=
  reserve_refines_grant rel_free (bound _ _) rfl (by decide) route 4#u32 (by decide) attrs

theorem reserved_refines_lookup_w : type_of% (reserved_refines_lookup (rel_reserved false) (bound _ _) tx rfl) :=
  reserved_refines_lookup (rel_reserved false) (bound _ _) tx rfl

theorem commit_refines_record_w : type_of% (commit_refines_record (tableIn .Reserved) tx 5#u32 tx_live { specSlot with extent := 4 } rfl rfl rfl) :=
  commit_refines_record (tableIn .Reserved) tx 5#u32 tx_live { specSlot with extent := 4 } rfl rfl rfl

theorem abort_refines_giveBack_w : type_of% (abort_refines_giveBack (rel_reserved false) (bound _ _) tx rfl) :=
  abort_refines_giveBack (rel_reserved false) (bound _ _) tx rfl

theorem take_ready_refines_takeNext_w : type_of% (take_ready_refines_takeNext (tableIn .Ready) route 5#u64 (by decide) specHandle port 0 rfl rfl rfl rfl queue_rel) :=
  take_ready_refines_takeNext (tableIn .Ready) route 5#u64 (by decide) specHandle port 0 rfl rfl rfl rfl queue_rel

theorem ready_len_spec_w : type_of% (ready_len_spec (tableIn .Loaned) loan) :=
  ready_len_spec (tableIn .Loaned) loan

theorem unloan_spec_w : type_of% (unloan_spec (tableIn .Loaned) loan) :=
  unloan_spec (tableIn .Loaned) loan

theorem release_refines_reclaim_w : type_of% (release_refines_reclaim rel_loaned loan loan_live {} rfl) :=
  release_refines_reclaim rel_loaned loan loan_live {} rfl

theorem discard_spec_w : type_of% (discard_spec (tableIn .Ready) 0#u32 route) :=
  discard_spec (tableIn .Ready) 0#u32 route

theorem first_free_spec_w : type_of% (first_free_spec (tableIn .Free)) :=
  first_free_spec (tableIn .Free)

theorem live_tx_eq_w : type_of% (live_tx_eq (tableIn .Reserved) tx) :=
  live_tx_eq (tableIn .Reserved) tx

theorem live_eq_w : type_of% (live_eq (tableIn .Reserved) true 1#u32 0#u32 0#u64 .Reserved) :=
  live_eq (tableIn .Reserved) true 1#u32 0#u32 0#u64 .Reserved

theorem store_spec_w : type_of% (store_spec (tableIn .Free) 1#u32 (cellIn .Ready)) :=
  store_spec (tableIn .Free) 1#u32 (cellIn .Ready)

theorem oldest_ready_spec_w : type_of% (oldest_ready_spec (tableIn .Ready) route 5#u64) :=
  oldest_ready_spec (tableIn .Ready) route 5#u64

theorem lease_clear_all_spec_w : type_of% (lease_clear_all_spec (tableIn .Ready)) :=
  lease_clear_all_spec (tableIn .Ready)

theorem lease_empty_const_spec_w : type_of% (lease_empty_const_spec 2#usize) :=
  lease_empty_const_spec 2#usize

theorem lease_is_pristine_spec_w : type_of% (lease_is_pristine_spec (tableIn .Free)) :=
  lease_is_pristine_spec (tableIn .Free)

theorem lease_bind_origin_pristine_spec_w :
    type_of% (lease_bind_origin_pristine_spec (tableIn .Free) 1#u32) :=
  lease_bind_origin_pristine_spec (tableIn .Free) 1#u32

/-! ## `wire` and `transport` witnesses -/

theorem copy_into_spec_w : type_of% (copy_into_spec body4 0#usize body4) :=
  copy_into_spec body4 0#usize body4

theorem zero_tail_spec_w : type_of% (zero_tail_spec body4 2#usize) :=
  zero_tail_spec body4 2#usize

theorem wire_fail_closed_spec_w : type_of% (wire_fail_closed_spec (codeOf .Ok)) :=
  wire_fail_closed_spec (codeOf .Ok)

theorem no_envelope_clone_spec_w : type_of% (no_envelope_clone_spec ()) :=
  no_envelope_clone_spec ()

theorem no_envelope_eq_spec_w : type_of% (no_envelope_eq_spec () ()) :=
  no_envelope_eq_spec () ()

theorem no_envelope_ne_spec_w : type_of% (no_envelope_ne_spec () ()) :=
  no_envelope_ne_spec () ()

theorem no_envelope_header_len_spec_w : type_of% (no_envelope_header_len_spec ()) :=
  no_envelope_header_len_spec ()

theorem no_envelope_trailer_len_spec_w : type_of% (no_envelope_trailer_len_spec ()) :=
  no_envelope_trailer_len_spec ()

theorem no_envelope_verify_spec_w : type_of% (no_envelope_verify_spec () body4) :=
  no_envelope_verify_spec () body4

theorem no_envelope_seal_spec_w : type_of% (no_envelope_seal_spec () body4 body4 body4) :=
  no_envelope_seal_spec () body4 body4 body4

theorem encode_framed_no_envelope_spec_w :
    type_of% (encode_framed_no_envelope_spec byteCodec () 0x5A#u8 wireBuf4 byteCodec_pair_total) :=
  encode_framed_no_envelope_spec byteCodec () 0x5A#u8 wireBuf4 byteCodec_pair_total

theorem decode_framed_no_envelope_spec_w :
    type_of% (decode_framed_no_envelope_spec byteCodec () bsHost 0#u8 byteCodec_pair_total) :=
  decode_framed_no_envelope_spec byteCodec () bsHost 0#u8 byteCodec_pair_total

theorem encode_framed_tagged_spec_w :
    type_of% (encode_framed_spec byteCodec taggedEnvelope () () 0x5A#u8 wireBuf4 taggedPair_total) :=
  encode_framed_spec byteCodec taggedEnvelope () () 0x5A#u8 wireBuf4 taggedPair_total

theorem decode_framed_tagged_spec_w :
    type_of% (decode_framed_spec byteCodec taggedEnvelope () () wireBuf4 0#u8 taggedPair_total) :=
  decode_framed_spec byteCodec taggedEnvelope () () wireBuf4 0#u8 taggedPair_total

theorem actual_framed_envelope_roundtrip_w : type_of% actual_framed_envelope_roundtrip :=
  actual_framed_envelope_roundtrip

theorem transport_fail_closed_spec_w : type_of% (transport_fail_closed_spec (codeOf .Ok)) :=
  transport_fail_closed_spec (codeOf .Ok)

theorem checked_commit_len_spec_w : type_of% (checked_commit_len_spec (some 4#u32) (.Ok 4#usize)) :=
  checked_commit_len_spec (some 4#u32) (.Ok 4#usize)

theorem write_optional_payload_spec_w : type_of% (write_optional_payload_spec body4 (some body4)) :=
  write_optional_payload_spec body4 (some body4)

theorem tx_send_default_spec_w :
    type_of% (tx_send_default_spec (lbTx 2#usize 8#usize 4#usize 4#usize)
      (lb_tx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 (busIn .Free opened) route msg4 3#u16) :=
  tx_send_default_spec (lbTx 2#usize 8#usize 4#usize 4#usize)
    (lb_tx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 (busIn .Free opened) route msg4 3#u16

theorem rx_message_default_spec_w :
    type_of% (rx_message_default_spec (lbRx 2#usize 8#usize 4#usize 4#usize)
      (lb_rx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 (busIn .Loaned opened) loan) :=
  rx_message_default_spec (lbRx 2#usize 8#usize 4#usize 4#usize)
    (lb_rx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 (busIn .Loaned opened) loan

private theorem lb_rx_message_total (s : LB 2#usize 8#usize 4#usize 4#usize) (l : lease.RxLease) :
    ∃ rm, (lbRx 2#usize 8#usize 4#usize 4#usize).message s l = ok rm :=
  let ⟨r, h, _⟩ := rx_message_default_spec (lbRx 2#usize 8#usize 4#usize 4#usize)
    (lb_rx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 s l
  ⟨r, h⟩

theorem rx_recv_default_spec_w :
    type_of% (rx_recv_default_spec (lbRx 2#usize 8#usize 4#usize 4#usize)
      (lb_rx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 lb_rx_message_total
      okVisitor (busIn .Ready opened) route 5#u64 () (fun _ => ⟨.Ok (), rfl⟩)) :=
  rx_recv_default_spec (lbRx 2#usize 8#usize 4#usize 4#usize)
    (lb_rx_inst_spec 2#usize 8#usize 4#usize 4#usize).1 lb_rx_message_total
    okVisitor (busIn .Ready opened) route 5#u64 () (fun _ => ⟨.Ok (), rfl⟩)

/-! ## `loopback` and refinement witnesses -/

theorem address_ref_spec_w : type_of% (address_ref_spec openedRoute.source) :=
  address_ref_spec openedRoute.source

theorem valid_endpoints_spec_w : type_of% (valid_endpoints_spec UpCoreAttributes.NonVacuity.topicUri none) :=
  valid_endpoints_spec UpCoreAttributes.NonVacuity.topicUri none

theorem accepts_frame_ref_spec_w : type_of% (accepts_frame_ref_spec openedRoute meta4Ref) :=
  accepts_frame_ref_spec openedRoute meta4Ref

theorem check_send_route_spec_w : type_of% (check_send_route_spec (busIn .Free opened) route meta4Ref (some body4)) :=
  check_send_route_spec (busIn .Free opened) route meta4Ref (some body4)

theorem loopback_meta_cap_val_w : type_of% loopback_meta_cap_val := loopback_meta_cap_val

theorem encoded_meta_empty_eq_w : type_of% encoded_meta_empty_eq := encoded_meta_empty_eq

theorem encoded_meta_clear_spec_w : type_of% (encoded_meta_clear_spec emptyEncodedMeta) :=
  encoded_meta_clear_spec emptyEncodedMeta

theorem set_encoded_meta_spec_w : type_of% (set_encoded_meta_spec (busIn .Free opened) 0#usize (some body4)) :=
  set_encoded_meta_spec (busIn .Free opened) 0#usize (some body4)

theorem set_slot_access_spec_w : type_of% (set_slot_access_spec (busIn .Free opened) 0#usize .SourceAccess) :=
  set_slot_access_spec (busIn .Free opened) 0#usize .SourceAccess

theorem slot_base_addr_spec_w : type_of% (slot_base_addr_spec body4) :=
  slot_base_addr_spec body4

theorem slice_all_zero_spec_w : type_of% (slice_all_zero_spec body4 0#usize) :=
  slice_all_zero_spec body4 0#usize

theorem free_slot_is_wiped_spec_w : type_of% (free_slot_is_wiped_spec (busIn .Free opened) 0#usize) :=
  free_slot_is_wiped_spec (busIn .Free opened) 0#usize

theorem verify_free_slots_wiped_spec_w : type_of% (verify_free_slots_wiped_spec (busIn .Free opened)) :=
  verify_free_slots_wiped_spec (busIn .Free opened)

theorem verify_loan_tail_wiped_spec_w : type_of% (verify_loan_tail_wiped_spec (busIn .Loaned opened) loan) :=
  verify_loan_tail_wiped_spec (busIn .Loaned opened) loan

theorem loopback_new_spec_w : type_of% (loopback_new_spec 2#usize 8#usize 4#usize 4#usize 1#u32) :=
  loopback_new_spec 2#usize 8#usize 4#usize 4#usize 1#u32

theorem loopback_free_slots_spec_w : type_of% (loopback_free_slots_spec (busIn .Free opened)) :=
  loopback_free_slots_spec (busIn .Free opened)

theorem route_spec_w : type_of% (route_spec (busIn .Free opened) route) :=
  route_spec (busIn .Free opened) route

theorem admit_route_spec_w : type_of% (admit_route_spec (busIn .Free opened) routeSpec setup) :=
  admit_route_spec (busIn .Free opened) routeSpec setup

theorem first_closed_route_spec_w : type_of% (first_closed_route_spec (busIn .Free opened)) :=
  first_closed_route_spec (busIn .Free opened)

theorem retire_route_spec_w : type_of% (retire_route_spec (busIn .Free opened) route) :=
  retire_route_spec (busIn .Free opened) route

theorem wipe_bytes_spec_w : type_of% (wipe_bytes_spec (busIn .Free opened) 0#usize) :=
  wipe_bytes_spec (busIn .Free opened) 0#usize

theorem set_meta_ref_spec_w : type_of% (set_meta_ref_spec (busIn .Free opened) 0#usize meta4Ref meta4Ref_token meta4Ref_trace) :=
  set_meta_ref_spec (busIn .Free opened) 0#usize meta4Ref meta4Ref_token meta4Ref_trace

theorem wipe_spec_w : type_of% (wipe_spec (busIn .Free opened) 0#usize) :=
  wipe_spec (busIn .Free opened) 0#usize

theorem loopback_clear_all_spec_w : type_of% (loopback_clear_all_spec (busIn .Ready opened)) :=
  loopback_clear_all_spec (busIn .Ready opened)

theorem route_entry_closed_spec_w : type_of% (route_entry_closed_spec 1#u32) :=
  route_entry_closed_spec 1#u32

theorem loopback_origin_spec_w : type_of% (loopback_origin_spec (busIn .Free opened)) :=
  loopback_origin_spec (busIn .Free opened)

theorem loopback_is_pristine_spec_w : type_of% (loopback_is_pristine_spec (busIn .Free opened)) :=
  loopback_is_pristine_spec (busIn .Free opened)

theorem loopback_bind_origin_spec_w :
    type_of% (loopback_bind_origin_spec (busIn .Free opened) 1#u32) :=
  loopback_bind_origin_spec (busIn .Free opened) 1#u32

theorem loopback_empty_1_spec_w : type_of% (loopback_empty_1_spec 8#usize 4#usize 4#usize) :=
  loopback_empty_1_spec 8#usize 4#usize 4#usize

theorem loopback_empty_2_spec_w : type_of% (loopback_empty_2_spec 8#usize 4#usize 4#usize) :=
  loopback_empty_2_spec 8#usize 4#usize 4#usize

theorem loopback_empty_4_spec_w : type_of% (loopback_empty_4_spec 8#usize 4#usize 4#usize) :=
  loopback_empty_4_spec 8#usize 4#usize 4#usize

theorem loopback_empty_8_spec_w : type_of% (loopback_empty_8_spec 8#usize 4#usize 4#usize) :=
  loopback_empty_8_spec 8#usize 4#usize 4#usize

theorem lb_prepare_tx_spec_w : type_of% (lb_prepare_tx_spec (busIn .Free opened) routeSpec setup) :=
  lb_prepare_tx_spec (busIn .Free opened) routeSpec setup

theorem lb_prepare_rx_spec_w : type_of% (lb_prepare_rx_spec (busIn .Free opened) routeSpec setup) :=
  lb_prepare_rx_spec (busIn .Free opened) routeSpec setup

theorem lb_drain_profile_spec_w : type_of% (lb_drain_profile_spec (busIn .Free opened) route) :=
  lb_drain_profile_spec (busIn .Free opened) route

theorem lb_drain_mark_eq_w : type_of% (lb_drain_mark_eq (busIn .Free opened)) :=
  lb_drain_mark_eq (busIn .Free opened)

theorem lb_slot_mut_spec_w : type_of% (lb_slot_mut_spec (busIn .Reserved opened) tx) :=
  lb_slot_mut_spec (busIn .Reserved opened) tx

theorem lb_meta_spec_w : type_of% (lb_meta_spec (busIn .Loaned opened) loan) :=
  lb_meta_spec (busIn .Loaned opened) loan

theorem lb_metadata_bytes_spec_w : type_of% (lb_metadata_bytes_spec (busIn .Loaned opened) loan) :=
  lb_metadata_bytes_spec (busIn .Loaned opened) loan

theorem lb_lease_evidence_spec_w : type_of% (lb_lease_evidence_spec (busIn .Loaned opened) loan) :=
  lb_lease_evidence_spec (busIn .Loaned opened) loan

theorem lb_payload_spec_w : type_of% (lb_payload_spec (busIn .Loaned opened) loan) :=
  lb_payload_spec (busIn .Loaned opened) loan

theorem lb_copy_payload_into_spec_w :
    type_of% (lb_copy_payload_into_spec (busIn .Loaned opened) loan wireBuf4) :=
  lb_copy_payload_into_spec (busIn .Loaned opened) loan wireBuf4

theorem source_access_payload_refused_w :
    type_of% (source_access_payload_refused (lb := sourceAccessBus) (loan := loan) loan_live rfl) :=
  source_access_payload_refused (lb := sourceAccessBus) (loan := loan) loan_live rfl

theorem evidence_of_loan_w :
    type_of% (evidence_of_loan bus_loaned_wf loan_live) :=
  evidence_of_loan bus_loaned_wf loan_live

theorem tx_retire_again_refines_w : type_of% (tx_retire_again_refines (closed_before .Free) .library true) :=
  tx_retire_again_refines (closed_before .Free) .library true

theorem tx_reserve_refines_grant_w :
    type_of% (tx_reserve_refines_grant (lb := busIn .Free opened) (p := poolOf {}) (h := specHandle)
      rel_free (bound _ _) (by decide) route meta4Ref none attrs meta4Ref_admitted meta4Ref_agrees
      meta4Ref_token meta4Ref_trace (by simp [route_open, poolOf])
      (by intro e he; rw [route_open] at he; cases he; exact ⟨rfl, meta4Ref_matches, rfl, by decide, trivial⟩)) :=
  tx_reserve_refines_grant (lb := busIn .Free opened) (p := poolOf {}) (h := specHandle)
    rel_free (bound _ _) (by decide) route meta4Ref none attrs meta4Ref_admitted meta4Ref_agrees
    meta4Ref_token meta4Ref_trace (by simp [route_open, poolOf])
    (by intro e he; rw [route_open] at he; cases he; exact ⟨rfl, meta4Ref_matches, rfl, by decide, trivial⟩)

theorem tx_commit_closed_refines_submit_w :
    type_of% (tx_commit_closed_refines_submit (lb := busIn .Reserved closed) (rel_reserved true)
      (bound _ _) rfl tx (some 4#u32) tx_live (route_closed _) 7 .normal) :=
  tx_commit_closed_refines_submit (lb := busIn .Reserved closed) (rel_reserved true)
    (bound _ _) rfl tx (some 4#u32) tx_live (route_closed _) 7 .normal

theorem tx_send_only_commit_refines_submit_w :
    type_of% (tx_send_only_commit_refines_submit (lb := dirtySendOnlyBus) (p := sendOnlyPool)
      (h := specSendOnlyHandle) sendOnlyPool_rel tx (some 4#u32) .normal (cellIn .Reserved)
      sendOnlyRoute meta4 NonVacuity.written tx_live rfl rfl rfl
      ⟨rfl, rfl, trivial⟩ (by simp [Admits, meta4, publish4])
      (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def])
      ⟨rfl, rfl⟩ rfl sendOnlyPool_writer meta4_agrees rfl sendOnly_prepared
      meta4_wellformed projected_publish_valid rfl sendOnly_publish_code sendOnly_publish_unexposed) :=
  tx_send_only_commit_refines_submit (lb := dirtySendOnlyBus) (p := sendOnlyPool)
    (h := specSendOnlyHandle) sendOnlyPool_rel tx (some 4#u32) .normal (cellIn .Reserved)
    sendOnlyRoute meta4 NonVacuity.written tx_live rfl rfl rfl
    ⟨rfl, rfl, trivial⟩ (by simp [Admits, meta4, publish4])
    (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def])
    ⟨rfl, rfl⟩ rfl sendOnlyPool_writer meta4_agrees rfl sendOnly_prepared
    meta4_wellformed projected_publish_valid rfl sendOnly_publish_code sendOnly_publish_unexposed

theorem tx_abort_refines_giveBack_w :
    type_of% (tx_abort_refines_giveBack (lb := busIn .Reserved opened) (rel_reserved false)
      (bound _ _) tx rfl) :=
  tx_abort_refines_giveBack (lb := busIn .Reserved opened) (rel_reserved false)
    (bound _ _) tx rfl

theorem rx_poll_refines_takeNext_w :
    type_of% (rx_poll_refines_takeNext (lb := busIn .Ready opened) route 5#u64 (by decide)
      specHandle port 0 (route_open _) rfl rfl rfl rfl rfl queue_rel) :=
  rx_poll_refines_takeNext (lb := busIn .Ready opened) route 5#u64 (by decide)
    specHandle port 0 (route_open _) rfl rfl rfl rfl rfl queue_rel

theorem rx_release_refines_reclaim_w :
    type_of% (rx_release_refines_reclaim (lb := busIn .Loaned opened) rel_loaned loan loan_live {} rfl) :=
  rx_release_refines_reclaim (lb := busIn .Loaned opened) rel_loaned loan loan_live {} rfl

theorem foreign_writer_recovery_w :
    type_of% (foreign_writer_recovery (busIn .Reserved opened) { tx with origin := 2#u32 } (some 4#u32) (by decide)) :=
  foreign_writer_recovery (busIn .Reserved opened) { tx with origin := 2#u32 } (some 4#u32) (by decide)

theorem foreign_reader_recovery_w :
    type_of% (foreign_reader_recovery (busIn .Loaned opened) { loan with origin := 2#u32 } (by decide)) :=
  foreign_reader_recovery (busIn .Loaned opened) { loan with origin := 2#u32 } (by decide)

theorem tx_reserve_rejects_invalid_w :
    type_of% (tx_reserve_rejects_invalid (busIn .Free opened) route badIdRef none badIdRef_refused) :=
  tx_reserve_rejects_invalid (busIn .Free opened) route badIdRef none badIdRef_refused

end UpCoreTransport.Witness