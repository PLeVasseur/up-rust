// SPDX-License-Identifier: Apache-2.0
//! Tests for `up_core::time`, `BootDeadline`, fail-closed `ExpiryStatus`,
//! additive `UuidIssuer` helpers, and bit-for-bit parity of `SafetyIdIssuer`
//! against `UPProtocol/Spec/Safety/UUID.lean` and `UPProtocol/Thm/Safety/UUID.lean`.
#![allow(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::Hash;
use core::mem::size_of;
use up_core::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
use up_core::{
    EcuAttributes, MethodAddress, ReplyAddress, SafetyIdIssuer, SafetyIdRefusal, SafetySeed74,
    UAttributesRef, UUri, UuidError, UuidIssuer, UUID,
};

macro_rules! assert_impl {
    ($($ty:ty),+ $(,)? => $($bound:tt)+) => {
        const _: () = {
            const fn check<T: $($bound)+>() {}
            $(check::<$ty>();)+
        };
    };
}

macro_rules! assert_not_impl {
    ($ty:ty: $bound:path) => {
        const _: () = {
            trait Ambiguous<Tag> {
                fn check() {}
            }
            struct Implemented;
            impl<T: ?Sized> Ambiguous<()> for T {}
            impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
            let _ = <$ty as Ambiguous<_>>::check;
        };
    };
}

// Trait & size contracts.
assert_impl!(
    EpochMs, MonoMs, BootMs, DurationMs, TtlMs, MonoDeadline, EpochDeadline, BootDeadline, Entropy62
    => Copy + Clone + Send + Sync + Debug + PartialEq + Eq + PartialOrd + Ord + Hash
);
assert_impl!(ExpiryStatus => Copy + Clone + Send + Sync + Debug + PartialEq + Eq + Hash);
assert_impl!(
    SafetyIdRefusal => Copy + Clone + Send + Sync + Debug + Display + Error + PartialEq + Eq + Hash
);
assert_impl!(SafetySeed74 => Send + Sync + Debug + PartialEq + Eq);
assert_impl!(SafetyIdIssuer => Send + Sync + Debug);

assert_not_impl!(SafetyIdIssuer: Copy);
assert_not_impl!(SafetyIdIssuer: Clone);
assert_not_impl!(SafetySeed74: Copy);
assert_not_impl!(SafetySeed74: Clone);

const _: () = {
    assert!(size_of::<EpochMs>() == 8);
    assert!(size_of::<MonoMs>() == 8);
    assert!(size_of::<BootMs>() == 8);
    assert!(size_of::<DurationMs>() == 8);
    assert!(size_of::<TtlMs>() == 4);
    assert!(size_of::<MonoDeadline>() == 8);
    assert!(size_of::<EpochDeadline>() == 8);
    assert!(size_of::<BootDeadline>() == 8);
    assert!(size_of::<Entropy62>() == 8);
    assert!(size_of::<ExpiryStatus>() == 24);
    assert!(size_of::<SafetyIdRefusal>() == 0);
    assert!(size_of::<SafetyIdIssuer>() <= 40);
    assert!(size_of::<SafetyIdIssuer>() == 40);
};

/// Reference bit-layout model directly transcribing `nonTimestamp` + `packId`
/// from `UPProtocol/Spec/Safety/UUID.lean:96-102` and `Basics/UUID.lean:86-88`.
fn lean_spec_pack_id(time_ms: u64, seed_bytes: [u8; 10], seq: u64) -> UUID {
    assert!(time_ms < (1u64 << 48));
    let mut raw_seed: u128 = 0;
    for b in seed_bytes {
        raw_seed = (raw_seed << 8) | u128::from(b);
    }
    let seed74 = raw_seed % (1u128 << 74);
    let seed_hi = seed74 / (1u128 << 64);
    let seed_lo = seed74 % (1u128 << 64);
    let non_timestamp = seed_hi * (1u128 << 64) + (u128::from(seq) ^ seed_lo);
    let rand_a = (non_timestamp / (1u128 << 62)) as u64;
    let rand_b = (non_timestamp % (1u128 << 62)) as u64;
    let msb = time_ms * 65_536 + 7 * 4_096 + rand_a;
    let lsb = 2 * (1u64 << 62) + rand_b;
    UUID::from_words(msb, lsb)
}

#[test]
fn time_arithmetic_and_deadlines_never_overflow_or_wrap() {
    let t0 = EpochMs::from_millis(1_000);
    let d = DurationMs::from_secs(5);
    assert_eq!(d.as_millis(), 5_000);
    assert_eq!(DurationMs::from_mins(2).as_millis(), 120_000);
    assert_eq!(
        DurationMs::from_secs(u32::MAX).as_millis(),
        u64::from(u32::MAX) * 1_000
    );
    assert_eq!(
        DurationMs::from_mins(u32::MAX).as_millis(),
        u64::from(u32::MAX) * 60_000
    );

    let t1 = t0.checked_add(d).unwrap();
    assert_eq!(t1.as_millis(), 6_000);
    assert_eq!(t1.checked_duration_since(t0), Some(d));
    assert_eq!(t0.checked_duration_since(t1), None);
    assert_eq!(t0.saturating_duration_since(t1), DurationMs::ZERO);
    assert_eq!(t0.checked_sub(d), None);
    assert_eq!(t0.saturating_sub(d), EpochMs::ZERO);
    assert_eq!(
        EpochMs::from_millis(u64::MAX).checked_add(DurationMs::ONE_MS),
        None
    );
    assert_eq!(
        EpochMs::from_millis(u64::MAX).saturating_add(DurationMs::ONE_MS),
        EpochMs::from_millis(u64::MAX)
    );
    assert!(EpochMs::MAX_UUID_V7.fits_uuid_v7());
    assert!(!EpochMs::from_millis(1u64 << 48).fits_uuid_v7());
    assert_eq!(t0.earlier(t1), t0);
    assert_eq!(t0.later(t1), t1);

    // MonoMs and BootMs arithmetic parity.
    let m0 = MonoMs::from_millis(100);
    let m1 = m0.checked_add_ttl(TtlMs::MS_500).unwrap();
    assert_eq!(m1, MonoMs::from_millis(600));
    assert_eq!(
        m1.checked_sub(DurationMs::from_millis(200)),
        Some(MonoMs::from_millis(400))
    );
    assert_eq!(
        m0.saturating_sub(DurationMs::from_millis(200)),
        MonoMs::ZERO
    );
    assert_eq!(m0.checked_duration_since(m1), None);
    assert_eq!(
        m1.saturating_duration_since(m0),
        DurationMs::from_millis(500)
    );

    let b0 = BootMs::from_millis(10_000);
    let b1 = b0.checked_add_ttl(TtlMs::SEC_1).unwrap();
    assert_eq!(b1, BootMs::from_millis(11_000));
    assert_eq!(
        b1.checked_duration_since(b0),
        Some(DurationMs::from_millis(1_000))
    );
    assert_eq!(b0.earlier(b1), b0);
    assert_eq!(b0.later(b1), b1);

    // TtlMs validation and checked unit constructors.
    assert_eq!(TtlMs::new(0), None);
    assert_eq!(TtlMs::from_secs(0), None);
    assert_eq!(TtlMs::from_mins(0), None);
    assert_eq!(TtlMs::from_secs(u32::MAX), None);
    assert_eq!(TtlMs::from_mins(u32::MAX), None);
    assert_eq!(TtlMs::from_secs(30), Some(TtlMs::SEC_30));
    assert_eq!(TtlMs::from_mins(5), Some(TtlMs::MIN_5));
    assert_eq!(TtlMs::MS_100.to_duration(), DurationMs::from_millis(100));
    assert_eq!(DurationMs::from_ttl(TtlMs::SEC_5), DurationMs::from_secs(5));

    // DurationMs overflow checks and earliest combinator.
    assert_eq!(DurationMs::from_millis(u64::MAX).checked_mul(2), None);
    assert_eq!(
        DurationMs::from_millis(u64::MAX).saturating_mul(2),
        DurationMs::from_millis(u64::MAX)
    );
    assert_eq!(
        DurationMs::earliest(
            Some(DurationMs::from_millis(20)),
            Some(DurationMs::from_millis(5))
        ),
        Some(DurationMs::from_millis(5))
    );
    assert_eq!(
        DurationMs::earliest(None, Some(DurationMs::from_millis(5))),
        Some(DurationMs::from_millis(5))
    );
    assert_eq!(DurationMs::earliest(None, None), None);

    // Inclusive (`is_expired_at`) vs timer-due (`is_reached_at`) deadline semantics.
    let mdl =
        MonoDeadline::after(MonoMs::from_millis(1_000), DurationMs::from_millis(250)).unwrap();
    assert_eq!(mdl.cutoff(), MonoMs::from_millis(1_250));
    assert!(!mdl.is_reached_at(MonoMs::from_millis(1_249)));
    assert!(mdl.is_reached_at(MonoMs::from_millis(1_250)));
    assert!(!mdl.is_expired_at(MonoMs::from_millis(1_250)));
    assert!(mdl.is_expired_at(MonoMs::from_millis(1_251)));
    assert_eq!(
        mdl.remaining_at(MonoMs::from_millis(1_250)),
        DurationMs::ZERO
    );
    assert_eq!(mdl.wake_at_expiry(), MonoMs::from_millis(1_251));
    assert_eq!(
        mdl.remaining_until_wake(MonoMs::from_millis(1_250)),
        DurationMs::ONE_MS
    );
    assert_eq!(
        mdl.remaining_until_wake(MonoMs::from_millis(1_251)),
        DurationMs::ZERO
    );

    let edl = EpochDeadline::after_ttl(EpochMs::from_millis(2_000), TtlMs::MS_100).unwrap();
    assert_eq!(edl.cutoff(), EpochMs::from_millis(2_100));
    assert!(!edl.is_expired_at(EpochMs::from_millis(2_100)));
    assert!(edl.is_expired_at(EpochMs::from_millis(2_101)));
    assert_eq!(edl.wake_at_expiry(), EpochMs::from_millis(2_101));
    assert_eq!(
        edl.remaining_until_wake(EpochMs::from_millis(2_100)),
        DurationMs::ONE_MS
    );
    assert_eq!(
        EpochDeadline::earliest(
            Some(EpochDeadline::at_instant(EpochMs::from_millis(900))),
            Some(edl),
        ),
        Some(EpochDeadline::at_instant(EpochMs::from_millis(900)))
    );

    // BootDeadline inclusive/timer-due semantics and wire TTL anchoring (`Safety/Deadlines.lean`).
    let bdl = BootDeadline::after_ttl(BootMs::from_millis(5_000), TtlMs::MS_500).unwrap();
    assert_eq!(bdl.cutoff(), BootMs::from_millis(5_500));
    assert!(!bdl.is_reached_at(BootMs::from_millis(5_499)));
    assert!(bdl.is_reached_at(BootMs::from_millis(5_500)));
    assert!(!bdl.is_expired_at(BootMs::from_millis(5_500)));
    assert!(bdl.is_expired_at(BootMs::from_millis(5_501)));
    assert_eq!(bdl.remaining_ms(BootMs::from_millis(5_200)), 300);
    assert_eq!(bdl.remaining_ms(BootMs::from_millis(5_500)), 0);
    assert_eq!(bdl.remaining_ms(BootMs::from_millis(6_000)), 0);
    assert_eq!(
        bdl.remaining_at(BootMs::from_millis(5_200)),
        DurationMs::from_millis(300)
    );
    assert_eq!(bdl.wake_at_expiry(), BootMs::from_millis(5_501));
    assert_eq!(
        bdl.remaining_until_wake(BootMs::from_millis(5_500)),
        DurationMs::ONE_MS
    );
    assert_eq!(
        BootDeadline::earliest(
            Some(BootDeadline::at_instant(BootMs::from_millis(5_100))),
            Some(bdl),
        ),
        Some(BootDeadline::at_instant(BootMs::from_millis(5_100)))
    );

    // Anchor positive wire TTL onto CLOCK_BOOTTIME:
    // 1. Mid-TTL: created=10_000, ttl=500, wall_now=10_120 -> remaining=380 -> boot_now + 380.
    let anchored = BootDeadline::anchor_wire_ttl(
        EpochMs::from_millis(10_000),
        TtlMs::MS_500,
        EpochMs::from_millis(10_120),
        BootMs::from_millis(2_000),
        DurationMs::from_millis(50),
    )
    .unwrap();
    assert_eq!(anchored.cutoff(), BootMs::from_millis(2_380));
    assert_eq!(anchored.remaining_ms(BootMs::from_millis(2_000)), 380);
    assert!(!anchored.is_expired_at(BootMs::from_millis(2_380)));
    assert!(anchored.is_expired_at(BootMs::from_millis(2_381)));

    // 2. Clock skew cannot enlarge budget beyond `ttl`.
    let skewed = BootDeadline::anchor_wire_ttl(
        EpochMs::from_millis(10_020),
        TtlMs::MS_500,
        EpochMs::from_millis(10_000),
        BootMs::from_millis(2_000),
        DurationMs::from_millis(50),
    )
    .unwrap();
    assert_eq!(skewed.cutoff(), BootMs::from_millis(2_500));

    // 3. Reject excessive future skew, already-expired, out-of-range created, and u64 boot overflow.
    assert_eq!(
        BootDeadline::anchor_wire_ttl(
            EpochMs::from_millis(10_051),
            TtlMs::MS_500,
            EpochMs::from_millis(10_000),
            BootMs::from_millis(2_000),
            DurationMs::from_millis(50),
        ),
        None
    );
    assert_eq!(
        BootDeadline::anchor_wire_ttl(
            EpochMs::from_millis(10_000),
            TtlMs::MS_500,
            EpochMs::from_millis(10_501),
            BootMs::from_millis(2_000),
            DurationMs::from_millis(50),
        ),
        None
    );
    assert_eq!(
        BootDeadline::anchor_wire_ttl(
            EpochMs::from_millis(1u64 << 48),
            TtlMs::MS_500,
            EpochMs::from_millis(1u64 << 48),
            BootMs::from_millis(2_000),
            DurationMs::ZERO,
        ),
        None
    );
    assert_eq!(
        BootDeadline::anchor_wire_ttl(
            EpochMs::from_millis(10_000),
            TtlMs::MS_500,
            EpochMs::from_millis(10_000),
            BootMs::from_millis(u64::MAX),
            DurationMs::ZERO,
        ),
        None
    );
}

#[test]
fn fail_closed_expiry_status_on_uuid_and_attributes() {
    let v7 = UUID::parse_uprotocol(b"00000000-03e8-7000-8000-000000000000").unwrap();
    let v4 = UUID::parse_hyphenated(b"00000000-03e8-4000-8000-000000000000").unwrap();
    assert_eq!(v7.created_at(), Some(EpochMs::from_millis(1_000)));
    assert_eq!(v4.created_at(), None);

    // UUID typed helpers match raw `UUID::is_expired`.
    let ttl = TtlMs::MS_100;
    assert_eq!(
        v7.expiry_status_at(None, EpochMs::from_millis(u64::MAX)),
        ExpiryStatus::Unbounded
    );
    assert!(!v7.is_expired_at(None, EpochMs::from_millis(u64::MAX)));
    assert_eq!(v7.remaining_ttl_at(None, EpochMs::from_millis(1_050)), None);

    let live = v7.expiry_status_at(Some(ttl), EpochMs::from_millis(1_040));
    assert!(live.is_live());
    assert!(!live.is_expired());
    assert_eq!(live.remaining(), Some(DurationMs::from_millis(60)));
    assert_eq!(
        live.deadline(),
        Some(EpochDeadline::at_instant(EpochMs::from_millis(1_100)))
    );
    assert_eq!(live.wake_at(), Some(EpochMs::from_millis(1_101)));

    // Boundary: now == deadline is still live with 0 ms remaining; now == deadline + 1 is expired.
    let at_edge = v7.expiry_status_at(Some(ttl), EpochMs::from_millis(1_100));
    assert!(at_edge.is_live());
    assert_eq!(at_edge.remaining(), Some(DurationMs::ZERO));
    assert!(!v7.is_expired_at(Some(ttl), EpochMs::from_millis(1_100)));
    assert!(v7.is_expired_at(Some(ttl), EpochMs::from_millis(1_101)));
    assert_eq!(
        v7.expiry_status_at(Some(ttl), EpochMs::from_millis(1_101)),
        ExpiryStatus::Expired
    );
    assert_eq!(
        v7.remaining_ttl_at(Some(ttl), EpochMs::from_millis(1_101)),
        None
    );

    // Non-v7 UUID with positive TTL fails closed.
    assert_eq!(
        v4.expiry_status_at(Some(ttl), EpochMs::from_millis(0)),
        ExpiryStatus::Expired
    );
    assert!(v4.is_expired_at(Some(ttl), EpochMs::from_millis(0)));
    assert_eq!(
        v4.expiry_status_at(None, EpochMs::from_millis(u64::MAX)),
        ExpiryStatus::Unbounded
    );

    // CRITICAL FAIL-CLOSED CASE: `ttl > 0 && id.is_none()` MUST return `Expired`!
    let missing_id_ref = UAttributesRef::empty().with_ttl_ms(TtlMs::MS_500);
    assert_eq!(missing_id_ref.ttl_ms(), Some(TtlMs::MS_500));
    assert_eq!(
        missing_id_ref.expiry_status_at(EpochMs::ZERO),
        ExpiryStatus::Expired
    );
    assert!(missing_id_ref.is_expired_at(EpochMs::ZERO));
    assert_eq!(missing_id_ref.remaining_ttl_at(EpochMs::ZERO), None);

    let missing_id_owned = EcuAttributes::from_ref(&missing_id_ref).unwrap();
    assert_eq!(missing_id_owned.ttl_ms(), Some(TtlMs::MS_500));
    assert_eq!(
        missing_id_owned.expiry_status_at(EpochMs::ZERO),
        ExpiryStatus::Expired
    );
    assert!(missing_id_owned.is_expired_at(EpochMs::ZERO));
    assert_eq!(missing_id_owned.remaining_ttl_at(EpochMs::ZERO), None);

    // `ttl == 0` with `id == None` is Unbounded (`is_expired_at == false`).
    let unbounded_ref = UAttributesRef::empty();
    assert_eq!(unbounded_ref.ttl_ms(), None);
    assert_eq!(
        unbounded_ref.expiry_status_at(EpochMs::from_millis(9_999)),
        ExpiryStatus::Unbounded
    );
    assert!(!unbounded_ref.is_expired_at(EpochMs::from_millis(9_999)));
    assert_eq!(
        unbounded_ref.remaining_ttl_at(EpochMs::from_millis(9_999)),
        None
    );

    // Valid typed request header (`UAttributesRef::request_typed`) & owned `UAttributes` parity.
    let caller: UUri = "/A/1/1/0".parse().unwrap();
    let method: UUri = "//vehicle-1/B/1/1/7".parse().unwrap();
    let req_ref = UAttributesRef::request_typed(
        v7,
        ReplyAddress::new(&caller).unwrap(),
        MethodAddress::new(&method).unwrap(),
        TtlMs::MS_100,
    )
    .unwrap();
    let req_owned = EcuAttributes::from_ref(&req_ref).unwrap();
    for now_raw in [0u64, 999, 1_000, 1_050, 1_100, 1_101, u64::MAX] {
        let now = EpochMs::from_millis(now_raw);
        assert_eq!(
            req_ref.expiry_status_at(now),
            req_owned.expiry_status_at(now)
        );
        assert_eq!(req_ref.is_expired_at(now), req_owned.is_expired_at(now));
        assert_eq!(
            req_ref.remaining_ttl_at(now),
            req_owned.remaining_ttl_at(now)
        );
        assert_eq!(
            req_ref.is_expired_at(now),
            v7.is_expired(Some(100), now_raw)
        );
    }
}

#[test]
fn safety_id_issuer_matches_lean_spec_vectors_bit_for_bit() {
    // Worked trace 1 from `UPProtocol/Thm/Safety/UUID.lean:554-572`:
    // demo := seedIssuer 7 0x2A5F00D0000000000F1 100
    let seed_bytes = [0x02, 0xA5, 0xF0, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF1];
    let seed = SafetySeed74::from_be_bytes(seed_bytes);
    assert_eq!(seed.high_bits(), 0x02A5);
    assert_eq!(seed.low_bits(), 0xF00D_0000_0000_00F1);
    assert_eq!(seed.to_be_bytes(), seed_bytes);

    // Top 6 bits of byte 0 are masked off matching `Entropy.fromBytes .safetySeed` (`n % 2^74`).
    let unmasked = [0xFE, 0xA5, 0xF0, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF1];
    assert_eq!(SafetySeed74::from_be_bytes(unmasked), seed);
    assert!(SafetySeed74::try_from_parts(0x03FF, 0).is_some());
    assert!(SafetySeed74::try_from_parts(0x0400, 0).is_none());

    for ms in [1u64 << 48, u64::MAX] {
        let bad_seed = SafetySeed74::from_be_bytes(seed_bytes);
        assert_eq!(
            SafetyIdIssuer::seed(7, bad_seed, EpochMs::from_millis(ms)).err(),
            Some(UuidError::OutOfRange)
        );
    }

    let mut issuer = SafetyIdIssuer::seed(7, seed, EpochMs::from_millis(100)).unwrap();
    assert_eq!(issuer.route(), 7);
    assert_eq!(issuer.last_good_time(), EpochMs::from_millis(100));
    assert_eq!(issuer.sequence(), 0);
    assert!(!issuer.is_exhausted());
    assert_eq!(issuer.refusals(), 0);

    // Trace: [None, Some(101), Some(99), None] -> carried times [100, 101, 99, 99], seq [0, 1, 2, 3].
    let walls = [
        None,
        Some(EpochMs::from_millis(101)),
        Some(EpochMs::from_millis(99)),
        None,
    ];
    let expected_times = [100u64, 101, 99, 99];
    let mut issued = [UUID::from_words(0, 0); 4];
    for (idx, (&wall, &exp_time)) in walls.iter().zip(expected_times.iter()).enumerate() {
        assert_eq!(issuer.carried_time(wall), EpochMs::from_millis(exp_time));
        let id = issuer.next_id(wall).unwrap();
        let expected = lean_spec_pack_id(exp_time, seed_bytes, idx as u64);
        assert_eq!(id, expected, "bit-for-bit mismatch at step {idx}");
        assert!(id.is_uprotocol());
        assert_eq!(id.created_at(), Some(EpochMs::from_millis(exp_time)));
        issued[idx] = id;
    }
    // Verify concrete hex values for step 0 & step 1.
    assert_eq!(issued[0].msb(), 0x0000_0000_0064_7A97);
    assert_eq!(issued[0].lsb(), 0xB00D_0000_0000_00F1);
    assert_eq!(issued[1].msb(), 0x0000_0000_0065_7A97);
    assert_eq!(issued[1].lsb(), 0xB00D_0000_0000_00F0);

    // All 4 IDs are pairwise distinct despite rollback and unreadable clocks.
    for i in 0..issued.len() {
        for j in (i + 1)..issued.len() {
            assert_ne!(issued[i], issued[j]);
        }
    }
    assert_eq!(issuer.last_good_time(), EpochMs::from_millis(99));
    assert_eq!(issuer.sequence(), 4);
    assert!(!issuer.is_exhausted());
    assert_eq!(issuer.refusals(), 0);

    // Worked trace 2 from `UPProtocol/Thm/Safety/UUID.lean:574-576`:
    // Out-of-range reading (`2^48 + 5`) is never truncated; carries last good time.
    let mut issuer2 = SafetyIdIssuer::seed(
        7,
        SafetySeed74::from_be_bytes(seed_bytes),
        EpochMs::from_millis(100),
    )
    .unwrap();
    let id_oor = issuer2
        .next_id(Some(EpochMs::from_millis((1u64 << 48) + 5)))
        .unwrap();
    assert_eq!(id_oor, lean_spec_pack_id(100, seed_bytes, 0));
    let id_max = issuer2.next_id(Some(EpochMs::MAX_UUID_V7)).unwrap();
    assert_eq!(id_max, lean_spec_pack_id((1u64 << 48) - 1, seed_bytes, 1));
    assert_eq!(issuer2.last_good_time(), EpochMs::MAX_UUID_V7);
    assert_eq!(issuer2.sequence(), 2);

    // Display impl exists outside cfg(charon).
    assert!(SafetyIdRefusal::PeriodExhausted
        .to_string()
        .contains("exhausted"));
}

#[test]
fn additive_uuid_issuer_helpers_and_entropy62() {
    assert_eq!(Entropy62::try_new(0).map(Entropy62::as_u64), Some(0));
    assert_eq!(
        Entropy62::try_new((1u64 << 62) - 1).map(Entropy62::as_u64),
        Some((1u64 << 62) - 1)
    );
    assert_eq!(Entropy62::try_new(1u64 << 62), None);
    assert_eq!(Entropy62::from_u64_masked(u64::MAX), Entropy62::MAX);
    // Big-endian masking matches `Entropy.fromBytes .basicsV7` (no 75% OutOfRange cliff).
    let raw_trng = [0xFF, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07];
    assert_eq!(
        Entropy62::from_be_bytes(raw_trng).as_u64(),
        0x3F01_0203_0405_0607
    );

    let mut typed = UuidIssuer::empty();
    let mut raw = UuidIssuer::empty();
    assert_eq!(typed.last_issued_at(), None);

    let t1 = EpochMs::from_millis(10_000);
    let e1 = Entropy62::from_be_bytes(raw_trng);
    let a1 = typed.issue_from_bytes(t1, raw_trng).unwrap();
    let b1 = raw.issue(0, 10_000, e1.as_u64()).unwrap();
    assert_eq!(a1, b1);
    assert_eq!(typed.last_issued_at(), Some(t1));
    assert_eq!(typed.revision(), 1);

    let e2 = Entropy62::from_u64_masked(0xDEAD_BEEF_CAFE_BABE);
    let a2 = typed.issue_next(t1, e2).unwrap();
    let b2 = raw.issue(1, 10_000, e2.as_u64()).unwrap();
    assert_eq!(a2, b2);
    assert!(a2 > a1);

    // Clock rollback refuses and leaves `last_issued_at` untouched.
    assert_eq!(
        typed.issue_next(EpochMs::from_millis(9_999), e2),
        Err(UuidError::ClockRollback)
    );
    assert_eq!(typed.last_issued_at(), Some(t1));
    assert_eq!(typed.revision(), 2);
}

#[test]
fn safety_seed_and_issuer_redact_debug_compare_ct_and_clear_all_state() {
    let raw = [0x02, 0xA5, 0xF0, 0x0D, 0xCA, 0xFE, 0xBA, 0xBE, 0x12, 0x34];
    let mut seed = SafetySeed74::from_be_bytes(raw);
    let same =
        SafetySeed74::from_be_bytes([0xFE, 0xA5, 0xF0, 0x0D, 0xCA, 0xFE, 0xBA, 0xBE, 0x12, 0x34]);
    let diff_hi =
        SafetySeed74::from_be_bytes([0x03, 0xA5, 0xF0, 0x0D, 0xCA, 0xFE, 0xBA, 0xBE, 0x12, 0x34]);
    let diff_lo =
        SafetySeed74::from_be_bytes([0x02, 0xA5, 0xF0, 0x0D, 0xCA, 0xFE, 0xBA, 0xBE, 0x12, 0x35]);

    // Constant-time equality and PartialEq agree across all bit positions.
    assert!(seed.ct_eq(&same));
    assert_eq!(seed, same);
    assert!(!seed.ct_eq(&diff_hi));
    assert_ne!(seed, diff_hi);
    assert!(!seed.ct_eq(&diff_lo));
    assert_ne!(seed, diff_lo);

    // Redacted Debug prints `<redacted>` and ZERO raw hex or decimal seed bits.
    let hi_dec = format!("{}", seed.high_bits());
    let lo_dec = format!("{}", seed.low_bits());
    let hi_hex = format!("{:x}", seed.high_bits());
    let lo_hex = format!("{:x}", seed.low_bits());
    let seed_dbg = format!("{seed:?}");
    assert_eq!(seed_dbg, "SafetySeed74(<redacted>)");
    for leak in [
        hi_dec.as_str(),
        lo_dec.as_str(),
        hi_hex.as_str(),
        lo_hex.as_str(),
        "f00d",
        "cafe",
        "babe",
    ] {
        assert!(
            !seed_dbg.to_ascii_lowercase().contains(leak),
            "SafetySeed74 Debug leaked {leak}: {seed_dbg}"
        );
    }

    let mut issuer = SafetyIdIssuer::seed(
        42,
        SafetySeed74::from_be_bytes(raw),
        EpochMs::from_millis(777),
    )
    .unwrap();
    let _ = issuer.next_id(Some(EpochMs::from_millis(778))).unwrap();
    let issuer_dbg = format!("{issuer:?}");
    assert!(issuer_dbg.contains("seed: <redacted>"), "{issuer_dbg}");
    assert!(issuer_dbg.contains("route: 42"), "{issuer_dbg}");
    assert!(issuer_dbg.contains("seq64: 1"), "{issuer_dbg}");
    for leak in [
        hi_dec.as_str(),
        lo_dec.as_str(),
        hi_hex.as_str(),
        lo_hex.as_str(),
        "f00d",
        "cafe",
        "babe",
    ] {
        assert!(
            !issuer_dbg.to_ascii_lowercase().contains(leak),
            "SafetyIdIssuer Debug leaked {leak}: {issuer_dbg}"
        );
    }

    seed.clear();
    assert_eq!(seed.high_bits(), 0);
    assert_eq!(seed.low_bits(), 0);
    assert_eq!(seed.to_be_bytes(), [0u8; 10]);

    issuer.clear();
    assert_eq!(issuer.route(), 0);
    assert_eq!(issuer.last_good_time(), EpochMs::ZERO);
    assert_eq!(issuer.sequence(), 0);
    assert_eq!(issuer.refusals(), 0);
    assert!(issuer.is_exhausted());
}

#[test]
fn cleared_issuer_refuses_every_clock_even_after_repeated_clear() {
    for ms in [0, 1_000, 1_000_000_000, 1_800_000_000_000, (1u64 << 48) - 1] {
        let t0 = EpochMs::from_millis(ms);
        let seed = SafetySeed74::from_be_bytes([0xA5; 10]);
        let mut issuer = SafetyIdIssuer::seed(7, seed, t0).unwrap();
        assert_eq!(issuer.next_id(None).unwrap().timestamp_ms(), ms);
        for _ in 0..2 {
            issuer.clear();
            assert_eq!(issuer.refusals(), 0);
            for wall in [Some(t0), None, Some(EpochMs::from_millis(1u64 << 48))] {
                assert_eq!(issuer.next_id(wall), Err(SafetyIdRefusal::PeriodExhausted));
                assert!(issuer.is_exhausted());
            }
            assert_eq!(issuer.refusals(), 3);
            assert_eq!(issuer.last_good_time(), EpochMs::ZERO);
            assert_eq!(issuer.sequence(), 0);
        }
    }
}

#[test]
fn realistic_epoch_and_u64_max_boundaries_hold_across_time_and_safety_id() {
    let t0 = EpochMs::from_millis(1_800_000_000_000);
    let boot0 = BootMs::from_millis(1_800_000_000_000);
    let ttl = TtlMs::SEC_5;
    let seed =
        SafetySeed74::from_be_bytes([0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A]);
    let mut issuer = SafetyIdIssuer::seed(9, seed, t0).unwrap();
    let id = issuer.next_id(Some(t0)).unwrap();
    assert!(id.is_uprotocol());
    assert_eq!(id.timestamp_ms(), 1_800_000_000_000);
    assert_eq!(
        id.expiry_status_at(Some(ttl), t0),
        ExpiryStatus::Live {
            deadline: EpochDeadline::at_instant(EpochMs::from_millis(1_800_000_005_000)),
            remaining: DurationMs::from_millis(5_000),
        }
    );
    assert_eq!(
        id.expiry_status_at(Some(ttl), EpochMs::from_millis(u64::MAX)),
        ExpiryStatus::Expired
    );
    let anchored =
        BootDeadline::anchor_wire_ttl(t0, ttl, t0, boot0, DurationMs::from_secs(1)).unwrap();
    assert_eq!(anchored.cutoff(), BootMs::from_millis(1_800_000_005_000));
    assert_eq!(
        BootDeadline::anchor_wire_ttl(
            t0,
            ttl,
            t0,
            BootMs::from_millis(u64::MAX),
            DurationMs::from_secs(1)
        ),
        None
    );
}
