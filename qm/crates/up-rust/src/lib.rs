// SPDX-License-Identifier: Apache-2.0
//! The uProtocol SDK for applications and hosted transports.
//!
//! `up-rust` is the Edition 2024 QM workspace crate over the proved, `#![no_std]` safety core
//! `up-core`. It adds what a hosted program needs: owned values, async transport traits and RAII
//! custody.
//!
//! | You want to | Use |
//! |---|---|
//! | report success or failure | [`UStatus`] |
//! | issue message IDs | [`UuidGenerator`] |
//! | build a message | [`AuthToken`], [`UAttributes`], [`UMessage`] |
//! | plug in a wire format | [`WireEncoder`], [`WireDecoder`], [`AttributesCodec`], [`WireCodec`], [`WireEnvelope`] |
//! | send and receive | a transport capability: [`UTransport`], [`UOwnedTransport`], [`UZeroCopyByteTransport`] or static [`UTypedZeroCopyTransport`] |
//! | bind a typed native route | [`LayoutIdentity`], [`RouteBinding`], [`TypedRoute`], [`TypedWrite`] |
//! | pass a transport around | [`TransportHandle`] |
//! | validate local device identity | [`LocalAuthority`], [`MessageFilter`] |
//! | write a transport | [`transport`] and [`transport::spi`] |
//!
//! No wire format, codec, transport, or async runtime is a dependency, not even behind a feature.
//! Wire crates and transports (such as `up-transport-inmemory`) depend on this crate, and the
//! application picks them.
//!
//! # Example
//!
//! ```
//! use std::sync::Arc;
//! use up_rust::{EncodingId, UAttributes, UCode, UMessage, UStatus, UUri, UuidGenerator};
//! use up_rust::{Rx, Tx, WireFormatId};
//! use up_rust::up_core::frame::{AdmissionPath, RouteDirection, RouteSetup, RouteSpec, TransportOrigin};
//! use up_rust::up_core::profiles::compact::Loopback;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! assert!(UStatus::ok().is_ok());
//! let missing = UStatus::fail(UCode::NotFound, "no such entity");
//! assert_eq!(missing.to_string(), "NOT_FOUND: no such entity");
//!
//! let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
//! // Deterministic inputs for this example. Supply a real clock and vetted entropy in production.
//! struct ExampleInputs;
//! impl up_rust::platform::WallClock for ExampleInputs {
//!     fn now_ms(&self) -> Option<u64> { Some(1_700_000_000_000) }
//! }
//! impl up_rust::platform::EntropySource for ExampleInputs {
//!     fn fill_u64(&self) -> Result<u64, UStatus> { Ok(42) }
//! }
//! let ids = UuidGenerator::with_providers(Arc::new(ExampleInputs), Arc::new(ExampleInputs));
//! let header = UAttributes::publish(ids.generate()?, topic.clone())?;
//! let message = UMessage::from_parts(header.with_encoding(EncodingId(1)), Some(b"42".to_vec()))?;
//!
//! // Borrow directly as a first-class `up_core::UMessage` for synchronous `Tx`/`Rx` cores.
//! let mut bus = Loopback::<2, 64>::new(TransportOrigin(1));
//! let setup = RouteSetup::new(
//!     AdmissionPath::DirectTrustedSealed,
//!     RouteDirection::Bidirectional,
//!     8,
//!     64,
//! )?;
//! let route = bus.prepare_tx(RouteSpec::new(&topic, None, WireFormatId(1)), setup)?;
//! bus.send(route, &message.try_as_core_message()?, WireFormatId(1))?;
//!
//! let mark = bus.drain_mark();
//! let roundtrip = bus.recv(route, mark, |rx| Ok(UMessage::try_from(rx)))?;
//! assert_eq!(roundtrip.transpose()?, Some(message));
//! # Ok(())
//! # }
//! ```
//!
//! # Features
//!
//! `test-util` adds `up_rust::rt`, a one-future executor for tests and examples. It is off by default
//! and is not a production runtime.
//!
//! # Custody by type
//!
//! Loans, reservations, frames, credentials and the UUID issuer are move-only. An issuer cannot be
//! forked into two that issue duplicate IDs:
//!
//! ```compile_fail,E0599
//! let issuer = up_rust::UuidIssuer::empty();
//! let fork = issuer.clone(); // error: `UuidIssuer` is not `Clone`
//! ```
//!
//! An error that holds a loan does not turn into a [`UStatus`] behind your back:
//!
//! ```compile_fail,E0277
//! fn give_back(loan: up_rust::ReadLoan<'_>) -> Result<(), up_rust::UStatus> {
//!     loan.return_loan()?; // error: `LoanReturnError` does not convert into `UStatus`
//!     Ok(())
//! }
//! ```
#![forbid(unsafe_code)]
#![cfg_attr(not(test), forbid(clippy::disallowed_macros))]

#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod attributes;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod message;
pub mod platform;
#[cfg(feature = "test-util")]
pub mod rt;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod status;
pub mod transport;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod typed;
mod uuid;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
pub mod wire;

pub use attributes::{
    AuthToken, MAX_TOKEN_BYTES, MAX_TRACEPARENT_LEN, TokenInputError, UAttributes,
    UAttributesImportError,
};
pub use message::UMessage;
pub use status::UStatus;
pub use transport::{
    BoxFuture, ByteChunk, Capability, CommitError, CommitReceipt, Exposure, ExposureWitness,
    FillCause, FillError, FilledLoan, ForwardError, ForwardPath, HandleSendFuture, ListenerGuard,
    ListenerId, LoanAdoptError, LoanRequest, LoanReturnError, LocalAuthority, LocalAuthorityError,
    MessageFilter, MessageFilterError, OwnedBudget, OwnedFrame, OwnedFrameError, OwnedPayload,
    OwnedReservation, OwnedRouteConfig, OwnedRouteError, OwnedSendError, OwnedSendFailure,
    OwnedSendFuture, OwnedSendWitness, PayloadConversionError, ReadLoan, RouteForwardError,
    RxLoanPoll, SendFuture, ServiceReport, StableByteOwner, TransportHandle, TransportId,
    TransportIdentity, UListener, UOwnedTransport, UOwnedTransportExt, UTransport,
    UZeroCopyByteTransport, UninitWriteCursor, WriteLoan, ZeroCopyDomain, forward_loan,
    forward_loan_into, forward_route,
};
pub use typed::{
    LayoutIdentity, RouteBinding, TypedRoute, TypedWrite, UTypedZeroCopyTransport, UpNativeLayout,
};
pub use uuid::UuidGenerator;
pub use wire::{AttributesCodec, WireDecoder, WireEncoder};

/// The proved safety core, for its borrowed types and synchronous transport cores.
pub use up_core;
pub use up_core::hex;
// The value types and core traits of `up-core`, unchanged. The QM workspace defines none of them again.
pub use up_core::attributes::UAttributesValidationError;
pub use up_core::frame::{AdmissionPath, PayloadSizing, TransportOrigin};
pub use up_core::hex::HexError;
pub use up_core::uri::UUriError;
pub use up_core::uuid::{UuidError, UuidV7State};
pub use up_core::{
    AuthorityName, EncodingId, EntityId, LeaseError, NoEnvelope, RefusalCode, RouteDirection,
    RouteHandle, RouteSetup, RouteSpec, Rx, Tx, UCode, UMessageType, UPriority, UStatusCode, UUID,
    UUri, UuidIssuer, WireCodec, WireEnvelope, WireFormatId,
};
