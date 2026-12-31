// SPDX-License-Identifier: Apache-2.0
//! QEMU smoke for up-core (status, hex, uuid, issuer, uri, attributes, platform, profiles,
//! transport, scoped loans, in-place decode, and disjoint transform), ported to a no_std check
//! callback (`check(name, ok)`). Emulator results are classified QEMU_EMULATED_ONLY.
#![forbid(unsafe_code)]

use up_core::attributes::{
    EncodingClass, EndpointError, SendDecision, SendOutcomes, SendRefusal, TokenBuf, TraceParent,
    TraceParentError, TraceRules, UAttributesError, UAttributesValidationError as Reason, UMessage,
};
use up_core::frame::{AdmissionPath, DrainMark, PayloadSizing, TransportOrigin};
use up_core::hex::{
    decode_byte, decode_into, decode_nibble, decode_u16, decode_u32, encode_byte_lower,
    encode_byte_upper, encode_lower_into, encode_nibble_lower, encode_nibble_upper,
    encode_u16_short_upper, HexError,
};
use up_core::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::loan::{
    publish_with, receive_with, transform_with, LoanReader, LoanTransform, ReceiveOutcome,
    SliceWriter, SlotCursor,
};
use up_core::profiles::{CompactBus, CompactFrame, EcuToken};
use up_core::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochMs, ExpiryStatus, MonoDeadline, MonoMs, TtlMs,
};
use up_core::transport::{
    deliver_copy, deliver_loan, publish_copy, write_at, CommitRefused, DeliveryError, Exposure,
    HandoffRefused, RxCopy, RxPoll, SettledCommitError, UOwnedTransportCore,
};
use up_core::uri::{UUriError, UriTextBuf, MAX_AUTHORITY_LEN, MAX_URI_TEXT_LEN};
use up_core::uuid::{SafetyIdIssuer, SafetySeed74, UuidError, UuidV7State};
use up_core::wire::{
    encode_checked, layout_admits, write_checked, UNativeWire, USerializedWireCore,
    USerializedWireOwned, UpNativeLayout,
};
use up_core::{
    AuthorityName, EncodingId, EntityId, FrameMeta, FrameMetaRef, MethodAddress, RefusalCode,
    ReplyAddress, RouteDirection, RouteHandle, RouteSetup, TopicAddress, UAttributes,
    UAttributesRef, UCode, UMessageType, UPriority, UStatus, UStatusCode, UTransportCore, UUri,
    UUriRef, UZeroCopyTransportCore, UuidIssuer, WireFormatId, UUID,
};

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
    uri_smoke(check);
    attributes_smoke(check);
    platform_smoke(check);
    time_and_value_smoke(check);
    messaging_smoke(check);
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

/// tests/uri.rs `gherkin_uuri_pattern_matching_31_rows`: (candidate, pattern, expected).
const URI_MATCH: [(&[u8], &[u8], bool); 31] = [
    (b"/AA/1/1/A1FB", b"/AA/1/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"//*/AA/1/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"/FFFF/1/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"//*/FFFF/1/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"/FFFF/FFFF/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"//*/FFFF/FFFF/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"/AA/1/FF/A1FB", true),
    (b"/AA/1/1/A1FB", b"//*/AA/1/FF/A1FB", true),
    (b"/AA/1/1/A1FB", b"/AA/1/1/FFFF", true),
    (b"/AA/1/1/A1FB", b"//*/AA/1/1/FFFF", true),
    (b"/AA/1/1/A1FB", b"/FFFF/FFFF/FF/FFFF", true),
    (b"/AA/1/1/A1FB", b"//*/FFFF/FFFF/FF/FFFF", true),
    (b"/1/1/1/A1FB", b"/1/1/1/A1FB", true),
    (b"/1/1/1/A1FB", b"//*/1/1/1/A1FB", true),
    (b"/1/1/1/A1FB", b"/FFFF/FFFF/1/A1FB", true),
    (b"/1/1/1/A1FB", b"//*/FFFF/FFFF/1/A1FB", true),
    (b"/1/1/1/A1FB", b"/FFFF/FFFF/FF/FFFF", true),
    (b"/1/1/1/A1FB", b"//*/FFFF/FFFF/FF/FFFF", true),
    (b"//vcu.my_vin/AA/1/1/A1FB", b"//vcu.my_vin/AA/1/1/A1FB", true),
    (b"//vcu.my_vin/AA/1/1/A1FB", b"//*/AA/1/1/A1FB", true),
    (b"/AA/1/1/A1FB", b"//mcu1/AA/1/1/A1FB", false),
    (b"//vcu.my_vin/AA/1/1/A1FB", b"//mcu1/AA/1/1/A1FB", false),
    (b"//vcu/B1A5/1/1/A1FB", b"//vc/FFFF/FFFF/FF/FFFF", false),
    (b"/B1A5/1/1/A1FB", b"//*/25B1/1/FF/FFFF", false),
    (b"/B1A5/1/1/A1FB", b"//*/FFFF/FFFF/2/FFFF", false),
    (b"/B1A5/1/1/A1FB", b"//*/FFFF/FFFF/FF/ABCD", false),
    (b"/B1A5/1/1/A1FB", b"/25B1/1/1/A1FB", false),
    (b"/B1A5/1/1/A1FB", b"/B1A5/2/1/A1FB", false),
    (b"/B1A5/1/1/A1FB", b"/B1A5/40/1/A1FB", false),
    (b"/B1A5/1/1/A1FB", b"/B1A5/1/4/A1FB", false),
    (b"/B1A5/1/1/A1FB", b"/B1A5/1/1/90FB", false),
];

/// `gherkin_uuri_uri_serialization_valid_13_rows`: (authority, type, instance, major, resource, text).
const URI_VALID: [(&[u8], u16, u16, u8, u16, &[u8]); 13] = [
    (b"", 0x0001, 0x0001, 0x01, 0xA1FB, b"up:/1/1/1/A1FB"),
    (b"192.168.5.10", 0x0001, 0x0001, 0x01, 0xA1FB, b"up://192.168.5.10/1/1/1/A1FB"),
    (b"[2001::7]", 0x0001, 0x0001, 0x01, 0xA1FB, b"up://[2001::7]/1/1/1/A1FB"),
    (b"my_vin", 0x0001, 0x1000, 0x02, 0x001A, b"up://my_vin/1/1000/2/1A"),
    (b"*", 0x0101, 0x0001, 0xA0, 0xA1FB, b"up://*/101/1/A0/A1FB"),
    (b"mcu1", 0xFFFF, 0x0001, 0x01, 0xA1FB, b"up://mcu1/FFFF/1/1/A1FB"),
    (b"vcu.my_vin", 0x0101, 0x01A4, 0x01, 0x8000, b"up://vcu.my_vin/101/1A4/1/8000"),
    (b"vcu.my_vin", 0x0101, 0xFFFF, 0x01, 0xA1FB, b"up://vcu.my_vin/101/FFFF/1/A1FB"),
    (b"vcu.my_vin", 0xFFFF, 0xFFFF, 0x01, 0xA1FB, b"up://vcu.my_vin/FFFF/FFFF/1/A1FB"),
    (b"vcu.my_vin", 0x0101, 0x0001, 0x00, 0xA1FB, b"up://vcu.my_vin/101/1/0/A1FB"),
    (b"vcu.my_vin", 0x0101, 0x0001, 0xFF, 0xA1FB, b"up://vcu.my_vin/101/1/FF/A1FB"),
    (b"vcu.my_vin", 0x0101, 0x0001, 0x01, 0x0000, b"up://vcu.my_vin/101/1/1/0"),
    (b"vcu.my_vin", 0x0101, 0x0001, 0x01, 0xFFFF, b"up://vcu.my_vin/101/1/1/FFFF"),
];

/// `gherkin_uuri_uri_serialization_invalid_32_rows`.
const URI_INVALID: [&[u8]; 32] = [
    b"", b"  ", b"$$", b"up:", b"up:/", b"/", b"//", b"//vcu.my_vin", b"//vcu.my_vin//2A/1/A1FB",
    b"//vcu.my-vin/ABCD//1/A1FB", b"//vcu.my_vin/101/2A//A1FB", b"up://vcu.my_vin/101/2A/1/",
    b"//vcu.my-vin/10ABCD/1/A1FB", b"//vcu.my_vin/101/1/1/A/unexpected", b"xy://vcu.my_vin/101/1/1/A",
    b"//vcu.my_vin/101/1/1/A?foo=bar", b"//vcu.my_vin/101/1/1/A#foo", b"//VCU.my-vin/101/1/1/A",
    b"//vcu.my-vin:1516/101/1/1/A", b"//user:pwd@vcu.my-vin/101/1/1/A", b"//[2001:db87aa::8]/101/1/1/A",
    b"//MY_VIN/101/1/1/A", b"//reg_based:1516/101/1/1/A", b"up://vcu.my-vin/1G1/1/1/A1FB",
    b"/12345/2A/1/A1FB", b"up://vcu.my-vin/101/G/1/A1FB", b"/101/0/1/A1FB", b"/101/12345/1/A1FB",
    b"up:/101/1/G/A1FB", b"//vcu.my-vin/101/1/123/A1FB", b"/101/1/1/G1FB", b"up://vcu.my-vin/101/1/1/12345",
];

/// Exact refusals: (text, reason) for `UUri::parse`.
const URI_REFUSAL: [(&[u8], UUriError); 8] = [
    (b"/1/1/001/0", UUriError::InvalidSyntax),
    (b"/1/1/100/1", UUriError::InvalidSyntax),
    (b"/101/0/1/A1FB", UUriError::ZeroInstanceId),
    (b"//VCU/101/1/1/A", UUriError::InvalidAuthority),
    (b"///101/1/1/A", UUriError::InvalidAuthority),
    (b"xy://vcu/101/1/1/A", UUriError::InvalidSyntax),
    (b"//vcu/101/1/1/A/", UUriError::InvalidSyntax),
    (b"//vcu/101/0/1/A", UUriError::ZeroInstanceId),
];

/// Whether `[<prefix><inside>]` is a valid authority.
fn bracketed(prefix: &[u8], inside: &[u8]) -> bool {
    let mut text = [0u8; 48];
    let bytes = b"[".iter().chain(prefix).chain(inside).chain(b"]");
    let mut len = 0;
    for (index, byte) in bytes.enumerate() {
        let Some(slot) = text.get_mut(index) else { return false };
        *slot = *byte;
        len = index + 1;
    }
    text.get(..len).is_some_and(|name| AuthorityName::from_valid_bytes(name).is_ok())
}

fn uri_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let any = UUri::any();
    for (text, pattern, expected) in URI_MATCH {
        match (UUri::parse(text), UUri::parse(pattern)) {
            (Ok(c), Ok(p)) => {
                check("uri match", p.matches(&c) == expected);
                check("uri checked_match", p.checked_match(&c) == Ok(expected));
                check("uri any matches", any.matches(&c) && any.checked_match(&c) == Ok(true));
            }
            _ => check("uri match parse", false),
        }
    }
    for (host, t, i, v, r, text) in URI_VALID {
        let built = AuthorityName::from_valid_bytes(host)
            .and_then(|a| UUri::try_from_fields(a, u64::from(t), u64::from(i), u64::from(v), u64::from(r)));
        match built {
            Ok(u) => {
                let rendered = u.to_uri_text();
                check("uri render", rendered.is_ok_and(|t| t.as_bytes() == text && t.as_str().as_bytes() == text));
                check("uri render round trip", UUri::parse(text).as_ref() == Ok(&u));
                check("uri fields", u.uentity_type_id() == t && u.uentity_instance_id() == i);
                check("uri major resource", u.uentity_major_version() == v && u.resource_id() == r);
                check("uri valid", u.is_valid() && u.validate() == Ok(()) && u.authority().as_bytes() == host);
            }
            Err(_) => check("uri build", false),
        }
        let checked = AuthorityName::from_valid_bytes(host)
            .and_then(|a| UUri::new(a, EntityId::from_parts(t, i), v, r));
        check("uri new", checked == UUri::parse(text) && checked.is_ok());
        let from_str = core::str::from_utf8(text).is_ok_and(|text| text.parse() == checked);
        check("uri from_str", from_str);
    }
    for text in URI_INVALID {
        check("uri invalid", UUri::parse(text).is_err());
    }
    for (text, reason) in URI_REFUSAL {
        check("uri exact refusal", UUri::parse(text).err() == Some(reason));
    }
    // authority_boundary_and_negative_capacity_rejection
    let mut text = [b'a'; 143];
    for (slot, byte) in text.iter_mut().zip(b"up://") {
        *slot = *byte;
    }
    for (slot, byte) in text.iter_mut().skip(133).zip(b"/1/1/1/1A0") {
        *slot = *byte;
    }
    match UUri::parse(&text) {
        Ok(u) => {
            check("uri 128 authority", u.authority().len() == MAX_AUTHORITY_LEN);
            check("uri 128 render", u.to_uri_text().is_ok_and(|t| t.as_bytes() == text));
        }
        Err(_) => check("uri 128 parse", false),
    }
    let mut long = [b'a'; 144];
    for (slot, byte) in long.iter_mut().zip(b"up://") {
        *slot = *byte;
    }
    for (slot, byte) in long.iter_mut().skip(134).zip(b"/1/1/1/1A0") {
        *slot = *byte;
    }
    check("uri 129 refused", UUri::parse(&long) == Err(UUriError::AuthorityTooLong));
    let a129 = [b'a'; 129];
    check("authority 129", AuthorityName::from_utf8_bytes(&a129) == Err(UUriError::AuthorityTooLong));
    check("authority 129 valid", AuthorityName::from_valid_bytes(&a129) == Err(UUriError::AuthorityTooLong));
    check(
        "uuriref 129",
        UUriRef::try_from_parts(&a129, EntityId::from_parts(1, 1), 1, 1).err() == Some(UUriError::AuthorityTooLong),
    );
    check("textbuf 160", UriTextBuf::from_bytes(&[b'a'; MAX_URI_TEXT_LEN]).is_ok());
    check("textbuf 161", UriTextBuf::from_bytes(&[b'a'; 161]).err() == Some(UUriError::TextTooLong));
    let bad = [0xC0u8, 0xAF];
    check("authority utf8", AuthorityName::from_utf8_bytes(&bad) == Err(UUriError::InvalidUtf8));
    check("textbuf utf8", UriTextBuf::from_bytes(&bad).err() == Some(UUriError::InvalidUtf8));
    check(
        "uuriref utf8",
        UUriRef::try_from_parts(&bad, EntityId::from_parts(1, 1), 1, 1).err() == Some(UUriError::InvalidUtf8),
    );
    match UUri::parse(b"UP://a_b/0001/0001/01/000a") {
        Ok(u) => {
            let r = u.to_uri_ref();
            check("uuriref bytes", r.authority_bytes() == b"a_b" && r.is_valid() && r.validate() == Ok(()));
            check("uuriref owned", r.to_owned_uuri() == u && UUri::from(UUriRef::from(&u)) == u);
            check("authority text", u.authority().as_str() == "a_b" && u.authority_bytes() == b"a_b");
            check("underscore render", u.to_uri_text().is_ok_and(|t| t.as_str() == "up://a_b/1/1/1/A"));
        }
        Err(_) => check("underscore parse", false),
    }
    // ip_literals_ipv4_ipv6_ipvfuture
    for (host, ipv4) in [(&b"0.0.0.0"[..], true), (b"255.255.255.255", true), (b"192.168.5.10", true),
        (b"01.2.3.4", false), (b"256.0.0.1", false), (b"1.2.3", false), (b"1.2.3.4.5", false), (b"1.2.3.", false)] {
        check("ipv4", bracketed(b"::", host) == ipv4);
    }
    for (host, ipv6) in [(&b"::"[..], true), (b"::1", true), (b"2001::7", true), (b"2001:db8::192.0.2.1", true),
        (b"1:2:3:4:5:6:192.0.2.1", true), (b"1:2:3:4:5:6:7:8", true), (b"1:2:3:4:5:6:7::8", false),
        (b"1:2:3:4:5:6:7:8:9", false), (b":::", false), (b"1::2::3", false), (b"192.0.2.1::1", false),
        (b"2001:db87aa::8", false)] {
        check("ipv6", bracketed(b"", host) == ipv6);
    }
    for (host, future) in [(&b"v1.a"[..], true), (b"V1A.host:80!$&'()*+,;=", true), (b"v.a", false),
        (b"v1.", false), (b"x1.a", false), (b"v1.a/b", false)] {
        check("ipvfuture", bracketed(b"", host) == future);
    }
    check("ipvfuture uri", UUri::parse(b"up://[v1.a_B:1]/1/1/1/1").is_ok());
    check("ipv4-mapped uri", UUri::parse(b"up://[::ffff:192.168.0.1]/1/1/1/1").is_ok());
    check("ipv6 too many", UUri::parse(b"up://[1:2:3:4:5:6:7::8]/1/1/1/1").is_err());
    for byte in 0..=u8::MAX {
        let host = byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-._~".contains(&byte);
        check("host char", AuthorityName::from_valid_bytes(&[byte]).is_ok() == (host || byte == b'*'));
    }
    // predicates_roles_wildcards_and_regression_m05_m08_m09
    check("any valid", any.is_valid() && any.is_wildcard() && !any.is_concrete());
    check("any wildcards", any.has_wildcard_authority() && any.has_wildcard_entity_type()
        && any.has_wildcard_entity_instance() && any.has_wildcard_version() && any.has_wildcard_resource_id());
    check("any roles", !any.is_rpc_method() && !any.is_rpc_response() && !any.is_event()
        && !any.is_notification_destination());
    let zero = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(1, 0), 1, 0);
    check("zero instance invalid", !zero.is_valid());
    match UUri::parse(b"/1/1/1/0") {
        Ok(reply) => {
            check("reply", reply.is_concrete() && reply.is_rpc_response() && reply.is_notification_destination());
            check("reply not method", !reply.is_rpc_method() && !reply.is_event());
            check("checked zero", reply.checked_match(&zero) == Err(UUriError::ZeroInstanceId));
        }
        Err(_) => check("reply parse", false),
    }
    for (text, method, event) in [(&b"/1/1/1/7FFF"[..], true, false), (b"/1/1/1/8000", false, true),
        (b"/1/1/1/FFFE", false, true)] {
        match UUri::parse(text) {
            Ok(u) => check("roles", u.is_rpc_method() == method && u.is_event() == event && !u.is_rpc_response()),
            Err(_) => check("roles parse", false),
        }
    }
    // equality_unnamed_authority_and_matches_against_checked_match
    match (UUri::parse(b"//vcu.my_vin/AA/1/1/A1FB"), UUri::parse(b"UP://vcu.my_vin/00aa/0001/01/a1fb"),
        UUri::parse(b"//vcu.my_vin2/AA/1/1/A1FB")) {
        (Ok(a), Ok(b), Ok(c)) => {
            check("eq spellings", a == b && a != c && a.authority() == b.authority());
            check("entity", a.entity_id() == EntityId::from_parts(0xAA, 1) && !a.has_unnamed_authority());
            for p in [&any, &a, &c, &zero] {
                for q in [&any, &a, &c, &zero] {
                    let expected = if p.is_valid() && q.is_valid() { Ok(p.matches(q)) } else { Err(UUriError::ZeroInstanceId) };
                    check("checked vs raw", p.checked_match(q) == expected);
                }
            }
        }
        _ => check("eq parse", false),
    }
    check("zero matches itself", zero.matches(&zero) && any.matches(&zero));
    // refusal_precedence_of_rendering_and_checked_match
    let upper = AuthorityName::from_utf8_bytes(b"Vehicle").unwrap_or(AuthorityName::wildcard());
    let bad_authority = UUri::from_packed_fields(upper.clone(), EntityId::from_parts(1, 1), 1, 1);
    let both = UUri::from_packed_fields(upper, EntityId::from_parts(1, 0), 1, 1);
    check("render invalid authority", bad_authority.to_uri_text().err() == Some(UUriError::InvalidAuthority));
    check("render zero", zero.to_uri_text().err() == Some(UUriError::ZeroInstanceId));
    check("render both", both.to_uri_text().err() == Some(UUriError::InvalidAuthority));
    for (address, refusal) in [(&bad_authority, UUriError::InvalidAuthority), (&zero, UUriError::ZeroInstanceId),
        (&both, UUriError::InvalidAuthority)] {
        check("validate", address.validate() == Err(refusal) && address.to_uri_ref().validate() == Err(refusal));
        let rebuilt = UUri::new(address.authority().clone(), address.entity_id(), 1, address.resource_id());
        check("new refuses", rebuilt == Err(refusal));
    }
    check("checked pattern first", bad_authority.checked_match(&zero) == Err(UUriError::InvalidAuthority));
    check("checked candidate", zero.checked_match(&bad_authority) == Err(UUriError::ZeroInstanceId));
    check("checked authority first", any.checked_match(&both) == Err(UUriError::InvalidAuthority));
}

const TRACE: &[u8; 55] = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

fn attributes_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let any = UUri::any();
    let address = |resource: u16| {
        UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0xA, 1), 1, resource)
    };
    let (reply, method, topic) = (address(0), address(7), address(0x8001));
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    // message_types_and_priorities, encodings
    for raw in -2..10 {
        let kind = UMessageType::from_i32(raw);
        check("kind range", kind.is_ok() == (0..=4).contains(&raw));
        if let Ok(Some(kind)) = kind {
            check("kind round trip", kind.to_i32() == raw);
            check("kind name", kind.as_cloud_event_str().ends_with(".v1") && kind.as_cloud_event_str().len() == 9);
        }
        let class = UPriority::from_i32(raw);
        check("priority range", class.is_ok() == (0..=7).contains(&raw));
        if let Ok(Some(class)) = class {
            check("priority round trip", class.to_i32() == raw && i32::from(class.rank()) == raw);
            check("priority rpc", class.is_rpc_eligible() == (raw >= 5) && (class >= UPriority::CS4) == (raw >= 5));
            check("originate", UPriority::originate(Some(class)) == class);
        }
        check("effective", UPriority::effective_i32(raw) == if raw == 0 { 2 } else { raw });
    }
    check("originate default", UPriority::originate(None) == UPriority::CS4);
    for (number, class) in [(0, EncodingClass::Contract), (1, EncodingClass::Registry), (0xDFFF, EncodingClass::Registry),
        (0xE000, EncodingClass::Reserved), (0xEFFF, EncodingClass::Reserved), (0xF000, EncodingClass::PrivateUse),
        (0xFFFE, EncodingClass::PrivateUse), (0xFFFF, EncodingClass::Reserved)] {
        check("encoding class", EncodingId::from_u32(number).is_ok_and(|e| e.class() == class && e.to_u32() == number));
    }
    check("encoding too wide", EncodingId::from_u32(0x1_0000) == Err(UAttributesError::EncodingTooWide));
    // addresses_are_checked_for_their_role
    for resource in [0u16, 1, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF] {
        let endpoint = address(resource);
        check("topic role", TopicAddress::new(&endpoint).is_ok() == (0x8000..=0xFFFE).contains(&resource));
        check("method role", MethodAddress::new(&endpoint).is_ok() == (1..=0x7FFF).contains(&resource));
        check("reply role", ReplyAddress::new(&endpoint).is_ok() == (resource == 0));
    }
    check("wildcard role", TopicAddress::new(&any).err() == Some(EndpointError::Wildcard));
    // constructors_build_valid_headers
    let (Ok(from_topic), Ok(to_method), Ok(from_reply)) =
        (TopicAddress::new(&topic), MethodAddress::new(&method), ReplyAddress::new(&reply))
    else {
        check("roles", false);
        return;
    };
    check("role keeps address", from_topic.uri() == &topic && to_method.uri() == &method && from_reply.uri() == &reply);
    check("publish", UAttributesRef::publish(id, from_topic).is_ok_and(|h| h.is_valid(false)));
    check("notification", UAttributesRef::notification(id, from_topic, from_reply).is_ok_and(|h| h.is_valid(false)));
    check("request ttl", UAttributesRef::request(id, from_reply, to_method, 0).err() == Some(Reason::MissingTtl));
    let version_four = UUID::from_words(0x0190_0000_0000_4abc, 0x8000_0000_0000_0001);
    check("publish id", UAttributesRef::publish(version_four, from_topic).err() == Some(Reason::InvalidId));
    let Ok(mut request) = UAttributesRef::request(id, from_reply, to_method, 1000) else {
        check("request", false);
        return;
    };
    check("request sides", request.source == Some(&reply) && request.sink == Some(&method) && request.priority == 5);
    request.token = Some(b"token");
    request.traceparent = Some(TRACE);
    request.encoding = Some(EncodingId(1));
    let built = request.clone().with_priority(UPriority::CS4).with_ttl(1000)
        .with_traceparent(TRACE).with_token(b"token").with_encoding(EncodingId(1));
    check("chained request", built == request);
    let marked = built.with_permission_level(0).with_commstatus(UStatusCode::from_code(UCode::Ok));
    check("explicit zero fields", marked.permission_level == Some(0)
        && marked.commstatus == Some(UStatusCode::from_raw(0)));
    let bad = request.clone().with_traceparent(b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
    check("typed trace cause", bad.validate(true) == Err(Reason::InvalidTraceparent(TraceParentError::ForbiddenVersion)));
    check("request valid", request.validate(true) == Ok(()));
    check("request encoding", request.validate(false) == Err(Reason::UnexpectedEncoding));
    let reply_id = UUID::from_words(id.msb(), id.lsb() ^ 1);
    check("response same id", UAttributesRef::response(id, &request).err() == Some(Reason::InvalidId));
    match UAttributesRef::response(reply_id, &request) {
        Ok(response) => {
            check("response sides", response.source == Some(&method) && response.sink == Some(&reply));
            check("response copies", response.request_id == Some(id) && response.ttl == 1000 && response.priority == 5);
            check("response token", response.token.is_none() && response.is_valid(false));
            check("response twice", UAttributesRef::response(reply_id, &response).err() == Some(Reason::NotRequest));
        }
        Err(_) => check("response", false),
    }
    // validation_names_the_first_broken_rule
    let swapped = UAttributesRef { source: Some(&method), sink: Some(&reply), ..request };
    check("swapped", swapped.validate(true) == Err(Reason::InvalidSource(EndpointError::NotReply)));
    let mut broken = request.clone();
    broken.ttl = 0;
    check("no ttl", broken.validate(true) == Err(Reason::MissingTtl));
    broken.priority = 4;
    check("low priority", broken.validate(true) == Err(Reason::PriorityBelowRpc));
    broken.commstatus = Some(UStatusCode::from_raw(0));
    check("commstatus", broken.validate(true) == Err(Reason::UnexpectedCommstatus));
    broken.sink = None;
    check("no sink", broken.validate(true) == Err(Reason::MissingSink) && !broken.is_valid(true));
    // traceparent_rules
    let rules = [TraceRules::KnownPrefix, TraceRules::NonEmptyExtension];
    for (text, known, strict) in [(&TRACE[..], true, true), (&TRACE[..54], false, false), (b"", false, false),
        (b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-", true, false),
        (b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-x", true, true),
        (b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01", false, false),
        (b"00-00000000000000000000000000000000-00f067aa0ba902b7-01", false, false)] {
        check("trace known", rules[0].accepts(text) == known && rules[0].accepts_optional(text) == (known || text.is_empty()));
        check("trace strict", rules[1].accepts(text) == strict && rules[1].accepts_optional(text) == (strict || text.is_empty()));
        check("trace kept", TraceParent::<64>::from_bytes(text).is_ok_and(|t| t.as_bytes() == text && t.is_valid(rules[0]) == known));
        check("trace diagnostic", TraceParent::<64>::from_bytes(text).is_ok_and(|t| {
            let result = t.validate(rules[1]);
            t.validate(rules[0]).is_ok() == known && result.is_ok() == strict
                && (result == Err(TraceParentError::EmptyExtension)) == (known && !strict)
        }));
    }
    // token_capacity_is_generic, owned_header_round_trips_and_has_getters
    check("token fits", TokenBuf::<5>::from_bytes(b"token").is_ok_and(|t| t.as_bytes() == b"token" && t.len() == 5 && t.capacity() == 5));
    check("token refused", TokenBuf::<4>::from_bytes(b"token").err() == Some(UAttributesError::TokenTooLong));
    check("token empty", TokenBuf::<0>::from_bytes(b"").is_ok_and(|t| t.is_empty()));
    check("owned token", UAttributes::<4, 55>::from_ref(&request).err() == Some(UAttributesError::TokenTooLong));
    check("owned trace", UAttributes::<5, 54>::from_ref(&request).err() == Some(UAttributesError::TraceParentTooLong));
    match &UAttributes::<5, 55>::from_ref(&request) {
        Ok(owned) => {
            check("owned view", owned.as_attributes_ref() == request && UAttributes::<256, 128>::from_ref(&request).is_ok_and(|fresh| fresh.as_attributes_ref() == request));
            check("owned text", owned.token() == Some(b"token") && owned.traceparent() == Some(&TRACE[..]));
            check("owned valid", owned.is_valid(true) && owned.validate(false) == Err(Reason::UnexpectedEncoding));
        }
        Err(_) => check("owned", false),
    }
    // send_decisions_follow_the_refusal_order
    let message = UMessage { attributes: Some(request), payload: Some(b"") };
    let absent = UMessage { attributes: None, payload: None };
    let refusal = |code| RefusalCode::from_code(code).map(|code| SendRefusal { code, cause: 7 });
    let mut outcomes = SendOutcomes { earlier: refusal(UCode::Aborted), is_in_domain: false, failure: refusal(UCode::Internal) };
    check("decide invalid", SendDecision::decide(&absent, outcomes) == SendDecision::Invalid(Reason::MissingAttributes));
    check("decide earlier", SendDecision::decide(&message, outcomes).code() == UCode::Aborted);
    outcomes.earlier = None;
    check("decide domain", SendDecision::decide(&message, outcomes).code() == UCode::OutOfRange);
    outcomes.is_in_domain = true;
    check("decide runtime", SendDecision::decide(&message, outcomes).code() == UCode::Internal);
    outcomes.failure = None;
    let handed = SendDecision::decide(&message, outcomes);
    check("decide handed", handed == SendDecision::Handed(&message) && handed.code() == UCode::Ok && message.can_send());
    // gherkin_uattributes_uuid_validation
    for version in 0..16u64 {
        for variant in 0..4u64 {
            let id = UUID::from_words(0x0000_0000_0001_0000 | version << 12, variant << 62 | 0xab);
            let header = UAttributesRef::publish(id, from_topic);
            check("gherkin uuid", header.is_ok() == (version == 7 && variant == 2));
        }
    }
    transport_smoke(check);
}

type Frame = CompactFrame;
type Bus = CompactBus<2, 8>;

fn frame(topic: &UUri, len: Option<usize>, format: u16) -> Result<Frame, UStatusCode> {
    let header = UAttributesRef {
        kind: Some(UMessageType::Publish),
        id: Some(UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001)),
        source: Some(topic),
        encoding: len.map(|_| EncodingId(1)),
        ..UAttributesRef::empty()
    };
    FrameMeta::for_len(&header, len, WireFormatId(format))
}

/// Reports eight written bytes whatever the output holds.
struct Boastful;
impl USerializedWireCore for Boastful {
    type Message = u8;
    fn wire_format(&self) -> WireFormatId {
        WireFormatId(1)
    }
    fn encode(&self, _: &u8, _: &mut [u8]) -> Result<usize, UStatusCode> {
        Ok(8)
    }
    fn decode_into(&self, bytes: &[u8], out: &mut u8) -> Result<(), UStatusCode> {
        *out = bytes.first().copied().ok_or(UCode::InvalidArgument)?;
        Ok(())
    }
}
impl USerializedWireOwned for Boastful {
    fn decode(&self, bytes: &[u8]) -> Result<u8, UStatusCode> {
        bytes.first().copied().ok_or(UCode::InvalidArgument.into())
    }
}
impl UNativeWire for Boastful {
    type Native = u8;
    fn layout_id(&self) -> u32 {
        1
    }
    fn inspect(&self, bytes: &[u8]) -> Result<u8, UStatusCode> {
        self.decode(bytes)
    }
    fn write_into(&self, value: &u8, out: &mut [u8]) -> Result<usize, UStatusCode> {
        self.encode(value, out)
    }
}
impl UpNativeLayout for Boastful {
    const LAYOUT_ID: u32 = 1;
    const SIZE: usize = 16;
    const ALIGN: usize = 8;
    const LITTLE_ENDIAN: bool = true;
    const GENERATION: u32 = 1;
    const INITIALIZED: usize = 12;
}

fn transport_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    if transport_steps(check).is_err() {
        check("transport steps", false);
    }
}

fn transport_steps(check: &mut dyn FnMut(&'static str, bool)) -> Result<(), UStatusCode> {
    use UZeroCopyTransportCore as Core;
    let topic = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 0x8001);
    let (one, two) = (TransportOrigin(1), TransportOrigin(2));
    let not_exposed = |code: UCode| CommitRefused::new(code.into(), Exposure::NotExposed);
    let settled_not_exposed = |code: UCode| Some(SettledCommitError::not_exposed(code.into()));
    check("reject OK", CommitRefused::new(UCode::Ok.into(), Exposure::Uncertain).is_none());
    let unknown = UStatusCode::from_raw(-42);
    check("unknown code", HandoffRefused::new(unknown, Exposure::Uncertain, None)
        .is_ok_and(|e| e.status() == unknown && e.into_reservation().is_none()));
    let issue = || TxReservation::issue(one, 1, 3, 48);
    check("uncertain custody", HandoffRefused::new(unknown, Exposure::Uncertain, Some(issue())) == Err(Some(issue())));
    // a_frame_keeps_its_length_and_presence, a_written_length_is_checked_against_the_reservation
    let (four, absent, empty) = (frame(&topic, Some(4), 1)?, frame(&topic, None, 1)?, frame(&topic, Some(0), 1)?);
    check("frame length", four.payload_len() == Some(4) && four.describes(Some(b"abcd")) && !four.describes(None));
    check("frame presence", absent.payload_len().is_none() && empty.payload_len() == Some(0) && absent != empty);
    let bare = absent.attributes().as_attributes_ref();
    check("frame encoding", Frame::for_len(&bare, Some(4), WireFormatId(1)).err() == Some(UCode::InvalidArgument.into()));
    for reserved in 0..4 {
        for written in 0..5 {
            check("bounded", PayloadSizing::Bounded.admits(Some(reserved), Some(written)) == (written <= reserved));
            check("fixed", PayloadSizing::Fixed.admits(Some(reserved), Some(written)) == (written == reserved));
        }
        check("absent", !PayloadSizing::Bounded.admits(Some(reserved), None) && !PayloadSizing::Fixed.admits(None, Some(reserved)));
    }
    // a_route_setup_keeps_every_field
    let path = AdmissionPath::DirectTrustedSealed;
    for align in 0..4200u32 {
        let made = RouteSetup::new(path, RouteDirection::Bidirectional, align, 8);
        check("alignment", made.is_ok() == (align.is_power_of_two() && align <= 4096));
    }
    let both = RouteSetup::new(path, RouteDirection::Bidirectional, 8, 8)?;
    // a_lease_table_follows_each_slot, foreign_and_stale_tokens_change_nothing
    let route = RouteHandle::new(one, 0, 0);
    let (mut table, mut other) = (LeaseTable::<2>::new(one), LeaseTable::<2>::new(two));
    let (mine, theirs) = (table.reserve(route, 4)?, other.reserve(route, 4)?);
    check("same numbers", mine.slot() == theirs.slot() && mine.generation() == theirs.generation());
    let error = table.commit(theirs, 1).err().ok_or(UCode::Internal)?;
    check("foreign token", error.status() == UCode::FailedPrecondition.into() && error.into_reservation().is_some_and(|t| other.abort(t).is_ok()));
    check("own token", table.reserved(&mine) == Ok((route, 4)) && table.commit(mine, 2) == Ok(()));
    let mark = table.drain_mark();
    let late = table.reserve(route, 4)?;
    check("commit", table.commit(late, 3) == Ok(()));
    match table.take_ready(route, mark) {
        Some(rx) => {
            check("oldest", rx.slot() == 0 && table.ready_len(&rx) == Ok(2) && table.state(0) == Some(LeaseState::Loaned));
            check("drain bound", table.take_ready(route, mark).is_none());
            check("release", table.release(rx) == Ok(()));
        }
        None => check("oldest", false),
    }
    check("stale", table.release(RxLease::issue(one, 0, 0)).map_err(|e| e.status()) == Err(UCode::FailedPrecondition.into()));
    check("discard", table.discard(1, route) && table.free_slots() == 2);
    // No byte of an earlier frame is visible, and presence survives (external_transport.rs)
    let mut bus = Bus::new(one);
    let route = Core::prepare_loan_route(&mut bus, &four, both)?;
    let invalid = UAttributesRef { id: Some(UUID::from_words(0x16000, 0x8000_0000_0000_00ab)), ..four.attributes().as_attributes_ref() };
    let bad = Frame::describe(&invalid, Some(b"abcd"), WireFormatId(1))?;
    let mark = Core::loan_drain_mark(&bus);
    let credit = bus.free_slots();
    check("invalid guard", bad.validate_for_send() == Err(UCode::InvalidArgument.into()));
    check("invalid classic", UTransportCore::send(&mut bus, route, &bad, Some(b"abcd")).err() == settled_not_exposed(UCode::InvalidArgument));
    check("invalid generic", publish_copy(&mut bus, route, &bad, Some(b"abcd")).err() == not_exposed(UCode::InvalidArgument));
    check("invalid direct", Core::reserve_loan(&mut bus, route, &bad) == Err(UCode::InvalidArgument.into()));
    check("no effects", bus.free_slots() == credit && Core::loan_drain_mark(&bus) == mark);
    let tx = UOwnedTransportCore::reserve_owned(&mut bus,route,Some(4))?;
    let held = bus.free_slots();
    let refusal = UOwnedTransportCore::handoff(&mut bus,tx,&bad,Some(b"abcd")).err().ok_or(UCode::Internal)?;
    check("invalid owned", refusal.status() == UCode::InvalidArgument.into() && refusal.exposure() == Exposure::NotExposed && held == bus.free_slots() && mark == Core::loan_drain_mark(&bus));
    let tx = refusal.into_reservation().ok_or(UCode::Internal)?;
    check("owned retry", UOwnedTransportCore::handoff(&mut bus,tx,&four,Some(b"abcd")).is_ok());
    check("classic success", UTransportCore::send(&mut bus,route,&four,Some(b"efgh")).is_ok());
    for expected in [b"abcd",b"efgh"] {
        let RxPoll::Frame(rx) = Core::try_receive_loan(&mut bus,route,DrainMark(u64::MAX))? else {return Err(UCode::Internal.into())};
        check("after refusal", bus.view(&rx)? == Some(&expected[..]) && bus.lease_meta(&rx)? == &four);
        bus.return_loan(rx).map_err(|e| e.status())?;
    }
    check("credit restored", bus.free_slots() == credit);
    for round in 0..4u8 {
        let tx = Core::reserve_loan(&mut bus, route, &four)?;
        check("zeroed", bus.slot_mut(&tx).is_ok_and(|slot| *slot == [0; 4]));
        if round % 2 == 0 {
            check("write", write_at(&mut bus, &tx, 0, &[0xA5; 4]) == Ok(()));
        }
        check("write bound", write_at(&mut bus, &tx, 1, &[1; 4]) == Err(UCode::OutOfRange.into()));
        if round == 2 {
            check("abort", Core::abort_loan(&mut bus, tx) == Ok(()));
            continue;
        }
        check("commit", Core::commit_loan(&mut bus, tx, Some(4)) == Ok(()));
        match Core::try_receive_loan(&mut bus, route, DrainMark(u64::MAX))? {
            RxPoll::Frame(rx) => {
                let expected = if round == 0 { [0xA5; 4] } else { [0; 4] };
                check("view", bus.view(&rx) == Ok(Some(&expected[..])) && bus.lease_meta(&rx) == Ok(&four));
                check("return", bus.return_loan(rx) == Ok(()));
            }
            _ => check("view", false),
        }
    }
    let (mut meta, mut out) = (frame(&topic, Some(4), 1)?, [0xEE; 8]);
    for (sent, payload) in [(&absent, None), (&empty, Some(&[][..])), (&four, Some(&b"abcd"[..]))] {
        check("publish", publish_copy(&mut bus, route, sent, payload) == Ok(()));
        let copied = deliver_copy(&mut bus, route, DrainMark(u64::MAX), &mut meta, &mut out);
        check("deliver", copied == Ok(RxCopy::Frame { payload_len: sent.payload_len() }) && meta == *sent);
    }
    check("delivered bytes", out == *b"abcd\x00\x00\x00\x00");
    check("retry publish", publish_copy(&mut bus, route, &four, Some(b"abcd")).is_ok());
    let mut sentinel = [0xEE; 2];
    let mut before = frame(&topic, None, 1)?;
    let Err(DeliveryError::Retained(reason, rx)) =
        deliver_copy(&mut bus, route, DrainMark(u64::MAX), &mut before, &mut sentinel)
        else { return Err(UCode::Internal.into()) };
    check("short output", reason == UCode::ResourceExhausted.into() && sentinel == [0xEE; 2] && before == absent);
    let mut room = [0; 4];
    check("loan retry", deliver_loan(&mut bus, rx, &mut before, &mut room)
        == Ok(RxCopy::Frame { payload_len: Some(4) }) && before == four && room == *b"abcd");
    // One code for each refusal
    let nine = frame(&topic, Some(9), 1)?;
    check("too long", Core::reserve_loan(&mut bus, route, &nine) == Err(UCode::InvalidArgument.into()));
    let unknown = RouteHandle::new(two, 0, 0);
    check("unknown", Core::reserve_loan(&mut bus, unknown, &nine) == Err(UCode::NotFound.into()));
    let tx = Core::reserve_loan(&mut bus, route, &four)?;
    check("longer", Core::commit_loan(&mut bus, tx, Some(5)).err() == not_exposed(UCode::InvalidArgument));
    let (a, b) = (Core::reserve_loan(&mut bus, route, &four)?, Core::reserve_loan(&mut bus, route, &four)?);
    check("full", Core::reserve_loan(&mut bus, route, &four) == Err(UCode::ResourceExhausted.into()));
    check("close", bus.close_route(route) == Ok(()) && bus.close_route(route) == Ok(()));
    check("closed", Core::commit_loan(&mut bus, a, Some(4)).err() == not_exposed(UCode::NotFound));
    check("closed abort", Core::abort_loan(&mut bus, b) == Ok(()) && bus.free_slots() == 2);
    let receive = RouteSetup::new(path, RouteDirection::ReceiveOnly, 8, 8)?;
    let route = Core::prepare_loan_route(&mut bus, &four, receive)?;
    check("direction", Core::reserve_loan(&mut bus, route, &four) == Err(UCode::FailedPrecondition.into()));
    // a_refused_handoff_returns_the_reservation, classic_receive_keeps_a_frame_that_does_not_fit
    let route = UOwnedTransportCore::prepare_owned_route(&mut bus, &four, both)?;
    let tx: TxReservation = UOwnedTransportCore::reserve_owned(&mut bus, route, Some(4))?;
    match UOwnedTransportCore::handoff(&mut bus, tx, &four, Some(b"abc")) {
        Err(refusal) => match refusal.into_reservation() {
            Some(tx) => check("handoff", UOwnedTransportCore::handoff(&mut bus, tx, &four, Some(b"wxyz")) == Ok(())),
            None => check("handoff keeps", false),
        },
        Ok(()) => check("handoff refused", false),
    }
    let mark = UTransportCore::classic_drain_mark(&bus);
    let small = UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut [0; 3]);
    check("keeps the frame", small == Err(UCode::ResourceExhausted.into()));
    let copied = UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut out);
    check("classic receive", copied == Ok(RxCopy::Frame { payload_len: Some(4) }) && out.starts_with(b"wxyz"));
    let empty_queue = UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut out);
    check("classic empty", empty_queue == Ok(RxCopy::Empty));
    // wire_helpers_refuse_what_a_codec_overstates, a_layout_is_admitted_only_when_it_fits
    check("encode", encode_checked(&Boastful, &1, &mut [0; 7]) == Err(UCode::Internal.into()));
    check("write native", write_checked(&Boastful, &1, &mut [0; 8]) == Ok(8));
    let mut decoded = 0u8;
    check("decode_into", Boastful.decode_into(b"\x2a", &mut decoded) == Ok(()) && decoded == 0x2a);
    check("layout", layout_admits::<Boastful>(16, 8) && !layout_admits::<Boastful>(15, 8) && !layout_admits::<Boastful>(16, 4));
    loan_and_inplace_smoke(check, &topic)?;
    Ok(())
}

struct SmokeReader(u32);
impl LoanReader for SmokeReader {
    fn read(&mut self, meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.0 = meta.payload_len().unwrap_or(0) ^ bytes.and_then(|s| s.first().copied()).map_or(0, u32::from);
        Ok(())
    }
}

struct SmokeCopy;
impl LoanTransform for SmokeCopy {
    fn apply(&mut self, _meta: &FrameMetaRef<'_>, input: Option<&[u8]>, out: &mut [u8]) -> Result<u32, UStatusCode> {
        let mut cursor = SlotCursor::new();
        if let Some(src) = input {
            cursor.put_slice(out, src)?;
        }
        cursor.finish()
    }
}

fn loan_and_inplace_smoke(check: &mut dyn FnMut(&'static str, bool), topic: &UUri) -> Result<(), UStatusCode> {
    use UZeroCopyTransportCore as Core;
    let mut slot = [0xAAu8; 8];
    let mut cursor = SlotCursor::new();
    check("cursor u8", cursor.put_u8(&mut slot, 1) == Ok(()));
    check("cursor u16", cursor.put_u16(up_core::platform::Endian::Big, &mut slot, 0x0203) == Ok(()));
    check("cursor zeros", cursor.put_zeros(&mut slot, 2) == Ok(()));
    check("cursor finish", cursor.finish() == Ok(5) && slot[..5] == [1, 2, 3, 0, 0]);
    check("cursor overrun", cursor.put_u32(up_core::platform::Endian::Little, &mut slot, 9) == Err(UCode::OutOfRange.into()) && cursor.is_overrun());
    let mut raw = CompactFrame::empty_raw();
    let header = UAttributesRef {
        kind: Some(UMessageType::Publish),
        id: Some(UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001)),
        source: Some(topic),
        encoding: Some(EncodingId(1)),
        ..UAttributesRef::empty()
    };
    check("frame copy_from_raw_ref", raw.copy_from_raw_ref(&header, Some(4), WireFormatId(1)) == Ok(()) && raw.payload_len() == Some(4));
    let mut bus = Bus::new(TransportOrigin(3));
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 8)?;
    let route = Core::prepare_loan_route(&mut bus, &raw, setup)?;
    let mut w1 = SliceWriter(b"test");
    check("publish_with", publish_with(&mut bus, route, &raw, &mut w1).is_ok());
    let mut reader = SmokeReader(0);
    let mark = Core::loan_drain_mark(&bus);
    check("receive_with", receive_with(&mut bus, route, mark, &mut reader) == Ok(ReceiveOutcome::Frame) && reader.0 == (4 ^ u32::from(b't')));
    let mut w2 = SliceWriter(b"xfer");
    check("publish_with transform", publish_with(&mut bus, route, &raw, &mut w2).is_ok());
    let RxPoll::Frame(rx) = Core::try_receive_loan(&mut bus, route, DrainMark(u64::MAX))? else { return Err(UCode::Internal.into()) };
    let tx = Core::reserve_loan(&mut bus, route, &raw)?;
    let mut xform = SmokeCopy;
    check("transform_with", transform_with(&mut bus, rx, tx, true, &mut xform) == Ok(4));
    let mark2 = Core::loan_drain_mark(&bus);
    check("transformed receive", receive_with(&mut bus, route, mark2, &mut reader) == Ok(ReceiveOutcome::Frame) && reader.0 == (4 ^ u32::from(b'x')));
    Ok(())
}

fn platform_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    use up_core::platform::{extent_fits, read_u64, write_u48, write_u64, Endian, PowerOfTwoAlign, TargetProfile, WordWidth};
    check("ecu token cap", EcuToken::from_bytes(b"tok").is_ok_and(|t| t.capacity() == 512));
    check("host profile", TargetProfile::HOST.width.bits() >= 32);
    check("last 16", extent_fits(WordWidth::Bits32, 0xffff_fff0, 16)
        && !extent_fits(WordWidth::Bits32, 0xffff_fff0, 17));
    check("align", PowerOfTwoAlign::new(64).is_some_and(|a|
        a.round_up_usize(65) == Some(128) && a.round_up_u64(u64::MAX).is_none()
        && a.sum_is_aligned_u64(u64::MAX, 1)));
    let mut word = [0x5a; 8];
    check("speed le", write_u64(Endian::Little, &mut word, 0, 1030)
        && word == [6, 4, 0, 0, 0, 0, 0, 0] && read_u64(Endian::Little, &word, 0) == Some(1030));
    check("speed be", write_u64(Endian::Big, &mut word, 0, 1030)
        && word == [0, 0, 0, 0, 0, 0, 4, 6] && read_u64(Endian::Big, &word, 0) == Some(1030));
    check("u48 refusal", !write_u48(Endian::Big, &mut word, 0, 1 << 48)
        && word == [0, 0, 0, 0, 0, 0, 4, 6]);
}

fn time_and_value_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let dl = MonoDeadline::after_saturating(MonoMs::from_millis(100), DurationMs::from_millis(50));
    check("mono deadline edge", !dl.is_expired_at(MonoMs::from_millis(150))
        && dl.is_expired_at(MonoMs::from_millis(151)));
    let bdl = BootDeadline::after_saturating(BootMs::from_millis(100), DurationMs::from_millis(50));
    check("boot deadline edge", !bdl.is_expired_at(BootMs::from_millis(150))
        && bdl.is_expired_at(BootMs::from_millis(151)));
    let anchored = BootDeadline::anchor_wire_ttl(
        EpochMs::from_millis(4800),
        TtlMs::MS_500,
        EpochMs::from_millis(5000),
        BootMs::from_millis(1000),
        DurationMs::ZERO,
    );
    check("boot anchor wire ttl", anchored.is_some_and(|d| d.cutoff() == BootMs::from_millis(1300)));
    let hdr = UAttributesRef::empty().with_ttl_ms(TtlMs::MS_500);
    check("fail-closed missing id", hdr.is_expired_at(EpochMs::ZERO)
        && hdr.expiry_status_at(EpochMs::ZERO) == ExpiryStatus::Expired);
    let seed = SafetySeed74::from_be_bytes([0x02, 0xA5, 0xF0, 0x0D, 0, 0, 0, 0, 0, 0xF1]);
    if let Ok(mut ids) = SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)) {
        let a = ids.next_id(None);
        let b = ids.next_id(Some(EpochMs::from_millis(101)));
        let c = ids.next_id(Some(EpochMs::from_millis(99)));
        check("safety id step0", a.is_ok_and(|u| u.msb() == 0x0000_0000_0064_7A97 && u.lsb() == 0xB00D_0000_0000_00F1));
        check("safety id step1", b.is_ok_and(|u| u.msb() == 0x0000_0000_0065_7A97 && u.lsb() == 0xB00D_0000_0000_00F0));
        check("safety id rollback", c.is_ok_and(|u| u.timestamp_ms() == 99)
            && ids.last_good_time() == EpochMs::from_millis(99));
    } else {
        check("safety id seed", false);
    }
    let mut basic = UuidIssuer::empty();
    check("issue_from_bytes", basic.issue_from_bytes(EpochMs::from_millis(500), [0xFF; 8]).is_ok()
        && basic.last_issued_at() == Some(EpochMs::from_millis(500))
        && Entropy62::from_be_bytes([0xFF; 8]).as_u64() == (1u64 << 62) - 1);
    const TOPIC: UUri = up_core::local_uuri!(0x10AB, 1, 1, 0x8001);
    const TOPIC_REF: UUriRef<'static> = up_core::local_uuri_ref!(0x10AB, 1, 1, 0x8001);
    const CID: UUID = up_core::uuid_v7!(b"01900000-0000-7abc-8000-000000000001");
    let mut uri_out = [0u8; 32];
    let mut uuid_out = [0u8; 36];
    check("const macros and render_into", TOPIC.to_uri_ref() == TOPIC_REF
        && TOPIC_REF.render_into(&mut uri_out) == Ok(17)
        && uri_out.get(..17) == Some(&b"up:/10AB/1/1/8001"[..])
        && CID.encode_hyphenated_into(&mut uuid_out) == Ok(36)
        && &uuid_out == b"01900000-0000-7abc-8000-000000000001"
        && UStatusCode::INVALID_ARGUMENT.refusal_code() == Some(RefusalCode::INVALID_ARGUMENT));
}

fn messaging_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    use up_core::messaging::McuEndpoint;
    use up_core::prelude::*;
    let Ok(topic_u) = UUri::local(0x10AB, 1, 1, 0x8001) else {
        check("messaging local topic", false);
        return;
    };
    let Ok(method_u) = UUri::local(0x10AB, 1, 1, 0x0001) else {
        check("messaging local method", false);
        return;
    };
    let Ok(reply_u) = UUri::local(0x10AC, 1, 1, 0x0000) else {
        check("messaging local reply", false);
        return;
    };
    let (Ok(topic), Ok(method), Ok(caller)) = (
        TopicAddress::local(&topic_u),
        MethodAddress::local(&method_u),
        ReplyAddress::local(&reply_u),
    ) else {
        check("messaging addresses", false);
        return;
    };
    let mut ep: McuEndpoint<CompactBus<4, 32>, 0, 0> = McuEndpoint {
        transport: CompactBus::new(TransportOrigin(21)),
        issuer: UuidIssuer::EMPTY,
    };
    let Ok(bidi) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    ) else {
        check("messaging setup", false);
        return;
    };
    let Ok(pub_h) = ep.open_publisher(topic, EncodingId(1), WireFormatId(1), bidi) else {
        check("messaging open pub", false);
        return;
    };
    let sub_h = Subscriber::from_route(pub_h.route(), Some(EncodingId(1)), WireFormatId(1));
    let Ok(srv) = ep.open_rpc_server(method, caller, EncodingId(1), WireFormatId(1), bidi) else {
        check("messaging open rpc", false);
        return;
    };
    let cli = RpcClient::from_routes(
        (srv.req_route(), srv.resp_route()),
        caller,
        method,
        EncodingId(1),
        WireFormatId(1),
    );
    let s1 = (EpochMs::from_millis(1000), Entropy62::from_u64_masked(1));
    check(
        "messaging send_bytes",
        ep.send_bytes(pub_h.with_ttl(TtlMs::MS_100), s1, b"ok").is_ok(),
    );
    let mut buf = [0u8; 8];
    let mark = ep.drain_mark();
    check(
        "messaging receive_into",
        matches!(
            ep.receive_into(sub_h, mark, &mut buf),
            Ok(RxBytesOutcome::Frame(h))
                if h.ttl() == 100 && h.payload_len() == Some(2) && &buf[..2] == b"ok"
        ),
    );
    let s2 = (EpochMs::from_millis(1001), Entropy62::from_u64_masked(2));
    let Ok(cid) = ep.call_bytes(cli, s2, &[9]) else {
        check("messaging call_bytes", false);
        return;
    };
    let mark = ep.drain_mark();
    let Ok(RxBytesOutcome::Frame(req_hdr)) = ep.poll_request(srv, mark, &mut buf) else {
        check("messaging poll_request", false);
        return;
    };
    check(
        "messaging req_hdr id",
        req_hdr.id() == Some(cid) && !req_hdr.is_expired_at(EpochMs::from_millis(1050)),
    );
    check(
        "messaging same-id reply guard",
        ResponseHeader::from_header(cid, req_hdr, method, caller).is_err(),
    );
    let s3 = (EpochMs::from_millis(1002), Entropy62::from_u64_masked(3));
    check(
        "messaging reply_ok",
        ep.reply_ok(srv, req_hdr, s3, &[buf[0].wrapping_add(1)])
            .is_ok(),
    );
    let mark = ep.drain_mark();
    check(
        "messaging poll_response",
        matches!(
            ep.poll_response(cli, mark, &mut buf),
            Ok(RxBytesOutcome::Frame(h))
                if h.request_id() == Some(cid)
                    && h.commstatus() == Some(UStatusCode::OK)
                    && buf[0] == 10
        ),
    );
}
