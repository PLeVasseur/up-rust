// SPDX-License-Identifier: Apache-2.0
//! The owned status.

use std::convert::Infallible;
use std::fmt;
use std::sync::LazyLock;

use up_core::attributes::{UAttributesError, UAttributesValidationError};
use up_core::hex::HexError;
use up_core::status::{RefusalCode, UCode, UStatusCode};
use up_core::uri::UUriError;
use up_core::uuid::UuidError;

use crate::message::Length;

pub(crate) static INTERNAL_REFUSAL: LazyLock<UStatus> =
    LazyLock::new(|| UStatus::from_code(UCode::Internal));

pub(crate) static UNCERTAIN_REFUSAL: LazyLock<UStatus> =
    LazyLock::new(|| UStatus::from_code(UCode::Unknown));

pub(crate) struct RefusalDisplay<'a>(&'a UStatus);

impl fmt::Display for RefusalDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt_as_refusal(f)
    }
}

/// An owned status: the open signed code, an optional developer message (present-empty is
/// distinct from absent) and opaque detail payloads in application order.
///
/// It is the owned counterpart of the proved borrowed [`up_core::UStatus`]: every field maps
/// one to one, [`UStatus::as_borrowed`] gives the core view, and `From<up_core::UStatus>` takes
/// one back. Equality compares the code, the message and every detail, exactly like the core.
///
/// A status is a success exactly when its code is `0`. [`UStatus::ok()`] is the core
/// [`success()`](up_core::UStatus::success): the core cannot use the name `ok`, which its proof
/// toolchain reserves.
///
/// ```
/// use up_rust::{UCode, UStatus};
///
/// let ok = UStatus::ok();
/// assert!(ok.is_ok());
/// assert_eq!(ok.into_result(), Ok(()));
///
/// let failed = UStatus::fail(UCode::Unavailable, "link down");
/// assert!(!failed.is_ok());
/// assert_eq!(failed.canonical_code(), Some(UCode::Unavailable));
/// assert_eq!(failed.message(), Some("link down"));
/// assert_eq!(failed.to_string(), "UNAVAILABLE: link down");
/// assert_eq!(failed.clone().into_result(), Err(failed));
/// ```
///
/// `Debug` prints the lengths of the details and not their bytes.
#[derive(Clone, PartialEq, Eq)]
#[must_use]
pub struct UStatus {
    code: UStatusCode,
    message: Option<String>,
    details: Vec<Vec<u8>>,
}

impl UStatus {
    pub(crate) fn for_refusal(mut self) -> Self {
        if self.code.is_ok() {
            self.code = UCode::Internal.into();
        }
        self
    }

    /// Formats this status as a refusal, failing closed to `INTERNAL` if raw code is `0`.
    pub(crate) fn fmt_as_refusal(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_ok() {
            match &self.message {
                None => f.write_str(UCode::Internal.as_str()),
                Some(message) => write!(f, "{}: {message}", UCode::Internal.as_str()),
            }
        } else {
            fmt::Display::fmt(self, f)
        }
    }

    pub(crate) fn as_refusal_display(&self) -> RefusalDisplay<'_> {
        RefusalDisplay(self)
    }

    /// Success: code `0`, no message and no details (the core `UStatus::success()`).
    pub fn ok() -> Self {
        UStatus::from_code(UCode::Ok)
    }

    /// A failure with `code` and a developer message. It is never a success.
    ///
    /// The type of `code` admits the success code, because open codes from the wire are allowed. A
    /// failure that claims success is a defect of its caller, so its code becomes
    /// [`UCode::Internal`]. The message is kept. Use [`UStatus::refused`] to rule this out by type, or
    /// [`UStatus::with_details`] for a success with a message.
    ///
    /// ```
    /// use up_rust::{UCode, UStatus, UStatusCode};
    ///
    /// let status = UStatus::fail(UCode::NotFound, "no such entity");
    /// assert_eq!(status.canonical_code(), Some(UCode::NotFound));
    ///
    /// // An open, unrecognised code is kept exactly.
    /// let raw = UStatus::fail(UStatusCode::from_raw(42), "vendor code");
    /// assert_eq!((raw.raw_code(), raw.canonical_code()), (42, None));
    ///
    /// // A failure cannot succeed.
    /// let wrong = UStatus::fail(UCode::Ok, "never mind");
    /// assert_eq!(wrong.canonical_code(), Some(UCode::Internal));
    /// ```
    pub fn fail(code: impl Into<UStatusCode>, message: impl Into<String>) -> Self {
        let code = code.into();
        UStatus {
            code: if code.is_ok() {
                UCode::Internal.into()
            } else {
                code
            },
            message: Some(message.into()),
            details: Vec::new(),
        }
    }

    /// A failure from a [`RefusalCode`], which can never be success.
    ///
    /// ```
    /// use up_rust::{RefusalCode, UCode, UStatus};
    ///
    /// let Some(refusal) = RefusalCode::from_code(UCode::Aborted) else { unreachable!() };
    /// assert!(!UStatus::refused(refusal, "conflict").is_ok());
    /// ```
    pub fn refused(code: RefusalCode, message: impl Into<String>) -> Self {
        UStatus::fail(code.code(), message)
    }

    /// All three components.
    ///
    /// ```
    /// use up_rust::{UStatus, UStatusCode};
    ///
    /// let status = UStatus::with_details(
    ///     UStatusCode::from_raw(99),
    ///     Some("m".to_owned()),
    ///     vec![b"first".to_vec(), b"second".to_vec()],
    /// );
    /// assert_eq!(status.details().len(), 2);
    /// ```
    pub fn with_details(
        code: impl Into<UStatusCode>,
        message: Option<String>,
        details: Vec<Vec<u8>>,
    ) -> Self {
        UStatus {
            code: code.into(),
            message,
            details,
        }
    }

    /// A status with only a code, which decides whether it is a success.
    ///
    /// ```
    /// use up_rust::{UCode, UStatus};
    ///
    /// assert_eq!(UStatus::from_code(UCode::Ok), UStatus::ok());
    /// assert_eq!(UStatus::from_code(UCode::Aborted).message(), None);
    /// ```
    pub fn from_code(code: impl Into<UStatusCode>) -> Self {
        UStatus {
            code: code.into(),
            message: None,
            details: Vec::new(),
        }
    }

    /// True iff the code is the success code `0`.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.code.is_ok()
    }

    /// The open signed code.
    #[must_use = "the status code"]
    pub fn code(&self) -> UStatusCode {
        self.code
    }

    /// The exact signed number.
    #[must_use]
    pub fn raw_code(&self) -> i32 {
        self.code.raw_code()
    }

    /// The canonical code, or `None` for an unrecognised number.
    #[must_use]
    pub fn canonical_code(&self) -> Option<UCode> {
        self.code.canonical_code()
    }

    /// The developer message, if present.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The detail payloads in application order.
    #[must_use]
    pub fn details(&self) -> &[Vec<u8>] {
        &self.details
    }

    /// `Ok(())` for success, otherwise the status itself as the error.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` when the code is not `0`.
    pub fn into_result(self) -> Result<(), UStatus> {
        if self.is_ok() { Ok(()) } else { Err(self) }
    }

    /// The proved borrowed view. The core keeps details as `&[&[u8]]`, so the caller lends the
    /// scratch vector that holds the detail slices. It is cleared first, and it is borrowed only
    /// for the view's lifetime, so one scratch vector serves any number of calls.
    ///
    /// ```
    /// use up_rust::{UCode, UStatus};
    ///
    /// let owned = UStatus::fail(UCode::NotFound, "no such entity");
    /// let other = UStatus::with_details(UCode::Aborted, None, vec![b"why".to_vec()]);
    /// let mut scratch = Vec::new();
    /// let core = owned.as_borrowed(&mut scratch);
    /// assert_eq!(core, up_core::UStatus::with_message(UCode::NotFound, "no such entity"));
    /// assert_eq!(UStatus::from(core), owned);
    /// // The same scratch is reused: it is cleared, so no detail of `other` leaks across.
    /// assert_eq!(other.as_borrowed(&mut scratch).details(), &[&b"why"[..]]);
    /// assert!(owned.as_borrowed(&mut scratch).details().is_empty());
    /// ```
    #[must_use = "the borrowed view"]
    pub fn as_borrowed<'a, 'v>(&'a self, scratch: &'v mut Vec<&'a [u8]>) -> up_core::UStatus<'v>
    where
        'a: 'v,
    {
        scratch.clear();
        scratch.extend(self.details.iter().map(Vec::as_slice));
        up_core::UStatus::with_details(self.code, self.message.as_deref(), scratch.as_slice())
    }
}

impl Default for UStatus {
    fn default() -> Self {
        UStatus::ok()
    }
}

impl From<up_core::UStatus<'_>> for UStatus {
    fn from(core: up_core::UStatus<'_>) -> Self {
        UStatus {
            code: core.code(),
            message: core.message().map(str::to_owned),
            details: core.details().iter().map(|d| d.to_vec()).collect(),
        }
    }
}

impl PartialEq<up_core::UStatus<'_>> for UStatus {
    fn eq(&self, other: &up_core::UStatus<'_>) -> bool {
        self.code == other.code()
            && self.message.as_deref() == other.message()
            && self.details.len() == other.details().len()
            && self
                .details
                .iter()
                .zip(other.details())
                .all(|(mine, theirs)| mine.as_slice() == *theirs)
    }
}

impl From<UCode> for UStatus {
    fn from(code: UCode) -> Self {
        UStatus::from_code(code)
    }
}

impl From<UStatusCode> for UStatus {
    fn from(code: UStatusCode) -> Self {
        UStatus::from_code(code)
    }
}

impl From<RefusalCode> for UStatus {
    fn from(code: RefusalCode) -> Self {
        UStatus::from(code.code())
    }
}

/// A refused UUID operation. Text and layout refusals are `INVALID_ARGUMENT`, a stale revision
/// is the concurrency conflict `ABORTED`, a clock rollback is `FAILED_PRECONDITION`, an exhausted
/// counter is `RESOURCE_EXHAUSTED` and a field out of width is `OUT_OF_RANGE`. The message names
/// the exact refusal.
impl From<UuidError> for UStatus {
    fn from(error: UuidError) -> Self {
        let (code, name) = match error {
            UuidError::InvalidLength => (UCode::InvalidArgument, "uuid: invalid length"),
            UuidError::MisplacedHyphen => (UCode::InvalidArgument, "uuid: misplaced hyphen"),
            UuidError::InvalidDigit => (UCode::InvalidArgument, "uuid: invalid digit"),
            UuidError::WrongVersion => (UCode::InvalidArgument, "uuid: wrong version"),
            UuidError::WrongVariant => (UCode::InvalidArgument, "uuid: wrong variant"),
            UuidError::OutOfRange => (UCode::OutOfRange, "uuid: out of range"),
            UuidError::StaleRevision => (UCode::Aborted, "uuid: stale revision"),
            UuidError::ClockRollback => (UCode::FailedPrecondition, "uuid: clock rollback"),
            UuidError::CounterExhausted => (UCode::ResourceExhausted, "uuid: counter exhausted"),
        };
        UStatus::fail(code, name)
    }
}

/// A refused hexadecimal operation: `INVALID_ARGUMENT` for bad input, `OUT_OF_RANGE` for a
/// short output buffer.
impl From<HexError> for UStatus {
    fn from(error: HexError) -> Self {
        let (code, name) = match error {
            HexError::InvalidDigit => (UCode::InvalidArgument, "hex: invalid digit"),
            HexError::InvalidLength => (UCode::InvalidArgument, "hex: invalid length"),
            HexError::NibbleOutOfRange => (UCode::InvalidArgument, "hex: nibble out of range"),
            HexError::OutputTooSmall => (UCode::OutOfRange, "hex: output too small"),
        };
        UStatus::fail(code, name)
    }
}

/// A header that breaks a rule is an `INVALID_ARGUMENT`.
impl From<UAttributesValidationError> for UStatus {
    fn from(error: UAttributesValidationError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// Text beyond a fixed capacity is `RESOURCE_EXHAUSTED`; every other refusal is `INVALID_ARGUMENT`.
impl From<UAttributesError> for UStatus {
    fn from(error: UAttributesError) -> Self {
        let code = match error {
            UAttributesError::TokenTooLong | UAttributesError::TraceParentTooLong => {
                UCode::ResourceExhausted
            }
            _ => UCode::InvalidArgument,
        };
        UStatus::fail(code, error.to_string())
    }
}

/// A malformed address is an `INVALID_ARGUMENT`.
impl From<UUriError> for UStatus {
    fn from(error: UUriError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// Invalid credential input is a non-retryable `INVALID_ARGUMENT`.
impl From<crate::attributes::TokenInputError> for UStatus {
    fn from(error: crate::attributes::TokenInputError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// A refused borrowed-header import is an `INVALID_ARGUMENT`.
impl From<crate::attributes::UAttributesImportError> for UStatus {
    fn from(error: crate::attributes::UAttributesImportError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// An error that cannot happen, so that infallible steps fit in with `?`.
impl From<Infallible> for UStatus {
    fn from(error: Infallible) -> Self {
        match error {}
    }
}

/// Prints the code, the message and the length of each detail.
impl fmt::Debug for UStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lengths: Vec<Length> = self.details.iter().map(|d| Length(d.len())).collect();
        f.debug_struct("UStatus")
            .field("code", &format_args!("{}", self.code))
            .field("message", &self.message)
            .field("details", &lengths)
            .finish()
    }
}

/// `OK`, `NOT_FOUND`, or `status 42` for an unrecognised code, then `: message` when a message
/// is present. Details are not printed.
impl fmt::Display for UStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.canonical_code(), &self.message) {
            (Some(code), None) => f.write_str(code.as_str()),
            (Some(code), Some(message)) => write!(f, "{}: {message}", code.as_str()),
            (None, None) => write!(f, "status {}", self.raw_code()),
            (None, Some(message)) => write!(f, "status {}: {message}", self.raw_code()),
        }
    }
}

impl std::error::Error for UStatus {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_canonical_code_converts_and_displays() {
        for raw in 0..=16 {
            let status = UStatus::from_code(UStatusCode::from_raw(raw));
            assert_eq!(status.raw_code(), raw);
            assert_eq!(status.is_ok(), raw == 0);
            let name = status.canonical_code().map(UCode::as_str);
            assert_eq!(Some(status.to_string().as_str()), name);
        }
        assert_eq!(
            UStatus::fail(UStatusCode::from_raw(-3), "x").to_string(),
            "status -3: x"
        );
    }

    #[test]
    fn borrowed_round_trip_keeps_details_and_empty_message() {
        let owned = UStatus::with_details(
            UStatusCode::from_raw(99),
            Some(String::new()),
            vec![b"a".to_vec(), Vec::new()],
        );
        let mut scratch = Vec::new();
        let core = owned.as_borrowed(&mut scratch);
        assert_eq!(core.message(), Some(""));
        assert_eq!(core.details(), &[&b"a"[..], &b""[..]]);
        assert_eq!(owned, core);
        assert_eq!(UStatus::from(core), owned);
        assert_ne!(
            owned,
            UStatus::with_details(
                UStatusCode::from_raw(99),
                None,
                vec![b"a".to_vec(), Vec::new()]
            )
        );
        // Reuse the same scratch vector across distinct statuses without leaking details.
        let plain = UStatus::fail(UCode::NotFound, "missing");
        assert!(plain.as_borrowed(&mut scratch).details().is_empty());
        assert_eq!(owned.as_borrowed(&mut scratch).details().len(), 2);

        // Refusal constructors never produce a success status.
        let ok_fail = UStatus::fail(UCode::Ok, "never mind");
        assert!(!ok_fail.is_ok());
        assert_eq!(ok_fail.canonical_code(), Some(UCode::Internal));
        assert_eq!(ok_fail.message(), Some("never mind"));
        let refusal = RefusalCode::from_code(UCode::Aborted).expect("Aborted is a refusal");
        let refused = UStatus::refused(refusal, "conflict");
        assert!(!refused.is_ok());
        assert_eq!(refused.canonical_code(), Some(UCode::Aborted));
        assert_eq!(refused.message(), Some("conflict"));
    }

    #[test]
    fn uuid_and_hex_errors_map_to_canonical_codes() {
        for (error, expected) in [
            (UuidError::InvalidLength, UCode::InvalidArgument),
            (UuidError::MisplacedHyphen, UCode::InvalidArgument),
            (UuidError::InvalidDigit, UCode::InvalidArgument),
            (UuidError::WrongVersion, UCode::InvalidArgument),
            (UuidError::WrongVariant, UCode::InvalidArgument),
            (UuidError::OutOfRange, UCode::OutOfRange),
            (UuidError::StaleRevision, UCode::Aborted),
            (UuidError::ClockRollback, UCode::FailedPrecondition),
            (UuidError::CounterExhausted, UCode::ResourceExhausted),
        ] {
            let status = UStatus::from(error);
            assert!(!status.is_ok());
            assert_eq!(status.canonical_code(), Some(expected));
        }
        assert_eq!(
            UStatus::from(HexError::OutputTooSmall).canonical_code(),
            Some(UCode::OutOfRange)
        );
    }
}
