// SPDX-License-Identifier: Apache-2.0
//! What callers may rely on: traits, sizes, custody, views and refusals.
//!
//! Most checks here are compile errors, so `cargo test --no-run` finds them.
//! `up-core` stores no credential, and its only caller-supplied destinations are
//! in `hex`, so the redaction and untouched-buffer checks cover those.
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
