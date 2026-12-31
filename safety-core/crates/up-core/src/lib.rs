// SPDX-License-Identifier: Apache-2.0
//! Allocation-free, wire-format-agnostic uProtocol primitives.
//!
//! `up-core` is the safety core of `up-rust`. It is `#![no_std]`, forbids
//! `unsafe` code, has no dependencies and defines no wire format: Protobuf and
//! other codecs live in separate wire crates.
//!
//! * [`status`]: the canonical [`UCode`] values, the open signed
//!   [`UStatusCode`], the open non-success [`NonZeroStatusCode`], the
//!   never-success [`RefusalCode`], actionable [`FaultClass`], and the borrowed
//!   [`UStatus`] carrier.
//! * [`diag`]: zero-`core::fmt` `4 B` [`FaultCode`] DTCs, `48 B`
//!   [`FaultCounters`], all-zero `.bss` generic [`FaultRing`] /
//!   [`CompactFaultRing`] / [`FaultTelemetry`], and [`FaultObserver`] /
//!   [`NoopObserver`].
//! * [`time`]: Aeneas-erasing clock domains ([`EpochMs`], [`MonoMs`],
//!   [`BootMs`]), durations and TTLs ([`DurationMs`], [`TtlMs`]), deadlines
//!   ([`MonoDeadline`], [`EpochDeadline`], [`BootDeadline`]), 62-bit entropy
//!   ([`Entropy62`]) and fail-closed [`ExpiryStatus`].
//! * [`hex`]: checked hexadecimal digits, bytes and fields over ASCII bytes,
//!   with the [`HexError`] refusal type.
//! * [`uuid`]: RFC 9562 [`UUID`] values with hyphenated text, the
//!   [`UuidError`] refusal type, UUIDv7 fields ([`UuidV7State`]), the
//!   move-only monotonic [`UuidIssuer`] and the boot-once rollback-safe
//!   [`SafetyIdIssuer`].
//! * [`uri`]: uProtocol addresses ([`UUri`]) with a validated
//!   [`AuthorityName`] and [`EntityId`], the borrowed [`UUriRef`], URI text
//!   parsing and canonical rendering into a [`UriTextBuf`], the
//!   [`UUriError`] refusal type and wildcard pattern matching
//!   ([`UUri::matches`], [`UUri::checked_match`]).
//! * [`attributes`]: the message header, borrowed ([`UAttributesRef`]) and
//!   owned ([`UAttributes`]), its fail-closed validation with the reason for a
//!   refusal ([`UAttributesValidationError`]), and checked submission of a
//!   [`UMessage`] ([`SendDecision`]).
//! * [`profiles`]: explicit `#![no_std]` capacity profile aliases
//!   ([`CompactAttributes`], [`TracedAttributes`], [`EcuAttributes`],
//!   [`StandardAttributes`], [`LargeTokenAttributes`] and matching frame/bus
//!   aliases).
//! * [`platform`]: pure target geometry, checked width/endian helpers, native
//!   ABI descriptors ([`platform::NativeAbiDescriptor`]) and capacity profiles
//!   ([`platform::CapacityProfile`]).
//! * [`frame`]: [`FrameMeta`], the metadata of one frame, and the routes that
//!   frames travel on ([`RouteSetup`], [`RouteHandle`]).
//! * [`transport`]: the synchronous transport cores [`UTransportCore`],
//!   [`UOwnedTransportCore`] and [`UZeroCopyTransportCore`], settled vs.
//!   live-custody refusal types, and helpers that work on every zero-copy
//!   transport.
//! * [`loan`]: scoped zero-copy helpers ([`publish_with`], [`receive_with`],
//!   [`transform_with`]), checked slot writers ([`LoanWriter`], [`SliceWriter`],
//!   [`SlotCursor`]), and the opt-in [`UZeroCopyTransformCore`] capability.
//! * [`lease`]: the tokens of a slot ([`TxReservation`], [`RxLease`]) and a
//!   table that tracks them ([`LeaseTable`]).
//! * [`wire`]: the traits of a wire format ([`USerializedWire`],
//!   [`USerializedWireInPlace`], [`UNativeWire`]). No format is defined here.
//! * [`loopback`]: [`Loopback`], an in-process transport without a heap.
//!
//! Use [`UUriRef::validate`] before [`UUri::checked_match`] and
//! [`UuidIssuer::issue`] for monotonic identifiers. [`TokenBuf::from_bytes`],
//! [`TraceParent::from_bytes`] and [`UAttributes::from_ref`] check storage.
//! Check protocol rules separately with [`TraceRules::validate`],
//! [`TraceParent::validate`] or [`UAttributes::validate_with`].
//!
//! Charon and Aeneas extract the core operations for Lean 4. The refinement
//! proofs under `proofs/` distinguish refinements of the pinned
//! `UPProtocol.Spec` from local implementation contracts, such as exact
//! copying into bounded storage and refusal on overflow.
//!
//! Tests cover caller-facing traits excluded from extraction under
//! `--cfg charon`, including formatting, `Error`, `Hash` and address ordering.
//! All public types support `Debug`, which hides token bytes and lengths.
//! [`UUID`] and [`UUri`] display their hyphenated and URI text respectively.
//!
//! # Examples
//!
//! Address a topic, then filter it:
//!
//! ```
//! use up_core::{AuthorityName, EntityId, UUri, UUriError};
//!
//! let topic = UUri::new(AuthorityName::empty(), EntityId::from_parts(0x10A, 2), 1, 0x8001)?;
//! assert_eq!(topic.to_string(), "up:/10A/2/1/8001");
//! assert_eq!("/10A/2/1/8001".parse::<UUri>()?, topic);
//! assert!(UUri::any().checked_match(&topic)?);
//! # Ok::<(), UUriError>(())
//! ```
//!
//! Report a status and read hexadecimal text:
//!
//! ```
//! use up_core::{hex, HexError, UCode, UStatus};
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

pub use attributes::{
    BudgetExceeded, EncodingClass, EncodingId, EndpointError, HeaderTextField, MethodAddress,
    ReplyAddress, SendDecision, SendOutcomes, SendRefusal, TokenBuf, TopicAddress, TraceParent,
    TraceParentError, TraceRules, UAttributes, UAttributesError, UAttributesRef,
    UAttributesValidationError, UMessage, UMessageType, UPriority,
};
pub use diag::{
    CompactFaultEntry, CompactFaultRing, CompactFaultTelemetry, FaultCode, FaultCounters,
    FaultEntry, FaultObserver, FaultRing, FaultRingEntry, FaultTelemetry, NoopObserver,
};
pub use frame::{
    AdmissionPath, BidiRoute, DrainMark, FrameMeta, FrameMetaRef, PayloadSizing, RouteDirection,
    RouteHandle, RouteSetup, RxRoute, TransportOrigin, TxRoute, WireFormatId,
};
pub use hex::HexError;
pub use lease::{LeaseState, LeaseTable, RxLease, TxReservation};
pub use loan::{
    publish_ref_with, publish_tx_with, publish_with, receive_rx_with, receive_with, transform_with,
    AcquiredOutcome, LoanReader, LoanTransform, LoanWriter, PublishFailure, ReceiveFailure,
    ReceiveFault, ReceiveOutcome, RoutePort, SliceWriter, SlotCursor, TransformFailure,
    UZeroCopyTransformCore, WriteFault,
};
pub use loopback::{Loopback, LoopbackSnapshot};
pub use profiles::{
    capacity_profile, widen_attributes_into, widen_frame_into, Compact, CompactAttributes,
    CompactBus, CompactFrame, Custom, Ecu, EcuAttributes, EcuBus, EcuEthernetBus, EcuFrame,
    EcuToken, EcuTraceParent, HeaderProfile, LargeToken, LargeTokenAttributes, LargeTokenBus,
    LargeTokenFrame, LargeTokenProfile, LargeTokenTraceParent, Narrow, NarrowAttributes, NarrowBus,
    NarrowFrame, NarrowToken, NarrowTraceParent, Standard, StandardAttributes, StandardBus,
    StandardEthernetBus, StandardFrame, StandardToken, StandardTraceParent, Traced,
    TracedAttributes, TracedBus, TracedFrame, TracedTraceParent, WidensTo,
};
pub use status::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatus, UStatusCode};
pub use time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
pub use transport::{
    deliver_copy, deliver_loan, prepare_bidi_route, prepare_rx_route, prepare_tx_route,
    publish_copy, write_at, write_tx_at, CommitRefused, DeliveryError, Exposure, HandoffRefused,
    ReturnRefused, RxCopy, RxPoll, ServiceReport, SettledCommitError, UOwnedTransportCore,
    UTransportCore, UZeroCopyRefSubmit, UZeroCopyRx, UZeroCopyTransportCore, UZeroCopyTx,
};
pub use uri::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
pub use uuid::{
    SafetyIdIssuer, SafetyIdRefusal, SafetySeed74, UuidError, UuidIssuer, UuidV7State, UUID,
};
pub use wire::{
    encode_checked, inspect_checked, layout_admits, write_checked, UNativeWire, USerializedWire,
    USerializedWireInPlace, UpNativeLayout,
};
