// SPDX-License-Identifier: Apache-2.0
//! Boot-once seeded, rollback-safe, unreadable-clock-safe safety UUIDv7 issuer
//! (`UPProtocol.Spec.Safety.UUID`).
//!
//! Unlike [`crate::UuidIssuer`] (`Basics.issue?`), [`SafetyIdIssuer`] takes one
//! 74-bit seed at startup ([`SafetySeed74::from_be_bytes`]), requires zero
//! per-packet TRNG draws, carries backward or unreadable wall clocks without
//! refusal (`req~ssr-ids-generate-unreadable-clock~1`), and issues up to
//! `2^64` distinct UUIDv7 values before latching exhaustion with a saturating
//! refusal counter (`req~ssr-ids-period-exhausted-refusal~1`,
//! `req~ssr-ids-refusal-counted~2`).

use super::{UuidError, UNIX_MS_LIMIT, UUID};
use crate::time::EpochMs;

/// Inclusive upper bound of the upper 10 bits of a 74-bit seed (`2^10 - 1`).
const SEED_HIGH_MAX: u16 = 0x03ff;
/// Bitmask preserving the low 62 bits of `rand_b`.
const RAND_B_MASK: u64 = (1u64 << 62) - 1;

/// Boot-once 74-bit route seed for [`SafetyIdIssuer`]
/// (`UPProtocol.Platform.EntropyUse.safetySeed`).
///
/// Deliberately neither `Copy` nor `Clone`: each seed is consumed once by
/// [`SafetyIdIssuer::seed`] (`req~ssr-ids-seeded-once~1`).
///
/// ```compile_fail,E0277
/// fn need_clone<T: Clone>() {}
/// need_clone::<up_core::uuid::SafetySeed74>();
/// ```
///
/// ```compile_fail,E0382
/// use up_core::uuid::SafetySeed74;
///
/// let seed = SafetySeed74::from_be_bytes([0u8; 10]);
/// let _pair = (seed, seed);
/// ```
#[must_use]
pub struct SafetySeed74 {
    high_bits: u16,
    low_bits: u64,
}

impl SafetySeed74 {
    /// Build a 74-bit seed from 10 big-endian TRNG bytes by taking `n % 2^74`
    /// (`Entropy.fromBytes .safetySeed`).
    ///
    /// Bytes `0..2` supply the upper 10 bits (top 6 bits of byte 0 masked off),
    /// and bytes `2..10` supply the lower 64 bits in big-endian order.
    #[must_use = "move the seed into SafetyIdIssuer::seed"]
    pub const fn from_be_bytes(bytes: [u8; 10]) -> Self {
        let [b0, b1, b2, b3, b4, b5, b6, b7, b8, b9] = bytes;
        let high_bits = (((b0 & 0x03) as u16) << 8) | (b1 as u16);
        let low_bits = u64::from_be_bytes([b2, b3, b4, b5, b6, b7, b8, b9]);
        Self {
            high_bits,
            low_bits,
        }
    }

    /// Build a 74-bit seed from explicit `(high_bits, low_bits)` parts,
    /// rejecting `high_bits >= 1024` without truncation (`Entropy.draw?`).
    #[must_use]
    pub const fn try_from_parts(high_bits: u16, low_bits: u64) -> Option<Self> {
        if high_bits <= SEED_HIGH_MAX {
            Some(Self {
                high_bits,
                low_bits,
            })
        } else {
            None
        }
    }

    /// Upper 10 bits of the 74-bit seed (`seed / 2^64`, always `< 1024`).
    #[must_use]
    pub const fn high_bits(&self) -> u16 {
        self.high_bits
    }

    /// Lower 64 bits of the 74-bit seed (`seed % 2^64`).
    #[must_use]
    pub const fn low_bits(&self) -> u64 {
        self.low_bits
    }

    /// Canonical 10-byte big-endian encoding of the 74-bit seed (top 6 bits zero).
    #[must_use]
    pub const fn to_be_bytes(&self) -> [u8; 10] {
        let [h0, h1] = self.high_bits.to_be_bytes();
        let [l0, l1, l2, l3, l4, l5, l6, l7] = self.low_bits.to_be_bytes();
        [h0, h1, l0, l1, l2, l3, l4, l5, l6, l7]
    }

    /// Constant-time equality over both 74-bit seeds via [`crate::attributes::ct_eq_bytes`].
    ///
    /// Serializes both seeds into canonical 10-byte big-endian buffers, compares them
    /// without secret-dependent early exit, and scrubs both stack temporaries before returning.
    #[inline(never)]
    #[must_use]
    pub fn ct_eq(&self, other: &Self) -> bool {
        let mut left = self.to_be_bytes();
        let mut right = other.to_be_bytes();
        let equal = crate::attributes::ct_eq_bytes(&left, &right);
        left.as_mut_slice().fill(0);
        right.as_mut_slice().fill(0);
        core::hint::black_box(&mut left);
        core::hint::black_box(&mut right);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        equal
    }

    /// Zero the stored 74-bit seed in place, with an optimization barrier preventing
    /// dead-store elimination.
    #[inline(never)]
    pub fn clear(&mut self) {
        self.high_bits = 0;
        self.low_bits = 0;
        core::hint::black_box(&mut self.high_bits);
        core::hint::black_box(&mut self.low_bits);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(not(charon))]
mod cold {
    use super::{SafetyIdIssuer, SafetyIdRefusal, SafetySeed74};
    use core::fmt;

    struct RedactedSeed;

    impl fmt::Debug for RedactedSeed {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("<redacted>")
        }
    }

    impl fmt::Debug for SafetySeed74 {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("SafetySeed74(<redacted>)")
        }
    }

    impl PartialEq for SafetySeed74 {
        #[inline]
        fn eq(&self, other: &Self) -> bool {
            self.ct_eq(other)
        }
    }

    impl Eq for SafetySeed74 {}

    impl fmt::Debug for SafetyIdIssuer {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("SafetyIdIssuer")
                .field("route", &self.route)
                .field("last_good_time", &self.last_good_time)
                .field("seq64", &self.seq64)
                .field("refusals", &self.refusals)
                .field("exhausted", &self.exhausted)
                .field("seed", &RedactedSeed)
                .finish()
        }
    }

    impl SafetyIdRefusal {
        /// Static ASCII diagnostic description without `core::fmt`.
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            match self {
                SafetyIdRefusal::PeriodExhausted => "safety ID issuer period exhausted",
            }
        }
    }

    impl fmt::Display for SafetyIdRefusal {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.as_static_str())
        }
    }

    impl core::error::Error for SafetyIdRefusal {}
}

use crate::diag::{FaultCode, DOMAIN_UUID};
use crate::status::{RefusalCode, UStatusCode};

/// Why [`SafetyIdIssuer::next_id`] issued no UUID
/// (`UPProtocol.Safety.IdRefusal`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum SafetyIdRefusal {
    /// The generator was cleared or has issued all `2^64` identifiers of its period
    /// (`req~ssr-ids-period-exhausted-refusal~1`).
    PeriodExhausted,
}

impl SafetyIdRefusal {
    /// Canonical [`RefusalCode`] corresponding to this safety-ID refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        match self {
            SafetyIdRefusal::PeriodExhausted => RefusalCode::RESOURCE_EXHAUSTED,
        }
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_UUID`] (detail `10`).
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            SafetyIdRefusal::PeriodExhausted => 10,
        };
        FaultCode::for_domain_refusal(DOMAIN_UUID, detail, self.refusal_code())
    }
}

/// One route's bare-metal safety UUIDv7 issuer (`UPProtocol.Safety.SafetyIdIssuer`).
///
/// Occupies `40 B` (`<= 40 B`), requires zero runtime TRNG calls, tolerates
/// wall-clock rollbacks and unreadable clocks, and is deliberately neither
/// `Copy` nor `Clone` so one route's sequence cannot be forked.
///
/// ```compile_fail,E0277
/// fn need_clone<T: Clone>() {}
/// need_clone::<up_core::uuid::SafetyIdIssuer>();
/// ```
///
/// ```compile_fail,E0382
/// use up_core::time::EpochMs;
/// use up_core::uuid::{SafetyIdIssuer, SafetySeed74};
///
/// let seed = SafetySeed74::from_be_bytes([0u8; 10]);
/// let issuer = SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)).expect("valid");
/// let _pair = (issuer, issuer);
/// ```
///
/// Passing a monotonic clock instant where [`EpochMs`] is expected fails to
/// compile:
///
/// ```compile_fail,E0308
/// use up_core::time::{EpochMs, MonoMs};
/// use up_core::uuid::{SafetyIdIssuer, SafetySeed74};
///
/// let seed = SafetySeed74::from_be_bytes([0u8; 10]);
/// let mut issuer = SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)).expect("valid");
/// let _ = issuer.next_id(Some(MonoMs::from_millis(101)));
/// ```
#[must_use]
pub struct SafetyIdIssuer {
    seed_lo: u64,
    last_good_time: EpochMs,
    seq64: u64,
    refusals: u64,
    route: u32,
    seed_hi: u16,
    exhausted: bool,
}

impl SafetyIdIssuer {
    /// Seed a route's generator once at startup (`Safety.seedIssuer`).
    /// Clear the local seed before returning on both success and error.
    ///
    /// # Errors
    ///
    /// [`UuidError::OutOfRange`] when `setup_time` does not fit 48 bits
    /// (`>= 2^48`).
    #[must_use = "handle an out-of-range setup timestamp"]
    pub fn seed(
        route: u32,
        mut seed: SafetySeed74,
        setup_time: EpochMs,
    ) -> Result<Self, UuidError> {
        if setup_time.as_millis() >= UNIX_MS_LIMIT {
            seed.clear();
            return Err(UuidError::OutOfRange);
        }
        let issuer = Self {
            seed_lo: seed.low_bits,
            last_good_time: setup_time,
            seq64: 0,
            refusals: 0,
            route,
            seed_hi: seed.high_bits,
            exhausted: false,
        };
        seed.clear();
        Ok(issuer)
    }

    /// Route identifier owned by this generator.
    #[must_use]
    pub const fn route(&self) -> u32 {
        self.route
    }

    /// Latest good 48-bit wall-clock reading (follows backward readings; not a
    /// high-water mark).
    pub const fn last_good_time(&self) -> EpochMs {
        self.last_good_time
    }

    /// Next sequence value, `u64::MAX` at period exhaustion, or zero after clearing.
    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.seq64
    }

    /// Whether issuance has permanently stopped after period exhaustion or clearing.
    #[must_use]
    pub const fn is_exhausted(&self) -> bool {
        self.exhausted
    }

    /// Count of refused calls after exhaustion (saturates at `u64::MAX`).
    #[must_use]
    pub const fn refusals(&self) -> u64 {
        self.refusals
    }

    /// Carried timestamp for one call (`SafetyIdIssuer.carriedTime`): accepts
    /// any readable `wall < 2^48` (including backward readings) and otherwise
    /// carries `last_good_time` without truncation.
    pub const fn carried_time(&self, wall: Option<EpochMs>) -> EpochMs {
        match wall {
            Some(ms) => {
                if ms.as_millis() < UNIX_MS_LIMIT {
                    ms
                } else {
                    self.last_good_time
                }
            }
            None => self.last_good_time,
        }
    }

    /// Issue the next UUIDv7 for this route (`Safety.generateId`).
    ///
    /// Never fails on backward, unreadable (`None`), or out-of-range
    /// (`>= 2^48`) wall clocks. Issuing sequence `u64::MAX` succeeds and
    /// latches exhaustion; every subsequent call increments [`Self::refusals`]
    /// (saturating) and returns `Err(SafetyIdRefusal::PeriodExhausted)`.
    ///
    /// # Errors
    ///
    /// [`SafetyIdRefusal::PeriodExhausted`] after [`Self::clear`] or once all
    /// `2^64` identifiers in the period have been issued.
    #[must_use = "handle period exhaustion"]
    pub fn next_id(&mut self, wall: Option<EpochMs>) -> Result<UUID, SafetyIdRefusal> {
        if self.exhausted {
            self.refusals = self.refusals.saturating_add(1);
            return Err(SafetyIdRefusal::PeriodExhausted);
        }
        let carried = self.carried_time(wall);
        let mixed = self.seq64 ^ self.seed_lo;
        // `seed_hi < 2^10`, so `(seed_hi << 2) | (mixed >> 62)` fills the 12-bit `rand_a`
        // matching `nonTimestamp seed seq / 2^62`.
        let rand_a = ((self.seed_hi as u64) << 2) | (mixed >> 62);
        let rand_b = mixed & RAND_B_MASK;
        let msb = (carried.as_millis() << 16) | 0x7000 | rand_a;
        let lsb = (0b10_u64 << 62) | rand_b;
        let id = UUID::from_words(msb, lsb);
        self.last_good_time = carried;
        match self.seq64.checked_add(1) {
            Some(next_seq) => {
                self.seq64 = next_seq;
            }
            None => {
                self.exhausted = true;
            }
        }
        Ok(id)
    }

    /// Scrub the seed, route, clock, sequence and refusal count in place.
    /// This permanently stops issuance. Every subsequent [`Self::next_id`] returns
    /// [`SafetyIdRefusal::PeriodExhausted`]. To resume, construct a new issuer
    /// with [`Self::seed`] and fresh boot entropy.
    #[inline(never)]
    pub fn clear(&mut self) {
        self.seed_lo = 0;
        self.last_good_time = EpochMs::ZERO;
        self.seq64 = 0;
        self.refusals = 0;
        self.route = 0;
        self.seed_hi = 0;
        self.exhausted = true;
        core::hint::black_box(&mut self.seed_lo);
        core::hint::black_box(&mut self.last_good_time);
        core::hint::black_box(&mut self.seq64);
        core::hint::black_box(&mut self.refusals);
        core::hint::black_box(&mut self.route);
        core::hint::black_box(&mut self.seed_hi);
        core::hint::black_box(&mut self.exhausted);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact worked trace 3 & 4 from `UPProtocol/Thm/Safety/UUID.lean:580-593`:
    /// period boundary (`seq64 = 2^64 - 1`) and refusal counter saturation.
    #[test]
    fn period_exhaustion_and_refusal_saturation_match_lean_spec() {
        let seed_bytes = [0x02, 0xA5, 0xF0, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF1];
        let seed = SafetySeed74::from_be_bytes(seed_bytes);
        let Ok(mut edge) = SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)) else {
            panic!("valid setup");
        };
        edge.seq64 = u64::MAX;

        // Issuing the 2^64-th ID (`seq64 = u64::MAX`) succeeds and latches exhaustion.
        let Ok(last_id) = edge.next_id(Some(EpochMs::from_millis(500))) else {
            panic!("last sequence value must be admitted");
        };
        assert!(last_id.is_uprotocol());
        assert_eq!(last_id.timestamp_ms(), 500);
        // `mixed = u64::MAX ^ 0xF00D_0000_0000_00F1 = 0x0FF2_FFFF_FFFF_FF0E`
        // `mixed >> 62 = 0`, `rand_a = (0x2A5 << 2) | 0 = 0xA94`
        assert_eq!(last_id.msb(), 0x0000_0000_01F4_7A94);
        assert_eq!(last_id.lsb(), 0x8FF2_FFFF_FFFF_FF0E);
        assert!(edge.is_exhausted());
        assert_eq!(edge.sequence(), u64::MAX);
        assert_eq!(edge.last_good_time(), EpochMs::from_millis(500));
        assert_eq!(edge.refusals(), 0);

        // Same time, fresh time, and unreadable clock are all refused and counted.
        for wall in [
            Some(EpochMs::from_millis(500)),
            Some(EpochMs::from_millis(501)),
            None,
        ] {
            assert_eq!(edge.next_id(wall), Err(SafetyIdRefusal::PeriodExhausted));
        }
        assert!(edge.is_exhausted());
        assert_eq!(edge.sequence(), u64::MAX);
        assert_eq!(edge.last_good_time(), EpochMs::from_millis(500));
        assert_eq!(edge.refusals(), 3);

        // Refusal counter saturates at `u64::MAX` and never wraps.
        edge.refusals = u64::MAX;
        assert_eq!(edge.next_id(None), Err(SafetyIdRefusal::PeriodExhausted));
        assert_eq!(
            edge.next_id(Some(EpochMs::from_millis(9))),
            Err(SafetyIdRefusal::PeriodExhausted)
        );
        assert_eq!(edge.refusals(), u64::MAX);
        assert_eq!(edge.last_good_time(), EpochMs::from_millis(500));

        edge.clear();
        assert_eq!((edge.seed_hi, edge.seed_lo), (0, 0));
        assert_eq!(edge.refusals(), 0);
        assert!(edge.is_exhausted());
        assert_eq!(edge.next_id(None), Err(SafetyIdRefusal::PeriodExhausted));
        assert_eq!(edge.refusals(), 1);
    }

    #[test]
    fn safety_seed_and_issuer_debug_redact_seed_bits() {
        extern crate alloc;
        let seed_bytes = [0x02, 0xA5, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF1];
        let seed = SafetySeed74::from_be_bytes(seed_bytes);
        let seed_dbg = alloc::format!("{seed:?}");
        assert_eq!(seed_dbg, "SafetySeed74(<redacted>)");
        assert!(!seed_dbg.contains("677"));
        assert!(!seed_dbg.contains("1311768467463790321"));

        let Ok(issuer) = SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)) else {
            panic!("valid setup");
        };
        let issuer_dbg = alloc::format!("{issuer:?}");
        assert!(issuer_dbg.contains("route: 7"));
        assert!(issuer_dbg.contains("seed: <redacted>"));
        assert!(!issuer_dbg.contains("677"));
        assert!(!issuer_dbg.contains("1311768467463790321"));
    }
}
