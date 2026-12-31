// SPDX-License-Identifier: Apache-2.0
//! The three synchronous transport cores. They are flat siblings: none extends
//! another, and a transport implements the ones it supports.
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Transport.Core`
//! - **Proof bridge:** `UpCoreTransport.Generic`, `UpCoreTransport.Invariant`,
//!   `UpCoreTransport.NonVacuity`, `UpCoreTransport.Refine`
//! - **Bare-metal ELF probes:** `elf:audit_transports`, `elf:audit_split_tx_rx`,
//!   `elf:audit_standard_ref_tx`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, non-blocking,
//!   linear custody refusals, fail-closed `OK -> INTERNAL` error normalization.
//!
//! | Trait | Send | Receive |
//! |---|---|---|
//! | [`UTransportCore`] | Copy the payload in. | Copy the frame out. |
//! | [`UOwnedTransportCore`] | Reserve, then hand the frame off. | Copy the frame out. |
//! | [`UZeroCopyTransportCore`] | Reserve with the metadata, fill the slot in place, commit. | Loan the slot, read it in place, return it. |
//!
//! No method blocks, allocates or panics. [`TxReservation`] and [`RxLease`] name
//! slots, and any crate can implement the traits because it can issue them. The
//! traits have no associated types, so an adapter can hold any transport.
//!
//! [`write_at`], [`publish_copy`] and [`deliver_copy`] work on every zero-copy
//! transport:
//!
//! ```
//! use up_core::frame::{AdmissionPath, TransportOrigin};
//! use up_core::profiles::{CompactBus, CompactFrame};
//! use up_core::transport::{deliver_copy, publish_copy, RxCopy};
//! use up_core::{
//!     EncodingId, RouteDirection, RouteSetup, TopicAddress, UAttributesRef, UStatusCode, UUri,
//!     UZeroCopyTransportCore, WireFormatId, UUID,
//! };
//!
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "/10AB/1/1/8001".parse()?;
//! let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
//! header.encoding = Some(EncodingId(1));
//! let frame = CompactFrame::for_len(&header, Some(5), WireFormatId(0))?;
//!
//! let mut bus = CompactBus::<2, 64>::new(TransportOrigin(1));
//! let (path, both) = (AdmissionPath::SnapshotUntrustedWriter, RouteDirection::Bidirectional);
//! let setup = RouteSetup::new(path, both, 8, 64)?;
//! let route = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &frame, setup)?;
//! assert_eq!(publish_copy(&mut bus, route, &frame, Some(b"hello")), Ok(()));
//!
//! let (mut received, mut payload) = (CompactFrame::describe(&header, Some(b"hello"), WireFormatId(0))?, [0; 64]);
//! let mark = UZeroCopyTransportCore::loan_drain_mark(&bus);
//! let copied = deliver_copy(&mut bus, route, mark, &mut received, &mut payload);
//! assert_eq!(copied, Ok(RxCopy::Frame { payload_len: Some(5) }));
//! assert_eq!(&payload[..5], b"hello");
//! let copied = deliver_copy(&mut bus, route, mark, &mut received, &mut payload);
//! assert_eq!(copied, Ok(RxCopy::Empty));
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::diag::{FaultCode, DOMAIN_TRANSPORT};
use crate::frame::{
    AdmissionPath, BidiRoute, DrainMark, FrameMeta, FrameMetaRef, RouteHandle, RouteSetup, RxRoute,
    TxRoute,
};
use crate::lease::{RxLease, TxReservation};
use crate::status::{FaultClass, NonZeroStatusCode, UCode, UStatusCode};

/// Whether receivers may have seen a frame whose send failed.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum Exposure {
    /// No receiver can see the frame, so sending it again is safe.
    NotExposed,
    /// A receiver may have seen the frame. Sending it again may duplicate it.
    Uncertain,
}

/// A settled send or commit refusal with no remaining reservation custody.
///
/// Retains both the nonzero [`UStatusCode`] and whether receivers may have
/// seen the frame ([`Exposure`]). Implements [`core::error::Error`] without
/// any lossy conversion into [`crate::UStatus`].
#[must_use = "handle the settled commit refusal"]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct SettledCommitError {
    status: NonZeroStatusCode,
    exposure: Exposure,
}

impl SettledCommitError {
    /// Reject success. Preserve every nonzero signed status and exposure.
    #[must_use]
    pub const fn new(code: UStatusCode, exposure: Exposure) -> Option<Self> {
        match code.to_nonzero() {
            Some(status) => Some(Self { status, exposure }),
            None => None,
        }
    }

    /// Construct directly from a proven-nonzero status and exposure.
    #[must_use = "handle the settled commit refusal"]
    pub const fn from_nonzero(status: NonZeroStatusCode, exposure: Exposure) -> Self {
        Self { status, exposure }
    }

    /// Build a settled pre-exposure refusal, failing closed to [`UCode::Internal`]
    /// when `code` is [`UCode::Ok`].
    #[must_use = "handle the settled pre-exposure refusal"]
    pub const fn not_exposed(code: UStatusCode) -> Self {
        Self {
            status: NonZeroStatusCode::from_status_or_internal(code),
            exposure: Exposure::NotExposed,
        }
    }

    /// The nonzero status reported by the transport.
    pub const fn status(self) -> UStatusCode {
        self.status.as_status_code()
    }

    /// The open non-success status reported by the transport.
    pub const fn nonzero_status(self) -> NonZeroStatusCode {
        self.status
    }

    /// Whether a receiver may have seen the frame.
    pub const fn exposure(self) -> Exposure {
        self.exposure
    }

    /// True ONLY when the status is retryable AND no receiver could have seen the frame.
    ///
    /// Prevents accidental duplicate actuation after [`Exposure::Uncertain`].
    #[must_use]
    pub const fn is_safe_to_retry(self) -> bool {
        matches!(self.exposure, Exposure::NotExposed) && self.status.is_retryable()
    }

    /// Actionable [`FaultClass`], escalating [`Exposure::Uncertain`] to
    /// [`FaultClass::Integrity`] regardless of the underlying status code.
    pub const fn fault_class(self) -> FaultClass {
        match self.exposure {
            Exposure::Uncertain => FaultClass::Integrity,
            Exposure::NotExposed => self.status.fault_class(),
        }
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_TRANSPORT`] (`detail 0x01` not exposed,
    /// `0x02` uncertain). Latches [`FaultCode::FLAG_EXPOSURE_UNCERTAIN`] and escalates
    /// to [`FaultCode::FLAG_INTEGRITY`] (clearing retryable) when exposure is uncertain.
    pub const fn fault_code(self) -> FaultCode {
        let (detail, flags) = match self.exposure {
            Exposure::NotExposed => (0x01, self.status.fault_class().flags()),
            Exposure::Uncertain => (
                0x02,
                FaultCode::FLAG_INTEGRITY | FaultCode::FLAG_EXPOSURE_UNCERTAIN,
            ),
        };
        let ucode = match self.status.canonical_code() {
            Some(code) => code.to_i32() as u8,
            None => FaultCode::NON_CANONICAL_UCODE,
        };
        FaultCode::pack(DOMAIN_TRANSPORT, detail, ucode, flags)
    }
}

/// Refusal of a publication or cancellation. Only a pre-transition refusal
/// by a foreign issuer returns a reservation. Local commits are final.
///
/// Move-only live-custody carrier (`!Copy`, `!Clone`, `!Error`): convert via
/// [`Self::into_settled`] once no reservation remains, or recover custody with
/// [`Self::into_parts`] / [`Self::into_reservation`].
#[must_use = "recover a foreign reservation at its issuer"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct CommitRefused {
    status: UStatusCode,
    exposure: Exposure,
    reservation: Option<TxReservation>,
}

impl CommitRefused {
    /// Reject an unrecognized writer before any effect. Preserve a foreign
    /// reservation for its issuer. A stale local name confers no custody.
    #[must_use = "recover a foreign reservation"]
    pub const fn rejected(issuer: crate::frame::TransportOrigin, tx: TxReservation) -> Self {
        Self {
            status: UStatusCode::from_code(UCode::FailedPrecondition),
            exposure: Exposure::NotExposed,
            reservation: if tx.origin().0 != issuer.0 {
                Some(tx)
            } else {
                None
            },
        }
    }

    /// Recover the original foreign reservation. Never retry a spent commit.
    #[must_use]
    pub fn into_reservation(self) -> Option<TxReservation> {
        self.reservation
    }

    /// Decompose into status, exposure, and any returned foreign reservation.
    #[must_use = "recover any returned reservation"]
    pub fn into_parts(self) -> (UStatusCode, Exposure, Option<TxReservation>) {
        (self.status, self.exposure, self.reservation)
    }

    /// Convert into [`SettledCommitError`] only when no reservation remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact when a foreign reservation is still held.
    #[must_use = "recover any held reservation on Err"]
    pub fn into_settled(self) -> Result<SettledCommitError, Self> {
        match self.reservation {
            None => Ok(SettledCommitError {
                status: NonZeroStatusCode::from_status_or_internal(self.status),
                exposure: self.exposure,
            }),
            Some(_) => Err(self),
        }
    }

    /// Reject success. Preserve every nonzero signed status exactly.
    #[must_use]
    pub const fn new(code: UStatusCode, exposure: Exposure) -> Option<Self> {
        if code.is_ok() {
            None
        } else {
            Some(Self {
                status: code,
                exposure,
                reservation: None,
            })
        }
    }

    /// Whether a foreign reservation is still attached to this refusal.
    #[must_use]
    pub const fn has_reservation(&self) -> bool {
        self.reservation.is_some()
    }

    /// The nonzero status reported by the transport.
    ///
    /// Borrows the status without settling custody; use [`Self::into_settled`]
    /// before discarding `self`.
    pub const fn status(&self) -> UStatusCode {
        self.status
    }

    /// Whether a receiver may have seen the frame.
    pub const fn exposure(&self) -> Exposure {
        self.exposure
    }

    /// Build a pre-exposure refusal, failing closed to [`UCode::Internal`]
    /// when `code` is [`UCode::Ok`].
    ///
    /// Use this constructor in transport backends and adapters when a commit
    /// or send fails before any receiver could observe the frame. Every
    /// nonzero signed status is preserved verbatim, while a malformed `OK`
    /// error channel fails closed instead of inventing success.
    ///
    /// ```
    /// use up_core::transport::{CommitRefused, Exposure};
    /// use up_core::{UCode, UStatusCode};
    ///
    /// let refused = CommitRefused::not_exposed(UCode::Unavailable.into());
    /// assert_eq!(refused.status(), UStatusCode::from_code(UCode::Unavailable));
    /// assert_eq!(refused.exposure(), Exposure::NotExposed);
    ///
    /// let bad_ok = CommitRefused::not_exposed(UCode::Ok.into());
    /// assert_eq!(bad_ok.status(), UStatusCode::from_code(UCode::Internal));
    /// assert_eq!(bad_ok.exposure(), Exposure::NotExposed);
    /// ```
    #[must_use = "return or handle the pre-exposure refusal"]
    pub const fn not_exposed(code: UStatusCode) -> Self {
        match Self::new(code, Exposure::NotExposed) {
            Some(error) => error,
            None => Self {
                status: UStatusCode::from_code(UCode::Internal),
                exposure: Exposure::NotExposed,
                reservation: None,
            },
        }
    }
}

/// A failed return. A foreign loan still belongs to the caller.
#[must_use = "return a foreign loan to its issuer"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct ReturnRefused {
    status: UStatusCode,
    loan: Option<RxLease>,
}

impl ReturnRefused {
    /// Reject a foreign or stale name before any ledger change.
    #[must_use = "recover a foreign loan"]
    pub const fn rejected(issuer: crate::frame::TransportOrigin, loan: RxLease) -> Self {
        Self {
            status: UStatusCode::from_code(UCode::FailedPrecondition),
            loan: if loan.origin().0 != issuer.0 {
                Some(loan)
            } else {
                None
            },
        }
    }

    /// Report a final release failure after the backend took custody.
    #[must_use = "report final failure"]
    pub const fn consumed(status: UStatusCode) -> Self {
        Self {
            status: CommitRefused::not_exposed(status).status,
            loan: None,
        }
    }

    /// Whether a foreign loan is still attached to this refusal.
    #[must_use]
    pub const fn has_loan(&self) -> bool {
        self.loan.is_some()
    }

    /// The nonzero refusal code.
    ///
    /// Borrows the status without settling custody; use [`Self::into_settled`]
    /// before discarding `self`.
    pub const fn status(&self) -> UStatusCode {
        self.status
    }

    /// Recover a foreign loan. Never retry an uncertain release.
    #[must_use]
    pub fn into_loan(self) -> Option<RxLease> {
        self.loan
    }

    /// Decompose into the refusal status and any returned foreign loan.
    #[must_use = "recover any returned loan"]
    pub fn into_parts(self) -> (UStatusCode, Option<RxLease>) {
        (self.status, self.loan)
    }

    /// Return the nonzero status only when no loan remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact when a foreign loan is still held.
    #[must_use = "recover any held loan on Err"]
    pub fn into_settled(self) -> Result<UStatusCode, Self> {
        match self.loan {
            None => Ok(self.status),
            Some(_) => Err(self),
        }
    }
}

/// Why an owned handoff was refused.
#[must_use = "abort or retry the returned reservation"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct HandoffRefused {
    status: UStatusCode,
    exposure: Exposure,
    reservation: Option<TxReservation>,
}

impl HandoffRefused {
    /// A live pre-fill reservation proves that no exposure occurred.
    ///
    /// # Errors
    ///
    /// Returns the original reservation (including absence) on success status
    /// or when a live reservation is paired with uncertain exposure.
    pub fn new(
        code: UStatusCode,
        exposure: Exposure,
        reservation: Option<TxReservation>,
    ) -> Result<Self, Option<TxReservation>> {
        if code.is_ok() {
            return Err(reservation);
        }
        if let Exposure::Uncertain = exposure {
            if reservation.is_some() {
                return Err(reservation);
            }
        }
        Ok(Self {
            status: code,
            exposure,
            reservation,
        })
    }

    /// Whether a live reservation is still attached to this refusal.
    #[must_use]
    pub const fn has_reservation(&self) -> bool {
        self.reservation.is_some()
    }

    /// The nonzero status reported by the transport.
    ///
    /// Borrows the status without settling custody; use [`Self::into_settled`]
    /// before discarding `self`.
    pub const fn status(&self) -> UStatusCode {
        self.status
    }

    /// Whether a receiver may have seen the frame.
    pub const fn exposure(&self) -> Exposure {
        self.exposure
    }

    /// Recover the unchanged reservation to retry or abort. A spent ticket
    /// is never returned, even if the handoff failed before exposure.
    #[must_use]
    pub fn into_reservation(self) -> Option<TxReservation> {
        self.reservation
    }

    /// Decompose into status, exposure, and any returned reservation.
    #[must_use = "recover any returned reservation"]
    pub fn into_parts(self) -> (UStatusCode, Exposure, Option<TxReservation>) {
        (self.status, self.exposure, self.reservation)
    }

    /// Convert into [`SettledCommitError`] only when no reservation remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact when a reservation is still held.
    #[must_use = "recover any held reservation on Err"]
    pub fn into_settled(self) -> Result<SettledCommitError, Self> {
        match self.reservation {
            None => Ok(SettledCommitError {
                status: NonZeroStatusCode::from_status_or_internal(self.status),
                exposure: self.exposure,
            }),
            Some(_) => Err(self),
        }
    }

    /// Build a pre-exposure handoff refusal, preserving `reservation` and
    /// failing closed to [`UCode::Internal`] when `status` is [`UCode::Ok`].
    ///
    /// Use this constructor in transport backends and adapters when an owned
    /// handoff fails before any receiver could observe the frame. Every
    /// nonzero signed status is preserved verbatim, and a live reservation is
    /// never dropped.
    ///
    /// ```
    /// use up_core::frame::TransportOrigin;
    /// use up_core::lease::TxReservation;
    /// use up_core::transport::{Exposure, HandoffRefused};
    /// use up_core::{UCode, UStatusCode};
    ///
    /// let tx = TxReservation::issue(TransportOrigin(1), 0, 0, 8);
    /// let bad_ok = HandoffRefused::not_exposed(UCode::Ok.into(), Some(tx));
    /// assert_eq!(bad_ok.status(), UStatusCode::from_code(UCode::Internal));
    /// assert_eq!(bad_ok.exposure(), Exposure::NotExposed);
    /// assert!(bad_ok.into_reservation().is_some());
    /// ```
    #[must_use = "abort or retry the returned reservation"]
    pub const fn not_exposed(status: UStatusCode, reservation: Option<TxReservation>) -> Self {
        Self {
            status: CommitRefused::not_exposed(status).status,
            exposure: Exposure::NotExposed,
            reservation,
        }
    }
}

/// What a receive attempt found.
#[must_use = "return the loan"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum RxPoll {
    /// The oldest frame, on loan.
    Frame(RxLease),
    /// Nothing is queued. The receiver may wait for a wake-up.
    Empty,
    /// The attempt used up its work limit, for example on bad samples. Frames
    /// may still be queued, so poll again instead of waiting.
    WorkLimit,
}

/// What a copying receive attempt found.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum RxCopy {
    /// One frame was copied out.
    Frame {
        /// The payload length. `None` is an absent payload and `Some(0)` a
        /// present empty one.
        payload_len: Option<u32>,
    },
    /// As [`RxPoll::Empty`].
    Empty,
    /// As [`RxPoll::WorkLimit`].
    WorkLimit,
}

/// What one bounded `service` call did.
#[must_use = "more work may be waiting"]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct ServiceReport {
    /// Slots whose transfer or return completed, so that they can be used again.
    pub completed: u32,
    /// Failed transfers whose slots are confirmed reusable. Quarantine
    /// uncertain releases and report a service fault until recovery.
    pub faulted: u32,
    /// Whether the call stopped at its work limit with work left to do.
    pub more_work: bool,
}

/// Classic transport: copy the payload in to send, copy the frame out to
/// receive.
///
/// Implementers must check the payload description and [`FrameMeta::validate_for_send`]
/// before any transport effect. Either failure is InvalidArgument and NotExposed.
pub trait UTransportCore<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    /// Prepare a route for frames like `metadata`.
    ///
    /// # Errors
    ///
    /// A refusal when the route cannot meet `setup`.
    fn prepare_classic_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode>;

    /// Send one frame. `payload` must have the presence and length that
    /// `metadata` describes.
    ///
    /// # Errors
    ///
    /// [`SettledCommitError`] carrying the nonzero status and [`Exposure`].
    fn send(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload: Option<&[u8]>,
    ) -> Result<(), SettledCommitError>;

    /// The mark for a drain that starts now. See [`DrainMark`].
    fn classic_drain_mark(&self) -> DrainMark;

    /// Copy the oldest frame of `route` below `mark` into `metadata_out` and
    /// `payload_out`.
    ///
    /// # Errors
    ///
    /// A refusal. The outputs are then unchanged. A frame that does not fit
    /// `payload_out` stays queued and gives [`UCode::ResourceExhausted`].
    fn try_receive_classic(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload_out: &mut [u8],
    ) -> Result<RxCopy, UStatusCode>;
}

/// Owned transport: reserve room, then hand the frame off in one step.
///
/// Handoff must check the live Owned ticket, capacity, presence, route, size, format, payload and
/// [`FrameMeta::validate_for_send`] before filling the slot. Pre-fill refusal
/// returns the original ticket with NotExposed. A consumed ticket cannot be retried.
pub trait UOwnedTransportCore<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    /// Prepare a route for frames like `metadata`.
    ///
    /// # Errors
    ///
    /// A refusal when the route cannot meet `setup`.
    fn prepare_owned_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode>;

    /// Reserve an absent payload with `None`, or a present payload of up to
    /// `n` bytes with `Some(n)`. In particular, `Some(0)` requires an empty payload.
    ///
    /// # Errors
    ///
    /// A refusal. Nothing is reserved.
    fn reserve_owned(
        &mut self,
        route: RouteHandle,
        len: Option<usize>,
    ) -> Result<TxReservation, UStatusCode>;

    /// Hand one frame off into the reservation. A loan with metadata already
    /// bound must be returned unchanged with `FailedPrecondition` and `NotExposed`.
    ///
    /// # Errors
    ///
    /// [`HandoffRefused`], with the reservation unless it was consumed.
    fn handoff(
        &mut self,
        reservation: TxReservation,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload: Option<&[u8]>,
    ) -> Result<(), HandoffRefused>;

    /// Give up an unused reservation.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign or capacity-mismatched reservation.
    /// Recover a foreign writer via [`CommitRefused::into_reservation`].
    fn abort_owned(&mut self, reservation: TxReservation) -> Result<(), CommitRefused>;

    /// The mark for a drain that starts now. See [`DrainMark`].
    fn owned_drain_mark(&self) -> DrainMark;

    /// As [`UTransportCore::try_receive_classic`].
    ///
    /// # Errors
    ///
    /// As [`UTransportCore::try_receive_classic`].
    fn try_receive_owned(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload_out: &mut [u8],
    ) -> Result<RxCopy, UStatusCode>;
}

/// Zero-copy transport over slots that it owns: shared memory, DMA rings or
/// static pools.
///
/// # Rules for implementers
///
/// * **Check every token on every use**: origin, slot, generation and state. A
///   token of another transport, or a stale one, is refused with
///   [`UCode::FailedPrecondition`] and changes nothing.
/// * **Never show bytes from an earlier use of a slot**, neither to a writer nor
///   to a reader. [`slot_mut`](Self::slot_mut) lends zeros, and an aborted slot
///   is wiped, encoded metadata included, before it is granted again.
/// * **Keep an absent payload apart from an empty one** in every method.
/// * **Bound the work of each call.** Leave the rest to
///   [`service`](Self::service).
///
/// To write metadata into a slot, take a
/// [`USerializedWireCore`](crate::wire::USerializedWireCore) for `UAttributes` as a
/// codec; a transport depends on no wire format.
///
/// Route setup grants no send authority. Implementers must check the open route,
/// direction, format, [`FrameMeta::validate_for_send`] and maximum before charging
/// a slot. Commit rechecks the stored header, presence and sizing and consumes a
/// live ticket on either outcome. Validate decoded headers before exposing a loan.
/// Never automatically resend after [`Exposure::Uncertain`].
pub trait UZeroCopyTransportCore<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    /// Prepare a route for frames like `metadata`.
    ///
    /// # Errors
    ///
    /// A refusal when the route cannot meet `setup`.
    fn prepare_loan_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode>;

    /// Close a route and drop its queued frames. Tokens that are still held stay
    /// valid for giving them back: a reservation can be aborted, its commit is
    /// refused, and a loan can be read until it is returned. Closing a route
    /// twice does nothing.
    ///
    /// # Errors
    ///
    /// [`UCode::NotFound`] for a route that this transport never prepared.
    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode>;

    /// The admission path fixed for `route`.
    ///
    /// # Errors
    ///
    /// [`UCode::NotFound`] for an unknown or closed route.
    fn admission(&self, route: RouteHandle) -> Result<AdmissionPath, UStatusCode>;

    /// Reserve a slot for the frame that `metadata` describes. The header is
    /// fixed here and cannot change before the commit. On a fixed route the
    /// requested length is binding, even below the route maximum.
    ///
    /// # Errors
    ///
    /// The first of these that applies. Nothing is reserved.
    ///
    /// * [`UCode::NotFound`]: an unknown or closed route.
    /// * [`UCode::FailedPrecondition`]: the route only receives.
    /// * [`UCode::InvalidArgument`]: the payload is longer than the route
    ///   allows, its wire format, source or optional sink differs from the
    ///   route, or [`FrameMeta::validate_for_send`] refuses its header.
    /// * [`UCode::ResourceExhausted`]: no slot is free.
    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<TxReservation, UStatusCode>;

    /// The reserved slot, in place: exactly the reserved length, at the route's
    /// alignment, and all zero until the caller writes to it.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign or capacity-mismatched reservation.
    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode>;

    /// Publish the slot. `written` is the length to publish: it must be present
    /// exactly when the reservation described a payload, and
    /// [`PayloadSizing::admits`](crate::frame::PayloadSizing::admits) decides
    /// whether it may be shorter. A local commit is final on success or refusal.
    /// Reject a foreign writer before any effect and return it through
    /// [`CommitRefused::into_reservation`].
    ///
    /// # Errors
    ///
    /// [`CommitRefused`], which says whether a receiver may have seen the frame.
    /// The status is [`UCode::FailedPrecondition`] for a stale or foreign
    /// reservation, [`UCode::NotFound`] when the route was closed and
    /// [`UCode::InvalidArgument`] for a length that is not admitted.
    fn commit_loan(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused>;

    /// Give up an uncommitted slot.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign or capacity-mismatched reservation.
    /// Recover a foreign writer via [`CommitRefused::into_reservation`].
    fn abort_loan(&mut self, reservation: TxReservation) -> Result<(), CommitRefused>;

    /// The mark for a drain that starts now. See [`DrainMark`].
    fn loan_drain_mark(&self) -> DrainMark;

    /// Loan the oldest frame of `route` below `mark`. [`RxPoll`] tells an empty
    /// queue from an attempt that ran out of work.
    ///
    /// # Errors
    ///
    /// [`UCode::NotFound`] for an unknown or closed route,
    /// [`UCode::FailedPrecondition`] when the route only sends, and
    /// [`UCode::ResourceExhausted`] when the caller holds as many loans as the
    /// transport allows.
    fn try_receive_loan(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode>;

    /// The loaned payload, in place. `None` is an absent payload and
    /// `Some(&[])` a present empty one.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    fn view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode>;

    /// The loaned frame's metadata, in place. Its payload length is the length
    /// that was written.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    fn lease_meta(&self, loan: &RxLease) -> Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>;

    /// Return a loan. `Ok` means that the return was accepted, not that the slot
    /// can be used again: a transport may reclaim it in a later
    /// [`service`](Self::service) call. Reject foreign loans before any effect.
    /// Either accept valid returns infallibly or retain recovery custody on
    /// failure. Never count an unconfirmed release as a reusable slot.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    /// [`ReturnRefused::into_loan`] recovers the foreign loan.
    fn return_loan(&mut self, loan: RxLease) -> Result<(), ReturnRefused>;

    /// Do up to `work_limit` steps of deferred work: reclaim slots whose
    /// transfer or return has completed, and arm free receive descriptors. A
    /// caller that only knows this trait calls it when `reserve_loan` reports
    /// [`UCode::ResourceExhausted`], and again while
    /// [`more_work`](ServiceReport::more_work) is set.
    ///
    /// # Errors
    ///
    /// A refusal when the transport itself has failed.
    fn service(&mut self, work_limit: u32) -> Result<ServiceReport, UStatusCode>;
}

/// Opt-in zero-copy capability for preparing routes and reserving TX slots
/// directly from a borrowed [`FrameMetaRef`] without constructing an owned
/// [`FrameMeta`] on the caller's stack.
///
/// Carries zero const-generic parameters so heterogeneous transports and
/// callers on `Standard` / `LargeToken` profiles avoid `2.5–4.6 KiB` caller
/// stack allocations.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `UZeroCopyRefSubmit`",
    note = "implement `UZeroCopyRefSubmit` to submit borrowed `&FrameMetaRef` headers without allocating an owned `FrameMeta` on the stack, or call `UZeroCopyTransportCore::reserve_loan`"
)]
pub trait UZeroCopyRefSubmit {
    /// Prepare a route for frames like `metadata` without allocating an owned [`FrameMeta`].
    ///
    /// # Errors
    ///
    /// A refusal when endpoints are invalid or the route cannot meet `setup`.
    fn prepare_loan_route_ref(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode>;

    /// Reserve a slot for the frame that `metadata` describes without allocating
    /// an owned [`FrameMeta`].
    ///
    /// # Errors
    ///
    /// As [`UZeroCopyTransportCore::reserve_loan`], plus
    /// [`UCode::ResourceExhausted`] when `metadata`'s token or traceparent
    /// exceeds this transport's inline capacity.
    fn reserve_loan_ref(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<TxReservation, UStatusCode>;
}

/// Transmit-only zero-copy transport capability over capacity-erased metadata.
///
/// Decouples TX submission from RX polling so split producers (for example an
/// ISR producer paired with a task consumer) can implement only the transmit
/// side without holding a whole-transport mutable lock.
///
/// Accepts only [`TxRoute`]; passing an [`RxRoute`] fails at compile time.
pub trait UZeroCopyTx {
    /// Reserve a slot for `metadata` on a transmit-capable `route` without
    /// allocating an owned [`FrameMeta`] on the caller's stack.
    ///
    /// # Errors
    ///
    /// As [`UZeroCopyRefSubmit::reserve_loan_ref`].
    fn reserve_tx_ref(
        &mut self,
        route: TxRoute,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<TxReservation, UStatusCode>;

    /// The reserved slot bytes, in place and zero-initialized before first write.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign, or capacity-mismatched reservation.
    fn tx_slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode>;

    /// Publish the reserved slot with `written` payload length.
    ///
    /// # Errors
    ///
    /// [`CommitRefused`] preserving exposure and any foreign reservation custody.
    fn commit_tx(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused>;

    /// Cancel an uncommitted reservation and release its slot.
    ///
    /// # Errors
    ///
    /// [`CommitRefused`] preserving any foreign reservation custody.
    fn abort_tx(&mut self, reservation: TxReservation) -> Result<(), CommitRefused>;
}

/// Receive-only zero-copy transport capability over capacity-erased metadata.
///
/// Decouples RX polling and slot return from TX submission so split consumers
/// can inspect and wipe frames outside TX critical sections.
///
/// Accepts only [`RxRoute`]; passing a [`TxRoute`] fails at compile time.
pub trait UZeroCopyRx {
    /// The mark for a bounded drain that starts now. See [`DrainMark`].
    fn rx_drain_mark(&self) -> DrainMark;

    /// Loan the oldest frame on a receive-capable `route` below `mark`.
    ///
    /// # Errors
    ///
    /// As [`UZeroCopyTransportCore::try_receive_loan`].
    fn try_receive_rx(&mut self, route: RxRoute, mark: DrainMark) -> Result<RxPoll, UStatusCode>;

    /// The loaned payload bytes, in place (`None` absent, `Some(&[])` present empty).
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    fn rx_view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode>;

    /// The loaned frame's metadata as a capacity-erased [`FrameMetaRef`].
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    fn rx_meta_ref(&self, loan: &RxLease) -> Result<FrameMetaRef<'_>, UStatusCode>;

    /// Return a finished loan to the transport.
    ///
    /// # Errors
    ///
    /// [`ReturnRefused`] preserving any foreign loan custody.
    fn return_rx(&mut self, loan: RxLease) -> Result<(), ReturnRefused>;
}

/// Prepare a transmit-capable directional route (`SendOnly` or `Bidirectional`).
///
/// # Errors
///
/// [`UCode::FailedPrecondition`] if `setup` is receive-only, or the transport's
/// preparation refusal.
#[must_use = "handle a refused transmit route preparation"]
pub fn prepare_tx_route<P: UZeroCopyRefSubmit>(
    port: &mut P,
    metadata: &FrameMetaRef<'_>,
    setup: RouteSetup,
) -> Result<TxRoute, UStatusCode> {
    if !setup.direction().allows_send() {
        return Err(UStatusCode::from_code(UCode::FailedPrecondition));
    }
    match port.prepare_loan_route_ref(metadata, setup) {
        Ok(handle) => Ok(TxRoute::new(handle)),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Prepare a receive-capable directional route (`ReceiveOnly` or `Bidirectional`).
///
/// # Errors
///
/// [`UCode::FailedPrecondition`] if `setup` is send-only, or the transport's
/// preparation refusal.
#[must_use = "handle a refused receive route preparation"]
pub fn prepare_rx_route<P: UZeroCopyRefSubmit>(
    port: &mut P,
    metadata: &FrameMetaRef<'_>,
    setup: RouteSetup,
) -> Result<RxRoute, UStatusCode> {
    if !setup.direction().allows_receive() {
        return Err(UStatusCode::from_code(UCode::FailedPrecondition));
    }
    match port.prepare_loan_route_ref(metadata, setup) {
        Ok(handle) => Ok(RxRoute::new(handle)),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Prepare a bidirectional route that can be split into [`TxRoute`] and [`RxRoute`].
///
/// # Errors
///
/// [`UCode::FailedPrecondition`] unless `setup` allows both send and receive,
/// or the transport's preparation refusal.
#[must_use = "handle a refused bidirectional route preparation"]
pub fn prepare_bidi_route<P: UZeroCopyRefSubmit>(
    port: &mut P,
    metadata: &FrameMetaRef<'_>,
    setup: RouteSetup,
) -> Result<BidiRoute, UStatusCode> {
    if !setup.direction().allows_send() || !setup.direction().allows_receive() {
        return Err(UStatusCode::from_code(UCode::FailedPrecondition));
    }
    match port.prepare_loan_route_ref(metadata, setup) {
        Ok(handle) => Ok(BidiRoute::new(handle)),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Write `bytes` into a reserved slot through a split [`UZeroCopyTx`] handle.
///
/// # Errors
///
/// The transport's refusal of the reservation, or [`UCode::OutOfRange`] when
/// the range does not fit the reserved length.
#[must_use = "handle a refused write"]
pub fn write_tx_at<T: UZeroCopyTx>(
    port: &mut T,
    reservation: &TxReservation,
    offset: usize,
    bytes: &[u8],
) -> Result<(), UStatusCode> {
    match port.tx_slot_mut(reservation) {
        Ok(slot) => {
            if copy_into(slot, offset, bytes) {
                Ok(())
            } else {
                Err(UStatusCode::from_code(UCode::OutOfRange))
            }
        }
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Copy `bytes` into `dst` at `offset`. False, with `dst` unchanged, unless the
/// whole range fits.
pub(crate) fn copy_into(dst: &mut [u8], offset: usize, bytes: &[u8]) -> bool {
    let stop = match offset.checked_add(bytes.len()) {
        Some(stop) => stop,
        None => return false,
    };
    if stop > dst.len() {
        return false;
    }
    // `offset + index < stop <= dst.len()`, so neither addition wraps.
    let mut index: usize = 0;
    while let Some(&byte) = bytes.get(index) {
        if let Some(target) = dst.get_mut(offset.wrapping_add(index)) {
            *target = byte;
        }
        index = index.wrapping_add(1);
    }
    true
}

/// Copy a loaned frame out. The outputs are unchanged unless both parts are
/// available and the payload fits. On success any trailing bytes of
/// `payload_out` past the delivered payload are zeroed with a DSE barrier.
pub(crate) fn copy_frame<const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    view: Result<Option<&[u8]>, UStatusCode>,
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
    payload_out: &mut [u8],
) -> Result<RxCopy, UStatusCode> {
    let payload = match view {
        Ok(payload) => payload,
        Err(refusal) => return Err(refusal),
    };
    let metadata = match metadata {
        Ok(metadata) => metadata,
        Err(refusal) => return Err(refusal),
    };
    if !metadata.describes(payload) {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    if let Some(bytes) = payload {
        if bytes.len() > payload_out.len() {
            return Err(UStatusCode::from_code(UCode::ResourceExhausted));
        }
    }
    let written = match payload {
        Some(bytes) => {
            if !copy_into(payload_out, 0, bytes) {
                return Err(UStatusCode::from_code(UCode::ResourceExhausted));
            }
            bytes.len()
        }
        None => 0,
    };
    crate::loan::zero_tail(payload_out, written);
    metadata.write_to(metadata_out);
    Ok(RxCopy::Frame {
        payload_len: metadata.payload_len(),
    })
}

/// Write `bytes` into a reserved slot at `offset`.
///
/// # Errors
///
/// The transport's refusal of the reservation, or [`UCode::OutOfRange`] when the
/// range does not fit the reserved length. A malformed [`UCode::Ok`] refusal
/// becomes [`UCode::Internal`]. Nothing is written.
#[must_use = "handle a refused write"]
pub fn write_at<T, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut T,
    reservation: &TxReservation,
    offset: usize,
    bytes: &[u8],
) -> Result<(), UStatusCode>
where
    T: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    match port.slot_mut(reservation) {
        Ok(slot) => {
            if copy_into(slot, offset, bytes) {
                Ok(())
            } else {
                Err(UStatusCode::from_code(UCode::OutOfRange))
            }
        }
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Publish one frame by copying its payload into a reserved slot. A failed write
/// aborts the reservation and is never committed.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] for a mismatched payload or an invalid header,
/// or the first refusal of `reserve_loan`, [`write_at`] or `commit_loan`. Everything
/// before the commit is [`Exposure::NotExposed`].
#[must_use = "handle a refused publication"]
pub fn publish_copy<T, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut T,
    route: RouteHandle,
    metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    payload: Option<&[u8]>,
) -> Result<(), CommitRefused>
where
    T: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    if !metadata.describes(payload) {
        let status = UStatusCode::from_code(UCode::InvalidArgument);
        return Err(CommitRefused::not_exposed(status));
    }
    match metadata.validate_for_send() {
        Ok(()) => {}
        Err(code) => return Err(CommitRefused::not_exposed(code)),
    }
    let reservation = match port.reserve_loan(route, metadata) {
        Ok(reservation) => reservation,
        Err(refusal) => return Err(CommitRefused::not_exposed(refusal)),
    };
    let written = match payload {
        Some(bytes) => write_at(port, &reservation, 0, bytes),
        None => Ok(()),
    };
    match written {
        Ok(()) => port.commit_loan(reservation, metadata.payload_len()),
        Err(refusal) => match port.abort_loan(reservation) {
            Ok(()) => Err(CommitRefused::not_exposed(refusal)),
            Err(error) => Err(error),
        },
    }
}

/// A failed copying receive. Recover any retained loan.
#[must_use = "retry or explicitly return a retained loan"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum DeliveryError {
    /// Polling failed before acquiring a loan. Both outputs are unchanged.
    Poll(UStatusCode),
    /// Copying failed before changing either output. The caller owns the loan.
    Retained(UStatusCode, RxLease),
    /// Both outputs hold the frame. Check return custody before leaving.
    Return(ReturnRefused),
}

impl DeliveryError {
    /// The representative nonzero refusal status code.
    ///
    /// Borrows the status without settling custody; use [`Self::into_settled`]
    /// before discarding `self`.
    pub const fn status(&self) -> UStatusCode {
        match self {
            DeliveryError::Poll(code) | DeliveryError::Retained(code, _) => {
                CommitRefused::not_exposed(*code).status()
            }
            DeliveryError::Return(refused) => refused.status(),
        }
    }

    /// Whether a retained or foreign loan is still attached to this error.
    #[must_use]
    pub const fn has_loan(&self) -> bool {
        match self {
            DeliveryError::Poll(_) => false,
            DeliveryError::Retained(_, _) => true,
            DeliveryError::Return(refused) => refused.has_loan(),
        }
    }

    /// Recover any retained or foreign loan.
    #[must_use]
    pub fn into_loan(self) -> Option<RxLease> {
        match self {
            DeliveryError::Poll(_) => None,
            DeliveryError::Retained(_, loan) => Some(loan),
            DeliveryError::Return(refused) => refused.into_loan(),
        }
    }

    /// Decompose into the nonzero status and any retained or foreign loan.
    #[must_use = "recover any retained loan"]
    pub fn into_parts(self) -> (UStatusCode, Option<RxLease>) {
        match self {
            DeliveryError::Poll(code) => (CommitRefused::not_exposed(code).status(), None),
            DeliveryError::Retained(code, loan) => {
                (CommitRefused::not_exposed(code).status(), Some(loan))
            }
            DeliveryError::Return(refused) => refused.into_parts(),
        }
    }

    /// Return the nonzero status only when no loan custody remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact when a retained or foreign [`RxLease`]
    /// is still held.
    #[must_use = "recover any retained loan on Err"]
    pub fn into_settled(self) -> Result<UStatusCode, Self> {
        match self {
            DeliveryError::Poll(code) => Ok(CommitRefused::not_exposed(code).status()),
            DeliveryError::Retained(code, loan) => Err(DeliveryError::Retained(code, loan)),
            DeliveryError::Return(refused) => match refused.into_settled() {
                Ok(code) => Ok(code),
                Err(held) => Err(DeliveryError::Return(held)),
            },
        }
    }
}

/// Receive the oldest frame of `route` below `mark` and copy it once.
///
/// # Errors
///
/// On short output [`DeliveryError::Retained`] carries
/// [`UCode::ResourceExhausted`] and the original loan. Classic and Owned
/// adapters must park it at the same route and sequence and retry with
/// [`deliver_loan`] before polling that route again. Only a return failure
/// leaves a copied frame in the outputs.
#[must_use = "handle a refused delivery"]
pub fn deliver_copy<T, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut T,
    route: RouteHandle,
    mark: DrainMark,
    metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
    payload_out: &mut [u8],
) -> Result<RxCopy, DeliveryError>
where
    T: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    match port.try_receive_loan(route, mark) {
        Ok(RxPoll::Frame(loan)) => deliver_loan(port, loan, metadata_out, payload_out),
        Ok(RxPoll::Empty) => Ok(RxCopy::Empty),
        Ok(RxPoll::WorkLimit) => Ok(RxCopy::WorkLimit),
        Err(refusal) => Err(DeliveryError::Poll(
            CommitRefused::not_exposed(refusal).status(),
        )),
    }
}

/// Copy an already acquired loan, including a retry after short output.
/// No new frame is polled. The transport gets the loan back only after copying.
///
/// # Errors
///
/// [`DeliveryError::Retained`] preserves both outputs and returns the loan
/// for retry or explicit release. [`DeliveryError::Return`] carries the release outcome.
#[must_use = "handle a refused delivery"]
pub fn deliver_loan<T, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut T,
    loan: RxLease,
    metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
    payload_out: &mut [u8],
) -> Result<RxCopy, DeliveryError>
where
    T: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    match copy_frame(
        port.view(&loan),
        port.lease_meta(&loan),
        metadata_out,
        payload_out,
    ) {
        Err(status) => Err(DeliveryError::Retained(
            CommitRefused::not_exposed(status).status(),
            loan,
        )),
        Ok(copied) => match port.return_loan(loan) {
            Ok(()) => Ok(copied),
            Err(status) => Err(DeliveryError::Return(status)),
        },
    }
}

/// Explicit opt-in extension for relinquishing live-custody tokens on `Err`
/// so callers can propagate a settled status with `?`.
///
/// Move-only custody carriers (`CommitRefused`, `HandoffRefused`, `ReturnRefused`,
/// `DeliveryError`, `PublishFailure`, `ReceiveFailure`, `TransformFailure`,
/// `MessagingError`, and `RpcServeError`) intentionally do not implement
/// `core::error::Error` or `Into<UStatusCode>`. Bare `?` is therefore rejected
/// at compile time unless the caller explicitly abandons retained custody via
/// [`.abandon_err()`](Self::abandon_err):
///
/// ```
/// use up_core::transport::{CommitRefused, ResultCustodyExt};
/// use up_core::{UCode, UStatusCode};
///
/// fn send_step() -> Result<(), UStatusCode> {
///     let res: Result<(), CommitRefused> = Err(CommitRefused::not_exposed(UStatusCode::UNAVAILABLE));
///     res.abandon_err()?;
///     Ok(())
/// }
///
/// assert_eq!(send_step(), Err(UStatusCode::from_code(UCode::Unavailable)));
/// ```
///
/// Live-custody errors still fail bare `?` without `.abandon_err()`:
///
/// ```compile_fail,E0277
/// use up_core::transport::CommitRefused;
/// use up_core::UStatusCode;
///
/// fn bare_try() -> Result<(), UStatusCode> {
///     let res: Result<(), CommitRefused> = Err(CommitRefused::not_exposed(UStatusCode::UNAVAILABLE));
///     res?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail,E0277
/// fn is_error<E: core::error::Error>() {}
/// is_error::<up_core::messaging::MessagingError>();
/// ```
pub trait ResultCustodyExt<Ok, Settled> {
    /// Explicitly relinquish any retained live-custody token on `Err` and
    /// return the settled status.
    ///
    /// # Errors
    ///
    /// Returns the carrier's settled error after dropping any retained custody token.
    #[must_use = "handle the settled error after abandoning retained custody"]
    fn abandon_err(self) -> Result<Ok, Settled>;
}

/// Formatting, hashing, and settled error traits for transport refusals.
/// Live custody carriers (`CommitRefused`, `HandoffRefused`, `ReturnRefused`,
/// `DeliveryError`) intentionally do NOT implement `core::error::Error`.
#[cfg(not(charon))]
mod cold {
    use super::{
        CommitRefused, DeliveryError, Exposure, HandoffRefused, ResultCustodyExt, ReturnRefused,
        SettledCommitError,
    };
    use crate::loan::{PublishFailure, ReceiveFailure, TransformFailure};
    use crate::messaging::{MessagingError, RpcServeError};
    use crate::status::UStatusCode;
    use core::fmt;

    macro_rules! impl_abandon_status {
        ($($carrier:ty),+ $(,)?) => {
            $(
                impl<T> ResultCustodyExt<T, UStatusCode> for Result<T, $carrier> {
                    #[inline]
                    fn abandon_err(self) -> Result<T, UStatusCode> {
                        match self {
                            Ok(value) => Ok(value),
                            Err(err) => {
                                let status = err.status();
                                drop(err);
                                Err(status)
                            }
                        }
                    }
                }
            )+
        };
    }

    impl_abandon_status!(
        CommitRefused,
        HandoffRefused,
        ReturnRefused,
        DeliveryError,
        PublishFailure,
        ReceiveFailure,
        TransformFailure,
        MessagingError,
    );

    impl<T> ResultCustodyExt<T, UStatusCode> for Result<T, RpcServeError> {
        #[inline]
        fn abandon_err(self) -> Result<T, UStatusCode> {
            match self {
                Ok(value) => Ok(value),
                Err(err) => {
                    let status = match &err {
                        RpcServeError::Receive(failure) => failure.status(),
                        RpcServeError::Send(failure) => failure.status(),
                    };
                    drop(err);
                    Err(status)
                }
            }
        }
    }

    impl fmt::Display for ReturnRefused {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "return refused: {}", self.status)
        }
    }

    impl fmt::Display for DeliveryError {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Poll(e) => {
                    let status = SettledCommitError::not_exposed(*e).status();
                    write!(f, "poll failed: {status}")
                }
                Self::Retained(e, _) => {
                    let status = SettledCommitError::not_exposed(*e).status();
                    write!(f, "loan retained: {status}")
                }
                Self::Return(e) => write!(f, "frame copied, return failed: {}", e.status),
            }
        }
    }

    impl fmt::Display for Exposure {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self {
                Exposure::NotExposed => "no receiver has seen the frame",
                Exposure::Uncertain => "a receiver may have seen the frame",
            })
        }
    }

    impl fmt::Display for SettledCommitError {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let (reason, exposure) = (self.status(), self.exposure);
            write!(f, "commit refused with {reason}: {exposure}")
        }
    }

    impl core::error::Error for SettledCommitError {}

    impl fmt::Display for CommitRefused {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let (reason, exposure) = (self.status, self.exposure);
            write!(f, "commit refused with {reason}: {exposure}")
        }
    }

    impl fmt::Display for HandoffRefused {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let custody = match self.reservation {
                Some(_) => "the reservation is returned",
                None => "the reservation is consumed",
            };
            let (reason, exposure) = (self.status, self.exposure);
            write!(f, "handoff refused with {reason}: {exposure}, {custody}")
        }
    }
}
