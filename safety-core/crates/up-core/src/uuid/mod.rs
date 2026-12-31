// SPDX-License-Identifier: Apache-2.0
//! Wire-format-agnostic RFC 9562 UUIDs as used by uProtocol
//! (`Spec/Basics/UUID.lean`).
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Basics.UUID`
//! - **Proof bridge:** `UpCoreUuid.Headline`, `UpCoreUuid.Issuer`, `UpCoreUuid.SafetyIssuer`
//! - **Bare-metal ELF probes:** `elf:audit_uuid`, `elf:audit_value_types`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, move-only
//!   monotonic `UuidIssuer` and rollback-safe `SafetyIdIssuer`.
//!
//! A [`UUID`] is 16 bytes in network (big-endian) order. Every 16-byte value
//! is a UUID; [`UUID::is_uprotocol`] decides whether it is a valid uProtocol
//! message identifier (version 7, RFC 9562 variant). [`UuidIssuer`] issues
//! strictly increasing UUIDv7 values from one retained [`UuidV7State`].
//! Neither the issuer nor its state is `Copy` or `Clone`, so issuance state
//! is never forked silently.
//!
//! Text uses [`crate::hex`]. No wire encoding is defined here; codecs live
//! in the wire crates. Outside `--cfg charon`, every type derives `Debug` and
//! [`UUID`] implements `Display` as [`UUID::to_hyphenated`].
//!
//! ```
//! use up_core::uuid::UuidError;
//! use up_core::UUID;
//!
//! let text = "0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f";
//! let id = UUID::parse_uprotocol(text.as_bytes())?;
//! assert_eq!(id.version(), 7);
//! assert_eq!(&id.to_hyphenated(), text.as_bytes());
//! assert_eq!(text.parse::<UUID>(), Ok(id));
//! # Ok::<(), UuidError>(())
//! ```

mod issuer;
mod safety;

pub use crate::time::Entropy62;
pub use issuer::{UuidIssuer, UuidV7State};
pub use safety::{SafetyIdIssuer, SafetyIdRefusal, SafetySeed74};

use crate::diag::{FaultCode, DOMAIN_UUID};
use crate::hex::{decode_byte, decode_u16, decode_u32, encode_byte_lower, HexError};
use crate::status::{RefusalCode, UStatusCode};
use crate::time::{evaluate_expiry, DurationMs, EpochMs, ExpiryStatus, TtlMs};
use core::cmp::Ordering;

/// Exclusive bound of the Unix-millisecond field (48 bits).
const UNIX_MS_LIMIT: u64 = 1 << 48;
/// Largest per-millisecond counter value (12 bits).
const COUNTER_MAX: u16 = 0x0fff;
/// Exclusive bound of the entropy field (62 bits).
const ENTROPY_LIMIT: u64 = 1 << 62;
/// Length of hyphenated text.
const TEXT_LEN: usize = 36;

/// A UUID: 16 bytes in network (big-endian) order.
///
/// Equality and ordering follow the unsigned big-endian 128-bit value
/// ([`UUID::as_u128`]), so UUIDv7 values order by creation time.
#[derive(Copy, Clone)]
#[must_use]
#[expect(
    clippy::upper_case_acronyms,
    reason = "the public type name follows the specification"
)]
pub struct UUID {
    bytes: [u8; 16],
}

/// Why a UUID operation produced no value.
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
#[must_use]
pub enum UuidError {
    /// Hyphenated text is not exactly 36 bytes long.
    InvalidLength,
    /// Hyphenated text lacks a hyphen at offset 8, 13, 18 or 23.
    MisplacedHyphen,
    /// Hyphenated text has a byte that is not a hexadecimal digit.
    InvalidDigit,
    /// The version nibble is not 7.
    WrongVersion,
    /// The variant bits are not the RFC 9562 variant `0b10`.
    WrongVariant,
    /// A sample exceeds its field width, or the issuer's revision cannot advance.
    OutOfRange,
    /// The caller's revision is not the issuer's current revision.
    StaleRevision,
    /// The clock is behind the newest issued millisecond.
    ClockRollback,
    /// The per-millisecond counter is exhausted.
    CounterExhausted,
}

impl UuidError {
    /// Canonical [`RefusalCode`] corresponding to this UUID refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        match self {
            UuidError::InvalidLength
            | UuidError::MisplacedHyphen
            | UuidError::InvalidDigit
            | UuidError::WrongVersion
            | UuidError::WrongVariant => RefusalCode::INVALID_ARGUMENT,
            UuidError::OutOfRange => RefusalCode::OUT_OF_RANGE,
            UuidError::StaleRevision => RefusalCode::ABORTED,
            UuidError::ClockRollback => RefusalCode::FAILED_PRECONDITION,
            UuidError::CounterExhausted => RefusalCode::RESOURCE_EXHAUSTED,
        }
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_UUID`].
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            UuidError::InvalidLength => 1,
            UuidError::MisplacedHyphen => 2,
            UuidError::InvalidDigit => 3,
            UuidError::WrongVersion => 4,
            UuidError::WrongVariant => 5,
            UuidError::OutOfRange => 6,
            UuidError::StaleRevision => 7,
            UuidError::ClockRollback => 8,
            UuidError::CounterExhausted => 9,
        };
        FaultCode::for_domain_refusal(DOMAIN_UUID, detail, self.refusal_code())
    }
}

impl PartialEq for UuidError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (UuidError::InvalidLength, UuidError::InvalidLength)
                | (UuidError::MisplacedHyphen, UuidError::MisplacedHyphen)
                | (UuidError::InvalidDigit, UuidError::InvalidDigit)
                | (UuidError::WrongVersion, UuidError::WrongVersion)
                | (UuidError::WrongVariant, UuidError::WrongVariant)
                | (UuidError::OutOfRange, UuidError::OutOfRange)
                | (UuidError::StaleRevision, UuidError::StaleRevision)
                | (UuidError::ClockRollback, UuidError::ClockRollback)
                | (UuidError::CounterExhausted, UuidError::CounterExhausted)
        )
    }
}

impl Eq for UuidError {}

#[cfg(not(charon))]
mod cold {
    use super::{UuidError, UUID};

    impl From<[u8; 16]> for UUID {
        #[inline]
        fn from(bytes: [u8; 16]) -> Self {
            UUID::from_be_bytes(bytes)
        }
    }

    impl From<UUID> for [u8; 16] {
        #[inline]
        fn from(id: UUID) -> Self {
            id.bytes
        }
    }

    impl From<u128> for UUID {
        #[inline]
        fn from(value: u128) -> Self {
            UUID::from_u128(value)
        }
    }

    impl From<UUID> for u128 {
        #[inline]
        fn from(id: UUID) -> Self {
            id.as_u128()
        }
    }

    impl TryFrom<&[u8]> for UUID {
        type Error = UuidError;

        /// Build a UUID from 16 network-order bytes. For 36-byte ASCII hyphenated
        /// text use [`UUID::parse_hyphenated`].
        fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
            let Ok(raw) = <[u8; 16]>::try_from(bytes) else {
                return Err(UuidError::InvalidLength);
            };
            Ok(UUID::from_be_bytes(raw))
        }
    }

    impl TryFrom<&str> for UUID {
        type Error = UuidError;

        #[inline]
        fn try_from(text: &str) -> Result<Self, Self::Error> {
            UUID::parse_hyphenated(text.as_bytes())
        }
    }

    impl AsRef<[u8; 16]> for UUID {
        #[inline]
        fn as_ref(&self) -> &[u8; 16] {
            self.as_bytes()
        }
    }

    impl AsRef<[u8]> for UUID {
        #[inline]
        fn as_ref(&self) -> &[u8] {
            self.bytes.as_slice()
        }
    }

    impl UuidError {
        /// Static ASCII diagnostic description without `core::fmt`.
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            match self {
                UuidError::InvalidLength => "invalid UUID length",
                UuidError::MisplacedHyphen => "misplaced UUID hyphen",
                UuidError::InvalidDigit => "invalid UUID digit",
                UuidError::WrongVersion => "wrong UUID version",
                UuidError::WrongVariant => "wrong UUID variant",
                UuidError::OutOfRange => "UUID input out of range",
                UuidError::StaleRevision => "stale issuer revision",
                UuidError::ClockRollback => "clock moved backwards",
                UuidError::CounterExhausted => "UUID counter exhausted",
            }
        }
    }

    impl core::fmt::Display for UuidError {
        #[inline]
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str(self.as_static_str())
        }
    }

    impl core::error::Error for UuidError {}
}

/// True iff `text[i]` is a hyphen.
fn hyphen_at(text: &[u8], i: usize) -> bool {
    matches!(text.get(i), Some(&b'-'))
}

/// Decode eight ASCII hexadecimal digits into four bytes without loops.
const fn decode_hex_quad(digits: [u8; 8]) -> Result<[u8; 4], UuidError> {
    let [d0, d1, d2, d3, d4, d5, d6, d7] = digits;
    let Ok(b0) = decode_byte([d0, d1]) else {
        return Err(UuidError::InvalidDigit);
    };
    let Ok(b1) = decode_byte([d2, d3]) else {
        return Err(UuidError::InvalidDigit);
    };
    let Ok(b2) = decode_byte([d4, d5]) else {
        return Err(UuidError::InvalidDigit);
    };
    let Ok(b3) = decode_byte([d6, d7]) else {
        return Err(UuidError::InvalidDigit);
    };
    Ok([b0, b1, b2, b3])
}

impl UUID {
    /// The all-zero nil UUID (`00000000-0000-0000-0000-000000000000`).
    pub const NIL: UUID = UUID { bytes: [0u8; 16] };

    /// The UUID with these 16 bytes in network (big-endian) order.
    #[must_use = "a UUID built from bytes"]
    pub const fn from_be_bytes(bytes: [u8; 16]) -> UUID {
        UUID { bytes }
    }

    /// The UUID with this unsigned big-endian 128-bit value.
    #[must_use = "a UUID built from a 128-bit integer"]
    pub const fn from_u128(value: u128) -> UUID {
        UUID {
            bytes: value.to_be_bytes(),
        }
    }

    /// Borrow the 16 bytes in network (big-endian) order without copying.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.bytes
    }

    /// The 16 bytes in network (big-endian) order.
    #[must_use]
    #[expect(
        clippy::wrong_self_convention,
        reason = "preserve the borrowed UUID API"
    )]
    pub const fn to_be_bytes(&self) -> [u8; 16] {
        self.bytes
    }

    /// The UUID with the given most and least significant 64-bit words.
    ///
    /// ```
    /// use up_core::UUID;
    ///
    /// let id = UUID::from_words(0x0102_0304_0506_0708, 0x090a_0b0c_0d0e_0f10);
    /// assert!(id.to_be_bytes() == [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    /// assert!(id.msb() == 0x0102_0304_0506_0708);
    /// assert!(id.lsb() == 0x090a_0b0c_0d0e_0f10);
    /// ```
    #[must_use = "a UUID built from words"]
    pub const fn from_words(msb: u64, lsb: u64) -> UUID {
        let m = msb.to_be_bytes();
        let l = lsb.to_be_bytes();
        UUID {
            bytes: [
                m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], l[0], l[1], l[2], l[3], l[4], l[5],
                l[6], l[7],
            ],
        }
    }

    /// The most significant 64-bit word (`UUID.msb`).
    #[must_use]
    pub const fn msb(&self) -> u64 {
        let b = &self.bytes;
        u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }

    /// The least significant 64-bit word (`UUID.lsb`).
    #[must_use]
    pub const fn lsb(&self) -> u64 {
        let b = &self.bytes;
        u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]])
    }

    /// The unsigned big-endian 128-bit value, the comparison key (`UUID.key`).
    #[must_use]
    pub const fn as_u128(&self) -> u128 {
        u128::from_be_bytes(self.bytes)
    }

    /// The high 48 bits, Unix milliseconds for a uProtocol ID (`UUID.timestamp`).
    #[must_use]
    pub const fn timestamp_ms(&self) -> u64 {
        self.msb() >> 16
    }

    /// Bits 48 through 51 in network order (`UUID.version`).
    #[must_use]
    pub const fn version(&self) -> u8 {
        ((self.msb() >> 12) & 0x0f) as u8
    }

    /// The leading two bits of the second word (`UUID.variant`).
    #[must_use]
    pub const fn variant(&self) -> u8 {
        (self.lsb() >> 62) as u8
    }

    /// Version 7 with the RFC 9562 variant `0b10`: a uProtocol ID (`UUID.isV7`).
    #[must_use]
    pub const fn is_uprotocol(&self) -> bool {
        self.version() == 7 && self.variant() == 0b10
    }

    /// Creation timestamp in Unix milliseconds if this is a valid uProtocol
    /// UUIDv7, or `None` for non-v7 UUIDs (preventing timestamp fabrication).
    #[must_use]
    pub const fn created_at(&self) -> Option<EpochMs> {
        if self.is_uprotocol() {
            Some(EpochMs::from_millis(self.timestamp_ms()))
        } else {
            None
        }
    }

    /// Fail-closed 3-state TTL evaluation at `now` (`UUID.expired`).
    pub const fn expiry_status_at(&self, ttl: Option<TtlMs>, now: EpochMs) -> ExpiryStatus {
        let raw_ttl = match ttl {
            Some(bound) => bound.as_millis(),
            None => 0,
        };
        evaluate_expiry(Some(*self), raw_ttl, now)
    }

    /// Typed fail-closed expiry predicate at `now` (`UUID.expired`).
    #[must_use]
    pub const fn is_expired_at(&self, ttl: Option<TtlMs>, now: EpochMs) -> bool {
        self.expiry_status_at(ttl, now).is_expired()
    }

    /// Remaining duration until the inclusive deadline at `now`, or `None` if
    /// unbounded or already expired.
    #[must_use]
    pub const fn remaining_ttl_at(&self, ttl: Option<TtlMs>, now: EpochMs) -> Option<DurationMs> {
        self.expiry_status_at(ttl, now).remaining()
    }

    /// Ineligibility for delivery under a positive TTL at `now_ms`
    /// (`UUID.expired`). A zero or absent TTL never expires; a positive TTL on
    /// a non-uProtocol UUID always does, since it carries no creation time.
    ///
    /// ```
    /// use up_core::uuid::UuidError;
    /// use up_core::UUID;
    ///
    /// let text = b"00000000-03e8-7000-8000-000000000000";
    /// let id = UUID::parse_uprotocol(text)?;
    /// assert!(id.timestamp_ms() == 1000);
    /// assert!(!id.is_expired(Some(100), 1100));
    /// assert!(id.is_expired(Some(100), 1101));
    /// assert!(!id.is_expired(None, u64::MAX));
    /// # Ok::<(), UuidError>(())
    /// ```
    #[must_use]
    pub const fn is_expired(&self, ttl_ms: Option<u32>, now_ms: u64) -> bool {
        let duration = match ttl_ms {
            Some(ttl) => ttl as u64,
            None => 0,
        };
        // Cannot wrap: the timestamp is below `2^48`, the duration below `2^32`.
        duration > 0
            && (!self.is_uprotocol() || self.timestamp_ms().wrapping_add(duration) < now_ms)
    }

    /// Read hyphenated RFC 9562 text of any version (`UUID.parse?`): exactly
    /// `8-4-4-4-12` hex digits of either case, no braces, prefixes or spaces.
    ///
    /// # Errors
    ///
    /// [`UuidError::InvalidLength`] unless the text is 36 bytes,
    /// [`UuidError::MisplacedHyphen`] without hyphens at offsets 8, 13, 18 and
    /// 23, and [`UuidError::InvalidDigit`] for any other non-digit byte.
    ///
    /// ```
    /// use up_core::uuid::UuidError;
    /// use up_core::UUID;
    ///
    /// let id = UUID::parse_hyphenated(b"A1A2A3A4-B1B2-C1C2-D1D2-D3D4D5D6D7D8")?;
    /// assert!(&id.to_hyphenated() == b"a1a2a3a4-b1b2-c1c2-d1d2-d3d4d5d6d7d8");
    /// let braced = UUID::parse_hyphenated(b"{a1a2a3a4-b1b2-c1c2-d1d2-d3d4d5d6d7d8}");
    /// assert!(braced == Err(UuidError::InvalidLength));
    /// # Ok::<(), UuidError>(())
    /// ```
    #[must_use = "the parsed UUID, or why the text is invalid"]
    pub fn parse_hyphenated(text: &[u8]) -> Result<UUID, UuidError> {
        if text.len() != TEXT_LEN {
            return Err(UuidError::InvalidLength);
        }
        if !(hyphen_at(text, 8)
            && hyphen_at(text, 13)
            && hyphen_at(text, 18)
            && hyphen_at(text, 23))
        {
            return Err(UuidError::MisplacedHyphen);
        }
        let (Some(a), Some(b), Some(c), Some(d), Some(e_high), Some(e_low)) = (
            text.get(0..8),
            text.get(9..13),
            text.get(14..18),
            text.get(19..23),
            text.get(24..28),
            text.get(28..36),
        ) else {
            return Err(UuidError::InvalidLength);
        };
        let (Ok(a), Ok(b), Ok(c), Ok(d), Ok(e_high), Ok(e_low)) = (
            decode_u32(a),
            decode_u16(b),
            decode_u16(c),
            decode_u16(d),
            decode_u16(e_high),
            decode_u32(e_low),
        ) else {
            return Err(UuidError::InvalidDigit);
        };
        let msb = ((a as u64) << 32) | ((b as u64) << 16) | (c as u64);
        let lsb = ((d as u64) << 48) | ((e_high as u64) << 32) | (e_low as u64);
        Ok(UUID::from_words(msb, lsb))
    }

    /// Read hyphenated text of a uProtocol UUID: [`UUID::parse_hyphenated`],
    /// then [`UUID::is_uprotocol`] (`UUID.parse?` filtered by `UUID.isV7`).
    ///
    /// # Errors
    ///
    /// Every error of [`UUID::parse_hyphenated`], then
    /// [`UuidError::WrongVersion`] unless the version is 7 and
    /// [`UuidError::WrongVariant`] unless the variant is `0b10`.
    ///
    /// ```
    /// use up_core::uuid::UuidError;
    /// use up_core::UUID;
    ///
    /// let v4 = UUID::parse_uprotocol(b"0190e4c3-1a2b-4c3d-8e4f-5a6b7c8d9e0f");
    /// assert!(v4 == Err(UuidError::WrongVersion));
    /// let ncs = UUID::parse_uprotocol(b"0190e4c3-1a2b-7c3d-ce4f-5a6b7c8d9e0f");
    /// assert!(ncs == Err(UuidError::WrongVariant));
    /// ```
    #[must_use = "the parsed UUID, or why the text is invalid"]
    pub fn parse_uprotocol(text: &[u8]) -> Result<UUID, UuidError> {
        let id = match UUID::parse_hyphenated(text) {
            Ok(id) => id,
            Err(e) => return Err(e),
        };
        if id.version() != 7 {
            Err(UuidError::WrongVersion)
        } else if id.variant() != 0b10 {
            Err(UuidError::WrongVariant)
        } else {
            Ok(id)
        }
    }

    /// Read a fixed 36-byte hyphenated RFC 9562 UUID literal without loops,
    /// usable in `const` evaluation (`UUID.parse?`).
    ///
    /// # Errors
    ///
    /// [`UuidError::MisplacedHyphen`] without hyphens at offsets 8, 13, 18 and
    /// 23, and [`UuidError::InvalidDigit`] for any other non-hexadecimal byte.
    ///
    /// ```
    /// use up_core::uuid::UuidError;
    /// use up_core::UUID;
    ///
    /// const ID: Result<UUID, UuidError> =
    ///     UUID::parse_hyphenated_array(b"A1A2A3A4-B1B2-C1C2-D1D2-D3D4D5D6D7D8");
    /// assert!(ID.is_ok());
    /// ```
    #[must_use = "the parsed UUID, or why the literal is invalid"]
    pub const fn parse_hyphenated_array(text: &[u8; 36]) -> Result<UUID, UuidError> {
        let &[a0, a1, a2, a3, a4, a5, a6, a7, h0, b0, b1, b2, b3, h1, c0, c1, c2, c3, h2, d0, d1, d2, d3, h3, e0, e1, e2, e3, e4, e5, e6, e7, e8, e9, e10, e11] =
            text;
        if h0 != b'-' || h1 != b'-' || h2 != b'-' || h3 != b'-' {
            return Err(UuidError::MisplacedHyphen);
        }
        let Ok([u0, u1, u2, u3]) = decode_hex_quad([a0, a1, a2, a3, a4, a5, a6, a7]) else {
            return Err(UuidError::InvalidDigit);
        };
        let Ok([u4, u5, u6, u7]) = decode_hex_quad([b0, b1, b2, b3, c0, c1, c2, c3]) else {
            return Err(UuidError::InvalidDigit);
        };
        let Ok([u8, u9, u10, u11]) = decode_hex_quad([d0, d1, d2, d3, e0, e1, e2, e3]) else {
            return Err(UuidError::InvalidDigit);
        };
        let Ok([u12, u13, u14, u15]) = decode_hex_quad([e4, e5, e6, e7, e8, e9, e10, e11]) else {
            return Err(UuidError::InvalidDigit);
        };
        Ok(UUID::from_be_bytes([
            u0, u1, u2, u3, u4, u5, u6, u7, u8, u9, u10, u11, u12, u13, u14, u15,
        ]))
    }

    /// Read a fixed 36-byte hyphenated uProtocol UUIDv7 literal without loops,
    /// usable in `const` evaluation (`UUID.parse?` filtered by `UUID.isV7`).
    ///
    /// # Errors
    ///
    /// Every error of [`UUID::parse_hyphenated_array`], then
    /// [`UuidError::WrongVersion`] unless the version is 7 and
    /// [`UuidError::WrongVariant`] unless the variant is `0b10`.
    ///
    /// ```
    /// use up_core::uuid::UuidError;
    /// use up_core::UUID;
    ///
    /// const ID: Result<UUID, UuidError> =
    ///     UUID::parse_uprotocol_array(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
    /// assert!(ID.is_ok());
    /// ```
    #[must_use = "the parsed UUID, or why the literal is invalid"]
    pub const fn parse_uprotocol_array(text: &[u8; 36]) -> Result<UUID, UuidError> {
        let id = match UUID::parse_hyphenated_array(text) {
            Ok(id) => id,
            Err(e) => return Err(e),
        };
        if id.version() != 7 {
            Err(UuidError::WrongVersion)
        } else if id.variant() != 0b10 {
            Err(UuidError::WrongVariant)
        } else {
            Ok(id)
        }
    }

    /// Write hyphenated lowercase text into the front of `out` and return `36`.
    /// Leaves `out` unchanged on error.
    ///
    /// # Errors
    ///
    /// [`HexError::OutputTooSmall`] when `out` has fewer than 36 bytes.
    #[must_use = "handle an output buffer shorter than 36 bytes"]
    pub fn encode_hyphenated_into(&self, out: &mut [u8]) -> Result<usize, HexError> {
        if out.len() < TEXT_LEN {
            return Err(HexError::OutputTooSmall);
        }
        let text = self.to_hyphenated();
        if crate::transport::copy_into(out, 0, &text) {
            Ok(TEXT_LEN)
        } else {
            Err(HexError::OutputTooSmall)
        }
    }

    /// Write hyphenated RFC 9562 text with lowercase digits (`UUID.text`).
    ///
    /// The result is ASCII, so `core::str::from_utf8` always accepts it.
    ///
    /// ```
    /// use up_core::UUID;
    ///
    /// let id = UUID::from_words(0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
    /// assert!(&id.to_hyphenated() == b"01234567-89ab-cdef-fedc-ba9876543210");
    /// ```
    #[must_use]
    #[expect(
        clippy::wrong_self_convention,
        reason = "preserve the borrowed UUID API"
    )]
    pub const fn to_hyphenated(&self) -> [u8; 36] {
        let [b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15] = self.bytes;
        let [h0, l0] = encode_byte_lower(b0);
        let [h1, l1] = encode_byte_lower(b1);
        let [h2, l2] = encode_byte_lower(b2);
        let [h3, l3] = encode_byte_lower(b3);
        let [h4, l4] = encode_byte_lower(b4);
        let [h5, l5] = encode_byte_lower(b5);
        let [h6, l6] = encode_byte_lower(b6);
        let [h7, l7] = encode_byte_lower(b7);
        let [h8, l8] = encode_byte_lower(b8);
        let [h9, l9] = encode_byte_lower(b9);
        let [h10, l10] = encode_byte_lower(b10);
        let [h11, l11] = encode_byte_lower(b11);
        let [h12, l12] = encode_byte_lower(b12);
        let [h13, l13] = encode_byte_lower(b13);
        let [h14, l14] = encode_byte_lower(b14);
        let [h15, l15] = encode_byte_lower(b15);
        [
            h0, l0, h1, l1, h2, l2, h3, l3, b'-', h4, l4, h5, l5, b'-', h6, l6, h7, l7, b'-', h8,
            l8, h9, l9, b'-', h10, l10, h11, l11, h12, l12, h13, l13, h14, l14, h15, l15,
        ]
    }
}

impl PartialEq for UUID {
    fn eq(&self, other: &Self) -> bool {
        self.as_u128() == other.as_u128()
    }
}

impl Eq for UUID {}

impl Ord for UUID {
    /// Compare the unsigned big-endian 128-bit values (`UUID.key`).
    fn cmp(&self, other: &Self) -> Ordering {
        let (key, other_key) = (self.as_u128(), other.as_u128());
        if key < other_key {
            Ordering::Less
        } else if key == other_key {
            Ordering::Equal
        } else {
            Ordering::Greater
        }
    }
}

impl PartialOrd for UUID {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl core::str::FromStr for UUID {
    type Err = UuidError;

    /// [`UUID::parse_hyphenated`] on the text's bytes.
    fn from_str(text: &str) -> Result<UUID, UuidError> {
        UUID::parse_hyphenated(text.as_bytes())
    }
}

/// Concise hyphenated hexadecimal debug format (`UUID(xxxxxxxx-...)`).
#[cfg(not(charon))]
impl core::fmt::Debug for UUID {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = self.to_hyphenated();
        match core::str::from_utf8(&text) {
            Ok(text) => {
                f.write_str("UUID(")?;
                f.write_str(text)?;
                f.write_str(")")
            }
            // Unreachable: `to_hyphenated` writes only ASCII.
            Err(_) => Err(core::fmt::Error),
        }
    }
}

/// Hyphenated lowercase text ([`UUID::to_hyphenated`], `UUID.text`).
///
/// Not compiled under `--cfg charon`, so `core::fmt` stays out of the proof
/// model; the text itself is the proved [`UUID::to_hyphenated`].
///
/// ```
/// use core::fmt::Write as _;
/// use up_core::UUID;
///
/// # struct StackBuf { bytes: [u8; 40], len: usize }
/// # impl core::fmt::Write for StackBuf {
/// #     fn write_str(&mut self, s: &str) -> core::fmt::Result {
/// #         let end = self.len + s.len();
/// #         let dst = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
/// #         dst.copy_from_slice(s.as_bytes());
/// #         self.len = end;
/// #         Ok(())
/// #     }
/// # }
/// let id = UUID::from_words(0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
/// let mut buf = StackBuf { bytes: [0; 40], len: 0 };
/// let _ = write!(&mut buf, "{id}");
/// assert_eq!(&buf.bytes[..buf.len], b"01234567-89ab-cdef-fedc-ba9876543210");
/// ```
#[cfg(not(charon))]
impl core::fmt::Display for UUID {
    // `#[inline]`, like the derived `Debug` impls: the adaptor is instantiated in the formatting
    // crate, so the `up-core` object code itself references no `core::fmt` routine.
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = self.to_hyphenated();
        match core::str::from_utf8(&text) {
            Ok(text) => f.write_str(text),
            // Unreachable: `to_hyphenated` writes only ASCII.
            Err(_) => Err(core::fmt::Error),
        }
    }
}
