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
        Ok(core::array::from_fn(|i| i as u8))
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
    assert_eq!((desc.stride, desc.line()), (64, None));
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

    let base_spec = RegionSpec {
        backing: 1,
        mapping: 2,
        generation: 3,
        offset: 0,
        slots: 2,
        slot_len: 8,
        stride: 8,
        align: align4,
    };
    let make = |spec| RegionDescriptor::from_spec(spec).with_line(Some(align8));
    assert_eq!(make(base_spec).validate_geometry(), Ok(()));
    for spec in [
        RegionSpec {
            generation: 0,
            ..base_spec
        },
        RegionSpec {
            slots: 0,
            ..base_spec
        },
        RegionSpec {
            slot_len: 0,
            stride: 0,
            ..base_spec
        },
        RegionSpec {
            stride: 4,
            ..base_spec
        },
        RegionSpec {
            stride: 10,
            ..base_spec
        },
        RegionSpec {
            offset: 4,
            ..base_spec
        },
        RegionSpec {
            stride: 12,
            ..base_spec
        },
        RegionSpec {
            stride: usize::MAX - 7,
            ..base_spec
        },
        RegionSpec {
            slots: 1,
            stride: (isize::MAX as usize).wrapping_add(1),
            ..base_spec
        },
        RegionSpec {
            offset: u64::MAX - 7,
            ..base_spec
        },
    ] {
        let bad = make(spec);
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
        SpscRing::<0>::try_new().err().map(RefusalCode::code),
        Some(UCode::InvalidArgument)
    );
    assert!(SpscRing::<3>::try_new().is_err());
    let mut ring = SpscRing::<2>::try_new()?;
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
    assert!(SeqLockCopy::<0>::try_new().is_err());
    let mut empty = SeqLockCopy::<1>::try_new()?;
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
        assert!(writer.try_publish(b"x").is_err());
        writer.try_publish(b"")?;
        assert_eq!(reader.try_snapshot(&mut [], 1), Ok(0));
    }
    let mut seq = SeqLockCopy::<3>::try_new()?;
    let (mut writer, reader) = seq.split();
    writer.try_publish(b"abcdefg")?;
    assert!(writer.try_publish(b"123456789").is_err());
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
        let mut owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Box::new(Count(
            &drops
        ))));
        let active = owner.as_ref().try_enter()?;
        owner.as_ref().revoke();
        drop(active);
        owner.as_ref().revoke();
        confirm(owner.as_ref());
        owner.as_mut().try_destroy()?;
        assert_eq!(drops.get(), 1);
        assert!(owner.as_mut().try_destroy().is_err());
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
    let mut owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Fails(&calls)));
    owner.as_ref().revoke();
    confirm(owner.as_ref());
    let result = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
        owner.as_mut().try_destroy()
    }));
    assert!(result.is_err());
    assert!(owner.as_mut().try_destroy().is_err());
    assert_eq!(calls.get(), 1);
}
