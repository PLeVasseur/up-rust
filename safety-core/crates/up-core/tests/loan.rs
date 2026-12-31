// SPDX-License-Identifier: Apache-2.0
//! Scoped zero-copy loan helpers, checked slot cursors, disjoint gateway
//! transforms, in-place wire decoding, and binary custody conversions.
#![allow(clippy::arithmetic_side_effects)]

use core::error::Error;
use up_core::platform::Endian;
use up_core::{
    publish_with, receive_with, transform_with, AcquiredOutcome, AdmissionPath, CommitRefused,
    CompactBus, CompactFrame, DrainMark, EncodingId, Exposure, FrameMeta, FrameMetaRef,
    HandoffRefused, LoanReader, LoanTransform, LoanWriter, Loopback, PayloadSizing, PublishFailure,
    ReceiveFailure, ReceiveFault, ReceiveOutcome, ReturnRefused, RouteDirection, RouteHandle,
    RouteSetup, RxLease, RxPoll, ServiceReport, SettledCommitError, SliceWriter, SlotCursor,
    TopicAddress, TransformFailure, TransportOrigin, TxReservation, UAttributes, UAttributesRef,
    UCode, UMessageType, USerializedWire, USerializedWireInPlace, UStatusCode, UUri,
    UZeroCopyTransformCore, UZeroCopyTransportCore, WireFormatId, WriteFault, UUID,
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

impl USerializedWire for InPlaceCodec {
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

    fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode> {
        let mut out = UAttributes::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

impl USerializedWireInPlace for InPlaceCodec {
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
        "writer claimed more bytes than reserved"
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
            up_core::DeliveryError::Poll(input).to_string(),
            format!("poll failed: {label}")
        );
        assert_eq!(
            up_core::DeliveryError::Retained(input, RxLease::issue(ONE, 0, 1)).to_string(),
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
