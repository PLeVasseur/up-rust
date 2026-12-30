// SPDX-License-Identifier: Apache-2.0
//! Scoped zero-copy loan helpers, checked slot writers, and disjoint gateway transform.
//!
//! All live-custody failure carriers here ([`PublishFailure`], [`ReceiveFailure`],
//! [`TransformFailure`]) are move-only (`!Copy`, `!Clone`, `!Error`) so callers
//! must inspect and settle retained slot tokens explicitly.

use crate::frame::{DrainMark, FrameMeta, RouteHandle};
use crate::lease::{RxLease, TxReservation};
use crate::platform::Endian;
use crate::status::{UCode, UStatusCode};
use crate::transport::{
    copy_into, CommitRefused, Exposure, ReturnRefused, RxPoll, SettledCommitError,
    UZeroCopyTransportCore,
};

/// Largest payload length expressible as a `u32` byte count (`2^32 - 1`).
const MAX_LOAN_LEN: usize = 4_294_967_295;

/// Normalize a raw [`UCode::Ok`] (`0`) refusal status to [`UCode::Internal`],
/// preserving every nonzero signed status code verbatim.
const fn refusal_status(code: UStatusCode) -> UStatusCode {
    if code.is_ok() {
        UStatusCode::from_code(UCode::Internal)
    } else {
        code
    }
}

/// Zero every byte of `bytes` with an optimization barrier preventing DSE.
#[inline]
pub(crate) fn wipe_slice(bytes: &mut [u8]) {
    bytes.fill(0);
    core::hint::black_box(&mut *bytes);
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// Zero every byte from `start` through the end of `slot`.
fn zero_tail(slot: &mut [u8], start: usize) {
    let mut index = start;
    while index < slot.len() {
        if let Some(byte) = slot.get_mut(index) {
            *byte = 0;
        }
        // `index < slot.len() <= usize::MAX`, so this never wraps.
        index = index.wrapping_add(1);
    }
}

/// Encode a present payload into a reserved zero-copy slot without owning the reservation.
pub trait LoanWriter {
    /// Write into `slot` and return the initialized prefix length in bytes
    /// (including `0` for a present empty payload).
    ///
    /// # Errors
    ///
    /// Any refusal requests slot wipe and reservation cancellation, even after
    /// partial writes.
    fn write(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode>;
}

/// A [`LoanWriter`] that copies a borrowed byte slice into the front of the slot.
#[must_use]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct SliceWriter<'a>(pub &'a [u8]);

impl LoanWriter for SliceWriter<'_> {
    fn write(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        if self.0.len() > MAX_LOAN_LEN {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        if !copy_into(slot, 0, self.0) {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        Ok(self.0.len() as u32)
    }
}

/// Checked sequential cursor over a caller-supplied mutable slot slice.
///
/// Stores only the written byte count and a sticky overrun latch so it can be
/// held across separate slice borrows without borrowing the slot itself.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct SlotCursor {
    written: usize,
    overrun: bool,
}

impl SlotCursor {
    /// A cursor at offset zero with no overrun.
    pub const fn new() -> Self {
        Self {
            written: 0,
            overrun: false,
        }
    }

    /// Number of bytes written so far.
    #[must_use]
    pub const fn written(&self) -> usize {
        self.written
    }

    /// Remaining room in `slot` past [`Self::written`].
    #[must_use]
    pub const fn remaining(&self, slot: &[u8]) -> usize {
        slot.len().saturating_sub(self.written)
    }

    /// Whether any prior write overflowed or exceeded `slot`.
    #[must_use]
    pub const fn is_overrun(&self) -> bool {
        self.overrun
    }

    /// Append `data` to `slot` at the cursor position.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] if the cursor is already overrun, `data` does not
    /// fit, or the total length would exceed `u32::MAX`. Sets [`Self::is_overrun`].
    pub fn put_slice(&mut self, slot: &mut [u8], data: &[u8]) -> Result<(), UStatusCode> {
        if self.overrun {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        let next = match self.written.checked_add(data.len()) {
            Some(end) if end <= MAX_LOAN_LEN => end,
            _ => {
                self.overrun = true;
                return Err(UStatusCode::from_code(UCode::OutOfRange));
            }
        };
        if !copy_into(slot, self.written, data) {
            self.overrun = true;
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        self.written = next;
        Ok(())
    }

    /// Append `count` zero bytes to `slot` at the cursor position.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun, overflow, or insufficient space.
    pub fn put_zeros(&mut self, slot: &mut [u8], count: usize) -> Result<(), UStatusCode> {
        if self.overrun {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        let next = match self.written.checked_add(count) {
            Some(end) if end <= MAX_LOAN_LEN && end <= slot.len() => end,
            _ => {
                self.overrun = true;
                return Err(UStatusCode::from_code(UCode::OutOfRange));
            }
        };
        let mut index = self.written;
        while index < next {
            if let Some(byte) = slot.get_mut(index) {
                *byte = 0;
            }
            // `index < next <= MAX_LOAN_LEN <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
        self.written = next;
        Ok(())
    }

    /// Append one byte.
    ///
    /// # Errors
    ///
    /// As [`Self::put_slice`].
    pub fn put_u8(&mut self, slot: &mut [u8], value: u8) -> Result<(), UStatusCode> {
        self.put_slice(slot, &[value])
    }

    /// Append a `u16` in explicit byte order.
    ///
    /// # Errors
    ///
    /// As [`Self::put_slice`].
    pub fn put_u16(
        &mut self,
        order: Endian,
        slot: &mut [u8],
        value: u16,
    ) -> Result<(), UStatusCode> {
        let bytes = match order {
            Endian::Little => value.to_le_bytes(),
            Endian::Big => value.to_be_bytes(),
        };
        self.put_slice(slot, &bytes)
    }

    /// Append a `u32` in explicit byte order.
    ///
    /// # Errors
    ///
    /// As [`Self::put_slice`].
    pub fn put_u32(
        &mut self,
        order: Endian,
        slot: &mut [u8],
        value: u32,
    ) -> Result<(), UStatusCode> {
        let bytes = match order {
            Endian::Little => value.to_le_bytes(),
            Endian::Big => value.to_be_bytes(),
        };
        self.put_slice(slot, &bytes)
    }

    /// Append a `u64` in explicit byte order.
    ///
    /// # Errors
    ///
    /// As [`Self::put_slice`].
    pub fn put_u64(
        &mut self,
        order: Endian,
        slot: &mut [u8],
        value: u64,
    ) -> Result<(), UStatusCode> {
        let bytes = match order {
            Endian::Little => value.to_le_bytes(),
            Endian::Big => value.to_be_bytes(),
        };
        self.put_slice(slot, &bytes)
    }

    /// Finalize the written count for [`LoanWriter::write`].
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] if any write overran or the count exceeds `u32::MAX`.
    pub const fn finish(&self) -> Result<u32, UStatusCode> {
        if self.overrun || self.written > MAX_LOAN_LEN {
            Err(UStatusCode::from_code(UCode::OutOfRange))
        } else {
            Ok(self.written as u32)
        }
    }
}

/// Why writing into a reserved zero-copy slot failed before commit.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum WriteFault {
    /// Acquiring or checking the mutable slot slice failed.
    Slot(UStatusCode),
    /// The writer callback returned a refusal.
    Writer(UStatusCode),
    /// The writer reported more bytes than the reservation offered.
    Overclaim {
        /// Bytes claimed by the writer.
        claimed: u32,
        /// Reserved slot capacity in bytes.
        capacity: u32,
    },
}

impl WriteFault {
    /// The nonzero status corresponding to this write fault.
    ///
    /// A raw [`UCode::Ok`] (`0`) fails closed to [`UCode::Internal`]; every
    /// nonzero signed status code is preserved verbatim.
    pub const fn status(self) -> UStatusCode {
        match self {
            WriteFault::Slot(code) | WriteFault::Writer(code) => refusal_status(code),
            WriteFault::Overclaim { .. } => UStatusCode::from_code(UCode::OutOfRange),
        }
    }
}

/// Live-custody failure of [`publish_with`].
///
/// Move-only (`!Copy`, `!Clone`, `!Error`): recover any retained reservation
/// inside `CommitRefused` before discarding.
#[must_use = "handle publication failure and recover any retained reservation"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum PublishFailure {
    /// Reservation failed before acquiring any slot.
    Reserve(UStatusCode),
    /// Pre-commit slot/writer/overclaim fault, plus any refused abort custody.
    Write {
        /// The primary pre-commit fault.
        fault: WriteFault,
        /// `Some(debt)` when aborting the reservation was also refused.
        abort_refused: Option<CommitRefused>,
    },
    /// Commit failed after the reservation was consumed or rejected.
    Commit(CommitRefused),
}

impl PublishFailure {
    /// The representative nonzero status code.
    ///
    /// A raw [`UCode::Ok`] (`0`) fails closed to [`UCode::Internal`]; every
    /// nonzero signed status code and abort/commit debt precedence are preserved.
    pub const fn status(&self) -> UStatusCode {
        match self {
            PublishFailure::Reserve(code) => refusal_status(*code),
            PublishFailure::Write {
                fault,
                abort_refused,
            } => match abort_refused {
                Some(debt) => debt.status(),
                None => fault.status(),
            },
            PublishFailure::Commit(debt) => debt.status(),
        }
    }

    /// Whether any receiver may have observed the frame.
    pub const fn exposure(&self) -> Exposure {
        match self {
            PublishFailure::Reserve(_) => Exposure::NotExposed,
            PublishFailure::Write { abort_refused, .. } => match abort_refused {
                Some(debt) => debt.exposure(),
                None => Exposure::NotExposed,
            },
            PublishFailure::Commit(debt) => debt.exposure(),
        }
    }

    /// Convert into a settled error only when no reservation custody remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact if any live [`TxReservation`] remains attached.
    #[must_use = "recover any retained reservation on Err"]
    pub fn into_settled(self) -> Result<SettledCommitError, Self> {
        match self {
            PublishFailure::Reserve(code) => Ok(SettledCommitError::not_exposed(code)),
            PublishFailure::Write {
                fault,
                abort_refused: None,
            } => Ok(SettledCommitError::not_exposed(fault.status())),
            PublishFailure::Write {
                fault,
                abort_refused: Some(debt),
            } => match debt.into_settled() {
                Ok(settled) => Ok(settled),
                Err(still_held) => Err(PublishFailure::Write {
                    fault,
                    abort_refused: Some(still_held),
                }),
            },
            PublishFailure::Commit(debt) => match debt.into_settled() {
                Ok(settled) => Ok(settled),
                Err(still_held) => Err(PublishFailure::Commit(still_held)),
            },
        }
    }
}

/// Write a present payload through `writer` inside `slot`, wiping unused tails
/// on short writes and wiping the entire offer on error or overclaim.
fn write_into_slot<W: LoanWriter>(
    writer: &mut W,
    slot: &mut [u8],
    capacity: u32,
) -> Result<u32, WriteFault> {
    if slot.len() != capacity as usize {
        return Err(WriteFault::Slot(UStatusCode::from_code(UCode::Internal)));
    }
    match writer.write(slot) {
        Ok(written) => {
            if written <= capacity {
                zero_tail(slot, written as usize);
                Ok(written)
            } else {
                wipe_slice(slot);
                Err(WriteFault::Overclaim {
                    claimed: written,
                    capacity,
                })
            }
        }
        Err(refusal) => {
            wipe_slice(slot);
            Err(WriteFault::Writer(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    }
}

/// Reserve a slot, run `writer` for present payloads, and settle once.
///
/// An absent payload (`meta.payload_len() == None`) bypasses `writer` and
/// commits `None`. A present empty payload (`Some(0)`) invokes `writer` once
/// with an empty mutable slice. Pre-commit slot, writer, or overclaim faults
/// wipe the slot and call `abort_loan` once; a consuming commit refusal (such
/// as a short write on a fixed route) is returned directly without a second abort.
///
/// # Errors
///
/// [`PublishFailure`] preserving reserve, write/abort, or commit custody.
#[must_use = "handle publication failure and recover any retained reservation"]
pub fn publish_with<P, W, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    route: RouteHandle,
    meta: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    writer: &mut W,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    W: LoanWriter,
{
    let tx = match port.reserve_loan(route, meta) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    let capacity = match meta.payload_len() {
        None => {
            return match port.commit_loan(tx, None) {
                Ok(()) => Ok(()),
                Err(debt) => Err(PublishFailure::Commit(debt)),
            };
        }
        Some(len) => len,
    };
    let outcome = match port.slot_mut(&tx) {
        Ok(slot) => write_into_slot(writer, slot, capacity),
        Err(refusal) => Err(WriteFault::Slot(
            CommitRefused::not_exposed(refusal).status(),
        )),
    };
    match outcome {
        Ok(written) => match port.commit_loan(tx, Some(written)) {
            Ok(()) => Ok(()),
            Err(debt) => Err(PublishFailure::Commit(debt)),
        },
        Err(fault) => match port.abort_loan(tx) {
            Ok(()) => Err(PublishFailure::Write {
                fault,
                abort_refused: None,
            }),
            Err(debt) => Err(PublishFailure::Write {
                fault,
                abort_refused: Some(debt),
            }),
        },
    }
}

/// Inspect a borrowed received frame without owning the [`RxLease`].
pub trait LoanReader<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    /// Observe the frame metadata and optional payload bytes (`None` absent,
    /// `Some(&[])` present empty).
    ///
    /// # Errors
    ///
    /// A refusal still ends the borrow and attempts `return_loan` once.
    fn read(
        &mut self,
        meta: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode>;
}

/// Non-custody receive failure when no lease remains unreturned.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum ReceiveFault {
    /// Polling failed before acquiring a lease.
    Poll(UStatusCode),
    /// Reading the loaned metadata or payload failed, and the lease was returned.
    Access(UStatusCode),
    /// The reader callback refused the frame, and the lease was returned.
    Reader(UStatusCode),
}

impl ReceiveFault {
    /// The nonzero refusal status.
    ///
    /// A raw [`UCode::Ok`] (`0`) fails closed to [`UCode::Internal`]; every
    /// nonzero signed status code is preserved verbatim.
    pub const fn status(self) -> UStatusCode {
        match self {
            ReceiveFault::Poll(code) | ReceiveFault::Access(code) | ReceiveFault::Reader(code) => {
                refusal_status(code)
            }
        }
    }
}

/// Outcome of [`receive_with`] when no unreturned lease custody remains.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum ReceiveOutcome {
    /// One frame was read and its return accepted.
    Frame,
    /// No frame was queued below the drain mark (no lease taken).
    Empty,
    /// The polling budget ran out (no lease taken).
    WorkLimit,
    /// Polling, access, or reading failed, and any acquired lease was returned.
    Failed(ReceiveFault),
}

/// What happened to an acquired lease before [`UZeroCopyTransportCore::return_loan`] was refused.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum AcquiredOutcome {
    /// The reader observed the frame and succeeded.
    Frame,
    /// Accessing the loaned metadata or payload failed.
    AccessFailed(UStatusCode),
    /// The reader observed the frame and returned a refusal.
    ReaderFailed(UStatusCode),
}

/// Live-custody failure of [`receive_with`] when returning an acquired lease was refused.
///
/// Move-only (`!Copy`, `!Clone`, `!Error`): call [`Self::into_parts`] to inspect
/// what happened during inspection and recover any retained [`RxLease`].
#[must_use = "handle return refusal and recover any retained lease"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct ReceiveFailure {
    outcome: AcquiredOutcome,
    return_refused: ReturnRefused,
}

impl ReceiveFailure {
    /// What happened before `return_loan` was refused.
    pub const fn outcome(&self) -> AcquiredOutcome {
        self.outcome
    }

    /// The return refusal carrying status and any retained foreign lease.
    #[must_use = "inspect the return refusal"]
    pub const fn return_refused(&self) -> &ReturnRefused {
        &self.return_refused
    }

    /// Decompose into the acquired observation outcome and the return refusal.
    #[must_use = "recover any retained lease"]
    pub fn into_parts(self) -> (AcquiredOutcome, ReturnRefused) {
        (self.outcome, self.return_refused)
    }
}

fn inspect_loan<R, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    reader: &mut R,
    meta: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
) -> AcquiredOutcome
where
    R: LoanReader<TOKEN_CAP, TRACE_CAP>,
{
    let header = match meta {
        Ok(header) => header,
        Err(refusal) => {
            return AcquiredOutcome::AccessFailed(CommitRefused::not_exposed(refusal).status())
        }
    };
    let bytes = match payload {
        Ok(bytes) => bytes,
        Err(refusal) => {
            return AcquiredOutcome::AccessFailed(CommitRefused::not_exposed(refusal).status())
        }
    };
    if !header.describes(bytes) {
        return AcquiredOutcome::AccessFailed(UStatusCode::from_code(UCode::Internal));
    }
    match reader.read(header, bytes) {
        Ok(()) => AcquiredOutcome::Frame,
        Err(refusal) => AcquiredOutcome::ReaderFailed(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Poll once, observe any acquired frame at most once, and attempt `return_loan`
/// once on the same lease.
///
/// `Empty`, `WorkLimit`, and `Poll` failures take no lease.
///
/// # Errors
///
/// [`ReceiveFailure`] when `return_loan` is refused on an acquired lease.
#[must_use = "handle return refusal before handling the receive outcome"]
pub fn receive_with<P, R, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    route: RouteHandle,
    mark: DrainMark,
    reader: &mut R,
) -> Result<ReceiveOutcome, ReceiveFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    R: LoanReader<TOKEN_CAP, TRACE_CAP>,
{
    let rx = match port.try_receive_loan(route, mark) {
        Ok(RxPoll::Frame(rx)) => rx,
        Ok(RxPoll::Empty) => return Ok(ReceiveOutcome::Empty),
        Ok(RxPoll::WorkLimit) => return Ok(ReceiveOutcome::WorkLimit),
        Err(refusal) => {
            return Ok(ReceiveOutcome::Failed(ReceiveFault::Poll(
                CommitRefused::not_exposed(refusal).status(),
            )))
        }
    };
    let outcome = inspect_loan(reader, port.lease_meta(&rx), port.view(&rx));
    match port.return_loan(rx) {
        Ok(()) => match outcome {
            AcquiredOutcome::Frame => Ok(ReceiveOutcome::Frame),
            AcquiredOutcome::AccessFailed(code) => {
                Ok(ReceiveOutcome::Failed(ReceiveFault::Access(code)))
            }
            AcquiredOutcome::ReaderFailed(code) => {
                Ok(ReceiveOutcome::Failed(ReceiveFault::Reader(code)))
            }
        },
        Err(return_refused) => Err(ReceiveFailure {
            outcome,
            return_refused,
        }),
    }
}

/// Transform a loaned RX frame directly into a reserved TX slot without
/// leaking references across the call.
pub trait LoanTransform<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    /// Read `rx_meta` and `input`, write into `output`, and return the written
    /// byte count (`<= output.len()`).
    ///
    /// # Errors
    ///
    /// Any refusal wipes `output` and leaves both leases unsettled for the caller.
    fn apply(
        &mut self,
        rx_meta: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        input: Option<&[u8]>,
        output: &mut [u8],
    ) -> Result<u32, UStatusCode>;
}

/// Opt-in zero-copy capability for transforming one held [`RxLease`] directly
/// into one disjoint reserved [`TxReservation`] on the same transport.
pub trait UZeroCopyTransformCore<const TOKEN_CAP: usize, const TRACE_CAP: usize>:
    UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>
{
    /// Borrow `rx` and `tx` simultaneously as disjoint slots, run `op`, and
    /// return the written byte count. Settles neither `rx` nor `tx`.
    ///
    /// Implementations must reject stale, foreign, or aliased tokens, wipe the
    /// TX offer on callback error or overclaim, and zero unused tails on short writes.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for stale, foreign, or aliased tokens,
    /// [`UCode::OutOfRange`] on callback overclaim, or the callback's refusal.
    fn transform_into<X: LoanTransform<TOKEN_CAP, TRACE_CAP>>(
        &mut self,
        rx: &RxLease,
        tx: &TxReservation,
        op: &mut X,
    ) -> Result<u32, UStatusCode>;
}

/// Live-custody failure of [`transform_with`], preserving all three ordered
/// outcomes: transform fault, TX settlement refusal, and RX return refusal.
#[must_use = "handle transform failure and recover any retained tokens"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct TransformFailure {
    cause: Option<UStatusCode>,
    tx_refused: Option<CommitRefused>,
    rx_refused: Option<ReturnRefused>,
}

impl TransformFailure {
    /// The transform/observation fault, if any.
    #[must_use]
    pub const fn cause(&self) -> Option<UStatusCode> {
        self.cause
    }

    /// The TX commit or abort refusal, if any.
    #[must_use]
    pub const fn tx_refused(&self) -> Option<&CommitRefused> {
        match &self.tx_refused {
            Some(debt) => Some(debt),
            None => None,
        }
    }

    /// The RX return refusal, if any.
    #[must_use]
    pub const fn rx_refused(&self) -> Option<&ReturnRefused> {
        match &self.rx_refused {
            Some(debt) => Some(debt),
            None => None,
        }
    }

    /// Decompose into `(transform_cause, tx_settlement_refusal, rx_return_refusal)`.
    #[must_use = "recover any retained TX reservation or RX lease"]
    pub fn into_parts(
        self,
    ) -> (
        Option<UStatusCode>,
        Option<CommitRefused>,
        Option<ReturnRefused>,
    ) {
        (self.cause, self.tx_refused, self.rx_refused)
    }
}

/// Run [`UZeroCopyTransformCore::transform_into`] over acquired `rx` and `tx`,
/// settle `tx` (committing on success or aborting on failure), and always
/// attempt `return_loan(rx)`.
///
/// An accepted TX commit is never erased when `return_loan(rx)` fails: in that
/// case `cause` and `tx_refused` are `None` while `rx_refused` carries the
/// return custody failure.
///
/// # Errors
///
/// [`TransformFailure`] carrying all three outcomes in order.
#[must_use = "handle transform failure and recover any retained tokens"]
pub fn transform_with<P, X, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    rx: RxLease,
    tx: TxReservation,
    tx_has_payload: bool,
    op: &mut X,
) -> Result<u32, TransformFailure>
where
    P: UZeroCopyTransformCore<TOKEN_CAP, TRACE_CAP>,
    X: LoanTransform<TOKEN_CAP, TRACE_CAP>,
{
    let answer = port.transform_into(&rx, &tx, op);
    let (cause, written, tx_refused) = match answer {
        Ok(len) => {
            let commit_len = if tx_has_payload { Some(len) } else { None };
            #[allow(clippy::manual_ok_err)]
            let tx_err = match port.commit_loan(tx, commit_len) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            (None, len, tx_err)
        }
        Err(refusal) => {
            let normalized = CommitRefused::not_exposed(refusal).status();
            #[allow(clippy::manual_ok_err)]
            let tx_err = match port.abort_loan(tx) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            (Some(normalized), 0, tx_err)
        }
    };
    #[allow(clippy::manual_ok_err)]
    let rx_refused = match port.return_loan(rx) {
        Ok(()) => None,
        Err(debt) => Some(debt),
    };
    if cause.is_none() && tx_refused.is_none() && rx_refused.is_none() {
        Ok(written)
    } else {
        Err(TransformFailure {
            cause,
            tx_refused,
            rx_refused,
        })
    }
}

/// Formatting, default, and error traits for scoped loan types.
/// Non-custodial faults (`WriteFault`, `ReceiveFault`) implement `core::error::Error`.
/// Live custody carriers (`PublishFailure`, `ReceiveFailure`, `TransformFailure`)
/// intentionally do NOT implement `core::error::Error`.
#[cfg(not(charon))]
mod cold {
    use super::{
        refusal_status, AcquiredOutcome, PublishFailure, ReceiveFailure, ReceiveFault,
        ReceiveOutcome, SlotCursor, TransformFailure, WriteFault,
    };
    use core::fmt;

    impl Default for SlotCursor {
        #[inline]
        fn default() -> Self {
            Self::new()
        }
    }

    impl fmt::Display for WriteFault {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Slot(code) => write!(f, "slot access failed: {}", refusal_status(*code)),
                Self::Writer(code) => write!(f, "writer failed: {}", refusal_status(*code)),
                Self::Overclaim { .. } => f.write_str("writer claimed more bytes than reserved"),
            }
        }
    }

    impl core::error::Error for WriteFault {}

    impl fmt::Display for PublishFailure {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Reserve(code) => write!(f, "reserve failed: {}", refusal_status(*code)),
                Self::Write {
                    fault,
                    abort_refused: None,
                } => write!(f, "write aborted: {fault}"),
                Self::Write {
                    fault,
                    abort_refused: Some(debt),
                } => write!(f, "write failed ({fault}) and abort refused: {debt}"),
                Self::Commit(debt) => write!(f, "{debt}"),
            }
        }
    }

    impl fmt::Display for ReceiveFault {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Poll(code) => write!(f, "poll failed: {}", refusal_status(*code)),
                Self::Access(code) => write!(f, "loan access failed: {}", refusal_status(*code)),
                Self::Reader(code) => write!(f, "reader failed: {}", refusal_status(*code)),
            }
        }
    }

    impl core::error::Error for ReceiveFault {}

    impl fmt::Display for ReceiveOutcome {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Frame => f.write_str("frame read and returned"),
                Self::Empty => f.write_str("queue empty"),
                Self::WorkLimit => f.write_str("work limit reached"),
                Self::Failed(fault) => write!(f, "{fault}"),
            }
        }
    }

    impl fmt::Display for AcquiredOutcome {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Frame => f.write_str("frame observed"),
                Self::AccessFailed(code) => {
                    write!(f, "loan access failed: {}", refusal_status(*code))
                }
                Self::ReaderFailed(code) => write!(f, "reader failed: {}", refusal_status(*code)),
            }
        }
    }

    impl fmt::Display for ReceiveFailure {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "return refused ({}) after {}",
                self.return_refused, self.outcome
            )
        }
    }

    impl fmt::Display for TransformFailure {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("transform failed")?;
            if let Some(code) = self.cause {
                write!(f, " (cause: {})", refusal_status(code))?;
            }
            if let Some(debt) = &self.tx_refused {
                write!(f, " (tx: {debt})")?;
            }
            if let Some(debt) = &self.rx_refused {
                write!(f, " (rx: {debt})")?;
            }
            Ok(())
        }
    }
}
