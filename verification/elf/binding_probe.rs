// SPDX-License-Identifier: Apache-2.0
//! Entry for the audited binding image. The harness supplies the image runtime.
#![deny(unsafe_op_in_unsafe_fn)]

use core::hint::black_box;
use core::mem::MaybeUninit;
use core::ptr::NonNull;
use up_binding_core::local::{read_header_into, write_header, AlignedSlots, SlotCustody};
use up_binding_core::platform::*;
use up_binding_core::{FrameLayout, Snapshot, WriterTrust};
use up_core::frame::{AdmissionPath, TransportOrigin};
use up_core::platform::PowerOfTwoAlign;
use up_core::profiles::{CompactAttributes, CompactFrame};
use up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_core::{
    AuthorityName, EncodingId, EntityId, RefusalCode, RouteDirection, RouteHandle, RouteSetup,
    TopicAddress, UAttributesRef, UCode, UStatusCode, UUri, WireFormatId, UUID,
};

static PROBE_SLOTS: StaticOnce<AlignedSlots<2, 64>> = StaticOnce::new(AlignedSlots::new());
static PROBE_TOPIC: UUri = UUri::from_packed_fields(
    AuthorityName::empty(),
    EntityId::from_parts(0x10AB, 1),
    1,
    0x8001,
);

const PROBE_INVALID: RefusalCode = RefusalCode::from_code(UCode::InvalidArgument).unwrap();

struct ProbeCodec {
    id: UUID,
}

impl USerializedWireCore for ProbeCodec {
    type Message = CompactAttributes;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(1)
    }

    fn encode(&self, _: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(first) = out.first_mut() else {
            return Err(UStatusCode::from_code(UCode::ResourceExhausted));
        };
        *first = 0x5A;
        Ok(1)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
        if bytes != [0x5A] {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        }
        let Ok(topic) = TopicAddress::new(&PROBE_TOPIC) else {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        };
        let Ok(mut view) = UAttributesRef::publish(self.id, topic) else {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        };
        view.encoding = Some(EncodingId(1));
        out.copy_from_raw_ref(&view)
            .map_err(|_| UStatusCode::from_code(UCode::ResourceExhausted))
    }
}

impl USerializedWireOwned for ProbeCodec {
    fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode> {
        let mut out = CompactAttributes::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

struct Device(u32);
impl Drop for Device {
    fn drop(&mut self) {
        black_box(self.0);
    }
}

struct ProbeRxLoan<'a> {
    bytes: &'a [u8; 8],
    returns: &'a mut u32,
}

// SAFETY: Slot zero borrows eight initialized immutable bytes at byte alignment; Drop writes only
// to the disjoint return counter.
unsafe impl RxBacking for ProbeRxLoan<'_> {
    #[inline]
    fn payload_align(&self) -> PowerOfTwoAlign {
        PowerOfTwoAlign::ONE
    }

    #[inline]
    fn payload(&self) -> Option<&[u8]> {
        Some(self.bytes)
    }

    #[inline]
    fn region_slot(&self) -> Option<(&RegionDescriptor, u32)> {
        const SLOT: RegionDescriptor = RegionDescriptor::new(1, 8, 8, PowerOfTwoAlign::ONE);
        Some((&SLOT, 0))
    }
}

impl Drop for ProbeRxLoan<'_> {
    #[inline]
    fn drop(&mut self) {
        *self.returns = self.returns.wrapping_add(1);
    }
}

#[repr(C, align(4))]
struct ProbeTx {
    data: [MaybeUninit<u8>; 8],
    started: bool,
    committed: bool,
    written: usize,
}

impl ProbeTx {
    fn initialize(
        &mut self,
        fill: impl FnOnce(&mut SlotWriter<'_>) -> Result<(), RefusalCode>,
    ) -> Result<usize, RefusalCode> {
        if self.started {
            return Err(PROBE_INVALID);
        }
        self.started = true;
        self.written = SlotWriter::initialize_slice(&mut self.data, fill)?;
        self.committed = true;
        Ok(self.written)
    }

    fn abort(&mut self) -> Result<(), RefusalCode> {
        if self.committed {
            return Err(PROBE_INVALID);
        }
        self.started = true;
        self.data.fill(MaybeUninit::new(0));
        Ok(())
    }
}

#[inline(never)]
fn make_probe_frame(id: UUID, out: &mut Option<CompactFrame>) {
    let Ok(topic) = TopicAddress::new(&PROBE_TOPIC) else {
        return;
    };
    let Ok(mut view) = UAttributesRef::publish(id, topic) else {
        return;
    };
    view.encoding = Some(EncodingId(1));
    *out = CompactFrame::for_len(&view, Some(4), WireFormatId(1)).ok();
}

// Keep the payload and ledger as distinct arguments for the store audit.
#[inline(never)]
fn audit_rx(bytes: &[u8; 8], returns: &mut u32) -> u8 {
    let Ok(pin) = RxPin::try_new(ProbeRxLoan { bytes, returns }) else {
        return 0;
    };
    let byte = pin.payload().and_then(|s| s.first()).copied().unwrap_or(0);
    drop(pin);
    byte
}

#[inline(never)]
fn probe_custody(seed: u32) -> u32 {
    let mut acc = u32::from(
        black_box(WriterTrust::Unrestricted)
            .admission_path()
            .is_err(),
    );
    let Ok(path) = black_box(WriterTrust::TrustedSealed).admission_path() else {
        return acc;
    };
    let Ok(setup) = RouteSetup::new(path, RouteDirection::Bidirectional, black_box(8), 16) else {
        return acc;
    };
    let id = UUID::from_words(
        0x0190_0000_0000_7abc,
        0x8000_0000_0000_0000 | u64::from(seed),
    );
    let codec = ProbeCodec { id };
    let mut frame = None;
    make_probe_frame(id, &mut frame);
    let Some(ref meta) = frame else {
        return acc;
    };
    let mut hdr_slot = [0u8; 32];
    if let Ok(layout) = write_header(&codec, &setup, meta, &mut hdr_slot) {
        acc ^= layout.payload_offset() as u32;
        if let Some(raw_hdr) = hdr_slot.get(..layout.metadata_len()) {
            let mut decoded = CompactAttributes::empty_raw();
            if read_header_into(&codec, raw_hdr, layout.payload_len(), &mut decoded).is_ok() {
                acc ^= decoded.id().map_or(0, |u| u.lsb() as u32);
            }
        }
    }
    let mut snap = Snapshot::<16>::new();
    if snap.capture(Some(black_box(b"snap"))).is_ok() {
        acc ^= u32::from(snap.payload().and_then(|s| s.first()).copied().unwrap_or(0));
    }
    let Ok(slots) = PROBE_SLOTS.try_take() else {
        return acc;
    };
    let origin = TransportOrigin(seed);
    let route = RouteHandle::new(origin, 0, 0);
    let mut custody = SlotCustody::<_, 2>::new(origin, slots);
    acc ^= u32::from(custody.check_admits(black_box(&setup)).is_ok());
    let mut scratch = [0u8; 16];
    if let Ok(tx1) = custody.grant(route, &setup, &codec, meta, &mut scratch) {
        if let Ok(payload) = custody.payload_mut(&tx1) {
            for (dst, src) in payload.iter_mut().zip(b"abcd") {
                *dst = *src;
            }
        }
        acc ^= u32::from(custody.publish(tx1, Some(4)).is_ok());
    }
    let mark = custody.drain_mark();
    if let Some(rx1) = custody.take(route, mark) {
        let mut decoded = CompactAttributes::empty_raw();
        acc ^= u32::from(custody.header_into(&rx1, &codec, &mut decoded).is_ok());
        if let Ok(tx2) = custody.grant(route, &setup, &codec, meta, &mut scratch) {
            if let Ok(n) = custody.transform_payload(&rx1, &tx2, |input, out| {
                let Some(src) = input else {
                    return Err(UStatusCode::from_code(UCode::InvalidArgument));
                };
                for (dst, byte) in out.iter_mut().zip(src) {
                    *dst = byte.to_ascii_uppercase();
                }
                Ok(4)
            }) {
                acc ^= n;
            }
            acc ^= u32::from(custody.give_back(rx1).is_ok());
            acc ^= u32::from(custody.publish(tx2, Some(4)).is_ok());
        } else {
            acc ^= u32::from(custody.give_back(rx1).is_ok());
        }
    }
    let mark2 = custody.drain_mark();
    if let Some(rx2) = custody.take(route, mark2) {
        acc ^= u32::from(
            custody
                .payload(&rx2)
                .ok()
                .flatten()
                .and_then(|s| s.first())
                .copied()
                .unwrap_or(0),
        );
        acc ^= u32::from(custody.give_back(rx2).is_ok());
    }
    acc ^ (custody.free_slots() as u32)
}

#[inline(never)]
fn probe_regions_and_uninit(seed: u32) -> u32 {
    let mut returns = 0;
    let mut acc =
        u32::from(audit_rx(black_box(b"readOnly"), black_box(&mut returns))) ^ black_box(returns);
    if let Some(align) = PowerOfTwoAlign::new(black_box(4)) {
        let region =
            RegionDescriptor::new(2, 32, 32, align).with_line(PowerOfTwoAlign::new(black_box(32)));
        acc ^= u32::from(black_box(region).validate_geometry().is_ok());
        // SAFETY: Probe runs on local coherent memory with no noncoherent DMA engine.
        if let Ok(token) = unsafe { CoherentCacheToken::new_attested(&region) } {
            acc ^= token.line().bytes();
        }
        if let Ok(setup) = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            align.bytes(),
            32,
        ) {
            if let Ok(layout) = FrameLayout::for_aligned_slot(&setup, seed as usize, Some(4), 32) {
                acc ^= layout.payload_offset() as u32;
            }
        }
    }
    if let Some(align1) = PowerOfTwoAlign::new(black_box(1)) {
        let ro_backing: &'static [u8; 8] = b"readOnly";
        if let Ok(ro_desc) = RegionDescriptor::try_local_aligned(1, 8, align1) {
            let base = NonNull::from(ro_backing).cast::<u8>();
            // SAFETY: `ro_backing` is an immutable static byte array with valid read provenance.
            if let Ok(mapping) = unsafe { MappedArena::new_attested((), ro_desc, base, 8) } {
                let ptr = base.as_ptr().cast_const();
                // SAFETY: `ptr` equals `base` inside the attested 8-byte immutable static.
                if let Ok(span) = unsafe { mapping.verify_slice(ptr, 4, 0, 0, align1) } {
                    acc ^= u32::from(span.first().copied().unwrap_or(0));
                }
            }
        }
    }
    let mut tx_ok = ProbeTx {
        data: [MaybeUninit::uninit(); 8],
        started: false,
        committed: false,
        written: 0,
    };
    let written = tx_ok
        .initialize(|c| {
            c.put_slice(&seed.to_le_bytes())?;
            c.put_u8(0x5A)
        })
        .unwrap_or(0) as u32;
    let mut tx_abort = ProbeTx {
        data: [MaybeUninit::uninit(); 8],
        started: false,
        committed: false,
        written: 0,
    };
    let aborted = tx_abort
        .initialize(|c| {
            let _ = c.put_u8(seed as u8);
            let _ = c.put_zeros(2);
            Err(PROBE_INVALID)
        })
        .is_err();
    let _ = tx_abort.abort();
    acc ^ written ^ u32::from(aborted && tx_ok.committed) ^ (tx_ok.written as u32)
}

#[inline(never)]
fn probe_platform_atomics(seed: u32) -> u32 {
    let mut acc = 0u32;
    if let Ok(mut ring) = SpscRing::<2>::try_new() {
        let (mut tx, mut rx) = ring.split();
        if tx.try_push(seed).is_ok() {
            acc ^= rx.try_pop().unwrap_or(0);
        }
    }
    if let Ok(mut channel) = SeqLockCopy::<9>::try_new() {
        let mut private = [0; 32];
        let (mut writer, reader) = channel.split();
        if writer.try_publish(&seed.to_le_bytes()).is_ok() {
            acc ^= reader.try_snapshot(&mut private, 2).unwrap_or(0) as u32;
            black_box(private);
        }
    }
    let counter = PortableCounter64::new(u64::from(seed));
    acc ^= counter.try_issue_nonzero().unwrap_or(0) as u32;
    acc ^= counter.try_load().unwrap_or(0) as u32;
    let fence = RevokeFence::new();
    let guard = fence.try_enter();
    fence.revoke();
    drop(guard);
    acc ^= u32::from(fence.take_wake_debt() && fence.is_quiescent());
    let owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Device(seed)));
    let active = owner.as_ref().try_enter();
    owner.as_ref().revoke();
    drop(active);
    owner.as_ref().mark_foreign_disabled();
    owner.as_ref().mark_callbacks_joined();
    owner.as_ref().mark_samples_returned();
    owner.as_ref().mark_device_completed();
    acc ^ u32::from(owner.as_ref().try_destroy().is_ok())
}

pub fn uvh_audit_entry() {
    let seed = black_box(2);
    black_box(probe_custody(seed));
    black_box(probe_regions_and_uninit(seed));
    black_box(probe_platform_atomics(seed));
}
