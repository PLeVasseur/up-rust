// SPDX-License-Identifier: Apache-2.0
//! Shared-memory adapter tests using `UZeroCopyByteTransport` and `SlotCustody`.
//! The adapter fills a scratch buffer and copies it into the reserved slot. It
//! copies received bytes out before calling the visitor. The test codec records
//! TTL for every header but restores it only for requests. These tests provide
//! no production or physical zero-copy qualification evidence.
//!
//! Mandatory Release Disclosures:
//! - `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! - `QEMU_EMULATED_ONLY` (`PRODUCT_QUALIFICATION_PASS = false`)
//! - `diagnostic_only = true` · `qualification_credit = false`

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::error::Error;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use up_binding_core::WriterTrust;
use up_binding_core::local::{AlignedSlots, SlotCustody};
use up_binding_core::platform::atomic::SeqLockCopy;
use up_rust::rt::block_on;
use up_rust::transport::spi::{self, FillRefused, LoanPort, LoanToken, TokenRefused, WaiterSlab};
use up_rust::up_core::frame::{AdmissionPath, DrainMark, TransportOrigin};
use up_rust::up_core::lease::{RxLease, TxReservation};
use up_rust::up_core::profiles::{EcuAttributes, EcuFrame, LargeTokenAttributes};
use up_rust::up_core::transport::{CommitRefused, ReturnRefused, RxPoll, ServiceReport};
use up_rust::up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_rust::up_core::{FrameMeta, RouteSetup, UStatusCode, UZeroCopyTransportCore, WireFormatId};
use up_rust::{
    AttributesCodec, AuthToken, BoxFuture, CommitError, EncodingId, ForwardPath, InMemoryTransport,
    LoanRequest, ReadLoan, RouteDirection, RouteHandle, TransportHandle, TransportId,
    TransportIdentity, UAttributes, UCode, UStatus, UUID, UUri, UZeroCopyByteTransport,
    WireDecoder, WireEncoder, WriteLoan, ZeroCopyDomain, forward_loan,
};

type TestResult = Result<(), Box<dyn Error>>;

const TOKEN: usize = 64;
const TRACE: usize = 64;
const SLOT_LEN: usize = 512;
const FORMAT: WireFormatId = WireFormatId(0x7001);
const RAW: EncodingId = EncodingId(7);
const TOPIC: &str = "//vehicle-1/10AB/1/1/8001";

type CoreHeader = up_rust::up_core::UAttributes<TOKEN, TRACE>;
type Frame = FrameMeta<TOKEN, TRACE>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn poll_once<F: Future + ?Sized>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn id(number: u64) -> UUID {
    UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0000 | number)
}

fn header(number: u64, has_payload: bool) -> Result<UAttributes, Box<dyn Error>> {
    let hdr = UAttributes::publish(id(number), TOPIC.parse()?)?;
    Ok(if has_payload {
        hdr.with_encoding(RAW)
    } else {
        hdr
    })
}

fn code<T>(result: Result<T, UStatus>) -> Option<UCode> {
    result.err().and_then(|s| s.canonical_code())
}

// --- Test header codec -----------------------------------------------------

struct TestCodec;

impl WireEncoder<UAttributes> for TestCodec {
    fn encode(&self, header: &UAttributes, out: &mut Vec<u8>) -> Result<(), UStatus> {
        let src = header.source().to_string();
        let len = u8::try_from(src.len()).map_err(|_| UCode::InvalidArgument)?;
        let enc = header
            .encoding()
            .map_or(0, |e| e.to_u32().saturating_add(1));
        out.extend_from_slice(&header.id().to_be_bytes());
        out.extend_from_slice(&enc.to_be_bytes());
        out.push(len);
        out.extend_from_slice(src.as_bytes());
        Ok(())
    }
}

impl WireDecoder<UAttributes> for TestCodec {
    fn decode(&self, bytes: &[u8]) -> Result<UAttributes, UStatus> {
        let (id_b, rest) = bytes.split_at_checked(16).ok_or(UCode::InvalidArgument)?;
        let (enc_b, rest) = rest.split_at_checked(4).ok_or(UCode::InvalidArgument)?;
        let (&len, src_b) = rest.split_first().ok_or(UCode::InvalidArgument)?;
        if src_b.len() != usize::from(len) {
            return Err(UCode::InvalidArgument.into());
        }
        let id = UUID::from_be_bytes(id_b.try_into().map_err(|_| UCode::InvalidArgument)?);
        let enc = u32::from_be_bytes(enc_b.try_into().map_err(|_| UCode::InvalidArgument)?);
        let hdr = UAttributes::publish(id, UUri::parse(src_b)?)?;
        Ok(match enc.checked_sub(1) {
            Some(n) => hdr.with_encoding(EncodingId::from_u32(n)?),
            None => hdr,
        })
    }
}

// --- Engine + ShmTransport ----------------

struct CoreCodec(Arc<dyn AttributesCodec>);

impl USerializedWireCore for CoreCodec {
    type Message = CoreHeader;

    fn wire_format(&self) -> WireFormatId {
        FORMAT
    }

    fn encode(&self, header: &CoreHeader, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let header = UAttributes::try_from(header).map_err(|_| UCode::InvalidArgument)?;
        let mut bytes = Vec::new();
        self.0
            .encode(&header, &mut bytes)
            .map_err(|status| status.code())?;
        let room = out.get_mut(..bytes.len()).ok_or(UCode::InvalidArgument)?;
        room.copy_from_slice(&bytes);
        Ok(bytes.len())
    }

    fn decode_into(&self, bytes: &[u8], out: &mut CoreHeader) -> Result<(), UStatusCode> {
        let header = self.0.decode(bytes).map_err(|status| status.code())?;
        let core_hdr: CoreHeader = header.to_core().map_err(|_| UCode::ResourceExhausted)?;
        out.copy_from_raw_ref(&core_hdr.as_attributes_ref())
            .map_err(|_| UCode::ResourceExhausted.into())
    }
}

impl USerializedWireOwned for CoreCodec {
    fn decode(&self, bytes: &[u8]) -> Result<CoreHeader, UStatusCode> {
        let mut out = CoreHeader::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

struct Engine<const SLOTS: usize> {
    origin: TransportOrigin,
    codec: CoreCodec,
    slots: SlotCustody<AlignedSlots<SLOTS, SLOT_LEN>, SLOTS>,
    routes: Vec<Option<RouteSetup>>,
    loaned: BTreeMap<u32, Frame>,
    returned: Vec<RxLease>,
}

impl<const SLOTS: usize> Engine<SLOTS> {
    fn setup(&self, route: RouteHandle) -> Result<RouteSetup, UStatusCode> {
        let known = route.origin() == self.origin && route.generation() == 0;
        let entry = self
            .routes
            .get(usize::try_from(route.index()).unwrap_or(usize::MAX))
            .copied()
            .flatten();
        entry
            .filter(|_| known)
            .ok_or_else(|| UCode::NotFound.into())
    }
}

impl<const SLOTS: usize> UZeroCopyTransportCore<TOKEN, TRACE> for Engine<SLOTS> {
    fn prepare_loan_route(
        &mut self,
        _: &Frame,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.slots.check_admits(&setup)?;
        let index = u32::try_from(self.routes.len()).map_err(|_| UCode::ResourceExhausted)?;
        self.routes.push(Some(setup));
        Ok(RouteHandle::new(self.origin, index, 0))
    }

    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        let _setup = self.setup(route)?;
        let mark = self.slots.drain_mark();
        while let Some(loan) = self.slots.take(route, mark) {
            self.slots.give_back(loan).map_err(|e| e.status())?;
        }
        if let Some(entry) = self
            .routes
            .get_mut(usize::try_from(route.index()).unwrap_or(usize::MAX))
        {
            *entry = None;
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
        let mut header_scratch = [0u8; 256];
        self.slots
            .grant(route, &setup, &self.codec, frame, &mut header_scratch)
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
                Err(CommitRefused::not_exposed(closed))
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
        for _ in 0..4 {
            let Some(loan) = self.slots.take(route, mark) else {
                return Ok(RxPoll::Empty);
            };
            match self.slots.header(&loan, &self.codec) {
                Ok(frame) => {
                    self.loaned.insert(loan.slot(), frame);
                    return Ok(RxPoll::Frame(loan));
                }
                Err(_) => self.slots.give_back(loan).map_err(|e| e.status())?,
            }
        }
        Ok(RxPoll::WorkLimit)
    }

    fn view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        self.slots.payload(loan)
    }

    fn lease_meta(&self, loan: &RxLease) -> Result<&Frame, UStatusCode> {
        self.slots.payload(loan)?;
        self.loaned
            .get(&loan.slot())
            .ok_or_else(|| UCode::Internal.into())
    }

    fn return_loan(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        if self.slots.payload(&loan).is_err() {
            return Err(ReturnRefused::rejected(self.origin, loan));
        }
        self.loaned.remove(&loan.slot());
        self.returned.push(loan);
        Ok(())
    }

    fn service(&mut self, work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        let mut completed = 0u32;
        while completed < work_limit {
            let Some(loan) = self.returned.pop() else {
                break;
            };
            self.slots.give_back(loan).map_err(|e| e.status())?;
            completed = completed.saturating_add(1);
        }
        Ok(ServiceReport {
            completed,
            faulted: 0,
            more_work: !self.returned.is_empty(),
        })
    }
}

enum Held {
    Tx(TxReservation),
    Rx(RxLease),
}

struct ShmTransport<const SLOTS: usize> {
    id: TransportId,
    domain: ZeroCopyDomain,
    engine: Mutex<Engine<SLOTS>>,
    held: Mutex<BTreeMap<u64, Held>>,
    deferred_returns: Mutex<Vec<LoanToken>>,
    waiting: Arc<WaiterSlab>,
}

impl<const SLOTS: usize> ShmTransport<SLOTS> {
    fn try_new(
        id: TransportId,
        origin: u32,
        codec: Arc<dyn AttributesCodec>,
    ) -> Result<Self, UStatus> {
        let origin = TransportOrigin(origin);
        Ok(ShmTransport {
            id,
            domain: ZeroCopyDomain::try_issue()?,
            engine: Mutex::new(Engine {
                origin,
                codec: CoreCodec(codec),
                slots: SlotCustody::new(origin, AlignedSlots::new()),
                routes: Vec::new(),
                loaned: BTreeMap::new(),
                returned: Vec::new(),
            }),
            held: Mutex::default(),
            deferred_returns: Mutex::new(Vec::with_capacity(SLOTS)),
            waiting: WaiterSlab::try_new(1024)?,
        })
    }

    fn commit_slot_now(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<up_rust::CommitReceipt<'static>, CommitError> {
        let reservation = self
            .take_tx(&token)
            .ok_or_else(|| CommitError::not_exposed(unknown()))?;
        let written = written.map(|len| u32::try_from(len).unwrap_or(u32::MAX));
        let committed = lock(&self.engine).commit_loan(reservation, written);
        if let Err(e) = committed {
            let error = CommitError::try_new(e.status().into(), e.exposure())
                .unwrap_or_else(CommitError::not_exposed);
            if let Some(tx) = e.into_reservation() {
                lock(&self.held).insert(token.key(), Held::Tx(tx));
            }
            self.wake();
            return Err(error);
        }
        self.wake();
        Ok(up_rust::CommitReceipt::Ready)
    }

    fn prepare_route(
        &self,
        header: &UAttributes,
        trust: WriterTrust,
        max_payload_len: u32,
    ) -> Result<RouteHandle, UStatus> {
        let path = trust.admission_path()?;
        let setup = RouteSetup::new(path, RouteDirection::Bidirectional, 64, max_payload_len)?;
        let frame =
            Frame::from_attributes(header.to_core()?, header.encoding().map(|_| 0), FORMAT)?;
        Ok(lock(&self.engine).prepare_loan_route(&frame, setup)?)
    }

    fn free_slots(&self) -> usize {
        lock(&self.engine).slots.free_slots()
    }

    fn active_waiter_count(&self) -> usize {
        self.waiting.active_count()
    }

    fn verify_free_slots_wiped(&self) -> bool {
        lock(&self.engine).slots.verify_free_slots_wiped()
    }

    fn service(&self) -> Result<u32, UStatus> {
        // First retry any deferred returns, then physically reclaim in the engine.
        let batch = std::mem::take(&mut *lock(&self.deferred_returns));
        let mut remaining = Vec::new();
        let mut fault = None;
        for token in batch {
            if let Err(TokenRefused { token, status }) = self.return_slot(token) {
                if let Some(live) = token {
                    remaining.push(live);
                } else {
                    fault.get_or_insert(status);
                }
            }
        }
        lock(&self.deferred_returns).extend(remaining);
        if let Some(status) = fault {
            return Err(status);
        }
        let report = lock(&self.engine).service(u32::MAX)?;
        self.wake();
        Ok(report.completed)
    }

    fn wake(&self) {
        self.waiting.wake_all();
    }

    fn hold(&self, slot: u32, generation: u64, held: Held) -> Result<LoanToken, UStatus> {
        let token = match LoanToken::try_issue(slot, generation) {
            Ok(token) => token,
            Err(status) => {
                let mut engine = lock(&self.engine);
                match held {
                    Held::Tx(tx) => {
                        let _ = engine.abort_loan(tx);
                    }
                    Held::Rx(rx) => {
                        let _ = engine.return_loan(rx);
                    }
                }
                drop(engine);
                self.wake();
                return Err(status);
            }
        };
        lock(&self.held).insert(token.key(), held);
        Ok(token)
    }

    fn take_tx(&self, token: &LoanToken) -> Option<TxReservation> {
        let mut held = lock(&self.held);
        match held.remove(&token.key())? {
            Held::Tx(reservation) => Some(reservation),
            other => {
                held.insert(token.key(), other);
                None
            }
        }
    }
}

fn unknown() -> UStatus {
    UStatus::fail(UCode::FailedPrecondition, "unknown token")
}

impl<const SLOTS: usize> TransportIdentity for ShmTransport<SLOTS> {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

struct PutBack<'t, const SLOTS: usize> {
    transport: &'t ShmTransport<SLOTS>,
    key: u64,
    reservation: Option<TxReservation>,
}

impl<const SLOTS: usize> Drop for PutBack<'_, SLOTS> {
    fn drop(&mut self) {
        if let Some(reservation) = self.reservation.take() {
            lock(&self.transport.held).insert(self.key, Held::Tx(reservation));
        }
    }
}

impl<const SLOTS: usize> LoanPort for ShmTransport<SLOTS> {
    fn fill_slot(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused> {
        let refused = |code: UStatusCode| FillRefused::Status(code.into());
        let reservation = self
            .take_tx(token)
            .ok_or_else(|| FillRefused::Status(unknown()))?;
        let guard = PutBack {
            transport: self,
            key: token.key(),
            reservation: Some(reservation),
        };
        let mut scratch = match &guard.reservation {
            Some(tx) => lock(&self.engine).slot_mut(tx).map_err(refused)?.to_vec(),
            None => Vec::new(),
        };
        fill(&mut scratch);
        if let Some(tx) = &guard.reservation {
            let mut engine = lock(&self.engine);
            engine
                .slot_mut(tx)
                .map_err(refused)?
                .copy_from_slice(&scratch);
        }
        Ok(())
    }

    fn commit_slot(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<up_rust::CommitReceipt<'_>, CommitError> {
        self.commit_slot_now(token, written)
    }
    fn commit_slot_owned(
        self: std::sync::Arc<Self>,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<up_rust::CommitReceipt<'static>, CommitError> {
        self.commit_slot_now(token, written)
    }

    fn abort_slot(&self, token: LoanToken) {
        if let Some(reservation) = self.take_tx(&token) {
            let outcome = lock(&self.engine).abort_loan(reservation);
            if let Err(e) = outcome
                && let Some(tx) = e.into_reservation()
            {
                lock(&self.held).insert(token.key(), Held::Tx(tx));
            }
            self.wake();
        }
    }

    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        let payload = match lock(&self.held).get(&token.key()) {
            Some(Held::Rx(loan)) => lock(&self.engine).view(loan)?.map(<[u8]>::to_vec),
            _ => return Err(unknown()),
        };
        visit(payload.as_deref());
        Ok(())
    }

    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused> {
        let mut held = lock(&self.held);
        match held.remove(&token.key()) {
            Some(Held::Rx(loan)) => match lock(&self.engine).return_loan(loan) {
                Ok(()) => Ok(()),
                Err(e) => {
                    let status = e.status().into();
                    let token = e.into_loan().map(|rx| {
                        held.insert(token.key(), Held::Rx(rx));
                        token
                    });
                    Err(TokenRefused { status, token })
                }
            },
            other => {
                if let Some(other) = other {
                    held.insert(token.key(), other);
                }
                Err(TokenRefused {
                    status: unknown(),
                    token: None,
                })
            }
        }
    }

    fn defer_return_slot(&self, token: LoanToken) {
        lock(&self.deferred_returns).push(token);
    }
}

/// Immediate RAII guard returning `RxLease` to `engine` if header conversion fails.
struct RxGuard<'e, const SLOTS: usize> {
    engine: &'e mut Engine<SLOTS>,
    loan: Option<RxLease>,
}

impl<const SLOTS: usize> Drop for RxGuard<'_, SLOTS> {
    fn drop(&mut self) {
        if let Some(loan) = self.loan.take() {
            let _ = self.engine.return_loan(loan);
        }
    }
}

impl<const SLOTS: usize> UZeroCopyByteTransport for ShmTransport<SLOTS> {
    fn domain(&self) -> ZeroCopyDomain {
        self.domain
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        let frame: Frame = request.to_frame_meta(FORMAT)?;
        let reservation = lock(&self.engine).reserve_loan(request.route(), &frame)?;
        let (slot, generation) = (reservation.slot(), reservation.generation());
        let token = self.hold(slot, generation, Held::Tx(reservation))?;
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move {
            let frame: Frame = request.to_frame_meta(FORMAT)?;
            let full = UStatusCode::from(UCode::ResourceExhausted);
            let mut guard = self.waiting.waiter();
            let reservation = poll_fn(|cx| {
                guard.arm(cx.waker())?;
                let mut engine = lock(&self.engine);
                match engine.reserve_loan(request.route(), &frame) {
                    // Wait only when the pool is genuinely full (`free_slots() == 0`),
                    // never on a permanent codec `ResourceExhausted` error!
                    Err(code) if code == full && engine.slots.free_slots() == 0 => Poll::Pending,
                    other => Poll::Ready(other.map_err(UStatus::from)),
                }
            })
            .await?;
            let (slot, generation) = (reservation.slot(), reservation.generation());
            let token = self.hold(slot, generation, Held::Tx(reservation))?;
            Ok(spi::write_loan(self, token, &request))
        })
    }

    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            let mut guard = self.waiting.waiter();
            let (loan, attributes, payload_len) = poll_fn(|cx| {
                guard.arm(cx.waker())?;
                let mut engine = lock(&self.engine);
                let mark = engine.loan_drain_mark();
                match engine.try_receive_loan(route, mark) {
                    Ok(RxPoll::Frame(loan)) => {
                        let mut rx_guard = RxGuard {
                            engine: &mut engine,
                            loan: Some(loan),
                        };
                        let outcome = rx_guard
                            .loan
                            .as_ref()
                            .ok_or(UCode::Internal)
                            .map_err(UStatus::from)
                            .and_then(|l| {
                                let frame = rx_guard.engine.lease_meta(l)?;
                                let attrs = UAttributes::try_from(frame.attributes())
                                    .map_err(|e| UStatus::fail(UCode::DataLoss, e.to_string()))?;
                                let len = frame
                                    .payload_len()
                                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
                                Ok((attrs, len))
                            });
                        match outcome {
                            Ok((attrs, len)) => match rx_guard.loan.take() {
                                Some(loan) => Poll::Ready(Ok((loan, attrs, len))),
                                None => Poll::Ready(Err(UCode::Internal.into())),
                            },
                            Err(status) => Poll::Ready(Err(status)),
                        }
                    }
                    // On `WorkLimit`, wake immediately and yield without entering the waiter queue.
                    Ok(RxPoll::WorkLimit) => {
                        drop(engine);
                        guard.cancel();
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    }
                    Ok(RxPoll::Empty) => Poll::Pending,
                    Err(code) => Poll::Ready(Err(code.into())),
                }
            })
            .await?;
            let token = self.hold(loan.slot(), loan.generation(), Held::Rx(loan))?;
            spi::read_loan(self, token, attributes, payload_len)
        })
    }
}

fn publish(
    bus: &dyn UZeroCopyByteTransport,
    route: RouteHandle,
    header: &UAttributes,
    payload: &[u8],
) -> Result<(), UStatus> {
    let request = LoanRequest::new(route, header, Some(payload.len()))?;
    let filled = block_on(bus.reserve_loan(request))?.write_all(payload);
    let filled = filled.map_err(|refused| refused.abandon().into_status())?;
    filled
        .commit()
        .and_then(block_on)
        .map_err(|refused| refused.into_parts().0)
}

#[derive(Debug, PartialEq)]
struct SensorFault;

impl std::fmt::Display for SensorFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sensor fault")
    }
}

impl Error for SensorFault {}

// --- Tests -----------------------------------------------------------------

#[test]
fn a_shared_memory_transport_from_another_crate() -> TestResult {
    let transport = Arc::new(ShmTransport::<2>::try_new(
        TransportId(6),
        60,
        Arc::new(TestCodec),
    )?);
    let header = header(1, true)?;

    let hostile = transport.prepare_route(&header, WriterTrust::Unrestricted, 128);
    assert_eq!(code(hostile), Some(UCode::FailedPrecondition));
    let route = transport.prepare_route(&header, WriterTrust::TrustedSealed, 128)?;

    let handle = TransportHandle::new(TransportId(6)).with_zero_copy(transport.clone())?;
    let port = handle.zero_copy().ok_or("registered above")?;
    for payload in [&b""[..], b"speed=65"] {
        publish(port.as_ref(), route, &header, payload)?;
        let loan = block_on(port.receive_loan(route))?;
        assert_eq!(loan.attributes(), &header);
        assert!(loan.with_payload(|seen| seen == Some(payload))?);
        loan.return_loan().map_err(|refused| refused.abandon())?;
        assert_eq!(transport.free_slots(), 1);
        assert_eq!(transport.service()?, 1);
        assert_eq!(transport.free_slots(), 2);
    }

    // Cross-domain forward into `InMemoryTransport`.
    let bus = InMemoryTransport::try_new(TransportId(1))?;
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        64,
        128,
    )?;
    let inside = bus.prepare_loan_route(setup)?;
    publish(port.as_ref(), route, &header, b"crossing")?;
    let loan = block_on(port.receive_loan(route))?;
    let path = block_on(forward_loan(loan, &bus, inside)).map_err(|r| r.abandon())?;
    assert_eq!(path, ForwardPath::Copied);
    let loan = block_on(bus.receive_loan(inside))?;
    assert_eq!(loan.attributes(), &header);
    assert!(loan.with_payload(|seen| seen == Some(b"crossing"))?);

    // Failed write leaves zero residue.
    transport.service()?;
    let request = LoanRequest::new(route, &header, Some(4))?;
    let refused = block_on(port.reserve_loan(request))?.fill(|slot| {
        slot.fill(0xEE);
        Err(SensorFault)
    });
    let loan = refused.err().ok_or("the writer failed")?.into_loan();
    let filled = loan.fill(|slot| {
        assert_eq!(slot, [0; 4]);
        Ok::<_, Infallible>(slot.len())
    });
    filled.map_err(|refused| refused.abandon())?.abort();
    assert_eq!(transport.free_slots(), 2);
    assert!(transport.verify_free_slots_wiped());
    Ok(())
}

/// 4 corrupt headers followed by 1 valid header makes progress past `RxPoll::WorkLimit`
/// with ZERO new producer wakeups!
#[test]
fn work_limit_makes_progress_without_producer_wake() -> TestResult {
    struct FailFirstNDecode(Mutex<usize>);
    impl WireEncoder<UAttributes> for FailFirstNDecode {
        fn encode(&self, h: &UAttributes, out: &mut Vec<u8>) -> Result<(), UStatus> {
            TestCodec.encode(h, out)
        }
    }
    impl WireDecoder<UAttributes> for FailFirstNDecode {
        fn decode(&self, bytes: &[u8]) -> Result<UAttributes, UStatus> {
            let mut left = lock(&self.0);
            if let Some(next) = left.checked_sub(1) {
                *left = next;
                return Err(UStatus::fail(UCode::DataLoss, "corrupt peer header"));
            }
            TestCodec.decode(bytes)
        }
    }

    let transport = ShmTransport::<6>::try_new(
        TransportId(61),
        61,
        Arc::new(FailFirstNDecode(Mutex::new(4))),
    )?;
    let hdr = header(1, true)?;
    let route = transport.prepare_route(&hdr, WriterTrust::TrustedSealed, 32)?;

    for i in 0u8..5 {
        let payload = [b'A'.saturating_add(i); 4];
        publish(&transport, route, &hdr, &payload)?;
    }

    // With ZERO new producer calls, `receive_loan` skips the 4 bad frames (`WorkLimit` reschedules
    // itself!) and returns the 5th valid frame (`b"EEEE"`).
    let loan = block_on(transport.receive_loan(route))?;
    assert_eq!(
        loan.with_payload(|p| p.map(<[u8]>::to_vec))?,
        Some(b"EEEE".to_vec())
    );
    loan.return_loan().map_err(|r| r.abandon())?;
    assert_eq!(transport.service()?, 1);
    assert_eq!(transport.free_slots(), 6);
    assert_eq!(transport.active_waiter_count(), 0);
    Ok(())
}

/// permanent codec `ResourceExhausted` on a non-full pool returns immediately in 1 poll
/// instead of sleeping forever!
#[test]
fn permanent_codec_resource_exhausted_fails_immediately_on_non_full_pool() -> TestResult {
    struct ExhaustedCodec;
    impl WireEncoder<UAttributes> for ExhaustedCodec {
        fn encode(&self, _: &UAttributes, _: &mut Vec<u8>) -> Result<(), UStatus> {
            Err(UStatus::fail(
                UCode::ResourceExhausted,
                "permanent header encoding overflow",
            ))
        }
    }
    impl WireDecoder<UAttributes> for ExhaustedCodec {
        fn decode(&self, bytes: &[u8]) -> Result<UAttributes, UStatus> {
            TestCodec.decode(bytes)
        }
    }

    let transport = ShmTransport::<2>::try_new(TransportId(62), 62, Arc::new(ExhaustedCodec))?;
    let hdr = header(1, true)?;
    let route = transport.prepare_route(&hdr, WriterTrust::TrustedSealed, 32)?;
    assert_eq!(transport.free_slots(), 2);

    let req = LoanRequest::new(route, &hdr, Some(4))?;
    let mut fut = transport.reserve_loan(req);
    match poll_once(fut.as_mut()) {
        Poll::Ready(Err(status)) => {
            assert_eq!(status.canonical_code(), Some(UCode::ResourceExhausted));
        }
        other => return Err(format!("expected immediate ResourceExhausted, got {other:?}").into()),
    }
    drop(fut);
    assert_eq!(transport.free_slots(), 2);
    assert_eq!(transport.active_waiter_count(), 0);
    Ok(())
}

/// cancelled waiting `reserve_loan` / `receive_loan` futures reclaim wakers immediately.
#[test]
fn cancelled_waiters_reclaim_on_drop() -> TestResult {
    #[derive(Default)]
    struct Tracked(AtomicUsize);
    impl Wake for Tracked {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let transport = ShmTransport::<1>::try_new(TransportId(63), 63, Arc::new(TestCodec))?;
    let hdr = header(1, true)?;
    let route = transport.prepare_route(&hdr, WriterTrust::TrustedSealed, 16)?;
    let held = block_on(transport.reserve_loan(LoanRequest::new(route, &hdr, Some(4))?))?;

    let mut weaks = Vec::new();
    for _ in 0..32 {
        let arc = Arc::new(Tracked::default());
        weaks.push(Arc::downgrade(&arc));
        let waker = Waker::from(arc);
        let mut w1 = transport.reserve_loan(LoanRequest::new(route, &hdr, Some(4))?);
        assert!(poll_once(w1.as_mut()).is_pending());
        assert!(
            w1.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        drop(w1);
        let mut w2 = transport.receive_loan(route);
        assert!(
            w2.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        drop(w2);
    }
    assert!(weaks.iter().all(|w| w.strong_count() == 0));
    assert_eq!(transport.active_waiter_count(), 0);
    held.abort();
    assert_eq!(transport.free_slots(), 1);
    Ok(())
}

/// Unwinding codec during `reserve_loan` leaves zero credit loss and zero unwiped bytes!
#[test]
fn unwinding_codec_and_cancellation_leave_zero_residue() -> TestResult {
    struct PanickingCodec {
        should_panic: AtomicBool,
    }
    impl WireEncoder<UAttributes> for PanickingCodec {
        fn encode(&self, h: &UAttributes, out: &mut Vec<u8>) -> Result<(), UStatus> {
            if self.should_panic.load(Ordering::SeqCst) {
                out.extend_from_slice(&[0xEE; 32]);
                resume_unwind(Box::new("codec unwind"));
            }
            TestCodec.encode(h, out)
        }
    }
    impl WireDecoder<UAttributes> for PanickingCodec {
        fn decode(&self, bytes: &[u8]) -> Result<UAttributes, UStatus> {
            TestCodec.decode(bytes)
        }
    }

    let codec = Arc::new(PanickingCodec {
        should_panic: AtomicBool::new(true),
    });
    let transport = ShmTransport::<2>::try_new(TransportId(64), 64, codec.clone())?;
    let hdr = header(1, true)?;
    let route = transport.prepare_route(&hdr, WriterTrust::TrustedSealed, 32)?;

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let req = LoanRequest::new(route, &hdr, Some(8)).ok();
        if let Some(req) = req {
            let _ = block_on(transport.reserve_loan(req));
        }
    }));
    assert!(unwound.is_err());
    assert_eq!(transport.free_slots(), 2);
    assert!(transport.verify_free_slots_wiped());

    // Disarm panic; transport operates cleanly at full capacity.
    codec.should_panic.store(false, Ordering::SeqCst);
    publish(&transport, route, &hdr, b"ok-after")?;
    let loan = block_on(transport.receive_loan(route))?;
    assert_eq!(
        loan.with_payload(|p| p.map(<[u8]>::to_vec))?,
        Some(b"ok-after".to_vec())
    );
    loan.return_loan().map_err(|r| r.abandon())?;
    assert_eq!(transport.service()?, 1);
    assert_eq!(transport.free_slots(), 2);
    assert!(transport.verify_free_slots_wiped());
    Ok(())
}

#[test]
fn seqlock_split_explicit_profiles_and_auth_token_interoperate() -> TestResult {
    let mut seqlock: SeqLockCopy<8> =
        SeqLockCopy::try_new().map_err(|c| UStatus::from(c.code()))?;
    let (mut writer, reader) = seqlock.split();
    writer
        .try_publish(b"seqlock-frame-ok")
        .map_err(|c| UStatus::from(c.code()))?;
    let mut snapshot = [0u8; 32];
    let len = reader
        .try_snapshot(&mut snapshot, 2)
        .map_err(|c| UStatus::from(c.code()))?;
    assert_eq!(snapshot.get(..len), Some(b"seqlock-frame-ok".as_slice()));

    let caller: UUri = "/A/1/1/0".parse()?;
    let method: UUri = "/B/1/1/7".parse()?;
    let token = AuthToken::try_new(b"Bearer shm-binding-token-v02")?;
    let req = UAttributes::request(id(77), caller, method, 2_000)?
        .with_token(token)
        .with_encoding(RAW);
    let ecu: EcuAttributes = req.to_core()?;
    let ecu_frame = EcuFrame::from_attributes(ecu, Some(len), FORMAT)?;
    assert_eq!(ecu_frame.payload_len(), Some(16));
    assert_eq!(UAttributes::try_from(ecu_frame.attributes())?, req);

    let max_req = UAttributes::request(id(78), "/A/1/1/0".parse()?, "/B/1/1/7".parse()?, 2_000)?
        .with_token(AuthToken::try_from("t".repeat(AuthToken::MAX_LEN))?);
    let large: LargeTokenAttributes = max_req.to_core()?;
    assert_eq!(UAttributes::try_from(&large)?, max_req);
    assert!(AuthToken::try_from("t".repeat(AuthToken::MAX_LEN + 1)).is_err());
    Ok(())
}
