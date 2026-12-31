-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Witness
import UpCoreAttributes.Header
import UpCoreAttributes.NonVacuity

/-!
# Non-vacuity witnesses for `up-core`

This is the slice's witness module. It imports `UpCoreUri.Witness` (and, through it, the C4 and C5
witnesses) and adds one witness per `attributes` headline: each proof term is the headline applied
to concrete extracted values, with every premise discharged on those values. `up proofs` checks
the shape of each witness in the kernel sweep. `UpCoreAttributes.NonVacuity` runs the extracted
functions on real addresses and on the up-spec Gherkin rows.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics

namespace UpCoreAttributes.Witness
open UpCoreStatusHex UpCoreUuid UpCoreAttributes UpCoreAttributes.NonVacuity
open UpCoreStatusHex.Witness (code0 code5 refusalAborted)
open UpCoreUuid.Witness (idA idB)
open UpCoreUri.Witness (bsHost bsV6)

/-- `vcu` in a buffer of four bytes. -/
def text4 : attributes.text.BoundedText 4#usize :=
  ⟨3#u32, Array.make 4#usize [118#u8, 99#u8, 117#u8, 0#u8]⟩
def token4 : attributes.text.TokenBuf 4#usize := ⟨text4⟩
def tokenSlot4 : attributes.text.TokenSlot 4#usize := ⟨true, text4⟩
def trace4 : attributes.trace.TraceParent 4#usize := ⟨text4⟩
/-- A Request with a token and an encoding. -/
def view : attributes.header.UAttributesRef :=
  ⟨some .Request, some idA, some replyUri, some methodUri, 5#i32, 1000#u32, some 0#u32, some bsHost,
    none, none, none, some 1#u16⟩
/-- An owned Request with text in both buffers. -/
def ownedHeader : attributes.owned.UAttributes 4#usize 4#usize :=
  ⟨some .Request, some idA, some replyUri, some methodUri, 5#i32, 1000#u32, none, tokenSlot4,
    none, none, some trace4, some 1#u16⟩
def msg : attributes.header.UMessage := ⟨some view, some bsHost⟩
def refusal7 : attributes.send.SendRefusal := ⟨refusalAborted, 7#u64⟩
theorem refusal7_wf : RefusalWf refusal7.code := by unfold RefusalWf; decide
def outcomes : attributes.send.SendOutcomes := ⟨some refusal7, true, none⟩

theorem message_type_clone_spec_w : type_of% (message_type_clone_spec .Request) :=
  message_type_clone_spec .Request

theorem message_type_eq_spec_w : type_of% (message_type_eq_spec .Request .Response) :=
  message_type_eq_spec .Request .Response

theorem message_type_to_i32_spec_w : type_of% (message_type_to_i32_spec .Request) :=
  message_type_to_i32_spec .Request

theorem as_cloud_event_str_spec_w : type_of% (as_cloud_event_str_spec .Request) :=
  as_cloud_event_str_spec .Request

theorem message_type_from_i32_spec_w : type_of% (message_type_from_i32_spec 3#i32) :=
  message_type_from_i32_spec 3#i32

theorem priority_clone_spec_w : type_of% (priority_clone_spec .CS4) :=
  priority_clone_spec .CS4

theorem priority_eq_spec_w : type_of% (priority_eq_spec .CS4 .CS5) :=
  priority_eq_spec .CS4 .CS5

theorem priority_cmp_spec_w : type_of% (priority_cmp_spec .CS4 .CS5) :=
  priority_cmp_spec .CS4 .CS5

theorem priority_partial_cmp_spec_w : type_of% (priority_partial_cmp_spec .CS4 .CS5) :=
  priority_partial_cmp_spec .CS4 .CS5

theorem rank_spec_w : type_of% (rank_spec .CS4) :=
  rank_spec .CS4

theorem priority_to_i32_spec_w : type_of% (priority_to_i32_spec .CS4) :=
  priority_to_i32_spec .CS4

theorem priority_from_i32_spec_w : type_of% (priority_from_i32_spec 5#i32) :=
  priority_from_i32_spec 5#i32

theorem is_rpc_eligible_eq_w : type_of% (is_rpc_eligible_eq .CS4) :=
  is_rpc_eligible_eq .CS4

theorem originate_spec_w : type_of% (originate_spec none) :=
  originate_spec none

theorem effective_i32_spec_w : type_of% (effective_i32_spec 0#i32) :=
  effective_i32_spec 0#i32

theorem encoding_id_clone_spec_w : type_of% (encoding_id_clone_spec 7#u16) :=
  encoding_id_clone_spec 7#u16

theorem encoding_id_eq_spec_w : type_of% (encoding_id_eq_spec 7#u16 8#u16) :=
  encoding_id_eq_spec 7#u16 8#u16

theorem encoding_from_u16_spec_w : type_of% (encoding_from_u16_spec 7#u16) :=
  encoding_from_u16_spec 7#u16

theorem encoding_from_u32_spec_w : type_of% (encoding_from_u32_spec 65536#u32) :=
  encoding_from_u32_spec 65536#u32

theorem encoding_to_u32_spec_w : type_of% (encoding_to_u32_spec 7#u16) :=
  encoding_to_u32_spec 7#u16

theorem encoding_class_spec_w : type_of% (encoding_class_spec 57344#u16) :=
  encoding_class_spec 57344#u16

theorem encoding_class_clone_spec_w : type_of% (encoding_class_clone_spec .Reserved) :=
  encoding_class_clone_spec .Reserved

theorem endpoint_error_clone_spec_w : type_of% (endpoint_error_clone_spec .Wildcard) :=
  endpoint_error_clone_spec .Wildcard

theorem check_role_eq_w : type_of% (check_role_eq topicUri .Topic) :=
  check_role_eq topicUri .Topic

theorem check_endpoint_spec_w : type_of% (check_endpoint_spec topicUri .Topic) :=
  check_endpoint_spec topicUri .Topic

theorem topic_clone_spec_w : type_of% (topic_clone_spec ⟨topicUri⟩) :=
  topic_clone_spec ⟨topicUri⟩

theorem topic_new_spec_w : type_of% (topic_new_spec topicUri) :=
  topic_new_spec topicUri

theorem topic_uri_spec_w : type_of% (topic_uri_spec ⟨topicUri⟩) :=
  topic_uri_spec ⟨topicUri⟩

theorem method_clone_spec_w : type_of% (method_clone_spec ⟨methodUri⟩) :=
  method_clone_spec ⟨methodUri⟩

theorem method_new_spec_w : type_of% (method_new_spec methodUri) :=
  method_new_spec methodUri

theorem method_uri_spec_w : type_of% (method_uri_spec ⟨methodUri⟩) :=
  method_uri_spec ⟨methodUri⟩

theorem reply_clone_spec_w : type_of% (reply_clone_spec ⟨replyUri⟩) :=
  reply_clone_spec ⟨replyUri⟩

theorem reply_new_spec_w : type_of% (reply_new_spec replyUri) :=
  reply_new_spec replyUri

theorem reply_uri_spec_w : type_of% (reply_uri_spec ⟨replyUri⟩) :=
  reply_uri_spec ⟨replyUri⟩

theorem publish_spec_w : type_of% (publish_spec idA ⟨topicUri⟩ topicUri_role) :=
  publish_spec idA ⟨topicUri⟩ topicUri_role

theorem notification_spec_w : type_of% (notification_spec idA ⟨topicUri⟩ ⟨replyUri⟩ topicUri_role replyUri_role) :=
  notification_spec idA ⟨topicUri⟩ ⟨replyUri⟩ topicUri_role replyUri_role

theorem request_spec_w : type_of% (request_spec idA ⟨replyUri⟩ ⟨methodUri⟩ 1000#u32 replyUri_role methodUri_role) :=
  request_spec idA ⟨replyUri⟩ ⟨methodUri⟩ 1000#u32 replyUri_role methodUri_role

theorem response_spec_w : type_of% (response_spec idB view) :=
  response_spec idB view

theorem ct_eq_bytes_spec_w : type_of% (ct_eq_bytes_spec bsHost bsV6) :=
  ct_eq_bytes_spec bsHost bsV6

theorem bounded_clone_spec_w : type_of% (bounded_clone_spec text4) :=
  bounded_clone_spec text4

theorem bounded_from_bytes_spec_w : type_of% (bounded_from_bytes_spec 4#usize bsHost) :=
  bounded_from_bytes_spec 4#usize bsHost

theorem bounded_as_bytes_eq_w : type_of% (bounded_as_bytes_eq text4) :=
  bounded_as_bytes_eq text4

theorem bounded_len_spec_w : type_of% (bounded_len_spec text4) :=
  bounded_len_spec text4

theorem token_eq_spec_w : type_of% (token_eq_spec token4 token4) :=
  token_eq_spec token4 token4

theorem token_from_bytes_spec_w : type_of% (token_from_bytes_spec 4#usize bsHost) :=
  token_from_bytes_spec 4#usize bsHost

theorem token_clear_spec_w : type_of% (token_clear_spec token4) :=
  token_clear_spec token4

theorem token_expose_secret_spec_w : type_of% (token_expose_secret_spec token4) :=
  token_expose_secret_spec token4

theorem token_ct_eq_spec_w : type_of% (token_ct_eq_spec token4 token4) :=
  token_ct_eq_spec token4 token4

theorem token_ct_eq_bytes_spec_w : type_of% (token_ct_eq_bytes_spec token4 bsHost) :=
  token_ct_eq_bytes_spec token4 bsHost

theorem token_slot_ct_eq_bytes_spec_w : type_of% (token_slot_ct_eq_bytes_spec tokenSlot4 bsHost) :=
  token_slot_ct_eq_bytes_spec tokenSlot4 bsHost

theorem token_as_bytes_spec_w : type_of% (token_as_bytes_spec token4) :=
  token_as_bytes_spec token4

theorem token_len_spec_w : type_of% (token_len_spec token4) :=
  token_len_spec token4

theorem token_is_empty_spec_w : type_of% (token_is_empty_spec token4) :=
  token_is_empty_spec token4

theorem token_capacity_spec_w : type_of% (token_capacity_spec token4) :=
  token_capacity_spec token4

theorem trace_clone_spec_w : type_of% (trace_clone_spec trace4) :=
  trace_clone_spec trace4

theorem trace_eq_spec_w : type_of% (trace_eq_spec trace4 trace4) :=
  trace_eq_spec trace4 trace4

theorem trace_from_bytes_spec_w : type_of% (trace_from_bytes_spec 4#usize bsHost) :=
  trace_from_bytes_spec 4#usize bsHost

theorem trace_as_bytes_spec_w : type_of% (trace_as_bytes_spec trace4) :=
  trace_as_bytes_spec trace4

theorem trace_len_spec_w : type_of% (trace_len_spec trace4) :=
  trace_len_spec trace4

theorem trace_is_empty_spec_w : type_of% (trace_is_empty_spec trace4) :=
  trace_is_empty_spec trace4

theorem trace_capacity_spec_w : type_of% (trace_capacity_spec trace4) :=
  trace_capacity_spec trace4

/-- A later version with exactly a bare extension separator. -/
def bareTrace : attributes.trace.TraceParent 56#usize :=
  ⟨⟨56#u32, Array.make 56#usize
    ([98#u8, 55#u8, 45#u8] ++ List.replicate 31 48#u8 ++ [50#u8, 45#u8, 54#u8] ++
      List.replicate 15 48#u8 ++ [45#u8, 55#u8, 102#u8, 45#u8])⟩⟩

theorem trace_error_clone_spec_w : type_of% (trace_error_clone_spec .ZeroParentId) :=
  trace_error_clone_spec .ZeroParentId

theorem rules_validate_spec_w : type_of% (rules_validate_spec .KnownPrefix (traceBytes bareTrace)) :=
  rules_validate_spec .KnownPrefix (traceBytes bareTrace)

theorem trace_validate_spec_w : type_of% (trace_validate_spec bareTrace .NonEmptyExtension) :=
  trace_validate_spec bareTrace .NonEmptyExtension

theorem trace_rules_clone_spec_w : type_of% (trace_rules_clone_spec .KnownPrefix) :=
  trace_rules_clone_spec .KnownPrefix

theorem accepts_eq_w : type_of% (accepts_eq .NonEmptyExtension bsHost) :=
  accepts_eq .NonEmptyExtension bsHost

theorem accepts_optional_eq_w : type_of% (accepts_optional_eq .KnownPrefix bsHost) :=
  accepts_optional_eq .KnownPrefix bsHost

theorem trace_is_valid_eq_w : type_of% (trace_is_valid_eq trace4 .KnownPrefix) :=
  trace_is_valid_eq trace4 .KnownPrefix

theorem is_in_class_eq_w : type_of% (is_in_class_eq 48#u8 .Zero) :=
  is_in_class_eq 48#u8 .Zero

theorem is_run_eq_w : type_of% (is_run_eq bsHost 0#usize 2#usize .LowerHex) :=
  is_run_eq bsHost 0#usize 2#usize .LowerHex

theorem has_byte_eq_w : type_of% (has_byte_eq bsHost 0#usize 118#u8) :=
  has_byte_eq bsHost 0#usize 118#u8

theorem has_header_characters_eq_w : type_of% (has_header_characters_eq bsHost) :=
  has_header_characters_eq bsHost

theorem has_separators_eq_w : type_of% (has_separators_eq bsHost) :=
  has_separators_eq bsHost

theorem has_version_eq_w : type_of% (has_version_eq bsHost 48#u8) :=
  has_version_eq bsHost 48#u8

theorem has_hex_fields_eq_w : type_of% (has_hex_fields_eq bsHost) :=
  has_hex_fields_eq bsHost

theorem accepts_extension_eq_w : type_of% (accepts_extension_eq .KnownPrefix 56#usize) :=
  accepts_extension_eq .KnownPrefix 56#usize

theorem validate_tail_eq_w : type_of% (validate_tail_eq .KnownPrefix bsHost) :=
  validate_tail_eq .KnownPrefix bsHost

theorem attributes_ref_clone_spec_w : type_of% (attributes_ref_clone_spec view) :=
  attributes_ref_clone_spec view

theorem attributes_ref_eq_spec_w : type_of% (attributes_ref_eq_spec view view) :=
  attributes_ref_eq_spec view view

theorem empty_spec_w : type_of% empty_spec := empty_spec

theorem message_clone_spec_w : type_of% (message_clone_spec msg) :=
  message_clone_spec msg

theorem message_eq_spec_w : type_of% (message_eq_spec msg msg) :=
  message_eq_spec msg msg

theorem same_kind_spec_w : type_of% (same_kind_spec none (some .Publish)) :=
  same_kind_spec none (some .Publish)

theorem same_uuid_spec_w : type_of% (same_uuid_spec (some idA) (some idB)) :=
  same_uuid_spec (some idA) (some idB)

theorem same_uuri_spec_w : type_of% (same_uuri_spec (some topicUri) none) :=
  same_uuri_spec (some topicUri) none

theorem same_u32_spec_w : type_of% (same_u32_spec (some 0#u32) none) :=
  same_u32_spec (some 0#u32) none

theorem same_status_spec_w : type_of% (same_status_spec (some code0) (some code5)) :=
  same_status_spec (some code0) (some code5)

theorem same_text_spec_w : type_of% (same_text_spec (some bsHost) none) :=
  same_text_spec (some bsHost) none

theorem same_encoding_spec_w : type_of% (same_encoding_spec none none) :=
  same_encoding_spec none none

theorem same_header_spec_w : type_of% (same_header_spec (some view) none) :=
  same_header_spec (some view) none

theorem copy_uuri_spec_w : type_of% (copy_uuri_spec (some topicUri)) :=
  copy_uuri_spec (some topicUri)

theorem attributes_eq_spec_w : type_of% (attributes_eq_spec ownedHeader ownedHeader) :=
  attributes_eq_spec ownedHeader ownedHeader

theorem from_ref_spec_w : type_of% (from_ref_spec 4#usize 4#usize view) :=
  from_ref_spec 4#usize 4#usize view

theorem as_attributes_ref_spec_w : type_of% (as_attributes_ref_spec ownedHeader) :=
  as_attributes_ref_spec ownedHeader

theorem kind_spec_w : type_of% (kind_spec ownedHeader) :=
  kind_spec ownedHeader

theorem id_spec_w : type_of% (id_spec ownedHeader) :=
  id_spec ownedHeader

theorem source_spec_w : type_of% (source_spec ownedHeader) :=
  source_spec ownedHeader

theorem sink_spec_w : type_of% (sink_spec ownedHeader) :=
  sink_spec ownedHeader

theorem priority_spec_w : type_of% (priority_spec ownedHeader) :=
  priority_spec ownedHeader

theorem ttl_spec_w : type_of% (ttl_spec ownedHeader) :=
  ttl_spec ownedHeader

theorem permission_level_spec_w : type_of% (permission_level_spec ownedHeader) :=
  permission_level_spec ownedHeader

theorem token_spec_w : type_of% (token_spec ownedHeader) :=
  token_spec ownedHeader

theorem expose_token_spec_w : type_of% (expose_token_spec ownedHeader) :=
  expose_token_spec ownedHeader

theorem owned_token_ct_eq_spec_w : type_of% (owned_token_ct_eq_spec ownedHeader bsHost) :=
  owned_token_ct_eq_spec ownedHeader bsHost

theorem header_expose_token_spec_w : type_of% (header_expose_token_spec view) :=
  header_expose_token_spec view

theorem header_token_ct_eq_spec_w : type_of% (header_token_ct_eq_spec view bsHost) :=
  header_token_ct_eq_spec view bsHost

theorem request_id_spec_w : type_of% (request_id_spec ownedHeader) :=
  request_id_spec ownedHeader

theorem commstatus_spec_w : type_of% (commstatus_spec ownedHeader) :=
  commstatus_spec ownedHeader

theorem traceparent_spec_w : type_of% (traceparent_spec ownedHeader) :=
  traceparent_spec ownedHeader

theorem encoding_spec_w : type_of% (encoding_spec ownedHeader) :=
  encoding_spec ownedHeader

theorem owned_validate_with_spec_w : type_of% (owned_validate_with_spec ownedHeader .KnownPrefix true) :=
  owned_validate_with_spec ownedHeader .KnownPrefix true

theorem owned_validate_spec_w : type_of% (owned_validate_spec ownedHeader true) :=
  owned_validate_spec ownedHeader true

theorem owned_is_valid_with_eq_w : type_of% (owned_is_valid_with_eq ownedHeader .KnownPrefix true) :=
  owned_is_valid_with_eq ownedHeader .KnownPrefix true

theorem owned_is_valid_eq_w : type_of% (owned_is_valid_eq ownedHeader true) :=
  owned_is_valid_eq ownedHeader true

theorem attributes_error_clone_spec_w : type_of% (attributes_error_clone_spec .TokenTooLong) :=
  attributes_error_clone_spec .TokenTooLong

theorem validation_error_clone_spec_w : type_of% (validation_error_clone_spec .MissingId) :=
  validation_error_clone_spec .MissingId

theorem is_rpc_priority_eq_w : type_of% (is_rpc_priority_eq 5#i32) :=
  is_rpc_priority_eq 5#i32

theorem is_known_priority_eq_w : type_of% (is_known_priority_eq 8#i32) :=
  is_known_priority_eq 8#i32

theorem source_role_eq_w : type_of% (source_role_eq .Request) :=
  source_role_eq .Request

theorem check_publish_sink_spec_w : type_of% (check_publish_sink_spec topicUri) :=
  check_publish_sink_spec topicUri

theorem check_priority_eq_w : type_of% (check_priority_eq view) :=
  check_priority_eq view

theorem check_source_eq_w : type_of% (check_source_eq view .Reply) :=
  check_source_eq view .Reply

theorem check_sink_eq_w : type_of% (check_sink_eq view .Method) :=
  check_sink_eq view .Method

theorem check_authority_sink_eq_w : type_of% (check_authority_sink_eq view) :=
  check_authority_sink_eq view

theorem check_no_reply_fields_eq_w : type_of% (check_no_reply_fields_eq view) :=
  check_no_reply_fields_eq view

theorem check_no_credentials_eq_w : type_of% (check_no_credentials_eq view) :=
  check_no_credentials_eq view

theorem check_event_fields_eq_w : type_of% (check_event_fields_eq view) :=
  check_event_fields_eq view

theorem check_request_fields_eq_w : type_of% (check_request_fields_eq view) :=
  check_request_fields_eq view

theorem check_response_fields_eq_w : type_of% (check_response_fields_eq view) :=
  check_response_fields_eq view

theorem check_kind_sink_eq_w : type_of% (check_kind_sink_eq view .Request) :=
  check_kind_sink_eq view .Request

theorem check_shape_spec_w : type_of% (check_shape_spec view) :=
  check_shape_spec view

theorem check_id_eq_w : type_of% (check_id_eq view) :=
  check_id_eq view

theorem check_traceparent_eq_w : type_of% (check_traceparent_eq view .KnownPrefix) :=
  check_traceparent_eq view .KnownPrefix

theorem check_encoding_eq_w : type_of% (check_encoding_eq view true) :=
  check_encoding_eq view true

theorem validate_with_spec_w : type_of% (validate_with_spec view .NonEmptyExtension true) :=
  validate_with_spec view .NonEmptyExtension true

theorem validate_spec_w : type_of% (validate_spec view true) :=
  validate_spec view true

theorem is_valid_with_eq_w : type_of% (is_valid_with_eq view .NonEmptyExtension true) :=
  is_valid_with_eq view .NonEmptyExtension true

theorem is_valid_eq_w : type_of% (is_valid_eq view true) :=
  is_valid_eq view true

theorem message_validate_with_spec_w : type_of% (message_validate_with_spec msg .KnownPrefix) :=
  message_validate_with_spec msg .KnownPrefix

theorem message_validate_spec_w : type_of% (message_validate_spec msg) :=
  message_validate_spec msg

theorem can_send_with_eq_w : type_of% (can_send_with_eq msg .KnownPrefix) :=
  can_send_with_eq msg .KnownPrefix

theorem can_send_eq_w : type_of% (can_send_eq msg) :=
  can_send_eq msg

theorem send_refusal_clone_spec_w : type_of% (send_refusal_clone_spec refusal7) :=
  send_refusal_clone_spec refusal7

theorem send_outcomes_clone_spec_w : type_of% (send_outcomes_clone_spec outcomes) :=
  send_outcomes_clone_spec outcomes

theorem accepted_spec_w : type_of% accepted_spec := accepted_spec

theorem send_decision_clone_spec_w : type_of% (send_decision_clone_spec (.Runtime refusal7)) :=
  send_decision_clone_spec (.Runtime refusal7)

theorem own_code_spec_w : type_of% (own_code_spec .OutOfRange .outOfRange trivial (by simp) (by simp)) :=
  own_code_spec .OutOfRange .outOfRange trivial (by simp) (by simp)

theorem decision_code_spec_w : type_of% (decision_code_spec (.Runtime refusal7) (.runtime (absRefusal refusal7.code refusal7_wf) 7) ⟨rfl, rfl⟩) :=
  decision_code_spec (.Runtime refusal7) (.runtime (absRefusal refusal7.code refusal7_wf) 7) ⟨rfl, rfl⟩

theorem decide_with_spec_w : type_of% (decide_with_spec .KnownPrefix msg outcomes (some (absRefusal refusal7.code refusal7_wf, 7)) none ⟨rfl, rfl⟩ trivial) :=
  decide_with_spec .KnownPrefix msg outcomes (some (absRefusal refusal7.code refusal7_wf, 7)) none ⟨rfl, rfl⟩ trivial

theorem decide_spec_w : type_of% (decide_spec msg outcomes (some (absRefusal refusal7.code refusal7_wf, 7)) none ⟨rfl, rfl⟩ trivial) :=
  decide_spec msg outcomes (some (absRefusal refusal7.code refusal7_wf, 7)) none ⟨rfl, rfl⟩ trivial

theorem message_type_as_wire_u8_spec_w : type_of% (message_type_as_wire_u8_spec .Publish) :=
  message_type_as_wire_u8_spec .Publish

theorem message_type_from_wire_u8_spec_w : type_of% (message_type_from_wire_u8_spec 1#u8) :=
  message_type_from_wire_u8_spec 1#u8

theorem token_empty_const_spec_w : type_of% (token_empty_const_spec 4#usize) :=
  token_empty_const_spec 4#usize

theorem trace_empty_const_spec_w : type_of% (trace_empty_const_spec 4#usize) :=
  trace_empty_const_spec 4#usize

theorem owned_empty_const_spec_w : type_of% (owned_empty_const_spec 4#usize 4#usize) :=
  owned_empty_const_spec 4#usize 4#usize

end UpCoreAttributes.Witness
