// SPDX-License-Identifier: Apache-2.0
//! Behaviour of the wire-agnostic status primitives. `Debug` (derived outside
//! Charon) lets every comparison use `assert_eq!`.

use up_core::{RefusalCode, UCode, UStatus, UStatusCode};

const NAMES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

#[test]
fn canonical_codes_round_trip() {
    for (raw, name) in (0..).zip(NAMES) {
        let code = UCode::from_i32(raw);
        assert_eq!(code.map(UCode::to_i32), Some(raw));
        assert_eq!(code.map(UCode::is_ok), Some(raw == 0));
        assert_eq!(code.map(UCode::as_str), Some(name));
        let refusal = code.and_then(RefusalCode::from_code);
        assert_eq!(
            refusal.map(|r| r.code().to_i32()),
            (raw != 0).then_some(raw)
        );
    }
    for raw in [i32::MIN, -17, -1, 17, 18, 1000, i32::MAX] {
        assert!(UCode::from_i32(raw).is_none());
    }
}

#[test]
fn open_status_code_keeps_unknown_numbers() {
    for raw in [i32::MIN, -1, 0, 7, 16, 17, i32::MAX] {
        let code = UStatusCode::from_raw(raw);
        assert_eq!(code.raw_code(), raw);
        assert_eq!(code.canonical_code(), UCode::from_i32(raw));
        assert_eq!(code.is_ok(), (raw == 0));
    }
    let converted: UStatusCode = UCode::DataLoss.into();
    assert_eq!(converted, UStatusCode::from_code(UCode::DataLoss));
    assert_eq!(converted.raw_code(), 15);
    assert_ne!(converted, UStatusCode::from_raw(-15));
}

#[test]
fn status_constructors_and_accessors() {
    let ok = UStatus::success();
    assert!(ok.is_ok());
    assert_eq!(ok.into_result(), Ok(()));
    assert_eq!(ok, UStatus::from_code(UCode::Ok));
    assert!(ok.message().is_none());
    assert!(ok.details().is_empty());

    let failed = UStatus::with_message(UCode::NotFound, "");
    assert_eq!(failed.message(), Some(""));
    assert_ne!(failed, UStatus::from_code(UCode::NotFound));
    assert_eq!(failed.canonical_code(), Some(UCode::NotFound));
    assert_eq!(failed.into_result(), Err(failed));

    let unknown = UStatus::from_raw(-42, Some("bad"));
    assert_eq!(unknown.raw_code(), -42);
    assert_eq!(unknown.code(), UStatusCode::from_raw(-42));
    assert!(unknown.canonical_code().is_none());
    assert!(!unknown.is_ok());
}

#[test]
fn status_equality_compares_every_component() {
    let first: &[&[u8]] = &[b"alpha", b"", b"beta"];
    let same: &[&[u8]] = &[b"alpha", b"", b"beta"];
    let reordered: &[&[u8]] = &[b"beta", b"", b"alpha"];
    let shorter: &[&[u8]] = &[b"alpha", b""];
    let code = UStatusCode::from_raw(99);
    let base = UStatus::with_details(code, Some("m"), first);
    assert_eq!(base, UStatus::with_details(code, Some("m"), same));
    assert_ne!(base, UStatus::with_details(code, Some("m"), reordered));
    assert_ne!(base, UStatus::with_details(code, Some("m"), shorter));
    assert_ne!(base, UStatus::with_details(code, Some("n"), first));
    assert_ne!(base, UStatus::with_details(code, None, first));
    assert_ne!(
        base,
        UStatus::with_details(UStatusCode::from_raw(98), Some("m"), first)
    );
    assert_eq!(base.details(), same);
}

#[test]
fn status_equality_distinguishes_presence_and_inner_lengths() {
    let code = UStatusCode::from_raw(-17);
    assert_ne!(
        UStatus::from_raw(-17, None),
        UStatus::from_raw(-17, Some(""))
    );
    assert_ne!(
        UStatus::with_details(code, None, &[b"", b"x"]),
        UStatus::with_details(code, None, &[b"", b"xy"])
    );
}

#[test]
fn status_equality_handles_long_independent_detail_arrays() {
    let code = UStatusCode::from_raw(7);
    for count in [0usize, 1, 17, 65_537] {
        // Separate heaps keep the large outer slices off the test thread's stack.
        let mut left: Vec<&[u8]> = vec![b"".as_slice(); count];
        let mut right = left.clone();
        let a = Vec::from(*b"last");
        let b = a.clone();
        if let (Some(x), Some(y)) = (left.last_mut(), right.last_mut()) {
            *x = &a;
            *y = &b;
        }
        let status = UStatus::with_details(code, None, &left);
        assert_eq!(status, UStatus::with_details(code, None, &right));
        if let Some(last) = right.last_mut() {
            *last = b"lasX";
            assert!(status != UStatus::with_details(code, None, &right));
        }
    }
}

#[test]
fn unknown_status_formatting_covers_signed_extremes() {
    for raw in [i32::MIN, i32::MIN + 1, -100, -1, 17, 100, i32::MAX] {
        assert_eq!(
            UStatusCode::from_raw(raw).to_string(),
            format!("status {raw}")
        );
    }
}
