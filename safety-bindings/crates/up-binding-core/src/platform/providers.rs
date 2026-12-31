// SPDX-License-Identifier: Apache-2.0
//! Fallible observations from platform-specific sources.
#![forbid(unsafe_code)]

use crate::platform::{
    REFUSAL_FAILED_PRECONDITION, REFUSAL_INVALID_ARGUMENT, REFUSAL_OUT_OF_RANGE,
    REFUSAL_UNAVAILABLE,
};
use core::fmt;
use up_core::{RefusalCode, UStatusCode};

/// Clock domain bound to one installation, source ID, generation, and scale (`UPProtocol.Platform.ClockDomain`).
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClockDomain {
    /// Unix epoch milliseconds (`WallClock`, `nsPerTick == 1_000_000`).
    UnixMs,
    /// Monotonic milliseconds (`MonotonicClock`, `nsPerTick == 1_000_000`).
    MonoMs,
    /// Boot-time monotonic milliseconds including suspend (`BoottimeClock`, `nsPerTick == 1_000_000`).
    BootMs,
    /// Hardware monitor ticks (converted via explicit `Safety.ClockScale`).
    MonitorTicks,
}

/// Fallible clock reading fault — keeps missing/faulted readings distinct from a valid `Ok(0)`.
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ReadFault {
    /// Clock source is unavailable or unconfigured.
    Unavailable,
    /// Source or generation mismatch against installation contract.
    WrongSource,
    /// Wall clock reading precedes Unix epoch.
    BeforeEpoch,
    /// Reading exceeds domain maximum (e.g. 48-bit UUIDv7 timestamp limit).
    Range,
    /// Monotonic or guarded clock rolled backward.
    Rollback,
    /// Hardware counter wrap could not be unambiguously extended.
    AmbiguousWrap,
}

/// Fallible entropy draw fault — zero weak fallback (`RandomState` / synthetic hash forbidden).
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DrawFault {
    /// Entropy hardware/OS source is unavailable.
    Unavailable,
    /// Provider returned fewer bytes than required.
    ShortRead,
    /// Provider or generation mismatch (or setup-only seed invoked at runtime).
    WrongSource,
    /// Health / continuous self-test check failed.
    Unhealthy,
}

/// Entropy draw purpose (`UPProtocol.Platform.EntropyUse`: exact byte widths 8, 10, 4).
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum EntropyUse {
    /// Runtime UUIDv7 (`8` full bytes -> low 62 bits, big-endian).
    BasicsV7,
    /// Setup-only safety issuer seed (`10` full bytes -> low 74 bits, consumed before runtime!).
    SafetySeed,
    /// Explicit entropy-based wire start (`4` full bytes -> 32 bits).
    WireStart,
}

impl EntropyUse {
    /// Exact required full byte draw width (`8`, `10`, or `4`).
    #[must_use]
    pub const fn expected_bytes(self) -> usize {
        match self {
            EntropyUse::BasicsV7 => 8,
            EntropyUse::SafetySeed => 10,
            EntropyUse::WireStart => 4,
        }
    }
}

/// Fallible `#![no_std]` clock port. Transports observations without owning policy.
/// Object-safe so callers may bind statically or via `&dyn ClockProvider`.
pub trait ClockProvider {
    /// Read one sample in `domain`.
    ///
    /// # Errors
    /// [`ReadFault`] whenever a reading cannot be trusted; never fabricates `Ok(0)`.
    fn read(&self, domain: ClockDomain) -> Result<u64, ReadFault>;
}

impl<T: ClockProvider + ?Sized> ClockProvider for &T {
    fn read(&self, domain: ClockDomain) -> Result<u64, ReadFault> {
        (**self).read(domain)
    }
}

impl<T: ClockProvider + ?Sized> ClockProvider for &mut T {
    fn read(&self, domain: ClockDomain) -> Result<u64, ReadFault> {
        (**self).read(domain)
    }
}

/// Static, zero-`dyn`, fallible `#![no_std]` entropy port.
pub trait EntropyProvider: Sized {
    /// Draw exactly `N` full entropy bytes for `purpose`.
    /// Implementations MUST verify `N == purpose.expected_bytes()` and reject mismatches with `DrawFault::ShortRead`.
    ///
    /// # Errors
    /// [`DrawFault`] on unavailable source, short/wrong-width read, wrong generation, or health fault.
    fn draw<const N: usize>(&mut self, purpose: EntropyUse) -> Result<[u8; N], DrawFault>;
}

/// Checked static wrapper rejecting any `N != purpose.expected_bytes()` before calling `provider`.
///
/// # Errors
/// [`DrawFault::ShortRead`] on width mismatch, otherwise `provider.draw(purpose)`'s fault.
pub fn draw_exact<P: EntropyProvider, const N: usize>(
    provider: &mut P,
    purpose: EntropyUse,
) -> Result<[u8; N], DrawFault> {
    if N != purpose.expected_bytes() {
        return Err(DrawFault::ShortRead);
    }
    provider.draw::<N>(purpose)
}

impl fmt::Display for ReadFault {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "clock unavailable",
            Self::WrongSource => "unexpected clock source",
            Self::BeforeEpoch => "time precedes Unix epoch",
            Self::Range => "time outside domain",
            Self::Rollback => "clock moved backwards",
            Self::AmbiguousWrap => "ambiguous clock wrap",
        })
    }
}
impl core::error::Error for ReadFault {}

impl From<ReadFault> for RefusalCode {
    fn from(fault: ReadFault) -> Self {
        match fault {
            ReadFault::Unavailable => REFUSAL_UNAVAILABLE,
            ReadFault::Range => REFUSAL_OUT_OF_RANGE,
            ReadFault::WrongSource
            | ReadFault::BeforeEpoch
            | ReadFault::Rollback
            | ReadFault::AmbiguousWrap => REFUSAL_FAILED_PRECONDITION,
        }
    }
}

impl From<ReadFault> for UStatusCode {
    fn from(fault: ReadFault) -> Self {
        UStatusCode::from_code(RefusalCode::from(fault).code())
    }
}

impl fmt::Display for DrawFault {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "entropy unavailable",
            Self::ShortRead => "incorrect entropy width",
            Self::WrongSource => "unexpected entropy source",
            Self::Unhealthy => "entropy health check failed",
        })
    }
}
impl core::error::Error for DrawFault {}

impl From<DrawFault> for RefusalCode {
    fn from(fault: DrawFault) -> Self {
        match fault {
            DrawFault::Unavailable => REFUSAL_UNAVAILABLE,
            DrawFault::ShortRead => REFUSAL_INVALID_ARGUMENT,
            DrawFault::WrongSource | DrawFault::Unhealthy => REFUSAL_FAILED_PRECONDITION,
        }
    }
}

impl From<DrawFault> for UStatusCode {
    fn from(fault: DrawFault) -> Self {
        UStatusCode::from_code(RefusalCode::from(fault).code())
    }
}

#[cfg(test)]
#[test]
fn entropy_exact_width_rejects_all_mismatches() {
    struct Source(bool);
    impl EntropyProvider for Source {
        fn draw<const N: usize>(&mut self, purpose: EntropyUse) -> Result<[u8; N], DrawFault> {
            self.0 = true;
            assert_eq!(N, purpose.expected_bytes());
            Ok([1; N])
        }
    }
    fn check<const N: usize>(purpose: EntropyUse, expected: usize) {
        let mut provider = Source(false);
        assert_eq!(
            draw_exact::<_, N>(&mut provider, purpose).is_ok(),
            N == expected
        );
        assert_eq!(provider.0, N == expected);
    }
    for (purpose, expected) in [
        (EntropyUse::BasicsV7, 8),
        (EntropyUse::SafetySeed, 10),
        (EntropyUse::WireStart, 4),
    ] {
        check::<0>(purpose, expected);
        check::<4>(purpose, expected);
        check::<7>(purpose, expected);
        check::<8>(purpose, expected);
        check::<9>(purpose, expected);
        check::<10>(purpose, expected);
        check::<11>(purpose, expected);
    }
}
