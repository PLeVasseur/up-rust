// SPDX-License-Identifier: Apache-2.0
//! What a transport implements behind the guards of the owned and zero-copy capabilities.
//!
//! Applications do not need this module. They hold guards ([`OwnedReservation`], [`WriteLoan`],
//! [`ReadLoan`]), and the guards call these ports.
//!
//! | A transport | does this |
//! |---|---|
//! | admits a frame | issue a [`ReservationTicket`] or a [`LoanToken`], record its key, and wrap it with [`owned_reservation`], [`write_loan`] or [`read_loan`] |
//! | is called back by a guard | look the key up, and refuse a token that it did not issue or that is already consumed |
//!
//! Tokens are move-only, and each call to `try_issue` gives a new non-wrapping key for the whole
//! process. A token of another transport, a stale one and an invented one therefore never match a
//! record. `Debug` always redacts live token keys.

use std::fmt;
use std::mem::MaybeUninit;
use std::sync::Arc;
#[cfg(not(target_has_atomic = "64"))]
use std::sync::Mutex;
#[cfg(target_has_atomic = "64")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicU8, Ordering};

use up_core::{RouteHandle, UCode};

use super::BoxFuture;
use super::classic::ListenerId;
use super::error::{CommitError, OwnedSendError};
use super::owned::{CommitReceipt, OwnedFrame, OwnedReservation, UOwnedTransport};
use super::zero_copy::{LoanRequest, ReadLoan, UZeroCopyByteTransport, WriteLoan, ZeroCopyDomain};
use crate::attributes::UAttributes;
use crate::status::UStatus;

/// Transport-owned revocation hook backing a [`ListenerGuard`].
///
/// Transports implementing [`UTransport::register_listener`](super::UTransport::register_listener)
/// supply an `Arc<dyn ListenerHandle>` to [`listener_guard`]. No cooperative async scheduler lives
/// in `up-rust`; transports manage their own delivery and cleanup.
pub trait ListenerHandle: Send + Sync {
    /// Synchronously revokes registration `id`.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` when `id` is already revoked, or another transport refusal.
    fn revoke(&self, id: ListenerId) -> Result<(), UStatus>;

    /// Asynchronously unregisters `id` and waits for transport-side teardown if applicable.
    ///
    /// Defaults to calling [`Self::revoke`] lazily when polled.
    fn unregister(&self, id: ListenerId) -> BoxFuture<'_, Result<(), UStatus>> {
        Box::pin(async move { self.revoke(id) })
    }
}

const GUARD_ACTIVE: u8 = 0;
const GUARD_UNREGISTERING: u8 = 1;
const GUARD_INACTIVE: u8 = 2;

struct UnregisterRollback<'a> {
    guard: &'a ListenerGuard,
    armed: bool,
}

impl Drop for UnregisterRollback<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.guard.state.compare_exchange(
                GUARD_UNREGISTERING,
                GUARD_ACTIVE,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
}

/// RAII handle for one listener registration returned by
/// [`UTransport::register_listener`](super::UTransport::register_listener).
///
/// Dropping the guard invokes [`ListenerHandle::revoke`] once. Explicit [`Self::revoke`] or
/// [`Self::unregister`] revokes early; subsequent calls return `NOT_FOUND`.
///
/// [`Self::unregister`] is cancellation-safe: dropping a pending future before backend teardown
/// completes restores the active state so retries, [`Self::revoke`], or dropping the guard still
/// revokes the registration instead of leaking it.
///
/// ```compile_fail,E0599
/// fn duplicate(guard: up_rust::ListenerGuard) -> (up_rust::ListenerGuard, up_rust::ListenerGuard) {
///     (guard.clone(), guard)
/// }
/// ```
#[must_use = "dropping a listener guard unregisters the listener"]
pub struct ListenerGuard {
    id: ListenerId,
    state: AtomicU8,
    handle: Arc<dyn ListenerHandle>,
}

impl ListenerGuard {
    /// Returns the diagnostic registration identifier.
    #[must_use]
    pub const fn id(&self) -> ListenerId {
        self.id
    }

    /// Synchronously revokes the registration.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` if this guard was already revoked or unregistered, `FAILED_PRECONDITION` if an
    /// asynchronous [`Self::unregister`] is currently in flight, otherwise the transport's refusal.
    pub fn revoke(&self) -> Result<(), UStatus> {
        match self.state.compare_exchange(
            GUARD_ACTIVE,
            GUARD_INACTIVE,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => self.handle.revoke(self.id).map_err(UStatus::for_refusal),
            Err(GUARD_UNREGISTERING) => Err(UStatus::fail(
                UCode::FailedPrecondition,
                "listener unregistration already in progress",
            )),
            Err(_) => Err(UStatus::from_code(UCode::NotFound)),
        }
    }

    /// Asynchronously unregisters the listener with cancellation-safe rollback.
    ///
    /// An unpolled future has no effect. If the returned future is dropped while pending or the
    /// transport returns a non-`NOT_FOUND` refusal, the guard remains active so retrying
    /// [`Self::unregister`], calling [`Self::revoke`], or dropping the guard revokes the
    /// registration without leaking it.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` if this guard was already revoked or unregistered, `FAILED_PRECONDITION` if
    /// another `unregister` is currently in flight, otherwise the transport's refusal.
    pub async fn unregister(&self) -> Result<(), UStatus> {
        match self.state.compare_exchange(
            GUARD_ACTIVE,
            GUARD_UNREGISTERING,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {}
            Err(GUARD_UNREGISTERING) => {
                return Err(UStatus::fail(
                    UCode::FailedPrecondition,
                    "listener unregistration already in progress",
                ));
            }
            Err(_) => return Err(UStatus::from_code(UCode::NotFound)),
        }
        let mut rollback = UnregisterRollback {
            guard: self,
            armed: true,
        };
        let result = self
            .handle
            .unregister(self.id)
            .await
            .map_err(UStatus::for_refusal);
        match &result {
            Ok(()) => {
                rollback.armed = false;
                self.state.store(GUARD_INACTIVE, Ordering::Release);
            }
            Err(status) if status.canonical_code() == Some(UCode::NotFound) => {
                rollback.armed = false;
                self.state.store(GUARD_INACTIVE, Ordering::Release);
            }
            Err(_) => {}
        }
        result
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if self.state.swap(GUARD_INACTIVE, Ordering::AcqRel) != GUARD_INACTIVE {
            let _ = self.handle.revoke(self.id);
        }
    }
}

impl fmt::Debug for ListenerGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListenerGuard")
            .field("id", &self.id)
            .field(
                "active",
                &(self.state.load(Ordering::Acquire) != GUARD_INACTIVE),
            )
            .finish()
    }
}

/// Wraps a transport-issued [`ListenerId`] and revocation handle into a [`ListenerGuard`].
pub fn listener_guard(id: ListenerId, handle: Arc<dyn ListenerHandle>) -> ListenerGuard {
    ListenerGuard {
        id,
        state: AtomicU8::new(GUARD_ACTIVE),
        handle,
    }
}

/// Identity issuance never recycles a value.
#[derive(Debug)]
pub enum Identity {}
/// Metrics saturate and cannot issue identities.
#[derive(Debug)]
pub enum Metric {}
/// Portable counter with disjoint identity and metric operations.
/// ```compile_fail,E0599
/// let _=up_rust::transport::spi::CounterU64::metric(0).issue_nonzero();
/// ```
/// ```compile_fail,E0599
/// up_rust::transport::spi::CounterU64::new(1).saturating_add(1);
/// ```
pub struct CounterU64<Use = Identity>(
    #[cfg(target_has_atomic = "64")] AtomicU64,
    #[cfg(not(target_has_atomic = "64"))] Mutex<u64>,
    std::marker::PhantomData<Use>,
);
impl<U> fmt::Debug for CounterU64<U> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CounterU64(..)")
    }
}
impl<U> CounterU64<U> {
    const fn from_value(initial: u64) -> Self {
        Self(
            #[cfg(target_has_atomic = "64")]
            AtomicU64::new(initial),
            #[cfg(not(target_has_atomic = "64"))]
            Mutex::new(initial),
            std::marker::PhantomData,
        )
    }
    /// Reads the current value without publishing unrelated data.
    ///
    /// # Errors
    ///
    /// `INTERNAL` if the fallback mutex on targets without 64-bit atomics is poisoned.
    #[cfg_attr(
        target_has_atomic = "64",
        expect(
            clippy::unnecessary_wraps,
            reason = "targets without 64-bit atomics refuse a poisoned mutex fail-closed"
        )
    )]
    pub fn load(&self) -> Result<u64, UStatus> {
        #[cfg(target_has_atomic = "64")]
        {
            Ok(self.0.load(Ordering::Relaxed))
        }
        #[cfg(not(target_has_atomic = "64"))]
        {
            self.0
                .lock()
                .map(|guard| *guard)
                .map_err(|_| UStatus::from(UCode::Internal))
        }
    }
}
impl CounterU64<Metric> {
    /// Initializes a saturating metric.
    #[must_use]
    pub const fn metric(initial: u64) -> Self {
        Self::from_value(initial)
    }
    /// Increases this metric without wrapping.
    ///
    /// # Errors
    ///
    /// `INTERNAL` if the fallback mutex on targets without 64-bit atomics is poisoned.
    pub fn saturating_add(&self, delta: u64) -> Result<(), UStatus> {
        if delta == 0 {
            return Ok(());
        }
        #[cfg(target_has_atomic = "64")]
        {
            let mut cur = self.0.load(Ordering::Relaxed);
            loop {
                let updated = cur.saturating_add(delta);
                match self.0.compare_exchange_weak(
                    cur,
                    updated,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return Ok(()),
                    Err(observed) => cur = observed,
                }
            }
        }
        #[cfg(not(target_has_atomic = "64"))]
        {
            let mut guard = self.0.lock().map_err(|_| UStatus::from(UCode::Internal))?;
            *guard = guard.saturating_add(delta);
            Ok(())
        }
    }
}
impl CounterU64 {
    /// Initializes an issuer. Zero denotes permanent exhaustion.
    #[must_use]
    pub const fn new(initial: u64) -> Self {
        Self::from_value(initial)
    }
    /// Issues the next non-zero `u64` identifier without ever wrapping.
    ///
    /// Stores `0` as the permanent exhaustion sentinel once `u64::MAX` has been issued.
    ///
    /// # Errors
    /// The issuer has exhausted its space.
    pub fn issue_nonzero(&self) -> Result<u64, UStatus> {
        #[cfg(target_has_atomic = "64")]
        {
            let mut cur = self.0.load(Ordering::Relaxed);
            loop {
                if cur == 0 {
                    return Err(UStatus::fail(
                        UCode::ResourceExhausted,
                        "identity space exhausted",
                    ));
                }
                let updated = cur.checked_add(1).unwrap_or(0);
                match self.0.compare_exchange_weak(
                    cur,
                    updated,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(issued) => return Ok(issued),
                    Err(observed) => cur = observed,
                }
            }
        }
        #[cfg(not(target_has_atomic = "64"))]
        {
            let mut guard = self.0.lock().map_err(|_| UStatus::from(UCode::Internal))?;
            let cur = *guard;
            if cur == 0 {
                return Err(UStatus::fail(
                    UCode::ResourceExhausted,
                    "identity space exhausted",
                ));
            }
            *guard = cur.checked_add(1).unwrap_or(0);
            Ok(cur)
        }
    }
}

impl Default for CounterU64<Metric> {
    fn default() -> Self {
        CounterU64::metric(0)
    }
}

/// The next key. `0` is the exhaustion sentinel after issuing `u64::MAX`.
static NEXT_KEY: CounterU64 = CounterU64::new(1);

/// Issues the next non-zero `u64` identifier without ever wrapping.
pub(crate) fn issue_nonzero_u64(next: &CounterU64) -> Result<u64, UStatus> {
    next.issue_nonzero()
}

/// Names one owned reservation.
///
/// ```compile_fail,E0451
/// // The fields are private, so a ticket cannot be invented.
/// let forged = up_rust::transport::spi::ReservationTicket { key: 1, payload_len: Some(4) };
/// ```
///
/// ```compile_fail,E0599
/// use up_rust::transport::spi::ReservationTicket;
/// // Custody moves, so a ticket cannot be duplicated.
/// fn fork(ticket: ReservationTicket) -> (ReservationTicket, ReservationTicket) {
///     (ticket.clone(), ticket)
/// }
/// ```
#[derive(PartialEq, Eq)]
#[must_use = "record the key and wrap the ticket with owned_reservation"]
pub struct ReservationTicket {
    key: u64,
    payload_len: Option<usize>,
}

impl ReservationTicket {
    /// A ticket for a payload of up to `payload_len` bytes, with a new non-wrapping key.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` once the process-wide `u64` key space is exhausted.
    pub fn try_issue(payload_len: Option<usize>) -> Result<Self, UStatus> {
        Ok(ReservationTicket {
            key: issue_nonzero_u64(&NEXT_KEY)?,
            payload_len,
        })
    }

    /// The key that the transport records.
    #[must_use]
    pub fn key(&self) -> u64 {
        self.key
    }

    /// The reserved payload length.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.payload_len
    }
}

impl fmt::Debug for ReservationTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReservationTicket")
            .field("payload_len", &self.payload_len)
            .field("key", &"<redacted>")
            .finish()
    }
}

/// Names one loaned slot during one tenure.
///
/// ```compile_fail,E0451
/// // The fields are private, so a token cannot be invented.
/// let forged = up_rust::transport::spi::LoanToken { slot: 0, generation: 0, key: 1 };
/// ```
///
/// ```compile_fail,E0599
/// use up_rust::transport::spi::LoanToken;
/// // Custody moves, so a token cannot be duplicated.
/// fn fork(token: LoanToken) -> (LoanToken, LoanToken) {
///     (token.clone(), token)
/// }
/// ```
#[derive(PartialEq, Eq)]
#[must_use = "record the key and wrap the token with write_loan or read_loan"]
pub struct LoanToken {
    slot: u32,
    generation: u64,
    key: u64,
}

impl LoanToken {
    /// A token for `slot` at `generation`, with a new non-wrapping key.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` once the process-wide `u64` key space is exhausted.
    pub fn try_issue(slot: u32, generation: u64) -> Result<Self, UStatus> {
        Ok(LoanToken {
            slot,
            generation,
            key: issue_nonzero_u64(&NEXT_KEY)?,
        })
    }

    /// The slot index.
    #[must_use]
    pub fn slot(&self) -> u32 {
        self.slot
    }

    /// The generation that the slot had when it was loaned.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The key that the transport records.
    #[must_use]
    pub fn key(&self) -> u64 {
        self.key
    }
}

impl fmt::Debug for LoanToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoanToken")
            .field("slot", &self.slot)
            .field("generation", &self.generation)
            .field("key", &"<redacted>")
            .finish()
    }
}

/// A failed return or adoption, distinguishing live custody from a spent token.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "inspect custody before retrying or recording return debt"]
pub struct TokenRefused {
    /// Why the transport refused.
    pub status: UStatus,
    /// `Some` only if the original token is definitely still live. On ambiguous
    /// release the adapter quarantines the slot, reports the fault and returns
    /// `None`. It must never issue another physical release for the spent token.
    pub token: Option<LoanToken>,
}

impl fmt::Display for TokenRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "loan token refused with {}",
            self.status.as_refusal_display()
        )
    }
}

/// Why a transport did not run a fill closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FillRefused {
    /// The route lets a slot be written only once.
    WriteOnce,
    /// Any other refusal.
    Status(UStatus),
}

impl fmt::Display for FillRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FillRefused::WriteOnce => f.write_str("the slot can be written only once"),
            FillRefused::Status(status) => {
                write!(f, "fill refused with {}", status.as_refusal_display())
            }
        }
    }
}

impl std::error::Error for FillRefused {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Status(status) => Some(if status.is_ok() {
                &*crate::status::INTERNAL_REFUSAL
            } else {
                status
            }),
            Self::WriteOnce => None,
        }
    }
}

/// The transport side of [`OwnedReservation`].
pub trait ReservationPort: Send + Sync {
    /// Takes the frame over and consumes the ticket. [`OwnedReservation::commit`] has already checked
    /// that the payload matches the ticket.
    ///
    /// # Errors
    ///
    /// The refusal, with the unchanged frame. `FAILED_PRECONDITION` for a ticket that is unknown or
    /// already consumed, which leaves every open reservation as it was.
    fn commit_reserved(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'_>, OwnedSendError>;
    /// As the borrowed commit, with independently owned completion state.
    ///
    /// # Errors
    /// Returns the same refusal as the borrowed operation.
    fn commit_reserved_owned(
        self: std::sync::Arc<Self>,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError>;

    /// Releases a reservation. An unknown ticket is ignored.
    fn abort_reserved(&self, ticket: ReservationTicket);
}

/// Append-only access to a transport's uninitialized payload region.
///
/// A writer can only advance the initialized prefix by writing bytes. There is
/// no raw view, seek, length setter or public constructor. [`Self::initialize`]
/// lends a fresh cursor for one callback and owns the final length check.
///
/// ```compile_fail,E0308
/// fn lie(loan: up_rust::WriteLoan<'_>) {
///     let _ = loan.fill_uninit(|_| Ok::<usize, ()>(12));
/// }
/// ```
///
/// ```compile_fail,E0616
/// fn forge(cursor: &mut up_rust::UninitWriteCursor<'_>) {
///     cursor.written = 24;
/// }
/// ```
pub struct UninitWriteCursor<'a> {
    slot: Region<'a>,
    written: usize,
    overrun: Option<usize>,
    complete: bool,
}

impl fmt::Debug for UninitWriteCursor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UninitWriteCursor")
            .field("filled_len", &self.written)
            .field("remaining", &self.remaining())
            .finish_non_exhaustive()
    }
}

impl UninitWriteCursor<'_> {
    /// Adapter entry point for the exact reserved region. On success the entire
    /// region is initialized, including the zeroed tail. On refusal, overflow
    /// or unwind the region is wiped. The caller still owns the grant.
    ///
    /// The callback is generic over the private borrow so it cannot exchange
    /// this cursor with one for a different region.
    #[must_use]
    pub fn initialize(
        slot: &mut [MaybeUninit<u8>],
        fill: &mut dyn FnMut(&mut UninitWriteCursor<'_>) -> bool,
    ) -> Option<usize> {
        Self::run(Region::Raw(slot), fill)
    }
    /// Lend initialized storage with the same sticky overflow and wipe rules.
    #[must_use]
    pub fn initialize_initialized(
        slot: &mut [u8],
        fill: &mut dyn FnMut(&mut UninitWriteCursor<'_>) -> bool,
    ) -> Option<usize> {
        Self::run(Region::Initialized(slot), fill)
    }
    fn run(
        slot: Region<'_>,
        fill: &mut dyn FnMut(&mut UninitWriteCursor<'_>) -> bool,
    ) -> Option<usize> {
        let mut cursor = UninitWriteCursor {
            slot,
            written: 0,
            overrun: None,
            complete: false,
        };
        if !fill(&mut cursor) || cursor.overrun.is_some() {
            return None;
        }
        cursor.slot.clear(cursor.written)?;
        cursor.complete = true;
        Some(cursor.written)
    }

    /// Length of the initialized prefix.
    #[must_use]
    pub fn filled_len(&self) -> usize {
        self.written
    }

    /// Number of bytes still available to the writer.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.slot.len().saturating_sub(self.written)
    }

    fn append(&mut self, count: usize, source: Option<&[u8]>) -> Result<(), UStatus> {
        if self.overrun.is_some() {
            return Err(UCode::InvalidArgument.into());
        }
        let end = self.written.checked_add(count);
        let Some(end) = end.filter(|n| *n <= self.slot.len()) else {
            self.overrun = end.or(Some(usize::MAX));
            return Err(UCode::InvalidArgument.into());
        };
        let range = self.written..end;
        match &mut self.slot {
            Region::Raw(raw) => {
                let out = raw.get_mut(range).ok_or(UCode::Internal)?;
                if let Some(bytes) = source {
                    for (dst, src) in out.iter_mut().zip(bytes) {
                        dst.write(*src);
                    }
                } else {
                    out.fill(MaybeUninit::new(0));
                }
            }
            Region::Initialized(buf) => {
                let out = buf.get_mut(range).ok_or(UCode::Internal)?;
                if let Some(bytes) = source {
                    out.copy_from_slice(bytes);
                } else {
                    out.fill(0);
                }
            }
        }
        self.written = end;
        Ok(())
    }

    /// Appends one byte.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] on overflow. Overflow invalidates this attempt.
    pub fn put_u8(&mut self, byte: u8) -> Result<(), UStatus> {
        self.put_slice(&[byte])
    }

    /// Appends all of `bytes` in order.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] on overflow. Overflow invalidates this attempt.
    pub fn put_slice(&mut self, bytes: &[u8]) -> Result<(), UStatus> {
        self.append(bytes.len(), Some(bytes))
    }

    /// Appends initialized zero bytes, including explicit padding.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] on overflow. Overflow invalidates this attempt.
    pub fn put_zeros(&mut self, count: usize) -> Result<(), UStatus> {
        self.append(count, None)
    }
}

enum Region<'a> {
    Raw(&'a mut [MaybeUninit<u8>]),
    Initialized(&'a mut [u8]),
}
impl Region<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Raw(v) => v.len(),
            Self::Initialized(v) => v.len(),
        }
    }
    fn clear(&mut self, start: usize) -> Option<()> {
        match self {
            Self::Raw(v) => {
                let tail = v.get_mut(start..)?;
                tail.fill(MaybeUninit::new(0));
                core::hint::black_box(&mut *tail);
                core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
            }
            Self::Initialized(v) => zeroize::Zeroize::zeroize(v.get_mut(start..)?),
        }
        Some(())
    }
}

/// Append-only adapter interface. Any overflow permanently invalidates this attempt.
pub trait ByteSink {
    /// Successfully initialized prefix.
    fn filled_len(&self) -> usize;
    /// Space left in this grant.
    fn remaining(&self) -> usize;
    /// First attempted extent beyond the reservation.
    fn overrun(&self) -> Option<usize>;
    /// Append all bytes.
    /// # Errors
    /// The write exceeds the available space.
    fn put_slice(&mut self, bytes: &[u8]) -> Result<(), UStatus>;
    /// Append initialized padding.
    /// # Errors
    /// The write exceeds the available space.
    fn put_zeros(&mut self, count: usize) -> Result<(), UStatus>;
    /// Append one byte.
    /// # Errors
    /// The write exceeds the available space.
    fn put_u8(&mut self, byte: u8) -> Result<(), UStatus> {
        self.put_slice(&[byte])
    }
}
impl ByteSink for UninitWriteCursor<'_> {
    fn filled_len(&self) -> usize {
        self.filled_len()
    }
    fn remaining(&self) -> usize {
        self.remaining()
    }
    fn overrun(&self) -> Option<usize> {
        self.overrun
    }
    fn put_slice(&mut self, b: &[u8]) -> Result<(), UStatus> {
        self.put_slice(b)
    }
    fn put_zeros(&mut self, n: usize) -> Result<(), UStatus> {
        self.put_zeros(n)
    }
}
impl Drop for UninitWriteCursor<'_> {
    fn drop(&mut self) {
        if !self.complete {
            let _ = self.slot.clear(0);
        }
    }
}

/// The transport side of [`WriteLoan`], [`FilledLoan`](super::FilledLoan) and [`ReadLoan`].
///
/// A token that is unknown, or that is already consumed, is refused with `FAILED_PRECONDITION` and
/// changes nothing.
pub trait LoanPort: Send + Sync {
    /// Lends the payload bytes of a transmit slot to `fill`, exactly once.
    ///
    /// The slice has exactly the reserved length, at the route's alignment, and is all zero in the
    /// first call of a tenure: no byte of an earlier frame may be visible. Hold no lock while `fill`
    /// runs, because it may call back into the transport. When `fill` panics, the slot must stay
    /// abortable, since the guard then aborts it.
    ///
    /// # Errors
    ///
    /// [`FillRefused`], without having called `fill`.
    fn fill_slot(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused>;

    /// Lends a payload through [`UninitWriteCursor::initialize`] exactly once.
    /// Pass the supplied writer directly to that function. Accept only the
    /// initialized length it returns. Never convert or publish on `None`.
    /// Initialize any metadata, alignment gap and backing bytes outside the
    /// payload separately. Restore an abortable grant before propagating a panic.
    /// Hold no lock across the callback.
    ///
    /// # Errors
    ///
    /// [`FillRefused`] without publication. Return `UNIMPLEMENTED` only before
    /// lending any bytes, so [`WriteLoan::write_all`] can use initialized fill.
    fn fill_slot_uninit(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut dyn ByteSink) -> bool,
    ) -> Result<usize, FillRefused> {
        let _ = (token, fill);
        Err(FillRefused::Status(UStatus::from_code(
            UCode::Unimplemented,
        )))
    }

    /// Publishes a slot. `written` is the payload length to publish, present exactly when a payload was
    /// reserved and no longer than the reservation. The token is consumed in every case.
    /// Return `Ready` on synchronous success or `Pending` with an issue/cancel
    /// witness. A refusal after possible publication must carry `Exposure::Uncertain`.
    ///
    /// # Errors
    ///
    /// The refusal, and whether a receiver may have seen the frame.
    fn commit_slot(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'_>, CommitError>;
    /// As the borrowed commit, with independently owned completion state.
    ///
    /// # Errors
    /// Returns the same refusal as the borrowed operation.
    fn commit_slot_owned(
        self: std::sync::Arc<Self>,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError>;

    /// Gives up a transmit slot. Wipe it before it is loaned again. An unknown token is ignored.
    fn abort_slot(&self, token: LoanToken);

    /// Shows the payload of a received slot to `visit`, exactly once: `None` for an absent payload and
    /// `Some(&[])` for an empty one. Nested and concurrent calls must all see the whole payload.
    ///
    /// # Errors
    ///
    /// A refusal, without having called `visit`.
    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus>;

    /// Takes a received slot back.
    ///
    /// # Errors
    ///
    /// [`TokenRefused`], with a live token only when physical return can be retried.
    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused>;

    /// Records a refused received-slot token as an independently serviceable return debt.
    ///
    /// Called only from terminal drop paths after [`return_slot`](Self::return_slot) refused.
    /// Implementations must retain custody identity in pre-reserved storage without spinning
    /// or reclaiming the slot until physical return completes.
    fn defer_return_slot(&self, token: LoanToken);

    /// Takes over a received slot from a transport of the same domain, and queues it for the receivers
    /// of `route` without copying. `token` is the one that the other transport issued.
    ///
    /// # Errors
    ///
    /// [`TokenRefused`], with a live token only if the source still owns the loan. A
    /// transport that cannot adopt keeps this default, which refuses with `UNIMPLEMENTED`.
    fn adopt_slot(
        &self,
        domain: ZeroCopyDomain,
        token: LoanToken,
        route: RouteHandle,
    ) -> Result<(), TokenRefused> {
        let _ = (domain, route);
        let status = UStatus::fail(UCode::Unimplemented, "this transport cannot adopt a loan");
        Err(TokenRefused {
            status,
            token: Some(token),
        })
    }
}

/// Wraps an issued ticket for the application.
pub fn owned_reservation(
    transport: &dyn UOwnedTransport,
    ticket: ReservationTicket,
) -> OwnedReservation<'_> {
    OwnedReservation::new(transport, ticket)
}

/// Wraps the token of a transmit slot, loaned for `request`, for the application.
pub fn write_loan<'a>(
    transport: &'a dyn UZeroCopyByteTransport,
    token: LoanToken,
    request: &LoanRequest<'_>,
) -> WriteLoan<'a> {
    WriteLoan::new(
        transport,
        token,
        request.attributes().clone(),
        request.payload_len(),
    )
}

/// Wraps the token of a received slot for the application. `payload_len` is the published length.
///
/// # Errors
///
/// `DATA_LOSS`, after offering the slot back to `return_slot` (and recording a serviceable return
/// debt via `defer_return_slot` on retryable refusal), when the header breaks a rule or does not agree with the
/// payload. The sender may be another process, so this is checked here for every transport.
pub fn read_loan(
    transport: &dyn UZeroCopyByteTransport,
    token: LoanToken,
    attributes: UAttributes,
    payload_len: Option<usize>,
) -> Result<ReadLoan<'_>, UStatus> {
    let checked = attributes.validate(payload_len.is_some());
    let loan = ReadLoan::new(transport, token, attributes, payload_len);
    match checked {
        Ok(()) => Ok(loan),
        Err(error) => {
            drop(loan);
            Err(UStatus::fail(
                UCode::DataLoss,
                format!("malformed frame: {error}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{Future, poll_fn};
    use std::pin::pin;
    use std::sync::atomic::AtomicUsize;
    use std::task::{Context, Poll, Waker};

    struct PendingHandle {
        revokes: AtomicUsize,
        unregister_polls: AtomicUsize,
        unregister_completions: AtomicUsize,
        pending_remaining: AtomicUsize,
        next_error: std::sync::Mutex<Option<UCode>>,
    }

    impl PendingHandle {
        fn new(pending_polls: usize) -> Self {
            Self {
                revokes: AtomicUsize::new(0),
                unregister_polls: AtomicUsize::new(0),
                unregister_completions: AtomicUsize::new(0),
                pending_remaining: AtomicUsize::new(pending_polls),
                next_error: std::sync::Mutex::new(None),
            }
        }

        fn set_next_error(&self, code: Option<UCode>) {
            *self.next_error.lock().expect("test mutex") = code;
        }
    }

    impl ListenerHandle for PendingHandle {
        fn revoke(&self, _id: ListenerId) -> Result<(), UStatus> {
            self.revokes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn unregister(&self, _id: ListenerId) -> BoxFuture<'_, Result<(), UStatus>> {
            Box::pin(poll_fn(|_cx| {
                self.unregister_polls.fetch_add(1, Ordering::SeqCst);
                let prev = self.pending_remaining.load(Ordering::SeqCst);
                if prev > 0 {
                    self.pending_remaining
                        .store(prev.saturating_sub(1), Ordering::SeqCst);
                    return Poll::Pending;
                }
                if let Some(code) = self.next_error.lock().expect("test mutex").take() {
                    return Poll::Ready(Err(UStatus::from_code(code)));
                }
                self.unregister_completions.fetch_add(1, Ordering::SeqCst);
                Poll::Ready(Ok(()))
            }))
        }
    }

    #[test]
    fn listener_guard_unregister_cancel_safety_retry_drop_and_concurrency() -> Result<(), UStatus> {
        let mut cx = Context::from_waker(Waker::noop());

        // 1. Unpolled unregister future has zero side effects.
        let h1 = Arc::new(PendingHandle::new(0));
        let g1 = listener_guard(
            ListenerId::try_issue()?,
            Arc::clone(&h1) as Arc<dyn ListenerHandle>,
        );
        let unpolled = g1.unregister();
        drop(unpolled);
        assert_eq!(h1.unregister_polls.load(Ordering::SeqCst), 0);
        assert_eq!(h1.revokes.load(Ordering::SeqCst), 0);
        {
            let mut fut1 = pin!(g1.unregister());
            assert_eq!(fut1.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
            assert_eq!(h1.unregister_completions.load(Ordering::SeqCst), 1);
            let mut again = pin!(g1.unregister());
            assert_eq!(
                again.as_mut().poll(&mut cx),
                Poll::Ready(Err(UStatus::from_code(UCode::NotFound)))
            );
        }
        drop(g1);
        assert_eq!(h1.revokes.load(Ordering::SeqCst), 0);

        // 2. Dropping a pending unregister future restores active state so retry succeeds.
        let h2 = Arc::new(PendingHandle::new(1));
        let g2 = listener_guard(
            ListenerId::try_issue()?,
            Arc::clone(&h2) as Arc<dyn ListenerHandle>,
        );
        {
            let mut pending = pin!(g2.unregister());
            assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
            // Concurrent second unregister while first is pending fails with FailedPrecondition.
            let mut concurrent = pin!(g2.unregister());
            match concurrent.as_mut().poll(&mut cx) {
                Poll::Ready(Err(status)) => {
                    assert_eq!(status.canonical_code(), Some(UCode::FailedPrecondition));
                }
                other => panic!("expected FailedPrecondition, got {other:?}"),
            }
        }
        // Retry now succeeds instead of failing with NotFound.
        {
            let mut retry = pin!(g2.unregister());
            assert_eq!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
            assert_eq!(h2.unregister_completions.load(Ordering::SeqCst), 1);
        }
        drop(g2);
        assert_eq!(h2.revokes.load(Ordering::SeqCst), 0);

        // 3. Dropping a pending unregister future and then dropping the guard invokes revoke once.
        let h3 = Arc::new(PendingHandle::new(2));
        let g3 = listener_guard(
            ListenerId::try_issue()?,
            Arc::clone(&h3) as Arc<dyn ListenerHandle>,
        );
        {
            let mut pending = pin!(g3.unregister());
            assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
        }
        drop(g3);
        assert_eq!(h3.revokes.load(Ordering::SeqCst), 1);

        // 4. Concurrent revoke during pending unregister is refused without entering the backend;
        // once the pending unregister is cancelled, rollback restores active state so revoke works.
        let h4 = Arc::new(PendingHandle::new(2));
        let g4 = listener_guard(
            ListenerId::try_issue()?,
            Arc::clone(&h4) as Arc<dyn ListenerHandle>,
        );
        {
            let mut pending = pin!(g4.unregister());
            assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
            assert_eq!(
                g4.revoke().err().and_then(|s| s.canonical_code()),
                Some(UCode::FailedPrecondition)
            );
            assert_eq!(h4.revokes.load(Ordering::SeqCst), 0);
        }
        g4.revoke()?;
        assert_eq!(h4.revokes.load(Ordering::SeqCst), 1);
        assert_eq!(
            g4.revoke().err().and_then(|s| s.canonical_code()),
            Some(UCode::NotFound)
        );
        drop(g4);
        assert_eq!(h4.revokes.load(Ordering::SeqCst), 1);

        // 5. Transient refusal keeps guard active for retry; NotFound transitions to inactive.
        let h5 = Arc::new(PendingHandle::new(0));
        h5.set_next_error(Some(UCode::Unavailable));
        let g5 = listener_guard(
            ListenerId::try_issue()?,
            Arc::clone(&h5) as Arc<dyn ListenerHandle>,
        );
        {
            let mut fail_once = pin!(g5.unregister());
            match fail_once.as_mut().poll(&mut cx) {
                Poll::Ready(Err(status)) => {
                    assert_eq!(status.canonical_code(), Some(UCode::Unavailable));
                }
                other => panic!("expected Unavailable, got {other:?}"),
            }
            h5.set_next_error(Some(UCode::NotFound));
            let mut not_found = pin!(g5.unregister());
            match not_found.as_mut().poll(&mut cx) {
                Poll::Ready(Err(status)) => {
                    assert_eq!(status.canonical_code(), Some(UCode::NotFound));
                }
                other => panic!("expected NotFound, got {other:?}"),
            }
        }
        drop(g5);
        assert_eq!(h5.revokes.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "multi-threaded contention test verifying per-guard teardown serialization"
    )]
    fn listener_guard_serializes_concurrent_unregister_and_revoke_on_shared_refs()
    -> Result<(), UStatus> {
        use std::sync::Barrier;

        struct SharedRefHandle {
            refs: AtomicUsize,
            unregister_entered: Barrier,
            allow_unregister_return: Barrier,
        }

        impl ListenerHandle for SharedRefHandle {
            fn revoke(&self, _id: ListenerId) -> Result<(), UStatus> {
                self.refs.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            }

            fn unregister(&self, _id: ListenerId) -> BoxFuture<'_, Result<(), UStatus>> {
                Box::pin(async move {
                    // Decrement shared refcount (2 -> 1), then pause before returning so a
                    // concurrent `revoke()` attempts to enter the backend while `unregister()`
                    // has not yet marked the guard inactive.
                    self.refs.fetch_sub(1, Ordering::SeqCst);
                    self.unregister_entered.wait();
                    self.allow_unregister_return.wait();
                    Ok(())
                })
            }
        }

        let handle = Arc::new(SharedRefHandle {
            refs: AtomicUsize::new(2),
            unregister_entered: Barrier::new(2),
            allow_unregister_return: Barrier::new(2),
        });
        let id = ListenerId::try_issue()?;
        let guard_one = listener_guard(id, Arc::clone(&handle) as Arc<dyn ListenerHandle>);
        let guard_two = listener_guard(id, Arc::clone(&handle) as Arc<dyn ListenerHandle>);

        let (unreg_res, revoke_res) = std::thread::scope(|scope| {
            let g1_ref = &guard_one;
            let h_ref = &handle;
            let revoker = scope.spawn(move || {
                h_ref.unregister_entered.wait();
                let res = g1_ref.revoke();
                h_ref.allow_unregister_return.wait();
                res
            });
            let mut fut = pin!(guard_one.unregister());
            let mut cx = Context::from_waker(Waker::noop());
            let unreg = match fut.as_mut().poll(&mut cx) {
                Poll::Ready(res) => res,
                Poll::Pending => panic!("blocking test future must resolve on first poll"),
            };
            let rev = revoker.join().expect("revoker thread");
            (unreg, rev)
        });

        assert_eq!(unreg_res, Ok(()));
        assert_eq!(
            revoke_res.err().and_then(|s| s.canonical_code()),
            Some(UCode::FailedPrecondition)
        );
        // Guard 1 decremented refs exactly once (2 -> 1); guard 2 remains live.
        assert_eq!(handle.refs.load(Ordering::SeqCst), 1);

        drop(guard_one);
        assert_eq!(handle.refs.load(Ordering::SeqCst), 1);
        drop(guard_two);
        assert_eq!(handle.refs.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn issue_nonzero_u64_issues_max_then_exhausts_without_wrapping() {
        let counter = CounterU64::new(u64::MAX - 1);
        assert_eq!(issue_nonzero_u64(&counter), Ok(u64::MAX - 1));
        assert_eq!(issue_nonzero_u64(&counter), Ok(u64::MAX));
        let err = issue_nonzero_u64(&counter);
        assert_eq!(
            err.err().and_then(|s| s.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
        // Exhaustion is sticky and never wraps to 0 or 1.
        assert_eq!(counter.load(), Ok(0));
        assert_eq!(
            issue_nonzero_u64(&counter)
                .err()
                .and_then(|s| s.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "multi-threaded contention test for CounterU64 identity uniqueness"
    )]
    fn identity_never_revives() -> Result<(), UStatus> {
        let counter = CounterU64::new(u64::MAX - 1);
        assert_eq!(counter.issue_nonzero()?, u64::MAX - 1);
        assert_eq!(counter.issue_nonzero()?, u64::MAX);
        for _ in 0..2 {
            assert_eq!(
                counter
                    .issue_nonzero()
                    .err()
                    .and_then(|s| s.canonical_code()),
                Some(UCode::ResourceExhausted)
            );
            assert_eq!(counter.load()?, 0);
        }
        let counter = CounterU64::new(1);
        std::thread::scope(|scope| {
            let threads = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        (0..32)
                            .map(|_| counter.issue_nonzero())
                            .collect::<Result<Vec<_>, _>>()
                    })
                })
                .collect::<Vec<_>>();
            let mut seen = std::collections::BTreeSet::new();
            for th in threads {
                for value in th.join().map_err(|_| UCode::Internal)?? {
                    assert!(seen.insert(value));
                }
            }
            assert_eq!(seen.len(), 128);
            Ok::<(), UStatus>(())
        })?;
        let metric = CounterU64::metric(u64::MAX - 1);
        metric.saturating_add(4)?;
        assert_eq!(metric.load()?, u64::MAX);
        Ok(())
    }
}
