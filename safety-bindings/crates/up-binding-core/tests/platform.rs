// SPDX-License-Identifier: Apache-2.0
//! Public integration checks for platform ports, cross-thread publication and finalization.
#![forbid(unsafe_code)]
#![cfg(target_has_atomic = "32")]

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use up_binding_core::platform::*;
use up_core::{RefusalCode, UCode};

struct Clock(Result<u64, ReadFault>);
impl ClockProvider for Clock {
    fn read(&self, _: ClockDomain) -> Result<u64, ReadFault> {
        self.0
    }
}

struct Draw {
    calls: u32,
    error: Option<DrawFault>,
}
impl EntropyProvider for Draw {
    fn draw<const N: usize>(&mut self, purpose: EntropyUse) -> Result<[u8; N], DrawFault> {
        self.calls = self.calls.wrapping_add(1);
        if purpose.expected_bytes() != N {
            return Err(DrawFault::ShortRead);
        }
        if let Some(e) = self.error {
            return Err(e);
        }
        Ok(core::array::from_fn(|i| u8::try_from(i).unwrap_or(u8::MAX)))
    }
}

#[test]
fn fallible_sources_preserve_zero_widths_and_faults() {
    for domain in [
        ClockDomain::UnixMs,
        ClockDomain::MonoMs,
        ClockDomain::BootMs,
        ClockDomain::MonitorTicks,
    ] {
        let clock = Clock(Ok(0));
        let dyn_clock: &dyn ClockProvider = &clock;
        assert_eq!(clock.read(domain), Ok(0));
        assert_eq!(dyn_clock.read(domain), Ok(0));
        for e in [
            ReadFault::Unavailable,
            ReadFault::WrongSource,
            ReadFault::BeforeEpoch,
            ReadFault::Range,
            ReadFault::Rollback,
            ReadFault::AmbiguousWrap,
        ] {
            assert_eq!(Clock(Err(e)).read(domain), Err(e));
            assert!(!e.to_string().is_empty());
        }
    }
    let mut p = Draw {
        calls: 0,
        error: None,
    };
    assert_eq!(
        draw_exact::<_, 8>(&mut p, EntropyUse::SafetySeed),
        Err(DrawFault::ShortRead)
    );
    assert_eq!(
        draw_exact::<_, 0>(&mut p, EntropyUse::WireStart),
        Err(DrawFault::ShortRead)
    );
    assert_eq!(p.calls, 0);
    assert_eq!(
        draw_exact::<_, 4>(&mut p, EntropyUse::WireStart).map(u32::from_be_bytes),
        Ok(0x00010203)
    );
    assert_eq!(
        draw_exact::<_, 8>(&mut p, EntropyUse::BasicsV7),
        Ok([0, 1, 2, 3, 4, 5, 6, 7])
    );
    assert_eq!(
        draw_exact::<_, 10>(&mut p, EntropyUse::SafetySeed),
        Ok([0, 1, 2, 3, 4, 5, 6, 7, 8, 9])
    );
    for e in [
        DrawFault::ShortRead,
        DrawFault::Unavailable,
        DrawFault::WrongSource,
        DrawFault::Unhealthy,
    ] {
        p.error = Some(e);
        assert_eq!(draw_exact::<_, 4>(&mut p, EntropyUse::WireStart), Err(e));
        assert!(!e.to_string().is_empty());
    }
    assert_eq!(p.calls, 7);
}

#[test]
fn region_descriptor_granule_and_local_aligned() {
    use up_core::platform::PowerOfTwoAlign;
    let align4 = PowerOfTwoAlign::new(4).expect("4 is power of two");
    let align8 = PowerOfTwoAlign::new(8).expect("8 is power of two");
    let align32 = PowerOfTwoAlign::new(32).expect("32 is power of two");
    let align64 = PowerOfTwoAlign::new(64).expect("64 is power of two");

    let desc = RegionDescriptor::try_local_aligned(2, 40, align32).expect("valid local descriptor");
    assert_eq!(desc.stride, 64);
    assert_eq!(desc.line(), None);
    let with_line = desc.with_line(Some(align64));
    assert_eq!(with_line.line(), Some(align64));
    assert_eq!(with_line.validate_geometry(), Ok(()));
    assert!(with_line.is_geometry_valid());
    assert_eq!(
        RegionDescriptor::try_local_aligned(1, 0, align32)
            .expect("zero slot_len")
            .stride,
        32
    );

    for bad in [
        RegionDescriptor::try_local_aligned(0, 40, align32),
        RegionDescriptor::try_local_aligned(1, usize::MAX, align32),
        RegionDescriptor::try_local_aligned(1, (isize::MAX as usize).wrapping_add(1), align4),
    ] {
        assert_eq!(
            bad.err().map(RefusalCode::code),
            Some(UCode::InvalidArgument)
        );
    }

    let base = RegionDescriptor::new(2, 8, 8, align4)
        .with_identity(1, 2, 3, 0)
        .with_line(Some(align8));
    assert_eq!(base.validate_geometry(), Ok(()));
    let mutate = |f: fn(&mut RegionDescriptor)| {
        let mut d = base;
        f(&mut d);
        d
    };
    for bad in [
        mutate(|d| d.generation = 0),
        mutate(|d| d.slots = 0),
        mutate(|d| {
            d.slot_len = 0;
            d.stride = 0;
        }),
        mutate(|d| d.stride = 4),
        mutate(|d| d.stride = 10),
        mutate(|d| d.offset = 4),
        mutate(|d| d.stride = 12),
        mutate(|d| d.stride = usize::MAX - 7),
        mutate(|d| {
            d.slots = 1;
            d.stride = (isize::MAX as usize).wrapping_add(1);
        }),
        mutate(|d| d.offset = u64::MAX - 7),
    ] {
        assert_eq!(
            bad.validate_geometry().err().map(RefusalCode::code),
            Some(UCode::InvalidArgument)
        );
        assert!(!bad.is_geometry_valid());
    }
}

#[test]
fn split_endpoints_publish_across_threads() -> Result<(), RefusalCode> {
    assert_eq!(
        SpscRing::<0, Align64>::try_new()
            .err()
            .map(RefusalCode::code),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(
        SpscRing::<3, Align64>::try_new()
            .err()
            .map(RefusalCode::code),
        Some(UCode::InvalidArgument)
    );
    let mut ring: SpscRing<2> = SpscRing::try_new()?;
    let (mut producer, mut consumer) = ring.split();
    thread::scope(|s| {
        s.spawn(move || {
            for key in 0..12 {
                while producer.try_push(key).is_err() {
                    thread::yield_now();
                }
            }
        });
        for key in 0..12 {
            let received = loop {
                if let Some(v) = consumer.try_pop() {
                    break v;
                }
                thread::yield_now();
            };
            assert_eq!(received, key);
        }
    });
    Ok(())
}

#[test]
fn snapshot_is_complete_or_wiped() -> Result<(), RefusalCode> {
    assert_eq!(
        SeqLockCopy::<0, Align4>::try_new()
            .err()
            .map(RefusalCode::code),
        Some(UCode::InvalidArgument)
    );
    let mut empty: SeqLockCopy<1> = SeqLockCopy::try_new()?;
    let mut scratch = [0xee; 9];
    assert_eq!(
        empty
            .try_snapshot(&mut scratch, 1)
            .map_err(RefusalCode::code),
        Err(UCode::FailedPrecondition)
    );
    assert_eq!(scratch, [0; 9]);
    {
        let (mut writer, reader) = empty.split();
        assert_eq!(
            writer.try_publish(b"x").map_err(RefusalCode::code),
            Err(UCode::InvalidArgument)
        );
        writer.try_publish(b"")?;
        assert_eq!(reader.try_snapshot(&mut [], 1), Ok(0));
    }
    let mut seq: SeqLockCopy<3> = SeqLockCopy::try_new()?;
    let (mut writer, reader) = seq.split();
    writer.try_publish(b"abcdefg")?;
    assert_eq!(
        writer.try_publish(b"123456789").map_err(RefusalCode::code),
        Err(UCode::InvalidArgument)
    );
    scratch.fill(7);
    assert_eq!(
        reader
            .try_snapshot(&mut scratch, 0)
            .map_err(RefusalCode::code),
        Err(UCode::InvalidArgument)
    );
    assert_eq!(scratch, [0; 9]);
    let mut small = [7; 6];
    assert_eq!(
        reader
            .try_snapshot(&mut small, 1)
            .map_err(RefusalCode::code),
        Err(UCode::OutOfRange)
    );
    assert_eq!(small, [0; 6]);
    assert_eq!(reader.try_snapshot(&mut scratch, 1)?, 7);
    assert_eq!(scratch, *b"abcdefg\0\0");
    thread::scope(|s| {
        s.spawn(move || {
            assert_eq!(writer.try_publish(b"12345"), Ok(()));
        });
        for _ in 0..3 {
            scratch.fill(0x77);
            match reader.try_snapshot(&mut scratch, 1) {
                Ok(n) => {
                    let saw_old = n == 7 && scratch == *b"abcdefg\0\0";
                    let saw_new = n == 5 && scratch == *b"12345\0\0\0\0";
                    assert!(saw_old || saw_new);
                }
                Err(e) => {
                    assert_eq!(e.code(), UCode::Aborted);
                    assert_eq!(scratch, [0; 9]);
                }
            }
        }
    });
    assert_eq!(reader.try_snapshot(&mut scratch, 1)?, 5);
    assert_eq!(scratch, *b"12345\0\0\0\0");
    Ok(())
}

#[test]
fn counter_reader_cannot_observe_a_torn_carry() -> Result<(), RefusalCode> {
    let start = u64::from(u32::MAX);
    let counter = PortableCounter64::new(start);
    let issued = AtomicU32::new(0);
    thread::scope(|s| {
        s.spawn(|| match counter.try_issue_nonzero() {
            Ok(n) => {
                assert_eq!(n, start);
                issued.store(1, Ordering::Release);
            }
            Err(e) => assert_eq!(e.code(), UCode::Aborted),
        });
        match counter.try_load() {
            Ok(n) => assert!(n == start || n == 1u64 << 32),
            Err(e) => assert_eq!(e.code(), UCode::Aborted),
        }
    });
    assert_eq!(
        counter.try_load()?,
        start.wrapping_add(u64::from(issued.load(Ordering::Acquire)))
    );
    Ok(())
}

#[test]
fn revocation_closes_admission_before_drain() -> Result<(), RefusalCode> {
    let fence = RevokeFence::new();
    let first = fence.try_enter()?;
    thread::scope(|s| {
        s.spawn(|| {
            fence.revoke();
            assert!(!fence.is_quiescent());
        });
        if let Ok(extra) = fence.try_enter() {
            drop(extra);
        }
    });
    assert_eq!(
        fence.try_enter().err().map(RefusalCode::code),
        Some(UCode::FailedPrecondition)
    );
    drop(first);
    assert!(fence.is_quiescent());
    assert!(fence.take_wake_debt());
    assert!(!fence.take_wake_debt());
    Ok(())
}

struct Count<'a>(&'a Cell<usize>);
impl Drop for Count<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().wrapping_add(1));
    }
}

fn confirm<T>(owner: core::pin::Pin<&PinnedForeignOwner<T>>) {
    owner.mark_foreign_disabled();
    owner.mark_callbacks_joined();
    owner.mark_samples_returned();
    owner.mark_device_completed();
}

#[test]
fn pinned_owner_destroys_once_and_preserves_unconfirmed_handles() -> Result<(), RefusalCode> {
    let drops = Cell::new(0);
    {
        let owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Box::new(Count(
            &drops
        ))));
        let active = owner.as_ref().enter()?;
        assert_eq!(active.get().0.get(), 0);
        owner.as_ref().revoke();
        assert!(!owner.as_ref().is_quiescent());
        assert_eq!(
            owner.as_ref().enter().err().map(RefusalCode::code),
            Some(UCode::FailedPrecondition)
        );
        drop(active);
        assert!(owner.as_ref().is_quiescent());
        assert!(owner.as_ref().take_wake_debt());
        assert!(!owner.as_ref().take_wake_debt());
        owner.as_ref().confirm_and_destroy(TeardownBarriers::ALL)?;
        assert!(owner.as_ref().is_destroyed());
        assert_eq!(drops.get(), 1);
        assert_eq!(
            owner.as_ref().try_destroy().map_err(RefusalCode::code),
            Err(UCode::FailedPrecondition)
        );
        assert!(!format!("{owner:?}").contains("Count"));
    }
    drop(PinnedForeignOwner::new_unregistered(Count(&drops)));
    assert_eq!(drops.get(), 1);
    Ok(())
}

#[test]
fn panicking_destructor_cannot_be_reentered() {
    struct Fails<'a>(&'a Cell<usize>);
    impl Drop for Fails<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get().wrapping_add(1));
            std::panic::resume_unwind(Box::new(()));
        }
    }
    let calls = Cell::new(0);
    let owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Fails(&calls)));
    owner.as_ref().revoke();
    confirm(owner.as_ref());
    let result = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
        owner.as_ref().try_destroy()
    }));
    assert!(result.is_err());
    assert!(owner.as_ref().is_destroyed());
    assert_eq!(
        owner.as_ref().try_destroy().map_err(RefusalCode::code),
        Err(UCode::FailedPrecondition)
    );
    assert_eq!(calls.get(), 1);
}

#[test]
fn static_spsc_doorbells_static_once_uninit_and_zero_arc_owner() -> Result<(), RefusalCode> {
    use core::mem::MaybeUninit;
    use core::pin::Pin;

    static STATIC_RING: StaticOnce<SpscRing<4, Align64>> = StaticOnce::new(SpscRing::new());
    let ring = STATIC_RING.try_take()?;
    let (mut tx, mut rx) = ring.split();
    assert!(tx.try_push_notify(101).map_err(CustodyRefused::abandon)?);
    assert!(!tx.try_push_notify(102).map_err(CustodyRefused::abandon)?);
    assert!(!tx.try_push_notify(103).map_err(CustodyRefused::abandon)?);
    assert!(!tx.try_push_notify(104).map_err(CustodyRefused::abandon)?);
    let refused = tx
        .try_push_notify(105)
        .err()
        .ok_or(RefusalCode::from_code(UCode::Internal).expect("nonzero"))?;
    assert_eq!(refused.error().code(), UCode::ResourceExhausted);
    assert_eq!(refused.into_inner(), 105);
    assert_eq!(rx.try_pop_notify(), Some((101, true)));
    assert_eq!(rx.try_pop_notify(), Some((102, false)));
    assert_eq!(rx.try_pop_notify(), Some((103, false)));
    assert_eq!(rx.try_pop_notify(), Some((104, false)));
    assert_eq!(rx.try_pop_notify(), None);

    static UNINIT_SLOT: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
    let val = UNINIT_SLOT.try_init_with(|| 0x1234_5678)?;
    assert_eq!(*val, 0x1234_5678);
    assert_eq!(
        UNINIT_SLOT.try_init_with(|| 0).err().map(RefusalCode::code),
        Some(UCode::FailedPrecondition)
    );

    static OWNER: PinnedForeignOwner<u32> = PinnedForeignOwner::new_uninitialized();
    let pinned = Pin::static_ref(&OWNER);
    assert_eq!(
        pinned.enter().err().map(RefusalCode::code),
        Some(UCode::FailedPrecondition)
    );
    pinned.try_install(77).map_err(CustodyRefused::abandon)?;
    {
        let guard = pinned.enter()?;
        assert_eq!(*guard, 77);
        assert_eq!(*guard.get(), 77);
    }
    pinned.revoke();
    let mut b = TeardownBarriers::EMPTY;
    assert!(b.is_empty());
    b |= TeardownBarriers::FOREIGN_DISABLED | TeardownBarriers::CALLBACKS_JOINED;
    b |= TeardownBarriers::SAMPLES_RETURNED | TeardownBarriers::DEVICE_COMPLETED;
    assert!(b.is_all());
    pinned.confirm_and_destroy(b)?;
    assert!(pinned.is_destroyed());
    assert_eq!(
        pinned.enter().err().map(RefusalCode::code),
        Some(UCode::FailedPrecondition)
    );
    Ok(())
}

#[test]
fn seqlock_nocas_snapshot_word_zero_lockfree_counter_and_slot_pool() -> Result<(), RefusalCode> {
    static MAILBOX: StaticOnce<SeqLockCopy<65, Align64>> = StaticOnce::new(SeqLockCopy::new());
    let channel = MAILBOX.try_take()?;
    let (mut writer, reader) = channel.split();
    let mut snap = CacheAligned::<_, Align64>::new([0u8; 256]);
    assert_eq!(snap.as_ptr().align_offset(64), 0);
    assert_eq!(
        reader
            .try_snapshot(&mut snap[..], 4)
            .map_err(RefusalCode::code),
        Err(UCode::FailedPrecondition)
    );
    writer.try_publish_single_writer_nocas(b"ish-nocas-snapshot")?;
    let mut stamp = None;
    assert_eq!(
        reader.try_snapshot_if_newer(&mut stamp, &mut snap[..], 2)?,
        Some(18)
    );
    assert_eq!(&snap[..18], b"ish-nocas-snapshot");
    assert_eq!(
        reader.try_snapshot_if_newer(&mut stamp, &mut snap[..], 2)?,
        None
    );
    writer.try_publish(b"updated-cas")?;
    assert_eq!(
        reader.try_snapshot_if_newer(&mut stamp, &mut snap[..], 2)?,
        Some(11)
    );
    assert_eq!(&snap[..11], b"updated-cas");

    let mut guard_buf = [0xCCu8; 80];
    volatile_zero(&mut guard_buf[3..67]);
    assert!(guard_buf[..3].iter().all(|b| *b == 0xCC));
    assert!(guard_buf[3..67].iter().all(|b| *b == 0));
    assert!(guard_buf[67..].iter().all(|b| *b == 0xCC));

    let counter = PortableCounter64::new(u64::from(u32::MAX));
    thread::scope(|s| {
        let t_reader = s.spawn(|| counter.try_load());
        let t_issuer = s.spawn(|| counter.try_issue_nonzero());
        let load_a = counter.try_load();
        let load_b = t_reader.join().expect("reader thread");
        let issued = t_issuer.join().expect("issuer thread");
        assert_eq!(issued, Ok(u64::from(u32::MAX)));
        for r in [load_a, load_b] {
            match r {
                Ok(v) => assert!(v == u64::from(u32::MAX) || v == (1u64 << 32)),
                Err(e) => assert_eq!(e.code(), UCode::Aborted),
            }
        }
    });
    assert_eq!(counter.try_load()?, 1u64 << 32);

    static POOL: StaticOnce<SpscSlotPool<4, 64, Align64>> = StaticOnce::new(SpscSlotPool::new());
    let pool = POOL.try_take()?;
    let (mut tx, mut rx) = pool.split();
    thread::scope(|s| {
        s.spawn(move || {
            for seq in 0..16u32 {
                let mut slot = loop {
                    if let Ok(w) = tx.try_claim() {
                        break w;
                    }
                    thread::yield_now();
                };
                let written = slot.write_bytes(&seq.to_le_bytes()).expect("write");
                let _ = slot.commit_notify(written).expect("commit");
            }
        });
        for expected in 0..16u32 {
            let slot = loop {
                if let Some(r) = rx.try_receive() {
                    break r;
                }
                thread::yield_now();
            };
            assert_eq!(slot.as_bytes(), &expected.to_le_bytes());
            slot.release();
        }
    });
    drop(rx);
    assert_eq!(pool.ready_len(), 0);
    Ok(())
}

#[test]
fn shared_split_and_failed_envelope_recycling() -> Result<(), up_binding_core::SettledCommitError> {
    use up_binding_core::Exposure;
    let pool = SpscSlotPool::<1, 32>::new();
    let setup = up_core::route_setup!(DirectTrustedSealed, Bidirectional, 8, 8);
    let (mut tx, rx) = pool.try_split()?;
    assert_eq!(
        pool.try_split().err(),
        Some(RefusalCode::FAILED_PRECONDITION)
    );
    drop(rx);
    assert_eq!(
        pool.try_split().err(),
        Some(RefusalCode::FAILED_PRECONDITION)
    );
    let claim = tx.try_claim()?;
    let base = claim.base_addr();
    let mut env = claim.envelope(&setup, 8, Some(4))?;
    env.write_metadata(b"password")?;
    let err = env
        .commit_no_prefix()
        .expect_err("required payload omitted");
    assert_eq!(err.exposure(), Exposure::NotExposed);
    assert_eq!(pool.ready_len(), 0);
    let mut slot = tx.try_claim()?;
    assert_eq!(slot.base_addr(), base);
    assert_eq!(slot.as_mut_slice(), &[0; 32]);
    slot.write_and_commit(b"wheel")?;
    drop(tx);
    let (tx, mut rx) = pool.try_split()?;
    drop(tx);
    assert_eq!(
        pool.try_split().err(),
        Some(RefusalCode::FAILED_PRECONDITION)
    );
    let read = rx.try_receive().ok_or(RefusalCode::DATA_LOSS)?;
    assert_eq!(read.as_bytes(), b"wheel");
    read.release();
    drop(rx);
    let (mut tx, _) = pool.try_split()?;
    assert_eq!(tx.try_claim()?.as_mut_slice(), &[0; 32]);
    Ok(())
}
