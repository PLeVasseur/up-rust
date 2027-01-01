// SPDX-License-Identifier: Apache-2.0
//! Public API contract: traits, sizes, custody, redaction, and `up-core` composition across all
//! `up-binding-core` modules.
#![forbid(unsafe_code)]

mod common;

use common::{assert_impl, assert_not_impl, trusted_setup, U32BeCodec, XorTagEnvelope};
use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::Hash;
use core::mem::size_of;
use core::pin::Pin;
use up_binding_core::frame::{FrameSlices, FrameSlicesUninit};
use up_binding_core::platform::{
    Active, ActiveRef, Align1, Align128, Align16, Align32, Align4, Align64, Align8, Alignment,
    AtomicMappedArena, CacheAligned, ClockDomain, ClockProvider, CoherentCacheToken, Consumer,
    DrawFault, EntropyUse, MappedRange, MappingAccess, PinnedForeignOwner, PortableCounter64,
    Producer, ReadFault, RegionDescriptor, RevokeFence, SeqLockCopy, SeqLockReader, SeqLockWriter,
    SeqStamp, SlotRead, SlotRx, SlotTx, SlotWrite, SpscRing, SpscSlotPool, StaticOnce,
    TeardownBarriers, WriteError, ALIGN_1, ALIGN_128, ALIGN_16, ALIGN_32, ALIGN_4, ALIGN_64,
    ALIGN_8,
};
use up_binding_core::{
    AtomicMappedArena as RootAtomicMappedArena, Clearable, CustodyRefused, Exposure, FrameExtents,
    FrameLayout, MappedArena, PinnedForeignOwner as RootPinnedForeignOwner, PublishError,
    RegionDescriptor as RootRegionDescriptor, ResultCustodyExt, RevokeFence as RootRevokeFence,
    RxBacking as RootRxBacking, RxPin as RootRxPin, ScrubRef, Scrubbing, SettledCommitError,
    SharedAtomicMemory as RootSharedAtomicMemory, SlotWriter, Snapshot,
    StaticOnce as RootStaticOnce, TeardownBarriers as RootTeardownBarriers,
    TxBacking as RootTxBacking, TxEnvelope as RootTxEnvelope, WriteError as RootWriteError,
    WriterTrust, ZeroizeOnDrop,
};
use up_core::frame::TransportOrigin;
use up_core::profiles::CompactBus;
use up_core::time::{Entropy62, EpochMs, TtlMs};
use up_core::wire::NoEnvelope;
use up_core::{
    local_topic, local_uuri, route_setup, EncodingId, LeaseError, RefusalCode, RouteSpec, Rx,
    TopicAddress, Tx, UAttributes, UAttributesRef, UCode, UMessage, UStatusCode, UUri, UuidIssuer,
    WireFormatId,
};

assert_impl!(
    WriterTrust, FrameLayout, FrameExtents, RegionDescriptor, CoherentCacheToken,
    ClockDomain, ReadFault, DrawFault, EntropyUse, TeardownBarriers, SeqStamp,
    MappingAccess, Exposure, SettledCommitError,
    Align1, Align4, Align8, Align16, Align32, Align64, Align128
    => Copy + PartialEq + Eq + Hash + Send + Sync + Debug
);
const _: () = {
    let _ = core::mem::size_of::<RootRegionDescriptor>();
    let _ = core::mem::size_of::<RootWriteError<RefusalCode>>();
    let _ = core::mem::size_of::<RootPinnedForeignOwner<u32>>();
    let _ = core::mem::size_of::<RootRevokeFence>();
    let _ = core::mem::size_of::<RootStaticOnce<u32>>();
    let _ = core::mem::size_of::<RootTeardownBarriers>();
    let _ = core::mem::size_of::<RootAtomicMappedArena<()>>();
    fn _check_traits<
        A: ResultCustodyExt<(), RefusalCode>,
        B: RootRxBacking,
        C: RootTxBacking,
        D: RootSharedAtomicMemory,
    >() {
        let _ = (
            core::marker::PhantomData::<A>,
            core::marker::PhantomData::<RootRxPin<B>>,
            core::marker::PhantomData::<RootTxEnvelope<C>>,
            core::marker::PhantomData::<D>,
        );
    }
};
assert_impl!(TeardownBarriers => Default);
assert_impl!(MappedRange => Copy + PartialEq + Eq + Hash + Debug);
assert_impl!(WriteError<u32>, WriteError<RefusalCode> => Copy + PartialEq + Eq + Hash + Send + Sync + Debug);
assert_impl!(WriteError<RefusalCode>, ReadFault, DrawFault, SettledCommitError => Display + Error);
assert_impl!(Align1, Align4, Align8, Align16, Align32, Align64, Align128 => Alignment + Default);
assert_impl!(CacheAligned<u32>, CacheAligned<u32, Align32> => Send + Sync + Debug + Default + PartialEq + Eq);
assert_impl!(
    Snapshot<64>,
    SpscRing<2>, SpscRing<4, Align4>, SpscRing<4, Align32>, SpscRing<4, Align128>,
    Producer<'static, 2>, Consumer<'static, 2>,
    Producer<'static, 4, Align32>, Consumer<'static, 4, Align32>,
    SeqLockCopy<3>, SeqLockCopy<65, Align64>,
    SeqLockReader<'static, 3>, SeqLockReader<'static, 65, Align64>,
    SpscSlotPool<4, 64>, SpscSlotPool<2, 32, Align32>, SpscSlotPool<2, 64, Align8>,
    PortableCounter64, RevokeFence, Active<'static>, ActiveRef<'static, u32>,
    PinnedForeignOwner<u32>, StaticOnce<SpscSlotPool<2, 64>>,
    StaticOnce<core::mem::MaybeUninit<u32>>,
    MappedArena<()>, AtomicMappedArena<()>, CustodyRefused<RefusalCode, u32>, PublishError<u32>,
    ScrubRef<'static, [u8; 32]>, Scrubbing<[u8; 64]>, ZeroizeOnDrop<'static, [u8; 32]>
    => Send + Sync + Debug
);
assert_impl!(FrameSlices<'static>, FrameSlicesUninit<'static> => Debug);
assert_impl!(CustodyRefused<RefusalCode, u32>, PublishError<u32>, Exposure => Display);
assert_impl!(CustodyRefused<RefusalCode, u32> => PartialEq + Eq);
assert_impl!(SlotWrite<'static, 'static, 4, 64> => RootTxBacking);
assert_impl!(SlotRead<'static, 'static, 4, 64> => core::ops::Deref<Target = [u8]> + RootRxBacking);
assert_impl!(
    Snapshot<64>, SpscRing<4, Align64>,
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
    [u8; 32], up_core::attributes::TokenBuf<32>, up_core::attributes::TraceParent<64>,
    up_core::profiles::CompactAttributes, up_core::profiles::CompactFrame,
    up_core::uuid::SafetySeed74, up_core::uuid::SafetyIdIssuer, Snapshot<64>
    => Clearable
);
assert_impl!(
    Result<(), CustodyRefused<RefusalCode, u32>> => ResultCustodyExt<(), RefusalCode>
);
assert_impl!(
    Result<(), PublishError<u32>> => ResultCustodyExt<(), SettledCommitError>
);
assert_impl!(
    Result<(), LeaseError<u32>> => ResultCustodyExt<(), SettledCommitError>
);
assert_not_impl!(SettledCommitError => From<RefusalCode>);
assert_not_impl!(SettledCommitError => From<UStatusCode>);
assert_not_impl!(SettledCommitError => From<up_core::status::NonZeroStatusCode>);

assert_not_impl!(
    CustodyRefused<RefusalCode, u32>, CustodyRefused<UStatusCode, u32>, PublishError<u32>
    => Error
);
assert_not_impl!(
    CustodyRefused<RefusalCode, u32>, PublishError<u32>,
    Snapshot<64>, SlotWriter<'static>, MappedArena<()>, AtomicMappedArena<()>,
    SpscRing<2>, Producer<'static, 2>, Consumer<'static, 2>,
    SeqLockCopy<3>, SeqLockWriter<'static, 3>, SpscSlotPool<4, 64>,
    SlotTx<'static, 4, 64>, SlotRx<'static, 4, 64>,
    SlotWrite<'static, 'static, 4, 64>, SlotRead<'static, 'static, 4, 64>,
    PortableCounter64, RevokeFence, Active<'static>, ActiveRef<'static, u32>,
    PinnedForeignOwner<u32>, StaticOnce<SpscSlotPool<2, 64>>,
    StaticOnce<core::mem::MaybeUninit<u32>>,
    ScrubRef<'static, [u8; 32]>, Scrubbing<[u8; 64]>, ZeroizeOnDrop<'static, [u8; 32]>
    => Clone
);
assert_not_impl!(
    CustodyRefused<RefusalCode, u32>, Snapshot<64>, SlotWriter<'static>,
    Active<'static>, ActiveRef<'static, u32>, Scrubbing<[u8; 64]>,
    ZeroizeOnDrop<'static, [u8; 32]>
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
assert_not_impl!(
    MappedArena<core::cell::Cell<u8>>,
    AtomicMappedArena<core::cell::Cell<u8>>,
    MappedRange
    => Sync
);
assert_not_impl!(
    MappedArena<core::ptr::NonNull<u8>>,
    AtomicMappedArena<core::ptr::NonNull<u8>>,
    MappedRange
    => Send
);

const _: () = assert!(size_of::<FrameLayout>() <= 64);
const _: fn(&Snapshot<64>) -> Option<&[u8]> = Snapshot::payload;
const _: fn(&(dyn ClockProvider + '_), ClockDomain) -> Result<u64, ReadFault> = |c, d| c.read(d);

#[test]
fn debug_shows_no_payload_or_retained_secret() -> Result<(), UStatusCode> {
    let (mut left, mut right) = (Snapshot::<8>::new(), Snapshot::<8>::new());
    left.capture(Some(b"left"))?;
    right.capture(Some(b"RGHT"))?;
    assert_ne!(left.payload(), right.payload());
    assert_eq!(format!("{left:?}"), format!("{right:?}"));
    left.clear_scrub();
    assert_eq!(left.payload(), None);

    let secret = CustodyRefused::from_refusal(
        RefusalCode::from_code(UCode::InvalidArgument).expect("nonzero"),
        "SECRET_TOKEN_XYZ",
    );
    assert!(!format!("{secret:?}").contains("SECRET_TOKEN_XYZ"));
    assert!(!format!("{secret}").contains("SECRET_TOKEN_XYZ"));
    assert_eq!(secret.into_inner(), "SECRET_TOKEN_XYZ");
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
fn spsc_pool_composes_with_up_core_wire_codec_envelope_and_tx_rx_loopback(
) -> Result<(), UStatusCode> {
    let pool = SpscSlotPool::<2, 64, Align8>::new();
    let (mut tx, mut rx) = pool.try_split()?;

    let mut slot = tx.try_claim()?;
    let framed_len = slot.write_framed(&U32BeCodec, &XorTagEnvelope, &0xCAFE_BABEu32)?;
    assert_eq!(framed_len, 7);
    slot.commit(framed_len)?;

    let received = rx.try_receive().ok_or(UStatusCode::DATA_LOSS)?;
    let mut decoded = 0u32;
    received.decode_framed(&U32BeCodec, &XorTagEnvelope, &mut decoded)?;
    assert_eq!(decoded, 0xCAFE_BABE);

    // NoEnvelope round-trip.
    let mut slot2 = tx.try_claim()?;
    let raw_len = slot2.write_framed(&U32BeCodec, &NoEnvelope, &0x1234_5678u32)?;
    assert_eq!(raw_len, 4);
    slot2.commit(raw_len)?;
    received.release();

    let received2 = rx.try_receive().ok_or(UStatusCode::DATA_LOSS)?;
    let mut decoded2 = 0u32;
    received2.decode_framed(&U32BeCodec, &NoEnvelope, &mut decoded2)?;
    assert_eq!(decoded2, 0x1234_5678);
    received2.release();
    drop((tx, rx));

    // Direct composition with up-core Tx/Rx Loopback + UMessage + LeaseError + ZeroizeOnDrop.
    const URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
    const TOPIC: TopicAddress<'static> = local_topic!(&URI);
    let mut ids = UuidIssuer::EMPTY;
    let id = ids
        .issue_next(
            EpochMs::from_millis(1_800_000_000_000),
            Entropy62::from_u64_masked(0),
        )
        .map_err(|_| UStatusCode::INTERNAL)?;
    let mut token = up_core::attributes::TokenBuf::<16>::from_bytes(b"ecu-session-key")
        .map_err(|_| UStatusCode::INVALID_ARGUMENT)?;
    {
        let token_guard = ZeroizeOnDrop::new(&mut token);
        let msg = UMessage::publish(id, TOPIC)?.with_payload(EncodingId(1), b"rpm=2450");
        assert_eq!(token_guard.expose_secret(), b"ecu-session-key");

        let mut bus = CompactBus::<2, 32>::new(TransportOrigin(1));
        let setup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);
        let route = bus.prepare_tx(RouteSpec::new(&URI, None, WireFormatId(1)), setup)?;
        bus.send(route, &msg, WireFormatId(1))?;

        let mark = bus.drain_mark();
        let mut snap = Snapshot::<32>::new();
        let seen = bus.recv(route, mark, |rx_msg| {
            snap.capture(rx_msg.payload())?;
            Ok(rx_msg.id())
        })?;
        assert_eq!(seen, Some(Some(id)));
        assert_eq!(snap.payload(), Some(&b"rpm=2450"[..]));

        // Foreign lease abandonment through ResultCustodyExt preserves SettledCommitError.
        let foreign = up_core::lease::TxReservation::issue(TransportOrigin(99), 0, 0, 8);
        assert_eq!(
            bus.abort(foreign).abandon_err(),
            Err(SettledCommitError::not_exposed(
                UStatusCode::FAILED_PRECONDITION
            ))
        );
        let uncertain: Result<(), LeaseError<up_core::lease::TxReservation>> =
            Err(LeaseError::uncertain(UStatusCode::UNAVAILABLE));
        let settled_unc = uncertain.abandon_err().expect_err("uncertain");
        assert_eq!(settled_unc.status(), UStatusCode::UNKNOWN);
        assert!(!settled_unc.status().is_retryable());
        assert_eq!(
            settled_unc.nonzero_status(),
            up_core::status::NonZeroStatusCode::UNKNOWN
        );
        assert_eq!(
            settled_unc.raw_status_for_diagnostics(),
            up_core::status::NonZeroStatusCode::UNAVAILABLE
        );
        assert_eq!(settled_unc.exposure(), Exposure::Uncertain);
        assert!(!settled_unc.is_safe_to_retry());
        assert_eq!(UStatusCode::from(settled_unc), UStatusCode::UNKNOWN);
    }
    assert!(token.is_empty());
    Ok(())
}

#[test]
fn publish_error_masks_uncertain_code_and_preserves_raw_variant_field() {
    use up_core::status::{FaultClass, NonZeroStatusCode};

    for (raw_refusal, expected_nz, raw_label) in [
        (
            RefusalCode::UNAVAILABLE,
            NonZeroStatusCode::UNAVAILABLE,
            "UNAVAILABLE",
        ),
        (
            RefusalCode::RESOURCE_EXHAUSTED,
            NonZeroStatusCode::RESOURCE_EXHAUSTED,
            "RESOURCE_EXHAUSTED",
        ),
        (
            RefusalCode::DEADLINE_EXCEEDED,
            NonZeroStatusCode::DEADLINE_EXCEEDED,
            "DEADLINE_EXCEEDED",
        ),
    ] {
        let err: PublishError<u32> = PublishError::ExposedOrConsumed {
            code: raw_refusal,
            exposure: Exposure::Uncertain,
        };
        assert_eq!(err.code(), RefusalCode::UNKNOWN);
        assert!(!err.code().is_retryable());
        assert_eq!(err.code().fault_class(), FaultClass::Integrity);
        assert_eq!(err.exposure(), Exposure::Uncertain);
        assert!(format!("{err}").contains(raw_label));
        match &err {
            PublishError::ExposedOrConsumed { code, exposure } => {
                assert_eq!(*code, raw_refusal);
                assert_eq!(*exposure, Exposure::Uncertain);
            }
            PublishError::NotExposed { .. } => panic!("expected ExposedOrConsumed"),
        }

        let settled = Err::<(), _>(err).abandon_err().expect_err("settled");
        assert_eq!(settled.status(), UStatusCode::UNKNOWN);
        assert!(!settled.status().is_retryable());
        assert_eq!(settled.nonzero_status(), NonZeroStatusCode::UNKNOWN);
        assert_eq!(settled.raw_status_for_diagnostics(), expected_nz);
        assert_eq!(settled.exposure(), Exposure::Uncertain);
        assert!(!settled.is_safe_to_retry());

        // Pre-exposure control retains retryable refusal code on PublishError::code().
        let pre: PublishError<u32> = PublishError::NotExposed {
            code: raw_refusal,
            backing: 7,
        };
        assert_eq!(pre.code(), raw_refusal);
        assert!(pre.code().is_retryable());
        assert_eq!(pre.exposure(), Exposure::NotExposed);
    }
}

#[test]
fn ecu_walking_skeleton_pinned_owner_envelope_pin_and_umessage() -> Result<(), Box<dyn Error>> {
    type Pool = SpscSlotPool<4, 256, Align8>;
    static OWNER: PinnedForeignOwner<Pool> = PinnedForeignOwner::new_uninitialized();

    const URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
    const TOPIC: TopicAddress<'static> = local_topic!(&URI);
    let now = EpochMs::from_millis(1_800_000_000_000);
    let mut ids = UuidIssuer::EMPTY;
    let id = ids
        .issue_next(now, Entropy62::from_u64_masked(42))
        .map_err(|_| RefusalCode::INTERNAL)?;
    let view = UAttributesRef::publish(id, TOPIC)
        .map_err(UStatusCode::from)?
        .with_ttl_ms(TtlMs::MS_500)
        .with_encoding(EncodingId(1));
    let mut attrs = UAttributes::<0, 0>::EMPTY;
    attrs.init_validated(&view, up_core::attributes::TraceRules::KnownPrefix, true)?;

    let owner = Pin::static_ref(&OWNER);
    owner.try_install_default()?;
    let active = owner.enter()?;
    let (mut tx, mut rx) = active.try_split()?;
    let route = route_setup!(DirectTrustedSealed, Bidirectional, 8, 2);
    let slot = tx.try_claim()?;
    let base = slot.base_addr();
    let mut frame = slot.envelope(&route, 16, Some(2))?;
    frame.write_metadata(id.as_bytes())?;
    frame.fill_payload_writer(|w| w.put_slice(&2450u16.to_le_bytes()))?;
    frame.commit_no_prefix()?;

    let pin = rx.try_receive().ok_or(RefusalCode::UNAVAILABLE)?.pin()?;
    let bytes = pin.payload().ok_or(RefusalCode::DATA_LOSS)?;
    let (tag, speed) = bytes
        .split_first_chunk::<16>()
        .ok_or(RefusalCode::DATA_LOSS)?;
    let msg = UMessage::new(attrs.as_attributes_ref(), Some(speed));
    assert!(msg.validate().is_ok());
    assert_eq!(bytes.as_ptr().addr(), base);
    assert_eq!(tag, id.as_bytes());
    assert_eq!(speed, 2450u16.to_le_bytes());
    assert!(!attrs.is_expired_at(now));

    drop(pin);
    drop((tx, rx));
    drop(active);
    owner.revoke();
    owner.confirm_and_destroy(TeardownBarriers::ALL)?;
    assert!(owner.is_destroyed());
    Ok(())
}

#[test]
fn dma_aligned_descriptor_line_disjoint_align_markers_and_fault_conversions() {
    assert_eq!(ALIGN_1.bytes(), 1);
    assert_eq!(ALIGN_4.bytes(), 4);
    assert_eq!(ALIGN_8.bytes(), 8);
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
