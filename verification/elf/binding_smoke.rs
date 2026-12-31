// SPDX-License-Identifier: Apache-2.0
//! QEMU_EMULATED_ONLY. The harness supplies the reporting callback.
#![deny(unsafe_op_in_unsafe_fn)]

use core::mem::MaybeUninit;
use up_binding_core::platform::*;
use up_binding_core::{AlignedSlots, DisjointSlotStorage, SlotCustody, StaticOnce};
use up_core::frame::{AdmissionPath, TransportOrigin};
use up_core::platform::PowerOfTwoAlign;
use up_core::profiles::{CompactAttributes, CompactFrame};
use up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_core::{
    AuthorityName, EncodingId, EntityId, RefusalCode, RouteDirection, RouteHandle, RouteSetup,
    TopicAddress, UAttributesRef, UCode, UStatusCode, UUri, WireFormatId, UUID,
};

static SMOKE_SLOTS: StaticOnce<AlignedSlots<2, 64>> = StaticOnce::new(AlignedSlots::new());
static SMOKE_TOPIC: UUri = UUri::from_packed_fields(
    AuthorityName::empty(),
    EntityId::from_parts(0x10AB, 1),
    1,
    0x8001,
);

const SMOKE_INVALID: RefusalCode = RefusalCode::from_code(UCode::InvalidArgument).unwrap();

struct SmokeCodec {
    id: UUID,
}

impl USerializedWireCore for SmokeCodec {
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
        let Ok(topic) = TopicAddress::new(&SMOKE_TOPIC) else {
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

impl USerializedWireOwned for SmokeCodec {
    fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode> {
        let mut out = CompactAttributes::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

#[repr(C, align(4))]
struct SmokeTx {
    data: [MaybeUninit<u8>; 8],
    started: bool,
    committed: bool,
    written: usize,
}

impl SmokeTx {
    fn new_sentinel() -> Self {
        Self {
            data: [MaybeUninit::new(0xEE); 8],
            started: false,
            committed: false,
            written: 0,
        }
    }

    fn inspect(&self) -> [u8; 8] {
        let mut out = [0u8; 8];
        for (dst, cell) in out.iter_mut().zip(&self.data) {
            // SAFETY: `SmokeTx` initializes every cell with sentinel `0xEE` and writes only initialized bytes.
            *dst = unsafe { cell.assume_init() };
        }
        out
    }
}

// SAFETY: Exclusive local 4-byte-aligned 8-byte buffer opened at most once per grant.
unsafe impl TxSlotRegion for SmokeTx {
    fn descriptor(&self) -> &RegionDescriptor {
        const TX_DESC: RegionDescriptor = RegionDescriptor::from_spec(RegionSpec {
            backing: 1,
            mapping: 1,
            generation: 1,
            offset: 0,
            slots: 1,
            slot_len: 8,
            stride: 8,
            align: PowerOfTwoAlign::new(4).unwrap(),
        });
        &TX_DESC
    }

    fn slot(&self) -> u32 {
        0
    }

    unsafe fn begin_write(&mut self) -> Result<&mut [MaybeUninit<u8>], RefusalCode> {
        if self.started {
            return Err(SMOKE_INVALID);
        }
        self.started = true;
        Ok(&mut self.data)
    }

    unsafe fn mark_initialized(&mut self, written: usize) {
        self.committed = true;
        self.written = written;
    }

    fn abort(&mut self) -> Result<(), RefusalCode> {
        if self.committed {
            return Err(SMOKE_INVALID);
        }
        self.started = true;
        self.data.fill(MaybeUninit::new(0));
        Ok(())
    }
}

#[inline(never)]
fn make_smoke_frame(id: UUID, out: &mut Option<CompactFrame>) {
    let Ok(topic) = TopicAddress::new(&SMOKE_TOPIC) else {
        return;
    };
    let Ok(mut view) = UAttributesRef::publish(id, topic) else {
        return;
    };
    view.encoding = Some(EncodingId(1));
    *out = CompactFrame::for_len(&view, Some(4), WireFormatId(1)).ok();
}

#[inline(never)]
fn smoke_custody(
    slots: &'static mut AlignedSlots<2, 64>,
    check: &mut dyn FnMut(&'static str, bool),
) {
    let origin = TransportOrigin(7);
    let route = RouteHandle::new(origin, 0, 0);
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0002);
    let codec = SmokeCodec { id };
    let mut frame = None;
    make_smoke_frame(id, &mut frame);
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        16,
    ) else {
        check("custody setup", false);
        return;
    };
    let Some(ref meta) = frame else {
        check("custody frame", false);
        return;
    };
    let mut custody = SlotCustody::<_, 2>::new(origin, slots);
    check("custody admits", custody.check_admits(&setup).is_ok());

    let mut scratch = [0u8; 16];
    let mut xform_ok = false;
    if let Ok(tx1) = custody.grant(route, &setup, &codec, meta, &mut scratch) {
        if let Ok(p) = custody.payload_mut(&tx1) {
            p.copy_from_slice(b"abcd");
        }
        if custody.publish(tx1, Some(4)).is_ok() {
            let m1 = custody.drain_mark();
            if let Some(rx1) = custody.take(route, m1) {
                let mut decoded = CompactAttributes::empty_raw();
                let hdr_ok = custody.header_into(&rx1, &codec, &mut decoded).is_ok()
                    && decoded.id() == Some(id);
                if let Ok(tx2) = custody.grant(route, &setup, &codec, meta, &mut scratch) {
                    let copied = custody.transform_payload(&rx1, &tx2, |input, out| {
                        let Some(src) = input else {
                            return Err(UStatusCode::from_code(UCode::InvalidArgument));
                        };
                        for (dst, byte) in out.iter_mut().zip(src) {
                            *dst = byte.to_ascii_uppercase();
                        }
                        Ok(4)
                    });
                    let gb1 = custody.give_back(rx1).is_ok();
                    let pub2 = custody.publish(tx2, Some(4)).is_ok();
                    let m2 = custody.drain_mark();
                    if let Some(rx2) = custody.take(route, m2) {
                        let pay2 = custody.payload(&rx2) == Ok(Some(&b"ABCD"[..]));
                        let gb2 = custody.give_back(rx2).is_ok();
                        xform_ok = hdr_ok && copied == Ok(4) && gb1 && pub2 && pay2 && gb2;
                    }
                }
            }
        }
    }
    check(
        "custody transform",
        xform_ok && custody.free_slots() == 2 && custody.verify_free_slots_wiped(),
    );
}

#[inline(never)]
fn smoke_uninit(check: &mut dyn FnMut(&'static str, bool)) {
    let mut tx_ok = SmokeTx::new_sentinel();
    let res = UninitWriteCursor::initialize(&mut tx_ok, |c| {
        c.put_slice(b"hi").is_ok() && c.put_zeros(2).is_ok() && c.put_u8(9).is_ok()
    });
    check(
        "uninit commit",
        res == Ok(5)
            && tx_ok.committed
            && tx_ok.written == 5
            && tx_ok.inspect() == [b'h', b'i', 0, 0, 9, 0, 0, 0]
            && UninitWriteCursor::initialize(&mut tx_ok, |_| true).is_err(),
    );

    let mut tx_abort = SmokeTx::new_sentinel();
    let aborted = UninitWriteCursor::initialize(&mut tx_abort, |c| {
        let _ = c.put_slice(b"AB");
        false
    });
    check(
        "uninit abort wipe",
        aborted.is_err()
            && !tx_abort.committed
            && tx_abort.inspect() == [0, 0, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE]
            && tx_abort.abort().is_ok()
            && tx_abort.inspect() == [0; 8],
    );
}

pub fn uvh_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    let align32 = PowerOfTwoAlign::new(32);
    check("region granule", align32.is_some());
    if let Some(a) = align32 {
        let desc = RegionDescriptor::try_local_aligned(2, 40, a).map(|d| d.with_line(Some(a)));
        check(
            "descriptor",
            desc.is_ok_and(|d| d.validate_geometry().is_ok() && d.line() == Some(a))
                && RegionDescriptor::try_local_aligned(0, 40, a).is_err(),
        );
    }
    let static_once_ok = match SMOKE_SLOTS.try_take() {
        Ok(slots) => {
            let disjoint_ok =
                slots.disjoint_slots(0, 1).is_some() && slots.disjoint_slots(0, 0).is_none();
            let second_refused = SMOKE_SLOTS.try_take().is_err();
            smoke_custody(slots, check);
            disjoint_ok && second_refused
        }
        Err(_) => false,
    };
    check("static once", static_once_ok);
    smoke_uninit(check);
    if let Ok(mut ring) = SpscRing::<2>::try_new() {
        let (mut tx, mut rx) = ring.split();
        check(
            "fifo",
            tx.try_push(7).is_ok()
                && tx.try_push(8).is_ok()
                && tx.try_push(9) == Err(9)
                && rx.try_pop() == Some(7)
                && rx.try_pop() == Some(8)
                && rx.try_pop().is_none(),
        );
    } else {
        check("fifo", false);
    }
    if let Ok(mut seq) = SeqLockCopy::<3>::try_new() {
        let (mut writer, reader) = seq.split();
        let mut scratch = [0xff; 8];
        check(
            "empty wipe",
            reader.try_snapshot(&mut scratch, 1).is_err() && scratch == [0; 8],
        );
        check(
            "snapshot",
            writer.try_publish(b"abcde").is_ok()
                && reader.try_snapshot(&mut scratch, 1) == Ok(5)
                && scratch == *b"abcde\0\0\0",
        );
    } else {
        check("snapshot", false);
    }
    let counter = PortableCounter64::new(u64::MAX);
    check(
        "counter saturation",
        counter.try_issue_nonzero() == Ok(u64::MAX)
            && counter.try_issue_nonzero().err().map(|e| e.code())
                == Some(UCode::ResourceExhausted),
    );
    let fence = RevokeFence::new();
    let guard = fence.try_enter();
    fence.revoke();
    check(
        "active",
        guard.is_ok() && !fence.is_quiescent() && fence.try_enter().is_err(),
    );
    drop(guard);
    check(
        "quiescent",
        fence.is_quiescent() && fence.take_wake_debt() && !fence.take_wake_debt(),
    );
    let mut owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(7u32));
    owner.as_ref().revoke();
    owner.as_ref().mark_foreign_disabled();
    owner.as_ref().mark_callbacks_joined();
    owner.as_ref().mark_samples_returned();
    check("pending", owner.as_mut().try_destroy().is_err());
    owner.as_ref().mark_device_completed();
    check(
        "exact once",
        owner.as_mut().try_destroy().is_ok() && owner.as_mut().try_destroy().is_err(),
    );
}
