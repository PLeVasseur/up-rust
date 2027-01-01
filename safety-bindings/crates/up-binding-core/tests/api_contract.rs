// SPDX-License-Identifier: Apache-2.0
//! Public API contract: traits, sizes, custody, and redaction across all `up-binding-core` modules.
#![forbid(unsafe_code)]

mod common;

use common::{assert_impl, assert_not_impl, trusted_setup};
use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::Hash;
use core::mem::size_of;
use up_binding_core::frame::{FrameSlices, FrameSlicesUninit};
use up_binding_core::local::{
    read_frame_into, read_header, read_header_into, write_header, AdmissionError, AlignedSlots,
    SlotCustody, SlotStorage,
};
use up_binding_core::platform::{
    Active, ActiveRef, Align1, Align128, Align16, Align32, Align4, Align64, Alignment,
    CacheAligned, ClockDomain, ClockProvider, CoherentCacheToken, Consumer, DrawFault, EntropyUse,
    MappedRange, MappingAccess, PinnedForeignOwner, PortableCounter64, Producer, ReadFault,
    RegionDescriptor, RevokeFence, SeqLockCopy, SeqLockReader, SeqLockWriter, SeqStamp, SlotRead,
    SlotRx, SlotTx, SlotWrite, SpscRing, SpscSlotPool, StaticOnce, TeardownBarriers, WriteError,
    ALIGN_1, ALIGN_128, ALIGN_16, ALIGN_32, ALIGN_4, ALIGN_64,
};
use up_binding_core::{
    Clearable, CustodyRefused, FrameExtents, FrameLayout, MappedArena,
    PinnedForeignOwner as RootPinnedForeignOwner, PublishError,
    RegionDescriptor as RootRegionDescriptor, ResultCustodyExt, RevokeFence as RootRevokeFence,
    RxBacking as RootRxBacking, RxPin as RootRxPin, ScrubRef, Scrubbing, SlotWriter, Snapshot,
    StaticOnce as RootStaticOnce, TeardownBarriers as RootTeardownBarriers,
    TxBacking as RootTxBacking, TxEnvelope as RootTxEnvelope, WriteError as RootWriteError,
    WriterTrust,
};
use up_core::frame::TransportOrigin;
use up_core::transport::{CommitRefused, DeliveryError, HandoffRefused, ReturnRefused};
use up_core::wire::USerializedWireCore;
use up_core::{RefusalCode, UAttributes, UAttributesRef, UCode, UStatusCode, WireFormatId};

type Custody = SlotCustody<AlignedSlots<2, 64>, 2>;

assert_impl!(
    WriterTrust, FrameLayout, FrameExtents, RegionDescriptor, CoherentCacheToken,
    AdmissionError, ClockDomain, ReadFault, DrawFault, EntropyUse, TeardownBarriers, SeqStamp,
    MappingAccess, Align1, Align4, Align16, Align32, Align64, Align128
    => Copy + PartialEq + Eq + Hash + Send + Sync + Debug
);
const _: () = {
    let _ = core::mem::size_of::<RootRegionDescriptor>();
    let _ = core::mem::size_of::<RootWriteError<RefusalCode>>();
    let _ = core::mem::size_of::<RootPinnedForeignOwner<u32>>();
    let _ = core::mem::size_of::<RootRevokeFence>();
    let _ = core::mem::size_of::<RootStaticOnce<u32>>();
    let _ = core::mem::size_of::<RootTeardownBarriers>();
    fn _check_traits<A: ResultCustodyExt<(), RefusalCode>, B: RootRxBacking, C: RootTxBacking>() {
        let _ = (
            core::marker::PhantomData::<A>,
            core::marker::PhantomData::<RootRxPin<B>>,
            core::marker::PhantomData::<RootTxEnvelope<C>>,
        );
    }
};
assert_impl!(TeardownBarriers => Default);
assert_impl!(MappedRange => Copy + PartialEq + Eq + Hash + Debug);
assert_impl!(WriteError<u32>, WriteError<RefusalCode> => Copy + PartialEq + Eq + Hash + Send + Sync + Debug);
assert_impl!(WriteError<RefusalCode> => Error);
assert_impl!(Align1, Align4, Align16, Align32, Align64, Align128 => Alignment + Default);
assert_impl!(CacheAligned<u32>, CacheAligned<u32, Align32> => Send + Sync + Debug + Default + PartialEq + Eq);
assert_impl!(
    Snapshot<64>,
    AlignedSlots<2, 64>, AlignedSlots<2, 32, Align32>, AlignedSlots<2, 128, Align128>,
    Custody, SpscRing<2>, SpscRing<4, Align4>, SpscRing<4, Align32>, SpscRing<4, Align128>,
    Producer<'static, 2>, Consumer<'static, 2>,
    Producer<'static, 4, Align32>, Consumer<'static, 4, Align32>,
    SeqLockCopy<3>, SeqLockCopy<65, Align64>,
    SeqLockReader<'static, 3>, SeqLockReader<'static, 65, Align64>,
    SpscSlotPool<4, 64>, SpscSlotPool<2, 32, Align32>,
    PortableCounter64, RevokeFence, Active<'static>, ActiveRef<'static, u32>,
    PinnedForeignOwner<u32>, StaticOnce<AlignedSlots<2, 64>>,
    StaticOnce<core::mem::MaybeUninit<u32>>,
    MappedArena<()>, CustodyRefused<RefusalCode, u32>, PublishError<u32>,
    ScrubRef<'static, [u8; 32]>, Scrubbing<[u8; 64]>
    => Send + Sync + Debug
);
assert_impl!(FrameSlices<'static>, FrameSlicesUninit<'static> => Debug);
assert_impl!(AdmissionError, ReadFault, DrawFault => Display + Error);
assert_impl!(CustodyRefused<RefusalCode, u32>, PublishError<u32>, WriteError<RefusalCode> => Display);
assert_impl!(CustodyRefused<RefusalCode, u32> => PartialEq + Eq);
assert_impl!(SlotRead<'static, 'static, 4, 64> => core::ops::Deref<Target = [u8]> + RootRxBacking);
assert_impl!(
    Snapshot<64>, AlignedSlots<2, 64>, AlignedSlots<2, 32, Align32>,
    SpscRing<4, Align64>,
    SeqLockCopy<3>, SeqLockCopy<65, Align64>, SpscSlotPool<4, 64>
    => Default
);
assert_impl!(SeqLockReader<'static, 3>, SeqLockReader<'static, 65, Align64> => Copy + Clone);
assert_impl!(
    SeqLockWriter<'static, 3>, SeqLockWriter<'static, 65, Align64>,
    SlotTx<'static, 4, 64>, SlotRx<'static, 4, 64>,
    SlotWrite<'static, 'static, 4, 64>, SlotRead<'static, 'static, 4, 64>,
    SlotWriter<'static>
    => Send + Debug
);
assert_impl!(
    [u8; 32], up_core::attributes::TokenBuf<32>, up_core::profiles::CompactAttributes,
    up_core::profiles::CompactFrame, up_core::uuid::SafetySeed74, up_core::uuid::SafetyIdIssuer, Snapshot<64>
    => Clearable
);

assert_not_impl!(
    CustodyRefused<RefusalCode, u32>, CustodyRefused<UStatusCode, u32>, PublishError<u32>,
    CommitRefused, ReturnRefused, HandoffRefused, DeliveryError
    => Error
);
assert_not_impl!(
    CustodyRefused<RefusalCode, u32>, PublishError<u32>,
    Snapshot<64>, AlignedSlots<2, 64>, AlignedSlots<2, 512>, Custody,
    SlotWriter<'static>, MappedArena<()>, SpscRing<2>, Producer<'static, 2>, Consumer<'static, 2>,
    SeqLockCopy<3>, SeqLockWriter<'static, 3>, SpscSlotPool<4, 64>,
    SlotTx<'static, 4, 64>, SlotRx<'static, 4, 64>,
    SlotWrite<'static, 'static, 4, 64>, SlotRead<'static, 'static, 4, 64>,
    PortableCounter64, RevokeFence, Active<'static>, ActiveRef<'static, u32>,
    PinnedForeignOwner<u32>, StaticOnce<AlignedSlots<2, 64>>,
    StaticOnce<core::mem::MaybeUninit<u32>>,
    ScrubRef<'static, [u8; 32]>, Scrubbing<[u8; 64]>
    => Clone
);
assert_not_impl!(
    CustodyRefused<RefusalCode, u32>, Snapshot<64>, AlignedSlots<2, 64>, Custody, SlotWriter<'static>, Active<'static>, ActiveRef<'static, u32>, Scrubbing<[u8; 64]>
    => Copy
);
assert_not_impl!(CoherentCacheToken => Default);
assert_not_impl!(
    SeqLockWriter<'static, 3>, SeqLockWriter<'static, 65, Align64>,
    SlotTx<'static, 4, 64>, SlotRx<'static, 4, 64>,
    SlotWrite<'static, 'static, 4, 64>, SlotRead<'static, 'static, 4, 64>,
    SlotWriter<'static>
    => Sync
);
assert_not_impl!(PinnedForeignOwner<u32> => Unpin);
assert_not_impl!(MappedArena<core::cell::Cell<u8>>, MappedRange => Sync);
assert_not_impl!(MappedArena<core::ptr::NonNull<u8>>, MappedRange => Send);

const _: () = assert!(size_of::<FrameLayout>() <= 64);
const _: fn(&Snapshot<64>) -> Option<&[u8]> = Snapshot::payload;
const _: fn(&(dyn ClockProvider + '_), ClockDomain) -> Result<u64, ReadFault> = |c, d| c.read(d);

static SLOTS: AlignedSlots<2, 64> = AlignedSlots::new();

#[test]
fn slots_are_aligned_and_apart() -> Result<(), &'static str> {
    let first = SLOTS.slot(0).ok_or("first aligned slot missing")?;
    let second = SLOTS.slot(1).ok_or("second aligned slot missing")?;
    assert_eq!(first.len(), 64);
    assert_eq!(second.len(), 64);
    assert_eq!(first.as_ptr().align_offset(SLOTS.align()), 0);
    assert_eq!(second.as_ptr().align_offset(SLOTS.align()), 0);
    assert!(!core::ptr::eq(first, second));
    assert!(SLOTS.slot(2).is_none());

    let zero: AlignedSlots<2, 0> = AlignedSlots::new();
    assert_eq!(
        zero.slot(0).ok_or("first zero-length slot missing")?.len(),
        0
    );
    assert_eq!(
        zero.slot(1)
            .ok_or("second zero-length slot missing")?
            .as_ptr()
            .align_offset(64),
        0
    );

    let odd: AlignedSlots<3, 65> = AlignedSlots::new();
    let last = odd.slot(2).ok_or("last odd-sized slot missing")?;
    assert_eq!(last.len(), 65);
    assert_eq!(last.as_ptr().align_offset(64), 0);

    let m7: AlignedSlots<2, 32, Align32> = AlignedSlots::new();
    assert_eq!(m7.slot_len(), 32);
    assert_eq!(m7.align(), 32);
    assert_eq!(
        m7.slot(1)
            .ok_or("second 32-byte aligned slot missing")?
            .as_ptr()
            .align_offset(32),
        0
    );

    let dma128: AlignedSlots<2, 128, Align128> = AlignedSlots::new();
    assert_eq!(dma128.slot_len(), 128);
    assert_eq!(dma128.align(), 128);
    assert_eq!(
        dma128
            .slot(1)
            .ok_or("second 128-byte aligned slot missing")?
            .as_ptr()
            .align_offset(128),
        0
    );

    let large: AlignedSlots<2, 512> = AlignedSlots::new();
    let last_large = large.slot(1).ok_or("second large slot missing")?;
    assert_eq!(last_large.len(), 512);
    assert_eq!(last_large.as_ptr().align_offset(64), 0);
    Ok(())
}

#[test]
fn debug_shows_no_payload_or_retained_secret() -> Result<(), UStatusCode> {
    let (mut left, mut right) = (Snapshot::<8>::new(), Snapshot::<8>::new());
    left.capture(Some(b"left"))?;
    right.capture(Some(b"RGHT"))?;
    assert_ne!(left.payload(), right.payload());
    assert_eq!(format!("{left:?}"), format!("{right:?}"));
    left.clear_scrub();
    assert_eq!(left.payload(), None);

    let secret = CustodyRefused::new(
        RefusalCode::from_code(UCode::InvalidArgument).expect("nonzero"),
        "SECRET_TOKEN_XYZ",
    );
    assert!(!format!("{secret:?}").contains("SECRET_TOKEN_XYZ"));
    assert!(!format!("{secret}").contains("SECRET_TOKEN_XYZ"));
    assert_eq!(secret.into_inner(), "SECRET_TOKEN_XYZ");

    let mut memory: AlignedSlots<2, 64> = AlignedSlots::new();
    let empty = format!("{memory:?}");
    if let Some(slot) = memory.slot_mut(0) {
        slot.fill(b'x');
    }
    assert_eq!(format!("{memory:?}"), empty);
    let custody = Custody::new(TransportOrigin(1), memory);
    assert!(!format!("{custody:?}").contains("120"));
    assert!(custody.verify_free_slots_wiped());
    let reclaimed = custody.into_storage().map_err(CustodyRefused::abandon)?;
    assert_eq!(reclaimed.slot(0), Some(&[0; 64][..]));
    Ok(())
}

#[test]
fn aligned_layout_rejects_oversized_capacity() -> Result<(), UStatusCode> {
    let setup = trusted_setup(8, 32)?;
    assert_eq!(
        FrameLayout::for_aligned_slot(&setup, 0, None, usize::MAX),
        Err(RefusalCode::INVALID_ARGUMENT)
    );
    Ok(())
}

#[test]
fn frame_layout_round_up_extents_and_ceiling_checks() -> Result<(), UStatusCode> {
    let setup = trusted_setup(8, 32)?;
    let layout = FrameLayout::for_aligned_slot(&setup, 9, Some(16), 32).expect("fits");
    assert_eq!(layout.payload_offset(), 16);
    let extents: FrameExtents = layout.extents();
    assert_eq!(
        FrameLayout::verify_received(&setup, 0x1000, 32, extents),
        Ok(layout)
    );
    let invalid = Err(RefusalCode::INVALID_ARGUMENT);
    assert_eq!(
        FrameLayout::for_aligned_slot(&setup, 9, Some(16), 31),
        invalid
    );
    assert_eq!(
        FrameLayout::for_aligned_slot(&setup, usize::MAX, None, isize::MAX as usize),
        invalid
    );
    let aligned = usize::MAX.wrapping_sub(7);
    assert_eq!(
        FrameLayout::for_aligned_slot(&setup, aligned, Some(8), isize::MAX as usize),
        invalid
    );
    assert_eq!(FrameLayout::open(&setup, 0, 32, 0, 8, Some(8)), invalid);
    assert_eq!(
        FrameLayout::open(&setup, usize::MAX - 15, 16, 0, 8, Some(0)),
        invalid
    );
    assert_eq!(
        FrameLayout::check_disjoint_header(0x1000, 40, 0x1028, 64),
        Ok(())
    );
    assert_eq!(
        FrameLayout::check_disjoint_header(0x1000, 40, 0x1020, 64),
        Err(RefusalCode::INVALID_ARGUMENT)
    );
    Ok(())
}

#[test]
fn codec_raw_zero_decode_errors_fail_closed_to_internal() {
    let mut out = UAttributes::<16, 16>::empty_raw();
    let mut out_frame = up_core::FrameMeta::<16, 16>::empty_raw();
    for (decode_err, expected) in [
        (UCode::Ok.into(), UStatusCode::INTERNAL),
        (UCode::DataLoss.into(), UStatusCode::DATA_LOSS),
    ] {
        let codec = common::ProbeStatusWire::<16, 16> { decode_err };
        assert_eq!(read_header(&codec, &[0x5A], Some(4)).err(), Some(expected));
        assert_eq!(
            read_header_into(&codec, &[0x5A], Some(4), &mut out),
            Err(expected)
        );
        assert_eq!(out, UAttributes::<16, 16>::empty_raw());
        assert_eq!(
            read_frame_into(&codec, &[0x5A], Some(4), &mut out_frame),
            Err(expected)
        );
        assert_eq!(out_frame, up_core::FrameMeta::<16, 16>::empty_raw());
    }
}

#[test]
fn write_header_scrubs_slot_on_refusal_and_read_frame_into_validates_in_place() {
    use up_core::profiles::{EcuAttributes, EcuFrame};
    use up_core::{EncodingId, MethodAddress, ReplyAddress, UUri, UUID};

    struct FixedHeaderCodec {
        id: UUID,
        reply: UUri,
        method: UUri,
        fail_decode: bool,
        encoded_calls: core::cell::Cell<u32>,
    }
    impl USerializedWireCore for FixedHeaderCodec {
        type Message = EcuAttributes;
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(5)
        }
        fn encode(&self, _: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
            self.encoded_calls.set(self.encoded_calls.get() + 1);
            if out.len() < 12 {
                return Err(UCode::ResourceExhausted.into());
            }
            out[..12].copy_from_slice(b"SECRET-TOKEN");
            Ok(12)
        }
        fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
            let reply = ReplyAddress::new(&self.reply).map_err(|_| UCode::InvalidArgument)?;
            let method = MethodAddress::new(&self.method).map_err(|_| UCode::InvalidArgument)?;
            let mut view = UAttributesRef::request(self.id, reply, method, 1_000)
                .map_err(|_| UCode::InvalidArgument)?;
            view.encoding = Some(EncodingId(1));
            view.token = Some(b"secret-tok");
            out.copy_from_raw_ref(&view)
                .map_err(|_| UCode::ResourceExhausted)?;
            if self.fail_decode || bytes != b"SECRET-TOKEN" {
                return Err(UCode::DataLoss.into());
            }
            Ok(())
        }
    }

    let reply: UUri = "/10AB/1/1/0".parse().expect("valid reply");
    let method: UUri = "/10AB/2/1/1".parse().expect("valid method");
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0009);
    let mut view = UAttributesRef::request(
        id,
        ReplyAddress::new(&reply).expect("reply"),
        MethodAddress::new(&method).expect("method"),
        1_000,
    )
    .expect("req");
    view.encoding = Some(EncodingId(1));
    view.token = Some(b"secret-tok");
    let frame = EcuFrame::for_len(&view, Some(16), WireFormatId(5)).expect("frame");
    let setup = trusted_setup(16, 64).expect("setup");

    let codec = FixedHeaderCodec {
        id,
        reply: reply.clone(),
        method: method.clone(),
        fail_decode: false,
        encoded_calls: core::cell::Cell::new(0),
    };
    let mut small_slot = [0xAAu8; 20];
    assert_eq!(
        write_header(&codec, &setup, &frame, &mut small_slot),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(codec.encoded_calls.get(), 1);
    assert_eq!(small_slot, [0u8; 20]);

    let mut good_slot = CacheAligned::<_, Align16>::new([0xCCu8; 48]);
    let layout = write_header(&codec, &setup, &frame, &mut good_slot[..]).expect("fits");
    assert_eq!(layout.metadata_len(), 12);
    assert_eq!(layout.payload_offset(), 16);
    assert_eq!(&good_slot[..12], b"SECRET-TOKEN");
    assert_eq!(&good_slot[12..], &[0u8; 36]);

    let mut decoded_frame = EcuFrame::empty_raw();
    read_frame_into(
        &codec,
        &good_slot[..layout.metadata_len()],
        layout.payload_len(),
        &mut decoded_frame,
    )
    .expect("decodes in place without scratch");
    assert_eq!(decoded_frame, frame);

    let invalid_id_codec = FixedHeaderCodec {
        id: UUID::from_words(0x0190_0000_0000_4abc, 0x8000_0000_0000_0009),
        reply: reply.clone(),
        method: method.clone(),
        fail_decode: false,
        encoded_calls: core::cell::Cell::new(0),
    };
    assert_eq!(
        read_frame_into(
            &invalid_id_codec,
            &good_slot[..layout.metadata_len()],
            layout.payload_len(),
            &mut decoded_frame,
        ),
        Err(UStatusCode::from_code(UCode::InvalidArgument))
    );
    assert_eq!(decoded_frame, EcuFrame::empty_raw());

    read_frame_into(
        &codec,
        &good_slot[..layout.metadata_len()],
        layout.payload_len(),
        &mut decoded_frame,
    )
    .expect("repopulate");
    let bad_codec = FixedHeaderCodec {
        id,
        reply,
        method,
        fail_decode: true,
        encoded_calls: core::cell::Cell::new(0),
    };
    assert_eq!(
        read_frame_into(
            &bad_codec,
            &good_slot[..layout.metadata_len()],
            layout.payload_len(),
            &mut decoded_frame,
        ),
        Err(UStatusCode::from_code(UCode::DataLoss))
    );
    assert_eq!(decoded_frame, EcuFrame::empty_raw());
}

#[test]
fn dma_aligned_descriptor_line_disjoint_align_markers_and_clean_admission_display() {
    assert_eq!(ALIGN_1.bytes(), 1);
    assert_eq!(ALIGN_4.bytes(), 4);
    assert_eq!(ALIGN_16.bytes(), 16);
    assert_eq!(ALIGN_32.bytes(), 32);
    assert_eq!(ALIGN_64.bytes(), 64);
    assert_eq!(ALIGN_128.bytes(), 128);

    let data = RegionDescriptor::try_dma_aligned(4, 32, ALIGN_32, ALIGN_64).expect("dma desc");
    assert_eq!(data.stride, 64);
    assert_eq!(data.align, ALIGN_32);
    assert_eq!(data.line(), Some(ALIGN_64));
    assert!(data.is_geometry_valid());

    let ring_disjoint = RegionDescriptor::new(4, 16, 64, ALIGN_64)
        .with_identity(1, 1, 1, 256)
        .with_line(Some(ALIGN_64));
    assert!(data.is_line_disjoint(&ring_disjoint, ALIGN_64));
    assert!(ring_disjoint.is_line_disjoint(&data, ALIGN_64));

    let a32 = RegionDescriptor::new(1, 32, 32, ALIGN_32);
    let b32 = RegionDescriptor::new(1, 32, 32, ALIGN_32).with_identity(1, 1, 1, 32);
    assert!(!a32.is_line_disjoint(&b32, ALIGN_64));
    assert!(a32.is_line_disjoint(&b32, ALIGN_32));

    let other_backing = RegionDescriptor::new(1, 32, 32, ALIGN_32).with_identity(2, 1, 1, 0);
    assert!(a32.is_line_disjoint(&other_backing, ALIGN_64));

    let missing = AdmissionError::SlotSpanMismatch {
        slot: 2,
        expected: 64,
        actual: None,
    }
    .to_string();
    assert!(!missing.contains("None"));
    assert!(missing.contains("slot missing"));
    let mismatch = AdmissionError::SlotSpanMismatch {
        slot: 1,
        expected: 64,
        actual: Some(32),
    }
    .to_string();
    assert!(!mismatch.contains("Some("));
    assert!(mismatch.contains("observed 32 bytes"));

    for (got, want) in [
        (
            UStatusCode::from(ReadFault::Unavailable),
            UStatusCode::UNAVAILABLE,
        ),
        (
            UStatusCode::from(ReadFault::Range),
            UStatusCode::OUT_OF_RANGE,
        ),
        (
            UStatusCode::from(ReadFault::Rollback),
            UStatusCode::FAILED_PRECONDITION,
        ),
        (
            UStatusCode::from(DrawFault::ShortRead),
            UStatusCode::INVALID_ARGUMENT,
        ),
        (
            UStatusCode::from(DrawFault::Unhealthy),
            UStatusCode::FAILED_PRECONDITION,
        ),
    ] {
        assert_eq!(got, want);
    }
    assert_eq!(
        RefusalCode::from(ReadFault::Unavailable),
        RefusalCode::UNAVAILABLE
    );
    assert_eq!(
        RefusalCode::from(ReadFault::Range),
        RefusalCode::OUT_OF_RANGE
    );
    assert_eq!(
        RefusalCode::from(DrawFault::ShortRead),
        RefusalCode::INVALID_ARGUMENT
    );
}
