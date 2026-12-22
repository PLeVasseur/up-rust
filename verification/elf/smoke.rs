// SPDX-License-Identifier: Apache-2.0
//! QEMU smoke for up-core C4: the slice's tests/hex.rs and tests/status.rs assertions, ported to
//! a no_std check callback (`check(name, ok)`). Executed only under emulation (QEMU_EMULATED_ONLY).
use up_core::hex::{
    decode_byte, decode_into, decode_nibble, decode_u16, decode_u32, encode_byte_lower,
    encode_byte_upper, encode_lower_into, encode_nibble_lower, encode_nibble_upper,
    encode_u16_short_upper,
};
use up_core::{HexError, RefusalCode, UCode, UStatus, UStatusCode};

const NAMES: [&str; 17] = [
    "OK", "CANCELLED", "UNKNOWN", "INVALID_ARGUMENT", "DEADLINE_EXCEEDED", "NOT_FOUND",
    "ALREADY_EXISTS", "PERMISSION_DENIED", "RESOURCE_EXHAUSTED", "FAILED_PRECONDITION", "ABORTED",
    "OUT_OF_RANGE", "UNIMPLEMENTED", "INTERNAL", "UNAVAILABLE", "DATA_LOSS", "UNAUTHENTICATED",
];

pub fn uvh_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    // hex::nibbles_and_bytes
    for byte in 0..=u8::MAX {
        let valid = byte.is_ascii_hexdigit();
        check("decode_nibble validity", decode_nibble(byte).is_ok() == valid);
        if !valid {
            check("decode_nibble invalid", decode_nibble(byte) == Err(HexError::InvalidDigit));
        }
        let (lower, upper) = (encode_byte_lower(byte), encode_byte_upper(byte));
        check("byte lower round trip", decode_byte(lower) == Ok(byte));
        check("byte upper round trip", decode_byte(upper) == Ok(byte));
        check("lower alphabet", lower.iter().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
        check("upper alphabet", upper.iter().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()));
        if byte <= 0x0f {
            check("nibble lower", encode_nibble_lower(byte).and_then(decode_nibble) == Ok(byte));
            check("nibble upper", encode_nibble_upper(byte).and_then(decode_nibble) == Ok(byte));
        } else {
            check("nibble lower range", encode_nibble_lower(byte) == Err(HexError::NibbleOutOfRange));
            check("nibble upper range", encode_nibble_upper(byte) == Err(HexError::NibbleOutOfRange));
        }
    }
    check("decode_byte 0g", decode_byte(*b"0g") == Err(HexError::InvalidDigit));
    // hex::slices_round_trip_and_fail_closed
    let bytes = [0x00, 0x7f, 0x80, 0xab, 0xff];
    let mut text = [b'?'; 12];
    check("encode_lower_into", encode_lower_into(&bytes, &mut text) == Ok(10));
    check("encode_lower_into text", &text == b"007f80abff??");
    let mut back = [0x55; 6];
    check("decode_into", decode_into(b"007F80abFF", &mut back) == Ok(5));
    check("decode_into bytes", back == [0x00, 0x7f, 0x80, 0xab, 0xff, 0x55]);
    let mut small = [b'?'; 9];
    check("encode too small", encode_lower_into(&bytes, &mut small) == Err(HexError::OutputTooSmall));
    check("encode untouched", small == [b'?'; 9]);
    let mut untouched = [0x55; 4];
    check("decode digit", decode_into(b"0011zz", &mut untouched) == Err(HexError::InvalidDigit));
    check("decode length", decode_into(b"00112", &mut untouched) == Err(HexError::InvalidLength));
    check("decode small", decode_into(b"0011223344", &mut untouched) == Err(HexError::OutputTooSmall));
    check("decode untouched", untouched == [0x55; 4]);
    check("decode empty", decode_into(b"", &mut untouched) == Ok(0));
    // hex::fields_and_short_segments
    check("u16 0", decode_u16(b"0") == Ok(0));
    check("u16 max", decode_u16(b"fFfF") == Ok(u16::MAX));
    check("u16 empty", decode_u16(b"") == Err(HexError::InvalidLength));
    check("u16 long", decode_u16(b"10000") == Err(HexError::InvalidLength));
    check("u16 digit", decode_u16(b"12x") == Err(HexError::InvalidDigit));
    check("u32", decode_u32(b"DEADbeef") == Ok(0xdead_beef));
    check("u32 long", decode_u32(b"123456789") == Err(HexError::InvalidLength));
    for value in [0u16, 0xf, 0x10, 0xff, 0x100, 0xfff, 0x1000, u16::MAX] {
        let (buffer, len) = encode_u16_short_upper(value);
        let digits = buffer.get(..len).unwrap_or_default();
        check("short round trip", decode_u16(digits) == Ok(value));
        check("short zero tail", buffer.iter().skip(len).all(|&c| c == 0));
        check("short alphabet", digits.iter().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()));
    }
    // status::canonical_codes_round_trip
    for (raw, name) in (0..).zip(NAMES) {
        let code = UCode::from_i32(raw);
        check("ucode round trip", code.map(UCode::to_i32) == Some(raw));
        check("ucode is_ok", code.map(UCode::is_ok) == Some(raw == 0));
        check("ucode name", code.map(UCode::as_str) == Some(name));
        let refusal = code.and_then(RefusalCode::from_code);
        check("refusal", refusal.map(|r| r.code().to_i32()) == (raw != 0).then_some(raw));
    }
    for raw in [i32::MIN, -17, -1, 17, 18, 1000, i32::MAX] {
        check("ucode out of range", UCode::from_i32(raw).is_none());
    }
    // status::open_status_code_keeps_unknown_numbers
    for raw in [i32::MIN, -1, 0, 7, 16, 17, i32::MAX] {
        let code = UStatusCode::from_raw(raw);
        check("raw code", code.raw_code() == raw);
        check("canonical", code.canonical_code() == UCode::from_i32(raw));
        check("status ok", code.is_ok() == (raw == 0));
    }
    let converted: UStatusCode = UCode::DataLoss.into();
    check("from code", converted == UStatusCode::from_code(UCode::DataLoss));
    check("data loss 15", converted.raw_code() == 15);
    check("negative differs", converted != UStatusCode::from_raw(-15));
    // status::status_constructors_and_accessors
    let ok = UStatus::success();
    check("success ok", ok.is_ok());
    check("success result", ok.into_result() == Ok(()));
    check("success from code", ok == UStatus::from_code(UCode::Ok));
    check("success message", ok.message().is_none());
    check("success details", ok.details().is_empty());
    let failed = UStatus::with_message(UCode::NotFound, "");
    check("empty message", failed.message() == Some(""));
    check("message matters", failed != UStatus::from_code(UCode::NotFound));
    check("not found", failed.canonical_code() == Some(UCode::NotFound));
    check("into err", failed.into_result() == Err(failed));
    let unknown = UStatus::from_raw(-42, Some("bad"));
    check("raw -42", unknown.raw_code() == -42);
    check("code -42", unknown.code() == UStatusCode::from_raw(-42));
    check("no canonical", unknown.canonical_code().is_none());
    check("not ok", !unknown.is_ok());
    // status::status_equality_compares_every_component
    let first: &[&[u8]] = &[b"alpha", b"", b"beta"];
    let same: &[&[u8]] = &[b"alpha", b"", b"beta"];
    let reordered: &[&[u8]] = &[b"beta", b"", b"alpha"];
    let shorter: &[&[u8]] = &[b"alpha", b""];
    let code = UStatusCode::from_raw(99);
    let base = UStatus::with_details(code, Some("m"), first);
    check("eq same", base == UStatus::with_details(code, Some("m"), same));
    check("ne reordered", base != UStatus::with_details(code, Some("m"), reordered));
    check("ne shorter", base != UStatus::with_details(code, Some("m"), shorter));
    check("ne message", base != UStatus::with_details(code, Some("n"), first));
    check("ne none", base != UStatus::with_details(code, None, first));
    check("ne code", base != UStatus::with_details(UStatusCode::from_raw(98), Some("m"), first));
    check("details", base.details() == same);
}
