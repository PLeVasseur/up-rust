// SPDX-License-Identifier: Apache-2.0
//! Explicit `#![no_std]` capacity profile aliases for headers, frames, tokens,
//! traceparents and loopback buses.
//!
//! `up-core` has no implicit default const capacities: every owned buffer
//! declares its token and traceparent bounds explicitly, either through these
//! named profile families or through explicit const generic arguments.
//!
//! | Profile family | `(TOKEN_CAP, TRACE_CAP)` | Attributes | Frame | Bus |
//! |---|---|---|---|---|
//! | Compact | `(0, 0)` | [`CompactAttributes`] | [`CompactFrame`] | [`CompactBus`] |
//! | Traced | `(0, 55)` | [`TracedAttributes`] | [`TracedFrame`] | [`TracedBus`] |
//! | Narrow | `(256, 128)` | [`NarrowAttributes`] | [`NarrowFrame`] | [`NarrowBus`] |
//! | Ecu | `(512, 128)` | [`EcuAttributes`] | [`EcuFrame`] | [`EcuBus`] / [`EcuEthernetBus`] |
//! | Standard | `(2048, 128)` | [`StandardAttributes`] | [`StandardFrame`] | [`StandardBus`] / [`StandardEthernetBus`] |
//! | LargeToken | `(4096, 128)` | [`LargeTokenAttributes`] | [`LargeTokenFrame`] | [`LargeTokenBus`] |

use crate::attributes::{TokenBuf, TraceParent, UAttributes};
use crate::frame::FrameMeta;
use crate::loopback::Loopback;

/// Compact profile: neither inline token nor traceparent storage (`0` / `0` B).
pub type CompactAttributes = UAttributes<0, 0>;
/// Compact frame metadata (`0` / `0` B).
pub type CompactFrame = FrameMeta<0, 0>;
/// Compact loopback bus (`0` / `0` B). Use `CompactBus<SLOTS, 1500>` for tokenless Ethernet.
pub type CompactBus<const SLOTS: usize, const MTU: usize> = Loopback<SLOTS, MTU, 0, 0>;

/// Traced profile: no inline token, exact version `00` W3C traceparent (`0` / `55` B).
pub type TracedAttributes = UAttributes<0, 55>;
/// Traced frame metadata (`0` / `55` B).
pub type TracedFrame = FrameMeta<0, 55>;
/// Traced loopback bus (`0` / `55` B).
pub type TracedBus<const SLOTS: usize, const MTU: usize> = Loopback<SLOTS, MTU, 0, 55>;
/// Exact version `00` W3C traceparent buffer (`55` B).
pub type TracedTraceParent = TraceParent<55>;

/// Negotiated narrow profile (`256` / `128` B).
pub type NarrowAttributes = UAttributes<256, 128>;
/// Negotiated narrow frame metadata (`256` / `128` B).
pub type NarrowFrame = FrameMeta<256, 128>;
/// Negotiated narrow loopback bus (`256` / `128` B).
pub type NarrowBus<const SLOTS: usize, const MTU: usize> = Loopback<SLOTS, MTU, 256, 128>;
/// Negotiated narrow token buffer (`256` B).
pub type NarrowToken = TokenBuf<256>;

/// ECU profile: compact inline credentials and extended traceparent (`512` / `128` B).
pub type EcuAttributes = UAttributes<512, 128>;
/// ECU frame metadata (`512` / `128` B).
pub type EcuFrame = FrameMeta<512, 128>;
/// ECU loopback bus (`512` / `128` B).
pub type EcuBus<const SLOTS: usize, const MTU: usize> = Loopback<SLOTS, MTU, 512, 128>;
/// ECU token buffer (`512` B).
pub type EcuToken = TokenBuf<512>;
/// ECU traceparent buffer (`128` B).
pub type EcuTraceParent = TraceParent<128>;
/// ECU loopback bus sized for 1500-byte Ethernet payloads (`512` / `128` B).
pub type EcuEthernetBus<const SLOTS: usize> = EcuBus<SLOTS, 1500>;

/// Standard profile: typical signed JWT bearer token and extended traceparent (`2048` / `128` B).
pub type StandardAttributes = UAttributes<2048, 128>;
/// Standard frame metadata (`2048` / `128` B).
pub type StandardFrame = FrameMeta<2048, 128>;
/// Standard loopback bus (`2048` / `128` B).
pub type StandardBus<const SLOTS: usize, const MTU: usize> = Loopback<SLOTS, MTU, 2048, 128>;
/// Standard token buffer (`2048` B).
pub type StandardToken = TokenBuf<2048>;
/// Alias for [`StandardToken`] (`2048` B).
pub type AuthTokenBuf = TokenBuf<2048>;
/// Standard traceparent buffer (`128` B).
pub type StandardTraceParent = TraceParent<128>;
/// Standard loopback bus sized for 1500-byte Ethernet payloads (`2048` / `128` B).
pub type StandardEthernetBus<const SLOTS: usize> = StandardBus<SLOTS, 1500>;

/// Large-token profile: extended credential buffer and traceparent (`4096` / `128` B).
pub type LargeTokenAttributes = UAttributes<4096, 128>;
/// Large-token frame metadata (`4096` / `128` B).
pub type LargeTokenFrame = FrameMeta<4096, 128>;
/// Large-token loopback bus (`4096` / `128` B).
pub type LargeTokenBus<const SLOTS: usize, const MTU: usize> = Loopback<SLOTS, MTU, 4096, 128>;
/// Large token buffer (`4096` B).
pub type LargeToken = TokenBuf<4096>;
