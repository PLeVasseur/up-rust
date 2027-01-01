// SPDX-License-Identifier: Apache-2.0
//! The refusals of the owned and zero-copy capabilities.
//!
//! An error that still holds a frame or a loan has no conversion into [`UStatus`], because `?` would
//! then drop what it holds without a word. Take the value back (`into_loan`, `frame`) to retry, or call
//! `abandon` to give it up.

use std::fmt;

use up_core::UCode;
use up_core::attributes::UAttributesValidationError;

use super::owned::{OwnedFrame, OwnedPayload};
use super::zero_copy::{ReadLoan, WriteLoan};
use crate::attributes::UAttributes;
use crate::status::{INTERNAL_REFUSAL, UStatus};

/// Whether peers or receivers may have observed a frame whose publication failed.
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Exposure {
    /// No receiver can observe the frame; retrying is safe.
    NotExposed,
    /// A receiver may have observed the frame; retrying may duplicate delivery.
    Uncertain,
}

impl fmt::Display for Exposure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotExposed => "no receiver has seen the frame",
            Self::Uncertain => "a receiver may have seen the frame",
        })
    }
}

/// A failed conversion, with the untouched input for recovery.
///
/// ```compile_fail,E0277
/// fn discard(rope: up_rust::OwnedPayload) -> Result<Vec<u8>, up_rust::UStatus> {
///     Ok(rope.try_into_bytes()?) // recover the retained owner explicitly
/// }
/// ```
#[derive(Debug)]
#[must_use = "recover the original input with into_parts"]
pub struct PayloadConversionError<T> {
    status: UStatus,
    input: T,
}

impl<T> PayloadConversionError<T> {
    pub(crate) fn new(status: UStatus, input: T) -> Self {
        Self {
            status: status.for_refusal(),
            input,
        }
    }

    /// Why the conversion failed.
    pub fn status(&self) -> &UStatus {
        &self.status
    }

    /// Inspect the original input without releasing its owners.
    #[must_use]
    pub fn input(&self) -> &T {
        &self.input
    }

    /// Recover the refusal and the complete input, including any shared views.
    pub fn into_parts(self) -> (UStatus, T) {
        (self.status, self.input)
    }
}

impl<T> fmt::Display for PayloadConversionError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "payload conversion failed: {}", self.status)
    }
}

impl<T: fmt::Debug> std::error::Error for PayloadConversionError<T> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.status)
    }
}

/// Header and payload that do not belong together, both returned unchanged.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the error returns both the header and the payload unchanged"]
pub struct OwnedFrameError {
    /// The first rule that the header breaks.
    pub reason: UAttributesValidationError,
    /// The header.
    pub attributes: UAttributes,
    /// The payload.
    pub payload: Option<OwnedPayload>,
}

impl fmt::Display for OwnedFrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a valid frame: {}", self.reason)
    }
}

impl std::error::Error for OwnedFrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.reason)
    }
}

/// A refused [`OwnedReservation::commit`](super::OwnedReservation::commit), with the exact frame.
///
/// The frame came back by move, so a retry needs no copy. Check `exposure` first: after
/// [`Exposure::Uncertain`], sending it again may deliver it twice.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the error returns the frame: retry with `frame` or call `abandon`"]
pub struct OwnedSendError {
    cause: CommitError,
    frame: OwnedFrame,
}

impl OwnedSendError {
    /// Construct a fail-closed refusal. An erroneous `OK` becomes `INTERNAL` without downgrading
    /// `exposure`.
    pub fn new(status: UStatus, exposure: Exposure, frame: OwnedFrame) -> Self {
        Self::refused(status, exposure, frame)
    }
    /// A pre-publication refusal. An erroneous `OK` becomes `INTERNAL`.
    pub fn not_exposed(status: UStatus, frame: OwnedFrame) -> Self {
        Self {
            cause: CommitError::not_exposed(status),
            frame,
        }
    }
    pub(crate) fn refused(status: UStatus, exposure: Exposure, frame: OwnedFrame) -> Self {
        Self {
            cause: CommitError::refused(status, exposure),
            frame,
        }
    }
    /// Why the transport refused.
    #[must_use = "inspect the refusal status"]
    pub fn status(&self) -> &UStatus {
        self.cause.status()
    }
    /// Whether any receiver may have seen this frame.
    pub fn exposure(&self) -> Exposure {
        self.cause.exposure()
    }
    /// The original frame.
    #[must_use]
    pub fn frame(&self) -> &OwnedFrame {
        &self.frame
    }
    /// Recovers the reason and the frame. Never retry uncertain work blindly.
    #[must_use = "check exposure before retrying the frame"]
    pub fn into_parts(self) -> (CommitError, OwnedFrame) {
        (self.cause, self.frame)
    }
    /// Releases the frame and retains the complete exposure information.
    pub fn abandon(self) -> CommitError {
        self.cause
    }
}

impl fmt::Display for OwnedSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "owned commit refused with {}: {}, the frame is returned",
            self.status(),
            self.exposure()
        )
    }
}

/// A refused classic send, loan commit, or asynchronous owned handoff.
/// `exposure` says whether sending the message again could deliver it twice.
#[derive(Clone, Debug, PartialEq, Eq)]
/// ```compile_fail,E0277
/// fn discard(
///     refusal: up_rust::LeaseError<up_rust::up_core::lease::TxReservation>,
/// ) -> up_rust::CommitError {
///     refusal.into()
/// }
/// ```
/// ```compile_fail,E0451
/// let _=up_rust::CommitError { status: up_rust::UStatus::ok(), exposure:up_rust::Exposure::NotExposed };
/// ```
#[must_use]
pub struct CommitError {
    status: UStatus,
    exposure: Exposure,
}

impl CommitError {
    /// Constructs a checked refusal.
    ///
    /// # Errors
    /// Returns the original status when its code is zero.
    pub fn try_new(status: UStatus, exposure: Exposure) -> Result<Self, UStatus> {
        if status.is_ok() {
            Err(status)
        } else {
            Ok(Self { status, exposure })
        }
    }
    /// A refusal that no receiver can have noticed.
    pub fn not_exposed(status: UStatus) -> Self {
        Self::refused(status, Exposure::NotExposed)
    }
    pub(crate) fn refused(status: UStatus, exposure: Exposure) -> Self {
        Self {
            status: status.for_refusal(),
            exposure,
        }
    }
    /// Why the transport refused.
    #[must_use = "inspect the refusal status"]
    pub fn status(&self) -> &UStatus {
        &self.status
    }
    /// Whether a receiver may have seen the message.
    pub fn exposure(&self) -> Exposure {
        self.exposure
    }
    /// Consumes this refusal, preserving both fields.
    pub fn into_parts(self) -> (UStatus, Exposure) {
        (self.status, self.exposure)
    }
    pub(super) fn mark_uncertain(&mut self) {
        self.exposure = Exposure::Uncertain;
    }
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "commit refused with {}: {}", self.status, self.exposure)
    }
}

impl std::error::Error for CommitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.status)
    }
}

/// Why a [`WriteLoan`] was not filled. `E` is the error of the caller's own closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FillCause<E> {
    /// The loan was reserved without a payload: use [`WriteLoan::without_payload`].
    NoPayload,
    /// The loan was reserved with a payload, perhaps an empty one: use [`WriteLoan::fill`].
    PayloadExpected {
        /// The reserved length.
        reserved: usize,
    },
    /// The payload is longer than the reservation.
    TooLong {
        /// The length that was offered.
        offered: usize,
        /// The reserved length.
        reserved: usize,
    },
    /// The route lets a slot be written only once, and an earlier fill has used that up.
    WriteOnce,
    /// The caller's closure failed.
    Writer(E),
    /// The transport refused access to the slot.
    Transport(UStatus),
}

impl<E: fmt::Display> fmt::Display for FillCause<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FillCause::NoPayload => f.write_str("the loan was reserved without a payload"),
            FillCause::PayloadExpected { reserved } => {
                write!(f, "the loan was reserved for a payload of {reserved} bytes")
            }
            FillCause::TooLong { offered, reserved } => {
                write!(
                    f,
                    "a payload of {offered} bytes exceeds the {reserved} reserved"
                )
            }
            FillCause::WriteOnce => f.write_str("the slot can be written only once"),
            FillCause::Writer(error) => write!(f, "the writer failed: {error}"),
            FillCause::Transport(status) => {
                write!(
                    f,
                    "the transport refused the write: {}",
                    status.as_refusal_display()
                )
            }
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for FillCause<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FillCause::Writer(error) => Some(error),
            FillCause::Transport(status) => Some(if status.is_ok() {
                &*INTERNAL_REFUSAL
            } else {
                status
            }),
            _ => None,
        }
    }
}

impl<E> FillCause<E> {
    /// Explicitly projects this settled cause into a non-success [`UStatus`].
    ///
    /// A zero error code from a writer or transport fails closed to `INTERNAL` while retaining
    /// any developer message and details.
    pub fn into_status(self) -> UStatus
    where
        E: Into<UStatus>,
    {
        let (code, message) = match self {
            FillCause::Writer(error) => return error.into().for_refusal(),
            FillCause::Transport(status) => return status.for_refusal(),
            FillCause::WriteOnce => (UCode::FailedPrecondition, "the slot was already written"),
            FillCause::NoPayload => (UCode::InvalidArgument, "the loan has no payload"),
            FillCause::PayloadExpected { .. } => {
                (UCode::InvalidArgument, "the loan expects a payload")
            }
            FillCause::TooLong { .. } => (UCode::InvalidArgument, "the payload exceeds the loan"),
        };
        UStatus::fail(code, message)
    }
}

/// A failed write, with the loan. Nothing was published and the slot is all zero again.
#[must_use = "the error holds the loan: take it back with into_loan, or call abandon"]
pub struct FillError<'a, E> {
    cause: Box<FillCause<E>>,
    loan: WriteLoan<'a>,
}

impl<'a, E> FillError<'a, E> {
    pub(super) fn new(cause: FillCause<E>, loan: WriteLoan<'a>) -> Self {
        FillError {
            cause: Box::new(cause),
            loan,
        }
    }

    /// Why the write failed.
    #[must_use]
    pub fn cause(&self) -> &FillCause<E> {
        &self.cause
    }

    /// Takes the loan back for another try.
    pub fn into_loan(self) -> WriteLoan<'a> {
        self.loan
    }

    /// Aborts the slot and keeps the reason.
    #[must_use = "the reason"]
    pub fn abandon(self) -> FillCause<E> {
        *self.cause
    }
}

impl<E: PartialEq> PartialEq for FillError<'_, E> {
    fn eq(&self, other: &Self) -> bool {
        self.cause == other.cause && self.loan == other.loan
    }
}

impl<E: Eq> Eq for FillError<'_, E> {}

impl<E: fmt::Debug> fmt::Debug for FillError<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FillError")
            .field("cause", &self.cause)
            .field("loan", &self.loan)
            .finish()
    }
}

impl<E: fmt::Display> fmt::Display for FillError<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (the loan is still held)", self.cause)
    }
}

/// Generates an error with optional read custody. Spent tokens never escape.
macro_rules! loan_error {
    ($(#[$meta:meta])* $name:ident, $what:literal) => {
        $(#[$meta])*
        #[derive(Debug, PartialEq, Eq)]
        #[must_use = "the error may hold a loan: inspect it or call abandon"]
        pub struct $name<'a> {
            status: Box<UStatus>,
            loan: Option<ReadLoan<'a>>,
        }

        impl<'a> $name<'a> {
            pub(super) fn new(status: UStatus, loan: ReadLoan<'a>) -> Self {
                $name { status:Box::new(status.for_refusal()), loan: Some(loan) }
            }

            pub(super) fn spent(status: UStatus) -> Self {
                $name { status:Box::new(status.for_refusal()), loan: None }
            }

            /// Why the transport refused.
            #[must_use = "borrows the reason"]
            pub fn status(&self) -> &UStatus {
                &self.status
            }

            /// Recovers only a confirmed live loan. A spent token is never retried.
            #[must_use]
            pub fn into_loan(self) -> Option<ReadLoan<'a>> {
                self.loan
            }

            /// Drops the loan, offering it once to `return_slot` and recording a serviceable return
            /// debt via `defer_return_slot` on retryable refusal, and keeps the reason.
            pub fn abandon(self) -> UStatus {
                *self.status
            }
        }

        impl fmt::Display for $name<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(
                    f,
                    concat!($what, " refused with {} ({})"),
                    self.status,
                    if self.loan.is_some() {
                        "the loan is still held"
                    } else {
                        "token spent"
                    }
                )
            }
        }
    };
}

loan_error!(
    /// A refused [`ReadLoan::return_loan`], with any retained loan.
    LoanReturnError,
    "loan return"
);

loan_error!(
    /// A refused [`ReadLoan::try_adopt`], with any retained loan.
    LoanAdoptError,
    "loan adoption"
);

/// A failed [`forward_loan`](super::forward_loan) or [`forward_loan_into`](super::forward_loan_into).
///
/// While it holds the source loan, nothing was published. Without the loan, the source was
/// returned or its token was consumed; [`ForwardError::exposure`] then says whether a receiver
/// may have seen the frame.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the error may hold the source loan: take it back with into_loan, or call abandon"]
pub struct ForwardError<'a> {
    // Boxed, so that the common `Ok` stays small.
    refused: Box<CommitError>,
    loan: Option<ReadLoan<'a>>,
}

impl<'a> ForwardError<'a> {
    pub(super) fn holding(status: UStatus, loan: ReadLoan<'a>) -> Self {
        ForwardError {
            refused: Box::new(CommitError::not_exposed(status)),
            loan: Some(loan),
        }
    }

    pub(super) fn after_return(refused: CommitError) -> Self {
        ForwardError {
            refused: Box::new(refused),
            loan: None,
        }
    }

    /// Why forwarding failed.
    #[must_use = "borrows the reason"]
    pub fn status(&self) -> &UStatus {
        &self.refused.status
    }

    /// Whether a receiver of the target may have seen the frame.
    pub fn exposure(&self) -> Exposure {
        self.refused.exposure
    }

    /// Takes the source loan back, if it is still held.
    #[must_use]
    pub fn into_loan(self) -> Option<ReadLoan<'a>> {
        self.loan
    }

    /// Drops a source loan that is still held, offering it once to `return_slot` and recording a
    /// serviceable return debt via `defer_return_slot` on retryable refusal, and keeps the reason.
    pub fn abandon(self) -> CommitError {
        *self.refused
    }
}

impl fmt::Display for ForwardError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = if self.loan.is_some() {
            "the source loan is still held"
        } else {
            "the source loan is no longer held"
        };
        write!(f, "forward failed, {held}: {}", self.refused)
    }
}

/// A failed [`forward_route`](super::forward_route).
///
/// Separates a receive refusal on the source route from a post-receive forwarding refusal that may
/// still hold the source [`ReadLoan`].
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the error may hold the source loan: inspect it or call abandon"]
pub enum RouteForwardError<'a> {
    /// Receiving a loan from the source route failed before any frame was dequeued.
    Receive(UStatus),
    /// Forwarding the received loan failed.
    Forward(ForwardError<'a>),
}

impl<'a> RouteForwardError<'a> {
    /// Why forwarding failed. A malformed `OK` receive status fails closed to `INTERNAL`.
    #[must_use = "borrows the reason"]
    pub fn status(&self) -> &UStatus {
        match self {
            RouteForwardError::Receive(status) => {
                if status.is_ok() {
                    &INTERNAL_REFUSAL
                } else {
                    status
                }
            }
            RouteForwardError::Forward(error) => error.status(),
        }
    }

    /// Whether a receiver of the target may have seen the frame.
    pub fn exposure(&self) -> Exposure {
        match self {
            RouteForwardError::Receive(_) => Exposure::NotExposed,
            RouteForwardError::Forward(error) => error.exposure(),
        }
    }

    /// Takes the source loan back, if forwarding failed while holding it.
    #[must_use]
    pub fn into_loan(self) -> Option<ReadLoan<'a>> {
        match self {
            RouteForwardError::Receive(_) => None,
            RouteForwardError::Forward(error) => error.into_loan(),
        }
    }

    /// Drops any held source loan (returning it or recording a deferred return debt) and keeps the
    /// reason and exposure.
    pub fn abandon(self) -> CommitError {
        match self {
            RouteForwardError::Receive(status) => CommitError::not_exposed(status),
            RouteForwardError::Forward(error) => error.abandon(),
        }
    }
}

impl fmt::Display for RouteForwardError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteForwardError::Receive(status) => write!(
                f,
                "route forward receive failed: {}",
                status.as_refusal_display()
            ),
            RouteForwardError::Forward(error) => fmt::Display::fmt(error, f),
        }
    }
}
