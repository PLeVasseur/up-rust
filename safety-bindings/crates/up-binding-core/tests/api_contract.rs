// SPDX-License-Identifier: Apache-2.0
//! What callers may rely on: traits, sizes, custody and redaction. Each public type is listed by hand.
#![forbid(unsafe_code)]

use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::Hash;
use core::mem::size_of;
use up_binding_core::{
    read_header, read_header_into, AdmissionError, AlignedSlots, DisjointSlotStorage, SlotCustody,
    SlotLayout, SlotStorage, Snapshot, StaticOnce, WriterTrust,
};
use up_core::frame::TransportOrigin;
use up_core::transport::{CommitRefused, DeliveryError, HandoffRefused, ReturnRefused};
use up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_core::{UAttributes, UAttributesRef, UCode, UStatusCode, WireFormatId};

/// Fails to compile unless each type meets every listed bound.
macro_rules! assert_impl {
    ($($ty:ty),+ $(,)? => $($bound:tt)+) => {
        const _: () = {
            const fn check<T: $($bound)+>() {}
            $(check::<$ty>();)+
        };
    };
}

/// Fails to compile (E0283 or E0790) if the type implements the trait: two blanket impls then apply
/// and `_` is ambiguous.
macro_rules! assert_not_impl {
    ($($ty:ty),+ $(,)? => $bound:path) => {
        $(const _: () = {
            trait Ambiguous<Tag> {
                fn check() {}
            }
            struct Implemented;
            impl<T: ?Sized> Ambiguous<()> for T {}
            impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
            let _ = <$ty as Ambiguous<_>>::check;
        };)+
    };
}

type Custody = SlotCustody<AlignedSlots<2, 64>, 2>;

assert_impl!(
    WriterTrust, SlotLayout, AdmissionError, Snapshot<64>, AlignedSlots<2, 64>, Custody
    => Send + Sync + Debug
);
assert_impl!(WriterTrust, SlotLayout, AdmissionError => Copy + PartialEq + Eq);
assert_impl!(WriterTrust => Hash);
assert_impl!(AdmissionError => Display + Error);
assert_impl!(Snapshot<64>, AlignedSlots<2, 64> => Default);
// Memory and custody have one owner.
assert_not_impl!(Snapshot<64>, AlignedSlots<2, 64>, AlignedSlots<2, 512>, Custody => Clone);
assert_not_impl!(Snapshot<64>, AlignedSlots<2, 64>, AlignedSlots<2, 512>, Custody => Copy);

const _: () = assert!(size_of::<SlotLayout>() <= 64);
const _: fn(&Snapshot<64>) -> Option<&[u8]> = Snapshot::payload;
/// The memory can be static.
static SLOTS: AlignedSlots<2, 64> = AlignedSlots::new();

#[test]
fn slots_are_aligned_and_apart() -> Result<(), &'static str> {
    let (first, second) = (SLOTS.slot(0).ok_or("0")?, SLOTS.slot(1).ok_or("1")?);
    assert_eq!((first.len(), second.len()), (64, 64));
    assert_eq!(first.as_ptr().align_offset(SLOTS.align()), 0);
    assert_eq!(second.as_ptr().align_offset(SLOTS.align()), 0);
    assert!(!core::ptr::eq(first, second));
    assert!(SLOTS.slot(2).is_none());

    // Zero, odd, and large slot lengths preserve alignment and are not rounded.
    let zero = AlignedSlots::<2, 0>::new();
    assert_eq!(zero.slot(0).ok_or("z0")?.len(), 0);
    assert_eq!(zero.slot(1).ok_or("z1")?.as_ptr().align_offset(64), 0);

    let odd = AlignedSlots::<3, 65>::new();
    let last = odd.slot(2).ok_or("2")?;
    assert_eq!((last.len(), last.as_ptr().align_offset(64)), (65, 0));

    let large = AlignedSlots::<2, 512>::new();
    let last_large = large.slot(1).ok_or("l1")?;
    assert_eq!(
        (last_large.len(), last_large.as_ptr().align_offset(64)),
        (512, 0)
    );
    Ok(())
}

#[test]
fn debug_shows_no_payload() -> Result<(), UStatusCode> {
    let (mut left, mut right) = (Snapshot::<8>::new(), Snapshot::<8>::new());
    left.capture(Some(b"left"))?;
    right.capture(Some(b"RGHT"))?;
    assert_ne!(left.payload(), right.payload());
    assert_eq!(format!("{left:?}"), format!("{right:?}"));

    let mut memory = AlignedSlots::<2, 64>::new();
    let empty = format!("{memory:?}");
    if let Some(slot) = memory.slot_mut(0) {
        slot.fill(b'x');
    }
    assert_eq!(format!("{memory:?}"), empty);
    let custody = Custody::new(TransportOrigin(1), memory);
    assert!(!format!("{custody:?}").contains("120"));
    // Custody starts with memory that is all zero, verified via the safe wipe check and quiescent reclaim.
    assert!(custody.verify_free_slots_wiped());
    let reclaimed = custody.into_storage().map_err(|(code, _)| code)?;
    assert_eq!(reclaimed.slot(0), Some(&[0; 64][..]));
    Ok(())
}

mod platform_contract {
    use super::*;
    use up_binding_core::platform::*;

    assert_impl!(
        RegionSpec, RegionDescriptor, ClockDomain, ReadFault, DrawFault,
        EntropyUse, CoherentCacheToken
        => Copy + Eq + Hash + Send + Sync + Debug
    );
    assert_not_impl!(CoherentCacheToken => Default);
    assert_impl!(ReadFault, DrawFault => Error + Display);
    assert_not_impl!(CommitRefused, ReturnRefused, HandoffRefused, DeliveryError => Error);
    assert_impl!(
        SpscRing<2>, Producer<'static, 2>, Consumer<'static, 2>, SeqLockCopy<3>,
        SeqLockReader<'static, 3>, PortableCounter64, RevokeFence, Active<'static>,
        PinnedForeignOwner<u32>, StaticOnce<AlignedSlots<2, 64>>
        => Send + Sync + Debug
    );
    assert_impl!(SeqLockReader<'static, 3> => Copy + Clone);
    assert_impl!(
        SeqLockWriter<'static, 3>, UninitWriteCursor<'static>
        => Send + Debug
    );
    assert_not_impl!(
        SeqLockWriter<'static, 3>, UninitWriteCursor<'static>,
        ForeignReadGrant, OwnedReadMapping<()>, VerifiedRawSpan<'static>
        => Sync
    );
    assert_not_impl!(
        UninitWriteCursor<'static>, ForeignReadGrant, OwnedReadMapping<()>, SpscRing<2>,
        Producer<'static, 2>, Consumer<'static, 2>, SeqLockCopy<3>, SeqLockWriter<'static, 3>,
        PortableCounter64, RevokeFence, Active<'static>, PinnedForeignOwner<u32>,
        StaticOnce<AlignedSlots<2, 64>>
        => Clone
    );
    assert_not_impl!(PinnedForeignOwner<u32> => Unpin);
    assert_impl!(VerifiedRawSpan<'static> => Copy + Debug);
    assert_not_impl!(ForeignReadGrant, OwnedReadMapping<()>, VerifiedRawSpan<'static> => Send);

    const _: fn(&(dyn ClockProvider + '_), ClockDomain) -> Result<u64, ReadFault> =
        |c, d| c.read(d);
    assert_impl!(AlignedSlots<2, 64> => DisjointSlotStorage);

    #[test]
    fn slot_round_up_and_end_are_independently_checked() -> Result<(), UStatusCode> {
        use up_core::frame::AdmissionPath;
        use up_core::{RouteDirection, RouteSetup};
        let setup = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            8,
            32,
        )?;
        assert_eq!(
            SlotLayout::new(&setup, 9, Some(16), 32)?.payload_offset(),
            16
        );
        assert!(SlotLayout::new(&setup, 9, Some(16), 31).is_err());
        assert!(SlotLayout::new(&setup, usize::MAX, None, usize::MAX).is_err());
        let aligned = usize::MAX.wrapping_sub(7);
        assert!(SlotLayout::new(&setup, aligned, Some(8), usize::MAX).is_err());
        Ok(())
    }

    #[test]
    fn codec_raw_zero_decode_errors_fail_closed_to_internal() {
        struct StatusCodec {
            decode_err: UStatusCode,
        }
        impl USerializedWireCore for StatusCodec {
            type Message = UAttributes<16, 16>;
            fn wire_format(&self) -> WireFormatId {
                WireFormatId(7)
            }
            fn encode(&self, _: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
                let Some(first) = out.first_mut() else {
                    return Err(UStatusCode::from_code(UCode::ResourceExhausted));
                };
                *first = 0x5A;
                Ok(1)
            }
            fn decode_into(&self, _: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
                let _ =
                    out.copy_from_raw_ref(&UAttributesRef::empty().with_token(b"partial-secret"));
                Err(self.decode_err)
            }
        }
        impl USerializedWireOwned for StatusCodec {
            fn decode(&self, _: &[u8]) -> Result<Self::Message, UStatusCode> {
                Err(self.decode_err)
            }
        }

        let zero_codec = StatusCodec {
            decode_err: UCode::Ok.into(),
        };
        let internal = Err(UStatusCode::from_code(UCode::Internal));
        let mut out = UAttributes::<16, 16>::empty_raw();
        assert_eq!(
            read_header(&zero_codec, &[0x5A], Some(4)).err(),
            internal.err()
        );
        assert_eq!(
            read_header_into(&zero_codec, &[0x5A], Some(4), &mut out),
            internal
        );
        assert_eq!(out, UAttributes::<16, 16>::empty_raw());

        let nonzero_codec = StatusCodec {
            decode_err: UCode::DataLoss.into(),
        };
        let data_loss = Err(UStatusCode::from_code(UCode::DataLoss));
        assert_eq!(
            read_header(&nonzero_codec, &[0x5A], Some(4)).err(),
            data_loss.err()
        );
        assert_eq!(
            read_header_into(&nonzero_codec, &[0x5A], Some(4), &mut out),
            data_loss
        );
        assert_eq!(out, UAttributes::<16, 16>::empty_raw());
    }
}
