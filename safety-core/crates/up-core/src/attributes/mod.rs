// SPDX-License-Identifier: Apache-2.0
//! Wire-format-agnostic message attributes (`Spec/Basics/UAttributes.lean`).
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Basics.UAttributes`
//! - **Proof bridge:** `UpCoreAttributes.Endpoint`, `UpCoreAttributes.Owned`,
//!   `UpCoreAttributes.Text` (`topic_new_spec`,
//!   `owned_validate_spec`, `bounded_copy_from_bytes_spec`)
//! - **Bare-metal ELF probes:** `elf:audit_attributes_and_text`,
//!   `elf:audit_tx_rx_and_umessage`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, 0 external deps,
//!   fail-closed capacity checks, logical clearing on clear/overwrite (volatile
//!   erasure lives in `up_binding_core::scrub`).
//!
//! | Type | Purpose |
//! |---|---|
//! | [`UAttributesRef`] | Borrowed header. Build it with [`publish`](UAttributesRef::publish), [`notification`](UAttributesRef::notification), [`request`](UAttributesRef::request) or [`response`](UAttributesRef::response), then set optional fields. |
//! | [`TopicAddress`], [`MethodAddress`], [`ReplyAddress`] | Checked address roles, so a swapped source and sink does not compile. |
//! | [`UAttributes`] | Owned header. The token and traceparent capacities are const generics; text that does not fit is refused, never shortened. |
//! | [`UMessage`] | First-class message combining optional header and optional payload. |
//!
//! [`UAttributesRef::validate`] is the fail-closed send check (`valid`) and
//! names the first rule a header breaks.
//!
//! A token is a credential: `Debug` shows that one is present and nothing else,
//! not even its length, in every type that holds or borrows it.
//!
//! An unset message type is `None` and an unset priority is raw `0`. No wire format is
//! defined here: reading or writing a header in Protobuf or any other encoding
//! belongs to a wire crate.
//!
//! ```
//! use up_core::attributes::UAttributesValidationError;
//! use up_core::profiles::ecu::Attributes as EcuAttributes;
//! use up_core::{EncodingId, TopicAddress, UAttributesRef, UMessage, UStatusCode, UUri, UUID};
//!
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
//!
//! let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
//! // A payload needs an encoding.
//! assert_eq!(header.validate(true), Err(UAttributesValidationError::MissingEncoding));
//! header.encoding = Some(EncodingId(1));
//!
//! let owned = EcuAttributes::from_ref(&header)?;
//! assert_eq!(owned.source(), Some(&topic));
//!
//! let message = UMessage::new(header, Some(b"21.5"));
//! assert!(message.can_send());
//! # Ok::<(), UStatusCode>(())
//! ```

#[cfg(not(charon))]
mod cold;
mod encoding;
mod endpoint;
mod header;
mod kind;
mod owned;
mod text;
mod trace;
mod validate;

pub use encoding::{EncodingClass, EncodingId};
pub use endpoint::{
    AuthoritySink, EndpointError, MethodAddress, ReplyAddress, RpcPriority, TopicAddress,
};
pub(crate) use header::{same_u32, same_uuri};
pub use header::{UAttributesRef, UMessage};
pub use kind::{UMessageType, UPriority};
pub(crate) use owned::copy_uuri;
pub use owned::{BudgetExceeded, HeaderTextField, UAttributes};
pub use text::{ct_eq_bytes, TokenBuf};
pub use trace::{TraceParent, TraceParentError, TraceRules};
pub use validate::UAttributesValidationError;

use crate::status::{RefusalCode, UStatusCode};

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

impl UAttributesError {
    /// Canonical [`RefusalCode`] corresponding to this attributes refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        match self {
            UAttributesError::UnknownMessageType
            | UAttributesError::UnknownPriority
            | UAttributesError::EncodingTooWide => RefusalCode::INVALID_ARGUMENT,
            UAttributesError::TokenTooLong | UAttributesError::TraceParentTooLong => {
                RefusalCode::RESOURCE_EXHAUSTED
            }
        }
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }
}
