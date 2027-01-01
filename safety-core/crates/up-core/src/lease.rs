// SPDX-License-Identifier: Apache-2.0
//! Slot custody: the tokens that every transport issues, and a proved table
//! that tracks them.
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Wires.Lease`,
//!   `UPProtocol.Spec.Transport.ZeroCopy`
//! - **Proof bridge:** `UpCoreTransport.Lease` (`reserve_spec`, `commit_spec`,
//!   `abort_spec`, `take_ready_spec`, `release_spec`, `drain_mark_spec`)
//! - **Bare-metal ELF probes:** `elf:audit_lease_table`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, move-only
//!   `TxReservation`/`RxLease`, 64-bit generation counter, zero-drop linear custody.
//!
//! A sender holds a [`TxReservation`] and a receiver an [`RxLease`]. Neither is
//! `Copy` or `Clone`, and every transition consumes its token.
//!
//! [`LeaseTable<N>`](LeaseTable) is one way to track them. A transport with
//! other slot states (a DMA ring, a shared-memory pool) keeps its own records
//! and issues tokens with [`TxReservation::issue`] and [`RxLease::issue`].
//!
//! * Each table has a unique [`TransportOrigin`]. A foreign refusal returns
//!   the intact token for use at that origin. A spent local name is final.
//! * The high 32 bits of the generation count low-word rollovers. Giving
//!   back a slot always frees it, even across a full 64-bit cycle. The
//!   counter is diagnostic, never an authority by itself. Only the table
//!   can mark its private move-only tokens as local. Reuse consumes the
//!   previous local token before issuing another. Even identical numeric
//!   names reconstructed with `issue` cannot alias a grant of this table.
//!   External backends must independently enforce custody and freshness.
//!   Never rely on possession of a token for memory safety.
//! * Receivers take the oldest ready slot of their route below a [`DrainMark`],
//!   so a drain never delivers a frame that was committed after it began.
//!
//! ```
//! use up_core::frame::TransportOrigin;
//! use up_core::lease::{LeaseState, LeaseTable};
//! use up_core::{RouteHandle, UStatusCode};
//!
//! let origin = TransportOrigin(1);
//! let route = RouteHandle::new(origin, 7, 0);
//! let mut table = LeaseTable::<2>::new(origin);
//! let tx = table.reserve(route, 16)?;
//! assert_eq!(table.commit(tx, 10), Ok(()));
//! let mark = table.drain_mark();
//! if let Some(rx) = table.take_ready(route, mark) {
//!     assert_eq!(table.ready_len(&rx), Ok(10));
//!     assert_eq!(table.state(0), Some(LeaseState::Loaned));
//!     assert_eq!(table.release(rx), Ok(()));
//! }
//! assert_eq!(table.free_slots(), 2);
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::frame::{DrainMark, RouteHandle, TransportOrigin};
use crate::status::{FaultClass, NonZeroStatusCode, UCode, UStatusCode};

const fn normalize_refusal(code: UStatusCode) -> UStatusCode {
    if code.is_ok() {
        UStatusCode::INTERNAL
    } else {
        code
    }
}

/// Whether receivers may have observed a frame when a transmit commit failed.
///
/// Callers (for example forwarders or retry loops) must not retry a failed
/// commit when [`Self::Uncertain`] is reported, because retrying after
/// possible exposure can duplicate delivery or actuation.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum CommitExposure {
    /// No receiver could have observed the frame (for example, pre-send
    /// validation refusal, closed route, or foreign-token refusal).
    NotExposed,
    /// A receiver may have observed the frame (for example, publication
    /// handoff occurred before an error or lost acknowledgement). Callers
    /// must not retry or scrub the slot.
    Uncertain,
}

#[cfg(not(charon))]
impl core::fmt::Display for CommitExposure {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            CommitExposure::NotExposed => "no receiver has seen the frame",
            CommitExposure::Uncertain => "a receiver may have seen the frame",
        })
    }
}

/// Honest per-route release disposition returned by [`Rx::release`](crate::Rx::release).
///
/// Shared-memory backends with read-only subscriber samples relinquish their
/// shared handle without mutating memory or confirming physical reclamation
/// ([`Self::SharedRelinquished`]). Only backends that wipe an exclusively
/// owned slot report [`Self::ExclusiveScrubbed`], and only backends with
/// positive confirmation of physical return-queue reclamation report
/// [`Self::PhysicallyReturned`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum ReleaseOutcome {
    /// Shared read-only slot relinquished without claiming wipe or physical return.
    SharedRelinquished,
    /// Exclusively owned slot was wiped and recycled for reuse.
    ExclusiveScrubbed,
    /// Backend positively confirmed physical return of the slot to its producer pool.
    PhysicallyReturned,
}

#[cfg(not(charon))]
impl core::fmt::Display for ReleaseOutcome {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            ReleaseOutcome::SharedRelinquished => "shared read-only slot relinquished",
            ReleaseOutcome::ExclusiveScrubbed => "exclusive slot scrubbed",
            ReleaseOutcome::PhysicallyReturned => "slot physically returned",
        })
    }
}

/// Settled transmit/commit refusal with no remaining live slot custody.
///
/// Preserves both the open nonzero [`UStatusCode`] and [`CommitExposure`].
/// Implements [`core::error::Error`] so callers can propagate settled failures
/// with `?` without losing [`CommitExposure::Uncertain`].
///
/// Bare [`UStatusCode`], [`NonZeroStatusCode`], and [`RefusalCode`](crate::RefusalCode)
/// intentionally do **not** implement `Into<SettledCommitError>`, so a bare
/// code without exposure provenance can never silently fabricate
/// [`CommitExposure::NotExposed`]:
///
/// ```compile_fail,E0277
/// use up_core::{SettledCommitError, UStatusCode};
///
/// let _: SettledCommitError = UStatusCode::UNAVAILABLE.into();
/// ```
///
/// ```compile_fail,E0277
/// use up_core::{RefusalCode, SettledCommitError};
///
/// fn lift(code: RefusalCode) -> Result<(), SettledCommitError> {
///     Err(code)?;
///     Ok(())
/// }
/// ```
///
/// [`Self::status`], [`Self::nonzero_status`], and `UStatusCode::from(self)`
/// all fail closed to non-retryable `UNKNOWN` whenever exposure is
/// [`CommitExposure::Uncertain`]. Use [`Self::raw_status_for_diagnostics`]
/// strictly for logging or telemetry, never for retry or scrub decisions.
#[must_use = "handle the settled commit refusal"]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct SettledCommitError {
    status: NonZeroStatusCode,
    exposure: CommitExposure,
}

impl SettledCommitError {
    /// Reject [`UStatusCode::OK`]; preserve every nonzero signed status and
    /// [`CommitExposure`].
    #[must_use]
    pub const fn new(code: UStatusCode, exposure: CommitExposure) -> Option<Self> {
        match NonZeroStatusCode::from_status(code) {
            Some(status) => Some(Self { status, exposure }),
            None => None,
        }
    }

    /// Construct directly from a proven-nonzero status and [`CommitExposure`].
    #[must_use = "handle the settled commit refusal"]
    pub const fn from_nonzero(status: NonZeroStatusCode, exposure: CommitExposure) -> Self {
        Self { status, exposure }
    }

    /// Construct a settled pre-exposure refusal, normalizing raw
    /// [`UStatusCode::OK`] fail-closed to [`UStatusCode::INTERNAL`].
    #[must_use = "handle the settled pre-exposure refusal"]
    pub const fn not_exposed(code: UStatusCode) -> Self {
        Self {
            status: NonZeroStatusCode::from_status_or_internal(code),
            exposure: CommitExposure::NotExposed,
        }
    }

    /// Construct a settled post-exposure/uncertain refusal, normalizing raw
    /// [`UStatusCode::OK`] fail-closed to [`UStatusCode::INTERNAL`].
    #[must_use = "handle the settled uncertain-exposure refusal"]
    pub const fn uncertain(code: UStatusCode) -> Self {
        Self {
            status: NonZeroStatusCode::from_status_or_internal(code),
            exposure: CommitExposure::Uncertain,
        }
    }

    /// The actionable open nonzero status for this refusal.
    ///
    /// Fails closed to non-retryable [`UStatusCode::UNKNOWN`] whenever
    /// exposure is [`CommitExposure::Uncertain`], matching
    /// `UStatusCode::from(self)`. Use [`Self::raw_status_for_diagnostics`]
    /// only for logging or telemetry.
    pub const fn status(self) -> UStatusCode {
        self.nonzero_status().as_status_code()
    }

    /// The actionable proven-nonzero status for this refusal.
    ///
    /// Fails closed to non-retryable [`NonZeroStatusCode::UNKNOWN`] whenever
    /// exposure is [`CommitExposure::Uncertain`], preserving the stored status
    /// only when exposure is [`CommitExposure::NotExposed`]. Use
    /// [`Self::raw_status_for_diagnostics`] only for logging or telemetry.
    pub const fn nonzero_status(self) -> NonZeroStatusCode {
        match self.exposure {
            CommitExposure::NotExposed => self.status,
            CommitExposure::Uncertain => NonZeroStatusCode::UNKNOWN,
        }
    }

    /// Raw nonzero status reported by the transport before exposure masking.
    ///
    /// # Warning
    ///
    /// For logging, telemetry, and diagnostics **only**. Never use this value
    /// for retry, resubmission, or slot-scrub decisions: under
    /// [`CommitExposure::Uncertain`], the raw transport code may belong to a
    /// retryable fault class (such as `UNAVAILABLE`) even though a receiver
    /// may already have observed the frame.
    pub const fn raw_status_for_diagnostics(self) -> NonZeroStatusCode {
        self.status
    }

    /// Whether a receiver may have seen the frame.
    pub const fn exposure(self) -> CommitExposure {
        self.exposure
    }

    /// Whether exposure is [`CommitExposure::Uncertain`] (callers must not retry).
    #[must_use]
    pub const fn is_uncertain(self) -> bool {
        match self.exposure {
            CommitExposure::NotExposed => false,
            CommitExposure::Uncertain => true,
        }
    }

    /// True ONLY when the status is retryable AND no receiver could have seen
    /// the frame.
    ///
    /// Prevents accidental duplicate delivery or actuation after
    /// [`CommitExposure::Uncertain`].
    #[must_use]
    pub const fn is_safe_to_retry(self) -> bool {
        match self.exposure {
            CommitExposure::NotExposed => self.status.is_retryable(),
            CommitExposure::Uncertain => false,
        }
    }

    /// Actionable [`FaultClass`], escalating [`CommitExposure::Uncertain`] to
    /// [`FaultClass::Integrity`] regardless of the underlying status code.
    pub const fn fault_class(self) -> FaultClass {
        match self.exposure {
            CommitExposure::Uncertain => FaultClass::Integrity,
            CommitExposure::NotExposed => self.status.fault_class(),
        }
    }
}

impl From<SettledCommitError> for UStatusCode {
    fn from(error: SettledCommitError) -> Self {
        error.status()
    }
}

#[cfg(not(charon))]
impl core::fmt::Display for SettledCommitError {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "commit refused with {}: {}", self.status, self.exposure)
    }
}

#[cfg(not(charon))]
impl core::error::Error for SettledCommitError {}

/// Linear custody refusal for a [`TxReservation`] or [`RxLease`].
///
/// When a foreign transport refuses a token issued by another origin,
/// [`Self::into_token`] recovers the intact token so the caller can return or
/// abort it at its issuing transport. For [`Tx::commit`](crate::Tx::commit)
/// failures, [`Self::exposure`] distinguishes pre-send refusals
/// ([`CommitExposure::NotExposed`]) from post-handoff failures where a
/// receiver may already have seen the frame ([`CommitExposure::Uncertain`]).
///
/// Converting via `From<LeaseError<T>> for SettledCommitError` (or
/// [`Self::settled`] / [`Self::into_settled`]) preserves both the nonzero
/// status and [`CommitExposure`]. Converting via `From<LeaseError<T>> for
/// UStatusCode` fails closed to non-retryable [`UStatusCode::UNKNOWN`]
/// whenever exposure is [`CommitExposure::Uncertain`].
#[must_use = "inspect the refusal status, exposure, or recover a foreign token"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct LeaseError<T> {
    status: UStatusCode,
    exposure: CommitExposure,
    token: Option<T>,
}

impl<T> LeaseError<T> {
    /// Construct a pre-exposure custody refusal with an explicit status and
    /// optional recovered token.
    ///
    /// A raw [`UStatusCode::OK`] is normalized fail-closed to [`UStatusCode::INTERNAL`].
    pub const fn new(status: UStatusCode, token: Option<T>) -> Self {
        Self {
            status: normalize_refusal(status),
            exposure: CommitExposure::NotExposed,
            token,
        }
    }

    /// Pre-exposure refusal where the token was consumed (stale local token,
    /// invalid length, closed route, or exhausted sequence).
    pub const fn consumed(status: UStatusCode) -> Self {
        Self::new(status, None)
    }

    /// Pre-exposure refusal where the intact foreign token is returned to the caller.
    pub const fn returned(status: UStatusCode, token: T) -> Self {
        Self::new(status, Some(token))
    }

    /// Post-handoff refusal where the reservation was consumed and a receiver
    /// may already have observed the frame ([`CommitExposure::Uncertain`]).
    ///
    /// A raw [`UStatusCode::OK`] is normalized fail-closed to [`UStatusCode::INTERNAL`].
    pub const fn uncertain(status: UStatusCode) -> Self {
        Self {
            status: normalize_refusal(status),
            exposure: CommitExposure::Uncertain,
            token: None,
        }
    }

    /// Actionable non-success status explaining why the custody transition was refused.
    ///
    /// Fails closed to non-retryable [`UStatusCode::UNKNOWN`] whenever exposure is
    /// [`CommitExposure::Uncertain`], matching `self.settled().status()` and
    /// `UStatusCode::from(self)`. For logging or telemetry of the underlying
    /// transport code, use `self.settled().raw_status_for_diagnostics()`.
    pub const fn status(&self) -> UStatusCode {
        match self.exposure {
            CommitExposure::NotExposed => self.status,
            CommitExposure::Uncertain => UStatusCode::UNKNOWN,
        }
    }

    /// Whether a receiver may have observed the frame before this refusal occurred.
    pub const fn exposure(&self) -> CommitExposure {
        self.exposure
    }

    /// Whether exposure is [`CommitExposure::Uncertain`] (callers must not retry).
    #[must_use]
    pub const fn is_uncertain(&self) -> bool {
        match self.exposure {
            CommitExposure::NotExposed => false,
            CommitExposure::Uncertain => true,
        }
    }

    /// Project this custody refusal into a [`SettledCommitError`], preserving
    /// both the nonzero status and [`CommitExposure`] without consuming any
    /// retained foreign token.
    pub const fn settled(&self) -> SettledCommitError {
        SettledCommitError::from_nonzero(
            NonZeroStatusCode::from_status_or_internal(self.status),
            self.exposure,
        )
    }

    /// Consume this custody refusal (dropping any retained foreign token) and
    /// return a [`SettledCommitError`] preserving both status and
    /// [`CommitExposure`].
    pub fn into_settled(self) -> SettledCommitError {
        self.settled()
    }

    /// Borrow the recovered foreign token, if any.
    #[must_use]
    pub const fn token(&self) -> Option<&T> {
        match &self.token {
            Some(token) => Some(token),
            None => None,
        }
    }

    /// Take ownership of the recovered foreign token, if any.
    #[must_use = "commit, abort, or release the recovered token at its issuer"]
    pub fn into_token(self) -> Option<T> {
        self.token
    }
}

impl LeaseError<TxReservation> {
    /// Reject a reservation: return it intact if foreign, consume it if local.
    pub(crate) fn rejected_tx(local_origin: TransportOrigin, reservation: TxReservation) -> Self {
        if reservation.origin() != local_origin {
            Self::returned(UStatusCode::FAILED_PRECONDITION, reservation)
        } else {
            Self::consumed(UStatusCode::FAILED_PRECONDITION)
        }
    }
}

impl LeaseError<RxLease> {
    /// Reject a lease: return it intact if foreign, consume it if local.
    pub(crate) fn rejected_rx(local_origin: TransportOrigin, loan: RxLease) -> Self {
        if loan.origin() != local_origin {
            Self::returned(UStatusCode::FAILED_PRECONDITION, loan)
        } else {
            Self::consumed(UStatusCode::FAILED_PRECONDITION)
        }
    }
}

impl<T> From<LeaseError<T>> for SettledCommitError {
    fn from(error: LeaseError<T>) -> Self {
        error.settled()
    }
}

impl<T> From<LeaseError<T>> for UStatusCode {
    fn from(error: LeaseError<T>) -> Self {
        error.status()
    }
}

#[cfg(not(charon))]
impl<T> core::fmt::Display for LeaseError<T> {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.exposure {
            CommitExposure::NotExposed => write!(f, "lease refused: {}", self.status),
            CommitExposure::Uncertain => {
                write!(f, "lease refused (exposure uncertain): {}", self.status)
            }
        }
    }
}

#[cfg(not(charon))]
impl<T: core::fmt::Debug> core::error::Error for LeaseError<T> {}

/// The custody state of one slot of a [`LeaseTable`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub enum LeaseState {
    /// Available for a new reservation.
    Free,
    /// Held by a sender's [`TxReservation`].
    Reserved,
    /// Committed and waiting for a receiver.
    Ready,
    /// Held by a receiver's [`RxLease`].
    Loaned,
}

impl PartialEq for LeaseState {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (LeaseState::Free, LeaseState::Free) => true,
            (LeaseState::Reserved, LeaseState::Reserved) => true,
            (LeaseState::Ready, LeaseState::Ready) => true,
            (LeaseState::Loaned, LeaseState::Loaned) => true,
            _ => false,
        }
    }
}

impl Eq for LeaseState {}

/// A sender's claim on one slot. It is consumed by one `commit` or `abort`:
///
/// ```compile_fail,E0277
/// fn cloneable<T: Clone>() {}
/// cloneable::<up_core::lease::TxReservation>();
/// ```
///
/// ```compile_fail,E0382
/// use up_core::frame::TransportOrigin;
/// use up_core::lease::TxReservation;
///
/// let held = TxReservation::issue(TransportOrigin(1), 0, 0, 16);
/// let moved = held;
/// assert_eq!(held.slot(), moved.slot());
/// ```
#[must_use = "commit or abort the reservation"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct TxReservation {
    is_local: bool,
    origin: TransportOrigin,
    slot: u32,
    generation: u64,
    capacity: u32,
}

impl TxReservation {
    /// Issue a reservation of `capacity` bytes.
    ///
    /// External tokens cannot authorize [`LeaseTable`] operations, even
    /// with fields identical to those of a currently held token.
    ///
    /// # Backend-Only Construction Contract
    ///
    /// This constructor is intended **only** for transport backend
    /// implementations (for example, a DMA ring or shared-memory pool that
    /// implements [`Tx`](crate::Tx) without embedding [`LeaseTable`]) and
    /// conformance tests exercising refusal of forged or stale tokens.
    ///
    /// Application callers must obtain reservations only from a transport's
    /// reserve methods and must never synthesize or duplicate a reservation
    /// from [`origin`](Self::origin), [`slot`](Self::slot),
    /// [`generation`](Self::generation) or [`capacity`](Self::capacity).
    /// Because a token is a checked name rather than an unforgeable
    /// capability, every transport backend must re-verify all four fields
    /// against its own authoritative slot record on every operation, and
    /// `unsafe` code must never rely on possession of a `TxReservation`.
    #[must_use = "hand the reservation to the sender"]
    pub const fn issue(
        origin: TransportOrigin,
        slot: u32,
        generation: u64,
        capacity: u32,
    ) -> TxReservation {
        TxReservation {
            is_local: false,
            origin,
            slot,
            generation,
            capacity,
        }
    }

    /// The transport instance that issued the reservation.
    #[must_use = "the issuing instance"]
    pub const fn origin(&self) -> TransportOrigin {
        self.origin
    }

    /// The slot index.
    #[must_use]
    pub const fn slot(&self) -> u32 {
        self.slot
    }

    /// The generation the slot had when it was reserved.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The reserved payload length in bytes.
    #[must_use]
    pub const fn capacity(&self) -> u32 {
        self.capacity
    }
}

/// A receiver's loan of one committed slot. It is consumed when the loan is
/// returned:
///
/// ```compile_fail,E0277
/// fn cloneable<T: Clone>() {}
/// cloneable::<up_core::lease::RxLease>();
/// ```
///
/// ```compile_fail,E0382
/// use up_core::frame::TransportOrigin;
/// use up_core::lease::RxLease;
///
/// let held = RxLease::issue(TransportOrigin(1), 0, 0);
/// let moved = held;
/// assert_eq!(held.slot(), moved.slot());
/// ```
#[must_use = "return the loan"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct RxLease {
    is_local: bool,
    origin: TransportOrigin,
    slot: u32,
    generation: u64,
}

impl RxLease {
    /// Issue a loan of one committed slot.
    ///
    /// External tokens cannot authorize [`LeaseTable`] operations, even
    /// with fields identical to those of a currently held token.
    ///
    /// # Backend-Only Construction Contract
    ///
    /// This constructor is intended **only** for transport backend
    /// implementations (for example, a DMA ring or shared-memory pool that
    /// implements [`Rx`](crate::Rx) without embedding [`LeaseTable`]) and
    /// conformance tests exercising refusal of forged or stale loans.
    ///
    /// Application callers must obtain loans only from a transport's receive
    /// methods and must never synthesize or duplicate a loan from
    /// [`origin`](Self::origin), [`slot`](Self::slot) or
    /// [`generation`](Self::generation). Because a token is a checked name
    /// rather than an unforgeable capability, every transport backend must
    /// re-verify all three fields against its own authoritative slot record on
    /// every operation, and `unsafe` code must never rely on possession of an
    /// `RxLease`.
    #[must_use = "hand the loan to the receiver"]
    pub const fn issue(origin: TransportOrigin, slot: u32, generation: u64) -> RxLease {
        RxLease {
            is_local: false,
            origin,
            slot,
            generation,
        }
    }

    /// The transport instance that issued the loan.
    #[must_use = "the issuing instance"]
    pub const fn origin(&self) -> TransportOrigin {
        self.origin
    }

    /// The slot index.
    #[must_use]
    pub const fn slot(&self) -> u32 {
        self.slot
    }

    /// The generation the slot had when it was reserved.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

/// The bookkeeping of one slot.
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
struct Cell {
    state: LeaseState,
    generation: u64,
    route: RouteHandle,
    capacity: u32,
    len: u32,
    sequence: u64,
}

/// The route of a slot that nobody holds. No operation reads it.
const NO_ROUTE: RouteHandle = RouteHandle::new(TransportOrigin(0), 0, 0);

/// A slot that has never been used.
const FRESH: Cell = Cell {
    state: LeaseState::Free,
    generation: 0,
    route: NO_ROUTE,
    capacity: 0,
    len: 0,
    sequence: 0,
};

/// Custody of `N` slots. It is neither `Copy` nor `Clone`, because a copy would
/// fork custody:
///
/// # Stack Budget
///
/// Inline size is `N * 40 + 16` bytes (`~96 B` for `N = 2`, `~176 B` for
/// `N = 4`, `~336 B` for `N = 8`). Prefer placing larger tables in `.bss` via
/// [`Self::EMPTY`].
///
/// ```compile_fail,E0599
/// let table = up_core::lease::LeaseTable::<4>::new(up_core::frame::TransportOrigin(1));
/// let fork = table.clone();
/// ```
#[must_use]
#[cfg_attr(not(charon), derive(Debug))]
pub struct LeaseTable<const N: usize> {
    origin: TransportOrigin,
    cells: [Cell; N],
    next_sequence: u64,
}

fn refused() -> UStatusCode {
    UStatusCode::from_code(UCode::FailedPrecondition)
}

/// Advance the full tenure tag. No slot is retired on either rollover.
fn recycled(cell: Cell) -> Cell {
    Cell {
        state: LeaseState::Free,
        generation: cell.generation.wrapping_add(1),
        route: NO_ROUTE,
        capacity: 0,
        len: 0,
        sequence: 0,
    }
}

/// The largest sequence: no eligible slot has it.
const NONE_READY: u64 = 0xFFFF_FFFF_FFFF_FFFF;

/// The sequence of `cell` when it is ready on `route` below `mark`, else
/// [`NONE_READY`].
fn ready_sequence(cell: &Cell, route: RouteHandle, mark: u64) -> u64 {
    if cell.state != LeaseState::Ready || cell.route != route || cell.sequence >= mark {
        return NONE_READY;
    }
    cell.sequence
}

impl<const N: usize> LeaseTable<N> {
    /// All-zero table at [`TransportOrigin(0)`](TransportOrigin), guaranteed to reside in `.bss`.
    /// Call [`Self::bind_origin_pristine`] once at boot before reserving any slot when a distinct
    /// origin is required.
    pub const EMPTY: Self = Self::new(TransportOrigin(0));

    /// All `N` slots start free at generation zero. Give each table a unique
    /// `origin`, including when rebuilding a table in place.
    #[must_use = "a new table"]
    pub const fn new(origin: TransportOrigin) -> LeaseTable<N> {
        LeaseTable {
            origin,
            cells: [FRESH; N],
            next_sequence: 0,
        }
    }

    /// Whether the table is still at its virgin `.bss` state (`TransportOrigin(0)`, zero commits,
    /// and every slot free at generation zero).
    #[must_use]
    pub fn is_pristine(&self) -> bool {
        if self.origin != TransportOrigin(0) || self.next_sequence != 0 {
            return false;
        }
        let mut index: usize = 0;
        while index < N {
            match self.cells.get(index) {
                Some(cell) => {
                    if cell.state != LeaseState::Free || cell.generation != 0 {
                        return false;
                    }
                }
                None => return false,
            }
            // `index < N <= usize::MAX`, so the increment never wraps.
            index = index.wrapping_add(1);
        }
        true
    }

    /// Bind a transport origin once on a virgin `.bss` table before any slot has been used.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] if an origin was already bound or any slot or sequence has
    /// been used.
    #[must_use = "handle a table that is no longer pristine"]
    pub fn bind_origin_pristine(&mut self, origin: TransportOrigin) -> Result<(), UStatusCode> {
        if !self.is_pristine() {
            return Err(refused());
        }
        self.origin = origin;
        Ok(())
    }

    /// The state of slot `slot`, or `None` past the last slot.
    #[must_use]
    pub fn state(&self, slot: usize) -> Option<LeaseState> {
        match self.cells.get(slot) {
            Some(cell) => Some(cell.state),
            None => None,
        }
    }

    /// The origin of the tokens this table issues.
    #[must_use = "the origin"]
    pub const fn origin(&self) -> TransportOrigin {
        self.origin
    }

    /// The mark for a drain that starts now. It leaves out every later commit.
    #[must_use = "pass the mark to the drain"]
    pub const fn drain_mark(&self) -> DrainMark {
        DrainMark(self.next_sequence)
    }

    /// The number of free slots.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        let mut count: usize = 0;
        let mut index: usize = 0;
        while index < N {
            if let Some(cell) = self.cells.get(index) {
                if cell.state == LeaseState::Free {
                    count = match count.checked_add(1) {
                        Some(next) => next,
                        None => return count,
                    };
                }
            }
            index = match index.checked_add(1) {
                Some(next) => next,
                None => return count,
            };
        }
        count
    }

    /// The first free slot, if any.
    fn first_free(&self) -> Option<usize> {
        let mut index: usize = 0;
        while index < N {
            match self.cells.get(index) {
                Some(cell) => {
                    if cell.state == LeaseState::Free {
                        return Some(index);
                    }
                }
                None => return None,
            }
            index = match index.checked_add(1) {
                Some(next) => next,
                None => return None,
            };
        }
        None
    }

    /// Claim the first free slot for `route` with a payload capacity of
    /// `capacity` bytes.
    ///
    /// # Errors
    ///
    /// [`UCode::ResourceExhausted`] when no slot is free (the table is
    /// unchanged), or [`UCode::OutOfRange`] when there are more than `2^32`
    /// slots.
    #[must_use = "commit or abort the reservation"]
    pub fn reserve(
        &mut self,
        route: RouteHandle,
        capacity: u32,
    ) -> Result<TxReservation, UStatusCode> {
        let index = match self.first_free() {
            Some(index) => index,
            None => return Err(UStatusCode::from_code(UCode::ResourceExhausted)),
        };
        let slot = match crate::platform::usize_to_u32(index) {
            Some(slot) => slot,
            None => return Err(UStatusCode::from_code(UCode::OutOfRange)),
        };
        let cell = match self.cells.get(index) {
            Some(cell) => *cell,
            None => return Err(UStatusCode::from_code(UCode::ResourceExhausted)),
        };
        self.store(
            slot,
            Cell {
                state: LeaseState::Reserved,
                generation: cell.generation,
                route,
                capacity,
                len: 0,
                sequence: 0,
            },
        );
        Ok(TxReservation {
            is_local: true,
            origin: self.origin,
            slot,
            generation: cell.generation,
            capacity,
        })
    }

    /// The slot of a live token: issued by this table, in range, in state
    /// `expected` and at the token's generation.
    fn live(
        &self,
        is_local: bool,
        origin: TransportOrigin,
        slot: u32,
        generation: u64,
        expected: LeaseState,
    ) -> Option<Cell> {
        if !is_local || origin != self.origin {
            return None;
        }
        match self.cells.get(slot as usize) {
            Some(cell) => {
                if cell.state == expected && cell.generation == generation {
                    Some(*cell)
                } else {
                    None
                }
            }
            None => None,
        }
    }

    /// A writer must match the original grant, including its exact capacity.
    /// RX leases have no capacity and continue to use the identity lookup.
    fn live_tx(&self, reservation: &TxReservation) -> Option<Cell> {
        match self.live(
            reservation.is_local,
            reservation.origin,
            reservation.slot,
            reservation.generation,
            LeaseState::Reserved,
        ) {
            Some(cell) if reservation.capacity == cell.capacity => Some(cell),
            _ => None,
        }
    }

    /// Store `cell` at `slot` (no effect past the last slot).
    fn store(&mut self, slot: u32, cell: Cell) {
        if let Some(target) = self.cells.get_mut(slot as usize) {
            *target = cell;
        }
    }

    /// The route and capacity of a live reservation.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign or capacity-mismatched reservation.
    #[must_use = "handle a stale reservation"]
    pub fn reserved(&self, reservation: &TxReservation) -> Result<(RouteHandle, u32), UStatusCode> {
        match self.live_tx(reservation) {
            Some(cell) => Ok((cell.route, cell.capacity)),
            None => Err(refused()),
        }
    }

    /// Commit a reservation with a payload of `len` bytes. The reservation is
    /// consumed locally. A foreign refusal returns it to the caller.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign or capacity-mismatched reservation (the
    /// table is unchanged). [`UCode::InvalidArgument`] when `len` exceeds the
    /// reserved capacity and [`UCode::ResourceExhausted`] when the commit
    /// sequence is spent; both return the slot to `Free`.
    #[must_use = "handle a refused commit"]
    pub fn commit(
        &mut self,
        reservation: TxReservation,
        len: u32,
    ) -> Result<(), LeaseError<TxReservation>> {
        let cell = match self.live_tx(&reservation) {
            Some(cell) => cell,
            None => return Err(LeaseError::rejected_tx(self.origin, reservation)),
        };
        if len > cell.capacity {
            self.store(reservation.slot, recycled(cell));
            return Err(LeaseError::consumed(UStatusCode::from_code(
                UCode::InvalidArgument,
            )));
        }
        let next = match self.next_sequence.checked_add(1) {
            Some(next) => next,
            None => {
                self.store(reservation.slot, recycled(cell));
                return Err(LeaseError::consumed(UStatusCode::from_code(
                    UCode::ResourceExhausted,
                )));
            }
        };
        self.store(
            reservation.slot,
            Cell {
                state: LeaseState::Ready,
                generation: cell.generation,
                route: cell.route,
                capacity: cell.capacity,
                len,
                sequence: self.next_sequence,
            },
        );
        self.next_sequence = next;
        Ok(())
    }

    /// Abort a reservation: its slot returns to `Free` at the next generation.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign or capacity-mismatched reservation (the
    /// table is unchanged).
    #[must_use = "handle a stale reservation"]
    pub fn abort(&mut self, reservation: TxReservation) -> Result<(), LeaseError<TxReservation>> {
        match self.live_tx(&reservation) {
            Some(cell) => {
                self.store(reservation.slot, recycled(cell));
                Ok(())
            }
            None => Err(LeaseError::rejected_tx(self.origin, reservation)),
        }
    }

    /// The oldest slot ready on `route` below sequence `mark` in one `O(N)` pass.
    fn oldest_ready(&self, route: RouteHandle, mark: u64) -> Option<usize> {
        let mut best_seq: u64 = NONE_READY;
        let mut best_idx: Option<usize> = None;
        let mut index: usize = 0;
        while index < N {
            if let Some(cell) = self.cells.get(index) {
                let sequence = ready_sequence(cell, route, mark);
                if sequence < best_seq {
                    best_seq = sequence;
                    best_idx = Some(index);
                }
            }
            // `index < N <= usize::MAX`, so the increment never wraps.
            index = index.wrapping_add(1);
        }
        best_idx
    }

    /// Loan the oldest slot of `route` that was committed before `mark` was
    /// taken, or `None` when there is none. The table is then unchanged.
    #[must_use = "release the loan"]
    pub fn take_ready(&mut self, route: RouteHandle, mark: DrainMark) -> Option<RxLease> {
        let index = match self.oldest_ready(route, mark.0) {
            Some(index) => index,
            None => return None,
        };
        let slot = match crate::platform::usize_to_u32(index) {
            Some(slot) => slot,
            None => return None,
        };
        let cell = match self.cells.get(index) {
            Some(cell) => *cell,
            None => return None,
        };
        self.store(
            slot,
            Cell {
                state: LeaseState::Loaned,
                generation: cell.generation,
                route: cell.route,
                capacity: cell.capacity,
                len: cell.len,
                sequence: cell.sequence,
            },
        );
        Some(RxLease {
            is_local: true,
            origin: self.origin,
            slot,
            generation: cell.generation,
        })
    }

    /// The committed payload length of a live loan.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    #[must_use = "handle a stale loan"]
    pub fn ready_len(&self, loan: &RxLease) -> Result<u32, UStatusCode> {
        match self.live(
            loan.is_local,
            loan.origin,
            loan.slot,
            loan.generation,
            LeaseState::Loaned,
        ) {
            Some(cell) => Ok(cell.len),
            None => Err(refused()),
        }
    }

    /// The route, reserved extent, and committed payload length of a live loan.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    #[must_use = "handle a stale loan"]
    pub fn loaned(&self, loan: &RxLease) -> Result<(RouteHandle, u32, u32), UStatusCode> {
        match self.live(
            loan.is_local,
            loan.origin,
            loan.slot,
            loan.generation,
            LeaseState::Loaned,
        ) {
            Some(cell) => Ok((cell.route, cell.capacity, cell.len)),
            None => Err(refused()),
        }
    }

    /// Hand a loan back unread. The slot is `Ready` again at its original
    /// sequence, so the frame keeps its place in the queue.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan (the table
    /// is unchanged).
    #[must_use = "handle a stale loan"]
    pub fn unloan(&mut self, loan: RxLease) -> Result<(), LeaseError<RxLease>> {
        match self.live(
            loan.is_local,
            loan.origin,
            loan.slot,
            loan.generation,
            LeaseState::Loaned,
        ) {
            Some(cell) => {
                self.store(
                    loan.slot,
                    Cell {
                        state: LeaseState::Ready,
                        generation: cell.generation,
                        route: cell.route,
                        capacity: cell.capacity,
                        len: cell.len,
                        sequence: cell.sequence,
                    },
                );
                Ok(())
            }
            None => Err(LeaseError::rejected_rx(self.origin, loan)),
        }
    }

    /// Release a loan: its slot returns to `Free` at the next generation.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan (the table
    /// is unchanged).
    #[must_use = "handle a stale loan"]
    pub fn release(&mut self, loan: RxLease) -> Result<(), LeaseError<RxLease>> {
        match self.live(
            loan.is_local,
            loan.origin,
            loan.slot,
            loan.generation,
            LeaseState::Loaned,
        ) {
            Some(cell) => {
                self.store(loan.slot, recycled(cell));
                Ok(())
            }
            None => Err(LeaseError::rejected_rx(self.origin, loan)),
        }
    }
    /// Drop the frame in `slot` if it is ready on `route`, and free the slot.
    /// Returns whether it did. A transport uses this to empty a route that it
    /// closes; slots that somebody holds are left alone.
    pub fn discard(&mut self, slot: u32, route: RouteHandle) -> bool {
        let cell = match self.cells.get(slot as usize) {
            Some(cell) => *cell,
            None => return false,
        };
        let queued = cell.state == LeaseState::Ready && cell.route == route;
        if queued {
            self.store(slot, recycled(cell));
        }
        queued
    }

    /// Recycle every slot back to [`LeaseState::Free`] at its next generation,
    /// invalidating every previously issued reservation and loan.
    pub fn clear_all(&mut self) {
        let mut index: usize = 0;
        while index < N {
            if let Some(cell) = self.cells.get_mut(index) {
                *cell = recycled(*cell);
            }
            // `index < N <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
    }
}

/// `Hash` for [`LeaseState`], which has a written-out `PartialEq`.
#[cfg(not(charon))]
impl core::hash::Hash for LeaseState {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollover_preserves_credit_and_rejects_stale_names() -> Result<(), UStatusCode> {
        let origin = TransportOrigin(1);
        let route = RouteHandle::new(origin, 0, 0);
        for boundary in [u64::from(u32::MAX), u64::MAX] {
            let mut table = LeaseTable::<1>::new(origin);
            table.cells.first_mut().ok_or_else(refused)?.generation = boundary;
            let old = table.reserve(route, 4)?;
            assert_eq!(old.generation(), boundary);
            table.abort(old).map_err(|e| e.status())?;
            assert_eq!(table.free_slots(), 1);
            let tx = table.reserve(route, 4)?;
            let next = boundary.wrapping_add(1);
            assert_eq!(tx.generation(), next);
            // Only this private test can fabricate a table-issued token.
            let local = |generation, capacity| TxReservation {
                is_local: true,
                origin,
                slot: 0,
                generation,
                capacity,
            };
            for stale in [
                local(boundary, 4),
                local(next, 3),
                TxReservation::issue(origin, 0, next, 4),
            ] {
                assert!(table.commit(stale, 4).is_err());
                assert_eq!(table.reserved(&tx)?, (route, 4));
            }
            table.commit(tx, 4).map_err(|e| e.status())?;
            let rx = table
                .take_ready(route, table.drain_mark())
                .ok_or_else(refused)?;
            assert!(table
                .release(RxLease {
                    is_local: true,
                    origin,
                    slot: 0,
                    generation: boundary
                })
                .is_err());
            assert!(table.release(RxLease::issue(origin, 0, next)).is_err());
            table.release(rx).map_err(|e| e.status())?;
            assert_eq!(table.free_slots(), 1);
        }
        Ok(())
    }
}
