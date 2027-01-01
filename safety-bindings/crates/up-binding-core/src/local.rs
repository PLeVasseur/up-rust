// SPDX-License-Identifier: Apache-2.0
//! Local writable-RAM slot custody ([`SlotCustody`], [`AlignedSlots`], [`SlotStorage`]) and
//! `up-core` header codec helpers.
//!
//! **Local writable RAM / DMA loopback only:** [`SlotCustody`] wipes slots on recycle and
//! must NEVER be backed by read-only (`PROT_READ`) shared-memory RX mappings. Cross-process
//! shared-memory transports (`iceoryx2`, `LoLa`) use the crate-root RAII pillars
//! ([`FrameLayout`](crate::FrameLayout), [`TxEnvelope`](crate::TxEnvelope),
//! [`RxPin`](crate::RxPin), [`MappedArena`](crate::MappedArena)).
#![forbid(unsafe_code)]

/// `up-core` header serialization and `ingress_decode` validation helpers for local RAM slots.
pub mod header {
    use crate::frame::FrameLayout;
    use crate::scrub::ScrubRef;
    use up_core::transport::CommitRefused;
    use up_core::wire::{encode_checked, USerializedWireCore, USerializedWireOwned};
    use up_core::{FrameMeta, RouteSetup, UAttributes, UCode, UStatusCode};

    const fn invalid() -> UStatusCode {
        UStatusCode::from_code(UCode::InvalidArgument)
    }

    /// Encodes the header of `frame` at the front of `slot` and aligns the payload relative to
    /// the slot's actual address. On success, volatile-zeroes every byte past the encoded
    /// header (`padding`, `payload`, `unused`).
    ///
    /// Once header encoding begins, `slot` is guarded internally by [`ScrubRef`]: any codec
    /// refusal, [`FrameLayout::open`] refusal, or unwind volatile-scrubs all of `slot` before
    /// returning.
    ///
    /// For shared slots, prefer [`super::SlotCustody::grant`] or [`super::SlotCustody::write_slot`],
    /// which encode into private caller scratch before touching slot memory.
    ///
    /// # Errors
    /// [`UCode::InvalidArgument`] when the frame fails [`FrameMeta::validate_for_send`], its wire
    /// format disagrees with `codec`, or the aligned frame does not fit. Otherwise returns
    /// the codec's refusal.
    #[must_use = "handle a header that does not fit"]
    pub fn write_header<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        codec: &C,
        setup: &RouteSetup,
        frame: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        slot: &mut [u8],
    ) -> Result<FrameLayout, UStatusCode>
    where
        C: USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        if frame.wire_format() != codec.wire_format() {
            return Err(invalid());
        }
        frame.validate_for_send()?;
        let payload_len = match frame.payload_len() {
            Some(len) => Some(usize::try_from(len).map_err(|_| invalid())?),
            None => None,
        };
        let mut slot_guard = ScrubRef::new(slot);
        let header_len = encode_checked(codec, frame.attributes(), &mut slot_guard)?;
        let layout = FrameLayout::open(
            setup,
            slot_guard.as_ptr().addr(),
            slot_guard.len(),
            0,
            header_len,
            payload_len,
        )?;
        if let Some(rest) = slot_guard.get_mut(header_len..) {
            crate::uninit::volatile_zero(rest);
        }
        slot_guard.disarm();
        Ok(layout)
    }

    /// Decodes a received header, validates its full uProtocol semantics (`ingress_decode`),
    /// and joins it with `payload_len`.
    ///
    /// # Stack Budget
    ///
    /// Returns [`FrameMeta`] by value (`> 1 KiB` on `Ecu`/`Standard`/`LargeToken` profiles). Use
    /// [`read_header_into`] or [`read_frame_into`] on bare-metal stacks for profiles larger than
    /// `CompactFrame`.
    ///
    /// On post-decode validation or payload-length refusal, the decoded header is cleared in place.
    ///
    /// # Errors
    /// The codec's refusal (normalizing raw `0` / `UCode::Ok` to [`UCode::Internal`]),
    /// [`UCode::InvalidArgument`] when [`UAttributesRef::validate`](up_core::UAttributesRef::validate)
    /// refuses, or [`FrameMeta::check_attributes_len`]'s refusal.
    #[must_use = "handle a malformed header"]
    pub fn read_header<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        codec: &C,
        header: &[u8],
        payload_len: Option<usize>,
    ) -> Result<FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>
    where
        C: USerializedWireOwned<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let mut decoded = match codec.decode(header) {
            Ok(decoded) => decoded,
            Err(code) => return Err(CommitRefused::not_exposed(code).status()),
        };
        {
            let mut guard = ScrubRef::new(&mut decoded);
            if guard
                .as_attributes_ref()
                .validate(payload_len.is_some())
                .is_err()
            {
                return Err(invalid());
            }
            FrameMeta::check_attributes_len(&guard, payload_len)?;
            guard.disarm();
        }
        FrameMeta::from_attributes(decoded, payload_len, codec.wire_format())
    }

    /// Decodes a received header directly into caller-owned `out` without a stack temporary,
    /// validating full uProtocol header semantics (`ingress_decode`) and payload shape.
    ///
    /// Guarded by [`ScrubRef`]: on any refusal or unwind, `out` is cleared in place to empty
    /// before returning.
    ///
    /// # Errors
    /// As for [`read_header`].
    #[must_use = "handle a malformed header"]
    pub fn read_header_into<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        codec: &C,
        header: &[u8],
        payload_len: Option<usize>,
        out: &mut UAttributes<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<(), UStatusCode>
    where
        C: USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let mut guard = ScrubRef::new(out);
        if let Err(code) = codec.decode_into(header, &mut guard) {
            return Err(CommitRefused::not_exposed(code).status());
        }
        if guard
            .as_attributes_ref()
            .validate(payload_len.is_some())
            .is_err()
        {
            return Err(invalid());
        }
        FrameMeta::check_attributes_len(&guard, payload_len)?;
        guard.disarm();
        Ok(())
    }

    /// Decodes a received header directly into caller-owned [`FrameMeta`] `out` in place via
    /// [`FrameMeta::decode_attributes_into`] with zero scratch buffer and zero stack temporary
    /// on large profiles (`EcuFrame`, `StandardFrame`, `LargeTokenFrame`), validating full
    /// uProtocol header semantics (`ingress_decode`) and payload shape.
    ///
    /// Guarded by [`ScrubRef`]: on any codec error, payload-length refusal, semantic validation
    /// refusal, or unwind, `out` is scrubbed in place to empty before returning.
    ///
    /// # Errors
    /// As for [`read_header_into`], plus [`UCode::OutOfRange`] if `payload_len` exceeds 32 bits.
    #[must_use = "handle a malformed header"]
    pub fn read_frame_into<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        codec: &C,
        header: &[u8],
        payload_len: Option<usize>,
        out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<(), UStatusCode>
    where
        C: USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let mut guard = ScrubRef::new(out);
        if let Err(code) = guard.decode_attributes_into(codec, header, payload_len) {
            return Err(CommitRefused::not_exposed(code).status());
        }
        if guard
            .attributes()
            .as_attributes_ref()
            .validate(payload_len.is_some())
            .is_err()
        {
            return Err(invalid());
        }
        guard.disarm();
        Ok(())
    }
}

pub use crate::slot::{AdmissionError, AlignedSlots, SlotCustody, SlotStorage};
pub use header::{read_frame_into, read_header, read_header_into, write_header};
