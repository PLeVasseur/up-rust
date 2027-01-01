// SPDX-License-Identifier: Apache-2.0
//! What callers may rely on: traits, sizes, custody, views and refusals.
//!
//! Most checks here are compile errors, so `cargo test --no-run` finds them.
//! The only credential `up-core` stores is a message token, and its only
//! caller-supplied destinations are in `hex`, so the redaction and
//! untouched-buffer checks cover those.
mod common;

use common::{assert_impl, assert_not_impl, assert_small_copy, check_hash_laws, hash_of};
use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::Hash;
use core::mem::size_of;
use core::str::FromStr;
use up_core::hex::{self, HexError};
use up_core::status::{FaultClass, NonZeroStatusCode};
use up_core::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
use up_core::uri::{UUriError, UriTextBuf};
use up_core::uuid::{SafetyIdIssuer, SafetyIdRefusal, SafetySeed74, UuidError, UuidV7State};
use up_core::{
    AuthorityName, EntityId, RefusalCode, UCode, UStatus, UStatusCode, UUri, UUriRef, UuidIssuer,
    UUID,
};

// Exact 41-item curated `up-core` root compile-check inventory.
#[allow(unused_imports)]
mod curated_root_inventory {
    use up_core::{
        AuthorityName, BootMs, CommitExposure, DrainProfile, DurationMs, EncodingId, EntityId,
        FrameMeta, FrameMetaRef, LeaseError, LeaseEvidence, LoanAccessClass, MethodAddress, MonoMs,
        NoEnvelope, RefusalCode, ReleaseOutcome, ReplyAddress, RouteDirection, RouteHandle,
        RouteSetup, RouteSpec, Rx, SettledCommitError, TopicAddress, Tx, UAttributes,
        UAttributesRef, UCode, UMessage, UMessageType, UPriority, UStatus, UStatusCode, UUri,
        UUriRef, UuidIssuer, WireCodec, WireEnvelope, WireFormatId, UUID,
    };
}

// List every public type here. Rust cannot enumerate them for you.
assert_impl!(
    AuthorityName, EntityId, UUri, UUriError, UUriRef<'static>, UriTextBuf,
    HexError, FaultClass, NonZeroStatusCode,
    RefusalCode, UCode, UStatus<'static>, UStatusCode,
    UUID, UuidError, UuidV7State,
    EpochMs, MonoMs, BootMs, DurationMs, TtlMs, MonoDeadline, EpochDeadline, BootDeadline,
    Entropy62, ExpiryStatus, SafetySeed74, SafetyIdRefusal
    => Send + Sync + Debug + PartialEq + Eq
);
assert_impl!(UuidIssuer, SafetyIdIssuer => Send + Sync + Debug);
assert_impl!(AuthorityName, EntityId, UUri, UUriRef<'static> => Hash + Ord);
assert_impl!(UUriError, UriTextBuf => Hash);
assert_impl!(
    UUID, HexError, UuidError, UCode, RefusalCode, NonZeroStatusCode, UStatusCode, UStatus<'static>,
    FaultClass,
    EpochMs, MonoMs, BootMs, DurationMs, TtlMs, MonoDeadline, EpochDeadline, BootDeadline,
    Entropy62, ExpiryStatus, SafetyIdRefusal
    => Hash
);
assert_impl!(UCode, FaultClass => Display);
assert_impl!(UUID => Ord + Display + FromStr);
assert_impl!(AuthorityName, UUri => Display + FromStr<Err = UUriError>);
assert_impl!(UUriRef<'static>, UriTextBuf => Display);
assert_impl!(
    HexError, UuidError, RefusalCode, NonZeroStatusCode, UStatus<'static>, UStatusCode
    => Display + Error
);
assert_impl!(UUriError => Display + Error);
assert_impl!(AuthorityName, UStatus<'static> => Default);
assert_impl!(UCode => From<RefusalCode>);
assert_impl!(
    NonZeroStatusCode => From<RefusalCode> + From<UUriError> + From<UuidError>
        + From<HexError> + From<SafetyIdRefusal>
);
assert_impl!(
    UStatusCode => From<UCode> + From<RefusalCode> + From<NonZeroStatusCode>
        + From<UUriError> + From<UuidError> + From<HexError> + From<SafetyIdRefusal>
);
assert_impl!(UStatus<'static> => From<UCode> + From<UStatusCode> + From<RefusalCode> + From<NonZeroStatusCode>);
assert_impl!(UUID => From<[u8; 16]> + From<u128> + AsRef<[u8]> + AsRef<[u8; 16]> + TryFrom<&'static [u8]>);
assert_impl!(AuthorityName, UriTextBuf => AsRef<str> + AsRef<[u8]>);
assert_impl!(EntityId => From<u32>);
assert_impl!(u32 => From<EntityId>);
assert_impl!(u128 => From<UUID>);
assert_impl!([u8; 16] => From<UUID>);
assert_impl!(UUri => PartialEq<UUriRef<'static>>);
assert_impl!(UUriRef<'static> => PartialEq<UUri>);

// `Copy` is a decision with a size budget. Larger values and mutable state
// must not be `Copy`, nor may the types that contain them.
assert_small_copy!(FaultClass, SafetyIdRefusal => 1);
assert_small_copy!(NonZeroStatusCode, TtlMs => 4);
assert_small_copy!(
    EpochMs, MonoMs, BootMs, DurationMs,
    MonoDeadline, EpochDeadline, BootDeadline, Entropy62 => 8
);
assert_small_copy!(ExpiryStatus => 24);
assert_small_copy!(
    EntityId, UUriError, UUriRef<'static>, HexError, RefusalCode, UCode,
    UStatus<'static>, UStatusCode, UUID, UuidError => 64
);
assert_not_impl!(
    AuthorityName, UUri, UriTextBuf, UuidV7State, UuidIssuer, SafetySeed74, SafetyIdIssuer => Copy
);
assert_not_impl!(UuidV7State, UuidIssuer, SafetySeed74, SafetyIdIssuer => Clone);

// Exact signatures. Views borrow and cannot fail; `as_ref` stays free for
// `core::convert::AsRef`.
const _: fn(&AuthorityName) -> &[u8] = AuthorityName::as_bytes;
const _: fn(&AuthorityName) -> &str = AuthorityName::as_str;
const _: fn(&UriTextBuf) -> &[u8] = UriTextBuf::as_bytes;
const _: fn(&UriTextBuf) -> &str = UriTextBuf::as_str;
const _: for<'a> fn(&'a UUri) -> &'a AuthorityName = UUri::authority;
const _: for<'a> fn(&'a UUri) -> &'a [u8] = UUri::authority_bytes;
const _: for<'a> fn(&'a UUri) -> UUriRef<'a> = UUri::to_uri_ref;
const _: fn(UUriRef<'static>) -> UUri = UUriRef::to_owned_uuri;
const _: fn(&'static [u8], EntityId, u8, u16) -> Result<UUriRef<'static>, UUriError> =
    UUriRef::try_from_parts;
const _: fn(AuthorityName, EntityId, u8, u16) -> Result<UUri, UUriError> = UUri::new;
const _: fn(&UUri) -> Result<(), UUriError> = UUri::validate;
const _: fn(&UUriRef<'static>) -> Result<(), UUriError> = UUriRef::validate;

// Pure constructors and getters work in constants.
const LOCAL: UUri = UUri::from_packed_fields(
    AuthorityName::empty(),
    EntityId::from_parts(0x10A, 2),
    1,
    0x8001,
);
static ANY: UUri = UUri::any();

/// Compiles only if the bytes borrow the caller's input rather than the view.
fn authority_outlives_the_view<'a>(view: UUriRef<'a>) -> &'a [u8] {
    view.authority_bytes()
}

const ERRORS: [UUriError; 7] = [
    UUriError::InvalidUtf8,
    UUriError::AuthorityTooLong,
    UUriError::InvalidAuthority,
    UUriError::FieldOutOfRange,
    UUriError::ZeroInstanceId,
    UUriError::InvalidSyntax,
    UUriError::TextTooLong,
];

#[test]
fn hash_equality_laws_scalars_and_errors() -> Result<(), &'static str> {
    use HexError::{InvalidDigit, InvalidLength, NibbleOutOfRange, OutputTooSmall};
    use UuidError as E;

    check_hash_laws(
        &[
            InvalidDigit,
            InvalidLength,
            NibbleOutOfRange,
            OutputTooSmall,
            InvalidDigit,
        ],
        4,
    );
    check_hash_laws(
        &[
            E::InvalidLength,
            E::MisplacedHyphen,
            E::InvalidDigit,
            E::WrongVersion,
            E::WrongVariant,
            E::OutOfRange,
            E::StaleRevision,
            E::ClockRollback,
            E::CounterExhausted,
            E::WrongVariant,
        ],
        9,
    );
    let mut codes = Vec::new();
    let mut refusals = Vec::new();
    let mut statuses = Vec::new();
    for raw in 0..=16 {
        let code = UCode::from_i32(raw).ok_or("missing canonical code")?;
        codes.extend([code, UCode::from_i32(code.to_i32()).ok_or("lost code")?]);
        let status = UStatusCode::from_code(code);
        assert_eq!(status, UStatusCode::from_raw(raw));
        assert_eq!(status.to_string(), code.as_str());
        statuses.extend([status, UStatusCode::from_raw(raw)]);
        if raw == 0 {
            assert_eq!(RefusalCode::from_code(code), None);
        } else {
            let refusal = RefusalCode::from_code(code).ok_or("missing refusal")?;
            assert_eq!(refusal.to_string(), code.as_str());
            refusals.extend([
                refusal,
                RefusalCode::from_code(refusal.code()).ok_or("lost refusal")?,
            ]);
        }
    }
    for raw in [i32::MIN, -1, 17, i32::MAX] {
        statuses.extend([UStatusCode::from_raw(raw), UStatusCode::from_raw(raw)]);
    }
    check_hash_laws(&codes, 17);
    check_hash_laws(&refusals, 16);
    check_hash_laws(&statuses, 21);

    let ids: Vec<_> = [
        (0, 0),
        (0, 1),
        (1, 0),
        (u64::MAX, u64::MAX),
        (0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012),
    ]
    .into_iter()
    .flat_map(|(hi, lo)| {
        let id = UUID::from_words(hi, lo);
        [id, UUID::from_be_bytes(id.to_be_bytes())]
    })
    .collect();
    check_hash_laws(&ids, 5);
    for a in &ids {
        for b in &ids {
            assert_eq!(a.cmp(b), a.as_u128().cmp(&b.as_u128()));
            assert_eq!(a.cmp(b).is_eq(), a == b);
        }
    }
    Ok(())
}

#[test]
fn views_borrow_their_input() -> Result<(), UUriError> {
    let host = *b"vehicle-1";
    let view = UUriRef::try_from_parts(&host, EntityId::from_parts(1, 1), 1, 1)?;
    assert!(core::ptr::eq(authority_outlives_the_view(view), &host[..]));
    assert!(ANY.checked_match(&LOCAL)? && LOCAL.is_event());
    let owned = view.to_owned_uuri();
    assert!(core::ptr::eq(
        owned.to_uri_ref().authority_bytes(),
        owned.authority().as_bytes()
    ));
    Ok(())
}

#[test]
fn equality_hash_and_order_agree() -> Result<(), UUriError> {
    let spelled: UUri = "UP://a.b/00aa/0001/01/a1fb".parse()?;
    let minimal: UUri = "//a.b/AA/1/1/A1FB".parse()?;
    assert_eq!(spelled, minimal);
    assert_eq!(hash_of(&spelled), hash_of(&minimal));
    assert_eq!(
        hash_of(&spelled.to_uri_ref()),
        hash_of(&minimal.to_uri_ref())
    );
    assert!(spelled.cmp(&minimal).is_eq() && spelled.to_uri_ref() == minimal.to_uri_ref());

    let names = ["", "*", "a", "a.b", "a.b.c", "b"];
    for (i, left) in names.iter().enumerate() {
        for (j, right) in names.iter().enumerate() {
            let (a, b) = (
                AuthorityName::from_utf8_bytes(left.as_bytes())?,
                AuthorityName::from_utf8_bytes(right.as_bytes())?,
            );
            assert_eq!(a.cmp(&b), i.cmp(&j), "{left:?} {right:?}");
            assert_eq!(a == b, i == j);
            if a == b {
                assert_eq!(hash_of(&a), hash_of(&b));
            }
        }
    }
    Ok(())
}

#[test]
fn debug_prints_text_and_not_the_storage() -> Result<(), UUriError> {
    let address: UUri = "//vehicle-1/10A/2/1/8001".parse()?;
    let shown = [
        format!("{:?}", address.authority()),
        format!("{address:?}"),
        format!("{:?}", address.to_uri_ref()),
        format!("{:?}", address.to_uri_text()?),
    ];
    for text in shown {
        assert!(text.contains("vehicle-1"), "{text}");
        assert!(
            !text.contains("118, 101") && !text.contains("0, 0"),
            "{text}"
        );
    }
    Ok(())
}

#[test]
fn display_round_trips() -> Result<(), UUriError> {
    let address: UUri = "//[2001:db8::7]/A/2/1/8001".parse()?;
    let text = "up://[2001:db8::7]/A/2/1/8001";
    let host = "[2001:db8::7]";
    assert_eq!(address.to_string(), text);
    assert_eq!(address.to_uri_ref().to_string(), text);
    assert_eq!(address.to_uri_text()?.to_string(), text);
    assert_eq!(address.authority().to_string(), host);
    assert_eq!(address.to_string().parse(), Ok(address.clone()));
    assert_eq!(
        address.authority().to_string().parse(),
        Ok(address.authority().clone())
    );
    let id = UUID::from_words(0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
    assert_eq!(id.to_string(), "01234567-89ab-cdef-fedc-ba9876543210");
    Ok(())
}

#[test]
fn errors_display_distinct_text() {
    for (index, error) in ERRORS.iter().enumerate() {
        let text = error.to_string();
        assert!(!text.is_empty());
        assert_eq!(usize::from(error.code()), index + 1);
        for other in ERRORS.iter().skip(index + 1) {
            assert!(error != other && other.to_string() != text);
        }
    }
}

#[test]
fn refused_hex_leaves_the_destination_untouched() {
    let mut out = [0xA5; 3];
    assert_eq!(
        hex::encode_lower_into(&[1, 2], &mut out),
        Err(HexError::OutputTooSmall)
    );
    assert_eq!(
        hex::decode_into(b"01020304", &mut out),
        Err(HexError::OutputTooSmall)
    );
    assert_eq!(
        hex::decode_into(b"01zz", &mut out),
        Err(HexError::InvalidDigit)
    );
    assert_eq!(out, [0xA5; 3]);
}

#[test]
fn shared_errors_display_and_terminate() {
    fn check(error: &dyn Error, expected: &str) {
        assert_eq!(error.to_string(), expected);
        assert!(error.source().is_none());
    }
    for (error, expected) in [
        (HexError::InvalidDigit, "invalid hexadecimal digit"),
        (HexError::InvalidLength, "invalid hexadecimal length"),
        (HexError::NibbleOutOfRange, "nibble out of range"),
        (HexError::OutputTooSmall, "output buffer too small"),
    ] {
        check(&error, expected);
    }
    for (error, expected) in [
        (UuidError::InvalidLength, "invalid UUID length"),
        (UuidError::MisplacedHyphen, "misplaced UUID hyphen"),
        (UuidError::InvalidDigit, "invalid UUID digit"),
        (UuidError::WrongVersion, "wrong UUID version"),
        (UuidError::WrongVariant, "wrong UUID variant"),
        (UuidError::OutOfRange, "UUID input out of range"),
        (UuidError::StaleRevision, "stale issuer revision"),
        (UuidError::ClockRollback, "clock moved backwards"),
        (UuidError::CounterExhausted, "UUID counter exhausted"),
    ] {
        check(&error, expected);
    }
    for (raw, expected) in [
        (0, "OK"),
        (5, "NOT_FOUND"),
        (-7, "status -7"),
        (42, "status 42"),
        (i32::MIN, "status -2147483648"),
        (i32::MAX, "status 2147483647"),
    ] {
        let code = UStatusCode::from_raw(raw);
        check(&code, expected);
        check(
            &UStatus::with_details(code, Some("private"), &[b"secret"]),
            expected,
        );
    }
}
/// Message attributes: the same contract, plus credential redaction.
mod attributes {
    use super::{
        assert_impl, assert_not_impl, assert_small_copy, hash_of, size_of, Debug, Display, Error,
        Hash,
    };
    use up_core::attributes::{
        BudgetExceeded, EncodingClass, EncodingId, EndpointError, HeaderTextField, MethodAddress,
        ReplyAddress, TokenBuf, TopicAddress, TraceParent, TraceParentError, TraceRules,
        UAttributes, UAttributesError, UAttributesRef, UAttributesValidationError, UMessage,
        UMessageType, UPriority,
    };
    use up_core::profiles::{
        CompactAttributes, EcuAttributes, EcuToken, EcuTraceParent, LargeToken,
        LargeTokenAttributes, LargeTokenTraceParent, NarrowToken, NarrowTraceParent,
        StandardAttributes, StandardToken, StandardTraceParent, TracedAttributes,
        TracedTraceParent,
    };
    use up_core::uri::UUriError;
    use up_core::{RefusalCode, UStatusCode, UUri, UUID};

    assert_impl!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        TokenBuf<8>, TopicAddress<'static>,
        TraceParent<64>, TraceParentError, TraceRules,
        EcuAttributes, StandardAttributes, UAttributes<8, 300>, UAttributesError,
        UAttributesRef<'static>, UAttributesValidationError, UMessage<'static>, UMessageType,
        UPriority => Send + Sync + Debug + PartialEq + Eq
    );
    assert_impl!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        TopicAddress<'static>,
        TraceParent<64>, TraceParentError, TraceRules,
        UAttributesError, UAttributesRef<'static>, UAttributesValidationError, UMessage<'static>,
        UMessageType, UPriority => Clone
    );
    assert_impl!(UMessageType, UPriority, EncodingId => Hash + Ord + Display);
    const _: () = assert!(size_of::<TraceParentError>() == 1);
    const _: () = assert!(size_of::<UAttributesValidationError>() == 2);
    assert_not_impl!(EcuAttributes, StandardAttributes, UAttributesRef<'static>, TokenBuf<8> => Hash);
    assert_impl!(EncodingClass, TraceRules => Hash);
    assert_impl!(MethodAddress<'static>, ReplyAddress<'static>, TopicAddress<'static> => Hash);
    assert_impl!(
        EndpointError, TraceParentError, UAttributesError, UAttributesValidationError => Display + Error + Hash
    );
    assert_impl!(
        UStatusCode => From<EndpointError>
            + From<BudgetExceeded>
            + From<TraceParentError>
            + From<UAttributesError>
            + From<UAttributesValidationError>
    );
    assert_impl!(TraceParent<64> => AsRef<[u8]>);
    assert_impl!(EncodingId => From<u16> + TryFrom<u32>);
    assert_impl!(u16, u32 => From<EncodingId>);
    assert_impl!(UMessageType, UPriority => TryFrom<i32>);
    assert_impl!(i32 => From<UMessageType> + From<UPriority>);
    assert_impl!(
        TopicAddress<'static>, MethodAddress<'static>, ReplyAddress<'static>
        => AsRef<UUri> + TryFrom<&'static UUri>
    );
    assert_impl!(UAttributesRef<'static>, TraceRules => Default);

    assert_small_copy!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        TopicAddress<'static>,
        TraceParentError, TraceRules, UAttributesError, UAttributesValidationError,
        UMessageType, UPriority => 64
    );
    // Large values, and credential storage of any size.
    assert_not_impl!(
        EcuAttributes, StandardAttributes, CompactAttributes, UAttributesRef<'static>,
        UMessage<'static>, EcuToken, StandardToken, TokenBuf<0>, EcuTraceParent => Copy
    );
    assert_not_impl!(
        TokenBuf<8>, StandardToken, EcuAttributes, StandardAttributes, CompactAttributes,
        UAttributes<8, 300> => Clone
    );
    // Copying the bytes out must be written as such.
    assert_not_impl!(TokenBuf<8> => Display);
    assert_not_impl!(TokenBuf<8> => AsRef<[u8]>);

    // Explicit profile aliases expand to the exact const-generic capacities.
    const _: fn(CompactAttributes) -> UAttributes<0, 0> = |h| h;
    const _: fn(TracedAttributes) -> UAttributes<0, 55> = |h| h;
    const _: fn(TracedTraceParent) -> TraceParent<55> = |t| t;
    const _: fn(NarrowToken) -> TokenBuf<256> = |t| t;
    const _: fn(NarrowTraceParent) -> TraceParent<128> = |t| t;
    const _: fn(EcuAttributes) -> UAttributes<512, 128> = |h| h;
    const _: fn(StandardAttributes) -> UAttributes<2048, 128> = |h| h;
    const _: fn(StandardTraceParent) -> TraceParent<128> = |t| t;
    const _: fn(LargeTokenAttributes) -> UAttributes<4096, 128> = |h| h;
    const _: fn(LargeToken) -> TokenBuf<4096> = |t| t;
    const _: fn(LargeTokenTraceParent) -> TraceParent<128> = |t| t;

    assert_impl!(HeaderTextField, BudgetExceeded => Send + Sync + Debug + PartialEq + Eq + Hash);
    assert_impl!(BudgetExceeded => Display + Error);
    assert_small_copy!(HeaderTextField => 1);
    assert_small_copy!(BudgetExceeded => 8);
    const _: () = assert!(size_of::<BudgetExceeded>() == 8);

    const _: fn(&TraceParent<57>, TraceRules) -> Result<(), TraceParentError> =
        TraceParent::<57>::validate;

    #[test]
    fn traceparent_diagnostics_distinguish_repairs() -> Result<(), UAttributesError> {
        use TraceParentError::{EmptyExtension, ForbiddenVersion, ZeroParentId, ZeroTraceId};
        use TraceRules::{KnownPrefix, NonEmptyExtension};
        for (bytes, cause) in [
            (
                b"ff-00000000000000000000000000000001-2000000000000000-cf-?",
                ForbiddenVersion,
            ),
            (
                b"ae-00000000000000000000000000000001-0000000000000000-cf-!",
                ZeroParentId,
            ),
            (
                b"b7-00000000000000000000000000000000-6000000000000000-7f-!",
                ZeroTraceId,
            ),
            (
                b"ff-00000000000000000000000000000002-6000000000000000-7f-!",
                ForbiddenVersion,
            ),
        ] {
            let trace = TraceParent::<57>::from_bytes(bytes)?;
            for rules in [KnownPrefix, NonEmptyExtension] {
                assert_eq!(trace.validate(rules), Err(cause));
                assert_eq!(trace.is_valid(rules), trace.validate(rules).is_ok());
                assert_eq!(rules.validate(bytes), trace.validate(rules));
            }
            assert!(cause.source().is_none());
            assert!(!cause.to_string().is_empty());
        }
        let bare = TraceParent::<57>::from_bytes(
            b"b7-00000000000000000000000000000002-6000000000000000-7f-",
        )?;
        let repaired = TraceParent::<57>::from_bytes(
            b"b7-00000000000000000000000000000002-6000000000000000-7f--",
        )?;
        assert_eq!(bare.validate(KnownPrefix), Ok(()));
        assert_eq!(bare.validate(NonEmptyExtension), Err(EmptyExtension));
        for rules in [KnownPrefix, NonEmptyExtension] {
            assert_eq!(bare.is_valid(rules), bare.validate(rules).is_ok());
            assert_eq!(repaired.validate(rules), Ok(()));
            assert!(repaired.is_valid(rules));
        }
        Ok(())
    }

    // Views borrow and cannot fail.
    const _: fn(&TokenBuf<8>) -> &[u8] = TokenBuf::<8>::as_bytes;
    const _: fn(&TraceParent<300>) -> &[u8] = TraceParent::<300>::as_bytes;
    const _: fn(&EcuAttributes) -> UAttributesRef<'_> = EcuAttributes::as_attributes_ref;
    const _: fn(&EcuAttributes) -> Option<&[u8]> = EcuAttributes::token;
    const _: fn(&EcuAttributes) -> Option<&[u8]> = EcuAttributes::traceparent;
    const _: fn(&EcuAttributes) -> Option<&UUri> = EcuAttributes::source;
    const _: fn(&EcuAttributes) -> Option<UStatusCode> = EcuAttributes::commstatus;
    const _: fn(&UAttributesRef<'_>) -> Result<UAttributes<8, 8>, UAttributesError> =
        UAttributes::<8, 8>::from_ref;
    const _: fn(&UAttributesRef<'static>, bool) -> Result<(), UAttributesValidationError> =
        UAttributesRef::validate;
    const _: fn(&UMessage<'static>) -> Result<(), UAttributesValidationError> = UMessage::validate;
    const _: fn(Option<UPriority>) -> UPriority = UPriority::originate;
    // `source` and `sink` have different types, so swapping them does not compile.
    const _: fn(
        UUID,
        ReplyAddress<'static>,
        MethodAddress<'static>,
        u32,
    ) -> Result<UAttributesRef<'static>, UAttributesValidationError> = UAttributesRef::request;
    const _: fn(
        UUID,
        TopicAddress<'static>,
        ReplyAddress<'static>,
    ) -> Result<UAttributesRef<'static>, UAttributesValidationError> = UAttributesRef::notification;

    // Constructors and getters without a check work in constants.
    const EMPTY: UAttributesRef<'static> = UAttributesRef::empty();
    const CLASS: EncodingClass = EncodingId::CONTRACT.class();

    /// Compiles only if the header borrows the caller's bytes.
    fn with_token<'a>(token: &'a [u8]) -> UAttributesRef<'a> {
        UAttributesRef {
            token: Some(token),
            ..UAttributesRef::empty()
        }
    }

    /// Both formats of a value that holds or borrows `token`.
    fn shown(value: &dyn Debug) -> [String; 2] {
        [format!("{value:?}"), format!("{value:#?}")]
    }

    /// Every public type that holds or borrows a token, rendered with `token`.
    fn renderings(
        token: &[u8],
        method: &UUri,
        caller: &UUri,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let (source, sink) = (ReplyAddress::new(caller)?, MethodAddress::new(method)?);
        let mut view = UAttributesRef::request(id, source, sink, 1_000)?;
        view.token = Some(token);
        let owned = EcuAttributes::from_ref(&view)?;
        let small = UAttributes::<64, 0>::from_ref(&view)?;
        let message = UMessage::new(view.clone(), None);
        assert!(message.can_send());
        let mut out = Vec::new();
        for value in [
            &TokenBuf::<64>::from_bytes(token)? as &dyn Debug,
            &view,
            &owned.as_attributes_ref(),
            &owned,
            &small,
            &message,
            &Some(&owned),
        ] {
            out.extend(shown(value));
        }
        Ok(out)
    }

    /// Compares with `assert!`, so a failure does not print a credential. The
    /// lengths differ too: not even the size of a token may show.
    #[test]
    fn debug_reveals_nothing_about_a_token() -> Result<(), Box<dyn Error>> {
        let (method, caller): (UUri, UUri) = ("/B/1/1/7".parse()?, "/A/1/1/0".parse()?);
        let first = renderings(b"hunter2-secret-a", &method, &caller)?;
        let others = [
            &b"QWxhZGRpbjpvcGVu"[..],
            b"\x00\xff\x00\xff\x00\xff\x00\xff\x00\xff\x00\xff\x00\xff\x00\xff",
            b"x",
            b"",
            &[b'z'; 64],
        ];
        // One pair is enough for Miri, which formats slowly.
        let count = if cfg!(miri) { 1 } else { others.len() };
        for other in others.into_iter().take(count) {
            assert!(first == renderings(other, &method, &caller)?);
        }
        for text in &first {
            assert!(!text.contains("hunter2") && !text.contains("secret"));
            // The first two bytes in decimal and hexadecimal.
            assert!(!text.contains("104, 117") && !text.contains("68, 75"));
            assert!(!text.contains("len") && !text.contains("16"));
        }
        // Presence does show, as in every other optional field.
        let absent = format!("{EMPTY:?}");
        assert!(absent.contains("token: None"));
        let present = format!("{:?}", with_token(b"t"));
        assert!(present.contains("token: Some(<redacted>)"));
        Ok(())
    }

    #[test]
    fn debug_shows_text_and_the_payload_length() -> Result<(), Box<dyn Error>> {
        let topic: UUri = "//vehicle-1/B/1/1/8001".parse()?;
        let message = UMessage {
            attributes: Some(UAttributesRef {
                source: Some(&topic),
                traceparent: Some(b"00-ab\xff\""),
                ..EMPTY
            }),
            payload: Some(b"private"),
        };
        let text = format!("{message:?}");
        assert!(
            text.contains("vehicle-1") && text.contains(r#"Some("00-ab\xff\"")"#),
            "{text}"
        );
        assert!(
            text.contains("payload: Some(<7 bytes>)") && !text.contains("private"),
            "{text}"
        );
        let trace = TraceParent::<8>::from_bytes(b"00-ab")?;
        assert_eq!(format!("{trace:?}"), r#"TraceParent("00-ab")"#);
        Ok(())
    }

    #[test]
    fn errors_display_distinct_text() {
        use UAttributesValidationError as E;
        fn check<T: Error + PartialEq>(errors: &[T]) {
            let texts: Vec<String> = errors.iter().map(ToString::to_string).collect();
            for (index, (error, text)) in errors.iter().zip(&texts).enumerate() {
                assert!(!text.is_empty());
                assert!(!errors.iter().skip(index + 1).any(|other| other == error));
                assert!(!texts.iter().skip(index + 1).any(|other| other == text));
            }
        }
        check(&[
            UAttributesError::UnknownMessageType,
            UAttributesError::UnknownPriority,
            UAttributesError::EncodingTooWide,
            UAttributesError::TokenTooLong,
            UAttributesError::TraceParentTooLong,
        ]);
        let malformed = EndpointError::Malformed(UUriError::ZeroInstanceId);
        check(&[
            malformed,
            EndpointError::Wildcard,
            EndpointError::NotTopic,
            EndpointError::NotMethod,
            EndpointError::NotReply,
        ]);
        check(&[
            E::MissingAttributes,
            E::MissingMessageType,
            E::NotRequest,
            E::PriorityOutOfRange,
            E::MissingSource,
            E::InvalidSource(malformed),
            E::MissingSink,
            E::InvalidSink(malformed),
            E::SinkNotAuthorityOnly,
            E::UnexpectedRequestId,
            E::UnexpectedCommstatus,
            E::UnexpectedPermissionLevel,
            E::UnexpectedToken,
            E::PriorityBelowRpc,
            E::MissingTtl,
            E::MissingRequestId,
            E::InvalidRequestId,
            E::MissingId,
            E::InvalidId,
            E::InvalidTraceparent(TraceParentError::BadLength),
            E::MissingEncoding,
            E::UnexpectedEncoding,
        ]);
        let bad = E::InvalidTraceparent(TraceParentError::BadLength);
        let cause = bad
            .source()
            .and_then(|e| e.downcast_ref::<TraceParentError>());
        assert_eq!(cause, Some(&TraceParentError::BadLength));
        assert!(cause.is_some_and(|e| e.source().is_none()));
        // The whole chain is reachable.
        let error = E::InvalidSink(malformed);
        let mut chain = vec![error.to_string()];
        let mut next = Error::source(&error);
        while let Some(cause) = next {
            chain.push(cause.to_string());
            next = cause.source();
        }
        assert_eq!(
            chain,
            [
                "sink address does not fit the message type",
                "address is not well formed",
                "entity instance identifier is zero"
            ]
        );
    }

    #[test]
    fn equality_hash_and_order_agree() {
        let classes = [
            UPriority::CS0,
            UPriority::CS1,
            UPriority::CS2,
            UPriority::CS3,
            UPriority::CS4,
            UPriority::CS5,
            UPriority::CS6,
        ];
        for (i, a) in classes.iter().enumerate() {
            for (j, b) in classes.iter().enumerate() {
                assert_eq!(a.cmp(b), i.cmp(&j));
                assert_eq!(a.partial_cmp(b), i.partial_cmp(&j));
                assert_eq!(a == b, i == j);
                if a == b {
                    assert_eq!(hash_of(a), hash_of(b));
                }
            }
        }
        let kinds = [
            UMessageType::Publish,
            UMessageType::Request,
            UMessageType::Response,
            UMessageType::Notification,
        ];
        for (a, b) in kinds.iter().flat_map(|a| kinds.iter().map(move |b| (a, b))) {
            assert_eq!(a.cmp(b), a.to_i32().cmp(&b.to_i32()));
            if a == b {
                assert_eq!(hash_of(a), hash_of(b));
            }
        }
        assert_eq!(hash_of(&EncodingId(7)), hash_of(&EncodingId::from(7)));
        assert!(EncodingId(7) < EncodingId(8) && CLASS == EncodingClass::Contract);
    }

    #[test]
    fn message_and_profile_sizes_stay_bounded() {
        assert!(size_of::<UMessage<'static>>() <= 128);
        assert!(size_of::<CompactAttributes>() + 512 <= size_of::<EcuAttributes>());
        assert!(size_of::<CompactAttributes>() + 2048 <= size_of::<StandardAttributes>());
        assert_eq!(RefusalCode::from_code(up_core::UCode::Ok), None);
    }
}

/// Frames, tokens, transports and wire traits.
mod transport {
    use super::{
        assert_impl, assert_not_impl, assert_small_copy, hash_of, size_of, Debug, Display, Error,
        Hash,
    };
    use up_core::frame::{
        AdmissionPath, BidiRoute, DrainMark, DrainProfile, FrameMeta, FrameMetaRef, LeaseEvidence,
        LoanAccessClass, PayloadSizing, RouteDirection, RouteHandle, RouteSetup, RouteSpec,
        RxRoute, TransportOrigin, TxRoute, WireFormatId,
    };
    use up_core::lease::{
        CommitExposure, LeaseError, LeaseState, LeaseTable, ReleaseOutcome, RxLease,
        SettledCommitError, TxReservation,
    };
    use up_core::loopback::{Loopback, LOOPBACK_ALIGN, LOOPBACK_META_CAP};
    use up_core::platform::PowerOfTwoAlign;
    use up_core::profiles::{
        CompactBus, CompactFrame, EcuBus, EcuEthernetBus, EcuFrame, LargeTokenBus, LargeTokenFrame,
        StandardBus, StandardEthernetBus, StandardFrame, TracedBus, TracedFrame,
    };
    use up_core::status::{FaultClass, NonZeroStatusCode};
    use up_core::wire::{decode_framed, encode_framed, NoEnvelope, WireCodec, WireEnvelope};
    use up_core::{
        EncodingId, RefusalCode, Rx, Tx, UAttributes, UAttributesRef, UCode, UMessage, UStatusCode,
    };

    assert_impl!(
        AdmissionPath, BidiRoute, CommitExposure, DrainMark, DrainProfile, EcuFrame,
        StandardFrame, FrameMeta<8, 300>, FrameMetaRef<'static>, LeaseError<TxReservation>,
        LeaseError<RxLease>, LeaseEvidence, LeaseState, LoanAccessClass, NoEnvelope, PayloadSizing,
        PowerOfTwoAlign, ReleaseOutcome, RouteDirection, RouteHandle, RouteSetup,
        RouteSpec<'static>, RxLease, RxRoute, SettledCommitError, TransportOrigin, TxReservation,
        TxRoute, WireFormatId
            => Send + Sync + Debug + PartialEq + Eq
    );
    assert_small_copy!(NoEnvelope, CommitExposure, LoanAccessClass, ReleaseOutcome => 1);
    assert_small_copy!(DrainProfile, SettledCommitError => 8);
    assert_small_copy!(TxRoute, RxRoute, BidiRoute => 12);
    assert_small_copy!(RouteSpec<'static> => 24);
    assert_small_copy!(LeaseEvidence => 32);
    assert_small_copy!(
        AdmissionPath, DrainMark, LeaseState, PayloadSizing, RouteDirection, RouteHandle,
        RouteSetup, TransportOrigin, WireFormatId => 64
    );
    assert_impl!(NoEnvelope => Hash + Default);
    assert_impl!(CommitExposure, ReleaseOutcome, SettledCommitError => Display + Hash);
    assert_impl!(DrainProfile, LeaseEvidence, LoanAccessClass => Hash);
    assert_impl!(FrameMetaRef<'static> => Clone);
    assert_not_impl!(FrameMetaRef<'static> => Copy);
    assert_not_impl!(FrameMetaRef<'static> => Hash);
    assert_impl!(TxRoute, RxRoute, BidiRoute => Hash + Ord);
    assert_impl!(LeaseTable<4>, EcuBus<4, 64> => Send + Sync + Debug);
    assert_impl!(
        LeaseError<TxReservation>, LeaseError<RxLease>, SettledCommitError => Display + Error
    );
    assert_impl!(
        SettledCommitError => From<LeaseError<TxReservation>> + From<LeaseError<RxLease>>
    );
    assert_impl!(
        UStatusCode => From<SettledCommitError> + From<LeaseError<TxReservation>>
            + From<LeaseError<RxLease>>
    );
    assert_not_impl!(SettledCommitError => From<RefusalCode>);
    assert_not_impl!(SettledCommitError => From<UStatusCode>);
    assert_not_impl!(SettledCommitError => From<NonZeroStatusCode>);
    assert_not_impl!(EcuFrame, CompactFrame, FrameMeta<8, 300> => Clone);
    assert_not_impl!(FrameMeta<8, 300> => Copy);
    assert_impl!(DrainMark, RouteHandle, TransportOrigin, WireFormatId => Hash + Ord);
    assert_impl!(AdmissionPath, LeaseState, PayloadSizing, RouteDirection, RouteSetup => Hash);
    assert_not_impl!(
        LeaseError<TxReservation>, LeaseError<RxLease>, EcuFrame, TxReservation, RxLease => Hash
    );

    #[test]
    fn scalar_displays_match_labels() {
        assert_eq!(UCode::Ok.to_string(), "OK");
        assert_eq!(EncodingId(7).to_string(), "7");
        assert_eq!(up_core::UPriority::CS4.to_string(), "CS4");
        assert_eq!(
            up_core::UMessageType::Publish.to_string(),
            up_core::UMessageType::Publish.as_cloud_event_str()
        );
        assert_eq!(LOOPBACK_ALIGN, 64);
        assert_eq!(LOOPBACK_META_CAP, 256);
        assert_eq!(
            CommitExposure::NotExposed.to_string(),
            "no receiver has seen the frame"
        );
        assert_eq!(
            CommitExposure::Uncertain.to_string(),
            "a receiver may have seen the frame"
        );
        assert_eq!(
            ReleaseOutcome::SharedRelinquished.to_string(),
            "shared read-only slot relinquished"
        );
        assert_eq!(
            ReleaseOutcome::ExclusiveScrubbed.to_string(),
            "exclusive slot scrubbed"
        );
        assert_eq!(
            ReleaseOutcome::PhysicallyReturned.to_string(),
            "slot physically returned"
        );
    }

    // Large at any capacity, or live custody tokens that must never duplicate.
    assert_not_impl!(
        LeaseError<TxReservation>, LeaseError<RxLease>, EcuFrame, CompactFrame, TxReservation,
        RxLease, LeaseTable<4>, EcuBus<4, 64> => Copy
    );
    assert_not_impl!(
        LeaseError<TxReservation>, LeaseError<RxLease>, TxReservation, RxLease,
        LeaseTable<4>, EcuBus<4, 64> => Clone
    );

    // Explicit profile aliases implement Tx + Rx.
    macro_rules! assert_bus_profile {
        ($frame:ty, $bus:ty, $tok:literal, $tr:literal) => {
            const _: fn($frame) -> FrameMeta<$tok, $tr> = |f| f;
            assert_impl!($bus => Tx + Rx);
        };
    }
    assert_bus_profile!(CompactFrame, CompactBus<2, 8>, 0, 0);
    assert_bus_profile!(TracedFrame, TracedBus<2, 8>, 0, 55);
    assert_bus_profile!(EcuFrame, EcuBus<2, 8>, 512, 128);
    assert_bus_profile!(StandardFrame, StandardBus<2, 8>, 2048, 128);
    assert_bus_profile!(LargeTokenFrame, LargeTokenBus<2, 8>, 4096, 128);
    const _: fn(EcuEthernetBus<2>) -> EcuBus<2, 1500> = |b| b;
    const _: fn(StandardEthernetBus<2>) -> StandardBus<2, 1500> = |b| b;

    #[test]
    fn signatures_are_exact() {
        type Bus = Loopback<2, 8, 0, 128>;
        type M = FrameMeta<0, 128>;
        type Res<T> = Result<T, UStatusCode>;

        let _: fn(&M) -> Res<()> = FrameMeta::validate_for_send;
        let _: fn(&UAttributes<0, 128>, Option<usize>) -> Res<()> = FrameMeta::check_attributes_len;
        let _: fn(&UAttributesRef<'_>, Option<usize>, WireFormatId) -> Res<M> = FrameMeta::for_len;
        let _: fn(&mut Bus, RouteSpec<'_>, RouteSetup) -> Res<RouteHandle> = Tx::prepare_tx;
        let _: fn(&mut Bus, RouteHandle) -> Res<()> = Tx::retire_tx;
        type ReserveFn =
            fn(&mut Bus, RouteHandle, &FrameMetaRef<'_>, Option<&[u8]>) -> Res<TxReservation>;
        let _: ReserveFn = Tx::reserve;
        let _: for<'a> fn(&'a mut Bus, &TxReservation) -> Res<&'a mut [u8]> = Tx::slot_mut;
        type LeaseRes<T> = Result<(), LeaseError<T>>;
        let _: fn(&mut Bus, TxReservation, Option<u32>) -> LeaseRes<TxReservation> = Tx::commit;
        let _: fn(&mut Bus, TxReservation) -> LeaseRes<TxReservation> = Tx::abort;
        let _: fn(
            &mut Bus,
            RouteHandle,
            &UMessage<'_>,
            WireFormatId,
        ) -> Result<(), SettledCommitError> = Tx::send;

        let _: fn(&mut Bus, RouteSpec<'_>, RouteSetup) -> Res<RouteHandle> = Rx::prepare_rx;
        let _: fn(&mut Bus, RouteHandle) -> Res<()> = Rx::retire_rx;
        let _: fn(&Bus, RouteHandle) -> Res<DrainProfile> = Rx::drain_profile;
        let _: fn(&Bus) -> DrainMark = Rx::drain_mark;
        let _: fn(&mut Bus, RouteHandle, DrainMark) -> Res<Option<RxLease>> = Rx::poll;
        let _: for<'a> fn(&'a Bus, &RxLease) -> Res<FrameMetaRef<'a>> = Rx::meta;
        let _: for<'a> fn(&'a Bus, &RxLease) -> Res<Option<&'a [u8]>> = Rx::metadata_bytes;
        let _: fn(&Bus, &RxLease) -> Res<LeaseEvidence> = Rx::lease_evidence;
        let _: for<'a> fn(&'a Bus, &RxLease) -> Res<Option<&'a [u8]>> = Rx::payload;
        let _: fn(&Bus, &RxLease, &mut [u8]) -> Res<Option<usize>> = Rx::copy_payload_into;
        let _: for<'a> fn(&'a Bus, &RxLease) -> Res<UMessage<'a>> = Rx::message;
        let _: fn(&mut Bus, RxLease) -> Result<ReleaseOutcome, LeaseError<RxLease>> = Rx::release;

        fn check_wire<C: WireCodec, E: WireEnvelope>(
            c: &C,
            e: &E,
            m: &C::Message,
            buf: &mut [u8],
            out: &mut C::Message,
        ) -> Res<()> {
            let n = encode_framed(c, e, m, buf)?;
            decode_framed(c, e, &buf[..n], out)
        }
        let _ = check_wire::<crate::common::CompactWire<0, 0>, NoEnvelope>;
    }

    // Tokens, lease errors, and tables can be constructed in constants.
    const ISSUED: TxReservation = TxReservation::issue(TransportOrigin(1), 2, 3, 4);
    const LOANED: RxLease = RxLease::issue(TransportOrigin(1), 2, 3);
    const NORMALIZED_ERR: LeaseError<TxReservation> = LeaseError::consumed(UStatusCode::OK);
    const UNCERTAIN_ERR: LeaseError<TxReservation> =
        LeaseError::uncertain(UStatusCode::UNAVAILABLE);
    const FOREIGN_ERR: LeaseError<TxReservation> = LeaseError::returned(
        UStatusCode::FAILED_PRECONDITION,
        TxReservation::issue(TransportOrigin(1), 2, 3, 4),
    );
    static TABLE: LeaseTable<2> = LeaseTable::new(TransportOrigin(1));

    #[test]
    fn issued_tokens_and_lease_errors_preserve_invariants() {
        assert_eq!(ISSUED.origin(), LOANED.origin());
        assert_eq!((ISSUED.slot(), LOANED.slot()), (2, 2));
        assert_eq!((ISSUED.generation(), LOANED.generation()), (3, 3));
        assert_eq!(ISSUED.capacity(), 4);
        assert_ne!(ISSUED, TxReservation::issue(TransportOrigin(9), 2, 3, 4));
        assert_ne!(LOANED, RxLease::issue(TransportOrigin(9), 2, 3));
        assert_eq!(NORMALIZED_ERR.status(), UCode::Internal.into());
        assert_eq!(NORMALIZED_ERR.exposure(), CommitExposure::NotExposed);
        assert!(!NORMALIZED_ERR.is_uncertain());
        assert_eq!(NORMALIZED_ERR.into_token(), None);
        assert_eq!(UNCERTAIN_ERR.status(), UStatusCode::UNKNOWN);
        assert!(!UNCERTAIN_ERR.status().is_retryable());
        assert_eq!(
            UNCERTAIN_ERR.settled().raw_status_for_diagnostics(),
            NonZeroStatusCode::UNAVAILABLE
        );
        assert_eq!(UNCERTAIN_ERR.exposure(), CommitExposure::Uncertain);
        assert!(UNCERTAIN_ERR.is_uncertain());
        assert_eq!(UNCERTAIN_ERR.into_token(), None);
        assert_eq!(FOREIGN_ERR.status(), UCode::FailedPrecondition.into());
        assert_eq!(FOREIGN_ERR.exposure(), CommitExposure::NotExposed);
        assert!(!FOREIGN_ERR.is_uncertain());
        assert_eq!(
            FOREIGN_ERR.into_token(),
            Some(TxReservation::issue(TransportOrigin(1), 2, 3, 4))
        );
        assert_eq!(TABLE.free_slots(), 2);
        assert!(size_of::<LeaseError<TxReservation>>() <= 40);
        assert!(size_of::<LeaseError<RxLease>>() <= 40);
    }

    /// A loopback that holds one frame with this token and payload, in each
    /// custody state, and every value that lends or describes it.
    fn renderings(token: &[u8], payload: &[u8]) -> Result<Vec<String>, Box<dyn Error>> {
        let reply: up_core::UUri = "/BB/1/1/0".parse()?;
        let method: up_core::UUri = "/AA/1/1/7".parse()?;
        let id = up_core::UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let mut header = UAttributesRef::request(
            id,
            up_core::ReplyAddress::new(&reply)?,
            up_core::MethodAddress::new(&method)?,
            1000,
        )?;
        header.encoding = Some(EncodingId(1));
        header.token = Some(token);
        header.validate(true)?;

        let frame = FrameMeta::<64, 128>::describe(&header, Some(payload), WireFormatId(1))?;
        let mut bus = Loopback::<2, 64, 64, 128>::new(TransportOrigin(1));
        let setup = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            8,
            64,
        )?;
        let route = bus.prepare_tx(
            RouteSpec::new(&reply, Some(&method), WireFormatId(1)),
            setup,
        )?;
        let mut shown = Vec::new();
        let mut show =
            |value: &dyn Debug| shown.extend([format!("{value:?}"), format!("{value:#?}")]);
        let tx = bus.reserve(
            route,
            &frame.as_frame_ref(),
            if token.is_empty() { None } else { Some(token) },
        )?;
        bus.slot_mut(&tx)?.copy_from_slice(payload);
        show(&bus);
        bus.commit(tx, Some(u32::try_from(payload.len())?))?;
        show(&bus);
        let mark = bus.drain_mark();
        let Some(rx) = bus.poll(route, mark)? else {
            return Err("no frame".into());
        };
        show(&bus);
        show(&frame);
        show(&bus.meta(&rx)?);
        show(&bus.message(&rx)?);
        Ok(shown)
    }

    #[test]
    fn debug_shows_neither_tokens_nor_payloads() -> Result<(), Box<dyn Error>> {
        let first = renderings(b"hunter2-secret-a", b"private-payload!")?;
        assert_eq!(first, renderings(b"short", b"private-payload!")?);
        assert_eq!(first, renderings(b"", b"private-payload!")?);
        assert!(first == renderings(b"QWxhZGRpbjpvcGVu", b"\x00\xff0123456789abcd")?);
        for text in &first {
            for part in [
                "hunter2", "private", "104, 117", "112, 114", "0x70", "68, 75",
            ] {
                assert!(!text.contains(part), "{part}");
            }
            assert!(text.contains("<redacted>"));
        }
        assert!(first.iter().any(|text| text.contains("<64 bytes>")));
        Ok(())
    }

    #[test]
    fn lease_errors_display_and_convert() {
        for (status, expected) in [
            (
                UStatusCode::FAILED_PRECONDITION,
                "lease refused: FAILED_PRECONDITION",
            ),
            (
                UStatusCode::from_raw(i32::MIN),
                "lease refused: status -2147483648",
            ),
            (UStatusCode::OK, "lease refused: INTERNAL"),
        ] {
            let err: LeaseError<RxLease> = LeaseError::consumed(status);
            assert_eq!(err.to_string(), expected);
            let converted: UStatusCode = err.into();
            assert!(!converted.is_ok());
        }
        for (raw_code, raw_nz, raw_label, pre_class) in [
            (
                UStatusCode::UNAVAILABLE,
                NonZeroStatusCode::UNAVAILABLE,
                "UNAVAILABLE",
                FaultClass::Transient,
            ),
            (
                UStatusCode::RESOURCE_EXHAUSTED,
                NonZeroStatusCode::RESOURCE_EXHAUSTED,
                "RESOURCE_EXHAUSTED",
                FaultClass::Capacity,
            ),
            (
                UStatusCode::DEADLINE_EXCEEDED,
                NonZeroStatusCode::DEADLINE_EXCEEDED,
                "DEADLINE_EXCEEDED",
                FaultClass::Transient,
            ),
        ] {
            let unc: LeaseError<TxReservation> = LeaseError::uncertain(raw_code);
            assert_eq!(
                unc.to_string(),
                format!("lease refused (exposure uncertain): {raw_label}")
            );
            assert_eq!(unc.status(), UStatusCode::UNKNOWN);
            assert!(!unc.status().is_retryable());
            assert_eq!(unc.status().fault_class(), Some(FaultClass::Integrity));
            assert_eq!(unc.exposure(), CommitExposure::Uncertain);
            assert!(unc.is_uncertain());

            let settled_unc = unc.settled();
            assert_eq!(settled_unc.status(), UStatusCode::UNKNOWN);
            assert!(!settled_unc.status().is_retryable());
            assert_eq!(settled_unc.nonzero_status(), NonZeroStatusCode::UNKNOWN);
            assert!(!settled_unc.nonzero_status().is_retryable());
            assert_eq!(settled_unc.raw_status_for_diagnostics(), raw_nz);
            assert_eq!(settled_unc.exposure(), CommitExposure::Uncertain);
            assert!(settled_unc.is_uncertain());
            assert!(!settled_unc.is_safe_to_retry());
            assert_eq!(settled_unc.fault_class(), FaultClass::Integrity);
            assert_eq!(
                settled_unc.to_string(),
                format!("commit refused with {raw_label}: a receiver may have seen the frame")
            );

            // Converting Uncertain to a bare UStatusCode MUST fail closed to non-retryable UNKNOWN.
            let bare_from_lease = UStatusCode::from(unc);
            assert_eq!(bare_from_lease, UStatusCode::UNKNOWN);
            assert!(!bare_from_lease.is_retryable());
            assert_eq!(bare_from_lease.fault_class(), Some(FaultClass::Integrity));
            let bare_from_settled = UStatusCode::from(settled_unc);
            assert_eq!(bare_from_settled, UStatusCode::UNKNOWN);
            assert!(!bare_from_settled.is_retryable());

            // Pre-exposure retryable control remains retryable and preserves the status verbatim.
            let pre_lease: LeaseError<TxReservation> = LeaseError::consumed(raw_code);
            assert_eq!(pre_lease.status(), raw_code);
            assert!(pre_lease.status().is_retryable());
            let pre = SettledCommitError::not_exposed(raw_code);
            assert_eq!(pre.status(), raw_code);
            assert_eq!(pre.nonzero_status(), raw_nz);
            assert_eq!(pre.raw_status_for_diagnostics(), raw_nz);
            assert!(pre.status().is_retryable());
            assert!(pre.nonzero_status().is_retryable());
            assert!(pre.is_safe_to_retry());
            assert_eq!(pre.fault_class(), pre_class);
            assert_eq!(UStatusCode::from(pre), raw_code);
        }

        assert_eq!(
            SettledCommitError::new(UStatusCode::OK, CommitExposure::NotExposed),
            None
        );

        let unc_ok: LeaseError<TxReservation> = LeaseError::uncertain(UStatusCode::OK);
        assert_eq!(unc_ok.status(), UStatusCode::UNKNOWN);
        assert!(!unc_ok.status().is_retryable());
        assert_eq!(
            unc_ok.to_string(),
            "lease refused (exposure uncertain): INTERNAL"
        );
        assert_eq!(unc_ok.exposure(), CommitExposure::Uncertain);
        let settled_from_ok: SettledCommitError = unc_ok.into();
        assert_eq!(settled_from_ok.status(), UStatusCode::UNKNOWN);
        assert_eq!(settled_from_ok.nonzero_status(), NonZeroStatusCode::UNKNOWN);
        assert_eq!(
            settled_from_ok.raw_status_for_diagnostics(),
            NonZeroStatusCode::INTERNAL
        );
        assert_eq!(
            settled_from_ok.to_string(),
            "commit refused with INTERNAL: a receiver may have seen the frame"
        );
        assert_eq!(settled_from_ok.exposure(), CommitExposure::Uncertain);
        assert!(!settled_from_ok.is_safe_to_retry());

        // Unknown signed diagnostic under Uncertain still masks status() to UNKNOWN while
        // preserving the raw signed value for diagnostics, Display, and equality.
        let raw_neg = UStatusCode::from_raw(-42);
        let raw_pos = UStatusCode::from_raw(99);
        let unc_neg: LeaseError<TxReservation> = LeaseError::uncertain(raw_neg);
        assert_eq!(unc_neg.status(), UStatusCode::UNKNOWN);
        assert_eq!(
            unc_neg.to_string(),
            "lease refused (exposure uncertain): status -42"
        );
        let settled_neg = unc_neg.settled();
        let settled_pos = SettledCommitError::uncertain(raw_pos);
        assert_eq!(settled_neg.status(), UStatusCode::UNKNOWN);
        assert_eq!(settled_neg.nonzero_status(), NonZeroStatusCode::UNKNOWN);
        assert_eq!(settled_neg.raw_status_for_diagnostics().raw_code(), -42);
        assert_eq!(settled_pos.raw_status_for_diagnostics().raw_code(), 99);
        assert_ne!(settled_neg, settled_pos);
        assert_eq!(
            settled_neg.to_string(),
            "commit refused with status -42: a receiver may have seen the frame"
        );
    }

    #[test]
    fn equality_and_hash_agree() {
        let handle = |o, i, g| RouteHandle::new(TransportOrigin(o), i, g);
        let handles = [
            handle(1, 2, 3),
            handle(1, 2, 4),
            handle(1, 3, 3),
            handle(2, 2, 3),
        ];
        for (i, a) in handles.iter().enumerate() {
            for (j, b) in handles.iter().enumerate() {
                assert_eq!((a == b, a.cmp(b)), (i == j, i.cmp(&j)));
                if a == b {
                    assert_eq!(hash_of(a), hash_of(b));
                }
            }
        }
        assert_eq!(hash_of(&LeaseState::Free), hash_of(&LeaseState::Free));
        assert_eq!(hash_of(&WireFormatId(7)), hash_of(&WireFormatId(7)));
        assert_eq!(hash_of(&NoEnvelope), hash_of(&NoEnvelope));
        assert!(size_of::<EcuFrame>() >= 512);
        assert!(size_of::<StandardFrame>() > 2048);
        assert!(size_of::<UAttributes<2048, 128>>() > 2048);
    }
}
