// SPDX-License-Identifier: Apache-2.0
//! Wire-format-agnostic message attributes (`Spec/Basics/UAttributes.lean`).
//!
//! | Type | Purpose |
//! |---|---|
//! | [`UAttributesRef`] | Borrowed header. Build it with [`publish`](UAttributesRef::publish), [`notification`](UAttributesRef::notification), [`request`](UAttributesRef::request) or [`response`](UAttributesRef::response), then set optional fields. |
//! | [`TopicAddress`], [`MethodAddress`], [`ReplyAddress`] | Checked address roles, so a swapped source and sink does not compile. |
//! | [`UAttributes`] | Owned header. The token and traceparent capacities are const generics; text that does not fit is refused, never shortened. |
//! | [`UMessage`] | Optional header and optional payload. |
//! | [`SendDecision`] | Checked submission. |
//!
//! [`UAttributesRef::validate`] is the fail-closed send check (`valid`) and
//! names the first rule a header breaks.
//!
//! A token is a credential: `Debug` shows that one is present and nothing else,
//! not even its length, in every type that holds or borrows it.
//!
//! The unset message type and priority class are `None`. No wire format is
//! defined here: reading or writing a header in Protobuf or any other encoding
//! belongs to a wire crate.
//!
//! ```
//! use up_core::attributes::{
//!     EncodingId, SendDecision, SendOutcomes, TopicAddress, UAttributes, UAttributesRef,
//!     UAttributesValidationError, UMessage,
//! };
//! use up_core::{UUri, UUID};
//!
//! # fn main() -> Result<(), Box<dyn core::error::Error>> {
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
//!
//! let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
//! // A payload needs an encoding.
//! assert_eq!(header.validate(true), Err(UAttributesValidationError::MissingEncoding));
//! header.encoding = Some(EncodingId(1));
//!
//! let owned: UAttributes = UAttributes::from_ref(&header)?;
//! assert_eq!(owned.source(), Some(&topic));
//!
//! let message = UMessage { attributes: Some(header), payload: Some(b"21.5") };
//! let decision = SendDecision::decide(&message, SendOutcomes::accepted());
//! assert_eq!(decision, SendDecision::Handed(&message));
//! # Ok(())
//! # }
//! ```

#[cfg(not(charon))]
mod cold;
mod encoding;
mod endpoint;
mod header;
mod kind;
mod owned;
mod send;
mod text;
mod trace;
mod validate;

pub use encoding::{EncodingClass, EncodingId};
pub use endpoint::{EndpointError, MethodAddress, ReplyAddress, TopicAddress};
pub(crate) use header::same_uuri;
pub use header::{UAttributesRef, UMessage};
pub use kind::{UMessageType, UPriority};
pub(crate) use owned::copy_uuri;
pub use owned::UAttributes;
pub use send::{SendDecision, SendOutcomes, SendRefusal};
pub use text::TokenBuf;
pub use trace::{TraceParent, TraceParentError, TraceRules};
pub use validate::UAttributesValidationError;

/// Default token capacity of [`UAttributes`] in bytes: room for a typical
/// signed JWT bearer token.
pub const DEFAULT_TOKEN_CAPACITY: usize = 2048;

/// Default traceparent capacity of [`UAttributes`] and [`TraceParent`] in
/// bytes. A version `00` traceparent has 55.
pub const DEFAULT_TRACEPARENT_CAPACITY: usize = 128;

/// Why a value cannot be represented.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum UAttributesError {
    /// A message type number outside `0..=4`.
    UnknownMessageType,
    /// A priority number outside `0..=7`.
    UnknownPriority,
    /// An encoding number above `0xFFFF`.
    EncodingTooWide,
    /// A token longer than its capacity.
    TokenTooLong,
    /// A traceparent longer than its capacity.
    TraceParentTooLong,
}
