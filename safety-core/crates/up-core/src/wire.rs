// SPDX-License-Identifier: Apache-2.0
//! Wire-format and outer-envelope hooks: [`WireCodec`], [`WireEnvelope`],
//! [`NoEnvelope`], [`encode_framed`], and [`decode_framed`].
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** wire-format-agnostic codec boundary
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, zero external
//!   dependencies, guarded `split_at_mut` slice partitioning (no `RangeFrom`
//!   indexing), fail-closed wipe on error.
//!
//! `up-core` defines no wire format. Concrete codecs (Protobuf, XCDR2, SOME/IP)
//! and outer integrity envelopes (AUTOSAR E2E, MAC, CRC) live in separate
//! downstream crates and compose directly with [`crate::Tx::send_with`] and
//! [`crate::Rx::recv`] through [`encode_framed`] and [`decode_framed`].
//!
//! ```
//! use up_core::wire::{decode_framed, encode_framed, NoEnvelope, WireCodec};
//! use up_core::{UStatusCode, WireFormatId};
//!
//! struct U32BeCodec;
//! impl WireCodec for U32BeCodec {
//!     type Message = u32;
//!     fn wire_format(&self) -> WireFormatId {
//!         WireFormatId(1)
//!     }
//!     fn encode(&self, msg: &u32, out: &mut [u8]) -> Result<usize, UStatusCode> {
//!         let bytes = msg.to_be_bytes();
//!         let dst = out.get_mut(..4).ok_or(UStatusCode::RESOURCE_EXHAUSTED)?;
//!         dst.copy_from_slice(&bytes);
//!         Ok(4)
//!     }
//!     fn decode_into(&self, bytes: &[u8], out: &mut u32) -> Result<(), UStatusCode> {
//!         let raw: [u8; 4] = bytes.try_into().map_err(|_| UStatusCode::INVALID_ARGUMENT)?;
//!         *out = u32::from_be_bytes(raw);
//!         Ok(())
//!     }
//! }
//!
//! let mut buf = [0u8; 8];
//! let written = encode_framed(&U32BeCodec, &NoEnvelope, &0xDEAD_BEEF, &mut buf)?;
//! assert_eq!(written, 4);
//! let mut decoded = 0u32;
//! decode_framed(&U32BeCodec, &NoEnvelope, &buf[..written], &mut decoded)?;
//! assert_eq!(decoded, 0xDEAD_BEEF);
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::frame::WireFormatId;
use crate::status::UStatusCode;

/// Normalize a raw `OK` refusal fail-closed to `INTERNAL`.
const fn fail_closed(status: UStatusCode) -> UStatusCode {
    if status.is_ok() {
        UStatusCode::INTERNAL
    } else {
        status
    }
}

/// Wire-format serializer and in-place deserializer over caller-owned byte slices.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `up_core::WireCodec`",
    note = "implement `WireCodec` in a downstream wire crate to bind a concrete serialization format"
)]
pub trait WireCodec {
    /// Message type encoded and decoded by this codec.
    type Message;

    /// Wire format identifier owned by this codec.
    fn wire_format(&self) -> WireFormatId;

    /// Encode `msg` into the front of `out` and return the number of bytes written.
    ///
    /// # Errors
    ///
    /// Returns a non-success [`UStatusCode`] (for example
    /// [`UStatusCode::RESOURCE_EXHAUSTED`] when `out` is too small or
    /// [`UStatusCode::INVALID_ARGUMENT`] when `msg` cannot be represented).
    #[must_use = "handle wire encoding failures"]
    fn encode(&self, msg: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode>;

    /// Decode serialized `bytes` directly into `out` in place.
    ///
    /// # Errors
    ///
    /// Returns a non-success [`UStatusCode`] if `bytes` are malformed or exceed
    /// `out` capacity.
    #[must_use = "handle wire decoding failures"]
    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode>;
}

/// Outer framing or integrity envelope wrapping an encoded inner payload.
///
/// Reserves [`Self::header_len`] bytes before and [`Self::trailer_len`] bytes
/// after the inner payload inside a single flat buffer with zero intermediate
/// allocation or copies.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `up_core::WireEnvelope`",
    note = "use `up_core::NoEnvelope` for unframed payloads or implement `WireEnvelope` for E2E/MAC framing"
)]
pub trait WireEnvelope {
    /// Number of outer header bytes reserved before the inner payload.
    fn header_len(&self) -> usize;

    /// Number of outer trailer bytes reserved after the inner payload.
    fn trailer_len(&self) -> usize;

    /// Populate `header` and `trailer` around the encoded `payload` bytes.
    ///
    /// Callers guarantee `header.len() == self.header_len()` and
    /// `trailer.len() == self.trailer_len()`.
    ///
    /// # Errors
    ///
    /// Returns a non-success [`UStatusCode`] if sealing fails.
    #[must_use = "handle envelope sealing failures"]
    fn seal(
        &self,
        header: &mut [u8],
        payload: &[u8],
        trailer: &mut [u8],
    ) -> Result<(), UStatusCode>;

    /// Verify `frame` and return the inner payload slice without copying.
    ///
    /// # Errors
    ///
    /// Returns a non-success [`UStatusCode`] (such as [`UStatusCode::DATA_LOSS`]
    /// or [`UStatusCode::INVALID_ARGUMENT`]) when verification fails.
    #[must_use = "handle envelope verification failures"]
    fn verify<'a>(&self, frame: &'a [u8]) -> Result<&'a [u8], UStatusCode>;
}

/// Identity [`WireEnvelope`] adding zero header and zero trailer bytes.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub struct NoEnvelope;

impl PartialEq for NoEnvelope {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for NoEnvelope {}

#[cfg(not(charon))]
impl core::hash::Hash for NoEnvelope {
    #[inline]
    fn hash<H: core::hash::Hasher>(&self, _state: &mut H) {}
}

impl WireEnvelope for NoEnvelope {
    fn header_len(&self) -> usize {
        0
    }

    fn trailer_len(&self) -> usize {
        0
    }

    fn seal(
        &self,
        header: &mut [u8],
        _payload: &[u8],
        trailer: &mut [u8],
    ) -> Result<(), UStatusCode> {
        if header.is_empty() && trailer.is_empty() {
            Ok(())
        } else {
            Err(UStatusCode::INVALID_ARGUMENT)
        }
    }

    fn verify<'a>(&self, frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        Ok(frame)
    }
}

/// Encode `msg` with `codec` inside `envelope` directly into `out`, returning
/// the total framed byte length (`header_len + body_len + trailer_len`).
///
/// Uses guarded `split_at_mut` partitioning (no `RangeFrom` slice indexing).
/// Unused trailing bytes are zeroed on success, and the entire `out` slice is
/// wiped to zero on any encoding or sealing refusal.
///
/// # Errors
///
/// * [`UStatusCode::RESOURCE_EXHAUSTED`] if `out` cannot hold the envelope
///   overhead (leaves `out` untouched).
/// * [`UStatusCode::INTERNAL`] if a buggy codec reports a length exceeding the
///   reserved payload room or returns `Err(UStatusCode::OK)`.
/// * Any non-success status returned by `codec.encode` or `envelope.seal`.
#[must_use = "handle framed encoding failures"]
pub fn encode_framed<C, E>(
    codec: &C,
    envelope: &E,
    msg: &C::Message,
    out: &mut [u8],
) -> Result<usize, UStatusCode>
where
    C: WireCodec,
    E: WireEnvelope,
{
    let head = envelope.header_len();
    let tail = envelope.trailer_len();
    let Some(overhead) = head.checked_add(tail) else {
        return Err(UStatusCode::RESOURCE_EXHAUSTED);
    };
    let Some(payload_end) = out.len().checked_sub(tail) else {
        return Err(UStatusCode::RESOURCE_EXHAUSTED);
    };
    if overhead > out.len() || head > payload_end {
        return Err(UStatusCode::RESOURCE_EXHAUSTED);
    }
    let (prefix_and_body, _trailing) = out.split_at_mut(payload_end);
    let (_prefix, body_room) = prefix_and_body.split_at_mut(head);
    let max_body = body_room.len();
    let body_len = match codec.encode(msg, body_room) {
        Ok(written) => {
            if written > max_body {
                out.fill(0);
                return Err(UStatusCode::INTERNAL);
            }
            written
        }
        Err(status) => {
            out.fill(0);
            return Err(fail_closed(status));
        }
    };
    let Some(body_end) = head.checked_add(body_len) else {
        out.fill(0);
        return Err(UStatusCode::INTERNAL);
    };
    let Some(total) = body_end.checked_add(tail) else {
        out.fill(0);
        return Err(UStatusCode::INTERNAL);
    };
    if total > out.len() {
        out.fill(0);
        return Err(UStatusCode::INTERNAL);
    }
    let (used, rest) = out.split_at_mut(total);
    rest.fill(0);
    let (before_trailer, trailer) = used.split_at_mut(body_end);
    let (header, body) = before_trailer.split_at_mut(head);
    match envelope.seal(header, body, trailer) {
        Ok(()) => Ok(total),
        Err(status) => {
            out.fill(0);
            Err(fail_closed(status))
        }
    }
}

/// Verify `frame` with `envelope` and decode its inner payload directly into
/// `out` using `codec`.
///
/// # Errors
///
/// * [`UStatusCode::OUT_OF_RANGE`] if envelope header and trailer lengths
///   overflow `usize`.
/// * [`UStatusCode::INVALID_ARGUMENT`] if `frame` is shorter than the envelope
///   overhead.
/// * Any non-success status returned by `envelope.verify` or `codec.decode_into`
///   (normalizing a bogus `OK` refusal to `INTERNAL`).
#[must_use = "handle framed decoding failures"]
pub fn decode_framed<C, E>(
    codec: &C,
    envelope: &E,
    frame: &[u8],
    out: &mut C::Message,
) -> Result<(), UStatusCode>
where
    C: WireCodec,
    E: WireEnvelope,
{
    let Some(overhead) = envelope.header_len().checked_add(envelope.trailer_len()) else {
        return Err(UStatusCode::OUT_OF_RANGE);
    };
    if frame.len() < overhead {
        return Err(UStatusCode::INVALID_ARGUMENT);
    }
    let inner = match envelope.verify(frame) {
        Ok(payload) => payload,
        Err(status) => return Err(fail_closed(status)),
    };
    match codec.decode_into(inner, out) {
        Ok(()) => Ok(()),
        Err(status) => Err(fail_closed(status)),
    }
}
