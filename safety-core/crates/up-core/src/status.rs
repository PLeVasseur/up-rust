// SPDX-License-Identifier: Apache-2.0
//! Wire-format-agnostic status codes, actionable fault classification, and the
//! borrowed status carrier (`Spec/Prelude.lean` `UCode`, and
//! `Spec/Basics/Status.lean` `RefusalCode` and domain `UStatus`).
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Prelude`, `UPProtocol.Spec.Basics.Status`
//! - **Proof bridge:** `UpCoreStatusHex.Status` (`ucode_round_trip`, `refusal_nonzero`)
//! - **Bare-metal ELF probes:** `elf:audit_status`, `elf:audit_diag`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, open signed
//!   `UStatusCode` preservation, redacted `UStatus::Debug`.
//!
//! No wire encoding is defined here. Codecs live in the wire crates.
//!
//! ```
//! use up_core::status::NonZeroStatusCode;
//! use up_core::{RefusalCode, UCode, UStatus, UStatusCode};
//!
//! // An unrecognised number is kept exactly and has no canonical code.
//! let code = UStatusCode::from_raw(42);
//! assert_eq!(code.raw_code(), 42);
//! assert_eq!(code.canonical_code(), None);
//! assert_eq!(NonZeroStatusCode::from_raw(42).map(NonZeroStatusCode::raw_code), Some(42));
//! assert_eq!(NonZeroStatusCode::from_raw(0), None);
//!
//! // A refusal can never be success.
//! assert_eq!(RefusalCode::from_code(UCode::Ok), None);
//! let refusal = RefusalCode::from_code(UCode::Aborted);
//! assert_eq!(refusal.map(RefusalCode::code), Some(UCode::Aborted));
//! assert_eq!(RefusalCode::ABORTED.code(), UCode::Aborted);
//!
//! assert!(UStatus::success().into_result().is_ok());
//! ```

use crate::diag::FaultCode;

/// Actionable recovery and safety-supervisor classification (`1 B`, `Copy`, zero `core::fmt`).
///
/// Discriminants `1..=6` leave `0` as the niche for `Option<FaultClass>::None`.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
#[repr(u8)]
pub enum FaultClass {
    /// Transient transport, deadline, or concurrency conflict
    /// (`Unavailable`, `Aborted`, `DeadlineExceeded`). Retry with backoff only
    /// when [`crate::transport::Exposure::NotExposed`].
    Transient = 1,
    /// Bounded pool, slot, queue, counter, or profile capacity exhausted
    /// (`ResourceExhausted`). Run `service()`, apply backpressure, or shed load.
    Capacity = 2,
    /// Malformed input, grammar/role/bounds violation, or wrong state
    /// (`InvalidArgument`, `OutOfRange`, `FailedPrecondition`, `NotFound`,
    /// `AlreadyExists`). Reject sample; do not retry blindly.
    ProtocolViolation = 3,
    /// Missing or rejected credentials or permissions (`Unauthenticated`,
    /// `PermissionDenied`). Increment security audit counter.
    Security = 4,
    /// Caller-cancelled or unimplemented capability (`Cancelled`, `Unimplemented`).
    Unsupported = 5,
    /// Internal invariant breach, corruption, non-canonical wire status, or
    /// uncertain frame exposure (`Internal`, `DataLoss`, `Unknown`, unrecognized
    /// raw `i32`, or [`crate::transport::Exposure::Uncertain`]). Latch DEM fault and alert supervisor.
    Integrity = 6,
}

impl FaultClass {
    /// Stable numeric discriminant (`1..=6`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            FaultClass::Transient => 1,
            FaultClass::Capacity => 2,
            FaultClass::ProtocolViolation => 3,
            FaultClass::Security => 4,
            FaultClass::Unsupported => 5,
            FaultClass::Integrity => 6,
        }
    }

    /// Packed [`FaultCode`] flag bits corresponding to this class.
    #[must_use]
    pub const fn flags(self) -> u8 {
        match self {
            FaultClass::Transient => FaultCode::FLAG_RETRYABLE,
            FaultClass::Capacity => FaultCode::FLAG_RETRYABLE | FaultCode::FLAG_CAPACITY,
            FaultClass::ProtocolViolation => FaultCode::FLAG_PROTOCOL,
            FaultClass::Security => FaultCode::FLAG_SECURITY,
            FaultClass::Unsupported => 0,
            FaultClass::Integrity => FaultCode::FLAG_INTEGRITY,
        }
    }

    /// True for [`FaultClass::Transient`] and [`FaultClass::Capacity`].
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        matches!(self, FaultClass::Transient | FaultClass::Capacity)
    }

    /// True for [`FaultClass::Capacity`].
    #[must_use]
    pub const fn is_capacity(self) -> bool {
        matches!(self, FaultClass::Capacity)
    }

    /// True for [`FaultClass::ProtocolViolation`].
    #[must_use]
    pub const fn is_protocol_violation(self) -> bool {
        matches!(self, FaultClass::ProtocolViolation)
    }

    /// True for [`FaultClass::Security`].
    #[must_use]
    pub const fn is_security(self) -> bool {
        matches!(self, FaultClass::Security)
    }

    /// True for [`FaultClass::Integrity`].
    #[must_use]
    pub const fn is_integrity_fault(self) -> bool {
        matches!(self, FaultClass::Integrity)
    }
}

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

    /// Actionable [`FaultClass`], or `None` for [`UCode::Ok`].
    #[must_use]
    pub const fn fault_class(self) -> Option<FaultClass> {
        match self {
            UCode::Ok => None,
            UCode::Unavailable | UCode::Aborted | UCode::DeadlineExceeded => {
                Some(FaultClass::Transient)
            }
            UCode::ResourceExhausted => Some(FaultClass::Capacity),
            UCode::InvalidArgument
            | UCode::OutOfRange
            | UCode::FailedPrecondition
            | UCode::NotFound
            | UCode::AlreadyExists => Some(FaultClass::ProtocolViolation),
            UCode::Unauthenticated | UCode::PermissionDenied => Some(FaultClass::Security),
            UCode::Cancelled | UCode::Unimplemented => Some(FaultClass::Unsupported),
            UCode::Internal | UCode::DataLoss | UCode::Unknown => Some(FaultClass::Integrity),
        }
    }

    /// True when this code represents a transient or capacity-backpressure refusal.
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_retryable(),
            None => false,
        }
    }

    /// True for [`UCode::ResourceExhausted`].
    #[must_use]
    pub const fn is_capacity(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_capacity(),
            None => false,
        }
    }

    /// True for protocol/input/state-violation codes.
    #[must_use]
    pub const fn is_protocol_violation(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_protocol_violation(),
            None => false,
        }
    }

    /// True for [`UCode::Unauthenticated`] and [`UCode::PermissionDenied`].
    #[must_use]
    pub const fn is_security(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_security(),
            None => false,
        }
    }

    /// True for [`UCode::Internal`], [`UCode::DataLoss`], and [`UCode::Unknown`].
    #[must_use]
    pub const fn is_integrity_fault(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_integrity_fault(),
            None => false,
        }
    }

    /// Packed 4-byte [`FaultCode`] (`FaultCode::NONE` for [`UCode::Ok`]).
    pub const fn fault_code(self) -> FaultCode {
        FaultCode::from_ucode(self)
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
pub struct UStatusCode {
    raw: i32,
}

impl UStatusCode {
    /// Success (`0`).
    pub const OK: Self = Self::from_code(UCode::Ok);
    /// Caller cancelled the operation (`1`).
    pub const CANCELLED: Self = Self::from_code(UCode::Cancelled);
    /// Unknown error (`2`).
    pub const UNKNOWN: Self = Self::from_code(UCode::Unknown);
    /// Invalid argument supplied by caller (`3`).
    pub const INVALID_ARGUMENT: Self = Self::from_code(UCode::InvalidArgument);
    /// Deadline expired before operation completed (`4`).
    pub const DEADLINE_EXCEEDED: Self = Self::from_code(UCode::DeadlineExceeded);
    /// Requested entity was not found (`5`).
    pub const NOT_FOUND: Self = Self::from_code(UCode::NotFound);
    /// Entity already exists (`6`).
    pub const ALREADY_EXISTS: Self = Self::from_code(UCode::AlreadyExists);
    /// Caller lacks permission for the operation (`7`).
    pub const PERMISSION_DENIED: Self = Self::from_code(UCode::PermissionDenied);
    /// Resource or quota exhausted (`8`).
    pub const RESOURCE_EXHAUSTED: Self = Self::from_code(UCode::ResourceExhausted);
    /// System is not in a state required for execution (`9`).
    pub const FAILED_PRECONDITION: Self = Self::from_code(UCode::FailedPrecondition);
    /// Operation aborted due to a concurrency conflict (`10`).
    pub const ABORTED: Self = Self::from_code(UCode::Aborted);
    /// Operation attempted past the valid range (`11`).
    pub const OUT_OF_RANGE: Self = Self::from_code(UCode::OutOfRange);
    /// Operation is not implemented or supported (`12`).
    pub const UNIMPLEMENTED: Self = Self::from_code(UCode::Unimplemented);
    /// Internal error (`13`).
    pub const INTERNAL: Self = Self::from_code(UCode::Internal);
    /// Service or transport currently unavailable (`14`).
    pub const UNAVAILABLE: Self = Self::from_code(UCode::Unavailable);
    /// Unrecoverable data loss or corruption (`15`).
    pub const DATA_LOSS: Self = Self::from_code(UCode::DataLoss);
    /// Request lacks valid authentication credentials (`16`).
    pub const UNAUTHENTICATED: Self = Self::from_code(UCode::Unauthenticated);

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

    /// The canonical non-success [`RefusalCode`], or `None` for `0` or an
    /// unrecognized signed number.
    #[must_use]
    pub const fn refusal_code(self) -> Option<RefusalCode> {
        match self.canonical_code() {
            Some(code) => RefusalCode::from_code(code),
            None => None,
        }
    }

    /// True iff the number is the success code `0`.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        self.raw == 0
    }

    /// Convert to [`NonZeroStatusCode`], returning `None` when `self.is_ok()`.
    #[must_use]
    pub const fn to_nonzero(self) -> Option<NonZeroStatusCode> {
        NonZeroStatusCode::from_raw(self.raw)
    }

    /// Actionable [`FaultClass`], or `None` for success (`0`).
    /// Non-canonical nonzero numbers classify as [`FaultClass::Integrity`].
    #[must_use]
    pub const fn fault_class(self) -> Option<FaultClass> {
        if self.raw == 0 {
            return None;
        }
        match self.canonical_code() {
            Some(code) => code.fault_class(),
            None => Some(FaultClass::Integrity),
        }
    }

    /// True when this status is a transient or capacity-backpressure refusal.
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_retryable(),
            None => false,
        }
    }

    /// True for [`UCode::ResourceExhausted`].
    #[must_use]
    pub const fn is_capacity(self) -> bool {
        self.raw == 8
    }

    /// True for canonical protocol-violation codes.
    #[must_use]
    pub const fn is_protocol_violation(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_protocol_violation(),
            None => false,
        }
    }

    /// True for [`UCode::Unauthenticated`] and [`UCode::PermissionDenied`].
    #[must_use]
    pub const fn is_security(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_security(),
            None => false,
        }
    }

    /// True for [`UCode::Internal`], [`UCode::DataLoss`], [`UCode::Unknown`],
    /// or any unrecognized nonzero wire number.
    #[must_use]
    pub const fn is_integrity_fault(self) -> bool {
        match self.fault_class() {
            Some(fc) => fc.is_integrity_fault(),
            None => false,
        }
    }

    /// Packed 4-byte [`FaultCode`] (`FaultCode::NONE` for success `0`).
    pub const fn fault_code(self) -> FaultCode {
        FaultCode::from_status_code(self)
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

/// Open signed non-success status (`raw != 0`, `4 B`, `Copy`).
///
/// Preserves vendor/wire numbers (`42`, `-17`) verbatim while making `0`
/// ([`UCode::Ok`]) unrepresentable through its private field. Uses a plain
/// `i32` for direct formal extraction (zero `NonZeroI32` niche dependency,
/// zero `unreachable!`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(PartialEq, Eq))]
pub struct NonZeroStatusCode {
    raw: i32,
}

impl NonZeroStatusCode {
    /// Caller cancelled (`1`).
    pub const CANCELLED: Self = Self { raw: 1 };
    /// Unknown error (`2`).
    pub const UNKNOWN: Self = Self { raw: 2 };
    /// Invalid argument (`3`).
    pub const INVALID_ARGUMENT: Self = Self { raw: 3 };
    /// Deadline exceeded (`4`).
    pub const DEADLINE_EXCEEDED: Self = Self { raw: 4 };
    /// Not found (`5`).
    pub const NOT_FOUND: Self = Self { raw: 5 };
    /// Already exists (`6`).
    pub const ALREADY_EXISTS: Self = Self { raw: 6 };
    /// Permission denied (`7`).
    pub const PERMISSION_DENIED: Self = Self { raw: 7 };
    /// Resource exhausted (`8`).
    pub const RESOURCE_EXHAUSTED: Self = Self { raw: 8 };
    /// Failed precondition (`9`).
    pub const FAILED_PRECONDITION: Self = Self { raw: 9 };
    /// Aborted (`10`).
    pub const ABORTED: Self = Self { raw: 10 };
    /// Out of range (`11`).
    pub const OUT_OF_RANGE: Self = Self { raw: 11 };
    /// Unimplemented (`12`).
    pub const UNIMPLEMENTED: Self = Self { raw: 12 };
    /// Internal (`13`).
    pub const INTERNAL: Self = Self { raw: 13 };
    /// Unavailable (`14`).
    pub const UNAVAILABLE: Self = Self { raw: 14 };
    /// Data loss (`15`).
    pub const DATA_LOSS: Self = Self { raw: 15 };
    /// Unauthenticated (`16`).
    pub const UNAUTHENTICATED: Self = Self { raw: 16 };

    /// Accept any nonzero signed status number, rejecting `0` (`UCode::Ok`).
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        if raw == 0 {
            None
        } else {
            Some(Self { raw })
        }
    }

    /// Accept any canonical non-Ok [`UCode`], rejecting [`UCode::Ok`].
    #[must_use]
    pub const fn from_code(code: UCode) -> Option<Self> {
        if code.is_ok() {
            None
        } else {
            Some(Self { raw: code.to_i32() })
        }
    }

    /// Infallibly convert a canonical [`RefusalCode`].
    #[must_use = "the nonzero status code is the only result"]
    pub const fn from_refusal(code: RefusalCode) -> Self {
        Self {
            raw: code.code().to_i32(),
        }
    }

    /// Convert a [`UStatusCode`], rejecting `0` (`UCode::Ok`).
    #[must_use]
    pub const fn from_status(code: UStatusCode) -> Option<Self> {
        Self::from_raw(code.raw)
    }

    /// Convert a [`UStatusCode`], failing closed to [`Self::INTERNAL`] when `code` is `0`.
    #[must_use = "the nonzero status code is the only result"]
    pub const fn from_status_or_internal(code: UStatusCode) -> Self {
        if code.is_ok() {
            Self::INTERNAL
        } else {
            Self { raw: code.raw }
        }
    }

    /// The exact nonzero signed number.
    #[must_use]
    pub const fn raw_code(self) -> i32 {
        self.raw
    }

    /// Widen to an open [`UStatusCode`].
    pub const fn as_status_code(self) -> UStatusCode {
        UStatusCode::from_raw(self.raw)
    }

    /// The canonical [`UCode`], or `None` for a retained unrecognized number.
    #[must_use]
    pub const fn canonical_code(self) -> Option<UCode> {
        UCode::from_i32(self.raw)
    }

    /// The canonical [`RefusalCode`], or `None` for a retained unrecognized number.
    #[must_use]
    pub const fn refusal_code(self) -> Option<RefusalCode> {
        match UCode::from_i32(self.raw) {
            Some(code) => RefusalCode::from_code(code),
            None => None,
        }
    }

    /// Actionable [`FaultClass`]. Non-canonical numbers classify as [`FaultClass::Integrity`].
    pub const fn fault_class(self) -> FaultClass {
        match UCode::from_i32(self.raw) {
            Some(code) => match code.fault_class() {
                Some(fc) => fc,
                None => FaultClass::Integrity,
            },
            None => FaultClass::Integrity,
        }
    }

    /// True when this status is transient or capacity-backpressure retryable.
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        self.fault_class().is_retryable()
    }

    /// True for [`Self::RESOURCE_EXHAUSTED`].
    #[must_use]
    pub const fn is_capacity(self) -> bool {
        self.fault_class().is_capacity()
    }

    /// True for canonical protocol-violation codes.
    #[must_use]
    pub const fn is_protocol_violation(self) -> bool {
        self.fault_class().is_protocol_violation()
    }

    /// True for [`Self::UNAUTHENTICATED`] and [`Self::PERMISSION_DENIED`].
    #[must_use]
    pub const fn is_security(self) -> bool {
        self.fault_class().is_security()
    }

    /// True for [`Self::INTERNAL`], [`Self::DATA_LOSS`], [`Self::UNKNOWN`],
    /// or any unrecognized wire number.
    #[must_use]
    pub const fn is_integrity_fault(self) -> bool {
        self.fault_class().is_integrity_fault()
    }

    /// Packed 4-byte [`FaultCode`] under [`crate::diag::DOMAIN_STATUS`].
    pub const fn fault_code(self) -> FaultCode {
        FaultCode::from_nonzero(self)
    }
}

/// A code that is never success (`RefusalCode`). Construct via the 16 named
/// refusal constants, [`RefusalCode::from_code`], or `TryFrom<UCode>`.
///
/// ```
/// use up_core::{RefusalCode, UCode};
///
/// assert!(RefusalCode::from_code(UCode::Ok).is_none());
/// assert_eq!(RefusalCode::from_code(UCode::Internal), Some(RefusalCode::INTERNAL));
/// assert_eq!(RefusalCode::INTERNAL.code(), UCode::Internal);
/// ```
#[must_use]
#[derive(Copy, Clone)]
pub struct RefusalCode {
    refused_code: UCode,
}

impl RefusalCode {
    /// Caller cancelled the operation (`1`).
    pub const CANCELLED: Self = Self {
        refused_code: UCode::Cancelled,
    };
    /// Unknown error (`2`).
    pub const UNKNOWN: Self = Self {
        refused_code: UCode::Unknown,
    };
    /// Invalid argument supplied by caller (`3`).
    pub const INVALID_ARGUMENT: Self = Self {
        refused_code: UCode::InvalidArgument,
    };
    /// Deadline expired before operation completed (`4`).
    pub const DEADLINE_EXCEEDED: Self = Self {
        refused_code: UCode::DeadlineExceeded,
    };
    /// Requested entity was not found (`5`).
    pub const NOT_FOUND: Self = Self {
        refused_code: UCode::NotFound,
    };
    /// Entity already exists (`6`).
    pub const ALREADY_EXISTS: Self = Self {
        refused_code: UCode::AlreadyExists,
    };
    /// Caller lacks permission for the operation (`7`).
    pub const PERMISSION_DENIED: Self = Self {
        refused_code: UCode::PermissionDenied,
    };
    /// Resource or quota exhausted (`8`).
    pub const RESOURCE_EXHAUSTED: Self = Self {
        refused_code: UCode::ResourceExhausted,
    };
    /// System is not in a state required for execution (`9`).
    pub const FAILED_PRECONDITION: Self = Self {
        refused_code: UCode::FailedPrecondition,
    };
    /// Operation aborted due to a concurrency conflict (`10`).
    pub const ABORTED: Self = Self {
        refused_code: UCode::Aborted,
    };
    /// Operation attempted past the valid range (`11`).
    pub const OUT_OF_RANGE: Self = Self {
        refused_code: UCode::OutOfRange,
    };
    /// Operation is not implemented or supported (`12`).
    pub const UNIMPLEMENTED: Self = Self {
        refused_code: UCode::Unimplemented,
    };
    /// Internal error (`13`).
    pub const INTERNAL: Self = Self {
        refused_code: UCode::Internal,
    };
    /// Service or transport currently unavailable (`14`).
    pub const UNAVAILABLE: Self = Self {
        refused_code: UCode::Unavailable,
    };
    /// Unrecoverable data loss or corruption (`15`).
    pub const DATA_LOSS: Self = Self {
        refused_code: UCode::DataLoss,
    };
    /// Request lacks valid authentication credentials (`16`).
    pub const UNAUTHENTICATED: Self = Self {
        refused_code: UCode::Unauthenticated,
    };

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

    /// The open signed status number for this refusal.
    #[must_use = "the status code is the only result"]
    pub const fn to_status_code(self) -> UStatusCode {
        UStatusCode::from_code(self.refused_code)
    }

    /// Widen to an open non-success [`NonZeroStatusCode`].
    pub const fn to_nonzero(self) -> NonZeroStatusCode {
        NonZeroStatusCode::from_refusal(self)
    }

    /// Actionable [`FaultClass`] for this refusal.
    pub const fn fault_class(self) -> FaultClass {
        match self.refused_code.fault_class() {
            Some(fc) => fc,
            None => FaultClass::Integrity,
        }
    }

    /// True when this refusal is transient or capacity-backpressure retryable.
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        self.refused_code.is_retryable()
    }

    /// True for [`Self::RESOURCE_EXHAUSTED`].
    #[must_use]
    pub const fn is_capacity(self) -> bool {
        self.refused_code.is_capacity()
    }

    /// True for protocol-violation codes.
    #[must_use]
    pub const fn is_protocol_violation(self) -> bool {
        self.refused_code.is_protocol_violation()
    }

    /// True for [`Self::UNAUTHENTICATED`] and [`Self::PERMISSION_DENIED`].
    #[must_use]
    pub const fn is_security(self) -> bool {
        self.refused_code.is_security()
    }

    /// True for [`Self::INTERNAL`], [`Self::DATA_LOSS`], and [`Self::UNKNOWN`].
    #[must_use]
    pub const fn is_integrity_fault(self) -> bool {
        self.refused_code.is_integrity_fault()
    }

    /// Packed 4-byte [`FaultCode`] under [`crate::diag::DOMAIN_STATUS`].
    pub const fn fault_code(self) -> FaultCode {
        FaultCode::from_refusal(self)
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
/// in order. `Display` prints the status code only; `Debug` redacts raw detail
/// payload bytes to `<N bytes>`.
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

    /// Any signed status code with a developer message.
    #[must_use = "the constructed value is the only result"]
    pub const fn with_code_message(code: UStatusCode, message: &'a str) -> Self {
        UStatus {
            status_code: code,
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
mod cold {
    use super::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatus, UStatusCode};
    use crate::attributes::{
        BudgetExceeded, EndpointError, SendRefusal, TraceParentError, UAttributesError,
        UAttributesValidationError,
    };
    use crate::hex::HexError;
    use crate::uri::UUriError;
    use crate::uuid::{SafetyIdRefusal, UuidError};
    use core::fmt;

    macro_rules! impl_refusal_conversions {
        ($($err:ty),+ $(,)?) => {
            $(
                impl From<$err> for RefusalCode {
                    #[inline]
                    fn from(error: $err) -> Self {
                        error.refusal_code()
                    }
                }

                impl From<$err> for NonZeroStatusCode {
                    #[inline]
                    fn from(error: $err) -> Self {
                        error.refusal_code().to_nonzero()
                    }
                }

                impl From<$err> for UStatusCode {
                    #[inline]
                    fn from(error: $err) -> Self {
                        error.refusal_code().to_status_code()
                    }
                }
            )+
        };
    }

    impl_refusal_conversions!(
        HexError,
        UUriError,
        UuidError,
        SafetyIdRefusal,
        SendRefusal,
        UAttributesValidationError,
        BudgetExceeded,
        TraceParentError,
        EndpointError,
        UAttributesError,
    );

    impl From<UCode> for i32 {
        #[inline]
        fn from(code: UCode) -> Self {
            code.to_i32()
        }
    }

    impl TryFrom<i32> for UCode {
        type Error = UStatusCode;

        #[inline]
        fn try_from(raw: i32) -> Result<Self, Self::Error> {
            match UCode::from_i32(raw) {
                Some(code) => Ok(code),
                None => Err(UStatusCode::INVALID_ARGUMENT),
            }
        }
    }

    impl TryFrom<UStatusCode> for UCode {
        type Error = UStatusCode;

        #[inline]
        fn try_from(code: UStatusCode) -> Result<Self, Self::Error> {
            match code.canonical_code() {
                Some(canonical) => Ok(canonical),
                None => Err(UStatusCode::INVALID_ARGUMENT),
            }
        }
    }

    impl AsRef<str> for UCode {
        #[inline]
        fn as_ref(&self) -> &str {
            self.as_str()
        }
    }

    impl From<i32> for UStatusCode {
        #[inline]
        fn from(raw: i32) -> Self {
            UStatusCode::from_raw(raw)
        }
    }

    impl From<UStatusCode> for i32 {
        #[inline]
        fn from(code: UStatusCode) -> Self {
            code.raw_code()
        }
    }

    impl From<NonZeroStatusCode> for UStatusCode {
        #[inline]
        fn from(code: NonZeroStatusCode) -> Self {
            code.as_status_code()
        }
    }

    impl From<RefusalCode> for NonZeroStatusCode {
        #[inline]
        fn from(code: RefusalCode) -> Self {
            code.to_nonzero()
        }
    }

    impl From<RefusalCode> for UCode {
        #[inline]
        fn from(code: RefusalCode) -> Self {
            code.code()
        }
    }

    impl From<RefusalCode> for UStatusCode {
        #[inline]
        fn from(code: RefusalCode) -> Self {
            code.to_status_code()
        }
    }

    impl TryFrom<UCode> for RefusalCode {
        type Error = UStatusCode;

        #[inline]
        fn try_from(code: UCode) -> Result<Self, Self::Error> {
            match RefusalCode::from_code(code) {
                Some(refusal) => Ok(refusal),
                None => Err(UStatusCode::INVALID_ARGUMENT),
            }
        }
    }

    impl From<UCode> for UStatus<'_> {
        #[inline]
        fn from(code: UCode) -> Self {
            UStatus::from_code(code)
        }
    }

    impl From<UStatusCode> for UStatus<'_> {
        #[inline]
        fn from(code: UStatusCode) -> Self {
            UStatus::with_details(code, None, &[])
        }
    }

    impl From<RefusalCode> for UStatus<'_> {
        #[inline]
        fn from(code: RefusalCode) -> Self {
            UStatus::from_code(code.code())
        }
    }

    impl From<NonZeroStatusCode> for UStatus<'_> {
        #[inline]
        fn from(code: NonZeroStatusCode) -> Self {
            UStatus::from_raw(code.raw_code(), None)
        }
    }

    struct DetailLength(usize);

    impl fmt::Debug for DetailLength {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "<{} bytes>", self.0)
        }
    }

    struct DetailLengths<'a>(&'a [&'a [u8]]);

    impl fmt::Debug for DetailLengths<'_> {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let mut list = f.debug_list();
            for detail in self.0 {
                list.entry(&DetailLength(detail.len()));
            }
            list.finish()
        }
    }

    impl FaultClass {
        /// Static ASCII label without `core::fmt`.
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            match self {
                FaultClass::Transient => "TRANSIENT",
                FaultClass::Capacity => "CAPACITY",
                FaultClass::ProtocolViolation => "PROTOCOL_VIOLATION",
                FaultClass::Security => "SECURITY",
                FaultClass::Unsupported => "UNSUPPORTED",
                FaultClass::Integrity => "INTEGRITY",
            }
        }
    }

    impl UCode {
        /// Static ASCII label matching [`Self::as_str`].
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            self.as_str()
        }
    }

    impl RefusalCode {
        /// Static ASCII enumerator name without `core::fmt`.
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            self.refused_code.as_str()
        }
    }

    impl UStatus<'_> {
        /// True iff the status code is non-success (`!self.is_ok()`).
        #[must_use]
        pub const fn is_err(self) -> bool {
            !self.is_ok()
        }
    }

    impl fmt::Display for FaultClass {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.as_static_str())
        }
    }

    impl fmt::Display for UCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.as_str())
        }
    }

    impl fmt::Debug for UStatusCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.canonical_code() {
                Some(code) => write!(f, "UStatusCode({})", code.as_str()),
                None => write!(f, "UStatusCode({})", self.raw),
            }
        }
    }

    impl fmt::Display for UStatusCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.canonical_code() {
                Some(code) => f.write_str(code.as_str()),
                None => write!(f, "status {}", self.raw),
            }
        }
    }

    impl core::error::Error for UStatusCode {}

    impl fmt::Debug for NonZeroStatusCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.canonical_code() {
                Some(code) => write!(f, "NonZeroStatusCode({})", code.as_str()),
                None => write!(f, "NonZeroStatusCode({})", self.raw),
            }
        }
    }

    impl fmt::Display for NonZeroStatusCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.as_status_code().fmt(f)
        }
    }

    impl core::error::Error for NonZeroStatusCode {}

    impl fmt::Debug for RefusalCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "RefusalCode({})", self.code().as_str())
        }
    }

    impl fmt::Display for RefusalCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt::Display::fmt(&self.code(), f)
        }
    }

    impl core::error::Error for RefusalCode {}

    /// Redacts raw detail payload bytes to `<N bytes>` without allocating.
    impl fmt::Debug for UStatus<'_> {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("UStatus")
                .field("code", &self.status_code)
                .field("message", &self.developer_message)
                .field("details", &DetailLengths(self.detail_payloads))
                .finish()
        }
    }

    /// Prints only [`UStatus::code`]. Developer messages and opaque detail
    /// payloads are intentionally omitted from `Display` as a redaction
    /// invariant.
    impl fmt::Display for UStatus<'_> {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.status_code.fmt(f)
        }
    }

    impl core::error::Error for UStatus<'_> {}
}
