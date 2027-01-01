// SPDX-License-Identifier: Apache-2.0
//! Allocation-free, wire-format-agnostic `#![no_std]` uProtocol safety core.
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
//!
//! `up-core` is the `#![no_std]`, `#![forbid(unsafe_code)]`, zero-external-dep
//! safety core of `up-rust`. It allocates zero heap memory and defines no wire
//! format: Protobuf, XCDR2, SOME/IP, and E2E codecs live in separate downstream
//! crates implementing [`WireCodec`] and [`WireEnvelope`].
//!
//! # Architectural Overview
//!
//! | Layer | Modules | Audience |
//! |---|---|---|
//! | **Core vocabulary** | [`status`], [`time`], [`hex`], [`uuid`], [`uri`], [`attributes`], [`frame`] | All callers (41 re-exported items + 7 `macro_export` macros = 48 root items) |
//! | **Profiles & loopback** | [`prelude`], [`profiles`], [`loopback`], [`platform`] | Bare-metal ECU/MCU applications (`0` heap, `.bss`-placeable) |
//! | **Zero-copy SPI & wire hooks** | [`transport`], [`lease`], [`wire`] | Transport integrators, shared-memory bindings, and wire-codec authors |
//!
//! # Choosing a Capacity Profile
//!
//! Every owned buffer ([`UAttributes`], [`FrameMeta`], [`attributes::TokenBuf`],
//! [`attributes::TraceParent`], [`loopback::Loopback`]) declares its inline
//! `(TOKEN_CAP, TRACE_CAP)` byte bounds explicitly — never via an implicit
//! default. Pair [`prelude`] with any scoped module under [`profiles`] with
//! zero glob collisions:
//!
//! | Profile module | `(TOKEN_CAP, TRACE_CAP)` | `MAX_FRAME_META_BYTES` | By-value stack safe |
//! |---|---|---|---|
//! | [`profiles::compact`] | `(0, 0)` | `384 B` | Yes |
//! | [`profiles::traced`] | `(0, 55)` | `440 B` | Yes |
//! | [`profiles::narrow`] | `(256, 128)` | `768 B` | No |
//! | [`profiles::ecu`] | `(512, 128)` | `1,024 B` | No |
//! | [`profiles::standard`] | `(2048, 128)` | `2,560 B` | No |
//! | [`profiles::large_token`] | `(4096, 128)` | `4,608 B` | No |
//!
//! # Modules
//!
//! * [`attributes`]: borrowed ([`UAttributesRef`]) and owned ([`UAttributes`])
//!   headers, first-class [`UMessage`], typed role witnesses ([`TopicAddress`],
//!   [`MethodAddress`], [`ReplyAddress`], [`attributes::AuthoritySink`]), and
//!   fail-closed validation.
//! * [`frame`]: [`FrameMeta`], [`FrameMetaRef`], `60 B` `Copy` [`frame::RxHeader`],
//!   [`RouteSpec`], [`RouteSetup`], [`RouteHandle`], directional route handles,
//!   and [`WireFormatId`].
//! * [`hex`]: checked ASCII hexadecimal encoding and decoding with
//!   [`hex::HexError`].
//! * [`lease`]: linear slot custody tokens ([`lease::TxReservation`],
//!   [`lease::RxLease`]), [`LeaseError`], and bounded [`lease::LeaseTable`].
//! * [`loopback`]: allocation-free in-process [`loopback::Loopback`] transport
//!   implementing [`Tx`] and [`Rx`].
//! * [`platform`]: target geometry, explicit-endian helpers, native ABI
//!   descriptors, and capacity profiles.
//! * [`prelude`]: collision-free glob prelude pairing cleanly with any
//!   [`profiles`] module.
//! * [`profiles`]: explicit `#![no_std]` capacity profiles, scoped modules,
//!   flat aliases, size upper bounds, and compile-time widening proofs.
//! * [`status`]: canonical [`UCode`], open [`UStatusCode`], non-success
//!   [`status::NonZeroStatusCode`], never-success [`RefusalCode`], actionable
//!   [`status::FaultClass`], and borrowed [`UStatus`].
//! * [`time`]: typed clock domains ([`time::EpochMs`], [`MonoMs`], [`BootMs`]),
//!   durations and TTLs ([`DurationMs`], [`time::TtlMs`]), deadlines,
//!   [`time::Entropy62`], and fail-closed [`time::ExpiryStatus`].
//! * [`transport`]: synchronous zero-copy [`Tx`] and [`Rx`] traits with
//!   first-class [`UMessage`] and closure-based zero-copy helpers.
//! * [`uri`]: validated [`UUri`], [`AuthorityName`], [`EntityId`], [`UUriRef`],
//!   text parsing/rendering into [`uri::UriTextBuf`], and wildcard matching.
//! * [`uuid`]: RFC 9562 [`UUID`], [`uuid::UuidV7State`], monotonic
//!   [`UuidIssuer`], and rollback-safe [`uuid::SafetyIdIssuer`].
//! * [`wire`]: [`WireCodec`], [`WireEnvelope`], [`NoEnvelope`],
//!   [`wire::encode_framed`], and [`wire::decode_framed`].
//!
//! # Compile-Time Literal Macros
//!
//! Root and [`prelude`] export [`local_uuri!`], [`local_uuri_ref!`], [`local_topic!`],
//! [`local_method!`], [`local_reply!`], [`uuid_v7!`], and [`route_setup!`] (`E0080` on bad input).
//!
//! # Examples
//!
//! Publish and receive a [`UMessage`] on a stack-safe [`profiles::compact`] loopback:
//!
//! ```
//! use up_core::prelude::*;
//! use up_core::profiles::compact::*;
//!
//! const URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
//! const TOPIC: TopicAddress<'static> = local_topic!(&URI);
//! const ID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
//! const SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);
//!
//! let mut bus = Loopback::<2, 32>::new(TransportOrigin(1));
//! let route = bus.prepare_tx(RouteSpec::new(&URI, None, WireFormatId(1)), SETUP)?;
//! let msg = UMessage::publish(ID, TOPIC)?.with_payload(EncodingId(1), b"hi");
//! bus.send(route, &msg, WireFormatId(1))?;
//!
//! let mark = bus.drain_mark();
//! let len = bus.recv(route, mark, |rx| Ok(rx.payload_len()))?;
//! assert_eq!(len, Some(Some(2)));
//! # Ok::<(), UStatusCode>(())
//! ```
//!
//! Address a topic, render it without heap allocation, and filter it:
//!
//! ```
//! use up_core::uri::UUriError;
//! use up_core::{AuthorityName, EntityId, UUri};
//!
//! let topic = UUri::new(AuthorityName::empty(), EntityId::from_parts(0x10A, 2), 1, 0x8001)?;
//! let rendered = topic.to_uri_text()?;
//! assert_eq!(rendered.as_str(), "up:/10A/2/1/8001");
//! assert_eq!(UUri::parse(b"/10A/2/1/8001")?, topic);
//! assert!(UUri::any().checked_match(&topic)?);
//! # Ok::<(), UUriError>(())
//! ```
//!
//! Report a status and decode hexadecimal text without allocation:
//!
//! ```
//! use up_core::hex::{self, HexError};
//! use up_core::{UCode, UStatus};
//!
//! let status = UStatus::with_message(UCode::NotFound, "no such entity");
//! assert!(!status.is_ok());
//! assert_eq!(status.canonical_code(), Some(UCode::NotFound));
//! assert_eq!(status.into_result(), Err(status));
//!
//! assert_eq!(hex::decode_u16(b"fFfF"), Ok(0xffff));
//! assert_eq!(hex::decode_u16(b"12x"), Err(HexError::InvalidDigit));
//! ```
#![no_std]
#![forbid(unsafe_code)]
// The `Debug` impls are compiled out for Charon, so the lint must be too.
#![cfg_attr(not(charon), deny(missing_debug_implementations))]

pub mod attributes;
pub mod frame;
pub mod hex;
pub mod lease;
pub mod loopback;
mod macros;
pub mod platform;
pub mod prelude;
pub mod profiles;
pub mod status;
pub mod time;
pub mod transport;
pub mod uri;
pub mod uuid;
pub mod wire;

#[cfg(not(charon))]
mod cold;

// Curated 41 re-exported items (+ 7 `macro_export` macros = 48 root items; 0 hidden re-exports).
pub use attributes::{
    EncodingId, MethodAddress, ReplyAddress, TopicAddress, UAttributes, UAttributesRef, UMessage,
    UMessageType, UPriority,
};
pub use frame::{
    DrainProfile, FrameMeta, FrameMetaRef, LeaseEvidence, LoanAccessClass, RouteDirection,
    RouteHandle, RouteSetup, RouteSpec, WireFormatId,
};
pub use lease::{CommitExposure, LeaseError, ReleaseOutcome, SettledCommitError};
pub use status::{RefusalCode, UCode, UStatus, UStatusCode};
pub use time::{BootMs, DurationMs, MonoMs};
pub use transport::{Rx, Tx};
pub use uri::{AuthorityName, EntityId, UUri, UUriRef};
pub use uuid::{UuidIssuer, UUID};
pub use wire::{NoEnvelope, WireCodec, WireEnvelope};
