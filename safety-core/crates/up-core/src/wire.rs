// SPDX-License-Identifier: Apache-2.0
//! The neutral wire contract. `up-core` defines the traits and no codec:
//! Protobuf, native layouts and every other format live in wire crates.
//!
//! | Item | Purpose |
//! |---|---|
//! | [`USerializedWire`] | Encode into a caller's buffer and decode from a slice. For [`UAttributes`](crate::UAttributes) it is the metadata codec of a shared-memory or DMA transport. |
//! | [`UNativeWire`] | Check a native value in place, and write one field by field. |
//! | [`UpNativeLayout`] | Describe a native layout with constants. |
//! | [`encode_checked`], [`write_checked`], [`inspect_checked`], [`validate_layout`], [`layout_admits`] | Refuse a codec that reports too much, a layout that differs and a region that does not fit. |
//!
//! ```
//! use up_core::{encode_checked, UCode, USerializedWire, UStatusCode, WireFormatId};
//!
//! struct Raw;
//! impl USerializedWire for Raw {
//!     type Message = u8;
//!     fn wire_format(&self) -> WireFormatId {
//!         WireFormatId(9)
//!     }
//!     fn encode(&self, message: &u8, out: &mut [u8]) -> Result<usize, UStatusCode> {
//!         let slot = out.first_mut().ok_or(UCode::ResourceExhausted)?;
//!         *slot = *message;
//!         Ok(1)
//!     }
//!     fn decode(&self, bytes: &[u8]) -> Result<u8, UStatusCode> {
//!         Ok(*bytes.first().ok_or(UCode::InvalidArgument)?)
//!     }
//! }
//! let mut out = [0; 2];
//! assert_eq!(encode_checked(&Raw, &5, &mut out), Ok(1));
//! assert_eq!(Raw.decode(&out), Ok(5));
//! ```

use crate::frame::WireFormatId;
use crate::status::{UCode, UStatusCode};
use crate::transport::CommitRefused;

/// A serialized wire format for one message type.
///
/// `USerializedWire<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>` is the
/// `no_std` metadata codec: a transport that stores headers in its slots takes
/// one as a parameter and so depends on no wire format. A wire crate implements
/// it on a type of its own.
pub trait USerializedWire {
    /// The decoded message.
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

    /// Decode one message from `bytes`.
    ///
    /// # Errors
    ///
    /// A refusal for malformed or truncated bytes.
    fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode>;
}

/// A serialized wire format that decodes directly into caller-owned storage.
///
/// Requiring `decode_into` on this subtrait keeps the base [`USerializedWire`]
/// trait free of a generic replacement assignment (`*out = self.decode(bytes)?`),
/// avoiding generic destructor glue in the extracted core and cutting stack
/// temporaries for large owned headers.
pub trait USerializedWireInPlace: USerializedWire {
    /// Decode one message from `bytes` directly into `out`.
    ///
    /// # Errors
    ///
    /// A refusal for malformed, truncated, or over-capacity bytes.
    /// Implementations must leave `out` valid and unchanged on preflight refusal.
    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode>;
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
pub fn encode_checked<W: USerializedWire>(
    codec: &W,
    message: &W::Message,
    out: &mut [u8],
) -> Result<usize, UStatusCode> {
    match codec.encode(message, out) {
        Ok(used) => {
            if used <= out.len() {
                Ok(used)
            } else {
                out.fill(0);
                core::hint::black_box(&mut *out);
                core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
                Err(UStatusCode::from_code(UCode::Internal))
            }
        }
        Err(refusal) => {
            out.fill(0);
            core::hint::black_box(&mut *out);
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
            Err(CommitRefused::not_exposed(refusal).status())
        }
    }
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
                out.fill(0);
                core::hint::black_box(&mut *out);
                core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
                Err(UStatusCode::from_code(UCode::Internal))
            }
        }
        Err(refusal) => {
            out.fill(0);
            core::hint::black_box(&mut *out);
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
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

/// Why a region cannot hold a value of a declared native layout.
#[cfg_attr(not(charon), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub enum LayoutError {
    /// The initialized extent exceeds the size or the required alignment is not a power of two.
    IncoherentDeclaration,
    /// The region has fewer than `SIZE` bytes.
    ShortRegion,
    /// The supplied alignment is zero or is not a multiple of `ALIGN`.
    IncompatibleAlignment,
}

#[cfg(not(charon))]
impl core::fmt::Display for LayoutError {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::IncoherentDeclaration => "incoherent native layout declaration",
            Self::ShortRegion => "region too short for native layout",
            Self::IncompatibleAlignment => "region alignment incompatible with native layout",
        })
    }
}

#[cfg(not(charon))]
impl core::error::Error for LayoutError {}

/// Check region geometry for `T` without granting access to memory.
///
/// # Errors
///
/// In order, [`LayoutError::IncoherentDeclaration`] for an invalid extent or
/// required alignment, [`LayoutError::ShortRegion`] for insufficient space,
/// then [`LayoutError::IncompatibleAlignment`] for zero or incompatible alignment.
#[must_use = "handle an incompatible native layout"]
pub const fn validate_layout<T: UpNativeLayout>(
    region_len: usize,
    alignment: usize,
) -> Result<(), LayoutError> {
    if T::INITIALIZED > T::SIZE {
        return Err(LayoutError::IncoherentDeclaration);
    }
    let mask = match T::ALIGN.checked_sub(1) {
        Some(mask) => mask,
        None => return Err(LayoutError::IncoherentDeclaration),
    };
    if (T::ALIGN & mask) != 0 {
        return Err(LayoutError::IncoherentDeclaration);
    }
    if region_len < T::SIZE {
        return Err(LayoutError::ShortRegion);
    }
    if alignment == 0 || (alignment & mask) != 0 {
        return Err(LayoutError::IncompatibleAlignment);
    }
    Ok(())
}

/// Whether [`validate_layout`] accepts the geometry of this declaration and region.
/// For native I/O use [`crate::platform::NativeAbiDescriptor::from_layout`],
/// [`crate::platform::NativeAbiDescriptor::admits_on`] and
/// [`crate::platform::NativeAbiDescriptor::agrees`] to check both participants.
#[must_use]
pub const fn layout_admits<T: UpNativeLayout>(region_len: usize, alignment: usize) -> bool {
    validate_layout::<T>(region_len, alignment).is_ok()
}
