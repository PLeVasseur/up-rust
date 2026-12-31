// SPDX-License-Identifier: Apache-2.0
//! Allocation-free, wire-format-agnostic `#![no_std]` uProtocol safety core.
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
//!
//! `up-core` is the formally extracted safety core of `up-rust`. It is
//! `#![no_std]`, `#![forbid(unsafe_code)]`, has zero external dependencies,
//! allocates zero heap memory, and defines no wire format: Protobuf, XCDR2,
//! SOME/IP, and E2E codecs live in separate one-way wire crates.
//!
//! # Architectural Overview
//!
//! | Layer | Modules | Audience |
//! |---|---|---|
//! | **Core vocabulary** | [`status`], [`time`], [`hex`], [`uuid`], [`uri`], [`attributes`], [`frame`] | All callers (31 primary items re-exported at the crate root) |
//! | **Profiles & MCU endpoint** | [`prelude`], [`profiles`], [`messaging`], [`loopback`], [`diag`] | Bare-metal ECU/MCU applications (`0` heap, `.bss`-placeable) |
//! | **Zero-copy SPI & wire hooks** | [`transport`], [`loan`], [`lease`], [`wire`], [`platform`] | Transport integrators, shared-memory bindings, and wire-codec authors |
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
//! # Verification & Formal Traceability
//!
//! - **Formal model:** Charon + Aeneas extract every core module (excluding
//!   cold formatting/hash traits under `--cfg charon`) into Lean 4 (`v4.36.0`).
//!   Proofs under `proofs/UpCoreAllProofs.lean` refine pinned `up-spec-lean4`
//!   `v0.11.5` (`UPProtocol.Spec.*`) and discharge local bounded-storage and
//!   linear-custody contracts.
//! - **Bare-metal ELF & QEMU:** Audited across 5 bare-metal ISAs
//!   (`thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`,
//!   `aarch64-unknown-none-softfloat`, `armv7r-none-eabihf`,
//!   `armv8r-none-eabihf`) for `.data == 0`, zero `core::fmt`, zero software
//!   division, and worst-case stack bounds (`<= 4,096 B`).
//! - **Credential hygiene:** Every public type implements `Debug` outside
//!   `--cfg charon`, and token bytes and token lengths are always printed as
//!   `<redacted>`.
//!
//! # Modules
//!
//! * [`attributes`]: borrowed ([`UAttributesRef`]) and owned ([`UAttributes`])
//!   headers, typed role witnesses ([`TopicAddress`], [`MethodAddress`],
//!   [`ReplyAddress`], [`attributes::AuthoritySink`]), typed kind builders,
//!   fail-closed validation, and checked submission.
//! * [`diag`]: zero-`core::fmt` `4 B` [`diag::FaultCode`] DTCs, `48 B`
//!   [`diag::FaultCounters`], all-zero `.bss` generic [`diag::FaultRing`] /
//!   [`diag::CompactFaultRing`] / [`diag::FaultTelemetry`], and
//!   [`diag::FaultObserver`].
//! * [`frame`]: [`FrameMeta`], [`FrameMetaRef`], `60 B` `Copy` [`frame::RxHeader`],
//!   [`frame::RouteSpec`], [`RouteSetup`], [`RouteHandle`], directional route
//!   handles, and [`WireFormatId`].
//! * [`hex`]: checked ASCII hexadecimal encoding and decoding with
//!   [`hex::HexError`].
//! * [`lease`]: linear slot custody tokens ([`lease::TxReservation`],
//!   [`lease::RxLease`]) and bounded [`lease::LeaseTable`].
//! * [`loan`]: scoped zero-copy helpers ([`loan::publish_with`],
//!   [`loan::receive_with`], [`loan::transform_with`], [`loan::bridge_with`]),
//!   [`loan::SlotCursor`], [`loan::WireWriter`], and
//!   [`loan::UZeroCopyTransformCore`].
//! * [`loopback`]: allocation-free in-process [`loopback::Loopback`] transport
//!   and [`loopback::LoopbackSnapshot`] telemetry.
//! * [`messaging`]: `.bss`-placeable [`messaging::McuEndpoint`] and `Copy` role
//!   handles ([`messaging::Publisher`], [`messaging::Notifier`],
//!   [`messaging::Subscriber`], [`messaging::RpcServer`],
//!   [`messaging::RpcClient`]).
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
//! * [`transport`]: synchronous transport cores ([`UTransportCore`],
//!   [`UZeroCopyTransportCore`], [`UZeroCopyTx`], [`UZeroCopyRx`]), custody
//!   refusals, and delivery helpers.
//! * [`uri`]: validated [`UUri`], [`AuthorityName`], [`EntityId`], [`UUriRef`],
//!   text parsing/rendering into [`uri::UriTextBuf`], and wildcard matching.
//! * [`uuid`]: RFC 9562 [`UUID`], [`uuid::UuidV7State`], monotonic
//!   [`UuidIssuer`], and rollback-safe [`uuid::SafetyIdIssuer`].
//! * [`wire`]: wire-format and outer-envelope traits
//!   ([`wire::USerializedWireCore`], [`wire::UNativeWire`],
//!   [`wire::WireEnvelope`], [`wire::WireEnvelopeVerify`]).
//!
//! # Compile-Time Literal Macros
//!
//! Root and [`prelude`] export [`local_uuri!`], [`local_uuri_ref!`], [`local_topic!`],
//! [`local_method!`], [`local_reply!`], [`uuid_v7!`], and [`route_setup!`] (`E0080` on bad input).
//!
//! # Examples
//!
//! Publish on a stack-safe [`profiles::compact`] [`messaging::McuEndpoint`]:
//!
//! ```
//! use up_core::prelude::*;
//! use up_core::profiles::compact::*;
//!
//! const URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
//! const TOPIC: TopicAddress<'static> = local_topic!(&URI);
//! const SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);
//!
//! let mut ep = McuEndpoint {
//!     transport: Loopback::<2, 32>::new(TransportOrigin(1)),
//!     issuer: UuidIssuer::EMPTY,
//! };
//! let pub_h = ep.open_publisher(TOPIC, EncodingId(1), WireFormatId(1), SETUP)?;
//! ep.send_bytes(
//!     pub_h,
//!     (EpochMs::from_millis(1_700_000_000_000), Entropy62::from_u64_masked(1)),
//!     b"hi",
//! )
//! .abandon_err()?;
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
pub mod diag;
pub mod frame;
pub mod hex;
pub mod lease;
pub mod loan;
pub mod loopback;
mod macros;
pub mod messaging;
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

// Curated 31-item crate root (0 hidden re-exports).
pub use attributes::{
    EncodingId, MethodAddress, ReplyAddress, TopicAddress, UAttributes, UAttributesRef,
    UMessageType, UPriority,
};
pub use frame::{FrameMeta, FrameMetaRef, RouteDirection, RouteHandle, RouteSetup, WireFormatId};
pub use status::{RefusalCode, UCode, UStatus, UStatusCode};
pub use time::{BootMs, DurationMs, MonoMs};
pub use transport::{UTransportCore, UZeroCopyRx, UZeroCopyTransportCore, UZeroCopyTx};
pub use uri::{AuthorityName, EntityId, UUri, UUriRef};
pub use uuid::{UuidIssuer, UUID};
