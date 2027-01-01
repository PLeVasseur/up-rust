// SPDX-License-Identifier: Apache-2.0
//! Synchronous zero-copy transport traits: [`Tx`] and [`Rx`].
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Transport.ZeroCopy`,
//!   `UPProtocol.Spec.Transport.Routes`, `UPProtocol.Spec.Transport.Message`
//! - **Bare-metal ELF probes:** `elf:audit_tx_rx_and_umessage`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, zero external
//!   dependencies, linear slot custody via [`TxReservation`] and [`RxLease`].
//!
//! [`Tx`] covers route preparation, slot reservation, zero-copy writes, commit,
//! and abort, plus first-class [`Tx::send`] and closure-driven [`Tx::send_with`]
//! helpers. [`Rx`] covers receive route preparation, bounded polling below a
//! [`DrainMark`], zero-copy payload inspection, lease release, and first-class
//! [`Rx::message`] and [`Rx::recv`] helpers.
//!
//! ```
//! use up_core::frame::{AdmissionPath, TransportOrigin};
//! use up_core::profiles::CompactBus;
//! use up_core::{
//!     EncodingId, RouteDirection, RouteSetup, RouteSpec, Rx, TopicAddress, Tx, UMessage,
//!     UStatusCode, UUri, WireFormatId, UUID,
//! };
//!
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "/10AB/1/1/8001".parse()?;
//! let msg = UMessage::publish(id, TopicAddress::new(&topic)?)?
//!     .with_payload(EncodingId(1), b"hello");
//!
//! let mut bus = CompactBus::<2, 32>::new(TransportOrigin(1));
//! let setup = RouteSetup::new(
//!     AdmissionPath::DirectTrustedSealed,
//!     RouteDirection::Bidirectional,
//!     8,
//!     32,
//! )?;
//! let route = bus.prepare_tx(RouteSpec::new(&topic, None, WireFormatId(1)), setup)?;
//! bus.send(route, &msg, WireFormatId(1))?;
//!
//! let mark = bus.drain_mark();
//! let mut seen = [0u8; 5];
//! let got = bus.recv(route, mark, |rx_msg| {
//!     if let Some(bytes) = rx_msg.payload() {
//!         seen.copy_from_slice(bytes);
//!     }
//!     Ok(rx_msg.id())
//! })?;
//! assert_eq!(got, Some(Some(id)));
//! assert_eq!(&seen, b"hello");
//! assert_eq!(bus.free_slots(), 2);
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::attributes::UMessage;
use crate::frame::{
    DrainMark, DrainProfile, FrameMetaRef, LeaseEvidence, RouteHandle, RouteSetup, RouteSpec,
    WireFormatId,
};
use crate::lease::{LeaseError, ReleaseOutcome, RxLease, SettledCommitError, TxReservation};
use crate::status::UStatusCode;

/// Normalize a raw `OK` refusal fail-closed to `INTERNAL`.
const fn fail_closed(code: UStatusCode) -> UStatusCode {
    if code.is_ok() {
        UStatusCode::INTERNAL
    } else {
        code
    }
}

/// Copy `src` into `dst` starting at `offset`; return `false` leaving `dst`
/// untouched if out of bounds.
pub(crate) fn copy_into(dst: &mut [u8], offset: usize, src: &[u8]) -> bool {
    let Some(stop) = offset.checked_add(src.len()) else {
        return false;
    };
    match dst.get_mut(offset..stop) {
        Some(target) => {
            target.copy_from_slice(src);
            true
        }
        None => false,
    }
}

/// Copy an optional payload into `slot`, returning bytes written.
fn write_optional_payload(slot: &mut [u8], payload: Option<&[u8]>) -> Result<usize, UStatusCode> {
    match payload {
        None => Ok(0),
        Some(bytes) => {
            if copy_into(slot, 0, bytes) {
                Ok(bytes.len())
            } else {
                Err(UStatusCode::RESOURCE_EXHAUSTED)
            }
        }
    }
}

/// Validate a written byte count against `expected_len` fail-closed.
const fn checked_commit_len(
    expected_len: Option<u32>,
    outcome: Result<usize, UStatusCode>,
) -> Result<Option<u32>, UStatusCode> {
    let written = match outcome {
        Ok(len) => len,
        Err(code) => return Err(fail_closed(code)),
    };
    let written_u32 = match crate::platform::usize_to_u32(written) {
        Some(len) => len,
        None => return Err(UStatusCode::OUT_OF_RANGE),
    };
    match expected_len {
        Some(_) => Ok(Some(written_u32)),
        None => {
            if written_u32 == 0 {
                Ok(None)
            } else {
                Err(UStatusCode::INVALID_ARGUMENT)
            }
        }
    }
}

/// Zero every byte of `buf` starting at `written` using guarded `split_at_mut`
/// (avoiding `RangeFrom` slice indexing for Aeneas extraction).
pub(crate) fn zero_tail(buf: &mut [u8], written: usize) {
    if written < buf.len() {
        let (_head, tail) = buf.split_at_mut(written);
        tail.fill(0);
    }
}

/// Synchronous transmit capability over bounded, linearly-leased slots.
///
/// Intentionally omits `Send` and `Sync` supertraits so single-worker
/// thread-confined shared-memory loans implement `Tx` directly without
/// cross-thread synchronization wrappers.
///
/// Backends implement the six primitive operations (`prepare_tx`, `retire_tx`,
/// `reserve`, `slot_mut`, `commit`, `abort`). Callers publishing structured
/// messages without raw metadata passthrough can compose through
/// [`Tx::send_with`] or [`Tx::send`], both of which return
/// [`SettledCommitError`] so [`CommitExposure::Uncertain`](crate::lease::CommitExposure::Uncertain)
/// is never stripped into a retryable status. Callers that need opaque
/// wire-encoded metadata passthrough should drive `reserve`, `slot_mut`, and
/// `commit` directly.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `up_core::Tx`",
    note = "use `up_core::loopback::Loopback` or a transport backend implementing `Tx`"
)]
pub trait Tx {
    /// Admit a transmit (or bidirectional) route for `spec` under `setup`.
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::INVALID_ARGUMENT`] if `spec` endpoints are invalid.
    /// * [`UStatusCode::FAILED_PRECONDITION`] if `setup` forbids sending or asks
    ///   for an unsupported alignment.
    /// * [`UStatusCode::RESOURCE_EXHAUSTED`] if the payload limit, metadata
    ///   limit, or route table exceeds backend capacity.
    #[must_use = "handle transmit route admission failures"]
    fn prepare_tx(
        &mut self,
        spec: RouteSpec<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode>;

    /// Retire a previously prepared route and discard any frames still queued on it.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::NOT_FOUND`] for a route handle from another origin or a
    /// generation that was never admitted.
    #[must_use = "handle transmit route retirement failures"]
    fn retire_tx(&mut self, route: RouteHandle) -> Result<(), UStatusCode>;

    /// Reserve a zeroed transmit slot on `route` described by `meta`, with
    /// optional original wire-encoded metadata bytes (`encoded_meta`).
    ///
    /// Passing `Some(bytes)` lets an opaque forwarder place unchanged ingress
    /// metadata bytes directly into an egress slot without decode/re-encode
    /// mutation. Passing `None` requests structured metadata handling (for
    /// example in-memory storage or backend-managed encoding).
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::NOT_FOUND`] if `route` is closed or foreign.
    /// * [`UStatusCode::FAILED_PRECONDITION`] if `route` does not permit sending.
    /// * [`UStatusCode::INVALID_ARGUMENT`] if `meta` fails validation or disagrees
    ///   with `route`, or if `encoded_meta` is `Some(&[])` or required by a
    ///   raw-only backend when `None` is passed.
    /// * [`UStatusCode::OUT_OF_RANGE`] if the described payload or `encoded_meta`
    ///   exceeds the route limit.
    /// * [`UStatusCode::RESOURCE_EXHAUSTED`] if no slot is free or header text /
    ///   encoded metadata exceeds backend capacity.
    #[must_use = "commit or abort the slot reservation"]
    fn reserve(
        &mut self,
        route: RouteHandle,
        meta: &FrameMetaRef<'_>,
        encoded_meta: Option<&[u8]>,
    ) -> Result<TxReservation, UStatusCode>;

    /// Borrow the writable payload slice of a live `reservation`.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if `reservation` is stale or foreign.
    #[must_use = "handle invalid reservation borrows"]
    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode>;

    /// Publish `reservation` with `written` payload bytes (`None` for an absent
    /// payload, `Some(0)` for a present empty payload).
    ///
    /// # Errors
    ///
    /// Returns [`LeaseError<TxReservation>`]:
    ///
    /// * Foreign tokens are returned intact via [`LeaseError::into_token`] with
    ///   [`CommitExposure::NotExposed`](crate::lease::CommitExposure::NotExposed).
    /// * Local pre-send refusals (invalid length, sizing mismatch, closed route,
    ///   or exhausted sequence) consume and wipe the slot and report
    ///   [`CommitExposure::NotExposed`](crate::lease::CommitExposure::NotExposed).
    /// * Post-handoff failures where a receiver may already have seen the frame
    ///   consume the reservation without claiming a wipe and report
    ///   [`CommitExposure::Uncertain`](crate::lease::CommitExposure::Uncertain);
    ///   callers must not retry after uncertain exposure.
    #[must_use = "handle commit refusals, check exposure, or recover a foreign reservation"]
    fn commit(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), LeaseError<TxReservation>>;

    /// Abort `reservation`, releasing and wiping its slot without exposing it.
    ///
    /// # Errors
    ///
    /// Returns [`LeaseError<TxReservation>`], returning foreign tokens intact
    /// via [`LeaseError::into_token`].
    #[must_use = "handle abort refusals or recover a foreign reservation"]
    fn abort(&mut self, reservation: TxReservation) -> Result<(), LeaseError<TxReservation>>;

    /// Reserve a slot on `route` without raw encoded metadata, populate it in
    /// place via `write`, and commit the returned byte count.
    ///
    /// If `write` fails or returns an invalid length, the reservation is aborted
    /// and wiped before returning a [`SettledCommitError`] with
    /// [`CommitExposure::NotExposed`](crate::lease::CommitExposure::NotExposed).
    /// Commit refusals preserve exact [`CommitExposure`](crate::lease::CommitExposure),
    /// including non-retryable
    /// [`CommitExposure::Uncertain`](crate::lease::CommitExposure::Uncertain).
    /// Callers that need encoded metadata passthrough should call
    /// [`Tx::reserve`] and [`Tx::commit`] directly.
    ///
    /// # Errors
    ///
    /// Returns [`SettledCommitError`] carrying the nonzero status and exact
    /// [`CommitExposure`](crate::lease::CommitExposure) from reservation,
    /// slot-access, closure, length-validation, or commit (normalizing a bogus
    /// `OK` closure error fail-closed to `INTERNAL`).
    // Upstream Aeneas (`nightly-2026.12.21-6aaefc2`) models `core.ops.function.FnOnce.call_once`
    // as returning `Result Self_Output` without a `&mut` argument backward output, so extracting
    // `FnOnce(&mut [u8]) -> Result<usize, UStatusCode>` fails Lean typechecking with
    // `expected a product type, got core.result.Result Usize UStatusCode`. Preserving the
    // consumer closure API requires gating `send_with` here; `checked_commit_len` and the
    // reserve/slot_mut/abort/commit state flow are extracted and proved via `Tx::send`.
    #[cfg(not(charon))]
    #[must_use = "handle zero-copy send failures and check commit exposure before retrying"]
    fn send_with<F>(
        &mut self,
        route: RouteHandle,
        meta: &FrameMetaRef<'_>,
        write: F,
    ) -> Result<(), SettledCommitError>
    where
        F: FnOnce(&mut [u8]) -> Result<usize, UStatusCode>,
    {
        let reservation = match self.reserve(route, meta, None) {
            Ok(token) => token,
            Err(code) => return Err(SettledCommitError::not_exposed(code)),
        };
        let outcome = match self.slot_mut(&reservation) {
            Ok(slot) => write(slot),
            Err(code) => {
                let _ = self.abort(reservation);
                return Err(SettledCommitError::not_exposed(code));
            }
        };
        let commit_len = match checked_commit_len(meta.payload_len(), outcome) {
            Ok(len) => len,
            Err(code) => {
                let _ = self.abort(reservation);
                return Err(SettledCommitError::not_exposed(code));
            }
        };
        match self.commit(reservation, commit_len) {
            Ok(()) => Ok(()),
            Err(error) => Err(error.settled()),
        }
    }

    /// Validate and publish a complete [`UMessage`] on `route` under wire `format`.
    ///
    /// Preserves exact [`CommitExposure`](crate::lease::CommitExposure) via
    /// [`SettledCommitError`], so a post-exposure commit failure cannot be
    /// mistaken for a retryable pre-exposure refusal. Callers that need
    /// encoded metadata passthrough should call [`Tx::reserve`] and
    /// [`Tx::commit`] directly.
    ///
    /// # Errors
    ///
    /// Returns [`SettledCommitError`] carrying the nonzero status and
    /// [`CommitExposure`](crate::lease::CommitExposure):
    ///
    /// * [`UStatusCode::INVALID_ARGUMENT`] (`NotExposed`) if `msg` lacks
    ///   attributes, fails header validation, violates payload/encoding
    ///   coupling, or disagrees with `route`.
    /// * [`UStatusCode::OUT_OF_RANGE`] (`NotExposed`) if the payload exceeds
    ///   32 bits or the route's maximum payload length.
    /// * Any transport reservation, slot-access (`NotExposed`), or commit
    ///   refusal (preserving `NotExposed` or `Uncertain`).
    #[must_use = "handle message send failures and check commit exposure before retrying"]
    fn send(
        &mut self,
        route: RouteHandle,
        msg: &UMessage<'_>,
        format: WireFormatId,
    ) -> Result<(), SettledCommitError> {
        let meta = match msg.to_frame_meta_ref(format) {
            Ok(meta) => meta,
            Err(code) => return Err(SettledCommitError::not_exposed(code)),
        };
        match meta.validate_for_send() {
            Ok(()) => {}
            Err(code) => return Err(SettledCommitError::not_exposed(code)),
        }
        let reservation = match self.reserve(route, &meta, None) {
            Ok(token) => token,
            Err(code) => return Err(SettledCommitError::not_exposed(code)),
        };
        let outcome = match self.slot_mut(&reservation) {
            Ok(slot) => write_optional_payload(slot, msg.payload),
            Err(code) => {
                let _ = self.abort(reservation);
                return Err(SettledCommitError::not_exposed(code));
            }
        };
        let commit_len = match checked_commit_len(meta.payload_len(), outcome) {
            Ok(len) => len,
            Err(code) => {
                let _ = self.abort(reservation);
                return Err(SettledCommitError::not_exposed(code));
            }
        };
        match self.commit(reservation, commit_len) {
            Ok(()) => Ok(()),
            Err(error) => Err(error.settled()),
        }
    }
}

/// Synchronous receive capability over bounded, linearly-leased slots.
///
/// Intentionally omits `Send` and `Sync` supertraits so single-worker
/// thread-confined shared-memory loans implement `Rx` directly without
/// cross-thread synchronization wrappers.
///
/// Backends implement the eleven primitive operations (`prepare_rx`,
/// `retire_rx`, `drain_profile`, `drain_mark`, `poll`, `meta`,
/// `metadata_bytes`, `lease_evidence`, `payload`, `copy_payload_into`,
/// `release`). Callers on [`LoanAccessClass::Held`](crate::frame::LoanAccessClass::Held)
/// routes can also inspect loaned frames directly as [`UMessage`] via
/// [`Rx::message`] or process and auto-release one frame via [`Rx::recv`].
/// Routes configured for
/// [`LoanAccessClass::SourceAccess`](crate::frame::LoanAccessClass::SourceAccess)
/// refuse direct `&[u8]` payload borrows and require [`Rx::copy_payload_into`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `up_core::Rx`",
    note = "use `up_core::loopback::Loopback` or a transport backend implementing `Rx`"
)]
pub trait Rx {
    /// Admit a receive (or bidirectional) route for `spec` under `setup`.
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::INVALID_ARGUMENT`] if `spec` endpoints are invalid.
    /// * [`UStatusCode::FAILED_PRECONDITION`] if `setup` forbids receiving or asks
    ///   for an unsupported alignment.
    /// * [`UStatusCode::RESOURCE_EXHAUSTED`] if the payload limit, metadata
    ///   limit, or route table exceeds backend capacity.
    #[must_use = "handle receive route admission failures"]
    fn prepare_rx(
        &mut self,
        spec: RouteSpec<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode>;

    /// Retire a previously prepared route and discard any frames still queued on it.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::NOT_FOUND`] for a route handle from another origin or a
    /// generation that was never admitted.
    #[must_use = "handle receive route retirement failures"]
    fn retire_rx(&mut self, route: RouteHandle) -> Result<(), UStatusCode>;

    /// Report the finite-drain profile enforced by [`Self::poll`] on `route`.
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::NOT_FOUND`] if `route` is closed or foreign.
    /// * [`UStatusCode::FAILED_PRECONDITION`] if `route` does not permit receiving.
    #[must_use = "handle route lookup failures when querying drain profile"]
    fn drain_profile(&self, route: RouteHandle) -> Result<DrainProfile, UStatusCode>;

    /// Capture a [`DrainMark`] bounding a finite receive drain loop according
    /// to [`Self::drain_profile`].
    fn drain_mark(&self) -> DrainMark;

    /// Loan the next ready frame on `route` permitted under `mark`, or
    /// `Ok(None)` when none is available or the finite drain bound for `mark`
    /// has been reached.
    ///
    /// Under [`DrainProfile::CommitOrdered`], only frames committed strictly
    /// before `mark` are eligible. Under [`DrainProfile::BoundedCount`], at
    /// most `max_frames` frames are delivered for one fixed `mark`, which may
    /// include concurrent arrivals up to that bound.
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::NOT_FOUND`] if `route` is closed or foreign.
    /// * [`UStatusCode::FAILED_PRECONDITION`] if `route` does not permit receiving.
    #[must_use = "release any returned receive lease"]
    fn poll(&mut self, route: RouteHandle, mark: DrainMark)
        -> Result<Option<RxLease>, UStatusCode>;

    /// Borrow the structured frame metadata of a live receive `lease`.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if `lease` is stale or foreign.
    #[must_use = "handle stale receive leases"]
    fn meta(&self, lease: &RxLease) -> Result<FrameMetaRef<'_>, UStatusCode>;

    /// Borrow the original wire-encoded metadata bytes of a live receive `lease`,
    /// or `Ok(None)` if the frame carried no raw encoded metadata bytes.
    ///
    /// Shared-memory and forwarding backends return `Ok(Some(bytes))` so an
    /// opaque forwarder can pass unchanged metadata bytes into [`Tx::reserve`]
    /// without re-encoding.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if `lease` is stale or foreign.
    #[must_use = "handle stale receive leases"]
    fn metadata_bytes(&self, lease: &RxLease) -> Result<Option<&[u8]>, UStatusCode>;

    /// Report per-arrival [`LeaseEvidence`] (alignment, extent, initialized
    /// length, generation, and [`LoanAccessClass`](crate::frame::LoanAccessClass))
    /// for a live receive `lease`.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if `lease` is stale or foreign.
    #[must_use = "handle stale receive leases"]
    fn lease_evidence(&self, lease: &RxLease) -> Result<LeaseEvidence, UStatusCode>;

    /// Borrow the committed payload bytes of a live receive `lease` (`None` when
    /// the frame carried no payload, `Some(&[])` for a present empty payload).
    ///
    /// Backends MUST refuse with [`UStatusCode::FAILED_PRECONDITION`] when
    /// `lease` belongs to a
    /// [`LoanAccessClass::SourceAccess`](crate::frame::LoanAccessClass::SourceAccess)
    /// route; callers on `SourceAccess` routes must use [`Self::copy_payload_into`].
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if `lease` is stale, foreign, or
    /// belongs to a [`LoanAccessClass::SourceAccess`](crate::frame::LoanAccessClass::SourceAccess)
    /// route.
    #[must_use = "handle stale receive leases or SourceAccess refusals"]
    fn payload(&self, lease: &RxLease) -> Result<Option<&[u8]>, UStatusCode>;

    /// Copy the committed payload bytes of a live receive `lease` into `dst`,
    /// returning `Ok(None)` for an absent payload or `Ok(Some(len))` when `len`
    /// bytes were copied into `dst[..len]`.
    ///
    /// Supports both [`LoanAccessClass::Held`](crate::frame::LoanAccessClass::Held)
    /// and [`LoanAccessClass::SourceAccess`](crate::frame::LoanAccessClass::SourceAccess)
    /// routes, enabling shared-memory backends to copy out via volatile reads
    /// without handing `&[u8]` over untrusted shared memory to callers.
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::FAILED_PRECONDITION`] if `lease` is stale or foreign.
    /// * [`UStatusCode::RESOURCE_EXHAUSTED`] if `dst` is smaller than the
    ///   committed payload length (`dst` is left untouched).
    #[must_use = "handle stale receive leases or undersized copy buffers"]
    fn copy_payload_into(
        &self,
        lease: &RxLease,
        dst: &mut [u8],
    ) -> Result<Option<usize>, UStatusCode>;

    /// Release `lease`, returning the honest per-route [`ReleaseOutcome`].
    ///
    /// Shared-memory backends with read-only subscriber views do not wipe
    /// shared slots and report [`ReleaseOutcome::SharedRelinquished`];
    /// exclusively-owned backends that scrub the slot report
    /// [`ReleaseOutcome::ExclusiveScrubbed`]; backends with positive
    /// confirmation of physical return-queue reclamation report
    /// [`ReleaseOutcome::PhysicallyReturned`].
    ///
    /// # Errors
    ///
    /// Returns [`LeaseError<RxLease>`], returning foreign tokens intact via
    /// [`LeaseError::into_token`].
    #[must_use = "handle release refusals, check release outcome, or recover a foreign lease"]
    fn release(&mut self, lease: RxLease) -> Result<ReleaseOutcome, LeaseError<RxLease>>;

    /// Borrow a live receive `lease` as a first-class [`UMessage`].
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if `lease` is stale, foreign, or
    /// belongs to a [`LoanAccessClass::SourceAccess`](crate::frame::LoanAccessClass::SourceAccess)
    /// route (because [`Self::payload`] refuses direct borrows).
    #[must_use = "handle stale receive leases or SourceAccess refusals"]
    fn message(&self, lease: &RxLease) -> Result<UMessage<'_>, UStatusCode> {
        let frame_meta = match self.meta(lease) {
            Ok(meta) => meta,
            Err(status) => return Err(status),
        };
        let bytes = match self.payload(lease) {
            Ok(payload) => payload,
            Err(status) => return Err(status),
        };
        Ok(UMessage::new(frame_meta.attributes().clone(), bytes))
    }

    /// Poll at most one frame on `route` permitted under `mark`, pass its
    /// borrowed [`UMessage`] to `visit`, and always release the lease via
    /// [`Self::release`] before returning.
    ///
    /// Returns `Ok(None)` when no frame is available under `mark`, or
    /// `Ok(Some(val))` when a frame was visited and its lease released cleanly.
    /// Routes configured for
    /// [`LoanAccessClass::SourceAccess`](crate::frame::LoanAccessClass::SourceAccess)
    /// fail with [`UStatusCode::FAILED_PRECONDITION`] from [`Self::message`]
    /// while still releasing the polled lease; use [`Self::poll`],
    /// [`Self::copy_payload_into`], and [`Self::release`] on those routes.
    ///
    /// # Errors
    ///
    /// Returns any poll, inspection, visitor, or lease-release refusal
    /// (normalizing a bogus `OK` visitor error to `INTERNAL`).
    #[must_use = "handle receive failures"]
    fn recv<T, F>(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        visit: F,
    ) -> Result<Option<T>, UStatusCode>
    where
        F: FnOnce(&UMessage<'_>) -> Result<T, UStatusCode>,
    {
        let lease = match self.poll(route, mark) {
            Ok(Some(token)) => token,
            Ok(None) => return Ok(None),
            Err(code) => return Err(code),
        };
        let outcome = match self.message(&lease) {
            Ok(msg) => match visit(&msg) {
                Ok(value) => Ok(value),
                Err(code) => Err(fail_closed(code)),
            },
            Err(code) => Err(code),
        };
        match self.release(lease) {
            Ok(_) => match outcome {
                Ok(value) => Ok(Some(value)),
                Err(code) => Err(code),
            },
            Err(error) => match outcome {
                Ok(_) => Err(UStatusCode::from(error)),
                Err(code) => Err(code),
            },
        }
    }
}
