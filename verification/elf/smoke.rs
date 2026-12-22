// SPDX-License-Identifier: Apache-2.0
//! QEMU smoke for up-core C4 and C5: the crate's tests/hex.rs, tests/status.rs and tests/uuid.rs
//! assertions, ported to a no_std check callback (`check(name, ok)`). Executed only under
//! emulation (QEMU_EMULATED_ONLY).
use up_core::hex::{
    decode_byte, decode_into, decode_nibble, decode_u16, decode_u32, encode_byte_lower,
    encode_byte_upper, encode_lower_into, encode_nibble_lower, encode_nibble_upper,
    encode_u16_short_upper,
};
use up_core::{HexError, RefusalCode, UCode, UStatus, UStatusCode};
use up_core::{UuidError, UuidIssuer, UuidV7State, UUID};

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
    uuid_smoke(check);
}

/// `uuid_string_serialization.feature` scenario 2 rows: well-formed text, not a uProtocol UUID.
const NOT_UPROTOCOL: [(&str, UuidError); 18] = [
    ("00000000-0001-0000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-1000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-2000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-3000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-4000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-5000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-6000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-8000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-9000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-a000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-b000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-c000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-d000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-e000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-f000-8000-0000000000ab", UuidError::WrongVersion),
    ("00000000-0001-7000-0000-0000000000ab", UuidError::WrongVariant),
    ("00000000-0001-7000-4000-0000000000ab", UuidError::WrongVariant),
    ("00000000-0001-7000-c000-0000000000ab", UuidError::WrongVariant),
];

/// Malformed text and the reason `parse_hyphenated` and `FromStr` give.
const MALFORMED: [(&str, UuidError); 10] = [
    ("", UuidError::InvalidLength),
    ("00000000-0001-7000-8010-101010101a1", UuidError::InvalidLength),
    ("{00000000-0001-7000-8010-101010101a1a}", UuidError::InvalidLength),
    ("00000000_0001_7000_8010_101010101a1a", UuidError::MisplacedHyphen),
    ("0000000-00001-7000-8010-101010101a1a", UuidError::MisplacedHyphen),
    ("00000000-0001-7000-8010-101010101a1g", UuidError::InvalidDigit),
    ("00000000-0001-7000-8010-1010-0101a1a", UuidError::InvalidDigit),
    ("00000000-0001-7000-8010-1010101-1a1a", UuidError::InvalidDigit),
    ("+0000000-0001-7000-8010-101010101a1a", UuidError::InvalidDigit),
    ("00000000-0001-7000-8010-10101010\u{e9}1a", UuidError::InvalidDigit),
];

fn uuid_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    // uuid::gherkin_string_round_trip
    for position in 0..16 {
        for byte in 0..=u8::MAX {
            let mut raw = [0x5a_u8; 16];
            if let Some(slot) = raw.get_mut(position) {
                *slot = byte;
            }
            let id = UUID::from_be_bytes(raw);
            check("uuid text round trip", UUID::parse_hyphenated(&id.to_hyphenated()) == Ok(id));
            check("uuid bytes round trip", UUID::from_be_bytes(id.to_be_bytes()) == id);
        }
    }
    let gherkin = UUID::parse_uprotocol(b"00000000-0001-7000-8010-101010101a1a");
    check("gherkin words", gherkin.map(|u| (u.msb(), u.lsb())) == Ok((0x1_7000, 0x8010_1010_1010_1a1a)));
    // uuid::gherkin_string_rejections
    for (text, reason) in NOT_UPROTOCOL {
        check("not uprotocol", UUID::parse_uprotocol(text.as_bytes()) == Err(reason));
        let any = UUID::parse_hyphenated(text.as_bytes());
        check("well formed", any.map(|u| u.is_uprotocol()) == Ok(false));
        check("lowercase text", any.map(|u| u.to_hyphenated()[..] == *text.as_bytes()) == Ok(true));
    }
    // uuid::text_rejections
    for (text, reason) in MALFORMED {
        check("malformed", UUID::parse_hyphenated(text.as_bytes()) == Err(reason));
        check("malformed from_str", text.parse::<UUID>() == Err(reason));
    }
    let upper = UUID::parse_hyphenated(b"0123ABCD-EF01-7000-8010-ABCDEFabcdef");
    check("upper", upper.map(|u| u.to_hyphenated()) == Ok(*b"0123abcd-ef01-7000-8010-abcdefabcdef"));
    // uuid::fields_bytes_and_text
    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012);
    check("timestamp", id.timestamp_ms() == 0x0189_c7a6_8a3c);
    check("version", id.version() == 7);
    check("variant", id.variant() == 0b10);
    check("is uprotocol", id.is_uprotocol());
    check("as_u128", id.as_u128() == 0x0189_c7a6_8a3c_7123_b456_789a_bcde_f012);
    check("be bytes", u128::from_be_bytes(id.to_be_bytes()) == id.as_u128());
    check("text", &id.to_hyphenated() == b"0189c7a6-8a3c-7123-b456-789abcdef012");
    // uuid::equality_and_ordering
    let a = UUID::from_words(1, u64::MAX);
    let b = UUID::from_words(2, 0);
    check("lt", a < b && b > a && a != b);
    check("cmp less", a.cmp(&b) == core::cmp::Ordering::Less);
    check("cmp greater", b.cmp(&a) == core::cmp::Ordering::Greater);
    check("cmp equal", a.cmp(&a.clone()) == core::cmp::Ordering::Equal);
    check("partial_cmp", a.partial_cmp(&b) == Some(core::cmp::Ordering::Less));
    check("max min", a.max(b) == b && a.min(b) == a);
    check("error eq", UuidError::InvalidDigit == UuidError::InvalidDigit.clone());
    check("error ne", UuidError::InvalidDigit != UuidError::InvalidLength);
    check("state eq", UuidV7State::new(1, 2, 3) == UuidV7State::new(1, 2, 3));
    check("state ne", UuidV7State::new(1, 2, 3) != UuidV7State::new(1, 2, 4));
    // uuid::expiry
    let born = UUID::from_words((1000 << 16) | 0x7000, 0x8000_0000_0000_0000);
    check("no ttl", !born.is_expired(None, u64::MAX));
    check("zero ttl", !born.is_expired(Some(0), u64::MAX));
    check("ttl edge", !born.is_expired(Some(10), 1010));
    check("ttl expired", born.is_expired(Some(10), 1011));
    let late = UUID::from_words(!0x8000, 1 << 63);
    let deadline = (1_u64 << 48) - 1 + u64::from(u32::MAX);
    check("no wrap", !late.is_expired(Some(u32::MAX), deadline));
    check("no wrap expired", late.is_expired(Some(u32::MAX), deadline + 1));
    let not_v7 = UUID::from_words(1000 << 16, 0);
    check("not v7 expired", not_v7.is_expired(Some(1), 0));
    check("not v7 no ttl", !not_v7.is_expired(None, 0));
    // uuid::v7_state
    check("state unix range", UuidV7State::new(1 << 48, 0, 0) == Err(UuidError::OutOfRange));
    check("state counter range", UuidV7State::new(0, 4096, 0) == Err(UuidError::OutOfRange));
    check("state entropy range", UuidV7State::new(0, 0, 1 << 62) == Err(UuidError::OutOfRange));
    if let Ok(top) = UuidV7State::new(0xffff_ffff_ffff, 0xfff, (1 << 62) - 1) {
        check("state fields", (top.unix_ms(), top.counter(), top.entropy()) == (0xffff_ffff_ffff, 0xfff, (1 << 62) - 1));
        check("state uuid", top.to_uuid().as_u128() == !(0x8000_u128 << 64) & !(1_u128 << 62));
        check("counter exhausted", top.next(0xffff_ffff_ffff, 0) == Err(UuidError::CounterExhausted));
        check("clock rollback", top.next(5, 0) == Err(UuidError::ClockRollback));
        check("sample range", top.next(1 << 48, 0) == Err(UuidError::OutOfRange));
    } else {
        check("state new", false);
    }
    if let Ok(t) = UuidV7State::new(5, 7, 0) {
        check("same ms", t.next(5, 3).map(|u| (u.unix_ms(), u.counter(), u.entropy())) == Ok((5, 8, 3)));
        check("later ms", t.next(6, 4).map(|v| (v.unix_ms(), v.counter(), v.entropy())) == Ok((6, 0, 4)));
    } else {
        check("state new", false);
    }
    // uuid::issuer_is_strictly_increasing
    let mut issuer = UuidIssuer::empty();
    check("empty newest", issuer.newest().is_none());
    let mut last: Option<UUID> = None;
    for k in 0..5000_u64 {
        match issuer.issue(k, 100 + k / 3000, k) {
            Ok(id) => {
                check("issued v7", id.is_uprotocol());
                check("increasing", last.is_none_or(|previous| previous < id));
                last = Some(id);
            }
            Err(_) => check("issue", false),
        }
        check("revision", issuer.revision() == k + 1);
    }
    let newest = issuer.newest().map(UuidV7State::to_uuid);
    check("stale", issuer.issue(3, 200, 0) == Err(UuidError::StaleRevision));
    check("rollback", issuer.issue(5000, 99, 0) == Err(UuidError::ClockRollback));
    check("now range", issuer.issue(5000, 1 << 48, 0) == Err(UuidError::OutOfRange));
    check("entropy range", issuer.issue(5000, 200, 1 << 62) == Err(UuidError::OutOfRange));
    check("unchanged revision", issuer.revision() == 5000);
    check("unchanged newest", issuer.newest().map(UuidV7State::to_uuid) == newest && newest == last);
    // uuid::issuer_counter_exhaustion_and_resume
    let top = || UuidV7State::new(42, 0xfff, 1);
    if let (Ok(s0), Ok(s1), Ok(s2)) = (top(), top(), top()) {
        check("resume zero", matches!(UuidIssuer::resume(s0, 0), Err(UuidError::StaleRevision)));
        if let Ok(mut resumed) = UuidIssuer::resume(s1, 10) {
            check("exhausted", resumed.issue(10, 42, 0) == Err(UuidError::CounterExhausted));
            check("resume revision", resumed.revision() == 10);
            check("next ms", resumed.issue(10, 43, 0).map(|u| u.timestamp_ms()) == Ok(43));
            check("counter reset", resumed.newest().map(|s| s.counter()) == Some(0));
        } else {
            check("resume", false);
        }
        if let Ok(mut full) = UuidIssuer::resume(s2, u64::MAX) {
            check("revision boundary", full.issue(u64::MAX, 50, 0) == Err(UuidError::OutOfRange));
            check("boundary revision", full.revision() == u64::MAX);
        } else {
            check("resume max", false);
        }
    } else {
        check("state new", false);
    }
}
