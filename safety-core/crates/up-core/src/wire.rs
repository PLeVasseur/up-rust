// SPDX-License-Identifier: Apache-2.0
//! The neutral wire and framing contract. `up-core` defines the traits and no
//! codec or envelope protocol: Protobuf, XCDR2, E2E, native layouts, and every
//! other format live in wire crates.
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** local wire-framing & envelope contract (`UpCoreTransport.Loan`)
//! - **Proof bridge:** `encode_checked`, `decode_into_checked`, `write_checked`,
//!   `wire_outer_extent`, fail-closed format and overclaim scrubbing
//! - **Bare-metal ELF probes:** `elf:audit_zero_copy`, `elf:audit_bridge_and_scoped`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, zero GATs,
//!   zero codec dependencies, `O(1)` stack in-place decoding.
//!
//! | Item | Purpose |
//! |---|---|
//! | [`USerializedWireCore`] | Primary `#![no_std]` serialized contract: encode into caller storage and decode directly in place (`O(1)` stack across `Compact`..`LargeToken`). |
//! | [`USerializedWireLen`] | Optional pre-flight encoded byte length query. |
//! | [`USerializedWireOwned`] | Opt-in by-value decode for small types (`<= 512 B`) or hosted stacks. |
//! | [`USerializedWireView`] | Zero-copy borrowed-view serialized decoder (trait-lifetime `'a`, zero GATs). |
//! | [`UNativeWire`] / [`UNativeWireView`] | Native field-wise write/inspect and zero-copy borrowed native view (zero GATs). |
//! | [`UpNativeLayout`] | Describe a native layout with constants. |
//! | [`WireEnvelope`] / [`WireEnvelopeVerify`] / [`VerifiedSpan`] / [`VerifiedView`] | Neutral outer framing/integrity envelope (e.g. E2E Profile 1, AUTOSAR P4/7/11, SOME/IP). |
//! | [`wire_outer_extent`], [`open_native_view`], [`encode_checked`], [`decode_into_checked`], [`decode_view_checked`], [`write_checked`], [`inspect_checked`], [`inspect_view_checked`], [`check_wire_format`], [`check_view_layout`], [`layout_admits`] | Checked wire and envelope helpers with format/layout verification, overclaim wiping, and `OK -> INTERNAL` normalization. |
//!
//! ```
//! use up_core::wire::{
//!     decode_into_checked, encode_checked, USerializedWireCore, USerializedWireOwned,
//! };
//! use up_core::{UCode, UStatusCode, WireFormatId};
//!
//! struct Raw;
//! impl USerializedWireCore for Raw {
//!     type Message = u8;
//!     fn wire_format(&self) -> WireFormatId {
//!         WireFormatId(9)
//!     }
//!     fn encode(&self, message: &u8, out: &mut [u8]) -> Result<usize, UStatusCode> {
//!         let slot = out.first_mut().ok_or(UCode::ResourceExhausted)?;
//!         *slot = *message;
//!         Ok(1)
//!     }
//!     fn decode_into(&self, bytes: &[u8], out: &mut u8) -> Result<(), UStatusCode> {
//!         *out = *bytes.first().ok_or(UCode::InvalidArgument)?;
//!         Ok(())
//!     }
//! }
//! impl USerializedWireOwned for Raw {
//!     fn decode(&self, bytes: &[u8]) -> Result<u8, UStatusCode> {
//!         let mut value = 0;
//!         self.decode_into(bytes, &mut value)?;
//!         Ok(value)
//!     }
//! }
//! let mut out = [0; 2];
//! assert_eq!(encode_checked(&Raw, &5, &mut out), Ok(1));
//! let mut decoded = 0;
//! assert_eq!(
//!     decode_into_checked(&Raw, WireFormatId(9), &out[..1], &mut decoded),
//!     Ok(())
//! );
//! assert_eq!(decoded, 5);
//! assert_eq!(Raw.decode(&out[..1]), Ok(5));
//! ```

use crate::frame::WireFormatId;
use crate::platform::{usize_to_u32, PowerOfTwoAlign};
use crate::status::{UCode, UStatusCode};
use crate::transport::CommitRefused;

/// Maximum inner payload alignment supported by [`WireEnvelope`] (`4096 B` page).
const MAX_ENVELOPE_ALIGN: u32 = 4096;

/// Primary `#![no_std]` serialized wire contract: encodes into caller storage
/// and decodes directly in place (`O(1)` stack across `Compact`..`LargeToken`).
///
/// `USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>` is the
/// `no_std` metadata codec: a transport that stores headers in its slots takes
/// one as a parameter and so depends on no wire format. A wire crate implements
/// it on a type of its own.
pub trait USerializedWireCore {
    /// The message type encoded and decoded in place.
    type Message;

    /// The identifier frames in this format carry.
    fn wire_format(&self) -> WireFormatId;

    /// Encode `message` into the front of `out` and return the length used.
    /// Finish every check before the first write.
    ///
    /// # Errors
    ///
    /// A refusal, for example when `out` is too short. `out` must then be
    /// unchanged.
    fn encode(&self, message: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode>;

    /// Decode one message from `bytes` directly into caller-owned `out`.
    ///
    /// # Errors
    ///
    /// A refusal for malformed, truncated, or over-capacity bytes.
    /// Implementations must leave `out` valid and unchanged on preflight refusal.
    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode>;
}

/// Optional pre-flight encoded length query so transports and callers can
/// reserve exact slot capacity without staging an intermediate buffer.
pub trait USerializedWireLen: USerializedWireCore {
    /// Exact encoded byte length of `message`.
    ///
    /// # Errors
    ///
    /// A refusal when `message` cannot be encoded in this format.
    fn encoded_len(&self, message: &Self::Message) -> Result<usize, UStatusCode>;
}

/// Optional by-value decode convenience for small bounded message types
/// (`<= 512 B`, e.g., `UUID`, `CompactAttributes`) or hosted stacks.
///
/// Bare-metal `Standard` and `LargeToken` codecs must not implement this trait:
/// returning `UAttributes<2048, 128>` (`2,536 B`) or `UAttributes<4096, 128>`
/// (`4,584 B`) by value overflows a `4,096 B` Cortex-M stack.
pub trait USerializedWireOwned: USerializedWireCore {
    /// Decode one message by value from `bytes`.
    ///
    /// # Errors
    ///
    /// A refusal for malformed or truncated bytes.
    fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode>;
}

/// Zero-copy borrowed-view serialized decoder with a trait-level borrow
/// lifetime `'a` (zero GATs, Aeneas-clean).
///
/// Used by borrowed wire views such as `DecodedStatus<'a>`, `DecodedBody<'a>`,
/// and `SomeIpMessage<'a>`. `View` is not required to be `Copy`.
pub trait USerializedWireView<'a> {
    /// Checked view borrowed from `bytes` (may be `Copy` or move-only).
    type View;

    /// The identifier frames in this format carry.
    fn wire_format(&self) -> WireFormatId;

    /// Decode a borrowed view over `bytes` with zero payload copies.
    ///
    /// # Errors
    ///
    /// A refusal for malformed or truncated bytes.
    fn decode_view(&self, bytes: &'a [u8]) -> Result<Self::View, UStatusCode>;
}

/// A native in-place layout.
///
/// Values are read with [`inspect`](Self::inspect) and written field by field
/// with [`write_into`](Self::write_into), so no unsafe code is needed and the
/// padding of a zeroed slot stays zero.
pub trait UNativeWire {
    /// The checked view of the bytes.
    type Native;

    /// The layout identifier frames in this layout carry.
    fn layout_id(&self) -> u32;

    /// Inspect `bytes` in place.
    ///
    /// # Errors
    ///
    /// A refusal when the bytes are not a valid instance of the layout.
    fn inspect(&self, bytes: &[u8]) -> Result<Self::Native, UStatusCode>;

    /// Write every field of `value` into the front of `out` and return the
    /// length used. Finish every check before the first write, and leave
    /// padding bytes alone.
    ///
    /// # Errors
    ///
    /// A refusal, for example when `out` is too short. `out` must then be
    /// unchanged.
    fn write_into(&self, value: &Self::Native, out: &mut [u8]) -> Result<usize, UStatusCode>;
}

/// Companion native borrowed-view trait with a trait-level borrow lifetime `'a`
/// (zero GATs, Aeneas-clean).
///
/// Allows zero-copy inspection over large native slots (up to `8,192 B`)
/// returning either a small `Copy` view or a move-only lease.
pub trait UNativeWireView<'a> {
    /// Checked native view tied to `'a` (may be `Copy` or move-only).
    type View;

    /// The layout identifier frames in this layout carry.
    fn layout_id(&self) -> u32;

    /// Inspect `bytes` in place, returning a view tied to `'a`.
    ///
    /// # Errors
    ///
    /// A refusal when `bytes` is not a valid instance of the layout.
    fn inspect_view(&self, bytes: &'a [u8]) -> Result<Self::View, UStatusCode>;
}

/// A description of a native layout, with associated constants only.
///
/// Implementing it is safe, so the constants are claims and not facts. Use them
/// to compare layouts, and never as the basis of unsafe code: a wrong `SIZE`, or
/// padding that the type leaves uninitialized, would become visible in shared
/// memory. Write values with [`UNativeWire::write_into`].
pub trait UpNativeLayout {
    /// The layout identifier.
    const LAYOUT_ID: u32;
    /// The size in bytes.
    const SIZE: usize;
    /// The alignment in bytes.
    const ALIGN: usize;
    /// True for little-endian fields.
    const LITTLE_ENDIAN: bool;
    /// The layout generation.
    const GENERATION: u32;
    /// The initialized extent in bytes (at most `SIZE`).
    const INITIALIZED: usize;
}

/// Outcome of verifying an outer wire envelope (e.g., E2E Profile 1, AUTOSAR
/// Profiles 4/7/11, or SOME/IP).
///
/// Small `Copy` value carrying a payload span or a verified header-only reply:
/// zero GATs and zero generic drop glue.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum VerifiedSpan {
    /// Verified inner payload lives at `bytes[offset .. offset + len]`.
    Payload {
        /// Starting byte offset of the inner payload inside the outer frame.
        offset: usize,
        /// Byte length of the inner payload.
        len: usize,
    },
    /// Verified header-only control or error reply (no inner payload to decode).
    HeaderOnly(UStatusCode),
}

/// Outcome of [`open_native_view`] (`Copy` whenever `T: Copy`, producing zero
/// LLBC drop glue).
#[must_use]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum VerifiedView<T> {
    /// Verified inner native view borrowed directly from the RX frame.
    Value(T),
    /// Verified header-only control or error reply (no payload to inspect).
    HeaderOnly(UStatusCode),
}

impl<T: Copy> Copy for VerifiedView<T> {}

impl<T: Copy> Clone for VerifiedView<T> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Outer wire protection or framing envelope (TX side).
///
/// Composes directly inside a zero-copy transport slot with zero intermediate
/// staging buffers: the caller reserves `header_len()` bytes, aligns to
/// `payload_align()`, encodes the inner payload into the tail, and invokes
/// [`seal_in_place`](Self::seal_in_place) (`&mut self` so stateful senders
/// advance monotonic sequence counters atomically).
///
/// Use the free function [`wire_outer_extent`] (never an overridable trait
/// default) to compute the checked outer frame extent.
pub trait WireEnvelope {
    /// Leading wire header length `H` in bytes (e.g. `32` for E2E Topic, `48`
    /// for E2E RPC, `12` for AUTOSAR Profile 4).
    fn header_len(&self) -> usize;

    /// Required power-of-two alignment `A` (`1..=4096`) of the inner payload
    /// relative to slot start ([`PowerOfTwoAlign::ONE`] for serialized formats,
    /// `T::ALIGN` for native layouts).
    fn payload_align(&self) -> PowerOfTwoAlign {
        PowerOfTwoAlign::ONE
    }

    /// Advance sender state and seal `header_slot` (exact length
    /// `header_len()`) over `body` with total `outer_len = body_off + body.len()`.
    ///
    /// # Errors
    ///
    /// A refusal when the header slot length mismatches, the counter is
    /// exhausted, or framing constraints fail.
    fn seal_in_place(
        &mut self,
        header_slot: &mut [u8],
        body: &[u8],
        outer_len: usize,
    ) -> Result<(), UStatusCode>;
}

/// Checked outer frame extent `round_up(envelope.header_len(), envelope.payload_align()) + inner_len`.
///
/// Defined as a free function rather than a trait default method so faulty
/// [`WireEnvelope`] implementations cannot weaken alignment or overflow bounds
/// and the extracted Lean trait dictionary stays free of extra fields.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `envelope.payload_align().bytes() > 4096`;
/// [`UCode::OutOfRange`] when rounding or addition overflows `usize` or `u32::MAX`.
#[must_use = "handle an out-of-range outer frame extent"]
pub fn wire_outer_extent<E: WireEnvelope>(
    envelope: &E,
    inner_len: usize,
) -> Result<usize, UStatusCode> {
    let align = envelope.payload_align();
    if align.bytes() > MAX_ENVELOPE_ALIGN {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    let body_off = match align.round_up_usize(envelope.header_len()) {
        Some(off) => off,
        None => return Err(UStatusCode::from_code(UCode::OutOfRange)),
    };
    match body_off.checked_add(inner_len) {
        Some(total) if usize_to_u32(total).is_some() => Ok(total),
        _ => Err(UStatusCode::from_code(UCode::OutOfRange)),
    }
}

/// Outer wire verifier and replay gate (RX side).
///
/// Returns [`VerifiedSpan`] (offsets into `bytes`, or a verified header-only
/// status) rather than borrowing `bytes`, avoiding GATs while permitting `&mut self`
/// replay-window state updates.
pub trait WireEnvelopeVerify {
    /// Verify framing, identity, integrity, and freshness on `bytes`.
    ///
    /// # Errors
    ///
    /// A refusal when framing, identity, checksum, or freshness checks fail.
    fn verify_span(&mut self, bytes: &[u8]) -> Result<VerifiedSpan, UStatusCode>;
}

/// Zero-HRTB, zero-GAT, zero-copy outer envelope verification followed by
/// checked native view inspection for small `Copy` views.
///
/// # Errors
///
/// Returns the verifier's normalized refusal when envelope verification fails,
/// [`UCode::Internal`] when a verifier claims an out-of-bounds span, or the
/// normalized refusal from [`inspect_view_checked`].
#[must_use = "handle a refused verification or view inspection"]
pub fn open_native_view<'a, V, W>(
    verifier: &mut V,
    codec: &W,
    layout_id: u32,
    bytes: &'a [u8],
) -> Result<VerifiedView<W::View>, UStatusCode>
where
    V: WireEnvelopeVerify,
    W: UNativeWireView<'a>,
    W::View: Copy,
{
    match verifier.verify_span(bytes) {
        Ok(VerifiedSpan::HeaderOnly(code)) => Ok(VerifiedView::HeaderOnly(code)),
        Ok(VerifiedSpan::Payload { offset, len }) => {
            let stop = match offset.checked_add(len) {
                Some(stop) => stop,
                None => return Err(UStatusCode::from_code(UCode::Internal)),
            };
            let inner = match bytes.get(offset..stop) {
                Some(slice) => slice,
                None => return Err(UStatusCode::from_code(UCode::Internal)),
            };
            match inspect_view_checked(codec, layout_id, inner) {
                Ok(view) => Ok(VerifiedView::Value(view)),
                Err(code) => Err(code),
            }
        }
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Neutral zero-overhead identity envelope (`header_len = 0`, `payload_align = 1`).
///
/// Used as the inert side of one-way envelope transforms
/// ([`EnvelopedTransform::strip`](crate::loan::EnvelopedTransform::strip) and
/// [`EnvelopedTransform::protect`](crate::loan::EnvelopedTransform::protect)).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct NoEnvelope;

impl WireEnvelope for NoEnvelope {
    fn header_len(&self) -> usize {
        0
    }

    fn payload_align(&self) -> PowerOfTwoAlign {
        PowerOfTwoAlign::ONE
    }

    fn seal_in_place(
        &mut self,
        header_slot: &mut [u8],
        body: &[u8],
        outer_len: usize,
    ) -> Result<(), UStatusCode> {
        if header_slot.is_empty() && body.len() == outer_len {
            Ok(())
        } else {
            Err(UStatusCode::from_code(UCode::InvalidArgument))
        }
    }
}

impl WireEnvelopeVerify for NoEnvelope {
    fn verify_span(&mut self, bytes: &[u8]) -> Result<VerifiedSpan, UStatusCode> {
        Ok(VerifiedSpan::Payload {
            offset: 0,
            len: bytes.len(),
        })
    }
}

/// Encode through `codec`, refusing a codec that reports more bytes than
/// `out` holds.
///
/// # Errors
///
/// The codec's refusal, or [`UCode::Internal`] when it over-reports or
/// returns [`UCode::Ok`] as an error.
/// On every error the wrapper clears all of `out`, including any partial
/// writes. Discard the result and abort or reinitialize before publishing.
#[must_use = "handle a refused encoding"]
pub fn encode_checked<W: USerializedWireCore>(
    codec: &W,
    message: &W::Message,
    out: &mut [u8],
) -> Result<usize, UStatusCode> {
    match codec.encode(message, out) {
        Ok(used) => {
            if used <= out.len() {
                Ok(used)
            } else {
                crate::loan::wipe_slice(out);
                Err(UStatusCode::from_code(UCode::Internal))
            }
        }
        Err(refusal) => {
            crate::loan::wipe_slice(out);
            Err(CommitRefused::not_exposed(refusal).status())
        }
    }
}

/// Verify `format` matches `codec`, decode directly into `out`, and normalize
/// a raw [`UCode::Ok`] refusal to [`UCode::Internal`].
///
/// Returns `Result<(), UStatusCode>` so it generates zero generic drop glue
/// and runs in `O(1)` stack across all header profiles.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `format` differs from `codec.wire_format()`,
/// otherwise the codec's normalized refusal.
#[must_use = "handle a refused in-place decode"]
pub fn decode_into_checked<W: USerializedWireCore>(
    codec: &W,
    format: WireFormatId,
    bytes: &[u8],
    out: &mut W::Message,
) -> Result<(), UStatusCode> {
    if format != codec.wire_format() {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    match codec.decode_into(bytes, out) {
        Ok(()) => Ok(()),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Checked borrowed serialized view decode for small `Copy` views.
///
/// For move-only views, call [`check_wire_format`] before calling
/// [`USerializedWireView::decode_view`] directly.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `format` differs from `codec.wire_format()`,
/// otherwise the codec's normalized refusal.
#[must_use = "handle a refused view decode"]
pub fn decode_view_checked<'a, W: USerializedWireView<'a>>(
    codec: &W,
    format: WireFormatId,
    bytes: &'a [u8],
) -> Result<W::View, UStatusCode>
where
    W::View: Copy,
{
    if format != codec.wire_format() {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    match codec.decode_view(bytes) {
        Ok(view) => Ok(view),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Format pre-check for move-only [`USerializedWireView::View`] types.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `format` differs from `codec.wire_format()`.
#[must_use = "handle a wire format mismatch"]
pub fn check_wire_format<'a, W: USerializedWireView<'a>>(
    codec: &W,
    format: WireFormatId,
) -> Result<(), UStatusCode> {
    if format != codec.wire_format() {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    Ok(())
}

/// Write a native value through `codec`, refusing a codec that reports more
/// bytes than `out` holds.
///
/// # Errors
///
/// The codec's refusal, or [`UCode::Internal`] when it over-reports or
/// returns [`UCode::Ok`] as an error.
/// On every error the wrapper clears all of `out`, including any partial
/// writes. Discard the result and abort or reinitialize before publishing.
#[must_use = "handle a refused write"]
pub fn write_checked<W: UNativeWire>(
    codec: &W,
    value: &W::Native,
    out: &mut [u8],
) -> Result<usize, UStatusCode> {
    match codec.write_into(value, out) {
        Ok(used) => {
            if used <= out.len() {
                Ok(used)
            } else {
                crate::loan::wipe_slice(out);
                Err(UStatusCode::from_code(UCode::Internal))
            }
        }
        Err(refusal) => {
            crate::loan::wipe_slice(out);
            Err(CommitRefused::not_exposed(refusal).status())
        }
    }
}

/// Inspect `bytes` through `codec`, but only when the frame carries its layout.
///
/// Use this helper for small, copyable views. Handling an arbitrary owned
/// result here would introduce destructor paths in the extracted core.
/// For move-only views, compare [`UNativeWire::layout_id`] before calling
/// [`UNativeWire::inspect`] directly and reject a zero refusal code.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `layout_id` is not the codec's, otherwise the
/// codec's refusal. [`UCode::Ok`] on the error channel becomes [`UCode::Internal`].
#[must_use = "handle a refused inspection"]
pub fn inspect_checked<W: UNativeWire>(
    codec: &W,
    layout_id: u32,
    bytes: &[u8],
) -> Result<W::Native, UStatusCode>
where
    W::Native: Copy,
{
    if layout_id != codec.layout_id() {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    match codec.inspect(bytes) {
        Ok(value) => Ok(value),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Checked borrowed native view inspection for small `Copy` views.
///
/// For move-only views (such as native leases), call [`check_view_layout`]
/// before calling [`UNativeWireView::inspect_view`] directly.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `layout_id` is not the codec's, otherwise the
/// codec's normalized refusal.
#[must_use = "handle a refused native view inspection"]
pub fn inspect_view_checked<'a, W: UNativeWireView<'a>>(
    codec: &W,
    layout_id: u32,
    bytes: &'a [u8],
) -> Result<W::View, UStatusCode>
where
    W::View: Copy,
{
    if layout_id != codec.layout_id() {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    match codec.inspect_view(bytes) {
        Ok(view) => Ok(view),
        Err(refusal) => Err(CommitRefused::not_exposed(refusal).status()),
    }
}

/// Layout pre-check for move-only [`UNativeWireView::View`] types.
///
/// # Errors
///
/// [`UCode::InvalidArgument`] when `layout_id` differs from `codec.layout_id()`.
#[must_use = "handle a native layout mismatch"]
pub fn check_view_layout<'a, W: UNativeWireView<'a>>(
    codec: &W,
    layout_id: u32,
) -> Result<(), UStatusCode> {
    if layout_id != codec.layout_id() {
        return Err(UStatusCode::from_code(UCode::InvalidArgument));
    }
    Ok(())
}

/// Whether a region of `region_len` bytes aligned to `alignment` admits a value
/// of declared native layout `T` without granting access to memory.
///
/// Checks coherent initialized extent (`INITIALIZED <= SIZE`), nonzero
/// power-of-two `ALIGN`, `region_len >= SIZE`, and nonzero `alignment` divisible
/// by `ALIGN`. Zero-sized types (`SIZE == 0, INITIALIZED == 0`) are admitted.
///
/// For full native I/O admission (including endianness, word width, and ABI tags)
/// use [`crate::platform::NativeAbiDescriptor::from_layout`],
/// [`crate::platform::NativeAbiDescriptor::admits_on`], and
/// [`crate::platform::NativeAbiDescriptor::agrees`].
#[must_use]
pub const fn layout_admits<T: UpNativeLayout>(region_len: usize, alignment: usize) -> bool {
    if T::INITIALIZED > T::SIZE {
        return false;
    }
    let mask = match T::ALIGN.checked_sub(1) {
        Some(mask) => mask,
        None => return false,
    };
    if (T::ALIGN & mask) != 0 {
        return false;
    }
    if region_len < T::SIZE {
        return false;
    }
    alignment != 0 && (alignment & mask) == 0
}
