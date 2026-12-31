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
use up_core::diag::{
    CompactFaultEntry, CompactFaultRing, CompactFaultTelemetry, FaultCode, FaultCounters,
    FaultEntry, FaultRing, FaultTelemetry, NoopObserver,
};
use up_core::loopback::LoopbackSnapshot;
use up_core::status::{FaultClass, NonZeroStatusCode};
use up_core::{
    hex, AuthorityName, BootDeadline, BootMs, DurationMs, EntityId, Entropy62, EpochDeadline,
    EpochMs, ExpiryStatus, HexError, MonoDeadline, MonoMs, RefusalCode, SafetyIdIssuer,
    SafetyIdRefusal, SafetySeed74, TtlMs, UCode, UStatus, UStatusCode, UUri, UUriError, UUriRef,
    UriTextBuf, UuidError, UuidIssuer, UuidV7State, UUID,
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
    HexError, FaultClass, FaultCode, FaultCounters, FaultEntry, CompactFaultEntry,
    FaultRing<FaultEntry, 8>, CompactFaultRing<16>, FaultTelemetry<FaultEntry, 8>,
    CompactFaultTelemetry<16>, NoopObserver, LoopbackSnapshot, NonZeroStatusCode,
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
    FaultClass, FaultCode, FaultCounters, FaultEntry, CompactFaultEntry, NoopObserver,
    LoopbackSnapshot,
    EpochMs, MonoMs, BootMs, DurationMs, TtlMs, MonoDeadline, EpochDeadline, BootDeadline,
    Entropy62, ExpiryStatus, SafetyIdRefusal
    => Hash
);
assert_impl!(UCode, FaultClass, FaultCode => Display);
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
assert_small_copy!(EntityId, 64);
assert_small_copy!(UUriError, 64);
assert_small_copy!(UUriRef<'static>, 64);
assert_small_copy!(HexError, 64);
assert_small_copy!(FaultClass, 1);
assert_small_copy!(FaultCode, 4);
assert_small_copy!(FaultCounters, 48);
assert_small_copy!(FaultEntry, 16);
assert_small_copy!(CompactFaultEntry, 8);
assert_small_copy!(NoopObserver, 0);
assert_small_copy!(LoopbackSnapshot, 24);
assert_small_copy!(NonZeroStatusCode, 4);
assert_small_copy!(RefusalCode, 64);
assert_small_copy!(UCode, 64);
assert_small_copy!(UStatus<'static>, 64);
assert_small_copy!(UStatusCode, 64);
assert_small_copy!(UUID, 64);
assert_small_copy!(UuidError, 64);
assert_small_copy!(EpochMs, 8);
assert_small_copy!(MonoMs, 8);
assert_small_copy!(BootMs, 8);
assert_small_copy!(DurationMs, 8);
assert_small_copy!(TtlMs, 4);
assert_small_copy!(MonoDeadline, 8);
assert_small_copy!(EpochDeadline, 8);
assert_small_copy!(BootDeadline, 8);
assert_small_copy!(Entropy62, 8);
assert_small_copy!(ExpiryStatus, 24);
assert_small_copy!(SafetyIdRefusal, 1);
assert_not_impl!(AuthorityName: Copy);
assert_not_impl!(UUri: Copy);
assert_not_impl!(UriTextBuf: Copy);
assert_not_impl!(UuidV7State: Copy);
assert_not_impl!(UuidV7State: Clone);
assert_not_impl!(UuidIssuer: Copy);
assert_not_impl!(UuidIssuer: Clone);
assert_not_impl!(SafetySeed74: Copy);
assert_not_impl!(SafetySeed74: Clone);
assert_not_impl!(SafetyIdIssuer: Copy);
assert_not_impl!(SafetyIdIssuer: Clone);

macro_rules! assert_move_only_diagnostics {
    ($($n:literal),+) => {$(
        assert_not_impl!(FaultRing<FaultEntry, $n>: Copy);
        assert_not_impl!(FaultRing<FaultEntry, $n>: Clone);
        assert_not_impl!(CompactFaultRing<$n>: Copy);
        assert_not_impl!(CompactFaultRing<$n>: Clone);
        assert_not_impl!(FaultTelemetry<FaultEntry, $n>: Copy);
        assert_not_impl!(FaultTelemetry<FaultEntry, $n>: Clone);
        assert_not_impl!(CompactFaultTelemetry<$n>: Copy);
        assert_not_impl!(CompactFaultTelemetry<$n>: Clone);
    )+};
}
assert_move_only_diagnostics!(1, 8, 16, 32, 256);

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

fn check_hash_laws<T: Eq + Hash + Debug>(values: &[T], distinct: usize) {
    use std::collections::HashSet;

    for a in values {
        for b in values {
            if a == b {
                assert_eq!(hash_of(a), hash_of(b), "{a:?} and {b:?}");
            }
        }
    }
    assert_eq!(values.iter().collect::<HashSet<_>>().len(), distinct);
}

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
    assert!(hex::encode_lower_into(&[1, 2], &mut out).is_err());
    assert!(hex::decode_into(b"01020304", &mut out).is_err());
    assert!(hex::decode_into(b"01zz", &mut out).is_err());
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
    use super::{hash_of, size_of, Debug, Display, Error, Hash};
    use up_core::{
        BudgetExceeded, CompactAttributes, EcuAttributes, EcuToken, EcuTraceParent, EncodingClass,
        EncodingId, EndpointError, HeaderTextField, LargeToken, LargeTokenAttributes,
        LargeTokenTraceParent, MethodAddress, NarrowToken, NarrowTraceParent, RefusalCode,
        ReplyAddress, SendDecision, SendOutcomes, SendRefusal, StandardAttributes, StandardToken,
        StandardTraceParent, TokenBuf, TopicAddress, TraceParent, TraceParentError, TraceRules,
        TracedAttributes, TracedTraceParent, UAttributes, UAttributesError, UAttributesRef,
        UAttributesValidationError, UMessage, UMessageType, UPriority, UStatusCode, UUri,
        UUriError, UUID,
    };

    assert_impl!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        SendDecision<'static>, SendOutcomes, SendRefusal, TokenBuf<8>, TopicAddress<'static>,
        TraceParent<64>, TraceParentError, TraceRules,
        EcuAttributes, StandardAttributes, UAttributes<8, 300>, UAttributesError,
        UAttributesRef<'static>, UAttributesValidationError, UMessage<'static>, UMessageType,
        UPriority => Send + Sync + Debug + PartialEq + Eq
    );
    assert_impl!(
        EncodingClass, EncodingId, EndpointError, MethodAddress<'static>, ReplyAddress<'static>,
        SendDecision<'static>, SendOutcomes, SendRefusal, TopicAddress<'static>,
        TraceParent<64>, TraceParentError, TraceRules,
        UAttributesError, UAttributesRef<'static>, UAttributesValidationError, UMessage<'static>,
        UMessageType, UPriority => Clone
    );
    assert_impl!(UMessageType, UPriority, EncodingId => Hash + Ord + Display);
    const _: () = assert!(size_of::<TraceParentError>() == 1);
    const _: () = assert!(size_of::<UAttributesValidationError>() == 2);
    assert_not_impl!(EcuAttributes: Hash);
    assert_not_impl!(StandardAttributes: Hash);
    assert_not_impl!(UAttributesRef<'static>: Hash);
    assert_not_impl!(TokenBuf<8>: Hash);
    assert_impl!(EncodingClass, TraceRules => Hash);
    assert_impl!(MethodAddress<'static>, ReplyAddress<'static>, TopicAddress<'static> => Hash);
    assert_impl!(
        EndpointError, SendRefusal, TraceParentError, UAttributesError, UAttributesValidationError => Display + Error + Hash
    );
    assert_impl!(
        UStatusCode => From<EndpointError>
            + From<SendRefusal>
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
    assert_not_impl!(EcuAttributes: Copy);
    assert_not_impl!(StandardAttributes: Copy);
    assert_not_impl!(CompactAttributes: Copy);
    assert_not_impl!(UAttributesRef<'static>: Copy);
    assert_not_impl!(UMessage<'static>: Copy);
    assert_not_impl!(EcuToken: Copy);
    assert_not_impl!(StandardToken: Copy);
    assert_not_impl!(TokenBuf<0>: Copy);
    assert_not_impl!(TokenBuf<8>: Clone);
    assert_not_impl!(StandardToken: Clone);
    assert_not_impl!(EcuAttributes: Clone);
    assert_not_impl!(StandardAttributes: Clone);
    assert_not_impl!(CompactAttributes: Clone);
    assert_not_impl!(UAttributes<8, 300>: Clone);
    assert_not_impl!(EcuTraceParent: Copy);
    // Copying the bytes out must be written as such.
    assert_not_impl!(TokenBuf<8>: Display);
    assert_not_impl!(TokenBuf<8>: AsRef<[u8]>);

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
    assert_small_copy!(HeaderTextField, 1);
    assert_small_copy!(BudgetExceeded, 8);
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

    /// A refusal from the caller's stages keeps its code and cause.
    #[test]
    fn decisions_stay_small() {
        assert!(size_of::<SendDecision<'static>>() <= 24);
        assert!(size_of::<CompactAttributes>() + 512 <= size_of::<EcuAttributes>());
        assert!(size_of::<CompactAttributes>() + 2048 <= size_of::<StandardAttributes>());
        assert_eq!(RefusalCode::from_code(up_core::UCode::Ok), None);
    }
}

/// Frames, tokens, transports and wire traits.
mod transport {
    use super::{hash_of, size_of, Debug, Display, Error, Hash};
    use up_core::{
        deliver_copy, deliver_loan, AcquiredOutcome, AdmissionPath, BidiRoute, CommitRefused,
        CompactBus, CompactFrame, DeliveryError, DrainMark, EcuBus, EcuEthernetBus, EcuFrame,
        EncodingId, Exposure, FrameMeta, FrameMetaRef, HandoffRefused, LargeTokenBus,
        LargeTokenFrame, LeaseState, LeaseTable, Loopback, PayloadSizing, PublishFailure,
        ReceiveFailure, ReceiveFault, ReceiveOutcome, ReturnRefused, RouteDirection, RouteHandle,
        RoutePort, RouteSetup, RxCopy, RxLease, RxPoll, RxRoute, ServiceReport, SettledCommitError,
        SlotCursor, StandardBus, StandardEthernetBus, StandardFrame, TracedBus, TracedFrame,
        TransformFailure, TransportOrigin, TxReservation, TxRoute, UAttributes, UAttributesRef,
        UCode, UOwnedTransportCore, UStatus, UStatusCode, UTransportCore, UZeroCopyRefSubmit,
        UZeroCopyRx, UZeroCopyTransformCore, UZeroCopyTransportCore, UZeroCopyTx, WireFormatId,
        WriteFault,
    };

    assert_impl!(
        AdmissionPath, BidiRoute, CommitRefused, DeliveryError, ReturnRefused, DrainMark, Exposure,
        EcuFrame, StandardFrame, FrameMeta<8, 300>, FrameMetaRef<'static>, HandoffRefused,
        LeaseState, PayloadSizing, PublishFailure, ReceiveFailure, ReceiveFault, ReceiveOutcome,
        AcquiredOutcome, RouteDirection, RouteHandle, RouteSetup, RxCopy, RxLease, RxPoll, RxRoute,
        ServiceReport, SettledCommitError, SlotCursor, TransformFailure, TransportOrigin,
        TxReservation, TxRoute, WireFormatId, WriteFault => Send + Sync + Debug + PartialEq + Eq
    );
    assert_impl!(FrameMetaRef<'static> => Clone);
    assert_not_impl!(FrameMetaRef<'static>: Copy);
    assert_not_impl!(FrameMetaRef<'static>: Hash);
    assert_impl!(RoutePort<'static, CompactBus<2, 8>, 0, 0> => Send + Sync + Debug);
    assert_small_copy!(TxRoute, 12);
    assert_small_copy!(RxRoute, 12);
    assert_small_copy!(BidiRoute, 12);
    assert_impl!(TxRoute, RxRoute, BidiRoute => Hash + Ord);
    assert_impl!(LeaseTable<4>, EcuBus<4, 64> => Send + Sync + Debug);
    assert_impl!(UStatusCode => From<WriteFault> + From<ReceiveFault>);
    assert_not_impl!(EcuFrame: Clone);
    assert_not_impl!(CompactFrame: Clone);
    assert_not_impl!(FrameMeta<8, 300>: Clone);
    assert_not_impl!(FrameMeta<8, 300>: Copy);
    assert_impl!(DrainMark, RouteHandle, TransportOrigin, WireFormatId => Hash + Ord);
    assert_impl!(
        AdmissionPath, Exposure, LeaseState, PayloadSizing, RouteDirection, RouteSetup,
        SettledCommitError, SlotCursor, WriteFault, ReceiveFault, ReceiveOutcome,
        AcquiredOutcome => Hash
    );
    // Tier 2 settled and non-custodial errors implement core::error::Error without lossy UStatus conversions.
    assert_impl!(
        SettledCommitError, UStatusCode, WriteFault, ReceiveFault
            => Send + Sync + Debug + PartialEq + Eq + Hash + Display + Error
    );
    assert_small_copy!(WriteFault, 64);
    assert_small_copy!(ReceiveFault, 64);
    assert_not_impl!(UStatus<'static>: From<SettledCommitError>);
    assert_not_impl!(UStatusCode: From<SettledCommitError>);
    assert_not_impl!(up_core::status::NonZeroStatusCode: From<SettledCommitError>);
    // Tier 1 live custody carriers implement Display, never Error/Copy/Clone.
    assert_impl!(
        DeliveryError, ReturnRefused, CommitRefused, HandoffRefused,
        PublishFailure, ReceiveFailure, TransformFailure => Display
    );
    assert_not_impl!(CommitRefused: Error);
    assert_not_impl!(ReturnRefused: Error);
    assert_not_impl!(HandoffRefused: Error);
    assert_not_impl!(DeliveryError: Error);
    assert_not_impl!(PublishFailure: Error);
    assert_not_impl!(ReceiveFailure: Error);
    assert_not_impl!(TransformFailure: Error);
    assert_impl!(Exposure => Display);
    assert_not_impl!(CommitRefused: Hash);
    assert_not_impl!(ReturnRefused: Hash);
    assert_not_impl!(HandoffRefused: Hash);
    assert_not_impl!(DeliveryError: Hash);
    assert_not_impl!(EcuFrame: Hash);
    assert_not_impl!(TxReservation: Hash);
    assert_not_impl!(RxLease: Hash);

    #[test]
    fn scalar_displays_match_labels() {
        assert_eq!(UCode::Ok.to_string(), "OK");
        assert_eq!(EncodingId(7).to_string(), "7");
        assert_eq!(up_core::UPriority::CS4.to_string(), "CS4");
        assert_eq!(
            up_core::UMessageType::Publish.to_string(),
            up_core::UMessageType::Publish.as_cloud_event_str()
        );
    }

    assert_small_copy!(AdmissionPath, 64);
    assert_small_copy!(SettledCommitError, 64);
    assert_not_impl!(CommitRefused: Copy);
    assert_not_impl!(CommitRefused: Clone);
    assert_not_impl!(ReturnRefused: Copy);
    assert_not_impl!(ReturnRefused: Clone);
    assert_not_impl!(DeliveryError: Copy);
    assert_not_impl!(DeliveryError: Clone);
    assert_not_impl!(PublishFailure: Copy);
    assert_not_impl!(PublishFailure: Clone);
    assert_not_impl!(ReceiveFailure: Copy);
    assert_not_impl!(ReceiveFailure: Clone);
    assert_not_impl!(TransformFailure: Copy);
    assert_not_impl!(TransformFailure: Clone);
    assert_not_impl!(UStatusCode: From<DeliveryError>);
    assert_not_impl!(UStatusCode: From<ReturnRefused>);
    assert_small_copy!(DrainMark, 64);
    assert_small_copy!(Exposure, 64);
    assert_small_copy!(LeaseState, 64);
    assert_small_copy!(PayloadSizing, 64);
    assert_small_copy!(RouteDirection, 64);
    assert_small_copy!(RouteHandle, 64);
    assert_small_copy!(RouteSetup, 64);
    assert_small_copy!(RxCopy, 64);
    assert_small_copy!(ServiceReport, 64);
    assert_small_copy!(TransportOrigin, 64);
    assert_small_copy!(WireFormatId, 64);
    // Large at any capacity, and it may hold a credential.
    assert_not_impl!(EcuFrame: Copy);
    assert_not_impl!(CompactFrame: Copy);
    // Custody: a copy could commit, abort or return a slot twice.
    assert_not_impl!(TxReservation: Copy);
    assert_not_impl!(TxReservation: Clone);
    assert_not_impl!(RxLease: Copy);
    assert_not_impl!(RxLease: Clone);
    assert_not_impl!(RxPoll: Clone);
    assert_not_impl!(HandoffRefused: Clone);
    assert_not_impl!(LeaseTable<4>: Copy);
    assert_not_impl!(LeaseTable<4>: Clone);
    assert_not_impl!(EcuBus<4, 64>: Copy);
    assert_not_impl!(EcuBus<4, 64>: Clone);
    // An error that holds a reservation must not turn into a bare status.
    assert_not_impl!(UStatusCode: From<HandoffRefused>);
    assert_not_impl!(UStatusCode: From<CommitRefused>);

    // Explicit profile aliases satisfy every core transport trait at their matching capacities.
    macro_rules! assert_bus_profile {
        ($frame:ty, $bus:ty, $tok:literal, $tr:literal) => {
            const _: fn($frame) -> FrameMeta<$tok, $tr> = |f| f;
            assert_impl!(
                $bus => UTransportCore<$tok, $tr>
                    + UOwnedTransportCore<$tok, $tr>
                    + UZeroCopyTransportCore<$tok, $tr>
                    + UZeroCopyTransformCore<$tok, $tr>
                    + UZeroCopyRefSubmit
                    + UZeroCopyTx
                    + UZeroCopyRx
            );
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
    fn native_layout_predicate_signature() {
        struct Word;
        impl up_core::UpNativeLayout for Word {
            const LAYOUT_ID: u32 = 4;
            const SIZE: usize = 12;
            const ALIGN: usize = 4;
            const LITTLE_ENDIAN: bool = true;
            const GENERATION: u32 = 1;
            const INITIALIZED: usize = 9;
        }
        let admits: fn(usize, usize) -> bool = up_core::layout_admits::<Word>;
        assert!(admits(12, 4));
        assert!(!admits(11, 4));
        assert!(!admits(12, 2));
    }

    /// Exact signatures. A frame is described and a slot reserved without the
    /// payload, a view keeps absent apart from empty, and a commit says whether
    /// it was exposed.
    #[test]
    fn signatures_are_exact() {
        type Bus = Loopback<2, 8, 0, 128>;
        type Bytes<'a> = Result<Option<&'a [u8]>, UStatusCode>;
        type Meta<'a> = Result<&'a FrameMeta<0, 128>, UStatusCode>;
        type Made = Result<FrameMeta<0, 128>, UStatusCode>;
        use UZeroCopyTransportCore as Core;
        let _: fn(&FrameMeta<0, 128>) -> Result<(), UStatusCode> = FrameMeta::validate_for_send;
        let _: fn(&UAttributes<0, 128>, Option<usize>) -> Result<(), UStatusCode> =
            FrameMeta::check_attributes_len;
        type Submit<T, E> = fn(&mut Bus, T, &FrameMeta<0, 128>, Option<&[u8]>) -> Result<(), E>;
        type Prepare =
            fn(&mut Bus, &FrameMeta<0, 128>, RouteSetup) -> Result<RouteHandle, UStatusCode>;
        type Receive = fn(
            &mut Bus,
            RouteHandle,
            DrainMark,
            &mut FrameMeta<0, 128>,
            &mut [u8],
        ) -> Result<RxCopy, UStatusCode>;
        let _: Prepare = Core::prepare_loan_route;
        let _: Prepare = UOwnedTransportCore::prepare_owned_route;
        let _: Prepare = UTransportCore::prepare_classic_route;
        type Deliver = fn(
            &mut Bus,
            RouteHandle,
            DrainMark,
            &mut FrameMeta<0, 128>,
            &mut [u8],
        ) -> Result<RxCopy, DeliveryError>;
        type Retry = fn(
            &mut Bus,
            RxLease,
            &mut FrameMeta<0, 128>,
            &mut [u8],
        ) -> Result<RxCopy, DeliveryError>;
        let _: Deliver = deliver_copy;
        let _: Retry = deliver_loan;
        let _: fn(&mut Bus, RxLease) -> Result<(), ReturnRefused> = Core::return_loan;
        let _: Receive = UOwnedTransportCore::try_receive_owned;
        let _: Receive = UTransportCore::try_receive_classic;
        let _: fn(&mut Bus, RouteHandle, Option<usize>) -> Result<TxReservation, UStatusCode> =
            UOwnedTransportCore::reserve_owned;
        let _: fn(&mut Bus, TxReservation) -> Result<(), CommitRefused> =
            UOwnedTransportCore::abort_owned;
        let _: fn(&mut Bus, TxReservation) -> Result<(), CommitRefused> = Core::abort_loan;
        let _: fn(&Bus) -> DrainMark = UTransportCore::classic_drain_mark;
        let _: fn(&Bus) -> DrainMark = UOwnedTransportCore::owned_drain_mark;
        let _: fn(&Bus) -> DrainMark = Core::loan_drain_mark;
        let _: Submit<RouteHandle, SettledCommitError> = UTransportCore::send;
        let _: Submit<TxReservation, HandoffRefused> = UOwnedTransportCore::handoff;
        let _: fn(&UAttributesRef<'_>, Option<usize>, WireFormatId) -> Made = FrameMeta::for_len;
        let _: fn(&mut Bus, RouteHandle, &FrameMeta<0, 128>) -> Result<TxReservation, UStatusCode> =
            Core::reserve_loan;
        let _: fn(&mut Bus, TxReservation, Option<u32>) -> Result<(), CommitRefused> =
            Core::commit_loan;
        let _: fn(&mut Bus, RouteHandle, DrainMark) -> Result<RxPoll, UStatusCode> =
            Core::try_receive_loan;
        let _: for<'a> fn(&'a Bus, &RxLease) -> Bytes<'a> = Core::view;
        let _: for<'a> fn(&'a Bus, &RxLease) -> Meta<'a> = Core::lease_meta;
        let _: fn(&mut Bus, u32) -> Result<ServiceReport, UStatusCode> = Core::service;
    }

    // Tokens and pre-exposure refusals can be issued, and tables placed, in constants.
    const ISSUED: TxReservation = TxReservation::issue(TransportOrigin(1), 2, 3, 4);
    const LOANED: RxLease = RxLease::issue(TransportOrigin(1), 2, 3);
    const REFUSED_COMMIT: CommitRefused =
        CommitRefused::not_exposed(UStatusCode::from_code(UCode::Ok));
    const REFUSED_HANDOFF: HandoffRefused = HandoffRefused::not_exposed(
        UStatusCode::from_code(UCode::Unavailable),
        Some(TxReservation::issue(TransportOrigin(1), 2, 3, 4)),
    );
    static TABLE: LeaseTable<2> = LeaseTable::new(TransportOrigin(1));

    #[test]
    fn issued_tokens_carry_every_field() {
        assert_eq!(ISSUED.origin(), LOANED.origin());
        assert_eq!((ISSUED.slot(), LOANED.slot()), (2, 2));
        assert_eq!((ISSUED.generation(), LOANED.generation()), (3, 3));
        assert_eq!(ISSUED.capacity(), 4);
        assert_ne!(ISSUED, TxReservation::issue(TransportOrigin(9), 2, 3, 4));
        assert_ne!(LOANED, RxLease::issue(TransportOrigin(9), 2, 3));
        assert_eq!(REFUSED_COMMIT.status(), UCode::Internal.into());
        assert_eq!(REFUSED_COMMIT.exposure(), Exposure::NotExposed);
        assert_eq!(REFUSED_HANDOFF.status(), UCode::Unavailable.into());
        assert_eq!(REFUSED_HANDOFF.exposure(), Exposure::NotExposed);
        assert_eq!(
            REFUSED_HANDOFF.into_reservation(),
            Some(TxReservation::issue(TransportOrigin(1), 2, 3, 4))
        );
        assert_eq!(TABLE.free_slots(), 2);
        assert!(size_of::<RxPoll>() <= 24 && size_of::<HandoffRefused>() <= 32);
        assert!(size_of::<DeliveryError>() <= 40 && size_of::<CommitRefused>() <= 40);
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
        let (path, both) = (
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
        );
        let setup = RouteSetup::new(path, both, 8, 64)?;
        let route = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &frame, setup)?;
        let mut shown = Vec::new();
        let mut show =
            |value: &dyn Debug| shown.extend([format!("{value:?}"), format!("{value:#?}")]);
        let tx = UZeroCopyTransportCore::reserve_loan(&mut bus, route, &frame)?;
        bus.slot_mut(&tx)?.copy_from_slice(payload);
        show(&bus);
        UZeroCopyTransportCore::commit_loan(&mut bus, tx, Some(u32::try_from(payload.len())?))
            .map_err(|e| e.to_string())?;
        show(&bus);
        let mark = UZeroCopyTransportCore::loan_drain_mark(&bus);
        let RxPoll::Frame(rx) = UZeroCopyTransportCore::try_receive_loan(&mut bus, route, mark)?
        else {
            return Err("no frame".into());
        };
        show(&bus);
        show(&frame);
        show(&bus.lease_meta(&rx)?);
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
    fn refusals_display_distinct_text() -> Result<(), Box<dyn Error>> {
        for status in [
            UStatusCode::from(UCode::FailedPrecondition),
            UStatusCode::from_raw(i32::MIN),
        ] {
            for (error, prefix) in [
                (DeliveryError::Poll(status), "poll failed"),
                (DeliveryError::Retained(status, LOANED), "loan retained"),
                (
                    DeliveryError::Return(ReturnRefused::consumed(status)),
                    "frame copied, return failed",
                ),
            ] {
                assert_eq!(error.to_string(), format!("{prefix}: {status}"));
                match error {
                    DeliveryError::Retained(_, loan) => assert_eq!(loan, LOANED),
                    DeliveryError::Return(failure) => assert_eq!(failure.into_loan(), None),
                    DeliveryError::Poll(code) => assert_eq!(code, status),
                }
            }
        }
        let mut texts = Vec::new();
        for exposure in [Exposure::NotExposed, Exposure::Uncertain] {
            for status in [
                UStatusCode::from(UCode::FailedPrecondition),
                UStatusCode::from_raw(i32::MIN),
            ] {
                let commit = CommitRefused::new(status, exposure).ok_or("commit")?;
                let settled = SettledCommitError::new(status, exposure).ok_or("settled")?;
                let spent = HandoffRefused::new(status, exposure, None).map_err(|_| "spent")?;
                let kept = HandoffRefused::new(status, exposure, Some(ISSUED));
                assert_eq!((&settled as &dyn Error).to_string(), commit.to_string());
                let mut errors = vec![&commit as &dyn Display, &spent];
                match &kept {
                    Ok(error) => errors.push(error),
                    Err(ticket) => {
                        assert_eq!(exposure, Exposure::Uncertain);
                        assert_eq!(*ticket, Some(ISSUED));
                    }
                }
                for error in errors {
                    texts.push(error.to_string());
                }
            }
        }
        assert_eq!(
            texts.first().map(String::as_str),
            Some("commit refused with FAILED_PRECONDITION: no receiver has seen the frame")
        );
        let count = texts.len();
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), count);
        assert_eq!(UStatusCode::from(UCode::Ok).to_string(), "OK");
        assert_eq!(UStatusCode::from_raw(-7).to_string(), "status -7");
        Ok(())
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
        assert!(size_of::<EcuFrame>() >= 512);
        assert!(size_of::<StandardFrame>() > 2048);
        assert!(size_of::<UAttributes<2048, 128>>() > 2048);
    }
}
