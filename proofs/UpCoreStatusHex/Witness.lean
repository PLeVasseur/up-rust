-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHexAllProofs

/-!
# Non-vacuity witnesses

Every headline theorem is applied to concrete extracted values. Each witness theorem's proof term
is the headline applied to those arguments, with every premise discharged by `decide`, so the
premises are inhabited and the theorem is not vacuous. `up proofs` checks the shape of each
witness in the kernel sweep; the `example`s at the end restate the three premise-bearing cases.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex.Headline

namespace UpCoreStatusHex.Witness

/-- The ASCII text `7F`. -/
def text7F : Slice U8 := Slice.from [55#u8, 70#u8] (by scalar_tac)
/-- The ASCII text `G0`, which is not hexadecimal. -/
def textG : Slice U8 := Slice.from [71#u8, 48#u8] (by scalar_tac)
/-- The single byte `0xab`. -/
def bytesAB : Slice U8 := Slice.from [171#u8] (by scalar_tac)
/-- A three-byte output buffer. -/
def out3 : Slice U8 := Slice.from [0#u8, 0#u8, 0#u8] (by scalar_tac)
/-- A one-byte output buffer. -/
def out1 : Slice U8 := Slice.from [0#u8] (by scalar_tac)
/-- The digit pair `7F` as a Rust `[u8; 2]`. -/
def pair7F : Array U8 2#usize := Array.make 2#usize [55#u8, 70#u8]
/-- The UTF-8 message `hi`. -/
def msgHi : Str := (Slice.from [104#u8, 105#u8] (by scalar_tac) : Slice U8)
/-- One detail payload. -/
def details1 : Slice (Slice U8) := Slice.from [text7F] (by scalar_tac)
/-- The status numbers `5` (`NOT_FOUND`) and `0` (`OK`). -/
def code5 : status.UStatusCode := { raw := 5#i32 }
/-- See `code5`. -/
def code0 : status.UStatusCode := { raw := 0#i32 }
/-- A refusal holding `ABORTED`. -/
def refusalAborted : status.RefusalCode := { refused_code := status.UCode.Aborted }
/-- A status with a number, a message and one detail. -/
def status5 : status.UStatus :=
  { status_code := code5, developer_message := some msgHi, detail_payloads := details1 }

theorem hex_error_clone_w : type_of% (hex_error_clone_refines hex.HexError.InvalidDigit) :=
  hex_error_clone_refines hex.HexError.InvalidDigit

theorem hex_error_eq_w : type_of% (hex_error_eq_refines hex.HexError.InvalidDigit hex.HexError.InvalidDigit) :=
  hex_error_eq_refines hex.HexError.InvalidDigit hex.HexError.InvalidDigit

theorem digit_w : type_of% (digit_refines true 11#u8 (by decide)) :=
  digit_refines true 11#u8 (by decide)

theorem encode_nibble_lower_w : type_of% (encode_nibble_lower_refines 11#u8) :=
  encode_nibble_lower_refines 11#u8

theorem encode_nibble_upper_w : type_of% (encode_nibble_upper_refines 16#u8) :=
  encode_nibble_upper_refines 16#u8

theorem encode_byte_lower_w : type_of% (encode_byte_lower_refines 171#u8) :=
  encode_byte_lower_refines 171#u8

theorem encode_byte_upper_w : type_of% (encode_byte_upper_refines 10#u8) :=
  encode_byte_upper_refines 10#u8

theorem decode_nibble_w : type_of% (decode_nibble_refines 70#u8) :=
  decode_nibble_refines 70#u8

theorem decode_byte_w : type_of% (decode_byte_refines pair7F) :=
  decode_byte_refines pair7F

theorem encode_lower_into_w : type_of% (encode_lower_into_refines bytesAB out3) :=
  encode_lower_into_refines bytesAB out3

theorem pair_at_w : type_of% (pair_at_refines text7F 0#usize (by decide) (by decide)) :=
  pair_at_refines text7F 0#usize (by decide) (by decide)

theorem check_digits_w : type_of% (check_digits_refines text7F) :=
  check_digits_refines text7F

theorem decode_into_w : type_of% (decode_into_refines text7F out1) :=
  decode_into_refines text7F out1

theorem decode_bounded_w : type_of% (decode_bounded_refines text7F 4#usize (by decide)) :=
  decode_bounded_refines text7F 4#usize (by decide)

theorem decode_u16_w : type_of% (decode_u16_refines text7F) :=
  decode_u16_refines text7F

theorem decode_u32_w : type_of% (decode_u32_refines textG) :=
  decode_u32_refines textG

theorem encode_u16_short_upper_w : type_of% (encode_u16_short_upper_refines 427#u16) :=
  encode_u16_short_upper_refines 427#u16

theorem ucode_clone_w : type_of% (ucode_clone_refines status.UCode.NotFound) :=
  ucode_clone_refines status.UCode.NotFound

theorem to_i32_w : type_of% (to_i32_refines status.UCode.NotFound) :=
  to_i32_refines status.UCode.NotFound

theorem from_i32_w : type_of% (from_i32_refines 5#i32) :=
  from_i32_refines 5#i32

theorem is_ok_w : type_of% (is_ok_refines status.UCode.Ok) :=
  is_ok_refines status.UCode.Ok

theorem as_str_w : type_of% (as_str_refines status.UCode.NotFound) :=
  as_str_refines status.UCode.NotFound

theorem ucode_eq_w : type_of% (ucode_eq_refines status.UCode.Ok status.UCode.Cancelled) :=
  ucode_eq_refines status.UCode.Ok status.UCode.Cancelled

theorem status_code_clone_w : type_of% (status_code_clone_refines code5) :=
  status_code_clone_refines code5

theorem status_code_from_raw_w : type_of% (status_code_from_raw_refines 5#i32) :=
  status_code_from_raw_refines 5#i32

theorem status_code_from_code_w : type_of% (status_code_from_code_refines status.UCode.Aborted) :=
  status_code_from_code_refines status.UCode.Aborted

theorem status_code_raw_code_w : type_of% (status_code_raw_code_refines code5) :=
  status_code_raw_code_refines code5

theorem status_code_canonical_code_w : type_of% (status_code_canonical_code_refines code5) :=
  status_code_canonical_code_refines code5

theorem status_code_is_ok_w : type_of% (status_code_is_ok_refines code0) :=
  status_code_is_ok_refines code0

theorem status_code_from_w : type_of% (status_code_from_refines status.UCode.Aborted) :=
  status_code_from_refines status.UCode.Aborted

theorem status_code_eq_w : type_of% (status_code_eq_refines code5 code0) :=
  status_code_eq_refines code5 code0

theorem refusal_clone_w : type_of% (refusal_clone_refines refusalAborted) :=
  refusal_clone_refines refusalAborted

theorem refusal_from_code_w : type_of% (refusal_from_code_refines status.UCode.Aborted) :=
  refusal_from_code_refines status.UCode.Aborted

theorem refusal_code_w : type_of% (refusal_code_refines refusalAborted) :=
  refusal_code_refines refusalAborted

theorem refusal_eq_w : type_of% (refusal_eq_refines refusalAborted refusalAborted) :=
  refusal_eq_refines refusalAborted refusalAborted

theorem ustatus_clone_w : type_of% (ustatus_clone_refines status5) :=
  ustatus_clone_refines status5

theorem ustatus_from_code_w : type_of% (ustatus_from_code_refines status.UCode.NotFound) :=
  ustatus_from_code_refines status.UCode.NotFound

theorem ustatus_success_w : type_of% (ustatus_success_refines) :=
  ustatus_success_refines

theorem ustatus_with_message_w : type_of% (ustatus_with_message_refines status.UCode.NotFound msgHi) :=
  ustatus_with_message_refines status.UCode.NotFound msgHi

theorem ustatus_from_raw_w : type_of% (ustatus_from_raw_refines 5#i32 (some msgHi)) :=
  ustatus_from_raw_refines 5#i32 (some msgHi)

theorem ustatus_with_details_w : type_of% (ustatus_with_details_refines code5 (some msgHi) details1) :=
  ustatus_with_details_refines code5 (some msgHi) details1

theorem ustatus_code_w : type_of% (ustatus_code_refines status5) :=
  ustatus_code_refines status5

theorem ustatus_raw_code_w : type_of% (ustatus_raw_code_refines status5) :=
  ustatus_raw_code_refines status5

theorem ustatus_canonical_code_w : type_of% (ustatus_canonical_code_refines status5) :=
  ustatus_canonical_code_refines status5

theorem ustatus_is_ok_w : type_of% (ustatus_is_ok_refines status5) :=
  ustatus_is_ok_refines status5

theorem ustatus_message_w : type_of% (ustatus_message_refines status5) :=
  ustatus_message_refines status5

theorem ustatus_details_w : type_of% (ustatus_details_refines status5) :=
  ustatus_details_refines status5

theorem ustatus_into_result_w : type_of% (ustatus_into_result_refines status5) :=
  ustatus_into_result_refines status5

theorem bytes_eq_w : type_of% (bytes_eq_refines text7F textG) :=
  bytes_eq_refines text7F textG

theorem details_eq_w : type_of% (details_eq_refines details1 details1) :=
  details_eq_refines details1 details1

def changedDetail : Slice (Slice U8) := Slice.from [textG] (by scalar_tac)
def extraDetail : Slice (Slice U8) := Slice.from [text7F, textG] (by scalar_tac)

theorem details_eq_byte_mismatch_w : type_of% (details_eq_refines details1 changedDetail) :=
  details_eq_refines details1 changedDetail

theorem details_eq_length_mismatch_w : type_of% (details_eq_refines details1 extraDetail) :=
  details_eq_refines details1 extraDetail

theorem message_eq_w : type_of% (message_eq_refines (some msgHi) none) :=
  message_eq_refines (some msgHi) none

theorem ustatus_eq_w : type_of% (ustatus_eq_refines status5 status5) :=
  ustatus_eq_refines status5 status5

theorem as_bytes_w : type_of% (as_bytes_refines msgHi) :=
  as_bytes_refines msgHi

def nz5 : status.NonZeroStatusCode := { raw := 5#i32 }

theorem fault_class_clone_w : type_of% (fault_class_clone_spec .Transient) :=
  fault_class_clone_spec .Transient

theorem nonzero_status_code_clone_w : type_of% (nonzero_status_code_clone_spec nz5) :=
  nonzero_status_code_clone_spec nz5

theorem nonzero_accessors_w : type_of% (nonzero_accessors_spec nz5) :=
  nonzero_accessors_spec nz5

theorem nonzero_fault_class_w : type_of% (nonzero_fault_class_spec nz5) :=
  nonzero_fault_class_spec nz5

theorem status_code_refusal_and_nonzero_w : type_of% (status_code_refusal_and_nonzero_spec code5) :=
  status_code_refusal_and_nonzero_spec code5

theorem status_code_fault_class_w : type_of% (status_code_fault_class_spec code5) :=
  status_code_fault_class_spec code5

theorem ustatus_with_code_message_w : type_of% (ustatus_with_code_message_spec code5 msgHi) :=
  ustatus_with_code_message_spec code5 msgHi


/-! The premise-bearing headlines, restated as `example`s with every premise discharged. -/

example : ∃ r, hex.digit true 11#u8 = ok r ∧
    r.val = (UPProtocol.Basics.Hex.digit true (Fin.ofNat 16 (11#u8 : U8).val)).toNat :=
  digit_refines true 11#u8 (by decide)

example : (2 * (0#usize : Usize).val + 1 < text7F.length) ∧
    (absChars text7F.val).all Char.isHexDigit = true := ⟨by decide, by decide⟩

example : ∃ r, hex.decode_bounded text7F 4#usize = ok r ∧
    ((okValue r).map (·.val) = UPProtocol.Basics.Hex.read? 4 (absChars text7F.val) ∧
      errValue r = fieldError 4 (absChars text7F.val) ∧
      ∀ v ∈ okValue r, v.val < 16 ^ text7F.length ∧ text7F.length ≤ 4) :=
  decode_bounded_refines text7F 4#usize (by decide)

end UpCoreStatusHex.Witness
