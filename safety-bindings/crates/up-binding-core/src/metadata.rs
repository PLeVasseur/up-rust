// SPDX-License-Identifier: Apache-2.0
//! Where the header and the payload lie in one slot, and the header's way through a codec.
//!
//! ```text
//! | encoded header | padding | payload, at the route's alignment | unused |
//! ```
//!
//! The header is written when the slot is granted, because its length decides where the payload starts.
#![forbid(unsafe_code)]

use up_core::platform::PowerOfTwoAlign;
use up_core::transport::CommitRefused;
use up_core::wire::{encode_checked, USerializedWireCore, USerializedWireOwned};
use up_core::{FrameMeta, RouteSetup, UAttributes, UCode, UStatusCode};

/// Where the two parts of a frame lie in its slot.
///
/// As a public type, `SlotLayout` is a pure offset/length calculator. Slicing operational slot bytes
/// is restricted to [`SlotCustody`](crate::SlotCustody) so raw byte buffers cannot bypass loan or
/// reservation checks.
///
/// ```
/// use up_binding_core::SlotLayout;
/// use up_core::frame::AdmissionPath;
/// use up_core::{RouteDirection, RouteSetup, UCode};
///
/// let (path, both) = (AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional);
/// let setup = RouteSetup::new(path, both, 64, 128)?;
/// let layout = SlotLayout::new(&setup, 70, Some(100), 256)?;
/// assert_eq!((layout.header_len(), layout.payload_offset()), (70, 128));
/// assert_eq!(SlotLayout::new(&setup, 70, Some(129), 512), Err(UCode::InvalidArgument.into()));
/// # Ok::<(), up_core::UStatusCode>(())
/// ```
///
/// ```compile_fail,E0624
/// use up_binding_core::SlotLayout;
/// use up_core::{AdmissionPath, RouteDirection, RouteSetup};
///
/// # fn check(layout: SlotLayout, buf: &[u8]) {
/// let _ = layout.payload(buf);
/// # }
/// ```
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SlotLayout {
    header_len: usize,
    payload_offset: usize,
    payload_len: Option<usize>,
}

fn invalid() -> UStatusCode {
    UStatusCode::from_code(UCode::InvalidArgument)
}

fn within_u32(len: usize, limit: u32) -> bool {
    matches!(u32::try_from(len), Ok(value) if value <= limit)
}

impl SlotLayout {
    /// Places a header and a payload of these lengths in a slot of `slot_len` bytes.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] when the header or the payload is longer than the route allows, or
    /// when both do not fit the slot.
    #[must_use = "handle a frame that does not fit"]
    pub fn new(
        setup: &RouteSetup,
        header_len: usize,
        payload_len: Option<usize>,
        slot_len: usize,
    ) -> Result<Self, UStatusCode> {
        let header_fits = match setup.max_metadata_len() {
            Some(limit) => within_u32(header_len, limit),
            None => true,
        };
        let len = payload_len.unwrap_or(0);
        if !header_fits || !within_u32(len, setup.max_payload_len()) {
            return Err(invalid());
        }
        let Some(align) = PowerOfTwoAlign::new(setup.align()) else {
            return Err(invalid());
        };
        let Some(payload_offset) = align.round_up_usize(header_len) else {
            return Err(invalid());
        };
        match payload_offset.checked_add(len) {
            Some(end) if end <= slot_len => Ok(SlotLayout {
                header_len,
                payload_offset,
                payload_len,
            }),
            _ => Err(invalid()),
        }
    }

    /// The length of the encoded header.
    #[must_use]
    pub const fn header_len(&self) -> usize {
        self.header_len
    }

    /// Where the payload starts: a multiple of the route's alignment.
    #[must_use]
    pub const fn payload_offset(&self) -> usize {
        self.payload_offset
    }

    /// The payload length, or `None` for an absent payload.
    #[must_use]
    pub const fn payload_len(&self) -> Option<usize> {
        self.payload_len
    }

    /// The same places with a payload of `len` bytes, when that is no longer than before.
    pub(crate) fn shortened(self, len: Option<usize>) -> Option<Self> {
        match (self.payload_len, len) {
            (None, None) => Some(self),
            (Some(most), Some(now)) if now <= most => Some(SlotLayout {
                payload_len: len,
                ..self
            }),
            _ => None,
        }
    }

    /// The encoded header in `slot`. Restricted to crate custody wrappers.
    #[must_use]
    pub(crate) fn header<'s>(&self, slot: &'s [u8]) -> Option<&'s [u8]> {
        slot.get(..self.header_len)
    }

    /// The payload bytes in `slot`, empty for an absent payload. `None` when `slot` is too short.
    /// Restricted to crate custody wrappers.
    #[must_use]
    pub(crate) fn payload<'s>(&self, slot: &'s [u8]) -> Option<&'s [u8]> {
        slot.get(self.payload_offset..)?
            .get(..self.payload_len.unwrap_or(0))
    }

    /// As [`SlotLayout::payload`], for writing. Restricted to crate custody wrappers.
    #[must_use]
    pub(crate) fn payload_mut<'s>(&self, slot: &'s mut [u8]) -> Option<&'s mut [u8]> {
        slot.get_mut(self.payload_offset..)?
            .get_mut(..self.payload_len.unwrap_or(0))
    }
}

/// Encodes the header of `frame` into the front of `slot`, places the payload behind it, and zeroes
/// every byte past the encoded header (`padding`, `payload`, and `unused`) on success.
///
/// For shared slots, prefer [`SlotCustody::grant`](crate::SlotCustody::grant), which runs the codec
/// into private caller scratch before reserving or touching shared memory. Direct callers of
/// `write_header` must wipe `slot` on refusal or panic.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when the frame fails [`FrameMeta::validate_for_send`], its wire format
/// is not the codec's, or [`SlotLayout::new`] refuses it; otherwise the codec's refusal. Bytes may
/// then be left in `slot`, so wipe it.
#[must_use = "handle a header that does not fit"]
pub fn write_header<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    codec: &C,
    setup: &RouteSetup,
    frame: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    slot: &mut [u8],
) -> Result<SlotLayout, UStatusCode>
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
    let header_len = encode_checked(codec, frame.attributes(), slot)?;
    let layout = SlotLayout::new(setup, header_len, payload_len, slot.len())?;
    if let Some(rest) = slot.get_mut(header_len..) {
        crate::uninit::volatile_zero(rest);
    }
    Ok(layout)
}

/// Decodes a received header, validates its full uProtocol header semantics (`ingress_decode`
/// boundary), and joins it with the length of the payload beside it.
///
/// On post-decode validation or payload-length refusal, the decoded header is cleared in place
/// before returning.
///
/// # Errors
///
/// The codec's refusal (normalizing a malformed `UCode::Ok` / raw `0` refusal to
/// [`UCode::Internal`]), [`UCode::InvalidArgument`] when the decoded header fails
/// [`UAttributesRef::validate`](up_core::UAttributesRef::validate), or the refusal of
/// [`FrameMeta::check_attributes_len`] when the header and the payload do not agree. The sender
/// may be another process, so treat refusal as a bad sample and return the physical receive loan.
#[must_use = "handle a malformed header"]
pub fn read_header<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    codec: &C,
    header: &[u8],
    payload_len: Option<usize>,
) -> Result<FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>
where
    C: USerializedWireOwned<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
{
    let mut result = codec.decode(header);
    let decoded = match &mut result {
        Ok(decoded) => decoded,
        Err(code) => return Err(CommitRefused::not_exposed(*code).status()),
    };
    if decoded
        .as_attributes_ref()
        .validate(payload_len.is_some())
        .is_err()
    {
        decoded.clear();
        return Err(invalid());
    }
    if let Err(code) = FrameMeta::check_attributes_len(decoded, payload_len) {
        decoded.clear();
        return Err(code);
    }
    match result {
        Ok(decoded) => FrameMeta::from_attributes(decoded, payload_len, codec.wire_format()),
        Err(code) => Err(CommitRefused::not_exposed(code).status()),
    }
}

/// Decodes a received header directly into caller-owned `out` without a stack temporary,
/// validating full uProtocol header semantics (`ingress_decode` boundary) and payload shape.
///
/// On codec refusal or post-decode validation refusal, `out` is scrubbed in place to empty before
/// returning.
///
/// # Errors
///
/// The codec's refusal (normalizing a malformed `UCode::Ok` / raw `0` refusal to
/// [`UCode::Internal`]), [`UCode::InvalidArgument`] when the decoded header fails
/// [`UAttributesRef::validate`](up_core::UAttributesRef::validate), or the refusal of
/// [`FrameMeta::check_attributes_len`] when header encoding and payload presence disagree.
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
    if let Err(code) = codec.decode_into(header, out) {
        out.clear();
        return Err(CommitRefused::not_exposed(code).status());
    }
    if out
        .as_attributes_ref()
        .validate(payload_len.is_some())
        .is_err()
    {
        out.clear();
        return Err(invalid());
    }
    if let Err(code) = FrameMeta::check_attributes_len(out, payload_len) {
        out.clear();
        return Err(code);
    }
    Ok(())
}

#[cfg(kani)]
#[kani::proof]
fn kani_slot_layout_round_up() {
    use up_core::{AdmissionPath, RouteDirection};
    let align: u32 = kani::any();
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        align,
        128,
    ) else {
        return;
    };
    let header: usize = kani::any();
    let len: usize = kani::any();
    let slot: usize = kani::any();
    let actual = SlotLayout::new(&setup, header, Some(len), slot);
    let offset = header.checked_next_multiple_of(align as usize);
    if let Ok(layout) = actual {
        assert_eq!(Some(layout.payload_offset()), offset);
        let fits = match layout.payload_offset().checked_add(len) {
            Some(end) => end <= slot,
            None => false,
        };
        assert!(fits);
        assert!(len <= 128);
    } else if len <= 128 && setup.max_metadata_len().is_none() {
        let fits = match offset {
            Some(off) => match off.checked_add(len) {
                Some(end) => end <= slot,
                None => false,
            },
            None => false,
        };
        assert!(!fits);
    }
}
