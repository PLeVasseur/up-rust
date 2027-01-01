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
use crate::status::{INTERNAL_REFUSAL, UNCERTAIN_REFUSAL, UStatus};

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
    /// Actionable refusal status explaining why the transport refused.
    ///
    /// Fails closed to non-retryable [`UCode::Unknown`] whenever exposure is
    /// [`Exposure::Uncertain`], so callers checking `err.status().code().is_retryable()`
    /// cannot treat an uncertain handoff as safely retryable. Use
    /// [`Self::raw_status_for_diagnostics`] only for logging or telemetry.
    #[must_use = "inspect the refusal status"]
    pub fn status(&self) -> &UStatus {
        self.cause.status()
    }
    /// Raw refusal status reported by the transport before exposure masking.
    ///
    /// # Warning
    ///
    /// For logging, telemetry, and diagnostics **only**. Never use this status
    /// for retry or resubmission decisions: under [`Exposure::Uncertain`], the
    /// raw transport status may carry a retryable code (such as `UNAVAILABLE`)
    /// even though a receiver may already have observed the frame.
    #[must_use = "for logging and telemetry only; never use for retry decisions"]
    pub fn raw_status_for_diagnostics(&self) -> &UStatus {
        self.cause.raw_status_for_diagnostics()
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
        match self.exposure() {
            Exposure::NotExposed => write!(
                f,
                "owned commit refused with {}: {}, the frame is returned",
                self.raw_status_for_diagnostics(),
                self.exposure()
            ),
            Exposure::Uncertain => write!(
                f,
                "owned commit refused with {} (diagnostic cause: {}): {}, the frame is returned",
                self.status(),
                self.raw_status_for_diagnostics(),
                self.exposure()
            ),
        }
    }
}

/// A refused classic send, loan commit, or asynchronous owned handoff.
///
/// `exposure` says whether sending the message again could deliver it twice.
/// Whenever exposure is [`Exposure::Uncertain`], [`Self::status`] and
/// [`Self::into_parts`] fail closed to non-retryable [`UCode::Unknown`] so
/// ordinary status-based retry checks never resend possibly-observed frames.
/// Raw transport detail remains available strictly for diagnostics through
/// [`Self::raw_status_for_diagnostics`], [`fmt::Display`], and
/// [`std::error::Error::source`].
///
/// Bare statuses and refusal codes never implicitly construct a `CommitError`:
///
/// ```compile_fail,E0277
/// fn discard(
///     refusal: up_rust::LeaseError<up_rust::up_core::lease::TxReservation>,
/// ) -> up_rust::CommitError {
///     refusal.into()
/// }
/// ```
/// ```compile_fail,E0277
/// fn lift_status(status: up_rust::UStatus) -> Result<(), up_rust::CommitError> {
///     Err(status)?;
///     Ok(())
/// }
/// ```
/// ```compile_fail,E0277
/// fn lift_refusal(code: up_rust::RefusalCode) -> Result<(), up_rust::CommitError> {
///     Err(code)?;
///     Ok(())
/// }
/// ```
/// ```compile_fail,E0451
/// let _=up_rust::CommitError { status: up_rust::UStatus::ok(), exposure:up_rust::Exposure::NotExposed };
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Actionable refusal status explaining why the transport refused.
    ///
    /// Fails closed to non-retryable [`UCode::Unknown`] whenever exposure is
    /// [`Exposure::Uncertain`], so callers checking `err.status().code().is_retryable()`
    /// cannot treat an uncertain handoff as safely retryable. Use
    /// [`Self::raw_status_for_diagnostics`] only for logging or telemetry.
    #[must_use = "inspect the refusal status"]
    pub fn status(&self) -> &UStatus {
        match self.exposure {
            Exposure::NotExposed => &self.status,
            Exposure::Uncertain => &UNCERTAIN_REFUSAL,
        }
    }
    /// Raw refusal status reported by the transport before exposure masking.
    ///
    /// # Warning
    ///
    /// For logging, telemetry, and diagnostics **only**. Never use this status
    /// for retry or resubmission decisions: under [`Exposure::Uncertain`], the
    /// raw transport status may carry a retryable code (such as `UNAVAILABLE`)
    /// even though a receiver may already have observed the frame.
    #[must_use = "for logging and telemetry only; never use for retry decisions"]
    pub fn raw_status_for_diagnostics(&self) -> &UStatus {
        &self.status
    }
    /// Whether a receiver may have seen the message.
    pub fn exposure(&self) -> Exposure {
        self.exposure
    }
    /// Consumes this refusal, returning the actionable status and preserving [`Exposure`].
    ///
    /// Fails closed to non-retryable [`UCode::Unknown`] whenever exposure is
    /// [`Exposure::Uncertain`], matching [`Self::status`]. To inspect the raw
    /// underlying transport cause for logging or telemetry, call
    /// [`Self::raw_status_for_diagnostics`] before decomposing.
    pub fn into_parts(self) -> (UStatus, Exposure) {
        match self.exposure {
            Exposure::NotExposed => (self.status, Exposure::NotExposed),
            Exposure::Uncertain => (UNCERTAIN_REFUSAL.clone(), Exposure::Uncertain),
        }
    }
    pub(super) fn mark_uncertain(&mut self) {
        self.exposure = Exposure::Uncertain;
    }
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.exposure {
            Exposure::NotExposed => {
                write!(f, "commit refused with {}: {}", self.status, self.exposure)
            }
            Exposure::Uncertain => write!(
                f,
                "commit refused with {} (diagnostic cause: {}): {}",
                self.status(),
                self.status,
                self.exposure
            ),
        }
    }
}

/// Exposes the raw underlying transport [`UStatus`] in `source()` strictly for
/// diagnostic error chains and logging.
///
/// Never downcast [`std::error::Error::source`] to drive retry or resubmission
/// decisions; inspect [`CommitError::status`] and [`CommitError::exposure`] instead.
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

/// A refused [`ReadLoan::return_loan`], with any retained loan.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the error may hold a loan: inspect it or call abandon"]
pub struct LoanReturnError<'a> {
    status: Box<UStatus>,
    loan: Option<ReadLoan<'a>>,
}

impl<'a> LoanReturnError<'a> {
    pub(super) fn new(status: UStatus, loan: ReadLoan<'a>) -> Self {
        LoanReturnError {
            status: Box::new(status.for_refusal()),
            loan: Some(loan),
        }
    }

    pub(super) fn spent(status: UStatus) -> Self {
        LoanReturnError {
            status: Box::new(status.for_refusal()),
            loan: None,
        }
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

impl fmt::Display for LoanReturnError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "loan return refused with {} ({})",
            self.status,
            if self.loan.is_some() {
                "the loan is still held"
            } else {
                "token spent"
            }
        )
    }
}

/// A refused [`ReadLoan::try_adopt`], with any retained loan.
///
/// When the token is spent (`into_loan()` is `None`), publication is uncertain:
/// [`Self::status`] and [`Self::abandon`] fail closed to non-retryable
/// [`UCode::Unknown`], while [`Self::raw_status_for_diagnostics`] and
/// [`fmt::Display`] retain the underlying transport cause for diagnostics.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the error may hold a loan: inspect it or call abandon"]
pub struct LoanAdoptError<'a> {
    status: Box<UStatus>,
    loan: Option<ReadLoan<'a>>,
}

impl<'a> LoanAdoptError<'a> {
    pub(super) fn new(status: UStatus, loan: ReadLoan<'a>) -> Self {
        LoanAdoptError {
            status: Box::new(status.for_refusal()),
            loan: Some(loan),
        }
    }

    pub(super) fn spent(status: UStatus) -> Self {
        LoanAdoptError {
            status: Box::new(status.for_refusal()),
            loan: None,
        }
    }

    /// Actionable refusal status explaining why adoption failed.
    ///
    /// Fails closed to non-retryable [`UCode::Unknown`] when custody was lost
    /// (token spent, uncertain publication). Use
    /// [`Self::raw_status_for_diagnostics`] only for logging or telemetry.
    #[must_use = "borrows the reason"]
    pub fn status(&self) -> &UStatus {
        if self.loan.is_some() {
            &self.status
        } else {
            &UNCERTAIN_REFUSAL
        }
    }

    /// Raw refusal status reported by the transport before exposure masking.
    ///
    /// # Warning
    ///
    /// For logging, telemetry, and diagnostics **only**. Never use this status
    /// for retry or resubmission decisions when the token is spent.
    #[must_use = "for logging and telemetry only; never use for retry decisions"]
    pub fn raw_status_for_diagnostics(&self) -> &UStatus {
        &self.status
    }

    /// Recovers only a confirmed live loan. A spent token is never retried.
    #[must_use]
    pub fn into_loan(self) -> Option<ReadLoan<'a>> {
        self.loan
    }

    /// Drops any retained loan, offering it once to `return_slot` and recording a serviceable
    /// return debt via `defer_return_slot` on retryable refusal, and returns the actionable status
    /// (masked to non-retryable [`UCode::Unknown`] when the token was spent).
    pub fn abandon(self) -> UStatus {
        if self.loan.is_some() {
            *self.status
        } else {
            UNCERTAIN_REFUSAL.clone()
        }
    }
}

impl fmt::Display for LoanAdoptError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.loan.is_some() {
            write!(
                f,
                "loan adoption refused with {} (the loan is still held)",
                self.status
            )
        } else {
            write!(
                f,
                "loan adoption refused with {} (diagnostic cause: {}) (token spent)",
                self.status(),
                self.status
            )
        }
    }
}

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

    /// Actionable refusal status explaining why forwarding failed.
    ///
    /// Fails closed to non-retryable [`UCode::Unknown`] whenever exposure is
    /// [`Exposure::Uncertain`]. Use [`Self::raw_status_for_diagnostics`] only
    /// for logging or telemetry.
    #[must_use = "borrows the reason"]
    pub fn status(&self) -> &UStatus {
        self.refused.status()
    }

    /// Raw refusal status reported by the transport before exposure masking.
    ///
    /// # Warning
    ///
    /// For logging, telemetry, and diagnostics **only**. Never use this status
    /// for retry or resubmission decisions under [`Exposure::Uncertain`].
    #[must_use = "for logging and telemetry only; never use for retry decisions"]
    pub fn raw_status_for_diagnostics(&self) -> &UStatus {
        self.refused.raw_status_for_diagnostics()
    }

    /// Whether a receiver of the target may have seen the frame.
    pub fn exposure(&self) -> Exposure {
        self.refused.exposure()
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
    /// Actionable refusal status explaining why forwarding failed.
    ///
    /// A malformed `OK` receive status fails closed to `INTERNAL`, and an
    /// uncertain forwarding refusal fails closed to non-retryable
    /// [`UCode::Unknown`]. Use [`Self::raw_status_for_diagnostics`] only for
    /// logging or telemetry.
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

    /// Raw refusal status before exposure masking.
    ///
    /// A malformed `OK` receive status still fails closed to `INTERNAL`.
    ///
    /// # Warning
    ///
    /// For logging, telemetry, and diagnostics **only**. Never use this status
    /// for retry or resubmission decisions under [`Exposure::Uncertain`].
    #[must_use = "for logging and telemetry only; never use for retry decisions"]
    pub fn raw_status_for_diagnostics(&self) -> &UStatus {
        match self {
            RouteForwardError::Receive(status) => {
                if status.is_ok() {
                    &INTERNAL_REFUSAL
                } else {
                    status
                }
            }
            RouteForwardError::Forward(error) => error.raw_status_for_diagnostics(),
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

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll, Waker};

    use up_core::{UUID, UUri};

    use super::*;
    use crate::transport::classic::SendFuture;

    const RETRYABLE_CODES: [UCode; 4] = [
        UCode::Unavailable,
        UCode::ResourceExhausted,
        UCode::DeadlineExceeded,
        UCode::Aborted,
    ];

    fn sample_frame() -> OwnedFrame {
        let topic: UUri = "/1/1/1/8001".parse().expect("valid test uri");
        let id = UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0001);
        let attrs = UAttributes::publish(id, topic).expect("valid publish attributes");
        OwnedFrame::from_parts(attrs, None).expect("valid frame without payload")
    }

    fn poll_ready<F: Future + Unpin>(mut fut: F) -> F::Output {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match Pin::new(&mut fut).poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("expected test future to complete in one poll"),
        }
    }

    #[test]
    fn uncertain_status_projections_mask_all_retryable_codes() {
        for code in RETRYABLE_CODES {
            let raw = UStatus::fail(code, "transient fault");
            assert!(raw.code().is_retryable());

            // CommitError: Uncertain masks status() and into_parts().0, keeps diagnostics.
            let uncertain_commit = CommitError::refused(raw.clone(), Exposure::Uncertain);
            assert_eq!(uncertain_commit.exposure(), Exposure::Uncertain);
            assert_eq!(
                uncertain_commit.status().canonical_code(),
                Some(UCode::Unknown)
            );
            assert!(!uncertain_commit.status().code().is_retryable());
            assert_eq!(uncertain_commit.raw_status_for_diagnostics(), &raw);
            assert_eq!(
                uncertain_commit
                    .source()
                    .and_then(|s| s.downcast_ref::<UStatus>()),
                Some(&raw)
            );
            let display = uncertain_commit.to_string();
            assert!(display.contains("UNKNOWN"));
            assert!(display.contains("diagnostic cause:"));
            assert!(display.contains(code.as_str()));
            assert_eq!(
                uncertain_commit.clone().into_parts(),
                (UStatus::from_code(UCode::Unknown), Exposure::Uncertain)
            );

            // CommitError: NotExposed preserves retryable status.
            let safe_commit = CommitError::not_exposed(raw.clone());
            assert_eq!(safe_commit.exposure(), Exposure::NotExposed);
            assert_eq!(safe_commit.status(), &raw);
            assert!(safe_commit.status().code().is_retryable());
            assert_eq!(safe_commit.raw_status_for_diagnostics(), &raw);
            assert_eq!(
                safe_commit.clone().into_parts(),
                (raw.clone(), Exposure::NotExposed)
            );

            // OwnedSendError: Uncertain masks, NotExposed preserves.
            let uncertain_owned =
                OwnedSendError::new(raw.clone(), Exposure::Uncertain, sample_frame());
            assert_eq!(uncertain_owned.exposure(), Exposure::Uncertain);
            assert_eq!(
                uncertain_owned.status().canonical_code(),
                Some(UCode::Unknown)
            );
            assert!(!uncertain_owned.status().code().is_retryable());
            assert_eq!(uncertain_owned.raw_status_for_diagnostics(), &raw);
            let owned_display = uncertain_owned.to_string();
            assert!(owned_display.contains("UNKNOWN"));
            assert!(owned_display.contains("diagnostic cause:"));
            assert!(owned_display.contains(code.as_str()));
            let (decomposed, _frame) = uncertain_owned.into_parts();
            assert_eq!(decomposed.exposure(), Exposure::Uncertain);
            assert_eq!(decomposed.status().canonical_code(), Some(UCode::Unknown));
            assert_eq!(decomposed.raw_status_for_diagnostics(), &raw);

            let safe_owned = OwnedSendError::not_exposed(raw.clone(), sample_frame());
            assert_eq!(safe_owned.exposure(), Exposure::NotExposed);
            assert_eq!(safe_owned.status(), &raw);
            assert!(safe_owned.status().code().is_retryable());
            assert_eq!(safe_owned.raw_status_for_diagnostics(), &raw);

            // ForwardError & RouteForwardError: Uncertain masks, NotExposed preserves.
            let uncertain_fwd = ForwardError::after_return(uncertain_commit.clone());
            assert_eq!(uncertain_fwd.exposure(), Exposure::Uncertain);
            assert_eq!(
                uncertain_fwd.status().canonical_code(),
                Some(UCode::Unknown)
            );
            assert!(!uncertain_fwd.status().code().is_retryable());
            assert_eq!(uncertain_fwd.raw_status_for_diagnostics(), &raw);
            let route_uncertain = RouteForwardError::Forward(uncertain_fwd);
            assert_eq!(route_uncertain.exposure(), Exposure::Uncertain);
            assert_eq!(
                route_uncertain.status().canonical_code(),
                Some(UCode::Unknown)
            );
            assert!(!route_uncertain.status().code().is_retryable());
            assert_eq!(route_uncertain.raw_status_for_diagnostics(), &raw);
            let abandoned = route_uncertain.abandon();
            assert_eq!(abandoned.exposure(), Exposure::Uncertain);
            assert_eq!(abandoned.status().canonical_code(), Some(UCode::Unknown));
            assert_eq!(abandoned.raw_status_for_diagnostics(), &raw);

            let safe_fwd = ForwardError::after_return(safe_commit);
            assert_eq!(safe_fwd.exposure(), Exposure::NotExposed);
            assert_eq!(safe_fwd.status(), &raw);
            assert!(safe_fwd.status().code().is_retryable());
            let route_safe = RouteForwardError::Forward(safe_fwd);
            assert_eq!(route_safe.exposure(), Exposure::NotExposed);
            assert_eq!(route_safe.status(), &raw);
            assert!(route_safe.status().code().is_retryable());

            let route_rx = RouteForwardError::Receive(raw.clone());
            assert_eq!(route_rx.exposure(), Exposure::NotExposed);
            assert_eq!(route_rx.status(), &raw);
            assert!(route_rx.status().code().is_retryable());
            assert_eq!(route_rx.raw_status_for_diagnostics(), &raw);

            // LoanAdoptError spent (uncertain publication) masks status() and abandon().
            let spent_adopt = LoanAdoptError::spent(raw.clone());
            assert_eq!(spent_adopt.status().canonical_code(), Some(UCode::Unknown));
            assert!(!spent_adopt.status().code().is_retryable());
            assert_eq!(spent_adopt.raw_status_for_diagnostics(), &raw);
            assert!(spent_adopt.to_string().contains("diagnostic cause:"));
            let abandoned_adopt = spent_adopt.abandon();
            assert_eq!(abandoned_adopt.canonical_code(), Some(UCode::Unknown));
            assert!(!abandoned_adopt.code().is_retryable());
        }
    }

    #[test]
    fn late_witness_upgrade_in_send_future_masks_retryable_codes() {
        struct FlipOnDrop(Arc<AtomicBool>);
        impl Drop for FlipOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        for code in RETRYABLE_CODES {
            let raw = UStatus::fail(code, "post-handoff fault");

            // Case 1: Witness already flipped before inner future returns NotExposed.
            let exposed = Arc::new(AtomicBool::new(true));
            let raw_clone = raw.clone();
            let mut fut = SendFuture::new(
                Box::pin(async move { Err(CommitError::not_exposed(raw_clone)) }),
                exposed,
            );
            let err = poll_ready(&mut fut).expect_err("expected refusal");
            assert_eq!(err.exposure(), Exposure::Uncertain);
            assert_eq!(err.status().canonical_code(), Some(UCode::Unknown));
            assert!(!err.status().code().is_retryable());
            assert_eq!(err.raw_status_for_diagnostics(), &raw);
            // Re-polling the completed SendFuture stays masked.
            let err2 = poll_ready(&mut fut).expect_err("expected cached refusal");
            assert_eq!(err2.exposure(), Exposure::Uncertain);
            assert_eq!(err2.status().canonical_code(), Some(UCode::Unknown));
            assert!(!err2.status().code().is_retryable());
            assert_eq!(err2.raw_status_for_diagnostics(), &raw);

            // Case 2: Witness flips only during drop of the inner future (`self.inner = None`).
            let exposed_drop = Arc::new(AtomicBool::new(false));
            let flip = FlipOnDrop(Arc::clone(&exposed_drop));
            let raw_drop = raw.clone();
            let fut_drop = SendFuture::new(
                Box::pin(async move {
                    let _flip = flip;
                    Err(CommitError::not_exposed(raw_drop))
                }),
                exposed_drop,
            );
            let err_drop = poll_ready(fut_drop).expect_err("expected drop-upgraded refusal");
            assert_eq!(err_drop.exposure(), Exposure::Uncertain);
            assert_eq!(err_drop.status().canonical_code(), Some(UCode::Unknown));
            assert!(!err_drop.status().code().is_retryable());
            assert_eq!(err_drop.raw_status_for_diagnostics(), &raw);

            // Control: Witness remains false -> NotExposed preserves retryable status.
            let clean = Arc::new(AtomicBool::new(false));
            let raw_clean = raw.clone();
            let fut_clean = SendFuture::new(
                Box::pin(async move { Err(CommitError::not_exposed(raw_clean)) }),
                clean,
            );
            let err_clean = poll_ready(fut_clean).expect_err("expected pre-handoff refusal");
            assert_eq!(err_clean.exposure(), Exposure::NotExposed);
            assert_eq!(err_clean.status(), &raw);
            assert!(err_clean.status().code().is_retryable());
            assert_eq!(err_clean.raw_status_for_diagnostics(), &raw);
        }
    }
}
