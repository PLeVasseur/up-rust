// SPDX-License-Identifier: Apache-2.0
//! Wire-format extension traits for external codecs.
//!
//! `up-rust` defines no wire format and depends on no codec. A wire crate depends on `up-rust` one way
//! and implements these traits on its own codec types; the application picks the codec. Both traits are
//! `dyn`-compatible.
//!
//! ```
//! use up_rust::{EncodingId, UAttributes, UCode, UMessage, UStatus};
//! use up_rust::{WireDecoder, WireEncoder};
//!
//! /// A toy codec: a `u32` as four little-endian bytes.
//! struct LeU32;
//!
//! impl WireEncoder<u32> for LeU32 {
//!     fn encode(&self, value: &u32, out: &mut Vec<u8>) -> Result<(), UStatus> {
//!         out.extend_from_slice(&value.to_le_bytes());
//!         Ok(())
//!     }
//! }
//!
//! impl WireDecoder<u32> for LeU32 {
//!     fn decode(&self, bytes: &[u8]) -> Result<u32, UStatus> {
//!         let array: [u8; 4] = bytes
//!             .try_into()
//!             .map_err(|_| UStatus::fail(UCode::InvalidArgument, "expected 4 bytes"))?;
//!         Ok(u32::from_le_bytes(array))
//!     }
//! }
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let header = UAttributes::publish(up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001), "/10AB/1/1/8001".parse()?)?;
//! let message = UMessage::encode(header.clone().with_encoding(EncodingId(9)), &7_u32, &LeU32)?;
//! assert_eq!(message.try_payload()?, Some(&[7, 0, 0, 0][..]));
//! assert_eq!(message.decode(&LeU32)?, 7);
//!
//! // A message without a payload has nothing to decode.
//! let bare = UMessage::from_parts(header, None)?;
//! assert!(bare.decode(&LeU32).is_err());
//! assert_eq!(bare.decode_optional(&LeU32)?, None);
//! # Ok(())
//! # }
//! ```

use crate::attributes::UAttributes;
use crate::status::UStatus;

pub use up_core::wire::{NoEnvelope, WireCodec, WireEnvelope, decode_framed, encode_framed};

/// Encodes values of type `T`.
pub trait WireEncoder<T: ?Sized>: Send + Sync {
    /// Appends the encoding of `value` to `out`.
    ///
    /// # Errors
    ///
    /// A refusal when `value` cannot be encoded. `out` must then have its earlier length and content
    /// again: finish every check before the first write, or truncate what was appended.
    fn encode(&self, value: &T, out: &mut Vec<u8>) -> Result<(), UStatus>;
}

/// Decodes values of type `T`.
pub trait WireDecoder<T>: Send + Sync {
    /// Decodes exactly one value from `bytes`.
    ///
    /// # Errors
    ///
    /// A refusal when `bytes` is not one valid encoding.
    fn decode(&self, bytes: &[u8]) -> Result<T, UStatus>;
}

/// A codec for message headers.
///
/// A transport that has to carry the header as bytes (shared memory, a Zenoh attachment) takes an
/// `Arc<dyn AttributesCodec>` from the application and so depends on no wire crate. A transport that
/// maps each field natively (MQTT 5, SOME/IP) needs none.
///
/// Every type that encodes and decodes [`UAttributes`] is one. A transport cannot tell which codec it
/// was given, so whether two peers understand each other has to be tested end to end.
///
/// ```
/// use std::sync::Arc;
/// use up_rust::AttributesCodec;
///
/// struct SharedMemoryTransport {
///     codec: Arc<dyn AttributesCodec>,
/// }
/// ```
pub trait AttributesCodec: WireEncoder<UAttributes> + WireDecoder<UAttributes> {}

impl<T> AttributesCodec for T where T: WireEncoder<UAttributes> + WireDecoder<UAttributes> + ?Sized {}
