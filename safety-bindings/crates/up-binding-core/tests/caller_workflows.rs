// SPDX-License-Identifier: Apache-2.0
//! Callers of `up-binding-core`, written with public items only: transports that own memory. They stay
//! as a regression suite.
//!
//! The DMA transport has no QM workspace and no heap, so [`Dma`] uses neither. The hosted
//! shared-memory caller lives in `verification/diagnostics/shm-caller/`.

#![forbid(unsafe_code)]
// A wrong index should stop the test.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

extern crate std;

use core::error::Error;
use core::panic::AssertUnwindSafe;
use std::panic::{catch_unwind, resume_unwind};
use up_binding_core::{
    read_header, read_header_into, AdmissionError, AlignedSlots, SlotCustody, SlotStorage,
    Snapshot, WriterTrust,
};
use up_core::frame::{AdmissionPath, DrainMark, PayloadSizing, TransportOrigin};
use up_core::lease::{RxLease, TxReservation};
use up_core::transport::{
    deliver_copy, deliver_loan, publish_copy, write_at, CommitRefused, DeliveryError, Exposure,
    ReturnRefused, RxCopy, RxPoll, ServiceReport,
};
use up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_core::{
    EncodingId, FrameMeta, RouteDirection, RouteHandle, RouteSetup, TopicAddress, UAttributes,
    UAttributesRef, UCode, UStatusCode, UUri, UZeroCopyTransportCore, WireFormatId, UUID,
};

type TestResult = Result<(), Box<dyn Error>>;
type Header = UAttributes<0, 0>;
type Frame = FrameMeta<0, 0>;

const SLOTS: usize = 2;
const SLOT_LEN: usize = 192;

/// A Publish header as its ID and encoding. The topic is fixed at setup, as on a DMA route.
struct FixedTopic {
    topic: UUri,
}

impl USerializedWireCore for FixedTopic {
    type Message = Header;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x7002)
    }

    fn encode(&self, header: &Header, out: &mut [u8]) -> Result<usize, UStatusCode> {
        if header.source() != Some(&self.topic) {
            return Err(UCode::InvalidArgument.into());
        }
        let encoding = header.encoding().map_or(0, |id| id.to_u32() + 1);
        let id = header.id().ok_or(UCode::InvalidArgument)?;
        let room = out.get_mut(..20).ok_or(UCode::ResourceExhausted)?;
        room[..16].copy_from_slice(&id.to_be_bytes());
        room[16..].copy_from_slice(&encoding.to_be_bytes());
        Ok(20)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Header) -> Result<(), UStatusCode> {
        let bytes: &[u8; 20] = bytes.try_into().map_err(|_| UCode::InvalidArgument)?;
        let (id, encoding) = bytes.split_at(16);
        let id: [u8; 16] = id.try_into().map_err(|_| UCode::InvalidArgument)?;
        let encoding = encoding.try_into().map_err(|_| UCode::InvalidArgument)?;
        let topic = TopicAddress::new(&self.topic).map_err(|_| UCode::InvalidArgument)?;
        let mut header = UAttributesRef::publish(UUID::from_be_bytes(id), topic)
            .map_err(|_| UCode::InvalidArgument)?;
        header.encoding = match u32::from_be_bytes(encoding).checked_sub(1) {
            Some(number) => Some(EncodingId::from_u32(number).map_err(|_| UCode::OutOfRange)?),
            None => None,
        };
        out.copy_from_raw_ref(&header)
            .map_err(|_| UCode::ResourceExhausted.into())
    }
}

impl USerializedWireOwned for FixedTopic {
    fn decode(&self, bytes: &[u8]) -> Result<Header, UStatusCode> {
        let mut out = Header::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

/// Memory that the transport was given, for example a linker section. It counts nothing and owns
/// nothing.
struct Borrowed<'m> {
    bytes: &'m mut [u8],
    advertised_align: usize,
}

impl<'m> Borrowed<'m> {
    fn new(bytes: &'m mut [u8], advertised_align: usize) -> Self {
        Borrowed {
            bytes,
            advertised_align,
        }
    }
}

impl SlotStorage for Borrowed<'_> {
    fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    fn align(&self) -> usize {
        self.advertised_align
    }

    fn slot(&self, index: u32) -> Option<&[u8]> {
        let start = (index as usize).checked_mul(SLOT_LEN)?;
        self.bytes.get(start..start + SLOT_LEN)
    }

    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
        let start = (index as usize).checked_mul(SLOT_LEN)?;
        self.bytes.get_mut(start..start + SLOT_LEN)
    }
}

/// A synchronous transport with one route and no heap, over any memory.
struct Dma<S: SlotStorage> {
    origin: TransportOrigin,
    codec: FixedTopic,
    slots: SlotCustody<S, SLOTS>,
    setup: Option<RouteSetup>,
    /// The decoded header of each loaned slot.
    loaned: [Option<Frame>; SLOTS],
    /// Loans that were returned and are not wiped yet.
    returned: [Option<RxLease>; SLOTS],
}

impl<S: SlotStorage> Dma<S> {
    fn new(origin: u32, topic: UUri, storage: S) -> Self {
        Dma {
            origin: TransportOrigin(origin),
            codec: FixedTopic { topic },
            slots: SlotCustody::new(TransportOrigin(origin), storage),
            setup: None,
            loaned: [None, None],
            returned: [None, None],
        }
    }

    fn setup(&self, route: RouteHandle) -> Result<RouteSetup, UStatusCode> {
        let known = route == RouteHandle::new(self.origin, 0, 0);
        self.setup
            .filter(|_| known)
            .ok_or_else(|| UCode::NotFound.into())
    }
}

impl<S: SlotStorage> UZeroCopyTransportCore<0, 0> for Dma<S> {
    fn prepare_loan_route(
        &mut self,
        _: &Frame,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.slots.check_admits(&setup).map_err(UStatusCode::from)?;
        self.setup = Some(setup);
        Ok(RouteHandle::new(self.origin, 0, 0))
    }

    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        let _setup = self.setup(route)?;
        self.setup = None;
        let mark = self.slots.drain_mark();
        while let Some(loan) = self.slots.take(route, mark) {
            self.slots.give_back(loan).map_err(|e| e.status())?;
        }
        Ok(())
    }

    fn admission(&self, route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        Ok(self.setup(route)?.path())
    }

    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        frame: &Frame,
    ) -> Result<TxReservation, UStatusCode> {
        let setup = self.setup(route)?;
        let mut scratch = [0u8; 64];
        self.slots
            .grant(route, &setup, &self.codec, frame, &mut scratch)
    }

    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        self.slots.payload_mut(reservation)
    }

    fn commit_loan(
        &mut self,
        tx: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        let Ok(route) = self.slots.route(&tx) else {
            return Err(CommitRefused::rejected(self.origin, tx));
        };
        match self.setup(route) {
            Ok(_) => self.slots.publish(tx, written),
            Err(closed) => {
                self.slots.abort(tx)?;
                Err(up_binding_core::slot::not_exposed(closed))
            }
        }
    }

    fn abort_loan(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        self.slots.abort(reservation)
    }

    fn loan_drain_mark(&self) -> DrainMark {
        self.slots.drain_mark()
    }

    fn try_receive_loan(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode> {
        let _setup = self.setup(route)?;
        let Some(loan) = self.slots.take(route, mark) else {
            return Ok(RxPoll::Empty);
        };
        match self.slots.header(&loan, &self.codec) {
            Ok(frame) => {
                let entry = self.loaned.get_mut(loan.slot() as usize);
                *entry.ok_or(UCode::Internal)? = Some(frame);
                Ok(RxPoll::Frame(loan))
            }
            Err(_) => {
                self.slots.give_back(loan).map_err(|e| e.status())?;
                Ok(RxPoll::WorkLimit)
            }
        }
    }

    fn view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        self.slots.payload(loan)
    }

    fn lease_meta(&self, loan: &RxLease) -> Result<&Frame, UStatusCode> {
        let _live = self.slots.payload(loan)?;
        let entry = self.loaned.get(loan.slot() as usize);
        entry
            .and_then(Option::as_ref)
            .ok_or_else(|| UCode::Internal.into())
    }

    fn return_loan(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        if self.slots.payload(&loan).is_err() {
            return Err(ReturnRefused::rejected(self.origin, loan));
        }
        let index = loan.slot() as usize;
        if let (Some(frame), Some(entry)) =
            (self.loaned.get_mut(index), self.returned.get_mut(index))
        {
            *frame = None;
            *entry = Some(loan);
        }
        Ok(())
    }

    fn service(&mut self, work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        let mut completed = 0;
        for entry in &mut self.returned {
            if completed < work_limit {
                if let Some(loan) = entry.take() {
                    self.slots.give_back(loan).map_err(|e| e.status())?;
                    completed += 1;
                }
            }
        }
        Ok(ServiceReport {
            completed,
            faulted: 0,
            more_work: self.returned.iter().any(Option::is_some),
        })
    }
}

fn topic() -> Result<UUri, Box<dyn Error>> {
    Ok("//vehicle-1/10AB/1/1/8001".parse()?)
}

fn frame(len: Option<usize>) -> Result<Frame, Box<dyn Error>> {
    let topic = topic()?;
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
    header.encoding = len.map(|_| EncodingId(1));
    Ok(FrameMeta::for_len(&header, len, WireFormatId(0x7002))?)
}

fn setup(align: u32) -> Result<RouteSetup, UStatusCode> {
    let path = WriterTrust::TrustedSealed.admission_path()?;
    RouteSetup::new(path, RouteDirection::Bidirectional, align, 64)
}

#[test]
fn receive_checks_the_granted_format_before_decoding_and_keeps_the_lease() -> TestResult {
    struct OtherFormat<'a>(&'a FixedTopic, core::cell::Cell<usize>);
    impl USerializedWireCore for OtherFormat<'_> {
        type Message = Header;

        fn wire_format(&self) -> WireFormatId {
            WireFormatId(0x7003)
        }

        fn encode(&self, header: &Header, out: &mut [u8]) -> Result<usize, UStatusCode> {
            self.0.encode(header, out)
        }

        fn decode_into(&self, bytes: &[u8], out: &mut Header) -> Result<(), UStatusCode> {
            self.1.set(self.1.get() + 1);
            self.0.decode_into(bytes, out)
        }
    }
    impl USerializedWireOwned for OtherFormat<'_> {
        fn decode(&self, bytes: &[u8]) -> Result<Header, UStatusCode> {
            self.1.set(self.1.get() + 1);
            self.0.decode(bytes)
        }
    }

    let origin = TransportOrigin(1);
    let mut slots = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, SLOT_LEN>::new());
    let route = RouteHandle::new(origin, 0, 0);
    let sent = frame(Some(4))?;
    let codec = FixedTopic { topic: topic()? };
    let other = OtherFormat(&codec, core::cell::Cell::new(0));
    let tx = slots.grant(route, &setup(64)?, &codec, &sent, &mut [0; 32])?;
    slots.payload_mut(&tx)?.copy_from_slice(b"data");
    slots.publish(tx, Some(4)).map_err(|e| e.status())?;
    let rx = slots
        .take(route, slots.drain_mark())
        .ok_or("missing loan")?;
    assert_eq!(
        slots.header(&rx, &other).err(),
        Some(UCode::InvalidArgument.into())
    );
    assert_eq!(other.1.get(), 0);
    assert_eq!(slots.free_slots(), 0);
    assert_eq!(slots.header(&rx, &codec)?, sent);
    let mut in_place = Header::empty_raw();
    slots.header_into(&rx, &codec, &mut in_place)?;
    assert_eq!(in_place, *sent.attributes());
    assert_eq!(slots.payload(&rx)?, Some(&b"data"[..]));
    slots.give_back(rx).map_err(|e| e.status())?;
    assert_eq!(slots.free_slots(), 1);
    assert!(slots.verify_free_slots_wiped());
    assert!(slots.take(route, slots.drain_mark()).is_none());
    Ok(())
}

/// The same caller over two kinds of memory.
fn exchange<S: SlotStorage>(dma: &mut Dma<S>, align: u32) -> TestResult {
    let route = dma.prepare_loan_route(&frame(Some(0))?, setup(align)?)?;
    // Absent, empty and one zero byte are three frames, more often than there are slots.
    for payload in [None, Some(&[][..]), Some(&[0][..]), Some(&[7; 64][..])] {
        for _ in 0..SLOTS {
            let sent = frame(payload.map(<[u8]>::len))?;
            publish_copy(dma, route, &sent, payload).map_err(|e| e.status())?;
            let (mut meta, mut out) = (frame(None)?, [0xEE; 64]);
            let mark = dma.loan_drain_mark();
            // Retry the very same loan on short output before polling again.
            let copied = match deliver_copy(dma, route, mark, &mut meta, &mut []) {
                Err(DeliveryError::Retained(status, loan)) => {
                    assert_eq!(status, UCode::ResourceExhausted.into());
                    assert_eq!(meta, frame(None)?);
                    deliver_loan(dma, loan, &mut meta, &mut out).map_err(|e| format!("{e}"))?
                }
                other => other.map_err(|e| format!("{e}"))?,
            };
            let payload_len = sent.payload_len();
            assert_eq!(copied, RxCopy::Frame { payload_len });
            assert_eq!(meta, sent);
            let bytes = payload.unwrap_or_default();
            assert_eq!(&out[..bytes.len()], bytes);
            // Empty/absent payloads succeeded on `&mut []` without touching `out`; non-empty retries
            // through `deliver_loan` zero residual tail bytes via `up_core::copy_frame`.
            let expected_tail = if bytes.is_empty() { 0xEE } else { 0 };
            assert!(out[bytes.len()..].iter().all(|byte| *byte == expected_tail));
            // `Ok` meant that the return was accepted. `service` makes the slot free.
            assert_eq!(dma.slots.free_slots(), SLOTS - 1);
            assert_eq!(dma.service(8)?.completed, 1);
            assert_eq!(dma.slots.free_slots(), SLOTS);
            assert!(dma.slots.verify_free_slots_wiped());
        }
    }
    Ok(())
}

#[test]
fn a_dma_transport_without_heap_or_qm() -> TestResult {
    exchange(
        &mut Dma::new(1, topic()?, AlignedSlots::<SLOTS, SLOT_LEN>::new()),
        64,
    )?;
    let mut memory = [0xEE; SLOTS * SLOT_LEN];
    let borrowed = Borrowed::new(&mut memory, 1);
    exchange(&mut Dma::new(2, topic()?, borrowed), 1)?;
    // Nothing of the frames is left in the memory that goes back to its owner.
    assert_eq!(memory, [0; SLOTS * SLOT_LEN]);
    Ok(())
}

#[test]
fn nothing_that_was_not_sent_is_left_in_a_slot() -> TestResult {
    let mut dma = Dma::new(1, topic()?, AlignedSlots::<SLOTS, SLOT_LEN>::new());
    let fixed = setup(64)?.with_sizing(PayloadSizing::Fixed);
    let route = dma.prepare_loan_route(&frame(None)?, fixed)?;
    let eight = frame(Some(8))?;
    for written in [Some(7), Some(9), None] {
        let tx = dma.reserve_loan(route, &eight)?;
        dma.slot_mut(&tx)?.fill(0xEE);
        let refused = dma.commit_loan(tx, written).err().ok_or("not admitted")?;
        assert_eq!(refused.status(), UCode::InvalidArgument.into());
        assert_eq!(refused.exposure(), Exposure::NotExposed);
        assert_eq!(dma.slots.free_slots(), SLOTS);
        assert!(dma.slots.verify_free_slots_wiped());
    }
    // Absent <-> empty mutations refuse and wipe.
    let absent = frame(None)?;
    let tx = dma.reserve_loan(route, &absent)?;
    let refused = dma.commit_loan(tx, Some(0)).err().ok_or("absent->empty")?;
    assert_eq!(refused.status(), UCode::InvalidArgument.into());
    assert!(dma.slots.verify_free_slots_wiped());

    let empty = frame(Some(0))?;
    let tx = dma.reserve_loan(route, &empty)?;
    let refused = dma.commit_loan(tx, None).err().ok_or("empty->absent")?;
    assert_eq!(refused.status(), UCode::InvalidArgument.into());
    assert!(dma.slots.verify_free_slots_wiped());

    // The next writer sees zeros, at the route's alignment.
    let tx = dma.reserve_loan(route, &eight)?;
    let slot = dma.slot_mut(&tx)?;
    assert_eq!((slot.as_ptr().align_offset(64), &*slot), (0, &[0; 8][..]));
    write_at(&mut dma, &tx, 0, b"complete")?;
    dma.commit_loan(tx, Some(8)).map_err(|e| e.status())?;

    // Closing the route drops what is queued, and an open reservation can no longer commit.
    let late = dma.reserve_loan(route, &eight)?;
    dma.close_route(route)?;
    let refused = dma.commit_loan(late, Some(8)).err().ok_or("closed")?;
    assert_eq!(refused.status(), UCode::NotFound.into());
    assert_eq!(dma.slots.free_slots(), SLOTS);
    assert!(dma.slots.verify_free_slots_wiped());
    Ok(())
}

#[test]
fn admission_pinned_sizing_private_scratch_and_unsent_tail() -> TestResult {
    let origin = TransportOrigin(11);
    let route = RouteHandle::new(origin, 0, 0);
    let codec = FixedTopic { topic: topic()? };

    // 1. Misaligned subslice with BOTH honest align 1 AND dishonest align 8 refused before reserve.
    let mut backing = [0u8; SLOTS * SLOT_LEN + 16];
    let offset = match backing.as_ptr().align_offset(8) {
        0 => 1,
        n => n + 1,
    };
    let subslice = &mut backing[offset..offset + SLOTS * SLOT_LEN];
    assert_ne!(subslice.as_ptr().align_offset(8), 0);

    let honest = SlotCustody::<_, SLOTS>::new(origin, Borrowed::new(subslice, 1));
    assert_eq!(
        honest.check_admits(&setup(8)?),
        Err(AdmissionError::InsufficientAlignment {
            required: 8,
            advertised: 1,
        })
    );
    drop(honest);
    let mut dishonest = SlotCustody::<_, SLOTS>::new(origin, Borrowed::new(subslice, 8));
    assert_eq!(
        dishonest.check_admits(&setup(8)?),
        Err(AdmissionError::MisalignedSlotBase {
            slot: 0,
            required: 8,
        })
    );
    let mut scratch = [0xAAu8; 64];
    let refused = dishonest.grant(route, &setup(8)?, &codec, &frame(Some(8))?, &mut scratch);
    assert_eq!(refused.err(), Some(UCode::InvalidArgument.into()));
    assert_eq!(dishonest.free_slots(), SLOTS);
    assert_eq!(scratch, [0u8; 64]);

    // 2. Unwinding codec during grant leaves credit unchanged, storage wiped, and scratch wiped.
    struct PanickingCodec;
    impl USerializedWireCore for PanickingCodec {
        type Message = Header;
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(0x7002)
        }
        fn encode(&self, _: &Header, out: &mut [u8]) -> Result<usize, UStatusCode> {
            out.fill(0xCC);
            resume_unwind(Box::new("host codec panic"));
        }
        fn decode_into(&self, _: &[u8], _: &mut Header) -> Result<(), UStatusCode> {
            Err(UCode::Unimplemented.into())
        }
    }
    let mut slots = SlotCustody::<_, SLOTS>::new(origin, AlignedSlots::<SLOTS, SLOT_LEN>::new());
    let mut scratch = [0xBBu8; 64];
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _ = slots.grant(
            route,
            &setup(64)?,
            &PanickingCodec,
            &frame(Some(8))?,
            &mut scratch,
        );
        Ok::<(), Box<dyn Error>>(())
    }));
    assert!(unwound.is_err());
    assert_eq!(slots.free_slots(), SLOTS);
    assert!(slots.verify_free_slots_wiped());
    assert_eq!(scratch, [0u8; 64]);

    // 3. Faulty codec writing 0xEE across all scratch bytes and returning Ok(1) leaves bytes
    //    1..slot_len completely zero in the shared slot!
    struct ScribblingCodec;
    impl USerializedWireCore for ScribblingCodec {
        type Message = Header;
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(0x7002)
        }
        fn encode(&self, _: &Header, out: &mut [u8]) -> Result<usize, UStatusCode> {
            out.fill(0xEE);
            out[0] = 0x42;
            Ok(1)
        }
        fn decode_into(&self, _: &[u8], _: &mut Header) -> Result<(), UStatusCode> {
            Err(UCode::Unimplemented.into())
        }
    }
    // Check padding & payload zeroing via AlignedSlots + FixedTopic/ScribblingCodec.
    // First, verify standalone write_header zeroes bytes 1..slot_len.
    let mut raw_slot = [0xAAu8; 128];
    let layout = up_binding_core::write_header(
        &ScribblingCodec,
        &setup(64)?,
        &frame(Some(8))?,
        &mut raw_slot,
    )?;
    assert_eq!(layout.header_len(), 1);
    assert_eq!(raw_slot[0], 0x42);
    assert!(raw_slot[1..].iter().all(|b| *b == 0));

    let mut custody = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, SLOT_LEN>::new());
    let mut scratch = [0x77u8; 64];
    let tx = custody.grant(
        route,
        &setup(64)?,
        &ScribblingCodec,
        &frame(Some(8))?,
        &mut scratch,
    )?;
    assert_eq!(scratch, [0u8; 64]);
    assert_eq!(custody.payload_mut(&tx)?, &[0u8; 8]);
    // Verify into_storage fails while reserved.
    let mut custody = match custody.into_storage() {
        Ok(_) => return Err("active custody should not release storage".into()),
        Err((code, custody)) => {
            assert_eq!(code, UCode::FailedPrecondition.into());
            custody
        }
    };
    custody.abort(tx).map_err(|e| e.status())?;
    assert!(custody.verify_free_slots_wiped());
    Ok(())
}

#[test]
fn bounded_publish_clears_unsent_tail_and_fixed_cannot_be_downgraded() -> TestResult {
    // Capture the exact shared-slot payload bytes visible when give_back begins wiping the slot.
    let observed = std::sync::Arc::new(std::sync::Mutex::new([0xFFu8; 8]));
    struct TailSpy {
        slots: AlignedSlots<1, SLOT_LEN>,
        observed: std::sync::Arc<std::sync::Mutex<[u8; 8]>>,
        armed: std::sync::Arc<core::sync::atomic::AtomicBool>,
    }
    impl SlotStorage for TailSpy {
        fn slot_len(&self) -> usize {
            self.slots.slot_len()
        }
        fn align(&self) -> usize {
            self.slots.align()
        }
        fn slot(&self, index: u32) -> Option<&[u8]> {
            self.slots.slot(index)
        }
        fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
            let slot = self.slots.slot_mut(index)?;
            if self.armed.swap(false, core::sync::atomic::Ordering::SeqCst) {
                if let Ok(mut guard) = self.observed.lock() {
                    guard.copy_from_slice(&slot[64..72]);
                }
            }
            Some(slot)
        }
    }
    let armed = std::sync::Arc::new(core::sync::atomic::AtomicBool::new(false));
    let origin = TransportOrigin(12);
    let route = RouteHandle::new(origin, 0, 0);
    let codec = FixedTopic { topic: topic()? };
    let mut custody = SlotCustody::<_, 1>::new(
        origin,
        TailSpy {
            slots: AlignedSlots::new(),
            observed: observed.clone(),
            armed: armed.clone(),
        },
    );
    let mut scratch = [0u8; 64];
    let tx = custody.grant(route, &setup(64)?, &codec, &frame(Some(8))?, &mut scratch)?;
    custody.payload_mut(&tx)?.copy_from_slice(b"sentrest");
    custody.publish(tx, Some(4)).map_err(|e| e.status())?;
    let mark = custody.drain_mark();
    let rx = custody.take(route, mark).ok_or("queued")?;
    assert_eq!(custody.payload(&rx)?, Some(&b"sent"[..]));
    // Arm spy right before give_back wipes slot 0 so we observe exact post-publish shared bytes.
    armed.store(true, core::sync::atomic::Ordering::SeqCst);
    custody.give_back(rx).map_err(|e| e.status())?;
    assert_eq!(
        *observed.lock().map_err(|_| "poison")?,
        *b"sent\0\0\0\0",
        "unsent tail bytes must be zeroed at publish before give_back"
    );
    assert!(custody.verify_free_slots_wiped());

    // Fixed sizing is pinned at grant; publish(tx, Some(4)) refuses even without passing setup!
    let fixed = setup(64)?.with_sizing(PayloadSizing::Fixed);
    let tx = custody.grant(route, &fixed, &codec, &frame(Some(8))?, &mut scratch)?;
    custody.payload_mut(&tx)?.copy_from_slice(b"sentrest");
    let refused = custody.publish(tx, Some(4)).err().ok_or("fixed refuses")?;
    assert_eq!(refused.status(), UCode::InvalidArgument.into());
    assert_eq!(custody.free_slots(), 1);
    assert!(custody.verify_free_slots_wiped());
    Ok(())
}

#[test]
fn the_integrator_picks_the_memory() -> TestResult {
    let origin = TransportOrigin(1);
    let route = RouteHandle::new(origin, 0, 0);
    let codec = FixedTopic { topic: topic()? };
    let mut scratch = [0u8; 64];

    // No slot at all.
    let mut none = SlotCustody::<_, 0>::new(origin, AlignedSlots::<0, 64>::new());
    assert_eq!(
        none.check_admits(&setup(1)?),
        Err(AdmissionError::ZeroSlots)
    );
    let full = none.grant(route, &setup(1)?, &codec, &frame(None)?, &mut scratch);
    assert_eq!(full.err(), Some(UCode::ResourceExhausted.into()));

    // Slots that are too small, or not aligned enough, are refused at setup.
    let small = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, 63>::new());
    assert_eq!(
        small.check_admits(&setup(1)?),
        Err(AdmissionError::PayloadTooLarge {
            max_payload_len: 64,
            slot_len: 63,
        })
    );
    assert!(!small.admits(&setup(1)?));
    let mut memory = [0; SLOTS * SLOT_LEN];
    let borrowed = SlotCustody::<_, 2>::new(origin, Borrowed::new(&mut memory, 1));
    assert!(borrowed.admits(&setup(1)?) && !borrowed.admits(&setup(8)?));

    // The largest payload fits a slot, but not beside this header. The frame is refused and nothing
    // is reserved.
    let mut tight = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, 64>::new());
    assert!(tight.admits(&setup(1)?));
    let refused = tight.grant(route, &setup(1)?, &codec, &frame(Some(45))?, &mut scratch);
    assert_eq!(refused.err(), Some(UCode::InvalidArgument.into()));
    assert_eq!(tight.free_slots(), 1);
    let live = tight.grant(route, &setup(1)?, &codec, &frame(Some(44))?, &mut scratch)?;
    tight.abort(live).map_err(|e| e.status())?;
    assert!(tight.verify_free_slots_wiped());

    // So is a header beyond the route's own limit.
    let mut slots = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, SLOT_LEN>::new());
    let limited = setup(1)?.with_max_metadata_len(19);
    let refused = slots.grant(route, &limited, &codec, &frame(None)?, &mut scratch);
    assert_eq!(refused.err(), Some(UCode::InvalidArgument.into()));
    assert_eq!(slots.free_slots(), 1);
    Ok(())
}

#[test]
fn a_reader_that_does_not_trust_the_writer_copies_once() -> TestResult {
    let path = WriterTrust::LoanExclusive.admission_path()?;
    assert_eq!(path, AdmissionPath::SnapshotUntrustedWriter);
    let mut copy = Snapshot::<8>::new();
    assert_eq!(copy.payload(), None);
    for payload in [Some(&b"01234567"[..]), Some(b"ab"), Some(b""), None] {
        copy.capture(payload)?;
        assert_eq!(copy.payload(), payload);
    }
    copy.capture(Some(b"kept"))?;
    assert_eq!(
        copy.capture(Some(&[0; 9])),
        Err(UCode::ResourceExhausted.into())
    );
    assert_eq!(copy.payload(), Some(&b"kept"[..]));

    // DirectTrustedSealed reads in place. Snapshot copies once.
    let origin = TransportOrigin(4);
    let route = RouteHandle::new(origin, 0, 0);
    let codec = FixedTopic { topic: topic()? };
    let mut custody = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, SLOT_LEN>::new());
    let mut scratch = [0u8; 64];
    let tx = custody.grant(route, &setup(64)?, &codec, &frame(Some(5))?, &mut scratch)?;
    let write_ptr = custody.payload_mut(&tx)?.as_ptr();
    assert_eq!(write_ptr.align_offset(64), 0);
    custody.payload_mut(&tx)?.copy_from_slice(b"hello");
    custody.publish(tx, Some(5)).map_err(|e| e.status())?;
    let mark = custody.drain_mark();
    let rx = custody.take(route, mark).ok_or("queued")?;
    let direct_view = custody.payload(&rx)?.ok_or("present")?;
    assert_eq!(
        direct_view.as_ptr(),
        write_ptr,
        "DirectTrustedSealed must read in place (0 copies)"
    );
    let mut snap = Snapshot::<8>::new();
    snap.capture(Some(direct_view))?;
    let snap_view = snap.payload().ok_or("captured")?;
    assert_eq!(snap_view, b"hello");
    assert_ne!(
        snap_view.as_ptr(),
        write_ptr,
        "Snapshot holds a private copy (1 copy)"
    );
    custody.give_back(rx).map_err(|e| e.status())?;
    Ok(())
}

#[test]
fn tokens_of_another_instance_stale_and_forged_capacity_are_refused() -> TestResult {
    let mut one = Dma::new(1, topic()?, AlignedSlots::<SLOTS, SLOT_LEN>::new());
    let mut two = Dma::new(2, topic()?, AlignedSlots::<SLOTS, SLOT_LEN>::new());
    let stale = UStatusCode::from(UCode::FailedPrecondition);
    let eight = frame(Some(8))?;
    let a = one.prepare_loan_route(&eight, setup(64)?)?;
    let b = two.prepare_loan_route(&eight, setup(64)?)?;
    assert_eq!(
        one.reserve_loan(b, &eight).err(),
        Some(UCode::NotFound.into())
    );

    // Both name slot 0 at generation 0.
    let (mine, theirs) = (one.reserve_loan(a, &eight)?, two.reserve_loan(b, &eight)?);
    assert_eq!(one.slot_mut(&theirs).err(), Some(stale));
    let fail = one
        .commit_loan(theirs, Some(8))
        .err()
        .ok_or("accepted foreign")?;
    assert_eq!(fail.status(), stale);
    let theirs = fail.into_reservation().ok_or("lost writer")?;
    let fail = two.abort_loan(mine).err().ok_or("accepted foreign")?;
    assert_eq!(fail.status(), stale);
    let mine = fail.into_reservation().ok_or("lost writer")?;
    // Forged smaller and larger capacities with matching origin/slot/generation must refuse
    // without mutating the live 8-byte reservation.
    for forged_cap in [4_u32, 16_u32] {
        let forged = TxReservation::issue(TransportOrigin(1), 0, 0, forged_cap);
        assert_eq!(one.slots.route(&forged), Err(stale));
        assert_eq!(one.slot_mut(&forged).err(), Some(stale));
        assert_eq!(
            one.commit_loan(forged, Some(4)).map_err(|r| r.status()),
            Err(stale)
        );
        let forged_abort = TxReservation::issue(TransportOrigin(1), 0, 0, forged_cap);
        assert_eq!(
            one.abort_loan(forged_abort),
            Err(CommitRefused::not_exposed(stale))
        );
    }
    // Live reservation on origin 1 still publishes cleanly, and origin 2 releases cleanly too.
    one.slot_mut(&mine)?.copy_from_slice(b"12345678");
    one.commit_loan(mine, Some(8)).map_err(|e| e.status())?;
    two.abort_loan(theirs).map_err(|e| e.status())?;
    let RxPoll::Frame(rx) = one.try_receive_loan(a, one.loan_drain_mark())? else {
        return Err("missing rx".into());
    };
    let fail = two.return_loan(rx).err().ok_or("accepted foreign")?;
    let rx = fail.into_loan().ok_or("lost loan")?;
    assert_eq!(one.view(&rx)?, Some(&b"12345678"[..]));
    one.return_loan(rx).map_err(|e| e.status())?;
    assert_eq!(one.service(1)?.completed, 1);
    // The generation has moved on, so the same name does not work again.
    let again = TxReservation::issue(TransportOrigin(1), 0, 0, 8);
    assert_eq!(one.abort_loan(again).err().map(|e| e.status()), Some(stale));
    let loan = RxLease::issue(TransportOrigin(1), 0, 1);
    assert_eq!(one.view(&loan).err(), Some(stale));
    assert_eq!(one.return_loan(loan).err().map(|e| e.status()), Some(stale));

    // Both pools are completely free and re-reservable to full capacity.
    assert_eq!(one.slots.free_slots(), SLOTS);
    assert_eq!(two.slots.free_slots(), SLOTS);
    assert!(one.slots.verify_free_slots_wiped());
    assert!(two.slots.verify_free_slots_wiped());
    let (r1a, r1b) = (one.reserve_loan(a, &eight)?, one.reserve_loan(a, &eight)?);
    assert_eq!(
        one.reserve_loan(a, &eight).err(),
        Some(UCode::ResourceExhausted.into())
    );
    one.abort_loan(r1a).map_err(|e| e.status())?;
    one.abort_loan(r1b).map_err(|e| e.status())?;
    let (r2a, r2b) = (two.reserve_loan(b, &eight)?, two.reserve_loan(b, &eight)?);
    assert_eq!(
        two.reserve_loan(b, &eight).err(),
        Some(UCode::ResourceExhausted.into())
    );
    two.abort_loan(r2a).map_err(|e| e.status())?;
    two.abort_loan(r2b).map_err(|e| e.status())?;
    Ok(())
}

#[test]
fn ingress_decode_rejects_semantically_invalid_peer_headers() -> TestResult {
    // Faulty peer codec returning a non-v7 UUID (version 4) and a zero-TTL Request.
    struct FaultyDecoder {
        topic: UUri,
        bad_id: UUID,
    }
    impl USerializedWireCore for FaultyDecoder {
        type Message = Header;
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(0x7002)
        }
        fn encode(&self, _: &Header, _: &mut [u8]) -> Result<usize, UStatusCode> {
            Err(UCode::Unimplemented.into())
        }
        fn decode_into(&self, _: &[u8], out: &mut Header) -> Result<(), UStatusCode> {
            let topic = TopicAddress::new(&self.topic).map_err(|_| UCode::InvalidArgument)?;
            let mut raw = UAttributesRef::publish(
                UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001),
                topic,
            )
            .map_err(|_| UCode::InvalidArgument)?;
            raw.id = Some(self.bad_id);
            raw.encoding = Some(EncodingId(1));
            out.copy_from_raw_ref(&raw)
                .map_err(|_| UCode::ResourceExhausted.into())
        }
    }
    impl USerializedWireOwned for FaultyDecoder {
        fn decode(&self, bytes: &[u8]) -> Result<Header, UStatusCode> {
            let mut out = Header::empty_raw();
            self.decode_into(bytes, &mut out)?;
            Ok(out)
        }
    }

    // Version-4 UUID (non-uProtocol) and wrong-variant v7 UUID are rejected at `ingress_decode`.
    for bad_id in [
        UUID::from_words(0x0190_e4c3_1a2b_4c3d, 0x8e4f_5a6b_7c8d_9e0f),
        UUID::from_words(0x0190_e4c3_1a2b_7c3d, 0xce4f_5a6b_7c8d_9e0f),
    ] {
        let faulty = FaultyDecoder {
            topic: topic()?,
            bad_id,
        };
        assert_eq!(
            read_header(&faulty, b"peer", Some(4)).err(),
            Some(UCode::InvalidArgument.into())
        );
        let mut out = Header::empty_raw();
        assert_eq!(
            read_header_into(&faulty, b"peer", Some(4), &mut out),
            Err(UCode::InvalidArgument.into())
        );
        assert_eq!(out, Header::empty_raw());
    }

    // Through SlotCustody: faulty decode fails at ingress_decode and give_back returns physical credit.
    let origin = TransportOrigin(22);
    let route = RouteHandle::new(origin, 0, 0);
    let good_codec = FixedTopic { topic: topic()? };
    let mut custody = SlotCustody::<_, 1>::new(origin, AlignedSlots::<1, SLOT_LEN>::new());
    let mut scratch = [0u8; 64];
    let tx = custody.grant(
        route,
        &setup(64)?,
        &good_codec,
        &frame(Some(4))?,
        &mut scratch,
    )?;
    custody.payload_mut(&tx)?.copy_from_slice(b"data");
    custody.publish(tx, Some(4)).map_err(|e| e.status())?;
    let mark = custody.drain_mark();
    let rx = custody.take(route, mark).ok_or("queued")?;
    let faulty = FaultyDecoder {
        topic: topic()?,
        bad_id: UUID::from_words(0x0190_e4c3_1a2b_4c3d, 0x8e4f_5a6b_7c8d_9e0f),
    };
    assert_eq!(
        custody.header(&rx, &faulty).err(),
        Some(UCode::InvalidArgument.into())
    );
    let mut out = Header::empty_raw();
    assert_eq!(
        custody.header_into(&rx, &faulty, &mut out),
        Err(UCode::InvalidArgument.into())
    );
    assert_eq!(out, Header::empty_raw());
    custody.give_back(rx).map_err(|e| e.status())?;
    assert_eq!(custody.free_slots(), 1);
    assert!(custody.verify_free_slots_wiped());
    Ok(())
}
