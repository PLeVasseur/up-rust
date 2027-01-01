// SPDX-License-Identifier: Apache-2.0
//! Zero-cost, Aeneas-erasing clock domains, deadlines, TTLs, and 62-bit UUIDv7
//! entropy (`Spec/Platform/Clock.lean`, `Spec/Platform/Entropy.lean`,
//! `Spec/Safety/Deadlines.lean`).
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Platform.Clock`,
//!   `UPProtocol.Spec.Platform.Entropy`, `UPProtocol.Spec.Safety.Deadlines`
//! - **Proof bridge:** `UpCoreTime`, `UpCoreBootDeadline` (`0` division/modulo,
//!   reducible erasure to `Std.U64` / `Std.U32`)
//! - **Bare-metal ELF probes:** `elf:audit_time_and_issuer`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, compile-time
//!   clock-domain separation (`EpochMs` != `MonoMs` != `BootMs`), fail-closed TTL expiry.
//!
//! Every scalar wrapper is a 1-field tuple struct with a private field so Rust
//! enforces compile-time clock-domain isolation while Charon/Aeneas erases each
//! type to `@[reducible] def ... := Std.U64` / `Std.U32` with `+0 B` stack and
//! `+0 B` ROM overhead.
//!
//! Arithmetic is strictly checked or saturating with zero `/` or `%`
//! operations (zero soft-division helper symbols on 32-bit targets).
//!
//! Swapping wall-clock [`EpochMs`] and monotonic [`MonoMs`] fails to compile:
//!
//! ```compile_fail,E0308
//! use up_core::time::{EpochMs, MonoMs};
//!
//! fn take_mono(_t: MonoMs) {}
//! take_mono(EpochMs::from_millis(1_000));
//! ```
//!
//! ```compile_fail,E0308
//! use up_core::time::{EpochMs, MonoMs};
//!
//! fn take_epoch(_t: EpochMs) {}
//! take_epoch(MonoMs::from_millis(1_000));
//! ```
//!
//! ```compile_fail,E0308
//! use up_core::time::{BootMs, MonoMs};
//!
//! fn take_mono(_t: MonoMs) {}
//! take_mono(BootMs::from_millis(1_000));
//! ```

use crate::uuid::UUID;

/// Exclusive upper bound of a 48-bit UUIDv7 Unix-millisecond timestamp (`2^48`).
const UNIX_MS_LIMIT: u64 = 1 << 48;
/// Exclusive upper bound of a 62-bit UUIDv7 `rand_b` entropy sample (`2^62`).
const ENTROPY62_LIMIT: u64 = 1 << 62;
/// Bitmask preserving the low 62 bits of a 64-bit entropy draw.
const ENTROPY62_MASK: u64 = ENTROPY62_LIMIT - 1;
/// Milliseconds per second.
const MS_PER_SEC_U64: u64 = 1_000;
/// Milliseconds per minute.
const MS_PER_MIN_U64: u64 = 60_000;
/// Milliseconds per second (`u32`).
const MS_PER_SEC_U32: u32 = 1_000;
/// Milliseconds per minute (`u32`).
const MS_PER_MIN_U32: u32 = 60_000;
/// Maximum `u32` value (literal avoids unmodeled `u32::MAX` in Aeneas).
const U32_MAX: u32 = 0xFFFF_FFFF;
/// Maximum `u64` value (literal avoids unmodeled `u64::MAX` in Aeneas).
const U64_MAX: u64 = 0xFFFF_FFFF_FFFF_FFFF;

/// Unix wall-clock timestamp in milliseconds (`ClockDomain::UnixMs`).
///
/// Distinct at compile time from [`MonoMs`] and [`BootMs`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct EpochMs(u64);

impl EpochMs {
    /// Unix epoch origin (`0 ms`, `1970-01-01T00:00:00Z`).
    pub const ZERO: Self = Self(0);

    /// Largest timestamp representable in a 48-bit UUIDv7 (`2^48 - 1`).
    pub const MAX_UUID_V7: Self = Self(UNIX_MS_LIMIT - 1);

    /// Wrap a raw Unix-epoch millisecond count.
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Raw Unix-epoch millisecond count.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// Whether this timestamp fits the 48-bit UUIDv7 timestamp field (`< 2^48`).
    #[must_use]
    pub const fn fits_uuid_v7(self) -> bool {
        self.0 < UNIX_MS_LIMIT
    }

    /// Add `delta`, returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add(self, delta: DurationMs) -> Option<Self> {
        match self.0.checked_add(delta.0) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add `delta`, saturating at `u64::MAX`.
    #[must_use = "use the saturated instant"]
    pub const fn saturating_add(self, delta: DurationMs) -> Self {
        Self(self.0.saturating_add(delta.0))
    }

    /// Add a positive wire [`TtlMs`], returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add_ttl(self, ttl: TtlMs) -> Option<Self> {
        match self.0.checked_add(ttl.0 as u64) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add a positive wire [`TtlMs`], saturating at `u64::MAX`.
    #[must_use = "use the saturated instant"]
    pub const fn saturating_add_ttl(self, ttl: TtlMs) -> Self {
        Self(self.0.saturating_add(ttl.0 as u64))
    }

    /// Subtract `delta`, returning `None` on underflow.
    #[must_use]
    pub const fn checked_sub(self, delta: DurationMs) -> Option<Self> {
        match self.0.checked_sub(delta.0) {
            Some(diff) => Some(Self(diff)),
            None => None,
        }
    }

    /// Subtract `delta`, saturating at [`Self::ZERO`].
    #[must_use = "use the saturated instant"]
    pub const fn saturating_sub(self, delta: DurationMs) -> Self {
        Self(self.0.saturating_sub(delta.0))
    }

    /// Elapsed duration since `earlier`, or `None` if `self < earlier`.
    #[must_use]
    pub const fn checked_duration_since(self, earlier: Self) -> Option<DurationMs> {
        match self.0.checked_sub(earlier.0) {
            Some(diff) => Some(DurationMs(diff)),
            None => None,
        }
    }

    /// Elapsed duration since `earlier`, saturating at [`DurationMs::ZERO`].
    pub const fn saturating_duration_since(self, earlier: Self) -> DurationMs {
        DurationMs(self.0.saturating_sub(earlier.0))
    }

    /// The earlier of two Unix-epoch instants.
    #[must_use = "use the selected instant"]
    pub const fn earlier(self, other: Self) -> Self {
        if self.0 <= other.0 {
            self
        } else {
            other
        }
    }

    /// The later of two Unix-epoch instants (useful for monotonically-clamped
    /// service time per `Clock.lean`).
    #[must_use = "use the selected instant"]
    pub const fn later(self, other: Self) -> Self {
        if self.0 >= other.0 {
            self
        } else {
            other
        }
    }
}

/// Monotonic clock instant in milliseconds (`ClockDomain::MonoMs`, e.g. SysTick
/// or `CLOCK_MONOTONIC`).
///
/// Distinct at compile time from [`EpochMs`] and [`BootMs`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct MonoMs(u64);

impl MonoMs {
    /// Zero monotonic instant.
    pub const ZERO: Self = Self(0);

    /// Wrap a raw monotonic millisecond reading.
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Raw monotonic millisecond reading.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// Add `delta`, returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add(self, delta: DurationMs) -> Option<Self> {
        match self.0.checked_add(delta.0) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add `delta`, saturating at `u64::MAX`.
    #[must_use = "use the saturated instant"]
    pub const fn saturating_add(self, delta: DurationMs) -> Self {
        Self(self.0.saturating_add(delta.0))
    }

    /// Add a positive [`TtlMs`], returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add_ttl(self, ttl: TtlMs) -> Option<Self> {
        match self.0.checked_add(ttl.0 as u64) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add a positive [`TtlMs`], saturating at `u64::MAX`.
    #[must_use = "use the saturated instant"]
    pub const fn saturating_add_ttl(self, ttl: TtlMs) -> Self {
        Self(self.0.saturating_add(ttl.0 as u64))
    }

    /// Subtract `delta`, returning `None` on underflow.
    #[must_use]
    pub const fn checked_sub(self, delta: DurationMs) -> Option<Self> {
        match self.0.checked_sub(delta.0) {
            Some(diff) => Some(Self(diff)),
            None => None,
        }
    }

    /// Subtract `delta`, saturating at [`Self::ZERO`].
    #[must_use = "use the saturated instant"]
    pub const fn saturating_sub(self, delta: DurationMs) -> Self {
        Self(self.0.saturating_sub(delta.0))
    }

    /// Elapsed duration since `earlier`, or `None` if `self < earlier`.
    #[must_use]
    pub const fn checked_duration_since(self, earlier: Self) -> Option<DurationMs> {
        match self.0.checked_sub(earlier.0) {
            Some(diff) => Some(DurationMs(diff)),
            None => None,
        }
    }

    /// Elapsed duration since `earlier`, saturating at [`DurationMs::ZERO`].
    pub const fn saturating_duration_since(self, earlier: Self) -> DurationMs {
        DurationMs(self.0.saturating_sub(earlier.0))
    }

    /// The earlier of two monotonic instants.
    #[must_use = "use the selected instant"]
    pub const fn earlier(self, other: Self) -> Self {
        if self.0 <= other.0 {
            self
        } else {
            other
        }
    }

    /// The later of two monotonic instants.
    #[must_use = "use the selected instant"]
    pub const fn later(self, other: Self) -> Self {
        if self.0 >= other.0 {
            self
        } else {
            other
        }
    }
}

/// Suspend-inclusive boot clock instant in milliseconds (`ClockDomain::BootMs`,
/// `CLOCK_BOOTTIME` / `Spec/Safety/Deadlines.lean`).
///
/// Distinct at compile time from [`EpochMs`] and [`MonoMs`].
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct BootMs(u64);

impl BootMs {
    /// Zero boot-clock instant.
    pub const ZERO: Self = Self(0);

    /// Wrap a raw boot-clock millisecond reading.
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Raw boot-clock millisecond reading.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// Add `delta`, returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add(self, delta: DurationMs) -> Option<Self> {
        match self.0.checked_add(delta.0) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add `delta`, saturating at `u64::MAX`.
    #[must_use = "use the saturated instant"]
    pub const fn saturating_add(self, delta: DurationMs) -> Self {
        Self(self.0.saturating_add(delta.0))
    }

    /// Add a positive [`TtlMs`], returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add_ttl(self, ttl: TtlMs) -> Option<Self> {
        match self.0.checked_add(ttl.0 as u64) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add a positive [`TtlMs`], saturating at `u64::MAX`.
    #[must_use = "use the saturated instant"]
    pub const fn saturating_add_ttl(self, ttl: TtlMs) -> Self {
        Self(self.0.saturating_add(ttl.0 as u64))
    }

    /// Subtract `delta`, returning `None` on underflow.
    #[must_use]
    pub const fn checked_sub(self, delta: DurationMs) -> Option<Self> {
        match self.0.checked_sub(delta.0) {
            Some(diff) => Some(Self(diff)),
            None => None,
        }
    }

    /// Subtract `delta`, saturating at [`Self::ZERO`].
    #[must_use = "use the saturated instant"]
    pub const fn saturating_sub(self, delta: DurationMs) -> Self {
        Self(self.0.saturating_sub(delta.0))
    }

    /// Elapsed duration since `earlier`, or `None` if `self < earlier`.
    #[must_use]
    pub const fn checked_duration_since(self, earlier: Self) -> Option<DurationMs> {
        match self.0.checked_sub(earlier.0) {
            Some(diff) => Some(DurationMs(diff)),
            None => None,
        }
    }

    /// Elapsed duration since `earlier`, saturating at [`DurationMs::ZERO`].
    pub const fn saturating_duration_since(self, earlier: Self) -> DurationMs {
        DurationMs(self.0.saturating_sub(earlier.0))
    }

    /// The earlier of two boot-clock instants.
    #[must_use = "use the selected instant"]
    pub const fn earlier(self, other: Self) -> Self {
        if self.0 <= other.0 {
            self
        } else {
            other
        }
    }

    /// The later of two boot-clock instants.
    #[must_use = "use the selected instant"]
    pub const fn later(self, other: Self) -> Self {
        if self.0 >= other.0 {
            self
        } else {
            other
        }
    }
}

/// Non-negative relative duration in milliseconds.
///
/// Constructors use exact multiplication only (zero `/` or `%`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct DurationMs(u64);

impl DurationMs {
    /// Zero milliseconds.
    pub const ZERO: Self = Self(0);

    /// One millisecond.
    pub const ONE_MS: Self = Self(1);

    /// Duration of `millis` milliseconds.
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Duration of `secs` whole seconds (`secs * 1_000`; cannot overflow `u64`).
    pub const fn from_secs(secs: u32) -> Self {
        // Cannot wrap: `u32::MAX * 1_000 < 2^42 < u64::MAX`.
        Self((secs as u64).wrapping_mul(MS_PER_SEC_U64))
    }

    /// Duration of `mins` whole minutes (`mins * 60_000`; cannot overflow `u64`).
    pub const fn from_mins(mins: u32) -> Self {
        // Cannot wrap: `u32::MAX * 60_000 < 2^48 < u64::MAX`.
        Self((mins as u64).wrapping_mul(MS_PER_MIN_U64))
    }

    /// Widen a validated positive wire [`TtlMs`] to a [`DurationMs`].
    pub const fn from_ttl(ttl: TtlMs) -> Self {
        Self(ttl.0 as u64)
    }

    /// Raw millisecond count.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// Whether this duration is zero milliseconds.
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Add two durations, returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.0.checked_add(rhs.0) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Add two durations, saturating at `u64::MAX`.
    #[must_use = "use the saturated duration"]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// Subtract `rhs`, returning `None` on underflow.
    #[must_use]
    pub const fn checked_sub(self, rhs: Self) -> Option<Self> {
        match self.0.checked_sub(rhs.0) {
            Some(diff) => Some(Self(diff)),
            None => None,
        }
    }

    /// Subtract `rhs`, saturating at [`Self::ZERO`].
    #[must_use = "use the saturated duration"]
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    /// Multiply by `factor`, returning `None` on `u64` overflow.
    #[must_use]
    pub const fn checked_mul(self, factor: u32) -> Option<Self> {
        match self.0.checked_mul(factor as u64) {
            Some(prod) => Some(Self(prod)),
            None => None,
        }
    }

    /// Multiply by `factor`, saturating at `u64::MAX`.
    #[must_use = "use the saturated duration"]
    pub const fn saturating_mul(self, factor: u32) -> Self {
        match self.0.checked_mul(factor as u64) {
            Some(prod) => Self(prod),
            None => Self(U64_MAX),
        }
    }

    /// Shorter of two optional wake durations (useful for folding tickless sleep
    /// waits from independent clock domains).
    #[must_use]
    pub const fn earliest(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        match (first, second) {
            (Some(a), Some(b)) => {
                if a.0 <= b.0 {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Validated positive 32-bit wire time-to-live in milliseconds (`1..=u32::MAX`).
///
/// Zero is unrepresentable, so `Option<TtlMs>` maps a wire `0` cleanly to
/// `None` without relying on `NonZeroU32` (keeping Aeneas extraction reducible
/// to `Std.U32`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct TtlMs(u32);

impl TtlMs {
    /// 100 milliseconds.
    pub const MS_100: Self = Self(100);
    /// 500 milliseconds.
    pub const MS_500: Self = Self(500);
    /// 1 second (`1_000 ms`).
    pub const SEC_1: Self = Self(1_000);
    /// 5 seconds (`5_000 ms`).
    pub const SEC_5: Self = Self(5_000);
    /// 30 seconds (`30_000 ms`).
    pub const SEC_30: Self = Self(30_000);
    /// 5 minutes (`300_000 ms`).
    pub const MIN_5: Self = Self(300_000);
    /// Maximum representable wire TTL (`u32::MAX` ms).
    pub const MAX: Self = Self(U32_MAX);

    /// Construct a positive TTL, returning `None` when `millis == 0`.
    #[must_use]
    pub const fn new(millis: u32) -> Option<Self> {
        if millis == 0 {
            None
        } else {
            Some(Self(millis))
        }
    }

    /// Construct a positive TTL from whole seconds, returning `None` if `secs`
    /// is zero or `secs * 1_000` overflows `u32`.
    #[must_use]
    pub const fn from_secs(secs: u32) -> Option<Self> {
        if secs == 0 {
            return None;
        }
        match secs.checked_mul(MS_PER_SEC_U32) {
            Some(millis) => Some(Self(millis)),
            None => None,
        }
    }

    /// Construct a positive TTL from whole minutes, returning `None` if `mins`
    /// is zero or `mins * 60_000` overflows `u32`.
    #[must_use]
    pub const fn from_mins(mins: u32) -> Option<Self> {
        if mins == 0 {
            return None;
        }
        match mins.checked_mul(MS_PER_MIN_U32) {
            Some(millis) => Some(Self(millis)),
            None => None,
        }
    }

    /// Positive wire millisecond count (`>= 1`).
    #[must_use]
    pub const fn as_millis(self) -> u32 {
        self.0
    }

    /// Widen this TTL to a [`DurationMs`].
    pub const fn to_duration(self) -> DurationMs {
        DurationMs(self.0 as u64)
    }
}

/// Monotonic deadline cutoff in milliseconds.
///
/// Separates **inclusive expiry** ([`Self::is_expired_at`], `now > cutoff`,
/// wake at `cutoff + 1 ms`) from **timer-due** ([`Self::is_reached_at`],
/// `now >= cutoff`, wake at `cutoff`).
///
/// ```compile_fail,E0308
/// use up_core::time::{EpochMs, MonoDeadline, MonoMs};
///
/// let dl = MonoDeadline::at_instant(MonoMs::from_millis(500));
/// let _ = dl.is_expired_at(EpochMs::from_millis(500));
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct MonoDeadline(MonoMs);

impl MonoDeadline {
    /// Deadline at the exact monotonic instant `cutoff`.
    pub const fn at_instant(cutoff: MonoMs) -> Self {
        Self(cutoff)
    }

    /// Deadline `delay` after `start`, or `None` on `u64` overflow.
    #[must_use]
    pub const fn after(start: MonoMs, delay: DurationMs) -> Option<Self> {
        match start.checked_add(delay) {
            Some(cutoff) => Some(Self(cutoff)),
            None => None,
        }
    }

    /// Deadline `delay` after `start`, saturating at `u64::MAX`.
    pub const fn after_saturating(start: MonoMs, delay: DurationMs) -> Self {
        Self(start.saturating_add(delay))
    }

    /// The underlying monotonic cutoff instant.
    pub const fn cutoff(self) -> MonoMs {
        self.0
    }

    /// Inclusive expiry check: `true` iff `now > cutoff` (`now == cutoff` is
    /// still live with `0 ms` remaining).
    #[must_use]
    pub const fn is_expired_at(self, now: MonoMs) -> bool {
        now.0 > (self.0).0
    }

    /// Exclusive / timer-due check: `true` iff `now >= cutoff`.
    #[must_use]
    pub const fn is_reached_at(self, now: MonoMs) -> bool {
        now.0 >= (self.0).0
    }

    /// Remaining duration until `cutoff` (saturating at `0 ms`).
    pub const fn remaining_at(self, now: MonoMs) -> DurationMs {
        DurationMs((self.0).0.saturating_sub(now.0))
    }

    /// First instant at which [`Self::is_expired_at`] becomes `true`
    /// (`cutoff + 1 ms`, saturating at `u64::MAX`).
    pub const fn wake_at_expiry(self) -> MonoMs {
        MonoMs((self.0).0.saturating_add(1))
    }

    /// Remaining duration until inclusive expiry (`(cutoff + 1 ms) - now`,
    /// saturating at `0 ms`).
    pub const fn remaining_until_wake(self, now: MonoMs) -> DurationMs {
        DurationMs((self.0).0.saturating_add(1).saturating_sub(now.0))
    }

    /// Earlier of two optional monotonic deadlines.
    #[must_use]
    pub const fn earliest(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        match (first, second) {
            (Some(a), Some(b)) => {
                if (a.0).0 <= (b.0).0 {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Wall-clock deadline cutoff in Unix milliseconds.
///
/// Separates **inclusive expiry** ([`Self::is_expired_at`], `now > cutoff`,
/// matching `UUID.expired`) from **timer-due** ([`Self::is_reached_at`],
/// `now >= cutoff`).
///
/// ```compile_fail,E0308
/// use up_core::time::{EpochDeadline, EpochMs, MonoMs};
///
/// let dl = EpochDeadline::at_instant(EpochMs::from_millis(500));
/// let _ = dl.is_expired_at(MonoMs::from_millis(500));
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct EpochDeadline(EpochMs);

impl EpochDeadline {
    /// Deadline at the exact Unix-epoch instant `cutoff`.
    pub const fn at_instant(cutoff: EpochMs) -> Self {
        Self(cutoff)
    }

    /// Deadline `delay` after `start`, or `None` on `u64` overflow.
    #[must_use]
    pub const fn after(start: EpochMs, delay: DurationMs) -> Option<Self> {
        match start.checked_add(delay) {
            Some(cutoff) => Some(Self(cutoff)),
            None => None,
        }
    }

    /// Deadline `delay` after `start`, saturating at `u64::MAX`.
    pub const fn after_saturating(start: EpochMs, delay: DurationMs) -> Self {
        Self(start.saturating_add(delay))
    }

    /// Deadline `ttl` after `start`, or `None` on `u64` overflow.
    #[must_use]
    pub const fn after_ttl(start: EpochMs, ttl: TtlMs) -> Option<Self> {
        match start.checked_add_ttl(ttl) {
            Some(cutoff) => Some(Self(cutoff)),
            None => None,
        }
    }

    /// The underlying Unix-epoch cutoff instant.
    pub const fn cutoff(self) -> EpochMs {
        self.0
    }

    /// Inclusive expiry check: `true` iff `now > cutoff` (`now == cutoff` is
    /// still live with `0 ms` remaining).
    #[must_use]
    pub const fn is_expired_at(self, now: EpochMs) -> bool {
        now.0 > (self.0).0
    }

    /// Exclusive / timer-due check: `true` iff `now >= cutoff`.
    #[must_use]
    pub const fn is_reached_at(self, now: EpochMs) -> bool {
        now.0 >= (self.0).0
    }

    /// Remaining duration until `cutoff` (saturating at `0 ms`).
    pub const fn remaining_at(self, now: EpochMs) -> DurationMs {
        DurationMs((self.0).0.saturating_sub(now.0))
    }

    /// First instant at which [`Self::is_expired_at`] becomes `true`
    /// (`cutoff + 1 ms`, saturating at `u64::MAX`).
    pub const fn wake_at_expiry(self) -> EpochMs {
        EpochMs((self.0).0.saturating_add(1))
    }

    /// Remaining duration until inclusive expiry (`(cutoff + 1 ms) - now`,
    /// saturating at `0 ms`).
    pub const fn remaining_until_wake(self, now: EpochMs) -> DurationMs {
        DurationMs((self.0).0.saturating_add(1).saturating_sub(now.0))
    }

    /// Earlier of two optional wall-clock deadlines.
    #[must_use]
    pub const fn earliest(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        match (first, second) {
            (Some(a), Some(b)) => {
                if (a.0).0 <= (b.0).0 {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Suspend-inclusive boot-clock deadline cutoff in milliseconds
/// (`CLOCK_BOOTTIME` / `UPProtocol.Platform.BootDeadline`).
///
/// Separates **inclusive expiry** ([`Self::is_expired_at`], `now > cutoff`,
/// wake at `cutoff + 1 ms`) from **timer-due** ([`Self::is_reached_at`],
/// `now >= cutoff`, wake at `cutoff`).
///
/// ```compile_fail,E0308
/// use up_core::time::{BootDeadline, BootMs, MonoMs};
///
/// let dl = BootDeadline::at_instant(BootMs::from_millis(500));
/// let _ = dl.is_expired_at(MonoMs::from_millis(500));
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct BootDeadline(BootMs);

impl BootDeadline {
    /// Deadline at the exact boot-clock instant `cutoff`.
    pub const fn at_instant(cutoff: BootMs) -> Self {
        Self(cutoff)
    }

    /// Deadline `delay` after `start`, or `None` on `u64` overflow.
    #[must_use]
    pub const fn after(start: BootMs, delay: DurationMs) -> Option<Self> {
        match start.checked_add(delay) {
            Some(cutoff) => Some(Self(cutoff)),
            None => None,
        }
    }

    /// Deadline `delay` after `start`, saturating at `u64::MAX`.
    pub const fn after_saturating(start: BootMs, delay: DurationMs) -> Self {
        Self(start.saturating_add(delay))
    }

    /// Deadline `ttl` after `start`, or `None` on `u64` overflow.
    #[must_use]
    pub const fn after_ttl(start: BootMs, ttl: TtlMs) -> Option<Self> {
        match start.checked_add_ttl(ttl) {
            Some(cutoff) => Some(Self(cutoff)),
            None => None,
        }
    }

    /// Anchor a positive wire TTL onto suspend-inclusive boot time
    /// (`UPProtocol.Platform.anchor` in `Spec/Safety/Deadlines.lean`).
    ///
    /// Rejects non-positive `ttl`, `created >= 2^48`, future-skewed messages
    /// (`created > wall_now + max_future_skew`), already-expired messages
    /// (`wall_now > created + ttl`), and `u64` overflow. Clock skew cannot
    /// enlarge the anchored budget beyond `ttl`.
    #[must_use]
    pub const fn anchor_wire_ttl(
        created: EpochMs,
        ttl: TtlMs,
        wall_now: EpochMs,
        boot_now: BootMs,
        max_future_skew: DurationMs,
    ) -> Option<Self> {
        if ttl.0 == 0 || created.0 >= UNIX_MS_LIMIT {
            return None;
        }
        let ttl_u64 = ttl.0 as u64;
        let end_time = match created.0.checked_add(ttl_u64) {
            Some(v) => v,
            None => return None,
        };
        if created.0 > wall_now.0.saturating_add(max_future_skew.0) || wall_now.0 > end_time {
            return None;
        }
        let remaining = match end_time.checked_sub(wall_now.0) {
            Some(r) => r,
            None => return None,
        };
        let budget = if remaining < ttl_u64 {
            remaining
        } else {
            ttl_u64
        };
        match boot_now.0.checked_add(budget) {
            Some(cutoff) => Some(Self(BootMs(cutoff))),
            None => None,
        }
    }

    /// The underlying boot-clock cutoff instant.
    pub const fn cutoff(self) -> BootMs {
        self.0
    }

    /// Inclusive expiry check: `true` iff `now > cutoff` (`now == cutoff` is
    /// still live with `0 ms` remaining).
    #[must_use]
    pub const fn is_expired_at(self, now: BootMs) -> bool {
        now.0 > (self.0).0
    }

    /// Exclusive / timer-due check: `true` iff `now >= cutoff`.
    #[must_use]
    pub const fn is_reached_at(self, now: BootMs) -> bool {
        now.0 >= (self.0).0
    }

    /// Remaining duration until `cutoff` (saturating at `0 ms`).
    pub const fn remaining_at(self, now: BootMs) -> DurationMs {
        DurationMs((self.0).0.saturating_sub(now.0))
    }

    /// Remaining whole milliseconds until `cutoff` (saturating at `0`).
    #[must_use]
    pub const fn remaining_ms(self, now: BootMs) -> u64 {
        (self.0).0.saturating_sub(now.0)
    }

    /// First instant at which [`Self::is_expired_at`] becomes `true`
    /// (`cutoff + 1 ms`, saturating at `u64::MAX`).
    pub const fn wake_at_expiry(self) -> BootMs {
        BootMs((self.0).0.saturating_add(1))
    }

    /// Remaining duration until inclusive expiry (`(cutoff + 1 ms) - now`,
    /// saturating at `0 ms`).
    pub const fn remaining_until_wake(self, now: BootMs) -> DurationMs {
        DurationMs((self.0).0.saturating_add(1).saturating_sub(now.0))
    }

    /// Earlier of two optional boot-clock deadlines.
    #[must_use]
    pub const fn earliest(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        match (first, second) {
            (Some(a), Some(b)) => {
                if (a.0).0 <= (b.0).0 {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Validated 62-bit entropy sample (`< 2^62`) for `Basics` UUIDv7 issuance
/// (`UPProtocol.Platform.EntropyUse.basicsV7`).
///
/// Distinct at compile time from [`EpochMs`], preventing timestamp/entropy
/// argument swaps.
///
/// ```compile_fail,E0308
/// use up_core::time::{Entropy62, EpochMs};
///
/// fn take_epoch(_t: EpochMs) {}
/// take_epoch(Entropy62::from_u64_masked(42));
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct Entropy62(u64);

impl Entropy62 {
    /// Largest valid 62-bit sample (`2^62 - 1`).
    pub const MAX: Self = Self(ENTROPY62_MASK);

    /// Accept `raw` iff `raw < 2^62`, without masking (`Entropy.draw?`).
    #[must_use]
    pub const fn try_new(raw: u64) -> Option<Self> {
        if raw < ENTROPY62_LIMIT {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// Mask a 64-bit hardware TRNG draw down to its low 62 bits (`raw & (2^62 - 1)`).
    pub const fn from_u64_masked(raw: u64) -> Self {
        Self(raw & ENTROPY62_MASK)
    }

    /// Convert an 8-byte big-endian entropy draw by taking `be_u64 % 2^62`
    /// (`Entropy.fromBytes .basicsV7`).
    pub const fn from_be_bytes(bytes: [u8; 8]) -> Self {
        Self(u64::from_be_bytes(bytes) & ENTROPY62_MASK)
    }

    /// The validated 62-bit entropy value (`< 2^62`).
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

/// Fail-closed 3-state TTL evaluation result (`UUID.expired`).
///
/// Separates unbounded messages (`ttl == 0`) from live messages with a finite
/// inclusive deadline (`now <= deadline`, where `remaining` may be `0 ms` at
/// equality) and expired/untimestamped messages (`now > deadline`, or
/// `ttl > 0` without a valid UUIDv7).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum ExpiryStatus {
    /// No positive TTL is set (`ttl == 0`); the message never expires.
    Unbounded,
    /// A positive TTL is set and `now <= deadline` (`remaining` may be `0 ms`
    /// when `now == deadline`).
    Live {
        /// Inclusive wall-clock deadline (`created + ttl`).
        deadline: EpochDeadline,
        /// Remaining duration until `deadline` (`0 ms` when `now == deadline`).
        remaining: DurationMs,
    },
    /// Ineligible for delivery: `now > deadline`, or a positive TTL with a
    /// missing or non-UUIDv7 identifier (fail-closed).
    Expired,
}

impl ExpiryStatus {
    /// Whether delivery is refused as expired (fail-closed).
    #[must_use]
    pub const fn is_expired(self) -> bool {
        matches!(self, Self::Expired)
    }

    /// Whether the message has a finite, non-expired TTL.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live { .. })
    }

    /// Whether no positive TTL is set (`ttl == 0`).
    #[must_use]
    pub const fn is_unbounded(self) -> bool {
        matches!(self, Self::Unbounded)
    }

    /// Remaining duration until the inclusive deadline when [`Self::Live`],
    /// or `None` when [`Self::Unbounded`] or [`Self::Expired`].
    #[must_use]
    pub const fn remaining(self) -> Option<DurationMs> {
        match self {
            Self::Live { remaining, .. } => Some(remaining),
            Self::Unbounded | Self::Expired => None,
        }
    }

    /// Inclusive deadline when [`Self::Live`], or `None` otherwise.
    #[must_use]
    pub const fn deadline(self) -> Option<EpochDeadline> {
        match self {
            Self::Live { deadline, .. } => Some(deadline),
            Self::Unbounded | Self::Expired => None,
        }
    }

    /// First wall-clock instant at which a [`Self::Live`] message becomes
    /// expired (`deadline + 1 ms`), or `None` otherwise.
    #[must_use]
    pub const fn wake_at(self) -> Option<EpochMs> {
        match self {
            Self::Live { deadline, .. } => Some(deadline.wake_at_expiry()),
            Self::Unbounded | Self::Expired => None,
        }
    }
}

/// Fail-closed TTL evaluation shared by [`UUID`], [`crate::UAttributesRef`],
/// and [`crate::UAttributes`].
pub(crate) const fn evaluate_expiry(id: Option<UUID>, ttl: u32, now: EpochMs) -> ExpiryStatus {
    if ttl == 0 {
        return ExpiryStatus::Unbounded;
    }
    let Some(msg_id) = id else {
        return ExpiryStatus::Expired;
    };
    if !msg_id.is_uprotocol() {
        return ExpiryStatus::Expired;
    }
    // Cannot wrap: `timestamp_ms < 2^48` and `ttl < 2^32`, so sum `< 2^48 + 2^32 < 2^64`.
    let deadline_ms = msg_id.timestamp_ms().wrapping_add(ttl as u64);
    if deadline_ms < now.0 {
        ExpiryStatus::Expired
    } else {
        // Cannot wrap: `now.0 <= deadline_ms`.
        ExpiryStatus::Live {
            deadline: EpochDeadline(EpochMs(deadline_ms)),
            remaining: DurationMs(deadline_ms.wrapping_sub(now.0)),
        }
    }
}
