// SPDX-License-Identifier: Apache-2.0
//! Scoped enveloped TX combinators sharing one unified zero-`&mut` payload dispatch engine.

use super::cursor::{
    refuse_slot, seal_cursor_envelope, settle_publish_outcome, settle_tx_publish_outcome,
    EnvelopedPayload, NativeTail, SerializedTail,
};
use super::{PublishFailure, SlotCursor, WriteFault};
use crate::frame::{FrameMeta, FrameMetaRef, RouteHandle, TxRoute, WireFormatId};
use crate::lease::TxReservation;
use crate::status::{UCode, UStatusCode};
use crate::transport::{CommitRefused, UZeroCopyRefSubmit, UZeroCopyTransportCore, UZeroCopyTx};
use crate::wire::{UNativeWire, USerializedWireCore, WireEnvelope};

/// Reserve, align, write `body`, and seal `envelope` directly inside `slot`.
fn enveloped_write_slot<E: WireEnvelope, B: EnvelopedPayload>(
    envelope: &mut E,
    body: &B,
    slot: &mut [u8],
) -> Result<u32, UStatusCode> {
    let mut cursor = SlotCursor::new();
    let reserved = match cursor.reserve_span(slot, envelope.header_len()) {
        Ok(span) => span,
        Err(code) => return refuse_slot(slot, code),
    };
    match cursor.align_to(slot, envelope.payload_align()) {
        Ok(_) => {}
        Err(code) => return refuse_slot(slot, code),
    }
    let written = match cursor.write_tail_with(slot, body) {
        Ok(span) => span,
        Err(code) => return refuse_slot(slot, code),
    };
    seal_cursor_envelope(envelope, slot, &cursor, reserved, written)
}

fn enveloped_write_checked<E: WireEnvelope, B: EnvelopedPayload>(
    envelope: &mut E,
    body: &B,
    slot: Result<&mut [u8], UStatusCode>,
    capacity: u32,
) -> Result<u32, WriteFault> {
    let slot = match slot {
        Ok(slot) => slot,
        Err(refusal) => {
            return Err(WriteFault::Slot(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    if slot.len() != capacity as usize {
        return Err(WriteFault::Slot(UStatusCode::from_code(UCode::Internal)));
    }
    match enveloped_write_slot(envelope, body, slot) {
        Ok(len) => Ok(len),
        Err(code) => Err(WriteFault::Writer(code)),
    }
}

fn enveloped_finish_on<P, E, B, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    tx: TxReservation,
    payload_len: Option<u32>,
    envelope: &mut E,
    body: &B,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    E: WireEnvelope,
    B: EnvelopedPayload,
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
    let outcome = enveloped_write_checked(envelope, body, port.slot_mut(&tx), capacity);
    settle_publish_outcome(port, tx, outcome)
}

fn enveloped_publish_on<P, E, B, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    route: RouteHandle,
    metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    envelope: &mut E,
    body: &B,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    E: WireEnvelope,
    B: EnvelopedPayload,
{
    let tx = match port.reserve_loan(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    enveloped_finish_on(port, tx, metadata.payload_len(), envelope, body)
}

fn enveloped_publish_ref_on<P, E, B, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    port: &mut P,
    route: RouteHandle,
    metadata: &FrameMetaRef<'_>,
    envelope: &mut E,
    body: &B,
) -> Result<(), PublishFailure>
where
    P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyRefSubmit,
    E: WireEnvelope,
    B: EnvelopedPayload,
{
    let tx = match port.reserve_loan_ref(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    enveloped_finish_on(port, tx, metadata.payload_len(), envelope, body)
}

fn enveloped_publish_tx_on<P: UZeroCopyTx, E: WireEnvelope, B: EnvelopedPayload>(
    port: &mut P,
    route: TxRoute,
    metadata: &FrameMetaRef<'_>,
    envelope: &mut E,
    body: &B,
) -> Result<(), PublishFailure> {
    let tx = match port.reserve_tx_ref(route, metadata) {
        Ok(tx) => tx,
        Err(refusal) => {
            return Err(PublishFailure::Reserve(
                CommitRefused::not_exposed(refusal).status(),
            ))
        }
    };
    let capacity = match metadata.payload_len() {
        None => {
            return match port.commit_tx(tx, None) {
                Ok(()) => Ok(()),
                Err(debt) => Err(PublishFailure::Commit(debt)),
            };
        }
        Some(len) => len,
    };
    let outcome = enveloped_write_checked(envelope, body, port.tx_slot_mut(&tx), capacity);
    settle_tx_publish_outcome(port, tx, outcome)
}

fn check_format<W: USerializedWireCore>(
    codec: &W,
    payload_len: Option<u32>,
    format: WireFormatId,
) -> Result<(), PublishFailure> {
    if payload_len.is_some() && codec.wire_format() != format {
        return Err(PublishFailure::Reserve(UStatusCode::INVALID_ARGUMENT));
    }
    Ok(())
}

/// Scoped writer composing an outer [`WireEnvelope`] with an inner
/// [`USerializedWireCore`] directly inside the transport slot (zero staging
/// buffer, zero extra payload copy).
#[must_use]
pub struct EnvelopedWriter<'a, E: WireEnvelope, W: USerializedWireCore> {
    envelope: &'a mut E,
    codec: &'a W,
    message: &'a W::Message,
}

impl<'a, E: WireEnvelope, W: USerializedWireCore> EnvelopedWriter<'a, E, W> {
    /// Compose `envelope` around `codec` encoding `message` in one slot pass.
    pub fn new(envelope: &'a mut E, codec: &'a W, message: &'a W::Message) -> Self {
        Self {
            envelope,
            codec,
            message,
        }
    }

    /// Reserve, align, encode, and seal the enveloped frame directly into `slot`.
    /// Clears unused capacity on success and the entire slot on error.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`], [`UCode::InvalidArgument`], or the normalized
    /// codec/envelope refusal.
    #[must_use = "handle a refused enveloped write"]
    pub fn write_slot(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        let body = SerializedTail {
            codec: self.codec,
            message: self.message,
        };
        enveloped_write_slot(self.envelope, &body, slot)
    }

    /// Reserve a slot on `port`, write and seal the enveloped message, and settle once.
    ///
    /// # Errors
    ///
    /// [`PublishFailure::Reserve`] with [`UCode::InvalidArgument`] before reservation if a
    /// present payload's wire format differs from the codec's, otherwise as [`super::publish_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<(), PublishFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    {
        if let Err(err) = check_format(self.codec, metadata.payload_len(), metadata.wire_format()) {
            return Err(err);
        }
        let body = SerializedTail {
            codec: self.codec,
            message: self.message,
        };
        enveloped_publish_on(port, route, metadata, self.envelope, &body)
    }

    /// Reserve a slot from capacity-erased [`FrameMetaRef`], write and seal, and settle once.
    ///
    /// # Errors
    ///
    /// As [`Self::publish_on`] and [`super::publish_ref_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_ref_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<(), PublishFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyRefSubmit,
    {
        if let Err(err) = check_format(self.codec, metadata.payload_len(), metadata.wire_format()) {
            return Err(err);
        }
        let body = SerializedTail {
            codec: self.codec,
            message: self.message,
        };
        enveloped_publish_ref_on(port, route, metadata, self.envelope, &body)
    }

    /// Reserve a slot on a split [`UZeroCopyTx`] handle, write and seal, and settle once.
    ///
    /// # Errors
    ///
    /// As [`Self::publish_on`] and [`super::publish_tx_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_tx_on<P: UZeroCopyTx>(
        &mut self,
        port: &mut P,
        route: TxRoute,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<(), PublishFailure> {
        if let Err(err) = check_format(self.codec, metadata.payload_len(), metadata.wire_format()) {
            return Err(err);
        }
        let body = SerializedTail {
            codec: self.codec,
            message: self.message,
        };
        enveloped_publish_tx_on(port, route, metadata, self.envelope, &body)
    }
}

/// Scoped writer composing an outer [`WireEnvelope`] with an inner
/// [`UNativeWire`] directly inside the transport slot (zero staging buffer,
/// alignment-aware, zero padding leaks).
#[must_use]
pub struct EnvelopedNativeWriter<'a, E: WireEnvelope, W: UNativeWire> {
    envelope: &'a mut E,
    codec: &'a W,
    value: &'a W::Native,
}

impl<'a, E: WireEnvelope, W: UNativeWire> EnvelopedNativeWriter<'a, E, W> {
    /// Compose `envelope` around native `codec` writing `value` in one slot pass.
    pub fn new(envelope: &'a mut E, codec: &'a W, value: &'a W::Native) -> Self {
        Self {
            envelope,
            codec,
            value,
        }
    }

    /// Reserve, align, write the native value, and seal the envelope directly into `slot`.
    /// Clears unused capacity on success and the entire slot on error.
    ///
    /// # Errors
    ///
    /// [`UCode::OutOfRange`], [`UCode::InvalidArgument`], or the normalized
    /// codec/envelope refusal.
    #[must_use = "handle a refused native enveloped write"]
    pub fn write_slot(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        let body = NativeTail {
            codec: self.codec,
            value: self.value,
        };
        enveloped_write_slot(self.envelope, &body, slot)
    }

    /// Reserve a slot on `port`, write and seal the native value, and settle once.
    ///
    /// # Errors
    ///
    /// As [`super::publish_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<(), PublishFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
    {
        let body = NativeTail {
            codec: self.codec,
            value: self.value,
        };
        enveloped_publish_on(port, route, metadata, self.envelope, &body)
    }

    /// Reserve a slot from capacity-erased [`FrameMetaRef`], write and seal, and settle once.
    ///
    /// # Errors
    ///
    /// As [`super::publish_ref_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_ref_on<P, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        port: &mut P,
        route: RouteHandle,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<(), PublishFailure>
    where
        P: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyRefSubmit,
    {
        let body = NativeTail {
            codec: self.codec,
            value: self.value,
        };
        enveloped_publish_ref_on(port, route, metadata, self.envelope, &body)
    }

    /// Reserve a slot on a split [`UZeroCopyTx`] handle, write and seal, and settle once.
    ///
    /// # Errors
    ///
    /// As [`super::publish_tx_with`].
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn publish_tx_on<P: UZeroCopyTx>(
        &mut self,
        port: &mut P,
        route: TxRoute,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<(), PublishFailure> {
        let body = NativeTail {
            codec: self.codec,
            value: self.value,
        };
        enveloped_publish_tx_on(port, route, metadata, self.envelope, &body)
    }
}
