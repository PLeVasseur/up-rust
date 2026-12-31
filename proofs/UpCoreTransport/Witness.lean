-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.NonVacuity
import UpCoreTransport.Loan

/-!
# Non-vacuity witnesses for `up-core`

This is the slice's witness module. It imports the witnesses of the earlier modules and adds one per
headline of `frame`, `lease`, `transport`, `wire` and `loopback`: each proof term is the headline
applied to concrete values, with every premise discharged on them. `up proofs` checks the shape of
each witness in the kernel sweep.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Transport

namespace UpCoreTransport.Witness
open UpCoreStatusHex UpCoreAttributes UpCoreTransport UpCoreTransport.NonVacuity
open UpCoreUri.Witness (bsHost)

/-- A header without text, with an encoding. -/
def noText : attributes.header.UAttributesRef :=
  ownedView meta4.attributes
theorem noText_token : TokenFits 4#usize noText := by intro s hs; cases hs
theorem noText_trace : TraceFits 4#usize noText := by intro s hs; cases hs
theorem short : ∀ n ∈ (some 4#usize : Option Usize), n.val ≤ 4294967295 := by
  intro n hn; cases hn; decide

/-- A codec that reports nine bytes, whatever the output holds. -/
def wordCodec : wire.USerializedWireCore Unit U8 where
  wire_format _ := ok 1#u16
  encode _ _ out := ok (.Ok 9#usize, out)
  decode_into _ _ _ := ok (.Ok (), 5#u8)
def wordNative : wire.UNativeWire Unit U8 where
  layout_id _ := ok 4#u32
  inspect _ _ := ok (.Ok 5#u8)
  write_into _ _ out := ok (.Ok 9#usize, out)
def wordLayout : wire.UpNativeLayout Unit where
  LAYOUT_ID := ok 4#u32
  SIZE := ok 12#usize
  ALIGN := ok 4#usize
  LITTLE_ENDIAN := ok true
  GENERATION := ok 1#u32
  INITIALIZED := ok 9#usize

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

theorem write_slot_spec_w : type_of% (write_slot_spec meta4 (emptyFrame 4#usize 4#usize) false) :=
  write_slot_spec meta4 (emptyFrame 4#usize 4#usize) false

theorem frame_empty_const_spec_w : type_of% (frame_empty_const_spec 4#usize 4#usize) :=
  frame_empty_const_spec 4#usize 4#usize

theorem write_to_spec_w : type_of% (write_to_spec meta4 meta4) :=
  write_to_spec meta4 meta4

theorem allows_send_spec_w : type_of% (allows_send_spec .SendOnly) :=
  allows_send_spec .SendOnly

theorem allows_receive_spec_w : type_of% (allows_receive_spec .SendOnly) :=
  allows_receive_spec .SendOnly

theorem admits_spec_w : type_of% (admits_spec .Bounded 8#u32 5#u32 specRoute attrs rfl bounded_route) :=
  admits_spec .Bounded 8#u32 5#u32 specRoute attrs rfl bounded_route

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

theorem lease_state_clone_spec_w : type_of% (lease_state_clone_spec .Ready) :=
  lease_state_clone_spec .Ready

theorem cell_clone_spec_w : type_of% (cell_clone_spec freshCell) :=
  cell_clone_spec freshCell

theorem lease_state_eq_eq_w : type_of% (lease_state_eq_eq .Free .Ready) :=
  lease_state_eq_eq .Free .Ready

theorem refused_eq_w : type_of% refused_eq := refused_eq

theorem recycled_spec_w : type_of% (recycled_spec (cellIn .Loaned)) :=
  recycled_spec (cellIn .Loaned)

theorem ready_sequence_spec_w : type_of% (ready_sequence_spec (cellIn .Ready) route 5#u64) :=
  ready_sequence_spec (cellIn .Ready) route 5#u64

theorem reject_tx_spec_w : type_of% (reject_tx_spec 2#u32 tx) :=
  reject_tx_spec 2#u32 tx

theorem reject_rx_spec_w : type_of% (reject_rx_spec 2#u32 loan) :=
  reject_rx_spec 2#u32 loan

theorem return_consumed_spec_w : type_of% (return_consumed_spec (codeOf .Internal)) :=
  return_consumed_spec (codeOf .Internal)

theorem return_status_spec_w : type_of% (return_status_spec (rejectRx 2#u32 loan)) :=
  return_status_spec (rejectRx 2#u32 loan)

theorem return_into_loan_spec_w : type_of% (return_into_loan_spec (rejectRx 2#u32 loan)) :=
  return_into_loan_spec (rejectRx 2#u32 loan)

theorem commit_into_reservation_spec_w : type_of% (commit_into_reservation_spec (rejectTx 2#u32 tx)) :=
  commit_into_reservation_spec (rejectTx 2#u32 tx)

theorem address_ref_spec_w : type_of% (address_ref_spec openedRoute.source) :=
  address_ref_spec openedRoute.source

theorem matches_spec_w : type_of% (matches_spec openedRoute meta4) :=
  matches_spec openedRoute meta4

theorem matches_slot_spec_w : type_of% (matches_slot_spec (busIn .Reserved opened) openedRoute 0#usize) :=
  matches_slot_spec (busIn .Reserved opened) openedRoute 0#usize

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

theorem exposure_clone_spec_w : type_of% (exposure_clone_spec .Uncertain) :=
  exposure_clone_spec .Uncertain

theorem rx_copy_clone_spec_w : type_of% (rx_copy_clone_spec .WorkLimit) :=
  rx_copy_clone_spec .WorkLimit

theorem service_report_clone_spec_w : type_of% (service_report_clone_spec ⟨1#u32, 0#u32, true⟩) :=
  service_report_clone_spec ⟨1#u32, 0#u32, true⟩

theorem commit_new_spec_w : type_of% (commit_new_spec (codeOf .Ok) .Uncertain) :=
  commit_new_spec (codeOf .Ok) .Uncertain

theorem commit_status_spec_w : type_of% (commit_status_spec (notExposed (codeOf .Internal))) :=
  commit_status_spec (notExposed (codeOf .Internal))

theorem commit_exposure_spec_w : type_of% (commit_exposure_spec (notExposed (codeOf .NotFound))) :=
  commit_exposure_spec (notExposed (codeOf .NotFound))

theorem handoff_new_spec_w : type_of% (handoff_new_spec (codeOf .DataLoss) .Uncertain (some tx)) :=
  handoff_new_spec (codeOf .DataLoss) .Uncertain (some tx)

theorem handoff_status_spec_w : type_of% (handoff_status_spec ⟨codeOf .InvalidArgument, .NotExposed, some tx⟩) :=
  handoff_status_spec ⟨codeOf .InvalidArgument, .NotExposed, some tx⟩

theorem handoff_exposure_spec_w : type_of% (handoff_exposure_spec ⟨codeOf .DataLoss, .Uncertain, none⟩) :=
  handoff_exposure_spec ⟨codeOf .DataLoss, .Uncertain, none⟩

theorem into_reservation_spec_w : type_of% (into_reservation_spec ⟨codeOf .NotFound, .NotExposed, some tx⟩) :=
  into_reservation_spec ⟨codeOf .NotFound, .NotExposed, some tx⟩

theorem handoff_not_exposed_spec_w : type_of% (handoff_not_exposed_spec (codeOf .Ok) (some tx)) :=
  handoff_not_exposed_spec (codeOf .Ok) (some tx)

theorem deliver_loan_spec_w : type_of% (deliver_loan_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Loaned opened) loan meta4 body4) :=
  deliver_loan_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Loaned opened) loan meta4 body4

/-- A transport presenting four bytes into a two-byte buffer. The poll moves
from ready to held. The loan and both sentinels survive an immediate retry. -/
def sampleReader : transport.UZeroCopyTransportCore (LB 2#usize 8#usize 4#usize 4#usize)
    4#usize 4#usize :=
  { zc 2#usize 8#usize 4#usize 4#usize with
    try_receive_loan := fun _ _ _ => ok (.Ok (.Frame loan), busIn .Loaned opened)
    view := fun _ _ => ok (.Ok (some body4))
    lease_meta := fun _ _ => ok (.Ok meta4) }

def sentinel : Slice U8 := Slice.from [238#u8, 238#u8] (by scalar_tac)

theorem short_delivery_w :
    type_of% (short_delivery_preserves_frame sampleReader (busIn .Ready opened)
      (busIn .Loaned opened) route 5#u64 loan meta4 badTrace body4 sentinel
      rfl rfl rfl meta4_shape (by decide)) :=
  short_delivery_preserves_frame sampleReader (busIn .Ready opened)
    (busIn .Loaned opened) route 5#u64 loan meta4 badTrace body4 sentinel
    rfl rfl rfl meta4_shape (by decide)

theorem fixed_request_48 (len : U32) :
    frame.PayloadSizing.impl.admits .Fixed (some 48#u32) (some len) =
      ok (ZeroCopy.exactSize {specRoute with fixed := true, maxBytes := 64}
        (slotFor {specRoute with fixed := true, maxBytes := 64} attrs 48 (some len.val))) :=
  fixed_request_spec 48#u32 len {specRoute with fixed := true, maxBytes := 64}
    attrs (by decide) rfl

theorem unknown_signed_preserved :
    transport.CommitRefused.impl.new ⟨(-42)#i32⟩ .Uncertain =
      ok (some ⟨⟨(-42)#i32⟩, .Uncertain,none⟩) := by
  rw [commit_new_spec]; rfl

theorem not_exposed_spec_w : type_of% (not_exposed_spec (codeOf .NotFound)) :=
  not_exposed_spec (codeOf .NotFound)

theorem copy_into_spec_w : type_of% (copy_into_spec body4 0#usize body4) :=
  copy_into_spec body4 0#usize body4

theorem copy_frame_spec_w : type_of% (copy_frame_spec (.Ok (some body4)) (.Ok meta4) meta4 body4) :=
  copy_frame_spec (.Ok (some body4)) (.Ok meta4) meta4 body4

theorem write_at_spec_w : type_of% (write_at_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Reserved opened) tx 0#usize body4) :=
  write_at_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Reserved opened) tx 0#usize body4

theorem publish_copy_spec_w : type_of% (publish_copy_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Free opened) route meta4 (some body4)) :=
  publish_copy_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Free opened) route meta4 (some body4)

theorem deliver_copy_spec_w : type_of% (deliver_copy_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Ready opened) route 5#u64 meta4 body4) :=
  deliver_copy_spec (zc 2#usize 8#usize 4#usize 4#usize) (loopback_zc_total 2#usize 8#usize 4#usize 4#usize) (busIn .Ready opened) route 5#u64 meta4 body4

theorem encode_checked_spec_w : type_of% (encode_checked_spec wordCodec () 5#u8 bsHost ⟨_, rfl⟩) :=
  encode_checked_spec wordCodec () 5#u8 bsHost ⟨_, rfl⟩

theorem write_checked_spec_w : type_of% (write_checked_spec wordNative () 5#u8 bsHost ⟨_, rfl⟩) :=
  write_checked_spec wordNative () 5#u8 bsHost ⟨_, rfl⟩

theorem inspect_checked_spec_w : type_of% (inspect_checked_spec wordNative core.marker.CopyU8 () 4#u32 bsHost 4#u32 rfl ⟨_, rfl⟩) :=
  inspect_checked_spec wordNative core.marker.CopyU8 () 4#u32 bsHost 4#u32 rfl ⟨_, rfl⟩

theorem valid_endpoints_spec_w : type_of% (valid_endpoints_spec meta4.attributes.source meta4.attributes.sink) :=
  valid_endpoints_spec meta4.attributes.source meta4.attributes.sink

theorem layout_admits_spec_w : type_of% (layout_admits_spec wordLayout 16#usize 8#usize 9#usize 12#usize 4#usize rfl rfl rfl) :=
  layout_admits_spec wordLayout 16#usize 8#usize 9#usize 12#usize 4#usize rfl rfl rfl

theorem status_eq_w : type_of% (status_eq .NotFound) :=
  status_eq .NotFound

theorem kept_spec_w : type_of% (kept_spec (codeOf .NotFound) tx) :=
  kept_spec (codeOf .NotFound) tx

theorem loopback_new_spec_w : type_of% (loopback_new_spec 2#usize 8#usize 4#usize 4#usize 1#u32) :=
  loopback_new_spec 2#usize 8#usize 4#usize 4#usize 1#u32

theorem loopback_free_slots_spec_w : type_of% (loopback_free_slots_spec (busIn .Free opened)) :=
  loopback_free_slots_spec (busIn .Free opened)

theorem route_spec_w : type_of% (route_spec (busIn .Free opened) route) :=
  route_spec (busIn .Free opened) route

theorem admit_route_spec_w : type_of% (admit_route_spec (busIn .Free opened) meta4 setup) :=
  admit_route_spec (busIn .Free opened) meta4 setup

theorem first_closed_route_spec_w : type_of% (first_closed_route_spec (busIn .Free opened)) :=
  first_closed_route_spec (busIn .Free opened)

theorem set_route_spec_w : type_of% (set_route_spec (busIn .Free opened) 1#usize opened) :=
  set_route_spec (busIn .Free opened) 1#usize opened

theorem retire_route_spec_w : type_of% (retire_route_spec (busIn .Free opened) route) :=
  retire_route_spec (busIn .Free opened) route

theorem discard_queued_spec_w : type_of% (discard_queued_spec (busIn .Free opened) route) :=
  discard_queued_spec (busIn .Free opened) route

theorem wipe_bytes_spec_w : type_of% (wipe_bytes_spec (busIn .Free opened) 0#usize) :=
  wipe_bytes_spec (busIn .Free opened) 0#usize

theorem set_meta_spec_w : type_of% (set_meta_spec (busIn .Free opened) 0#usize meta4) :=
  set_meta_spec (busIn .Free opened) 0#usize meta4

theorem clear_meta_spec_w : type_of% (clear_meta_spec (busIn .Free opened) 0#usize) :=
  clear_meta_spec (busIn .Free opened) 0#usize

theorem wipe_spec_w : type_of% (wipe_spec (busIn .Free opened) 0#usize) :=
  wipe_spec (busIn .Free opened) 0#usize

theorem loopback_clear_all_spec_w : type_of% (loopback_clear_all_spec (busIn .Ready opened)) :=
  loopback_clear_all_spec (busIn .Ready opened)

theorem claim_spec_w : type_of% (claim_spec (busIn .Free opened) route 8#u32 4#usize) :=
  claim_spec (busIn .Free opened) route 8#u32 4#usize

theorem sending_spec_w : type_of% (sending_spec (busIn .Free opened) route) :=
  sending_spec (busIn .Free opened) route

theorem reserve_frame_spec_w : type_of% (reserve_frame_spec (busIn .Free opened) route meta4) :=
  reserve_frame_spec (busIn .Free opened) route meta4

theorem writable_spec_w : type_of% (writable_spec (busIn .Reserved opened) tx) :=
  writable_spec (busIn .Reserved opened) tx

theorem give_up_spec_w : type_of% (give_up_spec (busIn .Reserved opened) tx) :=
  give_up_spec (busIn .Reserved opened) tx

theorem seal_spec_w : type_of% (seal_spec (busIn .Reserved opened) 0#usize .Bounded (some 2#u32)) :=
  seal_spec (busIn .Reserved opened) 0#usize .Bounded (some 2#u32)

theorem publish_spec_w : type_of% (publish_spec (busIn .Reserved opened) tx (some 2#u32)) :=
  publish_spec (busIn .Reserved opened) tx (some 2#u32)

theorem take_spec_w : type_of% (take_spec (busIn .Ready opened) route 5#u64) :=
  take_spec (busIn .Ready opened) route 5#u64

theorem described_spec_w : type_of% (described_spec (busIn .Loaned opened) loan) :=
  described_spec (busIn .Loaned opened) loan

theorem readable_spec_w : type_of% (readable_spec (busIn .Loaned opened) loan) :=
  readable_spec (busIn .Loaned opened) loan

theorem give_back_spec_w : type_of% (give_back_spec (busIn .Loaned opened) loan) :=
  give_back_spec (busIn .Loaned opened) loan

theorem receive_copy_spec_w : type_of% (receive_copy_spec (busIn .Ready opened) route 5#u64 meta4 body4) :=
  receive_copy_spec (busIn .Ready opened) route 5#u64 meta4 body4

theorem reserve_room_spec_w : type_of% (reserve_room_spec (busIn .Free opened) route (some 4#usize)) :=
  reserve_room_spec (busIn .Free opened) route (some 4#usize)

theorem check_owned_spec_w : type_of% (check_owned_spec heldRoom 0#usize true) :=
  check_owned_spec heldRoom 0#usize true

theorem accepts_spec_w : type_of% (accepts_spec heldRoom route 4#u32 meta4 (some body4)) :=
  accepts_spec heldRoom route 4#u32 meta4 (some body4)

theorem fill_spec_w : type_of% (fill_spec heldRoom tx (some body4)) :=
  fill_spec heldRoom tx (some body4)

theorem hand_off_spec_w : type_of% (hand_off_spec heldRoom tx meta4 (some body4)) :=
  hand_off_spec heldRoom tx meta4 (some body4)

theorem zc_prepare_route_eq_w : type_of% (zc_prepare_route_eq (busIn .Free opened) meta4 setup) :=
  zc_prepare_route_eq (busIn .Free opened) meta4 setup

theorem zc_close_again_refines_w : type_of% (zc_close_again_refines (closed_before .Free) .library true) :=
  zc_close_again_refines (closed_before .Free) .library true

theorem zc_admission_spec_w : type_of% (zc_admission_spec (busIn .Free opened) route) :=
  zc_admission_spec (busIn .Free opened) route

theorem zc_reserve_refines_grant_w : type_of% (zc_reserve_refines_grant (lb := (busIn .Free opened)) (p := poolOf {}) (h := specHandle) rel_free (bound _ _) (by decide) route meta4 attrs meta4_admitted meta4_agrees (by simp [route_open, poolOf]) (by intro e he; rw [route_open] at he; cases he; exact ⟨rfl, meta4_matches, rfl⟩)) :=
  zc_reserve_refines_grant (lb := (busIn .Free opened)) (p := poolOf {}) (h := specHandle) rel_free (bound _ _) (by decide) route meta4 attrs meta4_admitted meta4_agrees (by simp [route_open, poolOf]) (by intro e he; rw [route_open] at he; cases he; exact ⟨rfl, meta4_matches, rfl⟩)

theorem zc_slot_mut_eq_w : type_of% (zc_slot_mut_eq (busIn .Reserved opened) tx) :=
  zc_slot_mut_eq (busIn .Reserved opened) tx

theorem zc_commit_closed_refines_submit_w : type_of% (zc_commit_closed_refines_submit (lb := busIn .Reserved closed) (rel_reserved true) (bound _ _) rfl tx (some 4#u32) tx_live (route_closed _) 7 .normal) :=
  zc_commit_closed_refines_submit (lb := busIn .Reserved closed) (rel_reserved true) (bound _ _) rfl tx (some 4#u32) tx_live (route_closed _) 7 .normal

theorem zc_send_only_commit_refines_submit_w :
    type_of% (zc_send_only_commit_refines_submit (lb := dirtySendOnlyBus) (p := sendOnlyPool)
      (h := specSendOnlyHandle) sendOnlyPool_rel tx (some 4#u32) .normal (cellIn .Reserved)
      sendOnlyRoute meta4 NonVacuity.written tx_live rfl rfl rfl
      ⟨⟨rfl, rfl, trivial⟩, by simp [SealOK, Admits, meta4, publish4]⟩
      (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def])
      ⟨rfl, rfl⟩ rfl sendOnlyPool_writer meta4_agrees rfl sendOnly_prepared
      meta4_wellformed projected_publish_valid rfl sendOnly_publish_code sendOnly_publish_unexposed) :=
  zc_send_only_commit_refines_submit (lb := dirtySendOnlyBus) (p := sendOnlyPool)
    (h := specSendOnlyHandle) sendOnlyPool_rel tx (some 4#u32) .normal (cellIn .Reserved)
    sendOnlyRoute meta4 NonVacuity.written tx_live rfl rfl rfl
    ⟨⟨rfl, rfl, trivial⟩, by simp [SealOK, Admits, meta4, publish4]⟩
    (by decide) (by change 1 ≠ U64.max; simp [U64.max, U64.numBits_def])
    ⟨rfl, rfl⟩ rfl sendOnlyPool_writer meta4_agrees rfl sendOnly_prepared
    meta4_wellformed projected_publish_valid rfl sendOnly_publish_code sendOnly_publish_unexposed

theorem zc_abort_refines_giveBack_w : type_of% (zc_abort_refines_giveBack (lb := (busIn .Reserved opened)) (rel_reserved false) (bound _ _) tx rfl) :=
  zc_abort_refines_giveBack (lb := (busIn .Reserved opened)) (rel_reserved false) (bound _ _) tx rfl

theorem zc_drain_mark_spec_w : type_of% (zc_drain_mark_spec (busIn .Free opened)) :=
  zc_drain_mark_spec (busIn .Free opened)

theorem zc_try_receive_refines_takeNext_w : type_of% (zc_try_receive_refines_takeNext (lb := busIn .Ready opened) route 5#u64 (by decide) specHandle port 0 (route_open _) rfl rfl rfl rfl rfl queue_rel) :=
  zc_try_receive_refines_takeNext (lb := busIn .Ready opened) route 5#u64 (by decide) specHandle port 0 (route_open _) rfl rfl rfl rfl rfl queue_rel

theorem zc_view_eq_w : type_of% (zc_view_eq (busIn .Loaned opened) loan) :=
  zc_view_eq (busIn .Loaned opened) loan

theorem zc_lease_meta_eq_w : type_of% (zc_lease_meta_eq (busIn .Loaned opened) loan) :=
  zc_lease_meta_eq (busIn .Loaned opened) loan

theorem zc_return_loan_refines_reclaim_w : type_of% (zc_return_loan_refines_reclaim (lb := (busIn .Loaned opened)) rel_loaned loan loan_live {} rfl) :=
  zc_return_loan_refines_reclaim (lb := (busIn .Loaned opened)) rel_loaned loan loan_live {} rfl

theorem zc_service_spec_w : type_of% (zc_service_spec (busIn .Free opened) 8#u32) :=
  zc_service_spec (busIn .Free opened) 8#u32

theorem classic_prepare_route_eq_w : type_of% (classic_prepare_route_eq (busIn .Free opened) meta4 setup) :=
  classic_prepare_route_eq (busIn .Free opened) meta4 setup

theorem classic_send_eq_w : type_of% (classic_send_eq (busIn .Free opened) route meta4 (some body4)) :=
  classic_send_eq (busIn .Free opened) route meta4 (some body4)

theorem classic_drain_mark_spec_w : type_of% (classic_drain_mark_spec (busIn .Free opened)) :=
  classic_drain_mark_spec (busIn .Free opened)

theorem classic_try_receive_eq_w : type_of% (classic_try_receive_eq (busIn .Ready opened) route 5#u64 meta4 body4) :=
  classic_try_receive_eq (busIn .Ready opened) route 5#u64 meta4 body4

theorem owned_prepare_route_eq_w : type_of% (owned_prepare_route_eq (busIn .Free opened) meta4 setup) :=
  owned_prepare_route_eq (busIn .Free opened) meta4 setup

theorem owned_reserve_eq_w : type_of% (owned_reserve_eq (busIn .Free opened) route (some 4#usize)) :=
  owned_reserve_eq (busIn .Free opened) route (some 4#usize)

theorem owned_handoff_eq_w : type_of% (owned_handoff_eq heldRoom tx meta4 (some body4)) :=
  owned_handoff_eq heldRoom tx meta4 (some body4)

theorem owned_abort_eq_w : type_of% (owned_abort_eq (busIn .Reserved opened) tx) :=
  owned_abort_eq (busIn .Reserved opened) tx

theorem owned_drain_mark_spec_w : type_of% (owned_drain_mark_spec (busIn .Free opened)) :=
  owned_drain_mark_spec (busIn .Free opened)

theorem owned_try_receive_eq_w : type_of% (owned_try_receive_eq (busIn .Ready opened) route 5#u64 meta4 body4) :=
  owned_try_receive_eq (busIn .Ready opened) route 5#u64 meta4 body4

def noopReader : loan.LoanReader Unit where
  read _ _ _ := ok (.Ok (), ())

theorem write_into_slot_spec_w :
    type_of% (write_into_slot_spec loan.SliceWriter.Insts.Up_coreLoanLoanWriter body4 body4 4#u32
      (by obtain ⟨r, out, h, -⟩ := slice_writer_spec body4 body4; exact ⟨r, body4, out, h⟩)) :=
  write_into_slot_spec loan.SliceWriter.Insts.Up_coreLoanLoanWriter body4 body4 4#u32
    (by obtain ⟨r, out, h, -⟩ := slice_writer_spec body4 body4; exact ⟨r, body4, out, h⟩)

theorem publish_with_spec_w :
    type_of% (publish_with_spec (zc 2#usize 8#usize 4#usize 4#usize)
      (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
      loan.SliceWriter.Insts.Up_coreLoanLoanWriter
      (fun w s => by obtain ⟨r, out, h, -⟩ := slice_writer_spec w s; exact ⟨r, w, out, h⟩)
      (busIn .Free opened) route meta4 body4 (slice_writer_format_spec body4)) :=
  publish_with_spec (zc 2#usize 8#usize 4#usize 4#usize)
    (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
    loan.SliceWriter.Insts.Up_coreLoanLoanWriter
    (fun w s => by obtain ⟨r, out, h, -⟩ := slice_writer_spec w s; exact ⟨r, w, out, h⟩)
    (busIn .Free opened) route meta4 body4 (slice_writer_format_spec body4)

theorem inspect_loan_spec_w :
    type_of% (inspect_loan_spec noopReader (fun _ _ _ => ⟨.Ok (), (), rfl⟩) () (.Ok meta4) (.Ok (some body4))) :=
  inspect_loan_spec noopReader (fun _ _ _ => ⟨.Ok (), (), rfl⟩) () (.Ok meta4) (.Ok (some body4))

theorem receive_with_spec_w :
    type_of% (receive_with_spec (zc 2#usize 8#usize 4#usize 4#usize)
      (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
      noopReader (fun _ _ _ => ⟨.Ok (), (), rfl⟩) (busIn .Ready opened) route 5#u64 ()) :=
  receive_with_spec (zc 2#usize 8#usize 4#usize 4#usize)
    (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
    noopReader (fun _ _ _ => ⟨.Ok (), (), rfl⟩) (busIn .Ready opened) route 5#u64 ()

theorem apply_disjoint_slots_spec_w :
    type_of% (apply_disjoint_slots_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
      (zeroSlot 8#usize) (frameMetaRefView meta4) (zeroSlot 8#usize) 4#u32 ()
      (by decide) (fun l hl => by cases hl; decide)) :=
  apply_disjoint_slots_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
    (zeroSlot 8#usize) (frameMetaRefView meta4) (zeroSlot 8#usize) 4#u32 ()
    (by decide) (fun l hl => by cases hl; decide)

theorem apply_rx_lt_tx_spec_w :
    type_of% (apply_rx_lt_tx_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
      (Array.to_slice busRxTx.slots) 0#usize 1#usize (frameMetaRefView meta4) 4#u32 ()
      (by decide) (by decide) (by decide) (fun l hl => by cases hl; decide)) :=
  apply_rx_lt_tx_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
    (Array.to_slice busRxTx.slots) 0#usize 1#usize (frameMetaRefView meta4) 4#u32 ()
    (by decide) (by decide) (by decide) (fun l hl => by cases hl; decide)

theorem apply_tx_lt_rx_spec_w :
    type_of% (apply_tx_lt_rx_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
      (Array.to_slice busTxRx.slots) 1#usize 0#usize (frameMetaRefView meta4) 4#u32 ()
      (by decide) (by decide) (by decide) (fun l hl => by cases hl; decide)) :=
  apply_tx_lt_rx_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
    (Array.to_slice busTxRx.slots) 1#usize 0#usize (frameMetaRefView meta4) 4#u32 ()
    (by decide) (by decide) (by decide) (fun l hl => by cases hl; decide)

theorem loopback_transform_into_spec_w :
    type_of% (loopback_transform_into_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
      busRxTx loan tx1 () busRxTx_wf) :=
  loopback_transform_into_spec passTransform (fun _ _ _ o => ⟨.Ok 4#u32, (), o, rfl, rfl⟩)
    busRxTx loan tx1 () busRxTx_wf

private theorem liveTransform_ok :
    ∃ out p' op',
      (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize).transform_into
        passTransform busRxTx loan tx1 () = ok (out, p', op') := by
  obtain ⟨lb', h⟩ := actual_transform_rx_lt_tx
  exact ⟨.Ok 4#u32, lb', (), h⟩

theorem transform_with_spec_w :
    type_of% (transform_with_spec
      (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize)
      (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
      passTransform busRxTx loan tx1 true () liveTransform_ok) :=
  transform_with_spec
    (loopback.Loopback.Insts.Up_coreLoanUZeroCopyTransformCore 2#usize 8#usize 4#usize 4#usize)
    (loopback_zc_total 2#usize 8#usize 4#usize 4#usize)
    passTransform busRxTx loan tx1 true () liveTransform_ok

theorem lease_empty_const_spec_w : type_of% (lease_empty_const_spec 2#usize) :=
  lease_empty_const_spec 2#usize

theorem lease_is_pristine_spec_w : type_of% (lease_is_pristine_spec (tableIn .Free)) :=
  lease_is_pristine_spec (tableIn .Free)

theorem lease_bind_origin_pristine_spec_w :
    type_of% (lease_bind_origin_pristine_spec (tableIn .Free) 1#u32) :=
  lease_bind_origin_pristine_spec (tableIn .Free) 1#u32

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

theorem wipe_slice_spec_w : type_of% (wipe_slice_spec body4) :=
  wipe_slice_spec body4

theorem loan_zero_tail_spec_w : type_of% (loan_zero_tail_spec body4 2#usize) :=
  loan_zero_tail_spec body4 2#usize

theorem commit_has_reservation_spec_w :
    type_of% (commit_has_reservation_spec (notExposed (codeOf .Internal))) :=
  commit_has_reservation_spec (notExposed (codeOf .Internal))

theorem return_has_loan_spec_w :
    type_of% (return_has_loan_spec ⟨codeOf .Internal, some loan⟩) :=
  return_has_loan_spec ⟨codeOf .Internal, some loan⟩

theorem handoff_has_reservation_spec_w :
    type_of% (handoff_has_reservation_spec ⟨codeOf .InvalidArgument, .NotExposed, some tx⟩) :=
  handoff_has_reservation_spec ⟨codeOf .InvalidArgument, .NotExposed, some tx⟩

theorem delivery_error_status_spec_w :
    type_of% (delivery_error_status_spec (.Retained (codeOf .ResourceExhausted) loan)) :=
  delivery_error_status_spec (.Retained (codeOf .ResourceExhausted) loan)

theorem delivery_error_has_loan_spec_w :
    type_of% (delivery_error_has_loan_spec (.Retained (codeOf .ResourceExhausted) loan)) :=
  delivery_error_has_loan_spec (.Retained (codeOf .ResourceExhausted) loan)

theorem delivery_error_into_loan_spec_w :
    type_of% (delivery_error_into_loan_spec (.Retained (codeOf .ResourceExhausted) loan)) :=
  delivery_error_into_loan_spec (.Retained (codeOf .ResourceExhausted) loan)

theorem delivery_error_into_parts_spec_w :
    type_of% (delivery_error_into_parts_spec (.Retained (codeOf .ResourceExhausted) loan)) :=
  delivery_error_into_parts_spec (.Retained (codeOf .ResourceExhausted) loan)

theorem delivery_error_into_settled_spec_w :
    type_of% (delivery_error_into_settled_spec (.Poll (codeOf .NotFound))) :=
  delivery_error_into_settled_spec (.Poll (codeOf .NotFound))

theorem publish_failure_into_reservation_spec_w :
    type_of% (publish_failure_into_reservation_spec (.Commit (notExposed (codeOf .Internal)))) :=
  publish_failure_into_reservation_spec (.Commit (notExposed (codeOf .Internal)))

theorem receive_failure_status_spec_w :
    type_of% (receive_failure_status_spec ⟨.Frame, ⟨codeOf .Internal, some loan⟩⟩) :=
  receive_failure_status_spec ⟨.Frame, ⟨codeOf .Internal, some loan⟩⟩

theorem receive_failure_into_loan_spec_w :
    type_of% (receive_failure_into_loan_spec ⟨.Frame, ⟨codeOf .Internal, some loan⟩⟩) :=
  receive_failure_into_loan_spec ⟨.Frame, ⟨codeOf .Internal, some loan⟩⟩

theorem receive_failure_into_settled_spec_w :
    type_of% (receive_failure_into_settled_spec ⟨.Frame, ⟨codeOf .Internal, none⟩⟩) :=
  receive_failure_into_settled_spec ⟨.Frame, ⟨codeOf .Internal, none⟩⟩

theorem transform_failure_status_spec_w :
    type_of% (transform_failure_status_spec ⟨some (codeOf .OutOfRange), none, none⟩) :=
  transform_failure_status_spec ⟨some (codeOf .OutOfRange), none, none⟩

theorem transform_failure_exposure_spec_w :
    type_of% (transform_failure_exposure_spec ⟨some (codeOf .OutOfRange), none, none⟩) :=
  transform_failure_exposure_spec ⟨some (codeOf .OutOfRange), none, none⟩

theorem transform_failure_into_settled_spec_w :
    type_of% (transform_failure_into_settled_spec ⟨some (codeOf .OutOfRange), none, none⟩) :=
  transform_failure_into_settled_spec ⟨some (codeOf .OutOfRange), none, none⟩

end UpCoreTransport.Witness
