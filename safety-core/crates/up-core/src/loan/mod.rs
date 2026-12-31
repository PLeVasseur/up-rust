// SPDX-License-Identifier: Apache-2.0
//! Scoped zero-copy loan helpers, checked slot writers, and disjoint gateway transform.
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Transport.Core`
//! - **Proof bridge:** `UpCoreTransport.Loan` (`publish_with_spec`, `receive_with_spec`,
//!   `slot_cursor_put_slice_spec`, `slot_cursor_finish_spec`, `transform_with_spec`)
//! - **Bare-metal ELF probes:** `elf:audit_zero_copy`, `elf:audit_split_tx_rx`,
//!   `elf:audit_bridge_and_scoped`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, linear move-only
//!   custody failures, unused tail wiping and fail-closed overclaim erasure.
//!
//! All live-custody failure carriers here ([`PublishFailure`], [`ReceiveFailure`],
//! [`TransformFailure`]) are move-only (`!Copy`, `!Clone`, `!Error`) so callers
//! must inspect and settle retained slot tokens explicitly.

mod cursor;
mod readers;
mod transform;
mod writers;

#[cfg(not(charon))]
mod cold;

pub use cursor::{
    publish_ref_with, publish_tx_with, receive_rx_with, ReservedSpan, RoutePort, WireWriter,
    WrittenSpan,
};
pub use readers::{
    EnvelopedInPlaceReader, EnvelopedNativeReader, VerifiedReader, WireInPlaceReader,
};
pub use transform::{
    bridge_with, receive_and_transform_with, EnvelopedTransform, TransformOutcome,
    UZeroCopyDisjointSlots,
};
pub use writers::{EnvelopedNativeWriter, EnvelopedWriter};

use crate::frame::{DrainMark, FrameMeta, FrameMetaRef, RouteHandle, WireFormatId};
use crate::lease::{RxLease, TxReservation};
use crate::platform::Endian;
use crate::status::{UCode, UStatusCode};
use crate::transport::{
    copy_into, CommitRefused, Exposure, ReturnRefused, RxPoll, SettledCommitError,
    UZeroCopyTransportCore,
};

/// Largest payload length expressible as a `u32` byte count (`2^32 - 1`).
pub(super) const MAX_LOAN_LEN: usize = 4_294_967_295;

/// Normalize a raw [`UCode::Ok`] (`0`) refusal status to [`UCode::Internal`],
/// preserving every nonzero signed status code verbatim.
pub(crate) const fn refusal_status(code: UStatusCode) -> UStatusCode {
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
///
/// Scoped `&mut`-borrowing writers such as [`EnvelopedWriter`] and
/// [`EnvelopedNativeWriter`] do not implement `LoanWriter`; call their inherent
/// `.publish_on(...)`, `.publish_ref_on(...)`, or `.publish_tx_on(...)` methods
/// directly instead:
///
/// ```compile_fail,E0277
/// use up_core::frame::TransportOrigin;
/// use up_core::loan::{publish_with, EnvelopedWriter};
/// use up_core::profiles::{CompactBus, CompactFrame};
/// use up_core::wire::{NoEnvelope, USerializedWireCore};
/// use up_core::{RouteHandle, UStatusCode, WireFormatId};
///
/// struct DummyCodec;
/// impl USerializedWireCore for DummyCodec {
///     type Message = u8;
///     fn wire_format(&self) -> WireFormatId { WireFormatId(1) }
///     fn encode(&self, _: &u8, _: &mut [u8]) -> Result<usize, UStatusCode> { Ok(0) }
///     fn decode_into(&self, _: &[u8], _: &mut u8) -> Result<(), UStatusCode> { Ok(()) }
/// }
///
/// fn misuse(bus: &mut CompactBus<2, 32>, route: RouteHandle, meta: &CompactFrame) {
///     let mut env = NoEnvelope;
///     let mut writer = EnvelopedWriter::new(&mut env, &DummyCodec, &1u8);
///     let _ = publish_with(bus, route, meta, &mut writer);
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `LoanWriter`",
    note = "scoped `&mut`-borrowing writers such as `EnvelopedWriter` and `EnvelopedNativeWriter` expose inherent `.publish_on(...)`, `.publish_ref_on(...)`, and `.publish_tx_on(...)` methods instead of implementing `LoanWriter`"
)]
pub trait LoanWriter {
    /// Format required for a present payload, or `None` for untyped bytes.
    /// The requirement must stay stable throughout submission.
    fn required_wire_format(&self) -> Option<WireFormatId> {
        None
    }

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
    pub(super) written: usize,
    pub(super) overrun: bool,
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
pub(super) fn write_into_slot<W: LoanWriter>(
    writer: &mut W,
    slot: &mut [u8],
    capacity: u32,
) -> Result<u32, WriteFault> {
    if slot.len() != capacity as usize {
        return Err(WriteFault::Slot(UStatusCode::from_code(UCode::Internal)));
    }
    let result = writer.write(slot);
    cursor::settle_slot_write(slot, capacity, result)
}

pub(crate) fn writer_format_mismatch<W: LoanWriter>(writer: &W, format: WireFormatId) -> bool {
    match writer.required_wire_format() {
        Some(required) => required != format,
        None => false,
    }
}

fn check_writer_format<W: LoanWriter>(
    writer: &W,
    payload_len: Option<u32>,
    format: WireFormatId,
) -> Result<(), PublishFailure> {
    if payload_len.is_some() && writer_format_mismatch(writer, format) {
        return Err(PublishFailure::Reserve(UStatusCode::INVALID_ARGUMENT));
    }
    Ok(())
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
/// A present payload with a mismatched writer format returns [`PublishFailure::Reserve`]
/// with [`UCode::InvalidArgument`] before reservation. Other failures preserve custody.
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
    if let Err(err) = check_writer_format(writer, metadata.payload_len(), metadata.wire_format()) {
        return Err(err);
    }
    let tx = match port.reserve_loan(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    cursor::finish_publish(port, tx, metadata.payload_len(), writer)
}

/// Inspect a borrowed received frame without owning the [`RxLease`].
///
/// Carries zero const-generic capacity parameters: the same reader implementation
/// works across `Compact`, `Traced`, `Narrow`, `Ecu`, `Standard`, and `LargeToken`
/// transports.
///
/// Scoped `&mut`-borrowing readers such as [`WireInPlaceReader`],
/// [`VerifiedReader`], [`EnvelopedNativeReader`], and [`EnvelopedInPlaceReader`]
/// expose inherent `.receive_on(...)` and `.receive_rx_on(...)` methods instead
/// of implementing `LoanReader`:
///
/// ```compile_fail,E0277
/// use up_core::frame::DrainMark;
/// use up_core::loan::{receive_with, LoanReader, VerifiedReader};
/// use up_core::profiles::CompactBus;
/// use up_core::wire::NoEnvelope;
/// use up_core::{FrameMetaRef, RouteHandle, UStatusCode};
///
/// struct Noop;
/// impl LoanReader for Noop {
///     fn read(&mut self, _: &FrameMetaRef<'_>, _: Option<&[u8]>) -> Result<(), UStatusCode> {
///         Ok(())
///     }
/// }
///
/// fn misuse(bus: &mut CompactBus<2, 32>, route: RouteHandle, mark: DrainMark) {
///     let mut verifier = NoEnvelope;
///     let mut inner = Noop;
///     let mut reader = VerifiedReader::new(&mut verifier, &mut inner);
///     let _ = receive_with(bus, route, mark, &mut reader);
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `LoanReader`",
    note = "scoped `&mut`-borrowing readers such as `WireInPlaceReader`, `VerifiedReader`, `EnvelopedNativeReader`, and `EnvelopedInPlaceReader` expose inherent `.receive_on(...)` and `.receive_rx_on(...)` methods instead of implementing `LoanReader`"
)]
pub trait LoanReader {
    /// Observe the capacity-erased frame metadata (thin reference, `usize`) and optional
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
    /// A pre-callback receive filter (such as `McuEndpoint` format/encoding
    /// filtering) or the reader callback refused the frame, and the lease was returned.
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
    /// A pre-callback receive filter (such as `McuEndpoint` format/encoding
    /// filtering) or the reader callback refused the frame.
    ReaderFailed(UStatusCode),
}

/// Live-custody failure of [`receive_with`] when returning an acquired lease was refused.
///
/// Move-only (`!Copy`, `!Clone`, `!Error`): call [`Self::into_parts`] to inspect
/// what happened during inspection and recover any retained [`RxLease`].
#[must_use = "handle return refusal and recover any retained lease"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct ReceiveFailure {
    pub(super) outcome: AcquiredOutcome,
    pub(super) return_refused: ReturnRefused,
}

impl ReceiveFailure {
    /// Construct a receive failure preserving both observation outcome and return refusal.
    pub(crate) const fn new(outcome: AcquiredOutcome, return_refused: ReturnRefused) -> Self {
        Self {
            outcome,
            return_refused,
        }
    }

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

pub(crate) trait ReadPolicy<R> {
    fn read(
        &self,
        reader: &mut R,
        meta: &FrameMetaRef<'_>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode>;
}

impl<R: LoanReader> ReadPolicy<R> for () {
    fn read(
        &self,
        reader: &mut R,
        meta: &FrameMetaRef<'_>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        reader.read(meta, bytes)
    }
}

#[inline(never)]
fn inspect_loan<R, F: ReadPolicy<R>, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    policy: &F,
    reader: &mut R,
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
) -> AcquiredOutcome {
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
    match policy.read(reader, &header_ref, bytes) {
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
    receive_with_policy(port, route, mark, &(), reader)
}

pub(crate) fn receive_with_policy<P, R, F, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    route: RouteHandle,
    mark: DrainMark,
    policy: &F,
    reader: &mut R,
) -> Result<ReceiveOutcome, ReceiveFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    F: ReadPolicy<R>,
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
    let outcome = inspect_loan(policy, reader, port.lease_meta(&rx), port.view(&rx));
    cursor::finish_return_outcome(port.return_loan(rx), outcome)
}

/// Transform a loaned RX frame directly into a reserved TX slot without
/// leaking references across the call.
///
/// Carries zero const-generic capacity parameters: the same transform works
/// across all capacity profiles.
///
/// Scoped `&mut`-borrowing transforms such as [`EnvelopedTransform`] expose
/// inherent `.transform_on(...)`, `.receive_and_transform_on(...)`, and
/// `.bridge_on(...)` methods instead of implementing `LoanTransform`:
///
/// ```compile_fail,E0277
/// use up_core::lease::{RxLease, TxReservation};
/// use up_core::loan::{transform_with, EnvelopedTransform};
/// use up_core::profiles::CompactBus;
/// use up_core::wire::NoEnvelope;
///
/// fn misuse(bus: &mut CompactBus<2, 32>, rx: RxLease, tx: TxReservation) {
///     let mut verifier = NoEnvelope;
///     let mut transform = EnvelopedTransform::strip(&mut verifier);
///     let _ = transform_with(bus, rx, tx, true, &mut transform);
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `LoanTransform`",
    note = "scoped `&mut`-borrowing transforms such as `EnvelopedTransform` expose inherent `.transform_on(...)`, `.receive_and_transform_on(...)`, and `.bridge_on(...)` methods instead of implementing `LoanTransform`"
)]
pub trait LoanTransform {
    /// Read capacity-erased `rx_meta` (thin reference, `usize`) and `input`, write into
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
    pub(super) cause: Option<UStatusCode>,
    pub(super) tx_refused: Option<CommitRefused>,
    pub(super) rx_refused: Option<ReturnRefused>,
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
    transform::settle_transform_loans(port, rx, tx, tx_has_payload, answer)
}
