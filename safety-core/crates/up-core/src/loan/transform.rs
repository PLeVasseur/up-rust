// SPDX-License-Identifier: Apache-2.0
//! Disjoint gateway transforms, cross-transport bridging, and [`EnvelopedTransform`].

use super::cursor::{seal_cursor_envelope, WrittenSpan};
use super::readers::{header_only_from_span, header_only_status_or_internal, verify_frame_span};
use super::{transform_with, wipe_slice, zero_tail, LoanTransform, SlotCursor, TransformFailure};
use crate::frame::{DrainMark, FrameMeta, RouteHandle};
use crate::lease::{RxLease, TxReservation};
use crate::platform::u32_to_usize;
use crate::status::{UCode, UStatusCode};
use crate::transport::{copy_into, CommitRefused, RxPoll, UZeroCopyTransportCore};
use crate::wire::{NoEnvelope, VerifiedSpan, WireEnvelope, WireEnvelopeVerify};

/// Opt-in disjoint `(rx, tx)` slot view on a single zero-copy transport for
/// stateful in-place transforms (such as [`EnvelopedTransform`]) that borrow
/// caller verifiers or envelopes across frames without staging buffers.
pub trait UZeroCopyDisjointSlots {
    /// Borrow the writable TX slot slice, ready RX payload bytes, and RX
    /// payload-presence flag simultaneously for distinct live tokens `rx` and `tx`.
    ///
    /// When `rx_has_payload` is `false`, `rx_bytes` is empty (`&[]`).
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for stale, foreign, or aliased tokens, or
    /// [`UCode::Internal`] when slot metadata and storage disagree.
    fn disjoint_slots_mut(
        &mut self,
        rx: &RxLease,
        tx: &TxReservation,
    ) -> Result<(&mut [u8], &[u8], bool), UStatusCode>;
}

/// Outcome of [`receive_and_transform_with`] when no failure occurred.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum TransformOutcome {
    /// One frame was received, transformed (`u32` written bytes), committed, and returned.
    Transformed(u32),
    /// No frame was queued below the drain mark (no lease or reservation taken).
    Empty,
    /// The polling budget ran out (no lease or reservation taken).
    WorkLimit,
}

/// Finalize one transform slot write: zero unused tails on short writes, or
/// wipe the entire output slot on overclaim or transform refusal.
fn settle_transform_output(
    output: &mut [u8],
    result: Result<u32, UStatusCode>,
) -> Result<u32, UStatusCode> {
    match result {
        Ok(written) => {
            let written_len = u32_to_usize(written);
            if written_len <= output.len() {
                zero_tail(output, written_len);
                Ok(written)
            } else {
                wipe_slice(output);
                Err(UStatusCode::from_code(UCode::OutOfRange))
            }
        }
        Err(refusal) => {
            wipe_slice(output);
            Err(CommitRefused::not_exposed(refusal).status())
        }
    }
}

/// Settle `tx` and `rx` on one transport after transforming into `tx`.
pub(super) fn settle_transform_loans<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    rx: RxLease,
    tx: TxReservation,
    tx_has_payload: bool,
    answer: Result<u32, UStatusCode>,
) -> Result<u32, TransformFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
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

/// Settle `tx` on `tx_port` and `rx` on `rx_port` after bridging between two transports.
fn settle_bridge_loans<
    P1,
    P2,
    const RX_TOKEN_CAP: usize,
    const RX_TRACE_CAP: usize,
    const TX_TOKEN_CAP: usize,
    const TX_TRACE_CAP: usize,
>(
    rx_port: &mut P1,
    rx: RxLease,
    tx_port: &mut P2,
    tx: TxReservation,
    tx_has_payload: bool,
    answer: Result<u32, UStatusCode>,
) -> Result<u32, TransformFailure>
where
    P1: UZeroCopyTransportCore<RX_TOKEN_CAP, RX_TRACE_CAP>,
    P2: UZeroCopyTransportCore<TX_TOKEN_CAP, TX_TRACE_CAP>,
{
    let (cause, written, tx_refused) = match answer {
        Ok(len) => {
            let commit_len = if tx_has_payload { Some(len) } else { None };
            let tx_err = match tx_port.commit_loan(tx, commit_len) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            (None, len, tx_err)
        }
        Err(refusal) => {
            let normalized = CommitRefused::not_exposed(refusal).status();
            let tx_err = match tx_port.abort_loan(tx) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            (Some(normalized), 0, tx_err)
        }
    };
    let rx_refused = match rx_port.return_loan(rx) {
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

enum PollReserveOutcome {
    Ready(RxLease, TxReservation),
    Empty,
    WorkLimit,
}

/// Poll `rx_route` and reserve a matching TX slot on `tx_route`, immediately
/// returning any acquired RX lease if TX reservation fails.
fn poll_and_reserve_transform<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    rx_route: RouteHandle,
    mark: DrainMark,
    tx_route: RouteHandle,
    tx_metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
) -> Result<PollReserveOutcome, TransformFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    let rx = match port.try_receive_loan(rx_route, mark) {
        Ok(RxPoll::Frame(rx)) => rx,
        Ok(RxPoll::Empty) => return Ok(PollReserveOutcome::Empty),
        Ok(RxPoll::WorkLimit) => return Ok(PollReserveOutcome::WorkLimit),
        Err(refusal) => {
            return Err(TransformFailure {
                cause: Some(CommitRefused::not_exposed(refusal).status()),
                tx_refused: None,
                rx_refused: None,
            });
        }
    };
    match port.reserve_loan(tx_route, tx_metadata) {
        Ok(tx) => Ok(PollReserveOutcome::Ready(rx, tx)),
        Err(refusal) => {
            let normalized = CommitRefused::not_exposed(refusal).status();
            let rx_refused = match port.return_loan(rx) {
                Ok(()) => None,
                Err(debt) => Some(debt),
            };
            Err(TransformFailure {
                cause: Some(normalized),
                tx_refused: None,
                rx_refused,
            })
        }
    }
}

/// Poll `rx_route` once, reserve a TX slot on `tx_route` for `tx_metadata`,
/// transform directly via [`transform_with`], and return any acquired RX lease
/// immediately if TX reservation fails (zero slot leak without `Drop`).
///
/// `Empty` and `WorkLimit` take neither an RX lease nor a TX reservation.
///
/// # Errors
///
/// [`TransformFailure`] carrying `(cause, tx_refused, rx_refused)` in order.
#[must_use = "handle transform failure and recover any retained tokens"]
pub fn receive_and_transform_with<P, X, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    rx_route: RouteHandle,
    mark: DrainMark,
    tx_route: RouteHandle,
    tx_metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    op: &mut X,
) -> Result<TransformOutcome, TransformFailure>
where
    P: super::UZeroCopyTransformCore<TOKEN_CAP, TRACE_CAP>,
    X: LoanTransform,
{
    let (rx, tx) = match poll_and_reserve_transform(port, rx_route, mark, tx_route, tx_metadata) {
        Ok(PollReserveOutcome::Ready(rx, tx)) => (rx, tx),
        Ok(PollReserveOutcome::Empty) => return Ok(TransformOutcome::Empty),
        Ok(PollReserveOutcome::WorkLimit) => return Ok(TransformOutcome::WorkLimit),
        Err(failure) => return Err(failure),
    };
    match transform_with(port, rx, tx, tx_metadata.payload_len().is_some(), op) {
        Ok(written) => Ok(TransformOutcome::Transformed(written)),
        Err(failure) => Err(failure),
    }
}

/// Borrow `rx` on `rx_port` and `tx` on a distinct `tx_port`, run `op`, wipe on
/// fault or overclaim, and zero unused tails on short writes.
fn bridge_into<
    P1,
    P2,
    X,
    const RX_TOKEN_CAP: usize,
    const RX_TRACE_CAP: usize,
    const TX_TOKEN_CAP: usize,
    const TX_TRACE_CAP: usize,
>(
    rx_port: &P1,
    rx: &RxLease,
    tx_port: &mut P2,
    tx: &TxReservation,
    op: &mut X,
) -> Result<u32, UStatusCode>
where
    P1: UZeroCopyTransportCore<RX_TOKEN_CAP, RX_TRACE_CAP>,
    P2: UZeroCopyTransportCore<TX_TOKEN_CAP, TX_TRACE_CAP>,
    X: LoanTransform,
{
    let rx_metadata = match rx_port.lease_meta(rx) {
        Ok(metadata) => metadata,
        Err(refusal) => return Err(CommitRefused::not_exposed(refusal).status()),
    };
    let input = match rx_port.view(rx) {
        Ok(bytes) => bytes,
        Err(refusal) => return Err(CommitRefused::not_exposed(refusal).status()),
    };
    if !rx_metadata.describes(input) {
        return Err(UStatusCode::from_code(UCode::Internal));
    }
    let output = match tx_port.slot_mut(tx) {
        Ok(slot) => slot,
        Err(refusal) => return Err(CommitRefused::not_exposed(refusal).status()),
    };
    let rx_ref = rx_metadata.as_frame_ref();
    let result = op.apply(&rx_ref, input, output);
    settle_transform_output(output, result)
}

/// Bridge one acquired RX frame on `rx_port` directly into one reserved TX slot
/// on a distinct `tx_port` (e.g. CAN-FD -> Ethernet, including across distinct
/// header capacity profiles) with zero staging buffers and a single RX -> TX copy.
///
/// Reuses [`LoanTransform`] and [`TransformFailure`], settles `tx` once
/// (committing on success or aborting on failure), and always attempts
/// `rx_port.return_loan(rx)` once.
///
/// # Errors
///
/// [`TransformFailure`] carrying `(cause, tx_refused, rx_refused)` in order.
#[must_use = "handle bridge failure and recover any retained tokens"]
pub fn bridge_with<
    P1,
    P2,
    X,
    const RX_TOKEN_CAP: usize,
    const RX_TRACE_CAP: usize,
    const TX_TOKEN_CAP: usize,
    const TX_TRACE_CAP: usize,
>(
    rx_port: &mut P1,
    rx: RxLease,
    tx_port: &mut P2,
    tx: TxReservation,
    tx_has_payload: bool,
    op: &mut X,
) -> Result<u32, TransformFailure>
where
    P1: UZeroCopyTransportCore<RX_TOKEN_CAP, RX_TRACE_CAP>,
    P2: UZeroCopyTransportCore<TX_TOKEN_CAP, TX_TRACE_CAP>,
    X: LoanTransform,
{
    let answer = bridge_into(rx_port, &rx, tx_port, &tx, op);
    settle_bridge_loans(rx_port, rx, tx_port, tx, tx_has_payload, answer)
}

/// Copy one validated `(offset, len)` span from `inner` into `output` at `start + offset`.
fn copy_one_sanitized_span(
    output: &mut [u8],
    start: usize,
    inner: &[u8],
    offset: usize,
    len: usize,
) -> Result<(), UStatusCode> {
    let stop = match offset.checked_add(len) {
        Some(stop) if stop <= inner.len() => stop,
        _ => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
    };
    let src = match inner.get(offset..stop) {
        Some(bytes) => bytes,
        None => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
    };
    let dst_off = match start.checked_add(offset) {
        Some(off) => off,
        None => return Err(UStatusCode::from_code(UCode::OutOfRange)),
    };
    if !copy_into(output, dst_off, src) {
        return Err(UStatusCode::from_code(UCode::OutOfRange));
    }
    Ok(())
}

/// Read one `(offset, len)` span by value without holding a slice borrow inside a loop.
fn span_at(spans: &[(usize, usize)], idx: usize) -> Option<(usize, usize)> {
    match spans.get(idx) {
        Some(pair) => Some(*pair),
        None => None,
    }
}

/// Zero `inner.len()` bytes inside `output` via `cursor` and copy only the
/// validated `(offset, len)` ranges listed in `covered_spans`, preventing
/// untrusted padding bytes from crossing trust boundaries.
fn put_sanitized_span(
    cursor: &mut SlotCursor,
    output: &mut [u8],
    inner: &[u8],
    covered_spans: &[(usize, usize)],
) -> Result<WrittenSpan, UStatusCode> {
    let start = cursor.written();
    match cursor.put_zeros(output, inner.len()) {
        Ok(()) => {}
        Err(code) => return Err(code),
    }
    let mut idx = 0usize;
    let mut fault: Option<UStatusCode> = None;
    while idx < covered_spans.len() && fault.is_none() {
        if let Some((offset, len)) = span_at(covered_spans, idx) {
            if let Err(code) = copy_one_sanitized_span(output, start, inner, offset, len) {
                fault = Some(code);
            }
        }
        // `idx < covered_spans.len() <= usize::MAX`, so this never wraps.
        idx = idx.wrapping_add(1);
    }
    match fault {
        Some(code) => Err(code),
        None => Ok(WrittenSpan {
            start,
            len: inner.len(),
        }),
    }
}

/// Reserve, align, write or sanitize `inner`, and seal `envelope` in place with
/// tail returns in both branches (zero post-match borrow joins for Aeneas).
fn seal_enveloped_payload<E: WireEnvelope>(
    envelope: &mut E,
    output: &mut [u8],
    inner: &[u8],
    covered_spans: &[(usize, usize)],
    sanitize: bool,
) -> Result<u32, UStatusCode> {
    let mut cursor = SlotCursor::new();
    let reserved = match cursor.reserve_span(output, envelope.header_len()) {
        Ok(span) => span,
        Err(code) => return Err(code),
    };
    match cursor.align_to(output, envelope.payload_align()) {
        Ok(_) => {}
        Err(code) => return Err(code),
    }
    if sanitize {
        match put_sanitized_span(&mut cursor, output, inner, covered_spans) {
            Ok(body) => seal_cursor_envelope(envelope, output, &cursor, reserved, body),
            Err(code) => Err(code),
        }
    } else {
        match cursor.put_slice_span(output, inner) {
            Ok(body) => seal_cursor_envelope(envelope, output, &cursor, reserved, body),
            Err(code) => Err(code),
        }
    }
}

/// Scoped zero-copy transform that strips, protects, re-seals, or sanitizes
/// and re-seals an outer [`WireEnvelope`] directly from a loaned RX slot into a
/// reserved TX slot with zero intermediate staging buffer.
#[must_use]
pub struct EnvelopedTransform<'a, V, E> {
    verifier: Option<&'a mut V>,
    envelope: Option<&'a mut E>,
    covered_spans: &'a [(usize, usize)],
    sanitize: bool,
    pub(super) last_verified: Option<VerifiedSpan>,
}

impl<'a, V: WireEnvelopeVerify, E: WireEnvelope> EnvelopedTransform<'a, V, E> {
    /// Verify the incoming envelope and re-seal its inner payload under `envelope`.
    pub fn re_seal(verifier: &'a mut V, envelope: &'a mut E) -> Self {
        Self {
            verifier: Some(verifier),
            envelope: Some(envelope),
            covered_spans: &[],
            sanitize: false,
            last_verified: None,
        }
    }

    /// Verify the incoming envelope, zero every uncovered padding byte inside
    /// the TX slot by copying only the `(offset, len)` ranges listed in
    /// `covered_spans`, and re-seal under `envelope` with zero staging buffers.
    pub fn re_seal_sanitized(
        verifier: &'a mut V,
        envelope: &'a mut E,
        covered_spans: &'a [(usize, usize)],
    ) -> Self {
        Self {
            verifier: Some(verifier),
            envelope: Some(envelope),
            covered_spans,
            sanitize: true,
            last_verified: None,
        }
    }
}

impl<'a, V: WireEnvelopeVerify> EnvelopedTransform<'a, V, NoEnvelope> {
    /// Verify and strip the incoming outer envelope, copying only the inner payload.
    pub fn strip(verifier: &'a mut V) -> Self {
        Self {
            verifier: Some(verifier),
            envelope: None,
            covered_spans: &[],
            sanitize: false,
            last_verified: None,
        }
    }
}

impl<'a, E: WireEnvelope> EnvelopedTransform<'a, NoEnvelope, E> {
    /// Wrap an unprotected incoming payload in `envelope` directly inside the TX slot.
    pub fn protect(envelope: &'a mut E) -> Self {
        Self {
            verifier: None,
            envelope: Some(envelope),
            covered_spans: &[],
            sanitize: false,
            last_verified: None,
        }
    }
}

impl<V, E> EnvelopedTransform<'_, V, E> {
    /// The [`VerifiedSpan`] recorded by the most recent incoming verification, if any.
    #[must_use]
    pub const fn last_verified(&self) -> Option<VerifiedSpan> {
        self.last_verified
    }

    /// The verified header-only control/error status from the most recent apply, if any.
    #[must_use]
    pub const fn header_only_status(&self) -> Option<UStatusCode> {
        header_only_from_span(self.last_verified)
    }
}

impl<V: WireEnvelopeVerify, E: WireEnvelope> EnvelopedTransform<'_, V, E> {
    /// Execute strip, protect, re-seal, or sanitized re-seal from `input` into `output`.
    ///
    /// # Errors
    ///
    /// The verifier's refusal, [`UCode::Internal`] on overclaim, the verified
    /// header-only status, [`UCode::InvalidArgument`] on absent input or out-of-bounds
    /// sanitization spans, or the sealing/cursor refusal.
    #[must_use = "handle a refused enveloped transform"]
    pub fn apply_slot(
        &mut self,
        input: Option<&[u8]>,
        output: &mut [u8],
    ) -> Result<u32, UStatusCode> {
        let covered = self.covered_spans;
        let sanitize = self.sanitize;
        self.last_verified = None;
        let inner = match &mut self.verifier {
            Some(verifier) => match verify_frame_span(*verifier, input, &mut self.last_verified) {
                Ok(Some(slice)) => slice,
                Ok(None) => return Err(header_only_status_or_internal(self.last_verified)),
                Err(code) => return Err(code),
            },
            None => match input {
                Some(slice) => slice,
                None => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
            },
        };
        match &mut self.envelope {
            Some(envelope) => seal_enveloped_payload(*envelope, output, inner, covered, sanitize),
            None => {
                let mut cursor = SlotCursor::new();
                match cursor.put_slice(output, inner) {
                    Ok(()) => cursor.finish(),
                    Err(code) => Err(code),
                }
            }
        }
    }

    fn apply_and_settle(
        &mut self,
        output: &mut [u8],
        rx_bytes: &[u8],
        rx_has_payload: bool,
    ) -> Result<u32, UStatusCode> {
        if rx_has_payload {
            let written = self.apply_slot(Some(rx_bytes), output);
            settle_transform_output(output, written)
        } else {
            let written = self.apply_slot(None, output);
            settle_transform_output(output, written)
        }
    }

    fn apply_disjoint_on<P: UZeroCopyDisjointSlots>(
        &mut self,
        port: &mut P,
        rx: &RxLease,
        tx: &TxReservation,
    ) -> Result<u32, UStatusCode> {
        match port.disjoint_slots_mut(rx, tx) {
            Ok((output, rx_bytes, rx_has_payload)) => {
                self.apply_and_settle(output, rx_bytes, rx_has_payload)
            }
            Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
        }
    }

    /// Transform `rx` into `tx` on one transport supporting [`UZeroCopyDisjointSlots`],
    /// settle `tx`, and always attempt `return_loan(rx)`.
    ///
    /// # Errors
    ///
    /// As [`transform_with`].
    #[must_use = "handle transform failure and recover any retained tokens"]
    pub fn transform_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        rx: RxLease,
        tx: TxReservation,
        tx_has_payload: bool,
    ) -> Result<u32, TransformFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyDisjointSlots,
    {
        let answer = self.apply_disjoint_on(port, &rx, &tx);
        settle_transform_loans(port, rx, tx, tx_has_payload, answer)
    }

    /// Poll `rx_route` once, reserve a TX slot on `tx_route`, transform in place
    /// via [`Self::transform_on`], and return any acquired RX lease immediately
    /// if TX reservation fails.
    ///
    /// # Errors
    ///
    /// As [`receive_and_transform_with`].
    #[must_use = "handle transform failure and recover any retained tokens"]
    pub fn receive_and_transform_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        rx_route: RouteHandle,
        mark: DrainMark,
        tx_route: RouteHandle,
        tx_metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<TransformOutcome, TransformFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyDisjointSlots,
    {
        let (rx, tx) = match poll_and_reserve_transform(port, rx_route, mark, tx_route, tx_metadata)
        {
            Ok(PollReserveOutcome::Ready(rx, tx)) => (rx, tx),
            Ok(PollReserveOutcome::Empty) => return Ok(TransformOutcome::Empty),
            Ok(PollReserveOutcome::WorkLimit) => return Ok(TransformOutcome::WorkLimit),
            Err(failure) => return Err(failure),
        };
        match self.transform_on(port, rx, tx, tx_metadata.payload_len().is_some()) {
            Ok(written) => Ok(TransformOutcome::Transformed(written)),
            Err(failure) => Err(failure),
        }
    }

    fn bridge_into_slot<
        P1,
        P2,
        const RX_TOKEN_CAP: usize,
        const RX_TRACE_CAP: usize,
        const TX_TOKEN_CAP: usize,
        const TX_TRACE_CAP: usize,
    >(
        &mut self,
        rx_port: &P1,
        rx: &RxLease,
        tx_port: &mut P2,
        tx: &TxReservation,
    ) -> Result<u32, UStatusCode>
    where
        P1: UZeroCopyTransportCore<RX_TOKEN_CAP, RX_TRACE_CAP>,
        P2: UZeroCopyTransportCore<TX_TOKEN_CAP, TX_TRACE_CAP>,
    {
        let rx_metadata = match rx_port.lease_meta(rx) {
            Ok(metadata) => metadata,
            Err(refusal) => return Err(CommitRefused::not_exposed(refusal).status()),
        };
        let input = match rx_port.view(rx) {
            Ok(bytes) => bytes,
            Err(refusal) => return Err(CommitRefused::not_exposed(refusal).status()),
        };
        if !rx_metadata.describes(input) {
            return Err(UStatusCode::from_code(UCode::Internal));
        }
        let output = match tx_port.slot_mut(tx) {
            Ok(slot) => slot,
            Err(refusal) => return Err(CommitRefused::not_exposed(refusal).status()),
        };
        let written = self.apply_slot(input, output);
        settle_transform_output(output, written)
    }

    /// Bridge one acquired RX frame on `rx_port` directly into one reserved TX
    /// slot on a distinct `tx_port` (including across distinct header capacity
    /// profiles) with zero staging buffers and one copy.
    ///
    /// # Errors
    ///
    /// As [`bridge_with`].
    #[must_use = "handle bridge failure and recover any retained tokens"]
    pub fn bridge_on<
        P1,
        P2,
        const RX_TOKEN_CAP: usize,
        const RX_TRACE_CAP: usize,
        const TX_TOKEN_CAP: usize,
        const TX_TRACE_CAP: usize,
    >(
        &mut self,
        rx_port: &mut P1,
        rx: RxLease,
        tx_port: &mut P2,
        tx: TxReservation,
        tx_has_payload: bool,
    ) -> Result<u32, TransformFailure>
    where
        P1: UZeroCopyTransportCore<RX_TOKEN_CAP, RX_TRACE_CAP>,
        P2: UZeroCopyTransportCore<TX_TOKEN_CAP, TX_TRACE_CAP>,
    {
        let answer = self.bridge_into_slot(rx_port, &rx, tx_port, &tx);
        settle_bridge_loans(rx_port, rx, tx_port, tx, tx_has_payload, answer)
    }
}
