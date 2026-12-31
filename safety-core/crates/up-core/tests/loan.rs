// SPDX-License-Identifier: Apache-2.0
//! Scoped zero-copy loan helpers, checked slot cursors, disjoint gateway
//! transforms, in-place wire decoding, and binary custody conversions.
#![allow(clippy::arithmetic_side_effects)]

use core::error::Error;
use up_core::frame::{AdmissionPath, DrainMark, PayloadSizing, RxRoute, TransportOrigin};
use up_core::lease::{RxLease, TxReservation};
use up_core::loan::{
    bridge_with, publish_with, receive_and_transform_with, receive_with, transform_with,
    AcquiredOutcome, EnvelopedInPlaceReader, EnvelopedNativeReader, EnvelopedNativeWriter,
    EnvelopedTransform, EnvelopedWriter, LoanReader, LoanTransform, LoanWriter, PublishFailure,
    ReceiveFailure, ReceiveFault, ReceiveOutcome, SliceWriter, SlotCursor, TransformFailure,
    TransformOutcome, UZeroCopyDisjointSlots, UZeroCopyTransformCore, VerifiedReader,
    WireInPlaceReader, WireWriter, WriteFault,
};
use up_core::loopback::Loopback;
use up_core::platform::{Endian, PowerOfTwoAlign};
use up_core::profiles::{CompactBus, CompactFrame, StandardBus, StandardFrame};
use up_core::transport::{
    prepare_bidi_route, CommitRefused, DeliveryError, Exposure, HandoffRefused, ReturnRefused,
    RxPoll, ServiceReport, SettledCommitError,
};
use up_core::wire::{
    inspect_view_checked, open_native_view, wire_outer_extent, NoEnvelope, UNativeWire,
    UNativeWireView, USerializedWireCore, VerifiedSpan, VerifiedView, WireEnvelope,
    WireEnvelopeVerify,
};
use up_core::{
    EncodingId, FrameMeta, FrameMetaRef, RouteDirection, RouteHandle, RouteSetup, TopicAddress,
    UAttributes, UAttributesRef, UCode, UMessageType, UStatusCode, UUri, UZeroCopyTransportCore,
    WireFormatId, UUID,
};

type Outcome = Result<(), Box<dyn Error>>;
type Frame = FrameMeta<16, 128>;
type Bus = Loopback<4, 32, 16, 128>;

const ONE: TransportOrigin = TransportOrigin(1);
const TWO: TransportOrigin = TransportOrigin(2);
const ALL: DrainMark = DrainMark(u64::MAX);

static TOPIC: UUri = UUri::from_packed_fields(
    up_core::AuthorityName::empty(),
    up_core::EntityId::from_parts(0x10AB, 1),
    1,
    0x8001,
);
const GOOD: UUID = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);

fn ok<T, E: core::fmt::Display>(result: Result<T, E>) -> Result<T, Box<dyn Error>> {
    result.map_err(|error| error.to_string().into())
}

fn header(payload: bool) -> UAttributesRef<'static> {
    UAttributesRef {
        kind: Some(UMessageType::Publish),
        id: Some(GOOD),
        source: Some(&TOPIC),
        encoding: payload.then_some(EncodingId(1)),
        ..UAttributesRef::empty()
    }
}

fn frame(len: Option<usize>, format: u16) -> Result<Frame, UStatusCode> {
    Frame::for_len(&header(len.is_some()), len, WireFormatId(format))
}

fn bidi(max: u32) -> Result<RouteSetup, UStatusCode> {
    RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        max,
    )
}

fn publish_bytes<P: UZeroCopyTransportCore<16, 128>>(
    port: &mut P,
    route: RouteHandle,
    format: u16,
    bytes: &[u8],
) -> Outcome {
    ok(publish_with(
        port,
        route,
        &frame(Some(bytes.len()), format)?,
        &mut SliceWriter(bytes),
    ))
}

fn recv_frame<P: UZeroCopyTransportCore<16, 128>>(
    port: &mut P,
    route: RouteHandle,
) -> Result<RxLease, Box<dyn Error>> {
    match port.try_receive_loan(route, ALL)? {
        RxPoll::Frame(rx) => Ok(rx),
        _ => Err("missing frame".into()),
    }
}

#[test]
fn slot_cursor_encodes_endianness_zeros_and_latches_overrun() -> Outcome {
    let mut slot = [0xAA; 20];
    let mut cursor = SlotCursor::default();
    assert_eq!(cursor.written(), 0);
    assert_eq!(cursor.remaining(&slot), 20);
    assert!(!cursor.is_overrun());

    cursor.put_u8(&mut slot, 0x7F)?;
    cursor.put_u16(Endian::Little, &mut slot, 0x1234)?;
    cursor.put_u16(Endian::Big, &mut slot, 0x1234)?;
    cursor.put_u32(Endian::Little, &mut slot, 0x0102_0304)?;
    cursor.put_u64(Endian::Big, &mut slot, 0x0102_0304_0506_0708)?;
    cursor.put_zeros(&mut slot, 2)?;
    cursor.put_slice(&mut slot, &[0xEE])?;
    assert_eq!(cursor.written(), 20);
    assert_eq!(cursor.remaining(&slot), 0);
    assert_eq!(cursor.finish(), Ok(20));
    assert_eq!(
        slot,
        [
            0x7F, 0x34, 0x12, 0x12, 0x34, 0x04, 0x03, 0x02, 0x01, 0x01, 0x02, 0x03, 0x04, 0x05,
            0x06, 0x07, 0x08, 0x00, 0x00, 0xEE,
        ]
    );

    // Overrun latches and rejects even zero-length follow-ups.
    assert_eq!(cursor.put_u8(&mut slot, 1), Err(UCode::OutOfRange.into()));
    assert!(cursor.is_overrun());
    assert_eq!(
        cursor.put_slice(&mut slot, &[]),
        Err(UCode::OutOfRange.into())
    );
    assert_eq!(
        cursor.put_zeros(&mut slot, 0),
        Err(UCode::OutOfRange.into())
    );
    assert_eq!(cursor.finish(), Err(UCode::OutOfRange.into()));
    Ok(())
}

struct CountingWriter {
    calls: usize,
    mode: u8,
}

impl LoanWriter for CountingWriter {
    fn write(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        self.calls += 1;
        match self.mode {
            0 => Ok(0),
            1 => {
                // Short write after dirtying the entire offer.
                slot.fill(0xCC);
                if let Some(head) = slot.get_mut(..2) {
                    head.copy_from_slice(b"ok");
                }
                Ok(2)
            }
            2 => {
                slot.fill(0xDD);
                Err(UCode::DataLoss.into())
            }
            3 => {
                slot.fill(0xEE);
                Ok(u32::try_from(slot.len()).unwrap_or(u32::MAX) + 1)
            }
            _ => {
                slot.fill(0xFF);
                Err(UCode::Ok.into())
            }
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum SpyFault {
    None,
    WorkLimit,
    ShortSlot,
    FailSlotAndAbortForeign,
    FailView,
    MismatchViewAbsent,
    MismatchViewLen,
    FailReturnConsumed,
    FailReturnForeign,
    FailAbortUncertainAndReturnFailedPrecondition,
}

struct SpyPort {
    inner: Bus,
    aborts: usize,
    nonzero_on_abort: usize,
    returns: usize,
    fault: SpyFault,
}

impl SpyPort {
    fn new(inner: Bus) -> Self {
        Self {
            inner,
            aborts: 0,
            nonzero_on_abort: 0,
            returns: 0,
            fault: SpyFault::None,
        }
    }
}

impl UZeroCopyTransportCore<16, 128> for SpyPort {
    fn prepare_loan_route(
        &mut self,
        metadata: &Frame,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.inner.prepare_loan_route(metadata, setup)
    }

    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        self.inner.close_route(route)
    }

    fn admission(&self, route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        self.inner.admission(route)
    }

    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        metadata: &Frame,
    ) -> Result<TxReservation, UStatusCode> {
        self.inner.reserve_loan(route, metadata)
    }

    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        if self.fault == SpyFault::FailSlotAndAbortForeign {
            return Err(UCode::Unavailable.into());
        }
        let slice = self.inner.slot_mut(reservation)?;
        let len = slice.len();
        if self.fault == SpyFault::ShortSlot && len > 0 {
            slice
                .get_mut(..len - 1)
                .ok_or_else(|| UCode::Internal.into())
        } else {
            Ok(slice)
        }
    }

    fn commit_loan(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        self.inner.commit_loan(reservation, written)
    }

    fn abort_loan(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        self.aborts += 1;
        if self.fault == SpyFault::None {
            if let Ok(bytes) = self.inner.slot_mut(&reservation) {
                if bytes.iter().any(|&b| b != 0) {
                    self.nonzero_on_abort += 1;
                }
            }
        }
        if self.fault == SpyFault::FailSlotAndAbortForeign {
            return Err(CommitRefused::rejected(TWO, reservation));
        }
        if self.fault == SpyFault::FailAbortUncertainAndReturnFailedPrecondition {
            self.inner.abort_loan(reservation)?;
            return Err(
                CommitRefused::new(UCode::FailedPrecondition.into(), Exposure::Uncertain)
                    .unwrap_or_else(|| CommitRefused::not_exposed(UCode::Internal.into())),
            );
        }
        self.inner.abort_loan(reservation)
    }

    fn loan_drain_mark(&self) -> DrainMark {
        self.inner.loan_drain_mark()
    }

    fn try_receive_loan(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode> {
        if self.fault == SpyFault::WorkLimit {
            return Ok(RxPoll::WorkLimit);
        }
        self.inner.try_receive_loan(route, mark)
    }

    fn view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        if self.fault == SpyFault::FailView {
            return Err(UCode::Ok.into());
        }
        if self.fault == SpyFault::MismatchViewAbsent {
            return Ok(None);
        }
        if self.fault == SpyFault::MismatchViewLen {
            let slice = self.inner.view(loan)?;
            return Ok(slice.and_then(|bytes| bytes.get(..bytes.len().saturating_sub(1))));
        }
        self.inner.view(loan)
    }

    fn lease_meta(&self, loan: &RxLease) -> Result<&Frame, UStatusCode> {
        self.inner.lease_meta(loan)
    }

    fn return_loan(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        self.returns += 1;
        if self.fault == SpyFault::FailReturnForeign {
            return Err(ReturnRefused::rejected(TWO, loan));
        }
        self.inner.return_loan(loan)?;
        if self.fault == SpyFault::FailReturnConsumed {
            return Err(ReturnRefused::consumed(UCode::DataLoss.into()));
        }
        if self.fault == SpyFault::FailAbortUncertainAndReturnFailedPrecondition {
            return Err(ReturnRefused::consumed(UCode::FailedPrecondition.into()));
        }
        Ok(())
    }

    fn service(&mut self, work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        self.inner.service(work_limit)
    }
}

impl UZeroCopyDisjointSlots for SpyPort {
    fn disjoint_slots_mut(
        &mut self,
        rx: &RxLease,
        tx: &TxReservation,
    ) -> Result<(&mut [u8], &[u8], bool), UStatusCode> {
        if self.fault == SpyFault::FailView {
            return Err(UCode::Unavailable.into());
        }
        self.inner.disjoint_slots_mut(rx, tx)
    }
}

impl UZeroCopyTransformCore<16, 128> for SpyPort {
    fn transform_into<X: LoanTransform>(
        &mut self,
        rx: &RxLease,
        tx: &TxReservation,
        op: &mut X,
    ) -> Result<u32, UStatusCode> {
        self.inner.transform_into(rx, tx, op)
    }
}

#[test]
fn publish_with_handles_absent_empty_short_writes_and_faults() -> Outcome {
    let mut bus = Bus::new(ONE);
    let route = bus.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    let fixed_route = bus.prepare_loan_route(
        &frame(None, 2)?,
        bidi(16)?.with_sizing(PayloadSizing::Fixed),
    )?;

    // Absent payload bypasses the writer completely.
    let mut writer = CountingWriter { calls: 0, mode: 2 };
    ok(publish_with(&mut bus, route, &frame(None, 2)?, &mut writer))?;
    assert_eq!(writer.calls, 0);
    let rx = recv_frame(&mut bus, route)?;
    assert_eq!(bus.view(&rx)?, None);
    ok(bus.return_loan(rx))?;

    // Present empty payload invokes the writer once with an empty slice.
    let mut empty_writer = CountingWriter { calls: 0, mode: 0 };
    ok(publish_with(
        &mut bus,
        route,
        &frame(Some(0), 2)?,
        &mut empty_writer,
    ))?;
    assert_eq!(empty_writer.calls, 1);
    let rx = recv_frame(&mut bus, route)?;
    assert_eq!(bus.view(&rx)?, Some(&[][..]));
    ok(bus.return_loan(rx))?;

    // Bounded short write commits the written prefix and zeroes the unused tail.
    let mut short = CountingWriter { calls: 0, mode: 1 };
    ok(publish_with(
        &mut bus,
        route,
        &frame(Some(6), 2)?,
        &mut short,
    ))?;
    let rx = recv_frame(&mut bus, route)?;
    assert_eq!(bus.view(&rx)?, Some(&b"ok"[..]));
    assert_eq!(bus.lease_meta(&rx)?.payload_len(), Some(2));
    assert!(
        bus.verify_loan_tail_wiped(&rx),
        "short write must zero unused tail bytes [2..6] before return_loan"
    );
    ok(bus.return_loan(rx))?;
    assert!(bus.verify_free_slots_wiped());

    // SliceWriter works for normal payloads.
    publish_bytes(&mut bus, route, 2, b"hello!")?;
    let rx = recv_frame(&mut bus, route)?;
    assert_eq!(bus.view(&rx)?, Some(&b"hello!"[..]));
    ok(bus.return_loan(rx))?;

    // Short write on a Fixed route triggers a consuming commit refusal with ZERO second abort.
    let mut spy = SpyPort::new(bus);
    let mut short_fixed = CountingWriter { calls: 0, mode: 1 };
    let err = publish_with(&mut spy, fixed_route, &frame(Some(6), 2)?, &mut short_fixed)
        .err()
        .ok_or("fixed short write accepted")?;
    assert_eq!(spy.aborts, 0);
    assert_eq!(err.status(), UCode::InvalidArgument.into());
    assert_eq!(err.exposure(), Exposure::NotExposed);
    let settled = err
        .into_settled()
        .map_err(|_| "unexpected retained ticket")?;
    assert_eq!(settled.status(), UCode::InvalidArgument.into());
    assert_eq!(spy.inner.free_slots(), 4);

    // Writer fault wipes and aborts once.
    let mut failing = CountingWriter { calls: 0, mode: 2 };
    let err = publish_with(&mut spy, route, &frame(Some(4), 2)?, &mut failing)
        .err()
        .ok_or("failing writer accepted")?;
    assert_eq!(spy.aborts, 1);
    assert_eq!(
        spy.nonzero_on_abort, 0,
        "publish_with must wipe dirty slot bytes before abort_loan"
    );
    assert!(spy.inner.verify_free_slots_wiped());
    assert_eq!(
        err,
        PublishFailure::Write {
            fault: WriteFault::Writer(UCode::DataLoss.into()),
            abort_refused: None,
        }
    );

    // Malformed OK error from writer fails closed to Internal.
    let mut ok_fault = CountingWriter { calls: 0, mode: 4 };
    let err = publish_with(&mut spy, route, &frame(Some(4), 2)?, &mut ok_fault)
        .err()
        .ok_or("ok fault accepted")?;
    assert_eq!(err.status(), UCode::Internal.into());
    assert_eq!(spy.nonzero_on_abort, 0);
    assert!(spy.inner.verify_free_slots_wiped());

    // Writer overclaim wipes and aborts once.
    let mut overclaim = CountingWriter { calls: 0, mode: 3 };
    let err = publish_with(&mut spy, route, &frame(Some(4), 2)?, &mut overclaim)
        .err()
        .ok_or("overclaim accepted")?;
    assert_eq!(spy.nonzero_on_abort, 0);
    assert!(spy.inner.verify_free_slots_wiped());
    assert_eq!(
        err,
        PublishFailure::Write {
            fault: WriteFault::Overclaim {
                claimed: 5,
                capacity: 4,
            },
            abort_refused: None,
        }
    );

    // Short slot slice triggers WriteFault::Slot(Internal) without invoking writer.
    spy.fault = SpyFault::ShortSlot;
    let mut untouched = CountingWriter { calls: 0, mode: 0 };
    let err = publish_with(&mut spy, route, &frame(Some(4), 2)?, &mut untouched)
        .err()
        .ok_or("short slot accepted")?;
    assert_eq!(untouched.calls, 0);
    assert_eq!(
        err,
        PublishFailure::Write {
            fault: WriteFault::Slot(UCode::Internal.into()),
            abort_refused: None,
        }
    );
    spy.fault = SpyFault::None;

    // Refused abort preserves retained reservation custody and refuses into_settled().
    spy.fault = SpyFault::FailSlotAndAbortForeign;
    let err = publish_with(&mut spy, route, &frame(Some(4), 2)?, &mut untouched)
        .err()
        .ok_or("slot failure accepted")?;
    let still_held = err
        .into_settled()
        .err()
        .ok_or("settled despite retained reservation")?;
    let PublishFailure::Write {
        fault: WriteFault::Slot(slot_code),
        abort_refused: Some(debt),
    } = still_held
    else {
        return Err("wrong PublishFailure variant".into());
    };
    assert_eq!(slot_code, UCode::Unavailable.into());
    let tx = debt.into_reservation().ok_or("lost reservation")?;
    ok(spy.inner.abort_loan(tx))?;
    assert_eq!(spy.inner.free_slots(), 4);

    // Verify free slots are wiped without calling reserve_loan, including after direct abort.
    assert!(spy.inner.verify_free_slots_wiped());
    let tx = spy.inner.reserve_loan(route, &frame(Some(16), 2)?)?;
    spy.inner.slot_mut(&tx)?.fill(0xAB);
    ok(spy.inner.abort_loan(tx))?;
    assert!(spy.inner.verify_free_slots_wiped());
    Ok(())
}

struct RecordingReader {
    observed: Vec<Option<Vec<u8>>>,
    fail: Option<UStatusCode>,
}

impl LoanReader for RecordingReader {
    fn read(&mut self, _meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.observed.push(bytes.map(<[u8]>::to_vec));
        match self.fail {
            Some(code) => Err(code),
            None => Ok(()),
        }
    }
}

#[test]
fn receive_with_returns_leases_and_preserves_return_custody() -> Outcome {
    let mut bus = Bus::new(ONE);
    let route = bus.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;

    let mut reader = RecordingReader {
        observed: Vec::new(),
        fail: None,
    };
    assert_eq!(
        ok(receive_with(&mut bus, route, ALL, &mut reader))?,
        ReceiveOutcome::Empty
    );

    publish_bytes(&mut bus, route, 2, b"xyz")?;
    assert_eq!(
        ok(receive_with(&mut bus, route, ALL, &mut reader))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(reader.observed, vec![Some(b"xyz".to_vec())]);
    assert_eq!(bus.free_slots(), 4);

    // Reader refusal still returns the lease once and reports ReceiveFault::Reader.
    publish_bytes(&mut bus, route, 2, b"hi")?;
    reader.fail = Some(UCode::PermissionDenied.into());
    assert_eq!(
        ok(receive_with(&mut bus, route, ALL, &mut reader))?,
        ReceiveOutcome::Failed(ReceiveFault::Reader(UCode::PermissionDenied.into()))
    );
    assert_eq!(bus.free_slots(), 4);

    // Poll refusal does not acquire a lease.
    let bad_route = RouteHandle::new(ONE, 99, 0);
    assert_eq!(
        ok(receive_with(&mut bus, bad_route, ALL, &mut reader))?,
        ReceiveOutcome::Failed(ReceiveFault::Poll(UCode::NotFound.into()))
    );

    // Access failure (malformed OK view error -> Internal) still returns lease.
    publish_bytes(&mut bus, route, 2, b"ab")?;
    let mut spy = SpyPort::new(bus);
    spy.fault = SpyFault::FailView;
    reader.fail = None;
    assert_eq!(
        ok(receive_with(&mut spy, route, ALL, &mut reader))?,
        ReceiveOutcome::Failed(ReceiveFault::Access(UCode::Internal.into()))
    );
    assert_eq!(spy.returns, 1);
    assert_eq!(spy.inner.free_slots(), 4);
    spy.fault = SpyFault::None;

    // Refused return with foreign lease preserves both outcome and lease custody.
    publish_bytes(&mut spy, route, 2, b"cd")?;
    spy.fault = SpyFault::FailReturnForeign;
    let err: ReceiveFailure = receive_with(&mut spy, route, ALL, &mut reader)
        .err()
        .ok_or("expected ReceiveFailure")?;
    assert_eq!(err.outcome(), AcquiredOutcome::Frame);
    assert_eq!(
        err.return_refused().status(),
        UCode::FailedPrecondition.into()
    );
    let (outcome, debt) = err.into_parts();
    assert_eq!(outcome, AcquiredOutcome::Frame);
    let held = debt.into_loan().ok_or("lost lease")?;
    ok(spy.inner.return_loan(held))?;
    assert_eq!(spy.inner.free_slots(), 4);
    Ok(())
}

struct XorTransform {
    mask: u8,
    fail: Option<UStatusCode>,
    overclaim: bool,
}

impl LoanTransform for XorTransform {
    fn apply(
        &mut self,
        _rx_meta: &FrameMetaRef<'_>,
        input: Option<&[u8]>,
        output: &mut [u8],
    ) -> Result<u32, UStatusCode> {
        output.fill(0x99);
        if let Some(code) = self.fail {
            return Err(code);
        }
        if self.overclaim {
            return Ok(u32::try_from(output.len()).unwrap_or(u32::MAX) + 1);
        }
        let bytes = input.unwrap_or(&[]);
        for (dst, src) in output.iter_mut().zip(bytes.iter()) {
            *dst = *src ^ self.mask;
        }
        Ok(u32::try_from(bytes.len()).unwrap_or(0))
    }
}

#[test]
fn disjoint_zero_copy_transform_covers_both_slot_orders_and_faults() -> Outcome {
    let mut bus = Bus::new(ONE);
    let rx_route = bus.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    let tx_route = bus.prepare_loan_route(&frame(None, 3)?, bidi(16)?)?;

    // Order 1: rx_slot (0) < tx_slot (1), plus short write tail wipe (4 written into 8-byte slot).
    publish_bytes(&mut bus, rx_route, 2, b"ping")?;
    let rx0 = recv_frame(&mut bus, rx_route)?;
    let tx1 = bus.reserve_loan(tx_route, &frame(Some(8), 3)?)?;
    assert!(rx0.slot() < tx1.slot());
    let mut xor = XorTransform {
        mask: 0x55,
        fail: None,
        overclaim: false,
    };
    assert_eq!(ok(transform_with(&mut bus, rx0, tx1, true, &mut xor))?, 4);
    let out0 = recv_frame(&mut bus, tx_route)?;
    assert_eq!(
        bus.view(&out0)?,
        Some(&[b'p' ^ 0x55, b'i' ^ 0x55, b'n' ^ 0x55, b'g' ^ 0x55][..])
    );
    assert!(
        bus.verify_loan_tail_wiped(&out0),
        "transform short write must zero unused tail bytes [4..8] before return_loan"
    );
    ok(bus.return_loan(out0))?;
    assert_eq!(bus.free_slots(), 4);
    assert!(bus.verify_free_slots_wiped());

    // Order 2: tx_slot (0) < rx_slot (1).
    let tx0 = bus.reserve_loan(tx_route, &frame(Some(8), 3)?)?;
    publish_bytes(&mut bus, rx_route, 2, b"pong")?;
    let rx1 = recv_frame(&mut bus, rx_route)?;
    assert!(tx0.slot() < rx1.slot());
    assert_eq!(ok(transform_with(&mut bus, rx1, tx0, true, &mut xor))?, 4);
    let out1 = recv_frame(&mut bus, tx_route)?;
    assert_eq!(
        bus.view(&out1)?,
        Some(&[b'p' ^ 0x55, b'o' ^ 0x55, b'n' ^ 0x55, b'g' ^ 0x55][..])
    );
    assert!(
        bus.verify_loan_tail_wiped(&out1),
        "transform short write must zero unused tail bytes [4..8] before return_loan"
    );
    ok(bus.return_loan(out1))?;
    assert_eq!(bus.free_slots(), 4);
    assert!(bus.verify_free_slots_wiped());

    // Aliasing / stale / overclaim / callback error wipe TX and leave RX intact for caller.
    publish_bytes(&mut bus, rx_route, 2, b"safe")?;
    let rx = recv_frame(&mut bus, rx_route)?;
    let tx = bus.reserve_loan(tx_route, &frame(Some(4), 3)?)?;
    let fake_same_slot = TxReservation::issue(ONE, rx.slot(), rx.generation(), 4);
    assert_eq!(
        bus.transform_into(&rx, &fake_same_slot, &mut xor),
        Err(UCode::FailedPrecondition.into())
    );
    let mut bad_op = XorTransform {
        mask: 0,
        fail: Some(UCode::Aborted.into()),
        overclaim: false,
    };
    assert_eq!(
        bus.transform_into(&rx, &tx, &mut bad_op),
        Err(UCode::Aborted.into())
    );
    assert_eq!(bus.slot_mut(&tx)?, [0; 4]);
    let mut over_op = XorTransform {
        mask: 0,
        fail: None,
        overclaim: true,
    };
    assert_eq!(
        bus.transform_into(&rx, &tx, &mut over_op),
        Err(UCode::OutOfRange.into())
    );
    assert_eq!(bus.slot_mut(&tx)?, [0; 4]);
    assert_eq!(bus.view(&rx)?, Some(&b"safe"[..]));
    ok(bus.abort_loan(tx))?;
    ok(bus.return_loan(rx))?;

    // Simultaneous failure triple: accepted TX commit is NOT erased when RX return fails.
    publish_bytes(&mut bus, rx_route, 2, b"keep")?;
    let rx = recv_frame(&mut bus, rx_route)?;
    let tx = bus.reserve_loan(tx_route, &frame(Some(4), 3)?)?;
    let mut spy = SpyPort::new(bus);
    spy.fault = SpyFault::FailReturnConsumed;
    let err: TransformFailure = transform_with(&mut spy, rx, tx, true, &mut xor)
        .err()
        .ok_or("expected TransformFailure")?;
    assert_eq!(err.cause(), None);
    assert_eq!(err.tx_refused(), None);
    assert_eq!(
        err.rx_refused().map(ReturnRefused::status),
        Some(UCode::DataLoss.into())
    );
    let (cause, tx_refused, rx_refused) = err.into_parts();
    assert_eq!(cause, None);
    assert_eq!(tx_refused, None);
    assert_eq!(
        rx_refused.map(|r| r.into_settled().ok()),
        Some(Some(UCode::DataLoss.into()))
    );
    // The committed TX frame is still delivered!
    let delivered = recv_frame(&mut spy.inner, tx_route)?;
    assert_eq!(
        spy.inner.view(&delivered)?,
        Some(&[b'k' ^ 0x55, b'e' ^ 0x55, b'e' ^ 0x55, b'p' ^ 0x55][..])
    );
    ok(spy.inner.return_loan(delivered))?;

    // 1-slot pool pressure: reserving TX fails cleanly while RX stays intact.
    let mut one_slot = CompactBus::<1, 16>::new(ONE);
    let compact_meta = CompactFrame::for_len(&header(Some(4).is_some()), Some(4), WireFormatId(1))?;
    let r = one_slot.prepare_loan_route(&compact_meta, bidi(16)?)?;
    ok(publish_with(
        &mut one_slot,
        r,
        &compact_meta,
        &mut SliceWriter(b"solo"),
    ))?;
    let RxPoll::Frame(solo_rx) = one_slot.try_receive_loan(r, ALL)? else {
        return Err("missing solo rx".into());
    };
    assert_eq!(
        one_slot.reserve_loan(r, &compact_meta),
        Err(UCode::ResourceExhausted.into())
    );
    assert_eq!(one_slot.view(&solo_rx)?, Some(&b"solo"[..]));
    ok(one_slot.return_loan(solo_rx))?;
    Ok(())
}

struct InPlaceCodec;

impl USerializedWireCore for InPlaceCodec {
    type Message = UAttributes<8, 55>;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x42)
    }

    fn encode(&self, msg: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let token = msg.token().unwrap_or(&[]);
        let room = out.get_mut(..token.len()).ok_or(UCode::ResourceExhausted)?;
        room.copy_from_slice(token);
        Ok(token.len())
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
        let view = UAttributesRef {
            kind: Some(UMessageType::Publish),
            id: Some(GOOD),
            source: Some(&TOPIC),
            token: (!bytes.is_empty()).then_some(bytes),
            ..UAttributesRef::empty()
        };
        out.copy_from_raw_ref(&view)
            .map_err(|_| UCode::ResourceExhausted.into())
    }
}

#[test]
fn in_place_decode_and_frame_empty_raw_keep_state_on_refusal() -> Outcome {
    let mut attrs = UAttributes::<8, 55>::empty_raw();
    InPlaceCodec.decode_into(b"tok123", &mut attrs)?;
    assert_eq!(attrs.token(), Some(&b"tok123"[..]));
    // Oversize decode leaves previous contents intact.
    assert_eq!(
        InPlaceCodec.decode_into(b"123456789", &mut attrs),
        Err(UCode::ResourceExhausted.into())
    );
    assert_eq!(attrs.token(), Some(&b"tok123"[..]));
    // Shorter decode updates cleanly.
    InPlaceCodec.decode_into(b"hi", &mut attrs)?;
    assert_eq!(attrs.token(), Some(&b"hi"[..]));

    // FrameMeta::empty_raw + copy_from_raw_ref
    let mut slot = FrameMeta::<8, 55>::empty_raw();
    assert_eq!(slot.payload_len(), None);
    let view = UAttributesRef::publish(GOOD, TopicAddress::new(&TOPIC)?)?
        .with_encoding(EncodingId(7))
        .with_token(b"abc");
    slot.copy_from_raw_ref(&view, Some(12), WireFormatId(3))?;
    assert_eq!(slot.payload_len(), Some(12));
    assert_eq!(slot.wire_format(), WireFormatId(3));
    assert_eq!(slot.attributes().token(), Some(&b"abc"[..]));

    // Refused update preserves previous FrameMeta contents.
    let bad = UAttributesRef {
        token: Some(b"123456789"),
        ..view
    };
    assert_eq!(
        slot.copy_from_raw_ref(&bad, Some(99), WireFormatId(9)),
        Err(UCode::ResourceExhausted.into())
    );
    assert_eq!(slot.payload_len(), Some(12));
    assert_eq!(slot.wire_format(), WireFormatId(3));
    assert_eq!(slot.attributes().token(), Some(&b"abc"[..]));
    Ok(())
}

#[test]
fn binary_custody_into_settled_and_into_parts_enforce_ticket_presence() -> Outcome {
    let tx = TxReservation::issue(ONE, 1, 2, 16);
    let foreign_commit = CommitRefused::rejected(TWO, tx);
    let still_held = foreign_commit
        .into_settled()
        .err()
        .ok_or("foreign commit settled with live ticket")?;
    let (status, exposure, recovered) = still_held.into_parts();
    assert_eq!(status, UCode::FailedPrecondition.into());
    assert_eq!(exposure, Exposure::NotExposed);
    assert_eq!(recovered, Some(TxReservation::issue(ONE, 1, 2, 16)));

    let local_commit = CommitRefused::not_exposed(UCode::Unavailable.into());
    let settled: SettledCommitError = local_commit
        .into_settled()
        .map_err(|_| "local commit failed to settle")?;
    assert_eq!(settled.status(), UCode::Unavailable.into());
    assert_eq!(settled.exposure(), Exposure::NotExposed);

    let handoff_held = HandoffRefused::not_exposed(
        UCode::InvalidArgument.into(),
        Some(TxReservation::issue(ONE, 0, 0, 4)),
    );
    let handoff_held = handoff_held
        .into_settled()
        .err()
        .ok_or("handoff with ticket settled")?;
    let (hs, he, hr) = handoff_held.into_parts();
    assert_eq!(hs, UCode::InvalidArgument.into());
    assert_eq!(he, Exposure::NotExposed);
    assert!(hr.is_some());

    let handoff_spent = HandoffRefused::not_exposed(UCode::Unavailable.into(), None);
    let settled = handoff_spent
        .into_settled()
        .map_err(|_| "spent handoff failed to settle")?;
    assert_eq!(settled.status(), UCode::Unavailable.into());

    let rx = RxLease::issue(ONE, 0, 1);
    let foreign_ret = ReturnRefused::rejected(TWO, rx);
    let foreign_ret = foreign_ret
        .into_settled()
        .err()
        .ok_or("foreign return settled")?;
    let (rs, rl) = foreign_ret.into_parts();
    assert_eq!(rs, UCode::FailedPrecondition.into());
    assert_eq!(rl, Some(RxLease::issue(ONE, 0, 1)));

    let consumed_ret = ReturnRefused::consumed(UCode::DataLoss.into());
    assert_eq!(
        consumed_ret.into_settled().ok(),
        Some(UCode::DataLoss.into())
    );
    Ok(())
}

#[test]
fn receive_with_rejects_mismatched_view_without_invoking_reader() -> Outcome {
    let mut spy = SpyPort::new(Bus::new(ONE));
    let route = spy.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    let mut reader = RecordingReader {
        observed: Vec::new(),
        fail: None,
    };

    for fault in [SpyFault::MismatchViewAbsent, SpyFault::MismatchViewLen] {
        spy.fault = SpyFault::None;
        publish_bytes(&mut spy, route, 2, b"abc")?;
        let returns_before = spy.returns;
        spy.fault = fault;
        assert_eq!(
            ok(receive_with(&mut spy, route, ALL, &mut reader))?,
            ReceiveOutcome::Failed(ReceiveFault::Access(UCode::Internal.into()))
        );
        assert!(reader.observed.is_empty());
        assert_eq!(spy.returns, returns_before + 1);
        assert_eq!(spy.inner.free_slots(), 4);
    }
    Ok(())
}

#[test]
fn loan_display_formats_outcomes_and_normalizes_zero() -> Outcome {
    let zero = UStatusCode::from_code(UCode::Ok);
    let internal = UStatusCode::from_code(UCode::Internal);
    assert_eq!(
        WriteFault::Overclaim {
            claimed: 9,
            capacity: 4
        }
        .to_string(),
        "writer claimed more bytes than reserved (9/4)"
    );
    assert_eq!(
        WriteFault::Overclaim {
            claimed: 9,
            capacity: 4
        }
        .status(),
        UCode::OutOfRange.into()
    );
    assert_eq!(ReceiveOutcome::Empty.to_string(), "queue empty");
    assert_eq!(ReceiveOutcome::Frame.to_string(), "frame read and returned");
    assert_eq!(ReceiveOutcome::WorkLimit.to_string(), "work limit reached");
    assert_eq!(AcquiredOutcome::Frame.to_string(), "frame observed");

    let max_debt = CommitRefused::new(UCode::FailedPrecondition.into(), Exposure::Uncertain)
        .ok_or("expected uncertain commit refusal")?;
    let pf_long = PublishFailure::Write {
        fault: WriteFault::Slot(UCode::FailedPrecondition.into()),
        abort_refused: Some(max_debt),
    };
    assert_eq!(
        pf_long.to_string(),
        "write failed (slot access failed: FAILED_PRECONDITION) and abort refused: \
         commit refused with FAILED_PRECONDITION: a receiver may have seen the frame"
    );
    let pf_debt = PublishFailure::Write {
        fault: WriteFault::Writer(zero),
        abort_refused: Some(CommitRefused::not_exposed(UStatusCode::from_raw(-7))),
    };
    assert_eq!(pf_debt.status(), UStatusCode::from_raw(-7));
    assert!(pf_debt.to_string().contains("writer failed: INTERNAL"));
    assert!(pf_debt.to_string().contains("status -7"));
    assert_eq!(
        pf_debt.into_settled().map_err(|_| "held")?.status(),
        UStatusCode::from_raw(-7)
    );
    assert_eq!(
        PublishFailure::Commit(CommitRefused::not_exposed(UCode::DataLoss.into())).status(),
        UCode::DataLoss.into()
    );

    // Check Ok -> INTERNAL normalization and signed status preservation across all carriers.
    for (input, expected, label) in [
        (zero, internal, "INTERNAL"),
        (
            UStatusCode::from_code(UCode::PermissionDenied),
            UStatusCode::from_code(UCode::PermissionDenied),
            "PERMISSION_DENIED",
        ),
        (
            UStatusCode::from_raw(i32::MIN),
            UStatusCode::from_raw(i32::MIN),
            "status -2147483648",
        ),
        (
            UStatusCode::from_raw(i32::MAX),
            UStatusCode::from_raw(i32::MAX),
            "status 2147483647",
        ),
    ] {
        for (fault, prefix) in [
            (WriteFault::Slot(input), "slot access failed: "),
            (WriteFault::Writer(input), "writer failed: "),
        ] {
            assert_eq!(fault.status(), expected);
            assert_eq!(
                (&fault as &dyn Error).to_string(),
                format!("{prefix}{label}")
            );
            assert!(fault.source().is_none());
            let pf = PublishFailure::Write {
                fault,
                abort_refused: None,
            };
            assert_eq!(pf.status(), expected);
            assert_eq!(pf.to_string(), format!("write aborted: {prefix}{label}"));
            assert_eq!(pf.into_settled().map_err(|_| "held")?.status(), expected);
        }
        let pf_res = PublishFailure::Reserve(input);
        assert_eq!(pf_res.status(), expected);
        assert_eq!(pf_res.to_string(), format!("reserve failed: {label}"));
        assert_eq!(
            pf_res.into_settled().map_err(|_| "held")?.status(),
            expected
        );

        for (fault, prefix) in [
            (ReceiveFault::Poll(input), "poll failed: "),
            (ReceiveFault::Access(input), "loan access failed: "),
            (ReceiveFault::Reader(input), "reader failed: "),
        ] {
            assert_eq!(fault.status(), expected);
            let shown = (&fault as &dyn Error).to_string();
            assert_eq!(shown, format!("{prefix}{label}"));
            assert!(fault.source().is_none());
            assert_eq!(ReceiveOutcome::Failed(fault).to_string(), shown);
        }
        assert_eq!(
            AcquiredOutcome::AccessFailed(input).to_string(),
            format!("loan access failed: {label}")
        );
        assert_eq!(
            AcquiredOutcome::ReaderFailed(input).to_string(),
            format!("reader failed: {label}")
        );
        assert_eq!(
            DeliveryError::Poll(input).to_string(),
            format!("poll failed: {label}")
        );
        assert_eq!(
            DeliveryError::Retained(input, RxLease::issue(ONE, 0, 1)).to_string(),
            format!("loan retained: {label}")
        );
    }

    // ReceiveFailure and 3-part TransformFailure Display.
    let mut spy = SpyPort::new(Bus::new(ONE));
    let route = spy.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    let tx_route = spy.prepare_loan_route(&frame(None, 3)?, bidi(16)?)?;
    publish_bytes(&mut spy, route, 2, b"hi")?;
    spy.fault = SpyFault::FailReturnConsumed;
    let mut reader = RecordingReader {
        observed: Vec::new(),
        fail: Some(UCode::FailedPrecondition.into()),
    };
    let rx_err = receive_with(&mut spy, route, ALL, &mut reader)
        .err()
        .ok_or("expected ReceiveFailure")?;
    assert_eq!(
        rx_err.to_string(),
        "return refused (DATA_LOSS) after reader failed: FAILED_PRECONDITION"
    );

    spy.fault = SpyFault::None;
    publish_bytes(&mut spy, route, 2, b"quad")?;
    let rx = recv_frame(&mut spy, route)?;
    let tx = spy.reserve_loan(tx_route, &frame(Some(4), 3)?)?;
    let mut fail_op = XorTransform {
        mask: 0,
        fail: Some(UCode::FailedPrecondition.into()),
        overclaim: false,
    };
    spy.fault = SpyFault::FailAbortUncertainAndReturnFailedPrecondition;
    let tf = transform_with(&mut spy, rx, tx, true, &mut fail_op)
        .err()
        .ok_or("expected TransformFailure")?;
    assert_eq!(
        tf.to_string(),
        "transform failed (cause: FAILED_PRECONDITION) \
         (tx: commit refused with FAILED_PRECONDITION: a receiver may have seen the frame) \
         (rx: FAILED_PRECONDITION)"
    );
    Ok(())
}

#[test]
fn wipe_slice_and_uniform_loan_failure_settlement() -> Outcome {
    let mut buf = [0xA5u8; 32];
    up_core::loan::wipe_slice(&mut buf);
    assert_eq!(buf, [0u8; 32]);
    let mut empty: [u8; 0] = [];
    up_core::loan::wipe_slice(&mut empty);

    // PublishFailure::into_reservation
    let foreign_tx = TxReservation::issue(TWO, 1, 2, 4);
    let pf_held = PublishFailure::Commit(CommitRefused::rejected(ONE, foreign_tx));
    assert_eq!(
        pf_held.into_reservation(),
        Some(TxReservation::issue(TWO, 1, 2, 4))
    );
    assert_eq!(
        PublishFailure::Reserve(UCode::Unavailable.into()).into_reservation(),
        None
    );

    // ReceiveFailure: consumed settles to Ok(status); foreign-held stays Err(self).
    let mut spy = SpyPort::new(Bus::new(ONE));
    let route = spy.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    publish_bytes(&mut spy, route, 2, b"hi")?;
    spy.fault = SpyFault::FailReturnConsumed;
    let mut reader = RecordingReader {
        observed: Vec::new(),
        fail: None,
    };
    let rx_settled_err = receive_with(&mut spy, route, ALL, &mut reader)
        .err()
        .ok_or("expected ReceiveFailure")?;
    assert_eq!(rx_settled_err.status(), UCode::DataLoss.into());
    assert_eq!(rx_settled_err.into_settled(), Ok(UCode::DataLoss.into()));

    spy.fault = SpyFault::None;
    publish_bytes(&mut spy, route, 2, b"hi")?;
    spy.fault = SpyFault::FailReturnForeign;
    let rx_held_err = receive_with(&mut spy, route, ALL, &mut reader)
        .err()
        .ok_or("expected ReceiveFailure with foreign loan")?;
    assert_eq!(rx_held_err.status(), UCode::FailedPrecondition.into());
    let held = rx_held_err
        .into_settled()
        .err()
        .ok_or("foreign ReceiveFailure must not settle")?;
    assert!(held.into_loan().is_some());

    // TransformFailure: settled vs held and Uncertain exposure on post-commit RX failure.
    spy.fault = SpyFault::None;
    let tx_route = spy.prepare_loan_route(&frame(None, 3)?, bidi(16)?)?;
    publish_bytes(&mut spy, route, 2, b"quad")?;
    let rx = recv_frame(&mut spy, route)?;
    let tx = spy.reserve_loan(tx_route, &frame(Some(4), 3)?)?;
    let mut ok_op = XorTransform {
        mask: 0,
        fail: None,
        overclaim: false,
    };
    spy.fault = SpyFault::FailReturnConsumed;
    let tf_rx_only = transform_with(&mut spy, rx, tx, true, &mut ok_op)
        .err()
        .ok_or("expected TransformFailure on RX return failure")?;
    assert_eq!(tf_rx_only.status(), UCode::DataLoss.into());
    assert_eq!(tf_rx_only.exposure(), Exposure::Uncertain);
    let settled = tf_rx_only
        .into_settled()
        .map_err(|_| "consumed TransformFailure should settle")?;
    assert_eq!(settled.status(), UCode::DataLoss.into());
    assert_eq!(settled.exposure(), Exposure::Uncertain);

    spy.fault = SpyFault::None;
    publish_bytes(&mut spy, route, 2, b"quad")?;
    let rx2 = recv_frame(&mut spy, route)?;
    let tx2 = spy.reserve_loan(tx_route, &frame(Some(4), 3)?)?;
    spy.fault = SpyFault::FailReturnForeign;
    let tf_rx_held = transform_with(&mut spy, rx2, tx2, true, &mut ok_op)
        .err()
        .ok_or("expected TransformFailure with foreign rx")?;
    let held_tf = tf_rx_held
        .into_settled()
        .err()
        .ok_or("foreign-RX TransformFailure must not settle")?;
    let (cause, tx_r, rx_r) = held_tf.into_parts();
    assert!(cause.is_none() && tx_r.is_none());
    assert!(rx_r.and_then(ReturnRefused::into_loan).is_some());
    Ok(())
}

struct MockEnvelope {
    tag: u8,
    header: usize,
    align: PowerOfTwoAlign,
    counter: u8,
    fail_seal: Option<UStatusCode>,
}

impl WireEnvelope for MockEnvelope {
    fn header_len(&self) -> usize {
        self.header
    }

    fn payload_align(&self) -> PowerOfTwoAlign {
        self.align
    }

    fn seal_in_place(
        &mut self,
        header_slot: &mut [u8],
        body: &[u8],
        outer_len: usize,
    ) -> Result<(), UStatusCode> {
        if let Some(code) = self.fail_seal {
            return Err(code);
        }
        if header_slot.len() != self.header || self.header < 4 {
            return Err(UCode::InvalidArgument.into());
        }
        self.counter = self.counter.wrapping_add(1);
        let mut chk = self.tag ^ self.counter ^ (outer_len as u8);
        for &b in body {
            chk ^= b;
        }
        let dst = header_slot.get_mut(..4).ok_or(UCode::InvalidArgument)?;
        dst.copy_from_slice(&[self.tag, self.counter, outer_len as u8, chk]);
        Ok(())
    }
}

struct MockVerifier {
    tag: u8,
    header: usize,
    align: PowerOfTwoAlign,
    last_counter: u8,
    header_only_reply: Option<UStatusCode>,
    overclaim: bool,
}

impl WireEnvelopeVerify for MockVerifier {
    fn verify_span(&mut self, bytes: &[u8]) -> Result<VerifiedSpan, UStatusCode> {
        if let Some(status) = self.header_only_reply {
            return Ok(VerifiedSpan::HeaderOnly(status));
        }
        if self.overclaim {
            return Ok(VerifiedSpan::Payload {
                offset: bytes.len(),
                len: 4,
            });
        }
        let body_off = self
            .align
            .round_up_usize(self.header)
            .ok_or(UCode::OutOfRange)?;
        if bytes.len() < body_off || self.header < 4 {
            return Err(UCode::InvalidArgument.into());
        }
        let hdr = bytes.get(..4).ok_or(UCode::InvalidArgument)?;
        let (Some(&h0), Some(&h1), Some(&h2), Some(&h3)) =
            (hdr.first(), hdr.get(1), hdr.get(2), hdr.get(3))
        else {
            return Err(UCode::InvalidArgument.into());
        };
        if h0 != self.tag || usize::from(h2) != bytes.len() {
            return Err(UCode::DataLoss.into());
        }
        let body = bytes.get(body_off..).ok_or(UCode::InvalidArgument)?;
        let mut chk = self.tag ^ h1 ^ h2;
        for &b in body {
            chk ^= b;
        }
        if chk != h3 {
            return Err(UCode::DataLoss.into());
        }
        if h1 <= self.last_counter {
            return Err(UCode::AlreadyExists.into());
        }
        self.last_counter = h1;
        Ok(VerifiedSpan::Payload {
            offset: body_off,
            len: body.len(),
        })
    }
}

struct NativeU32Wire;

impl UNativeWire for NativeU32Wire {
    type Native = u32;

    fn layout_id(&self) -> u32 {
        0x77
    }

    fn inspect(&self, bytes: &[u8]) -> Result<u32, UStatusCode> {
        let arr: [u8; 4] = bytes.try_into().map_err(|_| UCode::InvalidArgument)?;
        Ok(u32::from_le_bytes(arr))
    }

    fn write_into(&self, value: &u32, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let dst = out.get_mut(..4).ok_or(UCode::OutOfRange)?;
        dst.copy_from_slice(&value.to_le_bytes());
        Ok(4)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct NativeU32View<'a>(&'a [u8]);

impl NativeU32View<'_> {
    fn value(self) -> Result<u32, UStatusCode> {
        let arr: [u8; 4] = self.0.try_into().map_err(|_| UCode::InvalidArgument)?;
        Ok(u32::from_le_bytes(arr))
    }
}

impl<'a> UNativeWireView<'a> for NativeU32Wire {
    type View = NativeU32View<'a>;

    fn layout_id(&self) -> u32 {
        0x77
    }

    fn inspect_view(&self, bytes: &'a [u8]) -> Result<NativeU32View<'a>, UStatusCode> {
        if bytes.len() == 4 {
            Ok(NativeU32View(bytes))
        } else {
            Err(UCode::InvalidArgument.into())
        }
    }
}

/// First-order zero-copy `LoanReader` (pairs with `VerifiedReader`).
#[derive(Default)]
struct NativeViewCatcher {
    last: Option<u32>,
    calls: usize,
}

impl LoanReader for NativeViewCatcher {
    fn read(&mut self, _meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.calls += 1;
        let payload = bytes.ok_or(UCode::InvalidArgument)?;
        let view = inspect_view_checked(&NativeU32Wire, 0x77, payload)?;
        self.last = Some(view.value()?);
        Ok(())
    }
}

/// Concrete 0-HRTB closure adapter over `open_native_view` (compiles cleanly on 1.88 and 1.100).
struct ConcreteNativeViewReader<'a, V, F> {
    verifier: &'a mut V,
    on_view: F,
    header_only: Option<UStatusCode>,
}

impl<'a, V, F> ConcreteNativeViewReader<'a, V, F>
where
    V: WireEnvelopeVerify,
    F: FnMut(NativeU32View<'_>) -> Result<(), UStatusCode>,
{
    fn new(verifier: &'a mut V, on_view: F) -> Self {
        Self {
            verifier,
            on_view,
            header_only: None,
        }
    }
}

impl<V, F> LoanReader for ConcreteNativeViewReader<'_, V, F>
where
    V: WireEnvelopeVerify,
    F: FnMut(NativeU32View<'_>) -> Result<(), UStatusCode>,
{
    fn read(&mut self, _meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.header_only = None;
        let frame = bytes.ok_or(UCode::InvalidArgument)?;
        match open_native_view(self.verifier, &NativeU32Wire, 0x77, frame)? {
            VerifiedView::Value(view) => (self.on_view)(view),
            VerifiedView::HeaderOnly(status) => {
                self.header_only = Some(status);
                Err(status)
            }
        }
    }
}

fn envelope_pair(align: PowerOfTwoAlign) -> (MockEnvelope, MockVerifier) {
    let tx = MockEnvelope {
        tag: 0xE1,
        header: 6,
        align,
        counter: 0,
        fail_seal: None,
    };
    let rx = MockVerifier {
        tag: tx.tag,
        header: tx.header,
        align,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };
    (tx, rx)
}

#[test]
fn wire_writer_publish_checks_format_before_reserving() -> Outcome {
    let mut msg = UAttributes::empty_raw();
    InPlaceCodec.decode_into(b"hello", &mut msg)?;
    let empty = UAttributes::empty_raw();
    for method in 0..3 {
        for (meta, body, refuse) in [
            (frame(Some(13), 0x42)?, &msg, false),
            (frame(Some(13), 0x43)?, &msg, true),
            (frame(Some(0), 0x42)?, &empty, false),
            (frame(Some(0), 0x43)?, &empty, true),
            (frame(None, 0x43)?, &msg, false),
            (frame(None, 0x42)?, &msg, false),
        ] {
            let mut bus = Bus::new(ONE);
            let meta_ref = meta.as_frame_ref();
            let route = prepare_bidi_route(&mut bus, &meta_ref, bidi(32)?)?;
            let mut writer = WireWriter::new(&InPlaceCodec, body);
            let result = match method {
                0 => publish_with(&mut bus, route.handle(), &meta, &mut writer),
                1 => up_core::loan::publish_ref_with(
                    &mut bus,
                    route.handle(),
                    &meta_ref,
                    &mut writer,
                ),
                _ => up_core::loan::publish_tx_with(&mut bus, route.tx(), &meta_ref, &mut writer),
            };
            if refuse {
                assert_eq!(
                    result,
                    Err(PublishFailure::Reserve(UStatusCode::INVALID_ARGUMENT))
                );
                assert_eq!(bus.snapshot().peak_in_use, 0);
            } else {
                ok(result)?;
                let loan = recv_frame(&mut bus, route.handle())?;
                let expected = meta_ref.payload_len().map(|_| body.token().unwrap_or(&[]));
                assert_eq!(bus.view(&loan)?, expected);
                ok(bus.return_loan(loan))?;
            }
            assert_eq!(bus.free_slots(), 4);
        }
    }
    Ok(())
}

#[test]
fn enveloped_publish_checks_format_before_reserving() -> Outcome {
    let mut msg = UAttributes::empty_raw();
    InPlaceCodec.decode_into(b"hello", &mut msg)?;
    let empty = UAttributes::empty_raw();
    let align = PowerOfTwoAlign::new(8).ok_or("align 8")?;
    for method in 0..3 {
        let (mut tx, mut rx) = envelope_pair(align);
        assert_eq!(wire_outer_extent(&tx, 5)?, 13);
        for (meta, body, refuse) in [
            (frame(Some(13), 0x42)?, &msg, false),
            (frame(Some(13), 0x43)?, &msg, true),
            (frame(Some(0), 0x42)?, &empty, false),
            (frame(Some(0), 0x43)?, &empty, true),
            (frame(None, 0x43)?, &msg, false),
            (frame(None, 0x42)?, &msg, false),
        ] {
            let mut bus = Bus::new(ONE);
            let meta_ref = meta.as_frame_ref();
            let route = prepare_bidi_route(&mut bus, &meta_ref, bidi(32)?)?;
            let before = tx.counter;
            let mut writer = EnvelopedWriter::new(&mut tx, &InPlaceCodec, body);
            let result = match method {
                0 => writer.publish_on(&mut bus, route.handle(), &meta),
                1 => writer.publish_ref_on(&mut bus, route.handle(), &meta_ref),
                _ => writer.publish_tx_on(&mut bus, route.tx(), &meta_ref),
            };
            if refuse {
                assert_eq!(
                    result,
                    Err(PublishFailure::Reserve(UStatusCode::INVALID_ARGUMENT))
                );
                assert_eq!(bus.snapshot().peak_in_use, 0);
                assert_eq!(tx.counter, before);
            } else if meta_ref.payload_len() == Some(0) {
                assert!(matches!(result, Err(PublishFailure::Write { .. })));
                assert_eq!(tx.counter, before);
            } else if meta.payload_len().is_none() {
                ok(result)?;
                let loan = recv_frame(&mut bus, route.handle())?;
                assert_eq!(bus.view(&loan)?, None);
                ok(bus.return_loan(loan))?;
                assert_eq!(tx.counter, before);
            } else {
                ok(result)?;
                assert_eq!(tx.counter, 1);
                let mut out = UAttributes::empty_raw();
                let mut reader = EnvelopedInPlaceReader::new(&mut rx, &InPlaceCodec, &mut out);
                let received = ok(reader.receive_on(&mut bus, route.handle(), ALL))?;
                assert_eq!(received, ReceiveOutcome::Frame);
                let span = VerifiedSpan::Payload { offset: 8, len: 5 };
                assert_eq!(reader.last_verified(), Some(span));
                assert_eq!(reader.header_only_status(), None);
                assert_eq!(out.token(), Some(&b"hello"[..]));
            }
            assert_eq!(bus.free_slots(), 4);
        }
    }
    Ok(())
}

#[test]
fn absent_payload_publish_never_invokes_codec_or_envelope() -> Outcome {
    struct FailOnEncodeCodec {
        encode_calls: core::cell::Cell<usize>,
    }

    impl USerializedWireCore for FailOnEncodeCodec {
        type Message = u8;

        fn wire_format(&self) -> WireFormatId {
            WireFormatId(0x42)
        }

        fn encode(&self, _msg: &u8, _out: &mut [u8]) -> Result<usize, UStatusCode> {
            self.encode_calls.set(self.encode_calls.get() + 1);
            Err(UCode::DataLoss.into())
        }

        fn decode_into(&self, _bytes: &[u8], _out: &mut u8) -> Result<(), UStatusCode> {
            Err(UCode::DataLoss.into())
        }
    }

    struct FailOnWriteNative {
        write_calls: core::cell::Cell<usize>,
    }

    impl UNativeWire for FailOnWriteNative {
        type Native = u32;

        fn layout_id(&self) -> u32 {
            0x77
        }

        fn inspect(&self, _bytes: &[u8]) -> Result<u32, UStatusCode> {
            Err(UCode::DataLoss.into())
        }

        fn write_into(&self, _value: &u32, _out: &mut [u8]) -> Result<usize, UStatusCode> {
            self.write_calls.set(self.write_calls.get() + 1);
            Err(UCode::DataLoss.into())
        }
    }

    let codec = FailOnEncodeCodec {
        encode_calls: core::cell::Cell::new(0),
    };
    let native = FailOnWriteNative {
        write_calls: core::cell::Cell::new(0),
    };
    let align = PowerOfTwoAlign::new(8).ok_or("align 8")?;
    let (mut env, _) = envelope_pair(align);
    env.fail_seal = Some(UCode::DataLoss.into());

    let expect_absent = |bus: &mut Bus, route: RouteHandle| -> Outcome {
        let loan = recv_frame(bus, route)?;
        assert_eq!(bus.view(&loan)?, None);
        ok(bus.return_loan(loan))
    };

    for format in [0x42u16, 0x43u16] {
        let meta = frame(None, format)?;
        let meta_ref = meta.as_frame_ref();
        for method in 0..3 {
            let mut bus = Bus::new(ONE);
            let route = prepare_bidi_route(&mut bus, &meta_ref, bidi(32)?)?;

            let mut plain = WireWriter::new(&codec, &1u8);
            ok(match method {
                0 => publish_with(&mut bus, route.handle(), &meta, &mut plain),
                1 => {
                    up_core::loan::publish_ref_with(&mut bus, route.handle(), &meta_ref, &mut plain)
                }
                _ => up_core::loan::publish_tx_with(&mut bus, route.tx(), &meta_ref, &mut plain),
            })?;
            expect_absent(&mut bus, route.handle())?;

            let mut enveloped = EnvelopedWriter::new(&mut env, &codec, &1u8);
            ok(match method {
                0 => enveloped.publish_on(&mut bus, route.handle(), &meta),
                1 => enveloped.publish_ref_on(&mut bus, route.handle(), &meta_ref),
                _ => enveloped.publish_tx_on(&mut bus, route.tx(), &meta_ref),
            })?;
            expect_absent(&mut bus, route.handle())?;

            let mut native_writer = EnvelopedNativeWriter::new(&mut env, &native, &0x1234_5678u32);
            ok(match method {
                0 => native_writer.publish_on(&mut bus, route.handle(), &meta),
                1 => native_writer.publish_ref_on(&mut bus, route.handle(), &meta_ref),
                _ => native_writer.publish_tx_on(&mut bus, route.tx(), &meta_ref),
            })?;
            expect_absent(&mut bus, route.handle())?;

            assert_eq!(bus.free_slots(), 4);
        }
    }
    assert_eq!(codec.encode_calls.get(), 0);
    assert_eq!(native.write_calls.get(), 0);
    assert_eq!(env.counter, 0);
    Ok(())
}

#[test]
fn verified_reader_describes_inner_payload_shapes_and_forwards_to_fixed_route() -> Outcome {
    struct VerifiedMetaRecorder {
        calls: usize,
        last_len: Option<Option<u32>>,
        last_format: Option<WireFormatId>,
        last_bytes: Option<Option<Vec<u8>>>,
    }

    impl LoanReader for VerifiedMetaRecorder {
        fn read(
            &mut self,
            meta: &FrameMetaRef<'_>,
            bytes: Option<&[u8]>,
        ) -> Result<(), UStatusCode> {
            self.calls += 1;
            self.last_len = Some(meta.payload_len());
            self.last_format = Some(meta.wire_format());
            self.last_bytes = Some(bytes.map(<[u8]>::to_vec));
            Ok(())
        }
    }

    struct Forward {
        dst: Bus,
        route: RouteHandle,
    }

    impl LoanReader for Forward {
        fn read(
            &mut self,
            meta: &FrameMetaRef<'_>,
            bytes: Option<&[u8]>,
        ) -> Result<(), UStatusCode> {
            assert_eq!(meta.payload_len(), Some(4));
            assert_eq!(meta.wire_format(), WireFormatId(0x42));
            let mut writer = SliceWriter(bytes.ok_or(UCode::InvalidArgument)?);
            up_core::loan::publish_ref_with(&mut self.dst, self.route, meta, &mut writer)
                .map_err(|err| err.status())
        }
    }

    let align_8 = PowerOfTwoAlign::new(8).ok_or("align 8")?;
    let (mut env_tx, mut env_rx) = envelope_pair(align_8);
    let mut src = Bus::new(ONE);
    let src_route = src.prepare_loan_route(&frame(None, 0x42)?, bidi(32)?)?;

    // 8 -> 0: empty enveloped payload yields inner length 0 at offset 8.
    assert_eq!(wire_outer_extent(&env_tx, 0)?, 8);
    let empty_msg = UAttributes::<8, 55>::empty_raw();
    let mut empty_writer = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &empty_msg);
    ok(empty_writer.publish_on(&mut src, src_route, &frame(Some(8), 0x42)?))?;

    let mut recorder = VerifiedMetaRecorder {
        calls: 0,
        last_len: None,
        last_format: None,
        last_bytes: None,
    };
    let mut vr_empty = VerifiedReader::new(&mut env_rx, &mut recorder);
    assert_eq!(
        ok(vr_empty.receive_on(&mut src, src_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        vr_empty.last_verified(),
        Some(VerifiedSpan::Payload { offset: 8, len: 0 })
    );
    assert_eq!(recorder.calls, 1);
    assert_eq!(recorder.last_len, Some(Some(0)));
    assert_eq!(recorder.last_format, Some(WireFormatId(0x42)));
    assert_eq!(recorder.last_bytes, Some(Some(Vec::new())));

    // 12 -> 4: enveloped native payload forwards cleanly to a fixed-size destination route.
    assert_eq!(wire_outer_extent(&env_tx, 4)?, 12);
    let sample = 0xCAFE_BABEu32;
    let mut nat_writer = EnvelopedNativeWriter::new(&mut env_tx, &NativeU32Wire, &sample);
    ok(nat_writer.publish_on(&mut src, src_route, &frame(Some(12), 0x42)?))?;

    let mut dst = Bus::new(TWO);
    let fixed_setup = bidi(16)?.with_sizing(PayloadSizing::Fixed);
    let fixed_route = dst.prepare_loan_route(&frame(None, 0x42)?, fixed_setup)?;
    let mut forward = Forward {
        dst,
        route: fixed_route,
    };
    let mut vr_forward = VerifiedReader::new(&mut env_rx, &mut forward);
    assert_eq!(
        ok(vr_forward.receive_on(&mut src, src_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        vr_forward.last_verified(),
        Some(VerifiedSpan::Payload { offset: 8, len: 4 })
    );

    let mut catcher = NativeViewCatcher::default();
    let received = ok(receive_with(
        &mut forward.dst,
        fixed_route,
        ALL,
        &mut catcher,
    ))?;
    assert_eq!(received, ReceiveOutcome::Frame);
    assert_eq!(catcher.last, Some(0xCAFE_BABE));
    assert_eq!(catcher.calls, 1);
    assert_eq!(src.free_slots(), 4);
    assert_eq!(forward.dst.free_slots(), 4);

    // NoEnvelope: identity verification preserves inner length at offset 0 for present frames.
    let mut no_env = NoEnvelope;
    for payload in [b"bare".as_slice(), &[]] {
        publish_bytes(&mut src, src_route, 0x42, payload)?;
        let mut vr_plain = VerifiedReader::new(&mut no_env, &mut recorder);
        assert_eq!(
            ok(vr_plain.receive_on(&mut src, src_route, ALL))?,
            ReceiveOutcome::Frame
        );
        assert_eq!(
            vr_plain.last_verified(),
            Some(VerifiedSpan::Payload {
                offset: 0,
                len: payload.len(),
            })
        );
        assert_eq!(recorder.last_len, Some(Some(payload.len() as u32)));
        assert_eq!(recorder.last_format, Some(WireFormatId(0x42)));
        assert_eq!(recorder.last_bytes, Some(Some(payload.to_vec())));
    }

    // Absent payload fails closed before invoking the inner LoanReader.
    let calls_before_absent = recorder.calls;
    ok(publish_with(
        &mut src,
        src_route,
        &frame(None, 0x42)?,
        &mut SliceWriter(b""),
    ))?;
    let mut vr_absent = VerifiedReader::new(&mut no_env, &mut recorder);
    assert_eq!(
        ok(vr_absent.receive_on(&mut src, src_route, ALL))?,
        ReceiveOutcome::Failed(ReceiveFault::Reader(UCode::InvalidArgument.into()))
    );
    assert_eq!(vr_absent.last_verified(), None);
    assert_eq!(recorder.calls, calls_before_absent);
    assert_eq!(src.free_slots(), 4);
    Ok(())
}

#[test]
fn slot_cursor_framing_and_enveloped_combinators_roundtrip_and_fail_closed() -> Outcome {
    let align_4 = PowerOfTwoAlign::new(4).ok_or("align 4")?;
    let align_8 = PowerOfTwoAlign::new(8).ok_or("align 8")?;
    let align_8192 = PowerOfTwoAlign::new(8192).ok_or("align 8192")?;

    // 1. SlotCursor ReservedSpan / WrittenSpan + align_to + split_reserved_and_body + backfill
    let mut slot = [0xAAu8; 32];
    let mut cur = SlotCursor::new();
    let res = cur.reserve_span(&mut slot, 5)?;
    assert_eq!(res.len(), 5);
    assert!(!res.is_empty());
    assert_eq!(slot.get(..5), Some(&[0; 5][..]));
    assert_eq!(cur.align_to(&mut slot, align_8), Ok(8));
    assert_eq!(slot.get(5..8), Some(&[0; 3][..]));
    let body = cur.write_native_tail(&mut slot, &NativeU32Wire, &0x1234_5678)?;
    assert_eq!(body.len(), 4);
    assert!(!body.is_empty());
    assert_eq!(slot.get(8..12), Some(&0x1234_5678u32.to_le_bytes()[..]));
    {
        let (hdr_mut, body_ro, outer_len) = cur.split_reserved_and_body(&mut slot, res, body)?;
        assert_eq!(hdr_mut.len(), 5);
        assert_eq!(body_ro, &0x1234_5678u32.to_le_bytes()[..]);
        assert_eq!(outer_len, 12);
        hdr_mut.copy_from_slice(&[1, 2, 3, 4, 5]);
    }
    cur.backfill(&mut slot, res, &[9, 8, 7, 6, 5])?;
    assert_eq!(slot.get(..5), Some(&[9, 8, 7, 6, 5][..]));
    assert_eq!(cur.written(), 12);
    assert_eq!(cur.finish(), Ok(12));

    let mut cur_bad = cur;
    assert_eq!(
        cur_bad.backfill(&mut slot, res, &[1, 2]),
        Err(UCode::InvalidArgument.into())
    );
    assert!(cur_bad.is_overrun());
    assert_eq!(cur_bad.finish(), Err(UCode::OutOfRange.into()));

    let late_res = cur.reserve_span(&mut slot, 2)?;
    assert_eq!(
        cur.split_reserved_and_body(&mut slot, late_res, body),
        Err(UCode::InvalidArgument.into())
    );

    assert_eq!(
        cur.align_to(&mut slot, align_8192),
        Err(UCode::InvalidArgument.into())
    );
    assert!(cur.is_overrun());

    // 2. WireWriter + WireInPlaceReader over Loopback
    let mut bus = Loopback::<4, 64, 8, 55>::new(ONE);
    let route_meta = FrameMeta::<8, 55>::for_len(&header(true), Some(32), WireFormatId(0x42))?;
    let route = bus.prepare_loan_route(&route_meta, bidi(64)?)?;
    let mut msg = UAttributes::<8, 55>::empty_raw();
    InPlaceCodec.decode_into(b"hello", &mut msg)?;

    let mut ww = WireWriter::new(&InPlaceCodec, &msg);
    ok(publish_with(&mut bus, route, &route_meta, &mut ww))?;
    let mut rx_out = UAttributes::<8, 55>::empty_raw();
    let mut wir = WireInPlaceReader::new(&InPlaceCodec, &mut rx_out);
    assert_eq!(
        ok(wir.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(rx_out.token(), Some(&b"hello"[..]));

    // 3. EnvelopedWriter + EnvelopedInPlaceReader over Loopback
    let (mut env_tx, mut env_rx) = envelope_pair(align_8);
    let exact_outer = wire_outer_extent(&env_tx, 5)?;
    assert_eq!(exact_outer, 13);
    let tx_meta =
        FrameMeta::<8, 55>::for_len(&header(true), Some(exact_outer), WireFormatId(0x42))?;
    let mut ew = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &msg);
    ok(ew.publish_on(&mut bus, route, &tx_meta))?;
    assert_eq!(env_tx.counter, 1);

    let mut dec_out = UAttributes::<8, 55>::empty_raw();
    let mut eir_ser = EnvelopedInPlaceReader::new(&mut env_rx, &InPlaceCodec, &mut dec_out);
    assert_eq!(
        ok(eir_ser.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        eir_ser.last_verified(),
        Some(VerifiedSpan::Payload { offset: 8, len: 5 })
    );
    assert_eq!(eir_ser.header_only_status(), None);
    assert_eq!(dec_out.token(), Some(&b"hello"[..]));

    // 4. EnvelopedNativeWriter + VerifiedReader + EnvelopedNativeReader + concrete closure
    let val = 0xCAFE_BABEu32;
    let mut enw = EnvelopedNativeWriter::new(&mut env_tx, &NativeU32Wire, &val);
    ok(enw.publish_on(&mut bus, route, &route_meta))?;
    assert_eq!(env_tx.counter, 2);
    let mut catcher = NativeViewCatcher::default();
    let mut vr_nat = VerifiedReader::new(&mut env_rx, &mut catcher);
    assert_eq!(
        ok(vr_nat.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        vr_nat.last_verified(),
        Some(VerifiedSpan::Payload { offset: 8, len: 4 })
    );
    assert_eq!(catcher.last, Some(0xCAFE_BABE));
    assert_eq!(catcher.calls, 1);
    assert_eq!(bus.free_slots(), 4);

    let val2 = 0xDEAD_BEEFu32;
    let mut enw2 = EnvelopedNativeWriter::new(&mut env_tx, &NativeU32Wire, &val2);
    ok(enw2.publish_on(&mut bus, route, &route_meta))?;
    assert_eq!(env_tx.counter, 3);
    let mut nat_out = 0u32;
    let mut enr = EnvelopedNativeReader::new(&mut env_rx, &NativeU32Wire, 0x77, &mut nat_out);
    assert_eq!(
        ok(enr.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(nat_out, 0xDEAD_BEEF);

    let val3 = 0x1357_9BDFu32;
    let mut enw3 = EnvelopedNativeWriter::new(&mut env_tx, &NativeU32Wire, &val3);
    ok(enw3.publish_on(&mut bus, route, &route_meta))?;
    assert_eq!(env_tx.counter, 4);
    let mut seen_by_closure = None;
    let mut closure_reader = ConcreteNativeViewReader::new(&mut env_rx, |view| {
        seen_by_closure = Some(view.value()?);
        Ok(())
    });
    assert_eq!(
        ok(receive_with(&mut bus, route, ALL, &mut closure_reader))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(seen_by_closure, Some(0x1357_9BDF));

    // Verified HeaderOnly replies fail closed without touching destination or calling inner reader.
    let mut ew2 = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &msg);
    ok(ew2.publish_on(&mut bus, route, &route_meta))?;
    env_rx.header_only_reply = Some(UCode::PermissionDenied.into());
    let mut untouched = UAttributes::<8, 55>::empty_raw();
    InPlaceCodec.decode_into(b"stay", &mut untouched)?;
    let mut eir_hdr = EnvelopedInPlaceReader::new(&mut env_rx, &InPlaceCodec, &mut untouched);
    assert_eq!(
        ok(eir_hdr.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Failed(ReceiveFault::Reader(UCode::PermissionDenied.into()))
    );
    assert_eq!(
        eir_hdr.last_verified(),
        Some(VerifiedSpan::HeaderOnly(UCode::PermissionDenied.into()))
    );
    assert_eq!(
        eir_hdr.header_only_status(),
        Some(UCode::PermissionDenied.into())
    );
    assert_eq!(
        ok(eir_hdr.receive_rx_on(&mut bus, RxRoute::new(route), ALL))?,
        ReceiveOutcome::Empty
    );
    assert_eq!(eir_hdr.last_verified(), None);
    assert_eq!(untouched.token(), Some(&b"stay"[..]));

    let mut ew3 = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &msg);
    ok(ew3.publish_on(&mut bus, route, &route_meta))?;
    let calls_before = catcher.calls;
    let mut vr_hdr = VerifiedReader::new(&mut env_rx, &mut catcher);
    assert_eq!(
        ok(vr_hdr.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Failed(ReceiveFault::Reader(UCode::PermissionDenied.into()))
    );
    assert_eq!(
        vr_hdr.header_only_status(),
        Some(UCode::PermissionDenied.into())
    );
    assert_eq!(
        ok(vr_hdr.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Empty
    );
    assert_eq!(vr_hdr.header_only_status(), None);
    assert_eq!(catcher.calls, calls_before);

    let mut ew3b = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &msg);
    ok(ew3b.publish_on(&mut bus, route, &route_meta))?;
    let mut keep_val = 0x5555_AAAAu32;
    let mut enr_hdr = EnvelopedNativeReader::new(&mut env_rx, &NativeU32Wire, 0x77, &mut keep_val);
    assert_eq!(
        ok(enr_hdr.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Failed(ReceiveFault::Reader(UCode::PermissionDenied.into()))
    );
    assert_eq!(
        enr_hdr.header_only_status(),
        Some(UCode::PermissionDenied.into())
    );
    assert_eq!(
        enr_hdr.read_native(None),
        Err(UCode::InvalidArgument.into())
    );
    assert_eq!(enr_hdr.last_verified(), None);
    assert_eq!(keep_val, 0x5555_AAAA);
    env_rx.header_only_reply = None;

    // Verifier overclaim fails closed with Internal.
    let mut ew4 = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &msg);
    ok(ew4.publish_on(&mut bus, route, &route_meta))?;
    env_rx.overclaim = true;
    let mut eir_bad = EnvelopedInPlaceReader::new(&mut env_rx, &InPlaceCodec, &mut untouched);
    assert_eq!(
        ok(eir_bad.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Failed(ReceiveFault::Reader(UCode::Internal.into()))
    );

    // Seal error wipes slot and aborts reservation cleanly.
    env_tx.fail_seal = Some(UCode::Ok.into());
    let mut ew_fail = EnvelopedWriter::new(&mut env_tx, &InPlaceCodec, &msg);
    let pf = ew_fail
        .publish_on(&mut bus, route, &route_meta)
        .err()
        .ok_or("expected seal failure")?;
    assert_eq!(pf.status(), UCode::Internal.into());
    assert_eq!(bus.free_slots(), 4);

    // 5. EnvelopedTransform: same-transport receive_and_transform_on
    let out_route = bus.prepare_loan_route(&route_meta, bidi(64)?)?;
    let mut p4_tx = MockEnvelope {
        tag: 0xA4,
        header: 4,
        align: align_4,
        counter: 0,
        fail_seal: None,
    };
    let mut p4_rx = MockVerifier {
        tag: 0xA4,
        header: 4,
        align: align_4,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };
    let mut p1_tx = MockEnvelope {
        tag: 0xE1,
        header: 6,
        align: align_8,
        counter: 10,
        fail_seal: None,
    };
    let mut p1_rx = MockVerifier {
        tag: 0xE1,
        header: 6,
        align: align_8,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };
    let mut reseal_empty = EnvelopedTransform::re_seal(&mut p4_rx, &mut p1_tx);
    assert_eq!(
        ok(reseal_empty.receive_and_transform_on(&mut bus, route, ALL, out_route, &route_meta))?,
        TransformOutcome::Empty
    );

    let mut p4_writer = EnvelopedWriter::new(&mut p4_tx, &InPlaceCodec, &msg);
    ok(p4_writer.publish_on(&mut bus, route, &route_meta))?;
    let mut reseal = EnvelopedTransform::re_seal(&mut p4_rx, &mut p1_tx);
    assert_eq!(
        ok(reseal.receive_and_transform_on(&mut bus, route, ALL, out_route, &route_meta))?,
        TransformOutcome::Transformed(13)
    );
    assert_eq!(
        reseal.last_verified(),
        Some(VerifiedSpan::Payload { offset: 4, len: 5 })
    );
    let mut p1_out = UAttributes::<8, 55>::empty_raw();
    let mut p1_reader = EnvelopedInPlaceReader::new(&mut p1_rx, &InPlaceCodec, &mut p1_out);
    assert_eq!(
        ok(p1_reader.receive_on(&mut bus, out_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(p1_out.token(), Some(&b"hello"[..]));

    // Strip + Protect roundtrip via receive_and_transform_on.
    let mut p4_writer2 = EnvelopedWriter::new(&mut p4_tx, &InPlaceCodec, &msg);
    ok(p4_writer2.publish_on(&mut bus, route, &route_meta))?;
    let mut strip = EnvelopedTransform::strip(&mut p4_rx);
    assert_eq!(
        ok(strip.receive_and_transform_on(&mut bus, route, ALL, out_route, &route_meta))?,
        TransformOutcome::Transformed(5)
    );
    let mut prot = EnvelopedTransform::protect(&mut p1_tx);
    assert_eq!(
        ok(prot.receive_and_transform_on(&mut bus, out_route, ALL, route, &route_meta))?,
        TransformOutcome::Transformed(13)
    );
    let mut prot_out = UAttributes::<8, 55>::empty_raw();
    let mut p1_reader2 = EnvelopedInPlaceReader::new(&mut p1_rx, &InPlaceCodec, &mut prot_out);
    assert_eq!(
        ok(p1_reader2.receive_on(&mut bus, route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(prot_out.token(), Some(&b"hello"[..]));
    assert_eq!(bus.free_slots(), 4);
    Ok(())
}

#[test]
fn cross_transport_bridge_and_zero_leak_receive_and_transform_enforce_custody() -> Outcome {
    let align_4 = PowerOfTwoAlign::new(4).ok_or("align 4")?;
    let align_8 = PowerOfTwoAlign::new(8).ok_or("align 8")?;

    // 1. Cross-transport zero-offset bridge across heterogeneous header profiles (Compact -> Standard).
    let mut can_bus = CompactBus::<4, 64>::new(ONE);
    let mut eth_bus = StandardBus::<4, 128>::new(TWO);
    let can_meta = CompactFrame::for_len(&header(true), Some(32), WireFormatId(0x42))?;
    let eth_meta = StandardFrame::for_len(&header(true), Some(64), WireFormatId(0x42))?;
    let can_route = can_bus.prepare_loan_route(&can_meta, bidi(64)?)?;
    let eth_route = eth_bus.prepare_loan_route(&eth_meta, bidi(128)?)?;

    let mut payload_msg = UAttributes::<8, 55>::empty_raw();
    InPlaceCodec.decode_into(b"can2eth", &mut payload_msg)?;

    let mut p4_tx = MockEnvelope {
        tag: 0xA4,
        header: 4,
        align: align_4,
        counter: 0,
        fail_seal: None,
    };
    let mut p4_rx = MockVerifier {
        tag: 0xA4,
        header: 4,
        align: align_4,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };
    let mut p1_tx = MockEnvelope {
        tag: 0xE1,
        header: 6,
        align: align_8,
        counter: 0,
        fail_seal: None,
    };
    let mut p1_rx = MockVerifier {
        tag: 0xE1,
        header: 6,
        align: align_8,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };

    let can_outer = wire_outer_extent(&p4_tx, 7)?;
    let can_tx_meta = CompactFrame::for_len(&header(true), Some(can_outer), WireFormatId(0x42))?;
    let mut can_writer = EnvelopedWriter::new(&mut p4_tx, &InPlaceCodec, &payload_msg);
    ok(can_writer.publish_on(&mut can_bus, can_route, &can_tx_meta))?;

    let RxPoll::Frame(can_rx) = can_bus.try_receive_loan(can_route, ALL)? else {
        return Err("missing CAN-FD frame".into());
    };
    let eth_outer = wire_outer_extent(&p1_tx, 7)?;
    let eth_tx_meta = StandardFrame::for_len(&header(true), Some(eth_outer), WireFormatId(0x42))?;
    let eth_tx = eth_bus.reserve_loan(eth_route, &eth_tx_meta)?;
    let mut bridge_op = EnvelopedTransform::re_seal(&mut p4_rx, &mut p1_tx);
    let written = ok(bridge_op.bridge_on(&mut can_bus, can_rx, &mut eth_bus, eth_tx, true))?;
    assert_eq!(written as usize, eth_outer);
    assert_eq!(can_bus.free_slots(), 4);
    assert_eq!(eth_bus.free_slots(), 3);

    let mut eth_out = UAttributes::<8, 55>::empty_raw();
    let mut eth_eir = EnvelopedInPlaceReader::new(&mut p1_rx, &InPlaceCodec, &mut eth_out);
    assert_eq!(
        ok(eth_eir.receive_on(&mut eth_bus, eth_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(eth_out.token(), Some(&b"can2eth"[..]));
    assert_eq!(eth_bus.free_slots(), 4);

    // 2. bridge_with fault paths: overclaim & error wipe TX, abort TX, and return RX cleanly.
    let mut rx_spy = SpyPort::new(Bus::new(ONE));
    let mut tx_spy = SpyPort::new(Bus::new(TWO));
    let r_in = rx_spy.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    let r_out = tx_spy.prepare_loan_route(&frame(None, 3)?, bidi(16)?)?;
    publish_bytes(&mut rx_spy, r_in, 2, b"over")?;
    let rx_over = recv_frame(&mut rx_spy, r_in)?;
    let tx_over = tx_spy.reserve_loan(r_out, &frame(Some(4), 3)?)?;
    let mut over_op = XorTransform {
        mask: 0xAA,
        fail: None,
        overclaim: true,
    };
    let over_err = bridge_with(
        &mut rx_spy,
        rx_over,
        &mut tx_spy,
        tx_over,
        true,
        &mut over_op,
    )
    .err()
    .ok_or("expected overclaim failure")?;
    assert_eq!(over_err.cause(), Some(UCode::OutOfRange.into()));
    assert_eq!(over_err.exposure(), Exposure::NotExposed);
    assert!(over_err.tx_refused().is_none());
    assert!(over_err.rx_refused().is_none());
    assert_eq!(rx_spy.inner.free_slots(), 4);
    assert_eq!(tx_spy.inner.free_slots(), 4);

    publish_bytes(&mut rx_spy, r_in, 2, b"keep")?;
    let rx_unc = recv_frame(&mut rx_spy, r_in)?;
    let tx_unc = tx_spy.reserve_loan(r_out, &frame(Some(4), 3)?)?;
    let mut xor = XorTransform {
        mask: 0x11,
        fail: None,
        overclaim: false,
    };
    rx_spy.fault = SpyFault::FailReturnConsumed;
    let unc_err = bridge_with(&mut rx_spy, rx_unc, &mut tx_spy, tx_unc, true, &mut xor)
        .err()
        .ok_or("expected uncertain bridge failure")?;
    assert_eq!(unc_err.cause(), None);
    assert_eq!(unc_err.exposure(), Exposure::Uncertain);
    assert_eq!(unc_err.status(), UCode::DataLoss.into());
    let delivered = recv_frame(&mut tx_spy.inner, r_out)?;
    assert_eq!(
        tx_spy.inner.view(&delivered)?,
        Some(&[b'k' ^ 0x11, b'e' ^ 0x11, b'e' ^ 0x11, b'p' ^ 0x11][..])
    );
    ok(tx_spy.inner.return_loan(delivered))?;

    // 3. Zero-leak receive_and_transform_with under 1-slot pool exhaustion.
    let mut one_slot = CompactBus::<1, 32>::new(ONE);
    let compact_meta = CompactFrame::for_len(&header(true), Some(4), WireFormatId(1))?;
    let solo_route = one_slot.prepare_loan_route(&compact_meta, bidi(32)?)?;
    ok(publish_with(
        &mut one_slot,
        solo_route,
        &compact_meta,
        &mut SliceWriter(b"solo"),
    ))?;
    assert_eq!(one_slot.free_slots(), 0);
    let mut xor_solo = XorTransform {
        mask: 0x55,
        fail: None,
        overclaim: false,
    };
    let exhaust_err = receive_and_transform_with(
        &mut one_slot,
        solo_route,
        ALL,
        solo_route,
        &compact_meta,
        &mut xor_solo,
    )
    .err()
    .ok_or("expected ResourceExhausted on 1-slot pool")?;
    assert_eq!(exhaust_err.cause(), Some(UCode::ResourceExhausted.into()));
    assert_eq!(exhaust_err.exposure(), Exposure::NotExposed);
    assert!(exhaust_err.tx_refused().is_none());
    assert!(exhaust_err.rx_refused().is_none());
    assert_eq!(one_slot.free_slots(), 1);

    // 4. receive_and_transform_with: reserve failure + foreign RX return preserves lease.
    let mut spy = SpyPort::new(Bus::new(ONE));
    let sr_in = spy.prepare_loan_route(&frame(None, 2)?, bidi(16)?)?;
    let sr_bad = RouteHandle::new(TWO, 0, 0);
    publish_bytes(&mut spy, sr_in, 2, b"fg")?;
    spy.fault = SpyFault::FailReturnForeign;
    let foreign_err =
        receive_and_transform_with(&mut spy, sr_in, ALL, sr_bad, &frame(Some(2), 2)?, &mut xor)
            .err()
            .ok_or("expected foreign RX return failure on reserve failure")?;
    assert_eq!(foreign_err.cause(), Some(UCode::NotFound.into()));
    assert_eq!(foreign_err.exposure(), Exposure::NotExposed);
    let (_, tx_ref, rx_ref) = foreign_err.into_parts();
    assert!(tx_ref.is_none());
    let recovered_rx = rx_ref
        .and_then(ReturnRefused::into_loan)
        .ok_or("lost foreign RX lease")?;
    ok(spy.inner.return_loan(recovered_rx))?;
    assert_eq!(spy.inner.free_slots(), 4);
    assert_eq!(
        TransformOutcome::Transformed(7).to_string(),
        "transformed 7 bytes"
    );
    assert_eq!(TransformOutcome::Empty.to_string(), "queue empty");
    assert_eq!(
        TransformOutcome::WorkLimit.to_string(),
        "work limit reached"
    );
    Ok(())
}

#[test]
fn enveloped_transform_re_seal_sanitized_zeros_padding_and_rejects_bad_spans() -> Outcome {
    let align_4 = PowerOfTwoAlign::new(4).ok_or("align 4")?;
    let align_8 = PowerOfTwoAlign::new(8).ok_or("align 8")?;
    let mut bus = Loopback::<4, 64, 8, 55>::new(ONE);
    let route_meta = FrameMeta::<8, 55>::for_len(&header(true), Some(32), WireFormatId(0x42))?;
    let in_route = bus.prepare_loan_route(&route_meta, bidi(64)?)?;
    let out_route = bus.prepare_loan_route(&route_meta, bidi(64)?)?;

    // Raw 12-byte foreign inner payload with dirty padding at [2..4] and [8..12].
    let raw_foreign = [
        0x11, 0x22, 0xDE, 0xAD, 0x33, 0x44, 0x55, 0x66, 0xBE, 0xEF, 0xCA, 0xFE,
    ];
    let mut p4_tx = MockEnvelope {
        tag: 0xA4,
        header: 4,
        align: align_4,
        counter: 0,
        fail_seal: None,
    };
    let mut p4_rx = MockVerifier {
        tag: 0xA4,
        header: 4,
        align: align_4,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };
    let mut p1_tx = MockEnvelope {
        tag: 0xE1,
        header: 6,
        align: align_8,
        counter: 0,
        fail_seal: None,
    };
    let mut p1_rx = MockVerifier {
        tag: 0xE1,
        header: 6,
        align: align_8,
        last_counter: 0,
        header_only_reply: None,
        overclaim: false,
    };

    // Publish foreign frame wrapped in P4.
    let mut foreign_buf = [0u8; 32];
    let mut cur = SlotCursor::new();
    let res = cur.reserve_span(&mut foreign_buf, p4_tx.header_len())?;
    let _ = cur.align_to(&mut foreign_buf, p4_tx.payload_align())?;
    let body = cur.put_slice_span(&mut foreign_buf, &raw_foreign)?;
    let outer_len = {
        let (hdr_slot, body_ro, outer) =
            cur.split_reserved_and_body(&mut foreign_buf, res, body)?;
        p4_tx.seal_in_place(hdr_slot, body_ro, outer)?;
        outer
    };
    let foreign_slice = foreign_buf.get(..outer_len).ok_or("outer slice")?;
    ok(publish_with(
        &mut bus,
        in_route,
        &route_meta,
        &mut SliceWriter(foreign_slice),
    ))?;

    // Re-seal sanitized keeping only covered spans (0, 2) and (4, 4); gaps become 0x00.
    let covered = [(0usize, 2usize), (4, 4)];
    let mut sanitized = EnvelopedTransform::re_seal_sanitized(&mut p4_rx, &mut p1_tx, &covered);
    assert_eq!(
        ok(sanitized.receive_and_transform_on(&mut bus, in_route, ALL, out_route, &route_meta))?,
        TransformOutcome::Transformed(20)
    );

    // Inspect re-sealed inner payload via VerifiedReader.
    let mut captured = RecordingReader {
        observed: Vec::new(),
        fail: None,
    };
    let mut vr = VerifiedReader::new(&mut p1_rx, &mut captured);
    assert_eq!(
        ok(vr.receive_on(&mut bus, out_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        captured.observed,
        vec![Some(vec![
            0x11, 0x22, 0x00, 0x00, 0x33, 0x44, 0x55, 0x66, 0x00, 0x00, 0x00, 0x00,
        ])]
    );

    // Out-of-bounds span fails closed with InvalidArgument and wipes TX cleanly.
    let mut foreign_buf2 = [0u8; 32];
    let mut cur2 = SlotCursor::new();
    let res2 = cur2.reserve_span(&mut foreign_buf2, p4_tx.header_len())?;
    let _ = cur2.align_to(&mut foreign_buf2, p4_tx.payload_align())?;
    let body2 = cur2.put_slice_span(&mut foreign_buf2, &raw_foreign)?;
    let outer_len2 = {
        let (hdr_slot, body_ro, outer) =
            cur2.split_reserved_and_body(&mut foreign_buf2, res2, body2)?;
        p4_tx.seal_in_place(hdr_slot, body_ro, outer)?;
        outer
    };
    ok(publish_with(
        &mut bus,
        in_route,
        &route_meta,
        &mut SliceWriter(foreign_buf2.get(..outer_len2).ok_or("outer slice 2")?),
    ))?;
    let bad_spans = [(10usize, 4usize)];
    let mut bad_sanitized =
        EnvelopedTransform::re_seal_sanitized(&mut p4_rx, &mut p1_tx, &bad_spans);
    let err = bad_sanitized
        .receive_and_transform_on(&mut bus, in_route, ALL, out_route, &route_meta)
        .err()
        .ok_or("expected out-of-bounds span refusal")?;
    assert_eq!(err.cause(), Some(UCode::InvalidArgument.into()));
    assert_eq!(bus.free_slots(), 4);

    // Empty covered_spans zeroes the entire inner body while preserving outer framing.
    let mut foreign_buf3 = [0u8; 32];
    let mut cur3 = SlotCursor::new();
    let res3 = cur3.reserve_span(&mut foreign_buf3, p4_tx.header_len())?;
    let _ = cur3.align_to(&mut foreign_buf3, p4_tx.payload_align())?;
    let body3 = cur3.put_slice_span(&mut foreign_buf3, &raw_foreign)?;
    let outer_len3 = {
        let (hdr_slot, body_ro, outer) =
            cur3.split_reserved_and_body(&mut foreign_buf3, res3, body3)?;
        p4_tx.seal_in_place(hdr_slot, body_ro, outer)?;
        outer
    };
    ok(publish_with(
        &mut bus,
        in_route,
        &route_meta,
        &mut SliceWriter(foreign_buf3.get(..outer_len3).ok_or("outer slice 3")?),
    ))?;
    let mut zero_all = EnvelopedTransform::re_seal_sanitized(&mut p4_rx, &mut p1_tx, &[]);
    assert_eq!(
        ok(zero_all.receive_and_transform_on(&mut bus, in_route, ALL, out_route, &route_meta))?,
        TransformOutcome::Transformed(20)
    );
    captured.observed.clear();
    let mut vr2 = VerifiedReader::new(&mut p1_rx, &mut captured);
    assert_eq!(
        ok(vr2.receive_on(&mut bus, out_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(captured.observed, vec![Some(vec![0u8; 12])]);

    // Also exercise publish_tx_on, receive_rx_on, publish_ref_on, and direct transform_on (both slot orders).
    let raw_ref = route_meta.as_frame_ref();
    let bidi_route = prepare_bidi_route(&mut bus, &raw_ref, bidi(64)?)?;
    let (tx_r, rx_r) = bidi_route.split();
    let mut msg_ref = UAttributes::<8, 55>::empty_raw();
    InPlaceCodec.decode_into(b"txrx", &mut msg_ref)?;
    let mut ew_tx = EnvelopedWriter::new(&mut p4_tx, &InPlaceCodec, &msg_ref);
    ok(ew_tx.publish_tx_on(&mut bus, tx_r, &raw_ref))?;
    let mut rx_dec = UAttributes::<8, 55>::empty_raw();
    let mut eir_rx = EnvelopedInPlaceReader::new(&mut p4_rx, &InPlaceCodec, &mut rx_dec);
    assert_eq!(
        ok(eir_rx.receive_rx_on(&mut bus, rx_r, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(rx_dec.token(), Some(&b"txrx"[..]));
    // Publish via publish_ref_on and exercise both slot orders (rx_idx < tx_idx and tx_idx < rx_idx) via transform_on.
    let mut ew_ref = EnvelopedWriter::new(&mut p4_tx, &InPlaceCodec, &msg_ref);
    ok(ew_ref.publish_ref_on(&mut bus, in_route, &raw_ref))?;
    let RxPoll::Frame(rx_a) = bus.try_receive_loan(in_route, ALL)? else {
        return Err("expected frame for transform_on".into());
    };
    let tx_a = bus.reserve_loan(out_route, &route_meta)?;
    let mut xf_a = EnvelopedTransform::re_seal(&mut p4_rx, &mut p1_tx);
    let _ = ok(xf_a.transform_on(&mut bus, rx_a, tx_a, true))?;
    // Second pass flips slot indices (rx at slot 1, tx at slot 0).
    let RxPoll::Frame(rx_b) = bus.try_receive_loan(out_route, ALL)? else {
        return Err("expected second frame for reverse slot order transform_on".into());
    };
    let tx_b = bus.reserve_loan(in_route, &route_meta)?;
    let mut xf_b = EnvelopedTransform::strip(&mut p1_rx);
    let stripped = ok(xf_b.transform_on(&mut bus, rx_b, tx_b, true))?;
    assert_eq!(stripped, 4);
    let mut plain_out = UAttributes::<8, 55>::empty_raw();
    let mut wir_plain = WireInPlaceReader::new(&InPlaceCodec, &mut plain_out);
    assert_eq!(
        ok(wir_plain.receive_on(&mut bus, in_route, ALL))?,
        ReceiveOutcome::Frame
    );
    assert_eq!(plain_out.token(), Some(&b"txrx"[..]));
    assert_eq!(bus.free_slots(), 4);
    Ok(())
}

#[test]
fn reused_reader_and_transform_forget_prior_header_on_local_failures() -> Outcome {
    let mut port = SpyPort::new(Bus::new(ONE));
    let meta = frame(Some(4), 2)?;
    let route = port.prepare_loan_route(&meta, bidi(16)?)?;
    let foreign = RouteHandle::new(TWO, 0, 0);
    let status = UCode::PermissionDenied.into();
    let mut verifier = MockVerifier {
        tag: 1,
        header: 4,
        align: PowerOfTwoAlign::ONE,
        last_counter: 0,
        header_only_reply: Some(status),
        overclaim: false,
    };
    let mut value = 0;
    let mut reader = EnvelopedNativeReader::new(&mut verifier, &NativeU32Wire, 0x77, &mut value);
    let poll = ReceiveOutcome::Failed(ReceiveFault::Poll(UCode::NotFound.into()));
    let access = ReceiveOutcome::Failed(ReceiveFault::Access(UCode::Internal.into()));
    for (fault, target, expected) in [
        (SpyFault::WorkLimit, route, ReceiveOutcome::WorkLimit),
        (SpyFault::None, foreign, poll),
        (SpyFault::FailView, route, access),
    ] {
        if fault == SpyFault::FailView {
            publish_bytes(&mut port, route, 2, b"body")?;
        }
        port.fault = fault;
        assert_eq!(reader.read_native(Some(b"head")), Err(status));
        assert_eq!(reader.header_only_status(), Some(status));
        assert_eq!(ok(reader.receive_on(&mut port, target, ALL))?, expected);
        assert_eq!(reader.last_verified(), None);
    }
    let mut transform = EnvelopedTransform::strip(&mut verifier);
    let missing = Err(Some(UCode::NotFound.into()));
    let denied = Err(Some(UCode::Unavailable.into()));
    let limited = Ok(TransformOutcome::WorkLimit);
    for (fault, source, dest, expected) in [
        (SpyFault::None, route, route, Ok(TransformOutcome::Empty)),
        (SpyFault::WorkLimit, route, route, limited),
        (SpyFault::None, foreign, route, missing),
        (SpyFault::None, route, foreign, missing),
        (SpyFault::FailView, route, route, denied),
    ] {
        if dest == foreign || fault == SpyFault::FailView {
            publish_bytes(&mut port, route, 2, b"body")?;
        }
        port.fault = fault;
        let mut output = [0xaa; 4];
        assert_eq!(
            transform.apply_slot(Some(b"head"), &mut output),
            Err(status)
        );
        assert_eq!(output, [0; 4]);
        assert_eq!(transform.header_only_status(), Some(status));
        let result = transform.receive_and_transform_on(&mut port, source, ALL, dest, &meta);
        assert_eq!(result.map_err(|e| e.cause()), expected);
        assert_eq!(transform.last_verified(), None);
        assert_eq!(port.inner.free_slots(), 4);
    }
    let mut target = Bus::new(TWO);
    let dest = target.prepare_loan_route(&meta, bidi(16)?)?;
    port.fault = SpyFault::MismatchViewLen;
    publish_bytes(&mut port, route, 2, b"body")?;
    let rx = recv_frame(&mut port, route)?;
    let tx = target.reserve_loan(dest, &meta)?;
    assert_eq!(transform.apply_slot(Some(b"head"), &mut []), Err(status));
    let result = transform.bridge_on(&mut port, rx, &mut target, tx, true);
    assert_eq!(
        result.map_err(|e| e.cause()),
        Err(Some(UCode::Internal.into()))
    );
    assert_eq!(transform.last_verified(), None);
    assert_eq!((port.inner.free_slots(), target.free_slots()), (4, 4));
    Ok(())
}

struct PaddedPair;

impl UNativeWire for PaddedPair {
    type Native = (u8, u16);

    fn layout_id(&self) -> u32 {
        1
    }

    fn inspect(&self, bytes: &[u8]) -> Result<Self::Native, UStatusCode> {
        let [first, _, lo, hi] = bytes else {
            return Err(UCode::OutOfRange.into());
        };
        Ok((*first, u16::from_le_bytes([*lo, *hi])))
    }

    fn write_into(&self, value: &Self::Native, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let [first, _, lo, hi, ..] = out else {
            return Err(UCode::OutOfRange.into());
        };
        *first = value.0;
        [*lo, *hi] = value.1.to_le_bytes();
        Ok(4)
    }
}

fn aligned_envelope() -> Result<MockEnvelope, Box<dyn Error>> {
    Ok(MockEnvelope {
        tag: 1,
        header: 5,
        align: PowerOfTwoAlign::new(8).ok_or("align 8")?,
        counter: 0,
        fail_seal: None,
    })
}

#[test]
fn direct_writes_wipe_refusals_and_clear_unused_capacity() -> Outcome {
    let mut env = aligned_envelope()?;
    let mut msg = UAttributes::empty_raw();
    InPlaceCodec.decode_into(b"body", &mut msg)?;
    env.fail_seal = Some(UCode::DataLoss.into());
    let mut slot = [0xaa; 16];
    for (size, encode_code, code) in [
        (16, UCode::DataLoss, UCode::DataLoss),
        (11, UCode::ResourceExhausted, UCode::OutOfRange),
        (6, UCode::OutOfRange, UCode::OutOfRange),
        (4, UCode::OutOfRange, UCode::OutOfRange),
    ] {
        let dst = slot.get_mut(..size).ok_or("slot")?;
        let mut writer = EnvelopedWriter::new(&mut env, &InPlaceCodec, &msg);
        assert_eq!(writer.write_slot(dst), Err(encode_code.into()));
        assert!(dst.iter().all(|&b| b == 0));
        dst.fill(0xaa);
        let mut native = EnvelopedNativeWriter::new(&mut env, &PaddedPair, &(1, 2));
        assert_eq!(native.write_slot(dst), Err(code.into()));
        assert!(dst.iter().all(|&b| b == 0));
        dst.fill(0xaa);
        let mut transform = EnvelopedTransform::protect(&mut env);
        assert_eq!(transform.apply_slot(Some(b"body"), dst), Err(code.into()));
        assert!(dst.iter().all(|&b| b == 0));
        dst.fill(0xaa);
    }
    let mut plain = WireWriter::new(&InPlaceCodec, &msg);
    let mut small = [0xaa; 3];
    assert_eq!(
        plain.write(&mut small),
        Err(UCode::ResourceExhausted.into())
    );
    assert_eq!(small, [0; 3]);
    env.fail_seal = None;
    for fill in [0xaa, 0] {
        slot.fill(fill);
        assert_eq!(plain.write(&mut slot)?, 4);
        assert_eq!(slot.get(4..), Some(&[0; 12][..]));
        slot.fill(fill);
        let mut writer = EnvelopedWriter::new(&mut env, &InPlaceCodec, &msg);
        assert_eq!(writer.write_slot(&mut slot)?, 12);
        assert_eq!(slot.get(8..), Some(&b"body\0\0\0\0"[..]));
        slot.fill(fill);
        let mut transform = EnvelopedTransform::protect(&mut env);
        assert_eq!(transform.apply_slot(Some(b"body"), &mut slot)?, 12);
        assert_eq!(slot.get(8..), Some(&b"body\0\0\0\0"[..]));
    }
    let mut verifier = NoEnvelope;
    let mut transform =
        EnvelopedTransform::re_seal_sanitized(&mut verifier, &mut env, &[(0, 2), (4, 1)]);
    assert_eq!(
        transform.apply_slot(Some(b"body"), &mut slot),
        Err(UCode::InvalidArgument.into())
    );
    assert_eq!(slot, [0; 16]);
    assert_eq!(
        transform.last_verified(),
        Some(VerifiedSpan::Payload { offset: 0, len: 4 })
    );
    slot.fill(0xaa);
    assert!(transform.apply_slot(None, &mut slot).is_err());
    assert_eq!(transform.last_verified(), None);
    assert_eq!(slot, [0; 16]);
    Ok(())
}

#[test]
fn native_reuse_clears_alignment_padding_layout_padding_and_tail() -> Outcome {
    let mut env = aligned_envelope()?;
    for fill in [0xaa, 0] {
        let mut slot = [fill; 16];
        let mut writer = EnvelopedNativeWriter::new(&mut env, &PaddedPair, &(7, 0x908));
        assert_eq!(writer.write_slot(&mut slot)?, 12);
        assert_eq!(
            slot.get(4..),
            Some(&[0, 0, 0, 0, 7, 0, 8, 9, 0, 0, 0, 0][..])
        );
    }
    Ok(())
}
