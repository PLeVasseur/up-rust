// SPDX-License-Identifier: Apache-2.0
//! Geometry, checked byte access, deployment capacity and native descriptor checks.
#![forbid(unsafe_code)]

use core::error::Error;
use std::collections::HashSet;
use up_core::platform::{
    extent_fits, read_u16, read_u32, read_u48, read_u64, u32_to_usize, u64_to_usize, usize_to_u32,
    usize_to_u64, write_u16, write_u32, write_u48, write_u64, CapacityFitError, CapacityProfile,
    Endian, NativeAbiDescriptor, NativeAdmissionError, NativeLayoutError, PowerOfTwoAlign,
    TargetProfile, WordWidth,
};
use up_core::{validate_layout, UpNativeLayout};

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

struct BigWord;
impl UpNativeLayout for BigWord {
    const LAYOUT_ID: u32 = 4;
    const GENERATION: u32 = 1;
    const LITTLE_ENDIAN: bool = false;
    const SIZE: usize = 8;
    const INITIALIZED: usize = 8;
    const ALIGN: usize = 8;
}

#[test]
fn capacity_profile_check_fits_on_distinguishes_every_failure() {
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
            assert_eq!(valid.check_fits_on(target), Ok(()));
            assert!(valid.fits_on(target));
        }
    }
    let cases = [
        (
            CapacityProfile {
                stack_bytes: 0,
                ..base
            },
            Err(CapacityFitError::ZeroStackBudget),
            Err(CapacityFitError::ZeroStackBudget),
        ),
        (
            CapacityProfile { slots: 0, ..base },
            Err(CapacityFitError::UnpairedSlotDimensions),
            Err(CapacityFitError::UnpairedSlotDimensions),
        ),
        (
            CapacityProfile {
                slot_bytes: 0,
                ..base
            },
            Err(CapacityFitError::UnpairedSlotDimensions),
            Err(CapacityFitError::UnpairedSlotDimensions),
        ),
        (
            CapacityProfile {
                token: 0x8000_0000,
                ..base
            },
            Err(CapacityFitError::TokenExceedsObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                trace: 0x8000_0000,
                ..base
            },
            Err(CapacityFitError::TraceExceedsObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                slots: 0x8000_0000,
                slot_bytes: 1,
                ..base
            },
            Err(CapacityFitError::SlotsExceedObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                slots: 1,
                slot_bytes: 0x8000_0000,
                ..base
            },
            Err(CapacityFitError::SlotBytesExceedObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                stack_bytes: 0x8000_0000,
                ..base
            },
            Err(CapacityFitError::StackExceedsObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                listeners: 0x8000_0000,
                ..base
            },
            Err(CapacityFitError::ListenersExceedObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                waiters: 0x8000_0000,
                ..base
            },
            Err(CapacityFitError::WaitersExceedObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                token: 0x7fff_ffff,
                ..base
            },
            Err(CapacityFitError::CombinedTextExceedsObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                slots: 1 << 26,
                ..base
            },
            Err(CapacityFitError::ArenaExceedsObjectMax),
            Ok(()),
        ),
        (
            CapacityProfile {
                slots: u32::MAX,
                slot_bytes: u32::MAX,
                ..base
            },
            Err(CapacityFitError::SlotsExceedObjectMax),
            Err(CapacityFitError::ArenaExceedsObjectMax),
        ),
    ];
    for (profile, expected_32, expected_64) in cases {
        let diag_32 = profile.check_fits_on(LE32);
        assert_eq!(diag_32, expected_32);
        assert_eq!(profile.fits_on(LE32), diag_32.is_ok());
        let diag_64 = profile.check_fits_on(BE64);
        assert_eq!(diag_64, expected_64);
        assert_eq!(profile.fits_on(BE64), diag_64.is_ok());
    }
}

macro_rules! decl_layout {
    ($name:ident, $id:expr, $gen:expr, $le:expr, $size:expr, $init:expr, $align:expr) => {
        struct $name;
        impl UpNativeLayout for $name {
            const LAYOUT_ID: u32 = $id;
            const GENERATION: u32 = $gen;
            const LITTLE_ENDIAN: bool = $le;
            const SIZE: usize = $size;
            const INITIALIZED: usize = $init;
            const ALIGN: usize = $align;
        }
    };
}

#[test]
fn native_layout_try_from_layout_distinguishes_every_failure() {
    decl_layout!(ZeroId, 0, 1, true, 8, 8, 8);
    decl_layout!(ZeroGen, 4, 0, true, 8, 8, 8);
    decl_layout!(ZeroSize, 4, 1, true, 0, 0, 8);
    decl_layout!(PartialInit, 4, 1, true, 8, 4, 8);
    decl_layout!(ZeroAlign, 4, 1, true, 8, 8, 0);
    decl_layout!(OddAlign, 4, 1, true, 8, 8, 3);
    decl_layout!(UnalignedSize, 4, 1, true, 12, 12, 8);

    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<BigWord>(LE32, Some(7)).ok(),
        NativeAbiDescriptor::from_layout::<BigWord>(LE32, Some(7))
    );
    assert!(NativeAbiDescriptor::try_from_layout::<BigWord>(LE32, Some(7)).is_ok());

    let odd_err = NativeAbiDescriptor::try_from_layout::<OddAlign>(LE32, None);
    assert_eq!(odd_err, Err(NativeLayoutError::InvalidAlignment));
    assert_eq!(
        NativeAbiDescriptor::from_layout::<OddAlign>(LE32, None),
        None
    );

    #[cfg(target_pointer_width = "64")]
    {
        decl_layout!(HugeSize, 4, 1, true, 1usize << 32, 1usize << 32, 8);
        decl_layout!(HugeInit, 4, 1, true, 8, 1usize << 32, 8);
        decl_layout!(HugeAlign, 4, 1, true, 8, 8, 1usize << 32);

        // Geometry validator accepts (2^32, 2^32, 8), while NativeAbiDescriptor diagnoses u32 overflow.
        assert_eq!(validate_layout::<HugeSize>(1usize << 32, 8), Ok(()));
        let huge_err = NativeAbiDescriptor::try_from_layout::<HugeSize>(BE64, None);
        assert_eq!(huge_err, Err(NativeLayoutError::SizeOverflow));
        assert_ne!(huge_err, odd_err);
        assert_eq!(
            NativeAbiDescriptor::from_layout::<HugeSize>(BE64, None),
            None
        );

        assert_eq!(
            NativeAbiDescriptor::try_from_layout::<HugeInit>(BE64, None),
            Err(NativeLayoutError::InitializedOverflow)
        );
        assert_eq!(
            NativeAbiDescriptor::from_layout::<HugeInit>(BE64, None),
            None
        );

        assert_eq!(
            NativeAbiDescriptor::try_from_layout::<HugeAlign>(BE64, None),
            Err(NativeLayoutError::AlignmentOverflow)
        );
        assert_eq!(
            NativeAbiDescriptor::from_layout::<HugeAlign>(BE64, None),
            None
        );
    }

    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<ZeroId>(LE32, None),
        Err(NativeLayoutError::ZeroLayoutId)
    );
    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<ZeroGen>(LE32, None),
        Err(NativeLayoutError::ZeroGeneration)
    );
    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<ZeroSize>(LE32, None),
        Err(NativeLayoutError::ZeroSize)
    );
    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<PartialInit>(LE32, None),
        Err(NativeLayoutError::PartialInitialization)
    );
    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<ZeroAlign>(LE32, None),
        Err(NativeLayoutError::InvalidAlignment)
    );
    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<UnalignedSize>(LE32, None),
        Err(NativeLayoutError::SizeNotAligned)
    );
    assert_eq!(
        NativeAbiDescriptor::try_from_layout::<BigWord>(LE32, Some(0)),
        Err(NativeLayoutError::ZeroAbiTag)
    );
    assert_eq!(
        NativeAbiDescriptor::from_layout::<BigWord>(LE32, Some(0)),
        None
    );
}

#[test]
fn native_admission_check_distinguishes_every_failure() -> Result<(), Box<dyn Error>> {
    let d = NativeAbiDescriptor::try_from_layout::<BigWord>(LE32, Some(7))?;
    let be32 = TargetProfile {
        endian: Endian::Big,
        ..LE32
    };
    let a8 = d.align;
    let a4 = PowerOfTwoAlign::new(4).ok_or("alignment 4")?;

    assert_eq!(d.check_admits_on(be32, 8, a8, a8), Ok(()));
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
    assert_eq!(
        wide.check_admits_on(be32, 8192, large, cap),
        Err(NativeAdmissionError::AlignmentExceedsRoute)
    );
    assert!(wide.admits_on(be32, 8192, large, large));

    let cases = [
        (
            NativeAbiDescriptor { layout_id: 0, ..d },
            be32,
            8u64,
            a8,
            a8,
            NativeAdmissionError::ZeroLayoutId,
        ),
        (
            NativeAbiDescriptor { generation: 0, ..d },
            be32,
            8,
            a8,
            a8,
            NativeAdmissionError::ZeroGeneration,
        ),
        (
            NativeAbiDescriptor {
                size_bytes: 0,
                initialized_bytes: 0,
                ..d
            },
            be32,
            8,
            a8,
            a8,
            NativeAdmissionError::ZeroSize,
        ),
        (
            NativeAbiDescriptor {
                initialized_bytes: 7,
                ..d
            },
            be32,
            8,
            a8,
            a8,
            NativeAdmissionError::PartialInitialization,
        ),
        (
            NativeAbiDescriptor {
                size_bytes: 12,
                initialized_bytes: 12,
                ..d
            },
            be32,
            16,
            a8,
            a8,
            NativeAdmissionError::SizeNotAligned,
        ),
        (d, be32, 0, a8, a8, NativeAdmissionError::ZeroSlotBudget),
        (d, be32, 7, a8, a8, NativeAdmissionError::SizeExceedsSlot),
        (
            NativeAbiDescriptor {
                size_bytes: 0x8000_0000,
                initialized_bytes: 0x8000_0000,
                ..d
            },
            be32,
            0x8000_0000,
            a8,
            a8,
            NativeAdmissionError::SizeExceedsObjectMax,
        ),
        (d, BE64, 8, a8, a8, NativeAdmissionError::WordWidthMismatch),
        (d, LE32, 8, a8, a8, NativeAdmissionError::EndianMismatch),
        (
            d,
            be32,
            8,
            a4,
            a8,
            NativeAdmissionError::AlignmentExceedsSlot,
        ),
        (
            d,
            be32,
            8,
            a8,
            a4,
            NativeAdmissionError::AlignmentExceedsRoute,
        ),
        (
            NativeAbiDescriptor {
                native_abi: Some(0),
                ..d
            },
            be32,
            8,
            a8,
            a8,
            NativeAdmissionError::ZeroAbiTag,
        ),
    ];

    for (desc, target, slot_len, slot_align, route_cap, expected) in cases {
        let diag = desc.check_admits_on(target, slot_len, slot_align, route_cap);
        assert_eq!(diag, Err(expected));
        assert_eq!(
            desc.admits_on(target, slot_len, slot_align, route_cap),
            diag.is_ok()
        );
    }
    Ok(())
}

#[test]
fn native_abi_errors_display_hash_and_implement_error() {
    fn check<T: Error + Copy + Eq + core::hash::Hash>(errors: &[T]) {
        let set: HashSet<T> = errors.iter().copied().collect();
        assert_eq!(set.len(), errors.len());
        let texts: Vec<String> = errors.iter().map(ToString::to_string).collect();
        for (index, (error, text)) in errors.iter().zip(&texts).enumerate() {
            assert!(!text.is_empty());
            assert!(error.source().is_none());
            assert!(!texts.iter().skip(index + 1).any(|other| other == text));
        }
    }

    check(&[
        NativeLayoutError::ZeroLayoutId,
        NativeLayoutError::ZeroGeneration,
        NativeLayoutError::ZeroSize,
        NativeLayoutError::SizeOverflow,
        NativeLayoutError::InitializedOverflow,
        NativeLayoutError::PartialInitialization,
        NativeLayoutError::AlignmentOverflow,
        NativeLayoutError::InvalidAlignment,
        NativeLayoutError::SizeNotAligned,
        NativeLayoutError::ZeroAbiTag,
    ]);

    check(&[
        NativeAdmissionError::ZeroLayoutId,
        NativeAdmissionError::ZeroGeneration,
        NativeAdmissionError::ZeroSize,
        NativeAdmissionError::PartialInitialization,
        NativeAdmissionError::SizeNotAligned,
        NativeAdmissionError::ZeroSlotBudget,
        NativeAdmissionError::SizeExceedsSlot,
        NativeAdmissionError::SizeExceedsObjectMax,
        NativeAdmissionError::WordWidthMismatch,
        NativeAdmissionError::EndianMismatch,
        NativeAdmissionError::AlignmentExceedsTarget,
        NativeAdmissionError::AlignmentExceedsSlot,
        NativeAdmissionError::AlignmentExceedsRoute,
        NativeAdmissionError::ZeroAbiTag,
    ]);

    check(&[
        CapacityFitError::ZeroStackBudget,
        CapacityFitError::UnpairedSlotDimensions,
        CapacityFitError::TokenExceedsObjectMax,
        CapacityFitError::TraceExceedsObjectMax,
        CapacityFitError::SlotsExceedObjectMax,
        CapacityFitError::SlotBytesExceedObjectMax,
        CapacityFitError::StackExceedsObjectMax,
        CapacityFitError::ListenersExceedObjectMax,
        CapacityFitError::WaitersExceedObjectMax,
        CapacityFitError::CombinedTextExceedsObjectMax,
        CapacityFitError::ArenaExceedsObjectMax,
    ]);
}
