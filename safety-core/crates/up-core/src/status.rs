// SPDX-License-Identifier: Apache-2.0
//! Wire-format-agnostic status codes and the borrowed status carrier
//! (`Spec/Prelude.lean` `UCode`, and `Spec/Basics/Status.lean` `RefusalCode`
//! and domain `UStatus`).
//!
//! No wire encoding is defined here. Codecs live in the wire crates.
//!
//! ```
//! use up_core::{RefusalCode, UCode, UStatus, UStatusCode};
//!
//! // An unrecognised number is kept exactly and has no canonical code.
//! let code = UStatusCode::from_raw(42);
//! assert_eq!(code.raw_code(), 42);
//! assert_eq!(code.canonical_code(), None);
//!
//! // A refusal can never be success.
//! assert_eq!(RefusalCode::from_code(UCode::Ok), None);
//! let refusal = RefusalCode::from_code(UCode::Aborted);
//! assert_eq!(refusal.map(RefusalCode::code), Some(UCode::Aborted));
//!
//! assert!(UStatus::success().into_result().is_ok());
//! ```

/// Canonical uProtocol status codes (`ucode.proto`, numbers `0..=16`).
///
/// ```
/// use up_core::UCode;
///
/// assert_eq!(UCode::from_i32(5), Some(UCode::NotFound));
/// assert_eq!(UCode::NotFound.to_i32(), 5);
/// assert_eq!(UCode::NotFound.as_str(), "NOT_FOUND");
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub enum UCode {
    /// Success (`0`).
    Ok,
    /// Caller cancelled the operation (`1`).
    Cancelled,
    /// Unknown error (`2`).
    Unknown,
    /// Invalid argument supplied by caller (`3`).
    InvalidArgument,
    /// Deadline expired before operation completed (`4`).
    DeadlineExceeded,
    /// Requested entity was not found (`5`).
    NotFound,
    /// Entity already exists (`6`).
    AlreadyExists,
    /// Caller lacks permission for the operation (`7`).
    PermissionDenied,
    /// Resource or quota exhausted (`8`).
    ResourceExhausted,
    /// System is not in a state required for execution (`9`).
    FailedPrecondition,
    /// Operation aborted due to a concurrency conflict (`10`).
    Aborted,
    /// Operation attempted past the valid range (`11`).
    OutOfRange,
    /// Operation is not implemented or supported (`12`).
    Unimplemented,
    /// Internal error (`13`).
    Internal,
    /// Service or transport currently unavailable (`14`).
    Unavailable,
    /// Unrecoverable data loss or corruption (`15`).
    DataLoss,
    /// Request lacks valid authentication credentials (`16`).
    Unauthenticated,
}

impl UCode {
    /// The canonical signed number of this code (`UCode.toNat`).
    ///
    /// ```
    /// assert_eq!(up_core::UCode::Unauthenticated.to_i32(), 16);
    /// ```
    #[must_use]
    pub const fn to_i32(self) -> i32 {
        match self {
            UCode::Ok => 0,
            UCode::Cancelled => 1,
            UCode::Unknown => 2,
            UCode::InvalidArgument => 3,
            UCode::DeadlineExceeded => 4,
            UCode::NotFound => 5,
            UCode::AlreadyExists => 6,
            UCode::PermissionDenied => 7,
            UCode::ResourceExhausted => 8,
            UCode::FailedPrecondition => 9,
            UCode::Aborted => 10,
            UCode::OutOfRange => 11,
            UCode::Unimplemented => 12,
            UCode::Internal => 13,
            UCode::Unavailable => 14,
            UCode::DataLoss => 15,
            UCode::Unauthenticated => 16,
        }
    }

    /// The canonical code of a signed number (`UCode.ofNat?`). Negative and
    /// unrecognized numbers have no canonical code.
    ///
    /// ```
    /// use up_core::UCode;
    ///
    /// assert_eq!(UCode::from_i32(0), Some(UCode::Ok));
    /// assert_eq!(UCode::from_i32(16), Some(UCode::Unauthenticated));
    /// assert_eq!(UCode::from_i32(17), None);
    /// assert_eq!(UCode::from_i32(-1), None);
    /// ```
    #[must_use]
    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(UCode::Ok),
            1 => Some(UCode::Cancelled),
            2 => Some(UCode::Unknown),
            3 => Some(UCode::InvalidArgument),
            4 => Some(UCode::DeadlineExceeded),
            5 => Some(UCode::NotFound),
            6 => Some(UCode::AlreadyExists),
            7 => Some(UCode::PermissionDenied),
            8 => Some(UCode::ResourceExhausted),
            9 => Some(UCode::FailedPrecondition),
            10 => Some(UCode::Aborted),
            11 => Some(UCode::OutOfRange),
            12 => Some(UCode::Unimplemented),
            13 => Some(UCode::Internal),
            14 => Some(UCode::Unavailable),
            15 => Some(UCode::DataLoss),
            16 => Some(UCode::Unauthenticated),
            _ => None,
        }
    }

    /// True iff this is the success code.
    ///
    /// ```
    /// use up_core::UCode;
    ///
    /// assert!(UCode::Ok.is_ok());
    /// assert!(!UCode::Cancelled.is_ok());
    /// ```
    #[must_use]
    pub const fn is_ok(self) -> bool {
        matches!(self, UCode::Ok)
    }

    /// The `ucode.proto` enumerator name without its prefix, such as `"OK"`.
    ///
    /// ```
    /// use up_core::UCode;
    ///
    /// assert_eq!(UCode::Ok.as_str(), "OK");
    /// assert_eq!(UCode::DeadlineExceeded.as_str(), "DEADLINE_EXCEEDED");
    /// ```
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            UCode::Ok => "OK",
            UCode::Cancelled => "CANCELLED",
            UCode::Unknown => "UNKNOWN",
            UCode::InvalidArgument => "INVALID_ARGUMENT",
            UCode::DeadlineExceeded => "DEADLINE_EXCEEDED",
            UCode::NotFound => "NOT_FOUND",
            UCode::AlreadyExists => "ALREADY_EXISTS",
            UCode::PermissionDenied => "PERMISSION_DENIED",
            UCode::ResourceExhausted => "RESOURCE_EXHAUSTED",
            UCode::FailedPrecondition => "FAILED_PRECONDITION",
            UCode::Aborted => "ABORTED",
            UCode::OutOfRange => "OUT_OF_RANGE",
            UCode::Unimplemented => "UNIMPLEMENTED",
            UCode::Internal => "INTERNAL",
            UCode::Unavailable => "UNAVAILABLE",
            UCode::DataLoss => "DATA_LOSS",
            UCode::Unauthenticated => "UNAUTHENTICATED",
        }
    }
}

impl PartialEq for UCode {
    fn eq(&self, other: &Self) -> bool {
        self.to_i32() == other.to_i32()
    }
}

impl Eq for UCode {}

/// The open signed status number. Negative and unrecognized numbers keep
/// their exact value and are never folded into a canonical code.
///
/// ```
/// use up_core::{UCode, UStatusCode};
///
/// let known: UStatusCode = UCode::DataLoss.into();
/// assert_eq!(known, UStatusCode::from_raw(15));
/// assert_eq!(known.canonical_code(), Some(UCode::DataLoss));
///
/// let negative = UStatusCode::from_raw(-15);
/// assert_ne!(negative, known);
/// assert_eq!(negative.canonical_code(), None);
/// assert!(!negative.is_ok());
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub struct UStatusCode {
    raw: i32,
}

impl UStatusCode {
    /// Keep any signed number exactly.
    #[must_use = "the constructed value is the only result"]
    pub const fn from_raw(raw: i32) -> Self {
        UStatusCode { raw }
    }

    /// The number of a canonical code (`ofUCode`).
    #[must_use = "the constructed value is the only result"]
    pub const fn from_code(code: UCode) -> Self {
        UStatusCode { raw: code.to_i32() }
    }

    /// The exact signed number.
    #[must_use]
    pub const fn raw_code(self) -> i32 {
        self.raw
    }

    /// The canonical code, or `None` for a retained unrecognized number
    /// (`UStatus.ucode?`).
    #[must_use]
    pub const fn canonical_code(self) -> Option<UCode> {
        UCode::from_i32(self.raw)
    }

    /// True iff the number is the success code `0`.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        self.raw == 0
    }
}

impl From<UCode> for UStatusCode {
    fn from(code: UCode) -> Self {
        UStatusCode::from_code(code)
    }
}

impl PartialEq for UStatusCode {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for UStatusCode {}

#[cfg(not(charon))]
#[inline]
fn format_unknown_status(raw: i32, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
    let mut bytes = [0u8; 19];
    for (dst, src) in bytes.iter_mut().zip(b"status ".iter()) {
        *dst = *src;
    }
    let start = 7usize;
    let mut len = start;
    let negative = raw < 0;
    let mut magnitude: u32 = raw.unsigned_abs();
    if magnitude == 0 {
        *bytes.get_mut(start).ok_or(core::fmt::Error)? = b'0';
        len = start.wrapping_add(1);
    } else {
        while magnitude != 0 {
            let digit = (magnitude % 10) as u8;
            *bytes.get_mut(len).ok_or(core::fmt::Error)? = b'0'.wrapping_add(digit);
            len = len.wrapping_add(1);
            magnitude /= 10;
        }
    }
    if negative {
        *bytes.get_mut(len).ok_or(core::fmt::Error)? = b'-';
        len = len.wrapping_add(1);
    }
    if let Some(text) = bytes.get_mut(start..len) {
        text.reverse();
    } else {
        return Err(core::fmt::Error);
    }
    match core::str::from_utf8(bytes.get(..len).ok_or(core::fmt::Error)?) {
        Ok(text) => f.write_str(text),
        Err(_) => Err(core::fmt::Error),
    }
}

#[cfg(not(charon))]
impl core::fmt::Display for UStatusCode {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.canonical_code() {
            Some(code) => f.write_str(code.as_str()),
            None => format_unknown_status(self.raw, f),
        }
    }
}

#[cfg(not(charon))]
impl core::error::Error for UStatusCode {}

/// A code that is never success (`RefusalCode`). Only [`RefusalCode::from_code`]
/// constructs one.
///
/// ```
/// use up_core::{RefusalCode, UCode};
///
/// assert!(RefusalCode::from_code(UCode::Ok).is_none());
/// let refusal = RefusalCode::from_code(UCode::Internal);
/// assert_eq!(refusal.map(RefusalCode::code), Some(UCode::Internal));
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub struct RefusalCode {
    refused_code: UCode,
}

impl RefusalCode {
    /// Accept a non-success code and reject `Ok` (`refusal?`).
    #[must_use]
    pub const fn from_code(code: UCode) -> Option<Self> {
        if code.is_ok() {
            None
        } else {
            Some(RefusalCode { refused_code: code })
        }
    }

    /// The underlying non-success code.
    #[must_use = "the code is the only result"]
    pub const fn code(self) -> UCode {
        self.refused_code
    }
}

impl PartialEq for RefusalCode {
    fn eq(&self, other: &Self) -> bool {
        self.refused_code == other.refused_code
    }
}

impl Eq for RefusalCode {}

/// A borrowed status: the signed number, an optional developer message
/// (present-empty is distinct from absent) and opaque detail payloads in
/// application order. No wire format is implied.
///
/// Equality compares the number, the message bytes and every detail payload
/// in order.
///
/// ```
/// use up_core::{UCode, UStatus, UStatusCode};
///
/// let details: &[&[u8]] = &[b"first", b"second"];
/// let status = UStatus::with_details(UStatusCode::from_raw(99), Some("m"), details);
/// assert_eq!(status.raw_code(), 99);
/// assert_eq!(status.canonical_code(), None);
/// assert_eq!(status.message(), Some("m"));
/// assert_eq!(status.details(), details);
///
/// // A present empty message is distinct from an absent one.
/// assert_ne!(
///     UStatus::with_message(UCode::NotFound, ""),
///     UStatus::from_code(UCode::NotFound)
/// );
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub struct UStatus<'a> {
    status_code: UStatusCode,
    developer_message: Option<&'a str>,
    detail_payloads: &'a [&'a [u8]],
}

impl<'a> UStatus<'a> {
    /// Success with no message and no details.
    #[must_use = "the constructed value is the only result"]
    pub const fn success() -> Self {
        UStatus::from_code(UCode::Ok)
    }

    /// A canonical code with no message and no details.
    #[must_use = "the constructed value is the only result"]
    pub const fn from_code(code: UCode) -> Self {
        UStatus {
            status_code: UStatusCode::from_code(code),
            developer_message: None,
            detail_payloads: &[],
        }
    }

    /// A canonical code with a developer message.
    #[must_use = "the constructed value is the only result"]
    pub const fn with_message(code: UCode, message: &'a str) -> Self {
        UStatus {
            status_code: UStatusCode::from_code(code),
            developer_message: Some(message),
            detail_payloads: &[],
        }
    }

    /// Any signed number, kept exactly, with an optional message.
    #[must_use = "the constructed value is the only result"]
    pub const fn from_raw(raw: i32, message: Option<&'a str>) -> Self {
        UStatus {
            status_code: UStatusCode::from_raw(raw),
            developer_message: message,
            detail_payloads: &[],
        }
    }

    /// All three components.
    #[must_use = "the constructed value is the only result"]
    pub const fn with_details(
        code: UStatusCode,
        message: Option<&'a str>,
        details: &'a [&'a [u8]],
    ) -> Self {
        UStatus {
            status_code: code,
            developer_message: message,
            detail_payloads: details,
        }
    }

    /// The signed status number.
    #[must_use = "the code is the only result"]
    pub const fn code(self) -> UStatusCode {
        self.status_code
    }

    /// The exact signed number.
    #[must_use]
    pub const fn raw_code(self) -> i32 {
        self.status_code.raw_code()
    }

    /// The canonical code, or `None` for an unrecognized number.
    #[must_use]
    pub const fn canonical_code(self) -> Option<UCode> {
        self.status_code.canonical_code()
    }

    /// True iff the number is the success code `0`.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        self.status_code.is_ok()
    }

    /// The developer message, if present.
    #[must_use]
    pub const fn message(self) -> Option<&'a str> {
        self.developer_message
    }

    /// The detail payloads in application order.
    #[must_use]
    pub const fn details(self) -> &'a [&'a [u8]] {
        self.detail_payloads
    }

    /// `Ok(())` for success, otherwise the status itself as the error.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` when the number is not `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use up_core::{UCode, UStatus};
    ///
    /// assert_eq!(UStatus::success().into_result(), Ok(()));
    /// let failed = UStatus::from_code(UCode::Unavailable);
    /// assert_eq!(failed.into_result(), Err(failed));
    /// ```
    #[must_use = "handle the failure status"]
    pub const fn into_result(self) -> Result<(), Self> {
        if self.is_ok() {
            Ok(())
        } else {
            Err(self)
        }
    }
}

#[cfg(not(charon))]
impl core::fmt::Display for UStatus<'_> {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.status_code.fmt(f)
    }
}

#[cfg(not(charon))]
impl core::error::Error for UStatus<'_> {}

impl PartialEq for UStatus<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.status_code == other.status_code
            && message_eq(self.developer_message, other.developer_message)
            && details_eq(self.detail_payloads, other.detail_payloads)
    }
}

impl Eq for UStatus<'_> {}

/// Byte-wise equality of two optional messages.
fn message_eq(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => bytes_eq(left.as_bytes(), right.as_bytes()),
        _ => false,
    }
}

/// Compare ordered details without consuming stack space per item.
fn details_eq(left: &[&[u8]], right: &[&[u8]]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    compare_pairs(&left, &right, left.len())
}

// Static dispatch keeps nested borrows out of the loop's scalar state in
// Aeneas. The indexed comparison is total even for inconsistent lengths.
trait DetailEq {
    fn detail_pair_eq(&self, other: &Self, index: usize) -> bool;
}

impl DetailEq for &[&[u8]] {
    fn detail_pair_eq(&self, other: &Self, index: usize) -> bool {
        match (self.get(index), other.get(index)) {
            (Some(&a), Some(&b)) => bytes_eq(a, b),
            _ => false,
        }
    }
}

fn compare_pairs<T: DetailEq>(left: &T, right: &T, len: usize) -> bool {
    let mut index = 0usize;
    while index < len {
        if !left.detail_pair_eq(right, index) {
            return false;
        }
        // index < len, so this increment cannot wrap.
        index = index.wrapping_add(1);
    }
    true
}

/// Byte-wise equality of two byte slices.
pub(crate) fn bytes_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut index: usize = 0;
    while let Some(byte) = left.get(index) {
        let Some(other) = right.get(index) else {
            return false;
        };
        if *byte != *other {
            return false;
        }
        // Cannot wrap: `index < left.len()`.
        index = index.wrapping_add(1);
    }
    true
}

#[cfg(not(charon))]
impl core::fmt::Display for UCode {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(not(charon))]
impl core::fmt::Display for RefusalCode {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.code(), f)
    }
}
