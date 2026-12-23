// SPDX-License-Identifier: Apache-2.0
//! Behaviour of the wire-agnostic UUID primitives, including every example
//! row of the uProtocol feature `uuid_string_serialization.feature`.
#![allow(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use core::cmp::Ordering;
use up_core::{UuidError, UuidIssuer, UuidV7State, UUID};

/// The value of a call that must succeed (the crate denies `unwrap_used`).
trait Must<T> {
    fn must(self) -> T;
}

impl<T> Must<T> for Result<T, UuidError> {
    fn must(self) -> T {
        match self {
            Ok(value) => value,
            Err(_) => panic!("unexpected UuidError"),
        }
    }
}

/// `uuid_string_serialization.feature`, scenario 1.
#[test]
fn gherkin_string_round_trip() {
    let (msb, lsb) = (0x0000_0000_0001_7000_u64, 0x8010_1010_1010_1a1a_u64);
    let text = "00000000-0001-7000-8010-101010101a1a";
    let id = UUID::from_words(msb, lsb);
    assert!(&id.to_hyphenated()[..] == text.as_bytes());
    let back = UUID::parse_uprotocol(text.as_bytes()).must();
    assert!(back == id);
    assert!((back.msb(), back.lsb()) == (msb, lsb));
    assert!(text.parse::<UUID>() == Ok(id));
}

/// `uuid_string_serialization.feature`, scenario 2: every row fails, with the
/// stated reason.
#[test]
fn gherkin_string_rejections() {
    let rows = [
        (
            "00000000-0001-0000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-1000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-2000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-3000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-4000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-5000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-6000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-8000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-9000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-a000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-b000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-c000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-d000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-e000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-f000-8000-0000000000ab",
            UuidError::WrongVersion,
        ),
        (
            "00000000-0001-7000-0000-0000000000ab",
            UuidError::WrongVariant,
        ),
        (
            "00000000-0001-7000-4000-0000000000ab",
            UuidError::WrongVariant,
        ),
        (
            "00000000-0001-7000-c000-0000000000ab",
            UuidError::WrongVariant,
        ),
    ];
    assert!(rows.len() == 18);
    for (text, reason) in rows {
        assert!(
            UUID::parse_uprotocol(text.as_bytes()) == Err(reason),
            "{text}"
        );
        // The text itself is well formed; only the uProtocol check refuses it.
        let any = UUID::parse_hyphenated(text.as_bytes()).must();
        assert!(!any.is_uprotocol());
        assert!(&any.to_hyphenated()[..] == text.as_bytes());
    }
}

#[test]
fn text_rejections() {
    let cases = [
        ("", UuidError::InvalidLength),
        (
            "00000000-0001-7000-8010-101010101a1",
            UuidError::InvalidLength,
        ),
        (
            "{00000000-0001-7000-8010-101010101a1a}",
            UuidError::InvalidLength,
        ),
        (
            "00000000_0001_7000_8010_101010101a1a",
            UuidError::MisplacedHyphen,
        ),
        (
            "0000000-00001-7000-8010-101010101a1a",
            UuidError::MisplacedHyphen,
        ),
        (
            "00000000-0001-7000-8010-101010101a1g",
            UuidError::InvalidDigit,
        ),
        (
            "00000000-0001-7000-8010-1010-0101a1a",
            UuidError::InvalidDigit,
        ),
        (
            "00000000-0001-7000-8010-1010101-1a1a",
            UuidError::InvalidDigit,
        ),
        (
            "+0000000-0001-7000-8010-101010101a1a",
            UuidError::InvalidDigit,
        ),
        (
            // 36 bytes but 35 characters: the two UTF-8 bytes are not digits.
            "00000000-0001-7000-8010-10101010\u{e9}1a",
            UuidError::InvalidDigit,
        ),
    ];
    for (text, reason) in cases {
        assert!(
            UUID::parse_hyphenated(text.as_bytes()) == Err(reason),
            "{text}"
        );
        assert!(text.parse::<UUID>() == Err(reason), "{text}");
    }
    let upper = UUID::parse_hyphenated(b"0123ABCD-EF01-7000-8010-ABCDEFabcdef").must();
    assert!(&upper.to_hyphenated()[..] == b"0123abcd-ef01-7000-8010-abcdefabcdef");
}

#[test]
fn fields_bytes_and_text() {
    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012);
    assert!(id.timestamp_ms() == 0x0189_c7a6_8a3c);
    assert!(id.version() == 7);
    assert!(id.variant() == 0b10);
    assert!(id.is_uprotocol());
    assert!(id.as_u128() == 0x0189_c7a6_8a3c_7123_b456_789a_bcde_f012);
    let bytes = id.to_be_bytes();
    assert!(bytes[0] == 0x01);
    assert!(bytes[15] == 0x12);
    assert!(UUID::from_be_bytes(bytes) == id);
    assert!(u128::from_be_bytes(bytes) == id.as_u128());
    let text = id.to_hyphenated();
    assert!(core::str::from_utf8(&text) == Ok("0189c7a6-8a3c-7123-b456-789abcdef012"));
    // Every byte value at every position round-trips through text.
    for position in 0..16 {
        for byte in 0..=u8::MAX {
            let mut raw = [0x5a_u8; 16];
            raw[position] = byte;
            let id = UUID::from_be_bytes(raw);
            assert!(UUID::parse_hyphenated(&id.to_hyphenated()) == Ok(id));
        }
    }
}

#[test]
fn equality_and_ordering() {
    let a = UUID::from_words(1, u64::MAX);
    let b = UUID::from_words(2, 0);
    assert!(a < b);
    assert!(b > a);
    assert_ne!(a, b);
    assert!(a.cmp(&b) == Ordering::Less);
    assert!(b.cmp(&a) == Ordering::Greater);
    assert!(a.cmp(&a) == Ordering::Equal);
    assert!(a.partial_cmp(&b) == Some(Ordering::Less));
    assert!(a.max(b) == b);
    assert!(a.min(b) == a);
    assert!(UuidError::InvalidDigit == UuidError::InvalidDigit);
    assert!(UuidError::InvalidDigit != UuidError::InvalidLength);
    let s = UuidV7State::new(1, 2, 3).must();
    assert!(s == UuidV7State::new(1, 2, 3).must());
    assert!(s != UuidV7State::new(1, 2, 4).must());
}

#[test]
fn expiry() {
    let id = UUID::from_words((1000 << 16) | 0x7000, 0x8000_0000_0000_0000);
    assert!(!id.is_expired(None, u64::MAX));
    assert!(!id.is_expired(Some(0), u64::MAX));
    assert!(!id.is_expired(Some(10), 1010));
    assert!(id.is_expired(Some(10), 1011));
    // The largest timestamp plus the largest TTL does not wrap.
    let late = UUID::from_words(!0x8000, 1 << 63);
    let deadline = (1_u64 << 48) - 1 + u64::from(u32::MAX);
    assert!(!late.is_expired(Some(u32::MAX), deadline));
    assert!(late.is_expired(Some(u32::MAX), deadline + 1));
    let not_v7 = UUID::from_words(1000 << 16, 0);
    assert!(not_v7.is_expired(Some(1), 0));
    assert!(!not_v7.is_expired(None, 0));
}

#[test]
fn v7_state() {
    assert!(UuidV7State::new(1 << 48, 0, 0) == Err(UuidError::OutOfRange));
    assert!(UuidV7State::new(0, 4096, 0) == Err(UuidError::OutOfRange));
    assert!(UuidV7State::new(0, 0, 1 << 62) == Err(UuidError::OutOfRange));
    let s = UuidV7State::new(0xffff_ffff_ffff, 0xfff, (1 << 62) - 1).must();
    assert!((s.unix_ms(), s.counter(), s.entropy()) == (0xffff_ffff_ffff, 0xfff, (1 << 62) - 1));
    let id = s.to_uuid();
    assert!(id.is_uprotocol());
    assert!(id.as_u128() == !(0x8000_u128 << 64) & !(1_u128 << 62));
    assert!(s.next(0xffff_ffff_ffff, 0) == Err(UuidError::CounterExhausted));
    assert!(s.next(5, 0) == Err(UuidError::ClockRollback));
    assert!(s.next(1 << 48, 0) == Err(UuidError::OutOfRange));
    let t = UuidV7State::new(5, 7, 0).must();
    let u = t.next(5, 3).must();
    assert!((u.unix_ms(), u.counter(), u.entropy()) == (5, 8, 3));
    let v = t.next(6, 4).must();
    assert!((v.unix_ms(), v.counter(), v.entropy()) == (6, 0, 4));
}

#[test]
fn issuer_is_strictly_increasing() {
    let mut issuer = UuidIssuer::empty();
    assert!(issuer.newest().is_none());
    let mut last: Option<UUID> = None;
    for k in 0..5000_u64 {
        let now = 100 + k / 3000;
        let id = issuer.issue(k, now, k).must();
        assert!(id.is_uprotocol());
        assert!(last.is_none_or(|previous| previous < id));
        last = Some(id);
        assert!(issuer.revision() == k + 1);
    }
    // Stale revision, clock rollback and out-of-range samples leave the issuer unchanged.
    let newest = issuer.newest().map(UuidV7State::to_uuid);
    assert!(issuer.issue(3, 200, 0) == Err(UuidError::StaleRevision));
    assert!(issuer.issue(5000, 99, 0) == Err(UuidError::ClockRollback));
    assert!(issuer.issue(5000, 1 << 48, 0) == Err(UuidError::OutOfRange));
    assert!(issuer.issue(5000, 200, 1 << 62) == Err(UuidError::OutOfRange));
    assert!(issuer.revision() == 5000);
    assert!(issuer.newest().map(UuidV7State::to_uuid) == newest);
}

#[test]
fn issuer_counter_exhaustion_and_resume() {
    // `UuidV7State` is move-only: each resume gets its own state.
    let top = || UuidV7State::new(42, 0xfff, 1).must();
    assert!(matches!(
        UuidIssuer::resume(top(), 0),
        Err(UuidError::StaleRevision)
    ));
    let mut issuer = UuidIssuer::resume(top(), 10).must();
    assert!(issuer.issue(10, 42, 0) == Err(UuidError::CounterExhausted));
    assert!(issuer.revision() == 10);
    let id = issuer.issue(10, 43, 0).must();
    assert!(id.timestamp_ms() == 43);
    assert!(issuer.newest().map(|s| s.counter()) == Some(0));
    let mut full = UuidIssuer::resume(top(), u64::MAX).must();
    assert!(full.issue(u64::MAX, 50, 0) == Err(UuidError::OutOfRange));
    assert!(full.revision() == u64::MAX);
}

/// `Debug` and `Display` exist outside `--cfg charon`, so the usual test and
/// logging idioms compile.
#[test]
fn debug_and_display() {
    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012);
    assert_eq!(id.to_string(), "0189c7a6-8a3c-7123-b456-789abcdef012");
    assert_eq!(
        format!("{id:<37}|"),
        "0189c7a6-8a3c-7123-b456-789abcdef012 |"
    );
    assert_eq!(id.to_string().parse::<UUID>(), Ok(id));
    assert_eq!(
        UUID::parse_hyphenated(b"0189c7a6-8a3c-7123-b456-789abcdef01"),
        Err(UuidError::InvalidLength)
    );
    assert!(format!("{:?}", UuidError::ClockRollback).contains("ClockRollback"));
    let mut issuer = UuidIssuer::empty();
    let issued = issuer.issue(0, 1000, 7);
    assert_eq!(issued.map(|u| u.timestamp_ms()), Ok(1000));
    assert!(format!("{issuer:?}").contains("UuidIssuer"));
    assert!(format!("{:?}", issuer.newest()).contains("UuidV7State"));
}
