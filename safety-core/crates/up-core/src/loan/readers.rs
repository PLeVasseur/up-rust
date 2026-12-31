// SPDX-License-Identifier: Apache-2.0
//! Scoped RX combinators sharing one unified zero-`&mut` verification/decode engine.

use super::cursor::finish_return_outcome;
use super::{
    refusal_status, AcquiredOutcome, LoanReader, ReceiveFailure, ReceiveFault, ReceiveOutcome,
};
use crate::frame::{DrainMark, FrameMeta, FrameMetaRef, RouteHandle, RxRoute};
use crate::status::{UCode, UStatusCode};
use crate::transport::{CommitRefused, RxPoll, UZeroCopyRx, UZeroCopyTransportCore};
use crate::wire::{
    decode_into_checked, inspect_checked, NoEnvelope, UNativeWire, USerializedWireCore,
    VerifiedSpan, WireEnvelopeVerify,
};

/// Extract the [`UStatusCode`] when `span` recorded a verified header-only reply.
pub(super) const fn header_only_from_span(span: Option<VerifiedSpan>) -> Option<UStatusCode> {
    match span {
        Some(VerifiedSpan::HeaderOnly(status)) => Some(status),
        _ => None,
    }
}

/// Convert an already-verified header-only span into its normalized error status.
pub(super) const fn header_only_status_or_internal(span: Option<VerifiedSpan>) -> UStatusCode {
    match span {
        Some(VerifiedSpan::HeaderOnly(status)) => refusal_status(status),
        _ => UStatusCode::from_code(UCode::Internal),
    }
}

/// Verify an incoming outer frame and borrow its inner payload slice, recording
/// [`VerifiedSpan`] (including header-only replies).
pub(super) fn verify_frame_span<'a, V: WireEnvelopeVerify>(
    verifier: &mut V,
    bytes: Option<&'a [u8]>,
    last_verified: &mut Option<VerifiedSpan>,
) -> Result<Option<&'a [u8]>, UStatusCode> {
    *last_verified = None;
    let payload = match bytes {
        Some(payload) => payload,
        None => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
    };
    let span = match verifier.verify_span(payload) {
        Ok(span) => span,
        Err(code) => return Err(CommitRefused::not_exposed(code).status()),
    };
    match span {
        VerifiedSpan::Payload { offset, len } => {
            let stop = match offset.checked_add(len) {
                Some(stop) => stop,
                None => return Err(UStatusCode::from_code(UCode::Internal)),
            };
            match payload.get(offset..stop) {
                Some(inner) => {
                    *last_verified = Some(span);
                    Ok(Some(inner))
                }
                None => Err(UStatusCode::from_code(UCode::Internal)),
            }
        }
        VerifiedSpan::HeaderOnly(_) => {
            *last_verified = Some(span);
            Ok(None)
        }
    }
}

/// Internal zero-`&mut` decoder strategy for scoped RX combinators.
trait VerifiedInner<Out> {
    fn apply_verified(
        &self,
        metadata: &FrameMetaRef<'_>,
        inner: &[u8],
        out: &mut Out,
    ) -> Result<(), UStatusCode>;
}

struct LoanReaderInner;

impl<R: LoanReader> VerifiedInner<R> for LoanReaderInner {
    fn apply_verified(
        &self,
        metadata: &FrameMetaRef<'_>,
        inner: &[u8],
        out: &mut R,
    ) -> Result<(), UStatusCode> {
        let payload = Some(inner);
        let meta =
            match FrameMetaRef::describe(metadata.attributes(), payload, metadata.wire_format()) {
                Ok(meta) => meta,
                Err(code) => return Err(code),
            };
        match out.read(&meta, payload) {
            Ok(()) => Ok(()),
            Err(code) => Err(CommitRefused::not_exposed(code).status()),
        }
    }
}

struct NativeInner<'a, W: UNativeWire> {
    codec: &'a W,
    layout_id: u32,
}

impl<W: UNativeWire> VerifiedInner<W::Native> for NativeInner<'_, W>
where
    W::Native: Copy,
{
    fn apply_verified(
        &self,
        _metadata: &FrameMetaRef<'_>,
        inner: &[u8],
        out: &mut W::Native,
    ) -> Result<(), UStatusCode> {
        match inspect_checked(self.codec, self.layout_id, inner) {
            Ok(value) => {
                *out = value;
                Ok(())
            }
            Err(code) => Err(code),
        }
    }
}

struct SerializedInner<'a, W: USerializedWireCore>(&'a W);

impl<W: USerializedWireCore> VerifiedInner<W::Message> for SerializedInner<'_, W> {
    fn apply_verified(
        &self,
        metadata: &FrameMetaRef<'_>,
        inner: &[u8],
        out: &mut W::Message,
    ) -> Result<(), UStatusCode> {
        decode_into_checked(self.0, metadata.wire_format(), inner, out)
    }
}

fn enveloped_read_verified<V, D, Out>(
    verifier: &mut V,
    last_verified: &mut Option<VerifiedSpan>,
    decoder: &D,
    out: &mut Out,
    metadata: &FrameMetaRef<'_>,
    bytes: Option<&[u8]>,
) -> Result<(), UStatusCode>
where
    V: WireEnvelopeVerify,
    D: VerifiedInner<Out>,
{
    *last_verified = None;
    let verified = match verify_frame_span(verifier, bytes, last_verified) {
        Ok(inner) => inner,
        Err(code) => return Err(code),
    };
    match verified {
        Some(inner) => decoder.apply_verified(metadata, inner, out),
        None => Err(header_only_status_or_internal(*last_verified)),
    }
}

fn enveloped_inspect_loan<V, D, Out, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    verifier: &mut V,
    last_verified: &mut Option<VerifiedSpan>,
    decoder: &D,
    out: &mut Out,
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
) -> AcquiredOutcome
where
    V: WireEnvelopeVerify,
    D: VerifiedInner<Out>,
{
    *last_verified = None;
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
    match enveloped_read_verified(verifier, last_verified, decoder, out, &header_ref, bytes) {
        Ok(()) => AcquiredOutcome::Frame,
        Err(refusal) => AcquiredOutcome::ReaderFailed(CommitRefused::not_exposed(refusal).status()),
    }
}

fn enveloped_inspect_rx<V, D, Out>(
    verifier: &mut V,
    last_verified: &mut Option<VerifiedSpan>,
    decoder: &D,
    out: &mut Out,
    metadata: &Result<FrameMetaRef<'_>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
) -> AcquiredOutcome
where
    V: WireEnvelopeVerify,
    D: VerifiedInner<Out>,
{
    *last_verified = None;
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
    match enveloped_read_verified(verifier, last_verified, decoder, out, header, bytes) {
        Ok(()) => AcquiredOutcome::Frame,
        Err(refusal) => AcquiredOutcome::ReaderFailed(CommitRefused::not_exposed(refusal).status()),
    }
}

fn enveloped_receive_on<P, V, D, Out, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    target: (RouteHandle, DrainMark),
    verifier: &mut V,
    last_verified: &mut Option<VerifiedSpan>,
    decoder: &D,
    out: &mut Out,
) -> Result<ReceiveOutcome, ReceiveFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    V: WireEnvelopeVerify,
    D: VerifiedInner<Out>,
{
    *last_verified = None;
    let rx = match port.try_receive_loan(target.0, target.1) {
        Ok(RxPoll::Frame(rx)) => rx,
        Ok(RxPoll::Empty) => return Ok(ReceiveOutcome::Empty),
        Ok(RxPoll::WorkLimit) => return Ok(ReceiveOutcome::WorkLimit),
        Err(refusal) => {
            return Ok(ReceiveOutcome::Failed(ReceiveFault::Poll(
                CommitRefused::not_exposed(refusal).status(),
            )))
        }
    };
    let outcome = enveloped_inspect_loan(
        verifier,
        last_verified,
        decoder,
        out,
        port.lease_meta(&rx),
        port.view(&rx),
    );
    finish_return_outcome(port.return_loan(rx), outcome)
}

fn enveloped_receive_rx_on<P, V, D, Out>(
    port: &mut P,
    target: (RxRoute, DrainMark),
    verifier: &mut V,
    last_verified: &mut Option<VerifiedSpan>,
    decoder: &D,
    out: &mut Out,
) -> Result<ReceiveOutcome, ReceiveFailure>
where
    P: UZeroCopyRx,
    V: WireEnvelopeVerify,
    D: VerifiedInner<Out>,
{
    *last_verified = None;
    let rx = match port.try_receive_rx(target.0, target.1) {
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
    let outcome = enveloped_inspect_rx(
        verifier,
        last_verified,
        decoder,
        out,
        &metadata,
        port.rx_view(&rx),
    );
    finish_return_outcome(port.return_rx(rx), outcome)
}

/// Scoped in-place reader that checks wire format and decodes a serialized
/// payload directly into caller storage (`O(1)` stack, zero payload copies,
/// zero const-generic capacity parameters).
#[must_use]
pub struct WireInPlaceReader<'a, W: USerializedWireCore> {
    codec: &'a W,
    out: &'a mut W::Message,
}

impl<'a, W: USerializedWireCore> WireInPlaceReader<'a, W> {
    /// Pair a serialized wire codec with the destination value to overwrite in place.
    pub fn new(codec: &'a W, out: &'a mut W::Message) -> Self {
        Self { codec, out }
    }

    /// Check wire format and decode `bytes` directly into the target storage.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] when `bytes` is `None` or the wire format
    /// mismatches, otherwise the codec's normalized refusal.
    #[must_use = "handle a refused in-place decode"]
    pub fn read_into(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        let mut verifier = NoEnvelope;
        let mut ignored = None;
        enveloped_read_verified(
            &mut verifier,
            &mut ignored,
            &SerializedInner(self.codec),
            self.out,
            metadata,
            bytes,
        )
    }

    /// Poll `port` once on `route`, decode any acquired frame in place, and
    /// attempt `return_loan` once on the same lease.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_loan` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    {
        let mut verifier = NoEnvelope;
        let mut ignored = None;
        enveloped_receive_on(
            port,
            (route, mark),
            &mut verifier,
            &mut ignored,
            &SerializedInner(self.codec),
            self.out,
        )
    }

    /// Poll a split [`UZeroCopyRx`] handle once on `route`, decode any acquired
    /// frame in place, and attempt `return_rx` once on the same lease.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_rx` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_rx_on<P: UZeroCopyRx>(
        &mut self,
        port: &mut P,
        route: RxRoute,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure> {
        let mut verifier = NoEnvelope;
        let mut ignored = None;
        enveloped_receive_rx_on(
            port,
            (route, mark),
            &mut verifier,
            &mut ignored,
            &SerializedInner(self.codec),
            self.out,
        )
    }
}

/// First-order, zero-HRTB scoped reader composing an outer
/// [`WireEnvelopeVerify`] with any inner [`LoanReader`] on RX.
///
/// Passes the verified inner payload slice directly to `inner` with zero
/// manual byte-offset arithmetic and zero payload copies. On a verified
/// [`VerifiedSpan::HeaderOnly`] control or error reply, fails closed without
/// invoking `inner` and records the status in [`Self::last_verified`] and
/// [`Self::header_only_status`].
#[must_use]
pub struct VerifiedReader<'a, V: WireEnvelopeVerify, R> {
    verifier: &'a mut V,
    inner: &'a mut R,
    pub(super) last_verified: Option<VerifiedSpan>,
}

impl<'a, V: WireEnvelopeVerify, R> VerifiedReader<'a, V, R> {
    /// Pair an outer envelope verifier with an inner [`LoanReader`].
    pub fn new(verifier: &'a mut V, inner: &'a mut R) -> Self {
        Self {
            verifier,
            inner,
            last_verified: None,
        }
    }

    /// The [`VerifiedSpan`] from the most recent read or receive, if verification succeeded.
    #[must_use]
    pub const fn last_verified(&self) -> Option<VerifiedSpan> {
        self.last_verified
    }

    /// The verified header-only control/error status from the most recent read, if any.
    #[must_use]
    pub const fn header_only_status(&self) -> Option<UStatusCode> {
        header_only_from_span(self.last_verified)
    }
}

impl<V: WireEnvelopeVerify, R: LoanReader> VerifiedReader<'_, V, R> {
    /// Verify the outer envelope on `bytes` and pass the inner payload slice to `inner`.
    ///
    /// # Errors
    ///
    /// The verifier's refusal, [`UCode::Internal`] on overclaim, the verified
    /// header-only status (without calling `inner`), or `inner`'s normalized refusal.
    #[must_use = "handle a refused verified read"]
    pub fn read_verified(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        enveloped_read_verified(
            self.verifier,
            &mut self.last_verified,
            &LoanReaderInner,
            self.inner,
            metadata,
            bytes,
        )
    }

    /// Poll `port` once on `route`, verify the outer envelope and invoke `inner`,
    /// and attempt `return_loan` once on the same lease.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_loan` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    {
        enveloped_receive_on(
            port,
            (route, mark),
            self.verifier,
            &mut self.last_verified,
            &LoanReaderInner,
            self.inner,
        )
    }

    /// Poll a split [`UZeroCopyRx`] handle once on `route`, verify the outer
    /// envelope and invoke `inner`, and attempt `return_rx` once on the same lease.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_rx` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_rx_on<P: UZeroCopyRx>(
        &mut self,
        port: &mut P,
        route: RxRoute,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure> {
        enveloped_receive_rx_on(
            port,
            (route, mark),
            self.verifier,
            &mut self.last_verified,
            &LoanReaderInner,
            self.inner,
        )
    }
}

/// First-order scoped reader composing an outer [`WireEnvelopeVerify`] with
/// [`inspect_checked`] for small `Copy` native values (`0` HRTBs, `0` drop glue).
#[must_use]
pub struct EnvelopedNativeReader<'a, V: WireEnvelopeVerify, W: UNativeWire> {
    verifier: &'a mut V,
    codec: &'a W,
    layout_id: u32,
    out: &'a mut W::Native,
    pub(super) last_verified: Option<VerifiedSpan>,
}

impl<'a, V: WireEnvelopeVerify, W: UNativeWire> EnvelopedNativeReader<'a, V, W> {
    /// Pair an outer envelope verifier, native codec, expected layout ID, and output slot.
    pub fn new(verifier: &'a mut V, codec: &'a W, layout_id: u32, out: &'a mut W::Native) -> Self {
        Self {
            verifier,
            codec,
            layout_id,
            out,
            last_verified: None,
        }
    }

    /// The [`VerifiedSpan`] from the most recent read or receive, if verification succeeded.
    #[must_use]
    pub const fn last_verified(&self) -> Option<VerifiedSpan> {
        self.last_verified
    }

    /// The verified header-only control/error status from the most recent read, if any.
    #[must_use]
    pub const fn header_only_status(&self) -> Option<UStatusCode> {
        header_only_from_span(self.last_verified)
    }
}

impl<V: WireEnvelopeVerify, W: UNativeWire> EnvelopedNativeReader<'_, V, W>
where
    W::Native: Copy,
{
    /// Verify the outer envelope on `bytes` and inspect the inner native value into `out`.
    ///
    /// # Errors
    ///
    /// The verifier's refusal, [`UCode::Internal`] on overclaim, the verified
    /// header-only status (without mutating `out`), or [`inspect_checked`]'s refusal.
    #[must_use = "handle a refused native enveloped read"]
    pub fn read_native(&mut self, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        let verified = match verify_frame_span(self.verifier, bytes, &mut self.last_verified) {
            Ok(inner) => inner,
            Err(code) => return Err(code),
        };
        match verified {
            Some(inner) => match inspect_checked(self.codec, self.layout_id, inner) {
                Ok(value) => {
                    *self.out = value;
                    Ok(())
                }
                Err(code) => Err(code),
            },
            None => Err(header_only_status_or_internal(self.last_verified)),
        }
    }

    /// Poll `port` once on `route`, verify the outer envelope and inspect the
    /// native value into `out`, and attempt `return_loan` once on the same lease.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_loan` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    {
        let dec = NativeInner {
            codec: self.codec,
            layout_id: self.layout_id,
        };
        enveloped_receive_on(
            port,
            (route, mark),
            self.verifier,
            &mut self.last_verified,
            &dec,
            self.out,
        )
    }

    /// Poll a split [`UZeroCopyRx`] handle once on `route`, verify the outer
    /// envelope and inspect the native value, and attempt `return_rx` once.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_rx` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_rx_on<P: UZeroCopyRx>(
        &mut self,
        port: &mut P,
        route: RxRoute,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure> {
        let dec = NativeInner {
            codec: self.codec,
            layout_id: self.layout_id,
        };
        enveloped_receive_rx_on(
            port,
            (route, mark),
            self.verifier,
            &mut self.last_verified,
            &dec,
            self.out,
        )
    }
}

/// First-order scoped reader composing an outer [`WireEnvelopeVerify`] with an
/// inner [`USerializedWireCore::decode_into`] on RX (`O(1)` stack, zero payload
/// staging copies).
#[must_use]
pub struct EnvelopedInPlaceReader<'a, V: WireEnvelopeVerify, W: USerializedWireCore> {
    verifier: &'a mut V,
    codec: &'a W,
    out: &'a mut W::Message,
    pub(super) last_verified: Option<VerifiedSpan>,
}

impl<'a, V: WireEnvelopeVerify, W: USerializedWireCore> EnvelopedInPlaceReader<'a, V, W> {
    /// Pair an outer envelope verifier, serialized codec, and destination value.
    pub fn new(verifier: &'a mut V, codec: &'a W, out: &'a mut W::Message) -> Self {
        Self {
            verifier,
            codec,
            out,
            last_verified: None,
        }
    }

    /// The [`VerifiedSpan`] from the most recent read or receive, if verification succeeded.
    ///
    /// On a verified header-only control/error reply, [`Self::read_into`] fails
    /// closed without touching `out` and leaves `Some(VerifiedSpan::HeaderOnly(_))`
    /// here for callers to distinguish verified refusals from corrupt frames.
    #[must_use]
    pub const fn last_verified(&self) -> Option<VerifiedSpan> {
        self.last_verified
    }

    /// The verified header-only control/error status from the most recent read, if any.
    #[must_use]
    pub const fn header_only_status(&self) -> Option<UStatusCode> {
        header_only_from_span(self.last_verified)
    }
}

impl<V: WireEnvelopeVerify, W: USerializedWireCore> EnvelopedInPlaceReader<'_, V, W> {
    /// Verify the outer envelope on `bytes` and decode the inner payload directly into `out`.
    ///
    /// # Errors
    ///
    /// The verifier's refusal, [`UCode::Internal`] on overclaim, the verified
    /// header-only status (without touching `out`), or [`decode_into_checked`]'s refusal.
    #[must_use = "handle a refused enveloped in-place read"]
    pub fn read_into(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        enveloped_read_verified(
            self.verifier,
            &mut self.last_verified,
            &SerializedInner(self.codec),
            self.out,
            metadata,
            bytes,
        )
    }

    /// Poll `port` once on `route`, verify the outer envelope and decode in place
    /// into `out`, and attempt `return_loan` once on the same lease.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_loan` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    {
        enveloped_receive_on(
            port,
            (route, mark),
            self.verifier,
            &mut self.last_verified,
            &SerializedInner(self.codec),
            self.out,
        )
    }

    /// Poll a split [`UZeroCopyRx`] handle once on `route`, verify the outer
    /// envelope and decode in place into `out`, and attempt `return_rx` once.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] when `return_rx` is refused on an acquired lease.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_rx_on<P: UZeroCopyRx>(
        &mut self,
        port: &mut P,
        route: RxRoute,
        mark: DrainMark,
    ) -> Result<ReceiveOutcome, ReceiveFailure> {
        enveloped_receive_rx_on(
            port,
            (route, mark),
            self.verifier,
            &mut self.last_verified,
            &SerializedInner(self.codec),
            self.out,
        )
    }
}
