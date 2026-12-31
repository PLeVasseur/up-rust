// SPDX-License-Identifier: Apache-2.0
//! Scoped zero-copy loan helpers, checked slot writers, and disjoint gateway transform.
//!
//! All live-custody failure carriers here ([`PublishFailure`], [`ReceiveFailure`],
//! [`TransformFailure`]) are move-only (`!Copy`, `!Clone`, `!Error`) so callers
//! must inspect and settle retained slot tokens explicitly.

use crate::diag::{FaultCode, DOMAIN_TRANSPORT};
use crate::frame::{DrainMark, FrameMeta, FrameMetaRef, RouteHandle, RxRoute, TxRoute};
use crate::lease::{RxLease, TxReservation};
use crate::platform::Endian;
use crate::status::{NonZeroStatusCode, UCode, UStatusCode};
use crate::transport::{
    copy_into, CommitRefused, Exposure, ReturnRefused, RxPoll, SettledCommitError,
    UZeroCopyRefSubmit, UZeroCopyRx, UZeroCopyTransportCore, UZeroCopyTx,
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

/// Zero every byte of `buf` with an optimization barrier preventing dead-store elimination.
///
/// Out-of-line (`#[inline(never)]`) so fat-slice erasure call sites share one
/// compact helper without inflating caller stack frames or ROM. Because `up-core`
/// forbids `unsafe`, this barrier protects live mutable slices against dead-store
/// elimination without claiming control over prior by-value caller move residue.
#[inline(never)]
pub fn wipe_slice(buf: &mut [u8]) {
    buf.fill(0);
    core::hint::black_box(&mut *buf);
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// Zero every byte from `start` through the end of `slot`, followed by a
/// dead-store-elimination barrier (`black_box` + `SeqCst` compiler fence).
pub(crate) fn zero_tail(slot: &mut [u8], start: usize) {
    if start < slot.len() {
        let (_head, tail) = slot.split_at_mut(start);
        wipe_slice(tail);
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
            Some(stop) if stop <= MAX_LOAN_LEN => stop,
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
            Some(stop) if stop <= MAX_LOAN_LEN && stop <= slot.len() => stop,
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

    /// Canonical non-success status code for this fault (alias of [`Self::status`]).
    pub const fn to_status_code(self) -> UStatusCode {
        self.status()
    }

    /// The open non-success status corresponding to this write fault.
    pub const fn nonzero_status(self) -> NonZeroStatusCode {
        NonZeroStatusCode::from_status_or_internal(self.status())
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_TRANSPORT`] (`detail 0x11..=0x13`).
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            WriteFault::Slot(_) => 0x11,
            WriteFault::Writer(_) => 0x12,
            WriteFault::Overclaim { .. } => 0x13,
        };
        FaultCode::for_domain_nonzero(DOMAIN_TRANSPORT, detail, self.nonzero_status())
    }
}

impl From<WriteFault> for NonZeroStatusCode {
    fn from(fault: WriteFault) -> Self {
        fault.nonzero_status()
    }
}

impl From<WriteFault> for UStatusCode {
    fn from(fault: WriteFault) -> Self {
        fault.to_status_code()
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

    /// Recover any retained foreign reservation from an abort or commit refusal.
    #[must_use]
    pub fn into_reservation(self) -> Option<TxReservation> {
        match self {
            PublishFailure::Reserve(_) => None,
            PublishFailure::Write {
                abort_refused: None,
                ..
            } => None,
            PublishFailure::Write {
                abort_refused: Some(debt),
                ..
            } => debt.into_reservation(),
            PublishFailure::Commit(debt) => debt.into_reservation(),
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

/// Run `writer` (when `payload_len` is `Some`) on an already-reserved slot and settle once.
fn finish_publish<P, W, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    tx: TxReservation,
    payload_len: Option<u32>,
    writer: &mut W,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    W: LoanWriter,
{
    let capacity = match payload_len {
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

/// Reserve a slot, run `writer` for present payloads, and settle once.
///
/// An absent payload (`metadata.payload_len() == None`) bypasses `writer` and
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
    metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    writer: &mut W,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    W: LoanWriter,
{
    let tx = match port.reserve_loan(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    finish_publish(port, tx, metadata.payload_len(), writer)
}

/// Reserve a slot from capacity-erased [`FrameMetaRef`], run `writer` for present
/// payloads, and settle once without allocating an owned [`FrameMeta`] on the caller's stack.
///
/// # Errors
///
/// [`PublishFailure`] preserving reserve, write/abort, or commit custody.
#[must_use = "handle publication failure and recover any retained reservation"]
pub fn publish_ref_with<P, W, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    route: RouteHandle,
    metadata: &FrameMetaRef<'_>,
    writer: &mut W,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyRefSubmit,
    W: LoanWriter,
{
    let tx = match port.reserve_loan_ref(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    finish_publish(port, tx, metadata.payload_len(), writer)
}

/// Run `writer` (when `payload_len` is `Some`) on an already-reserved split TX slot and settle once.
fn finish_tx_publish<P: UZeroCopyTx, W: LoanWriter>(
    port: &mut P,
    tx: TxReservation,
    payload_len: Option<u32>,
    writer: &mut W,
) -> Result<(), PublishFailure> {
    let capacity = match payload_len {
        None => {
            return match port.commit_tx(tx, None) {
                Ok(()) => Ok(()),
                Err(debt) => Err(PublishFailure::Commit(debt)),
            };
        }
        Some(len) => len,
    };
    let outcome = match port.tx_slot_mut(&tx) {
        Ok(slot) => write_into_slot(writer, slot, capacity),
        Err(refusal) => Err(WriteFault::Slot(
            CommitRefused::not_exposed(refusal).status(),
        )),
    };
    match outcome {
        Ok(written) => match port.commit_tx(tx, Some(written)) {
            Ok(()) => Ok(()),
            Err(debt) => Err(PublishFailure::Commit(debt)),
        },
        Err(fault) => match port.abort_tx(tx) {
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

/// Reserve a slot on a split [`UZeroCopyTx`] handle using a directional [`TxRoute`]
/// and capacity-erased [`FrameMetaRef`], run `writer` for present payloads, and settle once.
///
/// # Errors
///
/// [`PublishFailure`] preserving reserve, write/abort, or commit custody.
#[must_use = "handle publication failure and recover any retained reservation"]
pub fn publish_tx_with<P: UZeroCopyTx, W: LoanWriter>(
    port: &mut P,
    route: TxRoute,
    metadata: &FrameMetaRef<'_>,
    writer: &mut W,
) -> Result<(), PublishFailure> {
    let tx = match port.reserve_tx_ref(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    finish_tx_publish(port, tx, metadata.payload_len(), writer)
}

/// Borrowed handle pairing a zero-copy transport port with one prepared
/// [`RouteHandle`], eliminating repeated `(port, route)` arguments.
#[must_use]
#[cfg_attr(not(charon), derive(Debug))]
pub struct RoutePort<'p, P, const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    port: &'p mut P,
    route: RouteHandle,
}

impl<'p, P, const TOKEN_CAP: usize, const TRACE_CAP: usize> RoutePort<'p, P, TOKEN_CAP, TRACE_CAP>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    /// Bind `port` to a prepared `route`.
    pub fn new(port: &'p mut P, route: RouteHandle) -> Self {
        Self { port, route }
    }

    /// The bound prepared route handle.
    #[must_use = "the bound route handle"]
    pub const fn route(&self) -> RouteHandle {
        self.route
    }

    /// Current drain mark on the underlying zero-copy transport.
    #[must_use = "pass the mark to receive_with"]
    pub fn drain_mark(&self) -> DrainMark {
        self.port.loan_drain_mark()
    }

    /// Scoped zero-copy publish using owned [`FrameMeta`].
    ///
    /// # Errors
    ///
    /// As [`publish_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_with<W: LoanWriter>(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        writer: &mut W,
    ) -> Result<(), PublishFailure> {
        publish_with(self.port, self.route, metadata, writer)
    }

    /// Scoped zero-copy receive and automatic return on the bound route.
    ///
    /// # Errors
    ///
    /// As [`receive_with`].
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_with<Rd: LoanReader>(
        &mut self,
        mark: DrainMark,
        reader: &mut Rd,
    ) -> Result<ReceiveOutcome, ReceiveFailure> {
        receive_with(self.port, self.route, mark, reader)
    }
}

impl<'p, P, const TOKEN_CAP: usize, const TRACE_CAP: usize> RoutePort<'p, P, TOKEN_CAP, TRACE_CAP>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyRefSubmit,
{
    /// Scoped zero-copy publish using borrowed [`FrameMetaRef`] without a
    /// caller-side owned [`FrameMeta`] temporary.
    ///
    /// # Errors
    ///
    /// As [`publish_ref_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_ref_with<W: LoanWriter>(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        writer: &mut W,
    ) -> Result<(), PublishFailure> {
        publish_ref_with(self.port, self.route, metadata, writer)
    }
}

/// Inspect a borrowed received frame without owning the [`RxLease`].
///
/// Carries zero const-generic capacity parameters: the same reader implementation
/// works across `Compact`, `Traced`, `Narrow`, `Ecu`, `Standard`, and `LargeToken`
/// transports.
pub trait LoanReader {
    /// Observe the capacity-erased frame metadata (`8` B reference) and optional
    /// payload bytes (`None` absent, `Some(&[])` present empty).
    ///
    /// # Errors
    ///
    /// A refusal still ends the borrow and attempts `return_loan` once.
    fn read(
        &mut self,
        metadata: &FrameMetaRef<'_>,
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

    /// Canonical non-success status code for this fault (alias of [`Self::status`]).
    pub const fn to_status_code(self) -> UStatusCode {
        self.status()
    }

    /// The open non-success status corresponding to this receive fault.
    pub const fn nonzero_status(self) -> NonZeroStatusCode {
        NonZeroStatusCode::from_status_or_internal(self.status())
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_TRANSPORT`] (`detail 0x21..=0x23`).
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            ReceiveFault::Poll(_) => 0x21,
            ReceiveFault::Access(_) => 0x22,
            ReceiveFault::Reader(_) => 0x23,
        };
        FaultCode::for_domain_nonzero(DOMAIN_TRANSPORT, detail, self.nonzero_status())
    }
}

impl From<ReceiveFault> for NonZeroStatusCode {
    fn from(fault: ReceiveFault) -> Self {
        fault.nonzero_status()
    }
}

impl From<ReceiveFault> for UStatusCode {
    fn from(fault: ReceiveFault) -> Self {
        fault.to_status_code()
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

    /// The nonzero return-refusal status code.
    ///
    /// Borrows the status without settling custody; use [`Self::into_settled`]
    /// before discarding `self`.
    pub const fn status(&self) -> UStatusCode {
        self.return_refused.status()
    }

    /// Recover any retained foreign lease from the return refusal.
    #[must_use]
    pub fn into_loan(self) -> Option<RxLease> {
        self.return_refused.into_loan()
    }

    /// Decompose into the acquired observation outcome and the return refusal.
    #[must_use = "recover any retained lease"]
    pub fn into_parts(self) -> (AcquiredOutcome, ReturnRefused) {
        (self.outcome, self.return_refused)
    }

    /// Return the nonzero refusal status only when no loan custody remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact when a foreign [`RxLease`] is still held.
    #[must_use = "recover any retained lease on Err"]
    pub fn into_settled(self) -> Result<UStatusCode, Self> {
        if self.return_refused.has_loan() {
            return Err(self);
        }
        Ok(self.return_refused.status())
    }
}

#[inline(never)]
fn inspect_loan<R, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    reader: &mut R,
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
) -> AcquiredOutcome
where
    R: LoanReader,
{
    let header = match metadata {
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
    let header_ref = header.as_frame_ref();
    match reader.read(&header_ref, bytes) {
        Ok(()) => AcquiredOutcome::Frame,
        Err(refusal) => AcquiredOutcome::ReaderFailed(CommitRefused::not_exposed(refusal).status()),
    }
}

#[inline(never)]
fn inspect_loan_ref<R: LoanReader>(
    reader: &mut R,
    metadata: &Result<FrameMetaRef<'_>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
) -> AcquiredOutcome {
    let header = match metadata {
        Ok(header) => header,
        Err(refusal) => {
            return AcquiredOutcome::AccessFailed(CommitRefused::not_exposed(*refusal).status())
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
    R: LoanReader,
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

/// Poll once on a split [`UZeroCopyRx`] handle using a directional [`RxRoute`],
/// observe any acquired frame via a capacity-erased [`LoanReader`], and attempt
/// `return_rx` once on the same lease.
///
/// # Errors
///
/// [`ReceiveFailure`] when `return_rx` is refused on an acquired lease.
#[must_use = "handle return refusal before handling the receive outcome"]
pub fn receive_rx_with<P: UZeroCopyRx, R: LoanReader>(
    port: &mut P,
    route: RxRoute,
    mark: DrainMark,
    reader: &mut R,
) -> Result<ReceiveOutcome, ReceiveFailure> {
    let rx = match port.try_receive_rx(route, mark) {
        Ok(RxPoll::Frame(rx)) => rx,
        Ok(RxPoll::Empty) => return Ok(ReceiveOutcome::Empty),
        Ok(RxPoll::WorkLimit) => return Ok(ReceiveOutcome::WorkLimit),
        Err(refusal) => {
            return Ok(ReceiveOutcome::Failed(ReceiveFault::Poll(
                CommitRefused::not_exposed(refusal).status(),
            )))
        }
    };
    let metadata = port.rx_meta_ref(&rx);
    let outcome = inspect_loan_ref(reader, &metadata, port.rx_view(&rx));
    match port.return_rx(rx) {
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
///
/// Carries zero const-generic capacity parameters: the same transform works
/// across all capacity profiles.
pub trait LoanTransform {
    /// Read capacity-erased `rx_meta` (`8` B reference) and `input`, write into
    /// `output`, and return the written byte count (`<= output.len()`).
    ///
    /// # Errors
    ///
    /// Any refusal wipes `output` and leaves both leases unsettled for the caller.
    fn apply(
        &mut self,
        rx_meta: &FrameMetaRef<'_>,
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
    fn transform_into<X: LoanTransform>(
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

    /// The representative nonzero status code (TX debt, then RX debt, then cause).
    ///
    /// Borrows the status without settling custody; use [`Self::into_settled`]
    /// before discarding `self`.
    pub const fn status(&self) -> UStatusCode {
        match (&self.tx_refused, &self.rx_refused, self.cause) {
            (Some(tx), _, _) => tx.status(),
            (None, Some(rx), _) => rx.status(),
            (None, None, Some(code)) => refusal_status(code),
            (None, None, None) => UStatusCode::from_code(UCode::Internal),
        }
    }

    /// Whether any receiver may have observed the transformed TX frame.
    ///
    /// When both `cause` and `tx_refused` are `None`, TX commit already succeeded
    /// before RX return failed, so exposure is [`Exposure::Uncertain`].
    pub const fn exposure(&self) -> Exposure {
        match &self.tx_refused {
            Some(tx) => tx.exposure(),
            None => match self.cause {
                Some(_) => Exposure::NotExposed,
                None => Exposure::Uncertain,
            },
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

    /// Convert into [`SettledCommitError`] only when neither a TX reservation
    /// nor an RX lease remains attached.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact when `tx_refused` holds a live
    /// [`TxReservation`] or `rx_refused` holds a live [`RxLease`].
    #[must_use = "recover any retained TX reservation or RX lease on Err"]
    pub fn into_settled(self) -> Result<SettledCommitError, Self> {
        let tx_held = match &self.tx_refused {
            Some(debt) => debt.has_reservation(),
            None => false,
        };
        let rx_held = match &self.rx_refused {
            Some(debt) => debt.has_loan(),
            None => false,
        };
        if tx_held || rx_held {
            return Err(self);
        }
        let code = self.status();
        let exposure = self.exposure();
        match SettledCommitError::new(code, exposure) {
            Some(settled) => Ok(settled),
            None => Ok(SettledCommitError::not_exposed(code)),
        }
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
    X: LoanTransform,
{
    let answer = port.transform_into(&rx, &tx, op);
    let (cause, written, tx_refused) = match answer {
        Ok(len) => {
            let commit_len = if tx_has_payload { Some(len) } else { None };
            let tx_err = match port.commit_loan(tx, commit_len) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            (None, len, tx_err)
        }
        Err(refusal) => {
            let normalized = CommitRefused::not_exposed(refusal).status();
            let tx_err = match port.abort_loan(tx) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            (Some(normalized), 0, tx_err)
        }
    };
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
