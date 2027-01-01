-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Witness
import UpCoreUri.NonVacuity

/-!
# Non-vacuity witnesses for `up-core`

This is the slice's witness module. It imports `UpCoreUuid.Witness` (and, through it,
`UpCoreStatusHex.Witness`) and adds one witness per `uri` headline: each witness theorem's proof
term is the headline applied to concrete extracted values, with every premise discharged on those
values, so the premises are inhabited and no theorem is vacuous. `up proofs` checks the shape of
each witness in the kernel sweep. `UpCoreUri.NonVacuity` (imported here) instantiates the
per-function triples on rows of the upstream UUri Gherkin features.
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri.Witness
open UpCoreStatusHex UpCoreUri UpCoreUri.Headline

/-- `vcu` -/
def bsHost : Slice U8 := Slice.from [118#u8, 99#u8, 117#u8] (by scalar_tac)
/-- `192.168.1.1` -/
def bsV4 : Slice U8 := Slice.from [49#u8, 57#u8, 50#u8, 46#u8, 49#u8, 54#u8, 56#u8, 46#u8, 49#u8, 46#u8, 49#u8] (by scalar_tac)
/-- `::1` -/
def bsV6 : Slice U8 := Slice.from [58#u8, 58#u8, 49#u8] (by scalar_tac)
/-- `v1.x` -/
def bsFut : Slice U8 := Slice.from [118#u8, 49#u8, 46#u8, 120#u8] (by scalar_tac)
/-- `up://vcu/A/1/1/8001` -/
def bsUri : Slice U8 := Slice.from [117#u8, 112#u8, 58#u8, 47#u8, 47#u8, 118#u8, 99#u8, 117#u8, 47#u8, 65#u8, 47#u8, 49#u8, 47#u8, 49#u8, 47#u8, 56#u8, 48#u8, 48#u8, 49#u8] (by scalar_tac)
/-- A zero buffer of authority capacity. -/
def buf128 : Array U8 128#usize := Array.make 128#usize (List.replicate 128 0#u8)
/-- A zero buffer of URI text capacity. -/
def buf160 : Array U8 160#usize := Array.make 160#usize (List.replicate 160 0#u8)
/-- The slash-offset scratch array of `parse_bytes`. -/
def slashes6 : Array Usize 6#usize := Array.make 6#usize (List.replicate 6 0#usize)
/-- The local (empty) authority. -/
def authEmpty : uri.AuthorityName := ⟨buf128, 0#u8⟩
/-- The authority `vcu`. -/
def authHost : uri.AuthorityName :=
  ⟨Array.make 128#usize ([118#u8, 99#u8, 117#u8] ++ List.replicate 125 0#u8), 3#u8⟩
/-- uEntity type `0xA`, instance `1`. -/
def entity : uri.EntityId := ⟨65546#u32⟩
/-- `up:/A/1/1/8001` -/
def addr : uri.UUri := ⟨authEmpty, entity, 1#u8, 32769#u16⟩
/-- `up://*/FFFF/FFFF/FF/FFFF` -/
def addrAny : uri.UUri := ⟨⟨Array.make 128#usize (42#u8 :: List.replicate 127 0#u8), 1#u8⟩,
  ⟨4294967295#u32⟩, 255#u8, 65535#u16⟩
/-- `vcu/A/1/1/8001` as a borrowed view. -/
def addrRef : uri.UUriRef := ⟨bsHost, entity, 1#u8, 32769#u16⟩
/-- An empty rendered-text buffer. -/
def textBuf : uri.render.UriTextBuf := ⟨buf160, 0#u8⟩

theorem is_utf8_cont_refines_w : type_of% (is_utf8_cont_refines 97#u8) :=
  is_utf8_cont_refines 97#u8

theorem is_valid_utf8_range_refines_w : type_of% (is_valid_utf8_range_refines bsUri 0#usize 3#usize) :=
  is_valid_utf8_range_refines bsUri 0#usize 3#usize

theorem is_valid_utf8_refines_w : type_of% (is_valid_utf8_refines bsHost) :=
  is_valid_utf8_refines bsHost

theorem copy_authority_range_refines_w : type_of% (copy_authority_range_refines bsUri 0#usize 3#usize) :=
  copy_authority_range_refines bsUri 0#usize 3#usize

theorem write_byte_refines_w : type_of% (write_byte_refines buf160 0#usize 85#u8 (by decide)) :=
  write_byte_refines buf160 0#usize 85#u8 (by decide)

theorem byte_or_refines_w : type_of% (byte_or_refines bsHost 1#usize 0#u8) :=
  byte_or_refines bsHost 1#usize 0#u8

theorem array_byte_or_getD_refines_w : type_of% (array_byte_or_getD_refines buf160 3#usize 7#u8) :=
  array_byte_or_getD_refines buf160 3#usize 7#u8

theorem write_usize_refines_w : type_of% (write_usize_refines slashes6 0#usize 7#usize (by decide)) :=
  write_usize_refines slashes6 0#usize 7#usize (by decide)

theorem read_usize_or_refines_w : type_of% (read_usize_or_refines slashes6 0#usize (by decide)) :=
  read_usize_or_refines slashes6 0#usize (by decide)

theorem is_ascii_lower_refines_w : type_of% (is_ascii_lower_refines 97#u8) :=
  is_ascii_lower_refines 97#u8

theorem is_ascii_digit_refines_w : type_of% (is_ascii_digit_refines 97#u8) :=
  is_ascii_digit_refines 97#u8

theorem is_ascii_upper_refines_w : type_of% (is_ascii_upper_refines 97#u8) :=
  is_ascii_upper_refines 97#u8

theorem is_hex_digit_refines_w : type_of% (is_hex_digit_refines 97#u8) :=
  is_hex_digit_refines 97#u8

theorem hex_nibble_value_refines_w : type_of% (hex_nibble_value_refines 65#u8 (by decide)) :=
  hex_nibble_value_refines 65#u8 (by decide)

theorem is_host_char_refines_w : type_of% (is_host_char_refines 97#u8) :=
  is_host_char_refines 97#u8

theorem is_ipv_future_tail_char_refines_w : type_of% (is_ipv_future_tail_char_refines 97#u8) :=
  is_ipv_future_tail_char_refines 97#u8

theorem is_valid_ipv4_octet_range_refines_w : type_of% (is_valid_ipv4_octet_range_refines bsV4 0#usize 7#usize) :=
  is_valid_ipv4_octet_range_refines bsV4 0#usize 7#usize

theorem is_valid_ipv4_range_refines_w : type_of% (is_valid_ipv4_range_refines bsV4 0#usize 7#usize) :=
  is_valid_ipv4_range_refines bsV4 0#usize 7#usize

theorem is_valid_h16_range_refines_w : type_of% (is_valid_h16_range_refines bsV6 0#usize 3#usize) :=
  is_valid_h16_range_refines bsV6 0#usize 3#usize

theorem count_ipv6_groups_range_refines_w : type_of% (count_ipv6_groups_range_refines bsV6 0#usize 3#usize true) :=
  count_ipv6_groups_range_refines bsV6 0#usize 3#usize true

theorem find_double_colon_refines_w : type_of% (find_double_colon_refines bsV6 0#usize 0#usize (Nat.le_refl _) (Nat.zero_le _)) :=
  find_double_colon_refines bsV6 0#usize 0#usize (Nat.le_refl _) (Nat.zero_le _)

theorem is_valid_ipv6_range_refines_w : type_of% (is_valid_ipv6_range_refines bsV6 0#usize 3#usize) :=
  is_valid_ipv6_range_refines bsV6 0#usize 3#usize

theorem is_valid_ipv_future_range_refines_w : type_of% (is_valid_ipv_future_range_refines bsFut 0#usize 4#usize) :=
  is_valid_ipv_future_range_refines bsFut 0#usize 4#usize

theorem is_valid_host_range_refines_w : type_of% (is_valid_host_range_refines bsHost 0#usize 3#usize) :=
  is_valid_host_range_refines bsHost 0#usize 3#usize

theorem is_valid_host_refines_w : type_of% (is_valid_host_refines bsHost) :=
  is_valid_host_refines bsHost

theorem authority_name_clone_refines_w : type_of% (authority_name_clone_refines authHost) :=
  authority_name_clone_refines authHost

theorem AuthorityName_empty_refines_w : type_of% (AuthorityName.empty_refines) :=
  AuthorityName.empty_refines

theorem AuthorityName_wildcard_refines_w : type_of% (AuthorityName.wildcard_refines) :=
  AuthorityName.wildcard_refines

theorem AuthorityName_from_utf8_bytes_refines_w : type_of% (AuthorityName.from_utf8_bytes_refines bsHost) :=
  AuthorityName.from_utf8_bytes_refines bsHost

theorem AuthorityName_from_valid_bytes_refines_w : type_of% (AuthorityName.from_valid_bytes_refines bsHost) :=
  AuthorityName.from_valid_bytes_refines bsHost

theorem AuthorityName_len_refines_w : type_of% (AuthorityName.len_refines authHost) :=
  AuthorityName.len_refines authHost

theorem AuthorityName_is_empty_refines_w : type_of% (AuthorityName.is_empty_refines authHost) :=
  AuthorityName.is_empty_refines authHost

theorem AuthorityName_is_wildcard_refines_w : type_of% (AuthorityName.is_wildcard_refines authHost) :=
  AuthorityName.is_wildcard_refines authHost

theorem AuthorityName_as_bytes_refines_w : type_of% (AuthorityName.as_bytes_refines authHost) :=
  AuthorityName.as_bytes_refines authHost

theorem AuthorityName_as_str_refines_w : type_of% (AuthorityName.as_str_refines authHost) :=
  AuthorityName.as_str_refines authHost

theorem AuthorityName_is_valid_refines_w : type_of% (AuthorityName.is_valid_refines authHost) :=
  AuthorityName.is_valid_refines authHost

theorem AuthorityName_from_str_refines_w : type_of% (AuthorityName.from_str_refines bsHost) :=
  AuthorityName.from_str_refines bsHost

theorem AuthorityName_eq_refines_w : type_of% (AuthorityName.eq_refines authHost authHost) :=
  AuthorityName.eq_refines authHost authHost

theorem uuri_error_clone_refines_w : type_of% (uuri_error_clone_refines UpCoreStatusHex.uri.UUriError.InvalidSyntax) :=
  uuri_error_clone_refines UpCoreStatusHex.uri.UUriError.InvalidSyntax

theorem UUriError_code_refines_w : type_of% (UUriError.code_refines UpCoreStatusHex.uri.UUriError.InvalidSyntax) :=
  UUriError.code_refines UpCoreStatusHex.uri.UUriError.InvalidSyntax

theorem UUriError_eq_refines_w : type_of% (UUriError.eq_refines UpCoreStatusHex.uri.UUriError.InvalidSyntax UpCoreStatusHex.uri.UUriError.InvalidSyntax) :=
  UUriError.eq_refines UpCoreStatusHex.uri.UUriError.InvalidSyntax UpCoreStatusHex.uri.UUriError.InvalidSyntax

theorem entity_id_clone_refines_w : type_of% (entity_id_clone_refines entity) :=
  entity_id_clone_refines entity

theorem EntityId_any_refines_w : type_of% (EntityId.any_refines) :=
  EntityId.any_refines

theorem EntityId_from_packed_refines_w : type_of% (EntityId.from_packed_refines 65546#u32) :=
  EntityId.from_packed_refines 65546#u32

theorem EntityId_from_parts_refines_w : type_of% (EntityId.from_parts_refines 10#u16 1#u16) :=
  EntityId.from_parts_refines 10#u16 1#u16

theorem EntityId_try_from_u64_parts_refines_w : type_of% (EntityId.try_from_u64_parts_refines 10#u64 1#u64) :=
  EntityId.try_from_u64_parts_refines 10#u64 1#u64

theorem EntityId_as_u32_refines_w : type_of% (EntityId.as_u32_refines entity) :=
  EntityId.as_u32_refines entity

theorem EntityId_type_id_refines_w : type_of% (EntityId.type_id_refines entity) :=
  EntityId.type_id_refines entity

theorem EntityId_instance_id_refines_w : type_of% (EntityId.instance_id_refines entity) :=
  EntityId.instance_id_refines entity

theorem EntityId_has_wildcard_type_refines_w : type_of% (EntityId.has_wildcard_type_refines entity) :=
  EntityId.has_wildcard_type_refines entity

theorem EntityId_has_wildcard_instance_refines_w : type_of% (EntityId.has_wildcard_instance_refines entity) :=
  EntityId.has_wildcard_instance_refines entity

theorem EntityId_is_valid_refines_w : type_of% (EntityId.is_valid_refines entity) :=
  EntityId.is_valid_refines entity

theorem EntityId_eq_refines_w : type_of% (EntityId.eq_refines entity entity) :=
  EntityId.eq_refines entity entity

theorem uuri_clone_refines_w : type_of% (uuri_clone_refines addr) :=
  uuri_clone_refines addr

theorem UUri_any_refines_w : type_of% (UUri.any_refines) :=
  UUri.any_refines

theorem UUri_new_refines_w : type_of% (UUri.new_refines authEmpty entity 1#u8 32769#u16) :=
  (UUri.new_refines authEmpty entity 1#u8 32769#u16 :)

theorem UUri_from_packed_fields_refines_w : type_of% (UUri.from_packed_fields_refines authEmpty entity 1#u8 32769#u16) :=
  UUri.from_packed_fields_refines authEmpty entity 1#u8 32769#u16

theorem UUri_try_from_fields_refines_w : type_of% (UUri.try_from_fields_refines authEmpty 10#u64 1#u64 1#u64 32769#u64) :=
  UUri.try_from_fields_refines authEmpty 10#u64 1#u64 1#u64 32769#u64

theorem UUri_authority_refines_w : type_of% (UUri.authority_refines addr) :=
  UUri.authority_refines addr

theorem UUri_authority_bytes_refines_w : type_of% (UUri.authority_bytes_refines addr) :=
  UUri.authority_bytes_refines addr

theorem UUri_entity_id_refines_w : type_of% (UUri.entity_id_refines addr) :=
  UUri.entity_id_refines addr

theorem UUri_uentity_id_refines_w : type_of% (UUri.uentity_id_refines addr) :=
  UUri.uentity_id_refines addr

theorem UUri_uentity_type_id_refines_w : type_of% (UUri.uentity_type_id_refines addr) :=
  UUri.uentity_type_id_refines addr

theorem UUri_uentity_instance_id_refines_w : type_of% (UUri.uentity_instance_id_refines addr) :=
  UUri.uentity_instance_id_refines addr

theorem UUri_uentity_major_version_refines_w : type_of% (UUri.uentity_major_version_refines addr) :=
  UUri.uentity_major_version_refines addr

theorem UUri_resource_id_refines_w : type_of% (UUri.resource_id_refines addr) :=
  UUri.resource_id_refines addr

theorem UUri_to_uri_ref_refines_w : type_of% (UUri.to_uri_ref_refines addr) :=
  UUri.to_uri_ref_refines addr

theorem UUri_is_valid_refines_w : type_of% (UUri.is_valid_refines addr) :=
  UUri.is_valid_refines addr

theorem UUri_validate_refines_w : type_of% (UUri.validate_refines addr) :=
  UUri.validate_refines addr

theorem UUri_has_unnamed_authority_refines_w : type_of% (UUri.has_unnamed_authority_refines addr) :=
  UUri.has_unnamed_authority_refines addr

theorem UUri_has_wildcard_authority_refines_w : type_of% (UUri.has_wildcard_authority_refines addr) :=
  UUri.has_wildcard_authority_refines addr

theorem UUri_has_wildcard_entity_type_refines_w : type_of% (UUri.has_wildcard_entity_type_refines addr) :=
  UUri.has_wildcard_entity_type_refines addr

theorem UUri_has_wildcard_entity_instance_refines_w : type_of% (UUri.has_wildcard_entity_instance_refines addr) :=
  UUri.has_wildcard_entity_instance_refines addr

theorem UUri_has_wildcard_version_refines_w : type_of% (UUri.has_wildcard_version_refines addr) :=
  UUri.has_wildcard_version_refines addr

theorem UUri_has_wildcard_resource_id_refines_w : type_of% (UUri.has_wildcard_resource_id_refines addr) :=
  UUri.has_wildcard_resource_id_refines addr

theorem UUri_is_wildcard_refines_w : type_of% (UUri.is_wildcard_refines addr) :=
  UUri.is_wildcard_refines addr

theorem UUri_is_concrete_refines_w : type_of% (UUri.is_concrete_refines addr) :=
  UUri.is_concrete_refines addr

theorem UUri_is_rpc_method_refines_w : type_of% (UUri.is_rpc_method_refines addr) :=
  UUri.is_rpc_method_refines addr

theorem UUri_is_rpc_response_refines_w : type_of% (UUri.is_rpc_response_refines addr) :=
  UUri.is_rpc_response_refines addr

theorem UUri_is_event_refines_w : type_of% (UUri.is_event_refines addr) :=
  UUri.is_event_refines addr

theorem UUri_is_notification_destination_refines_w : type_of% (UUri.is_notification_destination_refines addr) :=
  UUri.is_notification_destination_refines addr

theorem UUri_eq_refines_w : type_of% (UUri.eq_refines addr addrAny) :=
  UUri.eq_refines addr addrAny

theorem uuri_ref_clone_refines_w : type_of% (uuri_ref_clone_refines addrRef) :=
  uuri_ref_clone_refines addrRef

theorem UUriRef_try_from_parts_refines_w : type_of% (UUriRef.try_from_parts_refines bsHost entity 1#u8 32769#u16) :=
  UUriRef.try_from_parts_refines bsHost entity 1#u8 32769#u16

theorem UUriRef_authority_bytes_refines_w : type_of% (UUriRef.authority_bytes_refines addrRef) :=
  UUriRef.authority_bytes_refines addrRef

theorem UUriRef_entity_id_refines_w : type_of% (UUriRef.entity_id_refines addrRef) :=
  UUriRef.entity_id_refines addrRef

theorem UUriRef_uentity_type_id_refines_w : type_of% (UUriRef.uentity_type_id_refines addrRef) :=
  UUriRef.uentity_type_id_refines addrRef

theorem UUriRef_uentity_instance_id_refines_w : type_of% (UUriRef.uentity_instance_id_refines addrRef) :=
  UUriRef.uentity_instance_id_refines addrRef

theorem UUriRef_uentity_major_version_refines_w : type_of% (UUriRef.uentity_major_version_refines addrRef) :=
  UUriRef.uentity_major_version_refines addrRef

theorem UUriRef_resource_id_refines_w : type_of% (UUriRef.resource_id_refines addrRef) :=
  UUriRef.resource_id_refines addrRef

theorem UUriRef_is_valid_refines_w : type_of% (UUriRef.is_valid_refines addrRef) :=
  UUriRef.is_valid_refines addrRef

theorem UUriRef_validate_refines_w : type_of% (UUriRef.validate_refines addrRef) :=
  UUriRef.validate_refines addrRef

theorem UUriRef_to_owned_uuri_refines_w : type_of% (UUriRef.to_owned_uuri_refines addrRef) :=
  UUriRef.to_owned_uuri_refines addrRef

theorem UUriRef_from_refines_w : type_of% (UUriRef.from_refines addr) :=
  UUriRef.from_refines addr

theorem UUri_from_refines_w : type_of% (UUri.from_refines addrRef) :=
  UUri.from_refines addrRef

theorem UUriRef_matches_refines_w : type_of% (UUriRef.matches_refines addrRef addrRef) :=
  UUriRef.matches_refines addrRef addrRef

theorem UUri_matches_refines_w : type_of% (UUri.matches_refines addr addrAny) :=
  UUri.matches_refines addr addrAny

theorem filter_UUri_checked_match_refines_w : type_of% (filter.UUri.checked_match_refines addr addrAny) :=
  filter.UUri.checked_match_refines addr addrAny

theorem is_valid_scheme_range_refines_w : type_of% (is_valid_scheme_range_refines bsUri 0#usize 3#usize) :=
  is_valid_scheme_range_refines bsUri 0#usize 3#usize

theorem parse_hex_u16_range_refines_w : type_of% (parse_hex_u16_range_refines bsUri 6#usize 7#usize 4#usize) :=
  parse_hex_u16_range_refines bsUri 6#usize 7#usize 4#usize

theorem parse_bytes_refines_w : type_of% (parse_bytes_refines bsUri) :=
  parse_bytes_refines bsUri

theorem parse_UUri_parse_refines_w : type_of% (parse.UUri.parse_refines bsUri) :=
  parse.UUri.parse_refines bsUri

theorem UUri_from_str_refines_w : type_of% (UUri.from_str_refines bsUri) :=
  UUri.from_str_refines bsUri

theorem uri_text_buf_clone_refines_w : type_of% (uri_text_buf_clone_refines textBuf) :=
  uri_text_buf_clone_refines textBuf

theorem UriTextBuf_from_bytes_refines_w : type_of% (UriTextBuf.from_bytes_refines bsUri) :=
  UriTextBuf.from_bytes_refines bsUri

theorem UriTextBuf_len_refines_w : type_of% (UriTextBuf.len_refines textBuf) :=
  UriTextBuf.len_refines textBuf

theorem UriTextBuf_is_empty_refines_w : type_of% (UriTextBuf.is_empty_refines textBuf) :=
  UriTextBuf.is_empty_refines textBuf

theorem UriTextBuf_as_bytes_refines_w : type_of% (UriTextBuf.as_bytes_refines textBuf) :=
  UriTextBuf.as_bytes_refines textBuf

theorem UriTextBuf_as_str_refines_w : type_of% (UriTextBuf.as_str_refines textBuf) :=
  UriTextBuf.as_str_refines textBuf

theorem write_slash_hex_u16_refines_w :
    type_of% (write_slash_hex_u16_refines bsUri 0#usize 41467#u16 (by decide)) :=
  write_slash_hex_u16_refines bsUri 0#usize 41467#u16 (by decide)

theorem render_parts_into_refines_w :
    type_of% (render_parts_into_refines bsHost entity 1#u8 32769#u16 (Array.to_slice buf160)) :=
  render_parts_into_refines bsHost entity 1#u8 32769#u16 (Array.to_slice buf160)

theorem UUri_render_into_refines_w :
    type_of% (UUri.render_into_refines addr (Array.to_slice buf160)) :=
  UUri.render_into_refines addr (Array.to_slice buf160)

theorem UUriRef_render_into_refines_w :
    type_of% (UUriRef.render_into_refines addrRef (Array.to_slice buf160)) :=
  UUriRef.render_into_refines addrRef (Array.to_slice buf160)

theorem UUri_to_uri_text_refines_w : type_of% (UUri.to_uri_text_refines addr) :=
  UUri.to_uri_text_refines addr

theorem from_utf8_parse_uuri_spec_w : type_of% (from_utf8_parse_uuri_spec bsUri) :=
  from_utf8_parse_uuri_spec bsUri

end UpCoreUri.Witness
