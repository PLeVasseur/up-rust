// SPDX-License-Identifier: Apache-2.0
//! Allocation-free, zero-`core::fmt` bare-metal diagnostic fault codes,
//! saturating counters, `.bss`-native fault rings, and transient observers.
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** local diagnostic & status-classification contract (`UpCoreStatusHex`, `UpCore.Funs`)
//! - **Proof bridge:** extracted panic-free without external axioms (`0` `Option` niches, `0` `%`/`/`)
//! - **Bare-metal ELF probes:** `elf:audit_diag`, `elf:audit_batch_plain`, `elf:audit_batch_noop`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, `.data == 0 B`,
//!   exact `184 B` (`FaultTelemetry<FaultEntry, 8>`) / `192 B` (`CompactFaultTelemetry<16>`) `.bss`.
//!
//! All telemetry structures here have an all-zero [`const EMPTY`](FaultTelemetry::EMPTY)
//! representation (zero `Option` niches -> `0 B` `.data` flash spill), use
//! branch-wrapped ring arithmetic (zero `%` or `/` -> zero software division),
//! and carry structural identifiers only (never token bytes, token lengths,
//! payload bytes, or E2E CRC tags).
//!
//! # Canonical `FaultCode` Domain Registry
//!
//! | Domain | Subsystem |
//! |---|---|
//! | `0x00` | `up-core::status` (bare status / refusal code) |
//! | `0x01`..=`0x08` | `up-core` (`Hex`, `Uuid`, `Uri`, `Endpoint`, `TraceParent`, `Attributes`, `Validation`, `Transport/Loan`) |
//! | `0x09` | `up-binding-core` |
//! | `0x10`..=`0x13` | Wire crates (`E2E`, `Native`, `Protobuf`, `XCDR2`) |
//! | `0x20` | `up-streamer-core` / `up-streamer-static` |
//! | `0x21` | `up-subscription-core` |
//! | `0x30`..=`0x35` | `up-transport-someip-core` |
//! | `0xF0`..=`0xFF` | OEM / application ECU faults |

use crate::status::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatusCode};
use crate::time::MonoMs;

/// Maximum `u32` value as a literal for extraction compatibility.
const U32_MAX: u32 = 4_294_967_295;
/// Maximum ring entries representable with a `u16` index and count.
const RING_CAP_LIMIT: usize = 65_535;

/// Domain `0x00`: bare `up-core::status` codes (`UCode` / `UStatusCode` / `RefusalCode`).
pub const DOMAIN_STATUS: u8 = 0x00;
/// Domain `0x01`: `up-core::hex` ([`crate::hex::HexError`]).
pub const DOMAIN_HEX: u8 = 0x01;
/// Domain `0x02`: `up-core::uuid` ([`crate::uuid::UuidError`], [`crate::uuid::SafetyIdRefusal`]).
pub const DOMAIN_UUID: u8 = 0x02;
/// Domain `0x03`: `up-core::uri` ([`crate::uri::UUriError`]).
pub const DOMAIN_URI: u8 = 0x03;
/// Domain `0x04`: `up-core::attributes` endpoint roles ([`crate::attributes::EndpointError`]).
pub const DOMAIN_ENDPOINT: u8 = 0x04;
/// Domain `0x05`: `up-core::attributes` W3C traceparent ([`crate::attributes::TraceParentError`]).
pub const DOMAIN_TRACE_PARENT: u8 = 0x05;
/// Domain `0x06`: `up-core::attributes` scalar/buffer representation ([`crate::attributes::UAttributesError`], [`crate::attributes::BudgetExceeded`]).
pub const DOMAIN_ATTRIBUTES: u8 = 0x06;
/// Domain `0x07`: `up-core::attributes` send validation & TTL expiry ([`crate::attributes::UAttributesValidationError`]).
pub const DOMAIN_VALIDATION: u8 = 0x07;
/// Domain `0x08`: `up-core` transport and scoped loan errors.
pub const DOMAIN_TRANSPORT: u8 = 0x08;
/// Domain `0x09`: `up-binding-core` platform and custody errors.
pub const DOMAIN_BINDING: u8 = 0x09;
/// Domain `0x10`: `up-wire-e2e` protection and replay errors.
pub const DOMAIN_WIRE_E2E: u8 = 0x10;
/// Domain `0x11`: `up-wire-native` errors.
pub const DOMAIN_WIRE_NATIVE: u8 = 0x11;
/// Domain `0x12`: `up-wire-protobuf-core` errors.
pub const DOMAIN_WIRE_PROTOBUF: u8 = 0x12;
/// Domain `0x13`: `up-wire-xcdrv2` errors.
pub const DOMAIN_WIRE_XCDR2: u8 = 0x13;
/// Domain `0x20`: `up-streamer-core` / `up-streamer-static` errors.
pub const DOMAIN_STREAMER: u8 = 0x20;
/// Domain `0x21`: `up-subscription-core` errors.
pub const DOMAIN_SUBSCRIPTION: u8 = 0x21;
/// Domain `0x30`: `up-transport-someip-core` primary domain (sub-domains `0x30..=0x35`).
pub const DOMAIN_SOMEIP: u8 = 0x30;
/// Domain `0x35`: upper inclusive bound of `up-transport-someip-core` reserved sub-domains.
pub const DOMAIN_SOMEIP_MAX: u8 = 0x35;
/// Domain `0xF0`: lower inclusive bound of OEM / application ECU fault domains (`0xF0..=0xFF`).
pub const DOMAIN_OEM_MIN: u8 = 0xF0;
/// Domain `0xFF`: upper inclusive bound of OEM / application ECU fault domains.
pub const DOMAIN_OEM_MAX: u8 = 0xFF;

/// Reserved `detail` under [`DOMAIN_VALIDATION`] (`0x07`) for TTL expiry (`DeadlineExceeded`).
pub const DETAIL_TTL_EXPIRED: u8 = 0xFF;
/// Reserved `detail` under [`DOMAIN_VALIDATION`] (`0x07`) for [`crate::attributes::SendRefusal`].
pub const DETAIL_SEND_REFUSAL: u8 = 0x80;

/// Saturation mask bit for [`FaultCounters::transient`].
pub const SAT_TRANSIENT: u16 = 0x0001;
/// Saturation mask bit for [`FaultCounters::capacity`].
pub const SAT_CAPACITY: u16 = 0x0002;
/// Saturation mask bit for [`FaultCounters::protocol_violation`].
pub const SAT_PROTOCOL_VIOLATION: u16 = 0x0004;
/// Saturation mask bit for [`FaultCounters::security`].
pub const SAT_SECURITY: u16 = 0x0008;
/// Saturation mask bit for [`FaultCounters::unsupported`].
pub const SAT_UNSUPPORTED: u16 = 0x0010;
/// Saturation mask bit for [`FaultCounters::integrity`].
pub const SAT_INTEGRITY: u16 = 0x0020;
/// Saturation mask bit for [`FaultCounters::exposure_uncertain`].
pub const SAT_EXPOSURE_UNCERTAIN: u16 = 0x0040;
/// Saturation mask bit for [`FaultCounters::ttl_expired`].
pub const SAT_TTL_EXPIRED: u16 = 0x0080;
/// Saturation mask bit for [`FaultCounters::e2e_corrupt`].
pub const SAT_E2E_CORRUPT: u16 = 0x0100;
/// Saturation mask bit for [`FaultCounters::e2e_replay`].
pub const SAT_E2E_REPLAY: u16 = 0x0200;

/// Stable 32-bit diagnostic fault code for AUTOSAR DEM, ISO 14229 UDS DTC
/// freeze frames, CAN diagnostic frames, and lock-free SWO/RTT trace rings
/// (`4 B`, `Copy`, all-zero [`Self::NONE`] sentinel).
///
/// Bit layout (`[domain: u8 | detail: u8 | ucode: u8 | flags: u8]`):
/// - bits `24..=31` (`domain`): subsystem tag from the canonical domain registry.
/// - bits `16..=23` (`detail`): stable `1..=255` variant discriminant (`0` for bare status).
/// - bits `8..=15` (`ucode`): canonical [`UCode`] (`1..=16`), `0xFF` for non-canonical raw `i32`, or `0` for [`Self::NONE`].
/// - bits `0..=7` (`flags`): bit0=retryable, bit1=capacity, bit2=protocol, bit3=security, bit4=integrity, bit5=exposure_uncertain.
#[must_use]
#[derive(Copy, Clone)]
pub struct FaultCode(u32);

impl FaultCode {
    /// Empty-slot sentinel (`0x0000_0000`). Valid faults always carry `ucode != 0`.
    pub const NONE: Self = Self(0);
    /// Wire `ucode` byte used for non-canonical nonzero signed status numbers.
    pub const NON_CANONICAL_UCODE: u8 = 0xFF;

    /// Flag bit 0: transient or backpressure refusal eligible for bounded retry when not exposed.
    pub const FLAG_RETRYABLE: u8 = 0x01;
    /// Flag bit 1: bounded pool, slot, queue, counter, or profile capacity exhausted.
    pub const FLAG_CAPACITY: u8 = 0x02;
    /// Flag bit 2: malformed input, role/grammar violation, or invalid state precondition.
    pub const FLAG_PROTOCOL: u8 = 0x04;
    /// Flag bit 3: authentication or permission refusal.
    pub const FLAG_SECURITY: u8 = 0x08;
    /// Flag bit 4: internal invariant breach, corruption, non-canonical status, or uncertain exposure.
    pub const FLAG_INTEGRITY: u8 = 0x10;
    /// Flag bit 5: a receiver may have seen the frame ([`crate::transport::Exposure::Uncertain`]).
    pub const FLAG_EXPOSURE_UNCERTAIN: u8 = 0x20;

    /// Pack `(domain, detail, ucode, flags)` into a network-stable 32-bit DTC word.
    #[must_use = "the packed fault code is the only result"]
    pub const fn pack(domain: u8, detail: u8, ucode: u8, flags: u8) -> Self {
        Self(
            ((domain as u32) << 24)
                | ((detail as u32) << 16)
                | ((ucode as u32) << 8)
                | (flags as u32),
        )
    }

    /// Construct from a raw packed 32-bit word (for HIL / CAN / RTT decoders).
    #[must_use = "the decoded fault code is the only result"]
    pub const fn from_u32(raw: u32) -> Self {
        Self(raw)
    }

    /// Canonical packed 32-bit word accessor.
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        self.0
    }

    /// True iff this value is the empty-slot sentinel [`Self::NONE`].
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Subsystem domain tag (bits `24..=31`).
    #[must_use]
    pub const fn domain(self) -> u8 {
        (self.0 >> 24) as u8
    }

    /// Stable subsystem-scoped detail discriminant (bits `16..=23`).
    #[must_use]
    pub const fn detail(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    /// Raw `ucode` byte (bits `8..=15`: `1..=16` canonical, `0xFF` non-canonical, `0` empty).
    #[must_use]
    pub const fn ucode_raw(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    /// Packed classification and exposure flags (bits `0..=7`).
    #[must_use]
    pub const fn flags(self) -> u8 {
        (self.0 & 0xFF) as u8
    }

    /// Canonical non-Ok [`UCode`], or `None` for [`Self::NONE`] or a non-canonical raw status.
    #[must_use]
    pub const fn u_code(self) -> Option<UCode> {
        let raw = self.ucode_raw();
        if raw == 0 {
            None
        } else {
            UCode::from_i32(raw as i32)
        }
    }

    /// Actionable [`FaultClass`], or `None` for [`Self::NONE`].
    #[must_use]
    pub const fn fault_class(self) -> Option<FaultClass> {
        if self.is_empty() {
            return None;
        }
        if self.is_integrity_fault() {
            Some(FaultClass::Integrity)
        } else if self.is_capacity() {
            Some(FaultClass::Capacity)
        } else if self.is_retryable() {
            Some(FaultClass::Transient)
        } else if self.is_protocol_violation() {
            Some(FaultClass::ProtocolViolation)
        } else if self.is_security() {
            Some(FaultClass::Security)
        } else {
            Some(FaultClass::Unsupported)
        }
    }

    /// True when the retryable flag (bit 0) is set.
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        (self.0 & (Self::FLAG_RETRYABLE as u32)) != 0
    }

    /// True when the capacity flag (bit 1) is set.
    #[must_use]
    pub const fn is_capacity(self) -> bool {
        (self.0 & (Self::FLAG_CAPACITY as u32)) != 0
    }

    /// True when the protocol-violation flag (bit 2) is set.
    #[must_use]
    pub const fn is_protocol_violation(self) -> bool {
        (self.0 & (Self::FLAG_PROTOCOL as u32)) != 0
    }

    /// True when the security flag (bit 3) is set.
    #[must_use]
    pub const fn is_security(self) -> bool {
        (self.0 & (Self::FLAG_SECURITY as u32)) != 0
    }

    /// True when the integrity-fault flag (bit 4) is set.
    #[must_use]
    pub const fn is_integrity_fault(self) -> bool {
        (self.0 & (Self::FLAG_INTEGRITY as u32)) != 0
    }

    /// True when [`crate::transport::Exposure::Uncertain`] (bit 5) is latched.
    #[must_use]
    pub const fn is_exposure_uncertain(self) -> bool {
        (self.0 & (Self::FLAG_EXPOSURE_UNCERTAIN as u32)) != 0
    }

    /// Pack a bare canonical [`UCode`] under [`DOMAIN_STATUS`] (`UCode::Ok` -> [`Self::NONE`]).
    #[must_use = "the fault code is the only result"]
    pub const fn from_ucode(code: UCode) -> Self {
        match code.fault_class() {
            None => Self::NONE,
            Some(fc) => Self::pack(DOMAIN_STATUS, 0, code.to_i32() as u8, fc.flags()),
        }
    }

    /// Pack a [`RefusalCode`] under [`DOMAIN_STATUS`].
    #[must_use = "the fault code is the only result"]
    pub const fn from_refusal(code: RefusalCode) -> Self {
        Self::from_ucode(code.code())
    }

    /// Pack a [`NonZeroStatusCode`] under [`DOMAIN_STATUS`].
    #[must_use = "the fault code is the only result"]
    pub const fn from_nonzero(code: NonZeroStatusCode) -> Self {
        Self::for_domain_nonzero(DOMAIN_STATUS, 0, code)
    }

    /// Pack a [`UStatusCode`] under [`DOMAIN_STATUS`] (`Ok` -> [`Self::NONE`]).
    #[must_use = "the fault code is the only result"]
    pub const fn from_status_code(code: UStatusCode) -> Self {
        match code.to_nonzero() {
            Some(nonzero) => Self::from_nonzero(nonzero),
            None => Self::NONE,
        }
    }

    /// Pack a `(domain, detail)` fault backed by a canonical [`RefusalCode`].
    #[must_use = "the fault code is the only result"]
    pub const fn for_domain_refusal(domain: u8, detail: u8, refusal: RefusalCode) -> Self {
        let code = refusal.code();
        Self::pack(
            domain,
            detail,
            code.to_i32() as u8,
            refusal.fault_class().flags(),
        )
    }

    /// Pack a `(domain, detail)` fault backed by an open [`NonZeroStatusCode`].
    #[must_use = "the fault code is the only result"]
    pub const fn for_domain_nonzero(domain: u8, detail: u8, code: NonZeroStatusCode) -> Self {
        match code.canonical_code() {
            Some(canonical) => Self::pack(
                domain,
                detail,
                canonical.to_i32() as u8,
                code.fault_class().flags(),
            ),
            None => Self::pack(
                domain,
                detail,
                Self::NON_CANONICAL_UCODE,
                Self::FLAG_INTEGRITY,
            ),
        }
    }

    /// Canonical [`FaultCode`] for TTL expiry (`0x07 / 0xFF / DEADLINE_EXCEEDED`).
    #[must_use = "the TTL expiry fault code"]
    pub const fn ttl_expired() -> Self {
        Self::for_domain_refusal(
            DOMAIN_VALIDATION,
            DETAIL_TTL_EXPIRED,
            RefusalCode::DEADLINE_EXCEEDED,
        )
    }
}

/// True when `code` represents a TTL / deadline expiry event across known domains.
const fn is_ttl_expired_code(code: FaultCode) -> bool {
    let domain = code.domain();
    let detail = code.detail();
    (domain == DOMAIN_VALIDATION && detail == DETAIL_TTL_EXPIRED)
        || (domain == DOMAIN_STREAMER && detail == 0x02)
        || (domain == DOMAIN_SOMEIP && detail == 0x18)
}

/// Saturating ECU fault counters (`48 B`, `Copy`, all-zero `.bss`, `0` padding
/// bytes, fits inside one 64-byte CAN-FD frame).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct FaultCounters {
    /// Ten saturating `u32` fault buckets indexed by `Self::IDX_*` (`40 B`).
    pub counts: [u32; 10],
    /// Most recently recorded [`FaultCode`] (`FaultCode::NONE` before any fault).
    pub last_fault: FaultCode,
    /// Bitmask latching each counter that attempted to increment past `u32::MAX`.
    pub saturated_mask: u16,
    /// Bitwise OR of every observed [`FaultCode::flags`] byte.
    pub sticky_flags: u16,
}

impl FaultCounters {
    /// All-zero counter block for `.bss` static placement (`0 B` `.data`).
    pub const EMPTY: Self = Self::new();

    /// Construct an all-zero counter block.
    #[must_use = "an empty fault counter block"]
    pub const fn new() -> Self {
        Self {
            counts: [0; 10],
            last_fault: FaultCode::NONE,
            saturated_mask: 0,
            sticky_flags: 0,
        }
    }

    /// Map a [`FaultClass`] to its stable bucket index in [`Self::counts`] (`0..=5`).
    #[must_use]
    pub const fn class_bucket(fc: FaultClass) -> usize {
        fc.as_u8().wrapping_sub(1) as usize
    }

    fn bump_bucket(&mut self, idx: usize) {
        if let Some(slot) = self.counts.get_mut(idx) {
            if *slot == U32_MAX {
                self.saturated_mask |= 1u16.wrapping_shl(idx as u32);
            } else {
                *slot = slot.wrapping_add(1);
            }
        }
    }

    /// Record one [`FaultCode`] in O(1) time. Ignores [`FaultCode::NONE`].
    pub fn record(&mut self, code: FaultCode) {
        if code.is_empty() {
            return;
        }
        self.last_fault = code;
        self.sticky_flags |= code.flags() as u16;
        if let Some(fc) = code.fault_class() {
            self.bump_bucket(Self::class_bucket(fc));
        }
        if code.is_exposure_uncertain() {
            self.bump_bucket(6);
        }
        if is_ttl_expired_code(code) {
            self.bump_bucket(7);
        }
        if code.domain() == DOMAIN_WIRE_E2E {
            let det = code.detail();
            if 0x01 <= det && det <= 0x0A {
                self.bump_bucket(8);
            } else if 0x21 <= det && det <= 0x28 {
                self.bump_bucket(9);
            }
        }
    }

    /// True when any counter has saturated at `u32::MAX`.
    #[must_use]
    pub const fn has_saturated(&self) -> bool {
        self.saturated_mask != 0
    }

    /// Zero all counters, sticky flags, and `last_fault` in place.
    pub fn clear(&mut self) {
        self.counts = [0; 10];
        self.last_fault = FaultCode::NONE;
        self.saturated_mask = 0;
        self.sticky_flags = 0;
    }
}

/// Auxiliary timestamp anchor carried by a [`FaultRing<E, N>`]
/// (`()` for full 64-bit [`FaultEntry`] rings, [`MonoMs`] for compact rings).
pub trait RingAnchor: Copy {
    /// All-zero empty anchor for `.bss` static placement.
    const EMPTY: Self;

    /// Update the anchor when recording a fault at `timestamp`.
    fn record_timestamp(&mut self, timestamp: MonoMs);

    /// Reset the anchor to all zeros.
    fn clear_timestamp(&mut self);
}

impl RingAnchor for () {
    const EMPTY: Self = ();

    #[inline]
    fn record_timestamp(&mut self, _timestamp: MonoMs) {}

    #[inline]
    fn clear_timestamp(&mut self) {}
}

impl RingAnchor for MonoMs {
    const EMPTY: Self = MonoMs::from_millis(0);

    #[inline]
    fn record_timestamp(&mut self, timestamp: MonoMs) {
        *self = timestamp;
    }

    #[inline]
    fn clear_timestamp(&mut self) {
        *self = MonoMs::from_millis(0);
    }
}

/// Slot entry representation stored in a generic [`FaultRing<E, N>`].
pub trait FaultRingEntry: Copy {
    /// Per-ring auxiliary anchor (`()` for full 64-bit entries, [`MonoMs`] for compact entries).
    type Anchor: RingAnchor;
    /// All-zero empty entry for `.bss` static placement.
    const EMPTY: Self;

    /// Pack a monotonic timestamp, fault code, and structural source tag into an entry.
    fn encode(timestamp: MonoMs, code: FaultCode, source_tag: u32) -> Self;
}

/// One full chronological entry from [`FaultRing<FaultEntry, N>`] (`16 B`, `Copy`, zero padding).
///
/// `source_tag` carries structural IDs only (route index, data ID, `(svc << 16) | res`) —
/// never token bytes, token lengths, payload bytes, or E2E CRC tags.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct FaultEntry {
    /// Monotonic ECU timestamp.
    pub timestamp: MonoMs,
    /// Packed 4-byte [`FaultCode`].
    pub code: FaultCode,
    /// Structural identifier for the fault origin.
    pub source_tag: u32,
}

impl FaultEntry {
    /// All-zero empty entry for `.bss` static placement.
    pub const EMPTY: Self = Self {
        timestamp: MonoMs::from_millis(0),
        code: FaultCode::NONE,
        source_tag: 0,
    };
}

impl FaultRingEntry for FaultEntry {
    type Anchor = ();
    const EMPTY: Self = Self::EMPTY;

    #[inline]
    fn encode(timestamp: MonoMs, code: FaultCode, source_tag: u32) -> Self {
        Self {
            timestamp,
            code,
            source_tag,
        }
    }
}

/// One compact entry from [`CompactFaultRing<N>`] (`8 B`, `Copy`, low 32-bit monotonic ms).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct CompactFaultEntry {
    /// Low 32 bits of the monotonic ECU timestamp in milliseconds (~49.7-day window).
    pub at_lo_ms: u32,
    /// Packed 4-byte [`FaultCode`].
    pub code: FaultCode,
}

impl CompactFaultEntry {
    /// All-zero empty compact entry for `.bss` static placement.
    pub const EMPTY: Self = Self {
        at_lo_ms: 0,
        code: FaultCode::NONE,
    };
}

impl FaultRingEntry for CompactFaultEntry {
    type Anchor = MonoMs;
    const EMPTY: Self = Self::EMPTY;

    #[inline]
    fn encode(timestamp: MonoMs, code: FaultCode, _source_tag: u32) -> Self {
        Self {
            at_lo_ms: timestamp.as_millis() as u32,
            code,
        }
    }
}

/// Fixed-capacity all-zero `.bss` ring of the last `N` fault entries
/// (`0` `%`/`/` -> zero software division, `0` `Option` niches -> `0 B` `.data`).
///
/// - `FaultRing<FaultEntry, 8>` occupies **`136 B`** exact (`0 B` padding).
/// - [`CompactFaultRing<16>`] (`FaultRing<CompactFaultEntry, 16>`) occupies
///   **`144 B`** exact (including the 64-bit latest [`MonoMs`] anchor).
///
/// Use [`Self::copy_into`] to snapshot entries without duplicating the ring.
///
/// ```compile_fail,E0382
/// use up_core::diag::{FaultEntry, FaultRing};
/// let ring = FaultRing::<FaultEntry, 16>::new();
/// let _pair = (ring, ring);
/// ```
#[must_use]
pub struct FaultRing<E: FaultRingEntry, const N: usize> {
    anchor: E::Anchor,
    entries: [E; N],
    overwritten: u32,
    head: u16,
    len: u16,
}

/// Compact all-zero `.bss` ring storing 32-bit millisecond low words plus a
/// 64-bit latest [`MonoMs`] anchor (`144 B` exact at `N = 16`).
pub type CompactFaultRing<const N: usize> = FaultRing<CompactFaultEntry, N>;

impl<E: FaultRingEntry, const N: usize> FaultRing<E, N> {
    /// All-zero empty ring for `.bss` static placement (`0 B` `.data`).
    pub const EMPTY: Self = Self::new();

    /// Construct an empty all-zero fault ring.
    #[must_use = "an empty fault ring"]
    pub const fn new() -> Self {
        Self {
            anchor: E::Anchor::EMPTY,
            entries: [E::EMPTY; N],
            overwritten: 0,
            head: 0,
            len: 0,
        }
    }

    /// Effective ring capacity (clamped to `65_535`).
    #[must_use]
    pub const fn capacity(&self) -> usize {
        if N > RING_CAP_LIMIT {
            RING_CAP_LIMIT
        } else {
            N
        }
    }

    /// Number of retained fault entries (`<= capacity()`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// True when no fault entries are retained.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Saturating count of older entries overwritten after the ring filled.
    #[must_use]
    pub const fn overwritten(&self) -> u32 {
        self.overwritten
    }

    /// Record one fault in O(1) time with zero division and zero panics.
    /// Ignores [`FaultCode::NONE`] and no-ops when `N == 0`.
    pub fn record(&mut self, timestamp: MonoMs, code: FaultCode, source_tag: u32) {
        if N == 0 || code.is_empty() {
            return;
        }
        let cap = self.capacity();
        let idx = self.head as usize;
        self.anchor.record_timestamp(timestamp);
        if let Some(slot) = self.entries.get_mut(idx) {
            *slot = E::encode(timestamp, code, source_tag);
        }
        let next = idx.wrapping_add(1);
        self.head = if next >= cap { 0 } else { next as u16 };
        if (self.len as usize) < cap {
            self.len = self.len.wrapping_add(1);
        } else {
            self.overwritten = self.overwritten.saturating_add(1);
        }
    }

    /// Oldest-to-newest lookup (`offset == 0` is the oldest retained entry).
    /// Uses branch subtraction (zero `%`).
    #[must_use]
    pub fn entry_from_oldest(&self, offset: usize) -> Option<E> {
        let count = self.len as usize;
        if offset >= count || N == 0 {
            return None;
        }
        let cap = self.capacity();
        let start = if count < cap { 0 } else { self.head as usize };
        let sum = start.wrapping_add(offset);
        let idx = if sum >= cap {
            sum.wrapping_sub(cap)
        } else {
            sum
        };
        match self.entries.get(idx) {
            Some(&entry) => Some(entry),
            None => None,
        }
    }

    /// Newest-to-oldest lookup (`offset == 0` is the most recently recorded entry).
    #[must_use]
    pub fn entry_from_newest(&self, offset: usize) -> Option<E> {
        let count = self.len as usize;
        if offset >= count {
            return None;
        }
        // `offset < count` implies `count >= 1`, so neither subtraction underflows.
        self.entry_from_oldest(count.wrapping_sub(1).wrapping_sub(offset))
    }

    /// Copy retained entries oldest-to-newest into `dst`, returning the count copied.
    #[must_use]
    pub fn copy_into(&self, dst: &mut [E]) -> usize {
        let count = self.len as usize;
        let limit = if count < dst.len() { count } else { dst.len() };
        let mut idx: usize = 0;
        while idx < limit {
            if let Some(entry) = self.entry_from_oldest(idx) {
                if let Some(slot) = dst.get_mut(idx) {
                    *slot = entry;
                }
            }
            // `idx < limit <= usize::MAX`, so this increment cannot wrap.
            idx = idx.wrapping_add(1);
        }
        limit
    }

    /// Clear all retained entries and reset ring indices in place (`O(1)` stack).
    pub fn clear(&mut self) {
        let mut idx: usize = 0;
        while idx < N {
            if let Some(slot) = self.entries.get_mut(idx) {
                *slot = E::EMPTY;
            }
            idx = idx.wrapping_add(1);
        }
        self.anchor.clear_timestamp();
        self.overwritten = 0;
        self.head = 0;
        self.len = 0;
    }
}

impl<const N: usize> CompactFaultRing<N> {
    /// Full 64-bit monotonic timestamp of the most recently recorded fault
    /// (`MonoMs::from_millis(0)` when empty).
    pub const fn last_timestamp(&self) -> MonoMs {
        self.anchor
    }

    /// Record one compact fault without a source tag.
    pub fn record_compact(&mut self, timestamp: MonoMs, code: FaultCode) {
        self.record(timestamp, code, 0);
    }
}

/// Unified ECU diagnostic block combining [`FaultCounters`] (`48 B`) and
/// [`FaultRing<E, N>`].
///
/// - `FaultTelemetry<FaultEntry, 8>` occupies **`184 B`** exact in `.bss` (`0 B` `.data`).
/// - [`CompactFaultTelemetry<16>`] occupies **`192 B`** exact in `.bss` (`0 B` `.data`).
///
/// Snapshot [`Self::counters`] independently of the ring.
///
/// ```compile_fail,E0382
/// use up_core::diag::{FaultEntry, FaultTelemetry};
/// let telemetry = FaultTelemetry::<FaultEntry, 16>::new();
/// let _pair = (telemetry, telemetry);
/// ```
#[must_use]
pub struct FaultTelemetry<E: FaultRingEntry, const N: usize> {
    /// Saturating per-class and special fault counters (`48 B`).
    pub counters: FaultCounters,
    /// Chronological ring of the last `N` fault events.
    pub ring: FaultRing<E, N>,
}

/// Compact ECU diagnostic block (`48 B` [`FaultCounters`] + `144 B`
/// [`CompactFaultRing<16>`] == **`192 B`** exact in `.bss`).
pub type CompactFaultTelemetry<const N: usize> = FaultTelemetry<CompactFaultEntry, N>;

impl<E: FaultRingEntry, const N: usize> FaultTelemetry<E, N> {
    /// All-zero telemetry block for `.bss` static placement (`0 B` `.data`).
    pub const EMPTY: Self = Self::new();

    /// Construct an empty all-zero telemetry block.
    #[must_use = "an empty fault telemetry block"]
    pub const fn new() -> Self {
        Self {
            counters: FaultCounters::EMPTY,
            ring: FaultRing::EMPTY,
        }
    }

    /// Record one fault into both [`Self::counters`] and [`Self::ring`].
    pub fn record(&mut self, timestamp: MonoMs, code: FaultCode, source_tag: u32) {
        if code.is_empty() {
            return;
        }
        self.counters.record(code);
        self.ring.record(timestamp, code, source_tag);
    }

    /// Clear counters and ring entries in place.
    pub fn clear(&mut self) {
        self.counters.clear();
        self.ring.clear();
    }
}

impl<const N: usize> CompactFaultTelemetry<N> {
    /// Record one compact fault into both [`Self::counters`] and [`Self::ring`].
    pub fn record_compact(&mut self, timestamp: MonoMs, code: FaultCode) {
        self.record(timestamp, code, 0);
    }
}

/// Transient call-site fault observer for multi-frame batch loops.
///
/// Borrowed as `&mut O` so LLBC emits zero `drop_glue`, and intentionally free
/// of `core::fmt::Debug` supertraits so `--cfg charon` extracts it cleanly.
pub trait FaultObserver {
    /// Observe one fault at monotonic `timestamp` with structural `source_tag`.
    ///
    /// Callers must pass structural identifiers only (`route_id`, `DataId`,
    /// `(svc << 16) | res`) — never credentials, token lengths, or payload bytes.
    fn on_fault(&mut self, timestamp: MonoMs, code: FaultCode, source_tag: u32);
}

/// Zero-sized no-op [`FaultObserver`] that optimizes away to `+0 B` `.text`.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, Default, PartialEq, Eq, Hash))]
pub struct NoopObserver;

impl FaultObserver for NoopObserver {
    #[inline]
    fn on_fault(&mut self, _timestamp: MonoMs, _code: FaultCode, _source_tag: u32) {}
}

impl FaultObserver for FaultCounters {
    #[inline]
    fn on_fault(&mut self, _timestamp: MonoMs, code: FaultCode, _source_tag: u32) {
        self.record(code);
    }
}

impl<E: FaultRingEntry, const N: usize> FaultObserver for FaultRing<E, N> {
    #[inline]
    fn on_fault(&mut self, timestamp: MonoMs, code: FaultCode, source_tag: u32) {
        self.record(timestamp, code, source_tag);
    }
}

impl<E: FaultRingEntry, const N: usize> FaultObserver for FaultTelemetry<E, N> {
    #[inline]
    fn on_fault(&mut self, timestamp: MonoMs, code: FaultCode, source_tag: u32) {
        self.record(timestamp, code, source_tag);
    }
}

#[cfg(not(charon))]
mod cold {
    use super::{
        CompactFaultEntry, FaultCode, FaultCounters, FaultEntry, FaultRing, FaultRingEntry,
        FaultTelemetry, MonoMs, DETAIL_SEND_REFUSAL, DETAIL_TTL_EXPIRED, DOMAIN_ATTRIBUTES,
        DOMAIN_ENDPOINT, DOMAIN_HEX, DOMAIN_TRACE_PARENT, DOMAIN_TRANSPORT, DOMAIN_URI,
        DOMAIN_UUID, DOMAIN_VALIDATION,
    };
    use core::fmt;
    use core::hash::{Hash, Hasher};

    impl FaultCode {
        /// Little-endian 4-byte wire representation for CAN / RTT binary telemetry.
        #[must_use]
        pub const fn to_le_bytes(self) -> [u8; 4] {
            self.0.to_le_bytes()
        }

        /// Big-endian 4-byte representation (`[domain, detail, ucode, flags]`).
        #[must_use]
        pub const fn to_be_bytes(self) -> [u8; 4] {
            self.0.to_be_bytes()
        }

        /// Reconstruct from 4 little-endian bytes.
        #[must_use = "the decoded fault code is the only result"]
        pub const fn from_le_bytes(bytes: [u8; 4]) -> Self {
            Self(u32::from_le_bytes(bytes))
        }

        /// Reconstruct from 4 big-endian bytes (`[domain, detail, ucode, flags]`).
        #[must_use = "the decoded fault code is the only result"]
        pub const fn from_be_bytes(bytes: [u8; 4]) -> Self {
            Self(u32::from_be_bytes(bytes))
        }

        /// ISO 14229-1 UDS / AUTOSAR DEM split: `(3-byte DTC [domain, detail, ucode], status_flags)`.
        #[must_use]
        pub const fn to_uds_dtc(self) -> ([u8; 3], u8) {
            let [domain, detail, ucode, flags] = self.0.to_be_bytes();
            ([domain, detail, ucode], flags)
        }

        /// Static ASCII label for HIL / SWO / UART logging without `core::fmt`.
        ///
        /// Garbage-collected to `0 B` `.rodata` by `--gc-sections` when uncalled in
        /// stripped bare-metal ELFs.
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            if self.is_empty() {
                return "NONE";
            }
            match (self.domain(), self.detail()) {
                (DOMAIN_HEX, 1) => "hex: invalid hexadecimal digit",
                (DOMAIN_HEX, 2) => "hex: invalid hexadecimal length",
                (DOMAIN_HEX, 3) => "hex: nibble out of range",
                (DOMAIN_HEX, 4) => "hex: output buffer too small",
                (DOMAIN_UUID, 1) => "uuid: invalid UUID length",
                (DOMAIN_UUID, 2) => "uuid: misplaced UUID hyphen",
                (DOMAIN_UUID, 3) => "uuid: invalid UUID digit",
                (DOMAIN_UUID, 4) => "uuid: wrong UUID version",
                (DOMAIN_UUID, 5) => "uuid: wrong UUID variant",
                (DOMAIN_UUID, 6) => "uuid: input out of range",
                (DOMAIN_UUID, 7) => "uuid: stale issuer revision",
                (DOMAIN_UUID, 8) => "uuid: clock moved backwards",
                (DOMAIN_UUID, 9) => "uuid: counter exhausted",
                (DOMAIN_UUID, 10) => "uuid: safety ID issuer period exhausted",
                (DOMAIN_URI, 1) => "uri: input is not valid UTF-8",
                (DOMAIN_URI, 2) => "uri: authority is longer than 128 bytes",
                (DOMAIN_URI, 3) => "uri: authority is not a valid host",
                (DOMAIN_URI, 4) => "uri: address field exceeds its bit width",
                (DOMAIN_URI, 5) => "uri: entity instance identifier is zero",
                (DOMAIN_URI, 6) => "uri: invalid URI syntax",
                (DOMAIN_URI, 7) => "uri: URI text is longer than 160 bytes",
                (DOMAIN_ENDPOINT, 1) => "endpoint: address is not well formed",
                (DOMAIN_ENDPOINT, 2) => "endpoint: address has a wildcard field",
                (DOMAIN_ENDPOINT, 3) => "endpoint: resource is not a topic",
                (DOMAIN_ENDPOINT, 4) => "endpoint: resource is not an RPC method",
                (DOMAIN_ENDPOINT, 5) => "endpoint: resource is not the reply endpoint",
                (DOMAIN_TRACE_PARENT, 1) => "traceparent: needs at least 55 bytes",
                (DOMAIN_TRACE_PARENT, 2) => "traceparent: non-visible ASCII byte",
                (DOMAIN_TRACE_PARENT, 3) => "traceparent: misplaced separator",
                (DOMAIN_TRACE_PARENT, 4) => "traceparent: non-lowercase hex digit",
                (DOMAIN_TRACE_PARENT, 5) => "traceparent: version ff is forbidden",
                (DOMAIN_TRACE_PARENT, 6) => "traceparent: trace ID is all zero",
                (DOMAIN_TRACE_PARENT, 7) => "traceparent: parent ID is all zero",
                (DOMAIN_TRACE_PARENT, 8) => "traceparent: invalid extension",
                (DOMAIN_TRACE_PARENT, 9) => "traceparent: empty extension",
                (DOMAIN_ATTRIBUTES, 1) => "attributes: unknown message type",
                (DOMAIN_ATTRIBUTES, 2) => "attributes: unknown priority",
                (DOMAIN_ATTRIBUTES, 3) => "attributes: encoding exceeds 16 bits",
                (DOMAIN_ATTRIBUTES, 4) => "attributes: token exceeds capacity",
                (DOMAIN_ATTRIBUTES, 5) => "attributes: traceparent exceeds capacity",
                (DOMAIN_ATTRIBUTES, 6) => "attributes: token exceeds profile capacity",
                (DOMAIN_ATTRIBUTES, 7) => "attributes: traceparent exceeds profile capacity",
                (DOMAIN_VALIDATION, DETAIL_TTL_EXPIRED) => "validation: TTL expired",
                (DOMAIN_VALIDATION, DETAIL_SEND_REFUSAL) => "validation: caller send refusal",
                (DOMAIN_VALIDATION, 1..=22) => "validation: invalid message attributes",
                (DOMAIN_TRANSPORT, 0x01) => "transport: commit refused (not exposed)",
                (DOMAIN_TRANSPORT, 0x02) => "transport: commit refused (exposure uncertain)",
                (DOMAIN_TRANSPORT, 0x11) => "loan: slot access failed",
                (DOMAIN_TRANSPORT, 0x12) => "loan: writer failed",
                (DOMAIN_TRANSPORT, 0x13) => "loan: writer overclaimed slot capacity",
                (DOMAIN_TRANSPORT, 0x21) => "loan: poll failed",
                (DOMAIN_TRANSPORT, 0x22) => "loan: receive access failed",
                (DOMAIN_TRANSPORT, 0x23) => "loan: reader failed",
                _ => match self.u_code() {
                    Some(code) => code.as_str(),
                    None => "UNKNOWN_FAULT",
                },
            }
        }
    }

    impl fmt::Debug for FaultCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "FaultCode({:#010X})", self.0)
        }
    }

    impl fmt::Display for FaultCode {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.as_static_str())
        }
    }

    impl PartialEq for FaultCode {
        #[inline]
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Eq for FaultCode {}

    impl Hash for FaultCode {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl FaultCounters {
        /// Number of saturating `u32` counter buckets in [`Self::counts`].
        pub const BUCKET_COUNT: usize = 10;
        /// Bucket index for [`crate::status::FaultClass::Transient`] faults.
        pub const IDX_TRANSIENT: usize = 0;
        /// Bucket index for [`crate::status::FaultClass::Capacity`] faults.
        pub const IDX_CAPACITY: usize = 1;
        /// Bucket index for [`crate::status::FaultClass::ProtocolViolation`] faults.
        pub const IDX_PROTOCOL_VIOLATION: usize = 2;
        /// Bucket index for [`crate::status::FaultClass::Security`] faults.
        pub const IDX_SECURITY: usize = 3;
        /// Bucket index for [`crate::status::FaultClass::Unsupported`] faults.
        pub const IDX_UNSUPPORTED: usize = 4;
        /// Bucket index for [`crate::status::FaultClass::Integrity`] faults.
        pub const IDX_INTEGRITY: usize = 5;
        /// Bucket index for [`crate::transport::Exposure::Uncertain`] faults.
        pub const IDX_EXPOSURE_UNCERTAIN: usize = 6;
        /// Bucket index for TTL expiry faults.
        pub const IDX_TTL_EXPIRED: usize = 7;
        /// Bucket index for E2E corruption/framing faults.
        pub const IDX_E2E_CORRUPT: usize = 8;
        /// Bucket index for E2E replay/window refusals.
        pub const IDX_E2E_REPLAY: usize = 9;

        /// Count of [`crate::status::FaultClass::Transient`] faults.
        #[must_use]
        #[inline]
        pub const fn transient(&self) -> u32 {
            let [v, ..] = self.counts;
            v
        }

        /// Count of [`crate::status::FaultClass::Capacity`] faults.
        #[must_use]
        #[inline]
        pub const fn capacity(&self) -> u32 {
            let [_, v, ..] = self.counts;
            v
        }

        /// Count of [`crate::status::FaultClass::ProtocolViolation`] faults.
        #[must_use]
        #[inline]
        pub const fn protocol_violation(&self) -> u32 {
            let [_, _, v, ..] = self.counts;
            v
        }

        /// Count of [`crate::status::FaultClass::Security`] faults.
        #[must_use]
        #[inline]
        pub const fn security(&self) -> u32 {
            let [_, _, _, v, ..] = self.counts;
            v
        }

        /// Count of [`crate::status::FaultClass::Unsupported`] faults.
        #[must_use]
        #[inline]
        pub const fn unsupported(&self) -> u32 {
            let [_, _, _, _, v, ..] = self.counts;
            v
        }

        /// Count of [`crate::status::FaultClass::Integrity`] faults.
        #[must_use]
        #[inline]
        pub const fn integrity(&self) -> u32 {
            let [_, _, _, _, _, v, ..] = self.counts;
            v
        }

        /// Count of [`crate::transport::Exposure::Uncertain`] faults.
        #[must_use]
        #[inline]
        pub const fn exposure_uncertain(&self) -> u32 {
            let [_, _, _, _, _, _, v, ..] = self.counts;
            v
        }

        /// Count of TTL expiry faults.
        #[must_use]
        #[inline]
        pub const fn ttl_expired(&self) -> u32 {
            let [_, _, _, _, _, _, _, v, ..] = self.counts;
            v
        }

        /// Count of E2E corruption/framing faults.
        #[must_use]
        #[inline]
        pub const fn e2e_corrupt(&self) -> u32 {
            let [_, _, _, _, _, _, _, _, v, _] = self.counts;
            v
        }

        /// Count of E2E replay/window refusals.
        #[must_use]
        #[inline]
        pub const fn e2e_replay(&self) -> u32 {
            let [.., v] = self.counts;
            v
        }

        /// Encode all 48 bytes in canonical little-endian order for CAN-FD / RTT / HIL export.
        #[must_use]
        pub fn to_le_bytes(self) -> [u8; 48] {
            let mut out = [0u8; 48];
            let mut idx: usize = 0;
            while let Some(&val) = self.counts.get(idx) {
                let _ = crate::transport::copy_into(
                    out.as_mut_slice(),
                    idx.wrapping_mul(4),
                    val.to_le_bytes().as_slice(),
                );
                idx = idx.wrapping_add(1);
            }
            let _ = crate::transport::copy_into(
                out.as_mut_slice(),
                40,
                self.last_fault.to_le_bytes().as_slice(),
            );
            let _ = crate::transport::copy_into(
                out.as_mut_slice(),
                44,
                self.saturated_mask.to_le_bytes().as_slice(),
            );
            let _ = crate::transport::copy_into(
                out.as_mut_slice(),
                46,
                self.sticky_flags.to_le_bytes().as_slice(),
            );
            out
        }

        /// Decode a 48-byte little-endian snapshot produced by [`Self::to_le_bytes`].
        #[must_use = "the decoded fault counters"]
        pub fn from_le_bytes(bytes: [u8; 48]) -> Self {
            let mut counts = [0u32; 10];
            let mut idx: usize = 0;
            while let Some(slot) = counts.get_mut(idx) {
                if let Some(val) = crate::platform::read_u32(
                    crate::platform::Endian::Little,
                    bytes.as_slice(),
                    idx.wrapping_mul(4),
                ) {
                    *slot = val;
                }
                idx = idx.wrapping_add(1);
            }
            let last_raw =
                crate::platform::read_u32(crate::platform::Endian::Little, bytes.as_slice(), 40)
                    .unwrap_or(0);
            let saturated_mask =
                crate::platform::read_u16(crate::platform::Endian::Little, bytes.as_slice(), 44)
                    .unwrap_or(0);
            let sticky_flags =
                crate::platform::read_u16(crate::platform::Endian::Little, bytes.as_slice(), 46)
                    .unwrap_or(0);
            Self {
                counts,
                last_fault: FaultCode::from_u32(last_raw),
                saturated_mask,
                sticky_flags,
            }
        }
    }

    impl FaultEntry {
        /// Encode this 16-byte entry in canonical little-endian wire order.
        #[must_use]
        pub const fn to_le_bytes(self) -> [u8; 16] {
            let [t0, t1, t2, t3, t4, t5, t6, t7] = self.timestamp.as_millis().to_le_bytes();
            let [c0, c1, c2, c3] = self.code.to_le_bytes();
            let [s0, s1, s2, s3] = self.source_tag.to_le_bytes();
            [
                t0, t1, t2, t3, t4, t5, t6, t7, c0, c1, c2, c3, s0, s1, s2, s3,
            ]
        }

        /// Decode a 16-byte little-endian entry produced by [`Self::to_le_bytes`].
        #[must_use = "the decoded fault entry"]
        pub const fn from_le_bytes(bytes: [u8; 16]) -> Self {
            let [t0, t1, t2, t3, t4, t5, t6, t7, c0, c1, c2, c3, s0, s1, s2, s3] = bytes;
            Self {
                timestamp: MonoMs::from_millis(u64::from_le_bytes([
                    t0, t1, t2, t3, t4, t5, t6, t7,
                ])),
                code: FaultCode::from_le_bytes([c0, c1, c2, c3]),
                source_tag: u32::from_le_bytes([s0, s1, s2, s3]),
            }
        }
    }

    impl CompactFaultEntry {
        /// Encode this 8-byte entry in canonical little-endian wire order (fits 1 classic CAN 2.0B frame).
        #[must_use]
        pub const fn to_le_bytes(self) -> [u8; 8] {
            let [t0, t1, t2, t3] = self.at_lo_ms.to_le_bytes();
            let [c0, c1, c2, c3] = self.code.to_le_bytes();
            [t0, t1, t2, t3, c0, c1, c2, c3]
        }

        /// Decode an 8-byte little-endian entry produced by [`Self::to_le_bytes`].
        #[must_use = "the decoded compact fault entry"]
        pub const fn from_le_bytes(bytes: [u8; 8]) -> Self {
            let [t0, t1, t2, t3, c0, c1, c2, c3] = bytes;
            Self {
                at_lo_ms: u32::from_le_bytes([t0, t1, t2, t3]),
                code: FaultCode::from_le_bytes([c0, c1, c2, c3]),
            }
        }
    }

    impl Default for FaultCounters {
        #[inline]
        fn default() -> Self {
            Self::EMPTY
        }
    }

    impl<E: FaultRingEntry + fmt::Debug, const N: usize> fmt::Debug for FaultRing<E, N>
    where
        E::Anchor: fmt::Debug,
    {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("FaultRing")
                .field("anchor", &self.anchor)
                .field("entries", &self.entries)
                .field("overwritten", &self.overwritten)
                .field("head", &self.head)
                .field("len", &self.len)
                .finish()
        }
    }

    impl<E: FaultRingEntry + PartialEq, const N: usize> PartialEq for FaultRing<E, N>
    where
        E::Anchor: PartialEq,
    {
        #[inline]
        fn eq(&self, other: &Self) -> bool {
            self.anchor == other.anchor
                && self.entries == other.entries
                && self.overwritten == other.overwritten
                && self.head == other.head
                && self.len == other.len
        }
    }

    impl<E: FaultRingEntry + Eq, const N: usize> Eq for FaultRing<E, N> where E::Anchor: Eq {}

    impl<E: FaultRingEntry, const N: usize> Default for FaultRing<E, N> {
        #[inline]
        fn default() -> Self {
            Self::EMPTY
        }
    }

    impl<E: FaultRingEntry + fmt::Debug, const N: usize> fmt::Debug for FaultTelemetry<E, N>
    where
        E::Anchor: fmt::Debug,
    {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("FaultTelemetry")
                .field("counters", &self.counters)
                .field("ring", &self.ring)
                .finish()
        }
    }

    impl<E: FaultRingEntry + PartialEq, const N: usize> PartialEq for FaultTelemetry<E, N>
    where
        E::Anchor: PartialEq,
    {
        #[inline]
        fn eq(&self, other: &Self) -> bool {
            self.counters == other.counters && self.ring == other.ring
        }
    }

    impl<E: FaultRingEntry + Eq, const N: usize> Eq for FaultTelemetry<E, N> where E::Anchor: Eq {}

    impl<E: FaultRingEntry, const N: usize> Default for FaultTelemetry<E, N> {
        #[inline]
        fn default() -> Self {
            Self::EMPTY
        }
    }
}
