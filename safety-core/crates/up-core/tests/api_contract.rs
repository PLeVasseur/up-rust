// SPDX-License-Identifier: Apache-2.0
//! What callers may rely on: traits, sizes, custody, views and refusals.
//!
//! Most checks here are compile errors, so `cargo test --no-run` finds them.
//! The only credential `up-core` stores is a message token, and its only
//! caller-supplied destinations are in `hex`, so the redaction and
//! untouched-buffer checks cover those.
use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::{Hash, Hasher};
use core::mem::size_of;
use core::str::FromStr;
use std::collections::hash_map::DefaultHasher;
use up_core::{
    hex, AuthorityName, EntityId, HexError, RefusalCode, UCode, UStatus, UStatusCode, UUri,
    UUriError, UUriRef, UriTextBuf, UuidError, UuidIssuer, UuidV7State, UUID,
};

/// Fails to compile unless each type meets every listed bound.
macro_rules! assert_impl {
    ($($ty:ty),+ $(,)? => $($bound:tt)+) => {
        const _: () = {
            const fn check<T: $($bound)+>() {}
            $(check::<$ty>();)+
        };
    };
}

/// Fails to compile (E0283 or E0790) if the type implements the trait: two
/// blanket impls then apply and `_` is ambiguous.
macro_rules! assert_not_impl {
    ($ty:ty: $bound:path) => {
        const _: () = {
            trait Ambiguous<Tag> {
                fn check() {}
            }
            struct Implemented;
            impl<T: ?Sized> Ambiguous<()> for T {}
            impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
            let _ = <$ty as Ambiguous<_>>::check;
        };
    };
}

/// Fails to compile unless the type is `Copy` and no larger than the budget.
macro_rules! assert_small_copy {
    ($ty:ty, $max_bytes:expr) => {
        const _: () = {
            const fn check<T: Copy>() {
                assert!(size_of::<T>() <= $max_bytes);
            }
            check::<$ty>();
        };
    };
}

// List every public type here. Rust cannot enumerate them for you.
assert_impl!(
    AuthorityName, EntityId, UUri, UUriError, UUriRef<'static>, UriTextBuf,
    HexError, RefusalCode, UCode, UStatus<'static>, UStatusCode,
    UUID, UuidError, UuidV7State
    => Send + Sync + Debug + PartialEq + Eq
);
assert_impl!(UuidIssuer => Send + Sync + Debug);
assert_impl!(AuthorityName, EntityId, UUri, UUriRef<'static> => Hash + Ord);
assert_impl!(UUriError, UriTextBuf => Hash);
assert_impl!(UUID => Ord + Display + FromStr);
assert_impl!(AuthorityName, UUri => Display + FromStr<Err = UUriError>);
assert_impl!(UUriRef<'static>, UriTextBuf => Display);
assert_impl!(HexError, UuidError, UStatus<'static>, UStatusCode => Display + Error);
assert_impl!(UUriError => Display + Error);

// `Copy` is a decision with a size budget. Larger values and mutable state
// must not be `Copy`, nor may the types that contain them.
assert_small_copy!(EntityId, 64);
assert_small_copy!(UUriError, 64);
assert_small_copy!(UUriRef<'static>, 64);
assert_small_copy!(HexError, 64);
assert_small_copy!(RefusalCode, 64);
assert_small_copy!(UCode, 64);
assert_small_copy!(UStatus<'static>, 64);
assert_small_copy!(UStatusCode, 64);
assert_small_copy!(UUID, 64);
assert_small_copy!(UuidError, 64);
assert_not_impl!(AuthorityName: Copy);
assert_not_impl!(UUri: Copy);
assert_not_impl!(UriTextBuf: Copy);
assert_not_impl!(UuidV7State: Copy);
assert_not_impl!(UuidV7State: Clone);
assert_not_impl!(UuidIssuer: Copy);
assert_not_impl!(UuidIssuer: Clone);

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

fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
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
            assert_eq!(a == b, hash_of(&a) == hash_of(&b));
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
fn display_honours_padding_and_round_trips() -> Result<(), UUriError> {
    let address: UUri = "//[2001:db8::7]/A/2/1/8001".parse()?;
    let text = "up://[2001:db8::7]/A/2/1/8001";
    let host = "[2001:db8::7]";
    let padded = format!("{text:*^40}");
    assert_eq!(format!("{address:*^40}"), padded);
    assert_eq!(format!("{:*^40}", address.to_uri_ref()), padded);
    assert_eq!(format!("{:*^40}", address.to_uri_text()?), padded);
    assert_eq!(
        format!("{:>20}", address.authority()),
        format!("{host:>20}")
    );
    assert_eq!(address.to_string().parse(), Ok(address.clone()));
    assert_eq!(
        address.authority().to_string().parse(),
        Ok(address.authority().clone())
    );

    // Inherited from the parent.
    let id = UUID::from_words(0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
    assert_eq!(
        format!("[{id:>38}]"),
        "[  01234567-89ab-cdef-fedc-ba9876543210]"
    );
    Ok(())
}

#[test]
fn errors_display_text_and_honour_padding() {
    for (index, error) in ERRORS.iter().enumerate() {
        let text = error.to_string();
        assert!(!text.is_empty());
        assert_eq!(format!("{error:>70}"), format!("{text:>70}"));
        assert_eq!(usize::from(error.code()), index + 1);
        for other in ERRORS.iter().skip(index + 1) {
            assert!(error != other && other.to_string() != text);
        }
    }
}

#[test]
fn refused_hex_leaves_the_destination_untouched() {
    let mut out = [0xA5; 3];
    assert!(hex::encode_lower_into(&[1, 2], &mut out).is_err());
    assert!(hex::decode_into(b"01020304", &mut out).is_err());
    assert!(hex::decode_into(b"01zz", &mut out).is_err());
    assert_eq!(out, [0xA5; 3]);
}

#[test]
fn shared_errors_pad_truncate_and_terminate() {
    fn check(error: &dyn Error, expected: &str) {
        assert_eq!(error.to_string(), expected);
        assert_eq!(format!("{error:<34}"), format!("{expected:<34}"));
        assert_eq!(format!("{error:>34}"), format!("{expected:>34}"));
        assert_eq!(format!("{error:*^35}"), format!("{expected:*^35}"));
        assert_eq!(format!("{error:.5}"), format!("{expected:.5}"));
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
    use super::{hash_of, size_of, Debug, Display, Error, Hash};
    use up_core::attributes::{DEFAULT_TOKEN_CAPACITY, DEFAULT_TRACEPARENT_CAPACITY};
    use up_core::{
        EncodingClass, EncodingId, EndpointError, MethodAddress, RefusalCode, ReplyAddress,
        SendDecision, SendOutcomes, SendRefusal, TokenBuf, TopicAddress, TraceParent,
        TraceParentError, TraceRules, UAttributes, UAttributesError, UAttributesRef,
        UAttributesValidationError, UMessage, UMessageType, UPriority, UStatusCode, UUri,
        UUriError, UUID,
    };

    assert_impl!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        SendDecision<'static>, SendOutcomes, SendRefusal, TokenBuf<8>, TopicAddress<'static>,
        TraceParent<64>, TraceParentError, TraceRules,
        UAttributes, UAttributes<8, 300>, UAttributesError, UAttributesRef<'static>,
        UAttributesValidationError, UMessage<'static>, UMessageType, UPriority
        => Send + Sync + Debug + PartialEq + Eq
    );
    assert_impl!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        SendDecision<'static>, SendOutcomes, SendRefusal, TopicAddress<'static>,
        TraceParent<64>, TraceParentError, TraceRules,
        UAttributesError, UAttributesRef<'static>, UAttributesValidationError, UMessage<'static>,
        UMessageType, UPriority => Clone
    );
    assert_impl!(UMessageType, UPriority, EncodingId => Hash + Ord);
    assert_impl!(EncodingClass, TraceRules => Hash);
    assert_impl!(MethodAddress<'static>, ReplyAddress<'static>, TopicAddress<'static> => Hash);
    assert_impl!(
        EndpointError, TraceParentError, UAttributesError, UAttributesValidationError => Display + Error + Hash
    );
    assert_impl!(EncodingId => From<u16>);
    assert_impl!(UAttributesRef<'static>, TraceRules => Default);

    assert_small_copy!(EncodingClass, 64);
    assert_small_copy!(EncodingId, 64);
    assert_small_copy!(EndpointError, 64);
    assert_small_copy!(MethodAddress<'static>, 64);
    assert_small_copy!(ReplyAddress<'static>, 64);
    assert_small_copy!(SendDecision<'static>, 64);
    assert_small_copy!(SendOutcomes, 64);
    assert_small_copy!(SendRefusal, 64);
    assert_small_copy!(TopicAddress<'static>, 64);
    assert_small_copy!(TraceParentError, 64);
    assert_small_copy!(TraceRules, 64);
    assert_small_copy!(UAttributesError, 64);
    assert_small_copy!(UAttributesValidationError, 64);
    assert_small_copy!(UMessageType, 64);
    assert_small_copy!(UPriority, 64);
    // Large values, and credential storage of any size.
    assert_not_impl!(UAttributes: Copy);
    assert_not_impl!(UAttributes<0, 0>: Copy);
    assert_not_impl!(UAttributesRef<'static>: Copy);
    assert_not_impl!(UMessage<'static>: Copy);
    assert_not_impl!(TokenBuf<DEFAULT_TOKEN_CAPACITY>: Copy);
    assert_not_impl!(TokenBuf<0>: Copy);
    assert_not_impl!(TokenBuf<8>: Clone);
    assert_not_impl!(TokenBuf<DEFAULT_TOKEN_CAPACITY>: Clone);
    assert_not_impl!(UAttributes: Clone);
    assert_not_impl!(UAttributes<0, 0>: Clone);
    assert_not_impl!(UAttributes<8, 300>: Clone);
    assert_not_impl!(TraceParent: Copy);
    // Copying the bytes out must be written as such.
    assert_not_impl!(TokenBuf<8>: Display);
    assert_not_impl!(TokenBuf<8>: AsRef<[u8]>);

    // The default capacities are part of the API.
    const _: fn(UAttributes) -> UAttributes<2048, 128> = |header| header;
    const _: fn(TraceParent) -> TraceParent<128> = |text| text;
    const _: () = assert!(DEFAULT_TOKEN_CAPACITY == 2048 && DEFAULT_TRACEPARENT_CAPACITY == 128);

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
    const _: fn(&UAttributes) -> UAttributesRef<'_> = UAttributes::as_attributes_ref;
    const _: fn(&UAttributes) -> Option<&[u8]> = UAttributes::token;
    const _: fn(&UAttributes) -> Option<&[u8]> = UAttributes::traceparent;
    const _: fn(&UAttributes) -> Option<&UUri> = UAttributes::source;
    const _: fn(&UAttributes) -> Option<UStatusCode> = UAttributes::commstatus;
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
        let owned: UAttributes = UAttributes::from_ref(&view)?;
        let small = UAttributes::<64, 0>::from_ref(&view)?;
        let message = UMessage {
            attributes: Some(view.clone()),
            payload: None,
        };
        let decision = SendDecision::decide(&message, SendOutcomes::accepted());
        assert!(matches!(decision, SendDecision::Handed(_)));
        let mut out = Vec::new();
        for value in [
            &TokenBuf::<64>::from_bytes(token)? as &dyn Debug,
            &view,
            &owned.as_attributes_ref(),
            &owned,
            &small,
            &message,
            &decision,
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
    fn errors_display_text_and_honour_padding() {
        use UAttributesValidationError as E;
        fn check<T: Error + PartialEq>(errors: &[T]) {
            let texts: Vec<String> = errors.iter().map(ToString::to_string).collect();
            for (index, (error, text)) in errors.iter().zip(&texts).enumerate() {
                assert!(!text.is_empty());
                assert_eq!(format!("{error:>70}"), format!("{text:>70}"));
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
            E::InvalidTraceparent,
            E::MissingEncoding,
            E::UnexpectedEncoding,
        ]);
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
                assert_eq!(a == b, hash_of(a) == hash_of(b));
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
            assert_eq!(a == b, hash_of(a) == hash_of(b));
        }
        assert_eq!(hash_of(&EncodingId(7)), hash_of(&EncodingId::from(7)));
        assert!(EncodingId(7) < EncodingId(8) && CLASS == EncodingClass::Contract);
    }

    /// A refusal from the caller's stages keeps its code and cause.
    #[test]
    fn decisions_stay_small() {
        assert!(size_of::<SendDecision<'static>>() <= 24);
        assert!(size_of::<UAttributes<0, 0>>() < size_of::<UAttributes>() - 2048);
        assert_eq!(RefusalCode::from_code(up_core::UCode::Ok), None);
    }
}
