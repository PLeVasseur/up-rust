// SPDX-License-Identifier: Apache-2.0
//! Geometry, checked byte access, deployment capacity and native descriptor checks.
#![forbid(unsafe_code)]

use core::error::Error;
use up_core::platform::{
    extent_fits, read_u16, read_u32, read_u48, read_u64, u32_to_usize, u64_to_usize, usize_to_u32,
    usize_to_u64, write_u16, write_u32, write_u48, write_u64, CapacityProfile, Endian,
    NativeAbiDescriptor, PowerOfTwoAlign, TargetProfile, WordWidth,
};

const LE32: TargetProfile = TargetProfile {
    width: WordWidth::Bits32,
    endian: Endian::Little,
};
const BE64: TargetProfile = TargetProfile {
    width: WordWidth::Bits64,
    endian: Endian::Big,
};

#[test]
fn host_and_checked_conversions() {
    let host = TargetProfile::HOST;
    assert_eq!(host.width.bits(), usize::BITS);
    assert_eq!(host.width.address_max(), usize_to_u64(usize::MAX));
    assert_eq!(host.width.object_max(), isize::MAX as u64);
    assert_eq!(host.endian.is_little(), cfg!(target_endian = "little"));
    assert_eq!(
        Endian::from_little_endian(host.endian.is_little()),
        host.endian
    );
    for n in [0, 1, u32::MAX] {
        assert_eq!(usize_to_u32(u32_to_usize(n)), Some(n));
    }
    for n in [0, 1, 0xffff_ffff, 1 << 32, u64::MAX] {
        assert_eq!(u64_to_usize(n), usize::try_from(n).ok());
    }
    assert_eq!(usize_to_u32(usize::MAX), u32::try_from(usize::MAX).ok());
}

#[test]
fn mathematical_one_past_end_is_allowed() {
    for width in [LE32.width, BE64.width] {
        let last = width.address_max();
        assert!(!extent_fits(width, 0, 0));
        assert!(extent_fits(width, last, 0));
        assert!(extent_fits(width, last, 1));
        assert!(!extent_fits(width, last, 2));
        assert!(extent_fits(width, 1, width.object_max()));
        assert!(!extent_fits(width, 1, width.alignment_max()));
    }
    assert!(extent_fits(LE32.width, 0xffff_fff0, 16));
    assert!(!extent_fits(LE32.width, 0xffff_fff0, 17));
    assert!(!extent_fits(LE32.width, 1 << 32, 0));
    assert!(extent_fits(BE64.width, 1, 1 << 31));
}

#[test]
fn alignment_limits_and_overflow() -> Result<(), &'static str> {
    for invalid in [0, 3, 63, u32::MAX] {
        assert_eq!(PowerOfTwoAlign::new(invalid), None);
    }
    for bit in 0..32 {
        let n = 1u32 << bit;
        let a = PowerOfTwoAlign::new(n).ok_or("power of two")?;
        assert_eq!(a.bytes(), n);
        assert!(a.sum_is_aligned_u64(u64::MAX, 1));
        assert_eq!(a.round_up_usize(1), Some(u32_to_usize(n)));
        assert_eq!(a.round_up_u64(u64::from(n)), Some(u64::from(n)));
        assert_eq!(a.round_up_u64(u64::MAX), (n == 1).then_some(u64::MAX));
        assert_eq!(a.round_up_usize(usize::MAX), (n == 1).then_some(usize::MAX));
    }
    let a = PowerOfTwoAlign::new(64).ok_or("alignment 64")?;
    assert!(!a.sum_is_aligned_u64(u64::MAX, 2));
    assert_eq!(a.round_up_u64(65), Some(128));
    assert_eq!(a.round_up_usize(65), Some(128));
    assert_eq!(a.round_up_u64(u64::MAX - 63), Some(u64::MAX - 63));
    Ok(())
}

#[test]
fn exact_byte_order_and_unchanged_neighbors() {
    for e in [Endian::Little, Endian::Big] {
        let mut out = [0xaa; 10];
        assert!(write_u64(e, &mut out, 1, 1030));
        let expected = if e.is_little() {
            [0xaa, 6, 4, 0, 0, 0, 0, 0, 0, 0xaa]
        } else {
            [0xaa, 0, 0, 0, 0, 0, 0, 4, 6, 0xaa]
        };
        assert_eq!(out, expected);
        assert_eq!(read_u64(e, &out, 1), Some(1030));
        let mut out = [0xaa; 8];
        assert!(write_u48(e, &mut out, 1, 0x0102_0304_0506));
        assert_eq!(
            out,
            if e.is_little() {
                [0xaa, 6, 5, 4, 3, 2, 1, 0xaa]
            } else {
                [0xaa, 1, 2, 3, 4, 5, 6, 0xaa]
            }
        );
        assert_eq!(read_u48(e, &out, 1), Some(0x0102_0304_0506));
        assert!(write_u48(e, &mut out, 1, 0xffff_ffff_ffff));
        assert_eq!(read_u48(e, &out, 1), Some(0xffff_ffff_ffff));
        assert!(write_u32(e, &mut out, 3, 0x1122_3344));
        assert_eq!(read_u32(e, &out, 3), Some(0x1122_3344));
        assert!(write_u16(e, &mut out, 5, 0x5678));
        assert_eq!(read_u16(e, &out, 5), Some(0x5678));
        assert_eq!(
            out,
            if e.is_little() {
                [0xaa, 255, 255, 68, 51, 120, 86, 0xaa]
            } else {
                [0xaa, 255, 255, 17, 34, 86, 120, 0xaa]
            }
        );
    }
}

#[test]
fn rejected_writes_are_atomic() {
    for e in [Endian::Little, Endian::Big] {
        let mut out = [0x5a; 8];
        for at in [7, usize::MAX] {
            assert_eq!(read_u16(e, &out, at), None);
            assert!(!write_u16(e, &mut out, at, 0));
            assert_eq!(read_u32(e, &out, at), None);
            assert!(!write_u32(e, &mut out, at, 0));
            assert_eq!(read_u48(e, &out, at), None);
            assert!(!write_u48(e, &mut out, at, 0));
            assert_eq!(read_u64(e, &out, at), None);
            assert!(!write_u64(e, &mut out, at, 0));
        }
        assert!(!write_u48(e, &mut out, 1, 1 << 48));
        assert!(!write_u48(e, &mut out, 1, u64::MAX));
        assert_eq!(out, [0x5a; 8]);
    }
}

#[test]
fn capacity_profile_fits_on_checks_every_boundary() {
    let base = CapacityProfile {
        token: 512,
        trace: 128,
        slots: 2,
        slot_bytes: 32,
        listeners: 0,
        waiters: 0,
        stack_bytes: 4096,
    };
    for valid in [
        base,
        CapacityProfile {
            slots: 0,
            slot_bytes: 0,
            ..base
        },
    ] {
        for target in [LE32, BE64] {
            assert!(valid.fits_on(target));
        }
    }
    let mutate = |f: fn(&mut CapacityProfile)| {
        let mut p = base;
        f(&mut p);
        p
    };
    let cases: [(CapacityProfile, bool, bool); 13] = [
        (mutate(|p| p.stack_bytes = 0), false, false),
        (mutate(|p| p.slots = 0), false, false),
        (mutate(|p| p.slot_bytes = 0), false, false),
        (mutate(|p| p.token = 0x8000_0000), false, true),
        (mutate(|p| p.trace = 0x8000_0000), false, true),
        (
            mutate(|p| {
                p.slots = 0x8000_0000;
                p.slot_bytes = 1;
            }),
            false,
            true,
        ),
        (
            mutate(|p| {
                p.slots = 1;
                p.slot_bytes = 0x8000_0000;
            }),
            false,
            true,
        ),
        (mutate(|p| p.stack_bytes = 0x8000_0000), false, true),
        (mutate(|p| p.listeners = 0x8000_0000), false, true),
        (mutate(|p| p.waiters = 0x8000_0000), false, true),
        (mutate(|p| p.token = 0x7fff_ffff), false, true),
        (mutate(|p| p.slots = 1 << 26), false, true),
        (
            mutate(|p| {
                p.slots = u32::MAX;
                p.slot_bytes = u32::MAX;
            }),
            false,
            false,
        ),
    ];
    for (profile, expected_32, expected_64) in cases {
        assert_eq!(profile.fits_on(LE32), expected_32);
        assert_eq!(profile.fits_on(BE64), expected_64);
    }
}

#[test]
fn native_admission_checks_every_boundary_and_zst() -> Result<(), Box<dyn Error>> {
    let a8 = PowerOfTwoAlign::new(8).ok_or("alignment 8")?;
    let a4 = PowerOfTwoAlign::new(4).ok_or("alignment 4")?;
    let be32 = TargetProfile {
        endian: Endian::Big,
        ..LE32
    };
    let d = NativeAbiDescriptor {
        layout_id: 4,
        generation: 1,
        size_bytes: 8,
        initialized_bytes: 8,
        align: a8,
        endian: Endian::Big,
        width: WordWidth::Bits32,
        native_abi: Some(7),
    };

    assert!(d.admits_on(be32, 8, a8, a8));
    assert!(d.agrees(&d));
    assert!(!d.agrees(&NativeAbiDescriptor { align: a4, ..d }));
    assert!(!d.agrees(&NativeAbiDescriptor {
        native_abi: None,
        ..d
    }));
    let large = PowerOfTwoAlign::new(8192).ok_or("alignment 8192")?;
    let cap = PowerOfTwoAlign::new(4096).ok_or("route cap")?;
    let wide = NativeAbiDescriptor {
        size_bytes: 8192,
        initialized_bytes: 8192,
        align: large,
        ..d
    };
    assert!(!wide.admits_on(be32, 8192, large, cap));
    assert!(wide.admits_on(be32, 8192, large, large));

    // ZST descriptors admit both zero-length and positive-length slots, but reject partial init.
    let zst_desc = NativeAbiDescriptor {
        size_bytes: 0,
        initialized_bytes: 0,
        ..d
    };
    assert!(zst_desc.admits_on(be32, 0, a8, a8));
    assert!(zst_desc.admits_on(be32, 8, a8, a8));
    assert!(!NativeAbiDescriptor {
        size_bytes: 0,
        initialized_bytes: 1,
        ..d
    }
    .admits_on(be32, 8, a8, a8));

    let m = |f: fn(&mut NativeAbiDescriptor)| {
        let mut x = d;
        f(&mut x);
        x
    };
    let refused_cases = [
        (m(|x| x.layout_id = 0), be32, 8u64, a8, a8),
        (m(|x| x.generation = 0), be32, 8, a8, a8),
        (m(|x| x.initialized_bytes = 7), be32, 8, a8, a8),
        (
            m(|x| {
                x.size_bytes = 12;
                x.initialized_bytes = 12;
            }),
            be32,
            16,
            a8,
            a8,
        ),
        (d, be32, 0, a8, a8),
        (d, be32, 7, a8, a8),
        (
            m(|x| {
                x.size_bytes = 0x8000_0000;
                x.initialized_bytes = 0x8000_0000;
            }),
            be32,
            0x8000_0000,
            a8,
            a8,
        ),
        (d, BE64, 8, a8, a8),
        (d, LE32, 8, a8, a8),
        (d, be32, 8, a4, a8),
        (d, be32, 8, a8, a4),
        (m(|x| x.native_abi = Some(0)), be32, 8, a8, a8),
    ];

    for (desc, target, slot_len, slot_align, route_cap) in refused_cases {
        assert!(!desc.admits_on(target, slot_len, slot_align, route_cap));
    }
    Ok(())
}
