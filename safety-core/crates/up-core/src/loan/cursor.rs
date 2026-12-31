// SPDX-License-Identifier: Apache-2.0
//! Zero-offset [`SlotCursor`] spans, split directional TX/RX loan helpers, and [`RoutePort`].

use super::{
    check_writer_format, publish_with, receive_with, wipe_slice, write_into_slot, zero_tail,
    AcquiredOutcome, LoanReader, LoanWriter, PublishFailure, ReceiveFailure, ReceiveFault,
    ReceiveOutcome, SlotCursor, WriteFault, MAX_LOAN_LEN,
};
use crate::diag::{FaultCode, DOMAIN_TRANSPORT};
use crate::frame::{
    DrainMark, FrameMeta, FrameMetaRef, RouteHandle, RxRoute, TxRoute, WireFormatId,
};
use crate::lease::TxReservation;
use crate::platform::PowerOfTwoAlign;
use crate::status::{NonZeroStatusCode, UCode, UStatusCode};
use crate::transport::{
    copy_into, CommitRefused, ReturnRefused, RxPoll, UZeroCopyRefSubmit, UZeroCopyRx,
    UZeroCopyTransportCore, UZeroCopyTx,
};
use crate::wire::{encode_checked, write_checked, UNativeWire, USerializedWireCore, WireEnvelope};

/// Largest power-of-two alignment supported by [`SlotCursor::align_to`] (`4096 B` page).
const MAX_CURSOR_ALIGN: u32 = 4096;

/// Checked zeroed reservation inside a [`SlotCursor`].
///
/// Fields are private so callers cannot forge byte offsets; pass the token back
/// to [`SlotCursor::split_reserved_and_body`] or [`SlotCursor::backfill`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct ReservedSpan {
    start: usize,
    len: usize,
}

impl ReservedSpan {
    /// Reserved byte length.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len
    }

    /// True when zero bytes were reserved.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// Checked encoded or copied body extent inside a [`SlotCursor`].
///
/// Fields are private so callers cannot forge byte offsets; pass the token back
/// to [`SlotCursor::split_reserved_and_body`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct WrittenSpan {
    pub(super) start: usize,
    pub(super) len: usize,
}

impl WrittenSpan {
    /// Written body byte length.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len
    }

    /// True when zero body bytes were written.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// Internal zero-`&mut` payload writer for tail encoding into [`SlotCursor`].
pub(super) trait EnvelopedPayload {
    fn write_tail(&self, tail: &mut [u8]) -> Result<usize, UStatusCode>;
}

/// Serialized tail payload adapter (shared borrows only).
pub(super) struct SerializedTail<'a, W: USerializedWireCore> {
    pub(super) codec: &'a W,
    pub(super) message: &'a W::Message,
}

impl<W: USerializedWireCore> EnvelopedPayload for SerializedTail<'_, W> {
    fn write_tail(&self, tail: &mut [u8]) -> Result<usize, UStatusCode> {
        encode_checked(self.codec, self.message, tail)
    }
}

/// Native tail payload adapter (shared borrows only).
pub(super) struct NativeTail<'a, W: UNativeWire> {
    pub(super) codec: &'a W,
    pub(super) value: &'a W::Native,
}

impl<W: UNativeWire> EnvelopedPayload for NativeTail<'_, W> {
    fn write_tail(&self, tail: &mut [u8]) -> Result<usize, UStatusCode> {
        wipe_slice(tail);
        write_checked(self.codec, self.value, tail)
    }
}

impl SlotCursor {
    /// Reserve `count` zeroed bytes at the current cursor and return an opaque
    /// [`ReservedSpan`] token for later in-place backfill or sealing.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun, overflow, or insufficient space.
    pub fn reserve_span(
        &mut self,
        slot: &mut [u8],
        count: usize,
    ) -> Result<ReservedSpan, UStatusCode> {
        let start = self.written;
        match self.put_zeros(slot, count) {
            Ok(()) => Ok(ReservedSpan { start, len: count }),
            Err(code) => Err(code),
        }
    }

    /// Pad forward with zeros to `align` (`1..=4096`) relative to slot start,
    /// returning the aligned cursor offset.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun, overflow, or insufficient space;
    /// [`UCode::InvalidArgument`] when `align.bytes() > 4096`.
    pub fn align_to(
        &mut self,
        slot: &mut [u8],
        align: PowerOfTwoAlign,
    ) -> Result<usize, UStatusCode> {
        if self.overrun {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        if align.bytes() > MAX_CURSOR_ALIGN {
            self.overrun = true;
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        }
        let aligned = match align.round_up_usize(self.written) {
            Some(stop) if stop <= MAX_LOAN_LEN => stop,
            _ => {
                self.overrun = true;
                return Err(UStatusCode::from_code(UCode::OutOfRange));
            }
        };
        // `aligned >= self.written`, so `wrapping_sub` never underflows.
        let pad = aligned.wrapping_sub(self.written);
        match self.put_zeros(slot, pad) {
            Ok(()) => Ok(self.written),
            Err(code) => Err(code),
        }
    }

    /// Append `data` to `slot` at the cursor position and return its opaque
    /// [`WrittenSpan`] token.
    ///
    /// # Errors
    ///
    /// As [`Self::put_slice`].
    pub fn put_slice_span(
        &mut self,
        slot: &mut [u8],
        data: &[u8],
    ) -> Result<WrittenSpan, UStatusCode> {
        let start = self.written;
        match self.put_slice(slot, data) {
            Ok(()) => Ok(WrittenSpan {
                start,
                len: data.len(),
            }),
            Err(code) => Err(code),
        }
    }

    /// Shared checked tail writer used by [`Self::encode_tail`],
    /// [`Self::write_native_tail`], and enveloped writers.
    pub(super) fn write_tail_with<B: EnvelopedPayload>(
        &mut self,
        slot: &mut [u8],
        body: &B,
    ) -> Result<WrittenSpan, UStatusCode> {
        if self.overrun {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        let start = self.written;
        let tail = match slot.get_mut(start..) {
            Some(tail) => tail,
            None => {
                self.overrun = true;
                return Err(UStatusCode::from_code(UCode::OutOfRange));
            }
        };
        let used = match body.write_tail(tail) {
            Ok(used) => used,
            Err(code) => {
                self.overrun = true;
                return Err(code);
            }
        };
        let next = match start.checked_add(used) {
            Some(stop) if stop <= MAX_LOAN_LEN && stop <= slot.len() => stop,
            _ => {
                self.overrun = true;
                return Err(UStatusCode::from_code(UCode::OutOfRange));
            }
        };
        self.written = next;
        Ok(WrittenSpan { start, len: used })
    }

    /// Encode `message` directly into `slot[self.written..]` using
    /// [`encode_checked`], advancing the cursor and returning an opaque
    /// [`WrittenSpan`] token.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun or length overflow, otherwise the
    /// normalized codec refusal. Marks the cursor overrun on any error.
    pub fn encode_tail<W: USerializedWireCore>(
        &mut self,
        slot: &mut [u8],
        codec: &W,
        message: &W::Message,
    ) -> Result<WrittenSpan, UStatusCode> {
        self.write_tail_with(slot, &SerializedTail { codec, message })
    }

    /// Write a native `value` directly into `slot[self.written..]` using
    /// [`write_checked`], advancing the cursor and returning an opaque
    /// [`WrittenSpan`] token. The tail is cleared first so layout padding stays zero.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun or length overflow, otherwise the
    /// normalized native codec refusal. Marks the cursor overrun on any error.
    pub fn write_native_tail<W: UNativeWire>(
        &mut self,
        slot: &mut [u8],
        codec: &W,
        value: &W::Native,
    ) -> Result<WrittenSpan, UStatusCode> {
        self.write_tail_with(slot, &NativeTail { codec, value })
    }

    /// Disjointly borrow `reserved` (mutable) and `body` (read-only) along with
    /// the cursor's total written length `outer_len` for in-place envelope sealing.
    ///
    /// Centralizes `split_at_mut` so callers and framing combinators never write
    /// manual gap or offset arithmetic.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun or if `slot` is shorter than
    /// [`Self::written`]; [`UCode::InvalidArgument`] if `reserved` does not
    /// precede `body` or `body` extends past [`Self::written`].
    pub fn split_reserved_and_body<'s>(
        &self,
        slot: &'s mut [u8],
        reserved: ReservedSpan,
        body: WrittenSpan,
    ) -> Result<(&'s mut [u8], &'s [u8], usize), UStatusCode> {
        if self.overrun || self.written > slot.len() {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        let res_stop = match reserved.start.checked_add(reserved.len) {
            Some(stop) if stop <= body.start => stop,
            _ => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
        };
        let body_stop = match body.start.checked_add(body.len) {
            Some(stop) if stop <= self.written => stop,
            _ => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
        };
        let (head, tail) = slot.split_at_mut(res_stop);
        let hdr_slot = match head.get_mut(reserved.start..) {
            Some(hdr) => hdr,
            None => return Err(UStatusCode::from_code(UCode::Internal)),
        };
        // `res_stop <= body.start <= body_stop`, so neither subtraction underflows.
        let rel_start = body.start.wrapping_sub(res_stop);
        let rel_stop = body_stop.wrapping_sub(res_stop);
        let body_slice = match tail.get(rel_start..rel_stop) {
            Some(bytes) => bytes,
            None => return Err(UStatusCode::from_code(UCode::Internal)),
        };
        Ok((hdr_slot, body_slice, self.written))
    }

    /// Exact-length backfill of a previously reserved span without advancing
    /// [`Self::written`] or overwriting past `reserved`.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`] on prior overrun or if `reserved` does not lie
    /// within the written prefix of `slot`; [`UCode::InvalidArgument`] when
    /// `bytes.len() != reserved.len()`. Marks the cursor overrun on any error.
    pub fn backfill(
        &mut self,
        slot: &mut [u8],
        reserved: ReservedSpan,
        bytes: &[u8],
    ) -> Result<(), UStatusCode> {
        if self.overrun {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        if bytes.len() != reserved.len {
            self.overrun = true;
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        }
        match reserved.start.checked_add(reserved.len) {
            Some(stop) if stop <= self.written && stop <= slot.len() => {}
            _ => {
                self.overrun = true;
                return Err(UStatusCode::from_code(UCode::OutOfRange));
            }
        }
        if !copy_into(slot, reserved.start, bytes) {
            self.overrun = true;
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        Ok(())
    }
}

impl WriteFault {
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

impl ReceiveFault {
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

/// Finalize one slot-write result: zero unused tails on short writes, or wipe
/// the entire slot on overclaim or writer refusal.
pub(super) fn settle_slot_write(
    slot: &mut [u8],
    capacity: u32,
    result: Result<u32, UStatusCode>,
) -> Result<u32, WriteFault> {
    match result {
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

/// Settle a reserved TX slot once after writing its present payload.
pub(super) fn settle_publish_outcome<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    tx: TxReservation,
    outcome: Result<u32, WriteFault>,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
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

/// Run `writer` (when `payload_len` is `Some`) on an already-reserved slot and settle once.
pub(super) fn finish_publish<P, W, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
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
    settle_publish_outcome(port, tx, outcome)
}

/// Combine the lease return result with the observation outcome.
pub(super) fn finish_return_outcome(
    returned: Result<(), ReturnRefused>,
    outcome: AcquiredOutcome,
) -> Result<ReceiveOutcome, ReceiveFailure> {
    match returned {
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

pub(super) fn refuse_slot(slot: &mut [u8], code: UStatusCode) -> Result<u32, UStatusCode> {
    wipe_slice(slot);
    Err(code)
}

pub(super) fn finish_slot(slot: &mut [u8], cursor: &SlotCursor) -> Result<u32, UStatusCode> {
    match cursor.finish() {
        Ok(len) => {
            zero_tail(slot, cursor.written());
            Ok(len)
        }
        Err(code) => refuse_slot(slot, code),
    }
}

/// Seal `envelope` in place over opaque `reserved` and `body` spans using
/// [`SlotCursor::split_reserved_and_body`] (zero manual offset arithmetic).
pub(super) fn seal_cursor_envelope<E: WireEnvelope>(
    envelope: &mut E,
    slot: &mut [u8],
    cursor: &SlotCursor,
    reserved: ReservedSpan,
    body: WrittenSpan,
) -> Result<u32, UStatusCode> {
    let (hdr_slot, body_bytes, outer_len) =
        match cursor.split_reserved_and_body(slot, reserved, body) {
            Ok(parts) => parts,
            Err(code) => return refuse_slot(slot, code),
        };
    match envelope.seal_in_place(hdr_slot, body_bytes, outer_len) {
        Ok(()) => finish_slot(slot, cursor),
        Err(code) => refuse_slot(slot, CommitRefused::not_exposed(code).status()),
    }
}

/// First-order [`LoanWriter`] that encodes a serialized message directly into a
/// reserved slot with zero intermediate staging copies. Clears unused capacity
/// on success and the entire slot on error.
#[must_use]
pub struct WireWriter<'a, W: USerializedWireCore> {
    codec: &'a W,
    message: &'a W::Message,
}

impl<'a, W: USerializedWireCore> WireWriter<'a, W> {
    /// Pair a serialized wire codec with the message to encode into the slot.
    pub const fn new(codec: &'a W, message: &'a W::Message) -> Self {
        Self { codec, message }
    }
}

impl<W: USerializedWireCore> LoanWriter for WireWriter<'_, W> {
    fn required_wire_format(&self) -> Option<WireFormatId> {
        Some(self.codec.wire_format())
    }

    fn write(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        let used = match encode_checked(self.codec, self.message, slot) {
            Ok(used) => used,
            Err(code) => return Err(code),
        };
        if used > MAX_LOAN_LEN {
            return refuse_slot(slot, UStatusCode::from_code(UCode::OutOfRange));
        }
        zero_tail(slot, used);
        Ok(used as u32)
    }
}

/// Settle a reserved split TX slot once after writing its present payload.
pub(super) fn settle_tx_publish_outcome<P: UZeroCopyTx>(
    port: &mut P,
    tx: TxReservation,
    outcome: Result<u32, WriteFault>,
) -> Result<(), PublishFailure> {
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

/// Reserve a slot from capacity-erased [`FrameMetaRef`], run `writer` for present
/// payloads, and settle once without allocating an owned [`FrameMeta`] on the caller's stack.
///
/// # Errors
///
/// As [`publish_with`].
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
    if let Err(err) = check_writer_format(writer, metadata.payload_len(), metadata.wire_format()) {
        return Err(err);
    }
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
    settle_tx_publish_outcome(port, tx, outcome)
}

/// Reserve a slot on a split [`UZeroCopyTx`] handle using a directional [`TxRoute`]
/// and capacity-erased [`FrameMetaRef`], run `writer` for present payloads, and settle once.
///
/// # Errors
///
/// As [`publish_with`].
#[must_use = "handle publication failure and recover any retained reservation"]
pub fn publish_tx_with<P: UZeroCopyTx, W: LoanWriter>(
    port: &mut P,
    route: TxRoute,
    metadata: &FrameMetaRef<'_>,
    writer: &mut W,
) -> Result<(), PublishFailure> {
    if let Err(err) = check_writer_format(writer, metadata.payload_len(), metadata.wire_format()) {
        return Err(err);
    }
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
    finish_return_outcome(port.return_rx(rx), outcome)
}
