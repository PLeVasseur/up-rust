// SPDX-License-Identifier: Apache-2.0
//! Shared-memory adapter tests composing clean-room `up-core` (`WireCodec`, `NoEnvelope`,
//! `RouteSetup`, `FrameMeta`, `Tx`/`Rx`), `up-binding-core` (`SpscSlotPool::try_split`,
//! `SlotWrite: TxBacking`, `TxEnvelope`, `SlotRead::pin`, `WriterTrust`, `SeqLockCopy`,
//! `ZeroizeOnDrop`, `ResultCustodyExt`), and `up-rust` (`UZeroCopyByteTransport`, `LoanPort`,
//! `TransportHandle`, `forward_loan`, `AuthToken`).
//!
//! Mandatory Release Disclosures:
//! - `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! - `QEMU_EMULATED_ONLY` (`PRODUCT_QUALIFICATION_PASS = false`)
//! - `diagnostic_only = true` · `qualification_credit = false`

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::error::Error;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Wake, Waker};

use up_binding_core::platform::{Align8, SeqLockCopy, SpscSlotPool};
use up_binding_core::{ResultCustodyExt, WriterTrust, ZeroizeOnDrop};
use up_core::attributes::TokenBuf;
use up_core::frame::{AdmissionPath, TransportOrigin};
use up_core::profiles::{EcuAttributes, EcuFrame, LargeTokenAttributes};
use up_core::wire::{NoEnvelope, WireCodec, decode_framed, encode_framed};
use up_core::{RouteSetup, UStatusCode, WireFormatId};
use up_rust::rt::block_on;
use up_rust::transport::spi::{self, FillRefused, LoanPort, LoanToken, TokenRefused};
use up_rust::{
    AttributesCodec, AuthToken, BoxFuture, CommitError, CommitReceipt, EncodingId, ForwardPath,
    LoanRequest, ReadLoan, RouteDirection, RouteHandle, TransportHandle, TransportId,
    TransportIdentity, UAttributes, UCode, UStatus, UUID, UUri, UZeroCopyByteTransport,
    WireDecoder, WireEncoder, WriteLoan, ZeroCopyDomain, forward_loan,
};

type TestResult = Result<(), Box<dyn Error>>;

const SLOT_LEN: usize = 512;
const FORMAT: WireFormatId = WireFormatId(0x7001);
const RAW: EncodingId = EncodingId(7);
const TOPIC: &str = "//vehicle-1/10AB/1/1/8001";

fn lock_state<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, UStatus> {
    mutex
        .lock()
        .map_err(|_| UStatus::fail(UCode::Internal, "transport lock poisoned"))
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

// --- Test header codec implementing both `up-rust` and `up-core::WireCodec` --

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

struct CoreHeaderWire(Arc<dyn AttributesCodec>);

impl WireCodec for CoreHeaderWire {
    type Message = Option<UAttributes>;

    fn wire_format(&self) -> WireFormatId {
        FORMAT
    }

    fn encode(&self, msg: &Option<UAttributes>, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(attrs) = msg else {
            return Err(UCode::InvalidArgument.into());
        };
        let mut buf = Vec::new();
        self.0.encode(attrs, &mut buf).map_err(|s| s.code())?;
        let dst = out.get_mut(..buf.len()).ok_or(UCode::ResourceExhausted)?;
        dst.copy_from_slice(&buf);
        Ok(buf.len())
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Option<UAttributes>) -> Result<(), UStatusCode> {
        *out = Some(self.0.decode(bytes).map_err(|s| s.code())?);
        Ok(())
    }
}

// --- SpscSlotPool-backed ShmTransport implementing `UZeroCopyByteTransport` ---

struct PendingTx {
    route: RouteHandle,
    setup: RouteSetup,
    encoded_header: Vec<u8>,
    payload: Option<Vec<u8>>,
}

struct ReceivedFrame {
    payload: Option<Vec<u8>>,
}

struct ShmState<const SLOTS: usize> {
    origin: TransportOrigin,
    pool: SpscSlotPool<SLOTS, SLOT_LEN, Align8>,
    routes: Vec<Option<RouteSetup>>,
    tx_held: BTreeMap<u64, PendingTx>,
    rx_held: BTreeMap<u64, ReceivedFrame>,
    queued_routes: VecDeque<(RouteHandle, usize, usize, Option<usize>)>,
    deferred_returns: Vec<LoanToken>,
    wakers: Vec<Waker>,
    next_slot_tag: u64,
}

impl<const SLOTS: usize> ShmState<SLOTS> {
    fn in_flight(&self) -> usize {
        self.tx_held
            .len()
            .saturating_add(self.queued_routes.len())
            .saturating_add(self.rx_held.len())
    }

    fn free_slots(&self) -> usize {
        SLOTS.saturating_sub(self.in_flight())
    }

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

    fn take_wakers(&mut self) -> Vec<Waker> {
        std::mem::take(&mut self.wakers)
    }

    fn verify_free_slots_wiped(&mut self) -> bool {
        if self.in_flight() != 0 {
            return false;
        }
        let Ok((mut tx, mut rx)) = self.pool.try_split() else {
            return false;
        };
        let mut clean = true;
        let mut pushed = 0usize;
        for _ in 0..SLOTS {
            match tx.try_claim() {
                Ok(mut slot) => {
                    clean &= slot.as_mut_slice().iter().all(|&b| b == 0);
                    if slot.commit(0).is_ok() {
                        pushed = pushed.saturating_add(1);
                    } else {
                        clean = false;
                        break;
                    }
                }
                Err(_) => {
                    clean = false;
                    break;
                }
            }
        }
        for _ in 0..pushed {
            if let Some(read) = rx.try_receive() {
                read.release();
            } else {
                clean = false;
            }
        }
        clean
    }
}

struct ShmTransport<const SLOTS: usize> {
    id: TransportId,
    domain: ZeroCopyDomain,
    wire: CoreHeaderWire,
    state: Mutex<ShmState<SLOTS>>,
}

impl<const SLOTS: usize> ShmTransport<SLOTS> {
    fn try_new(
        id: TransportId,
        origin: u32,
        codec: Arc<dyn AttributesCodec>,
    ) -> Result<Self, UStatus> {
        Ok(Self {
            id,
            domain: ZeroCopyDomain::try_issue()?,
            wire: CoreHeaderWire(codec),
            state: Mutex::new(ShmState {
                origin: TransportOrigin(origin),
                pool: SpscSlotPool::new(),
                routes: Vec::new(),
                tx_held: BTreeMap::new(),
                rx_held: BTreeMap::new(),
                queued_routes: VecDeque::new(),
                deferred_returns: Vec::new(),
                wakers: Vec::new(),
                next_slot_tag: 0,
            }),
        })
    }

    fn prepare_route(
        &self,
        trust: WriterTrust,
        max_payload_len: u32,
    ) -> Result<RouteHandle, UStatus> {
        let path = trust.admission_path()?;
        let setup = RouteSetup::new(path, RouteDirection::Bidirectional, 8, max_payload_len)?;
        if usize::try_from(max_payload_len).unwrap_or(usize::MAX) >= SLOT_LEN {
            return Err(UCode::ResourceExhausted.into());
        }
        let mut state = lock_state(&self.state)?;
        let index = u32::try_from(state.routes.len()).map_err(|_| UCode::ResourceExhausted)?;
        let origin = state.origin;
        state.routes.push(Some(setup));
        Ok(RouteHandle::new(origin, index, 0))
    }

    fn free_slots(&self) -> Result<usize, UStatus> {
        Ok(lock_state(&self.state)?.free_slots())
    }

    fn verify_free_slots_wiped(&self) -> Result<bool, UStatus> {
        Ok(lock_state(&self.state)?.verify_free_slots_wiped())
    }

    fn wake_all(&self) {
        if let Ok(mut state) = lock_state(&self.state) {
            let wakers = state.take_wakers();
            drop(state);
            for waker in wakers {
                waker.wake();
            }
        }
    }

    fn encode_header(&self, attrs: &UAttributes) -> Result<Vec<u8>, UStatus> {
        let mut scratch = [0u8; 256];
        let wrapped = Some(attrs.clone());
        let len = encode_framed(&self.wire, &NoEnvelope, &wrapped, &mut scratch)?;
        Ok(scratch.get(..len).ok_or(UCode::Internal)?.to_vec())
    }

    fn try_reserve_inner(&self, request: &LoanRequest<'_>) -> Result<Option<LoanToken>, UStatus> {
        let encoded_header = self.encode_header(request.attributes())?;
        let mut state = lock_state(&self.state)?;
        let setup = state.setup(request.route())?;
        if let Some(len) = request.payload_len()
            && u32::try_from(len).unwrap_or(u32::MAX) > setup.max_payload_len()
        {
            return Err(UCode::OutOfRange.into());
        }
        if state.free_slots() == 0 {
            return Ok(None);
        }
        let generation = state.next_slot_tag;
        state.next_slot_tag = state.next_slot_tag.saturating_add(1);
        let token = LoanToken::try_issue(0, generation)?;
        let payload = request.payload_len().map(|len| vec![0u8; len]);
        state.tx_held.insert(
            token.key(),
            PendingTx {
                route: request.route(),
                setup,
                encoded_header,
                payload,
            },
        );
        Ok(Some(token))
    }

    fn commit_slot_now(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError> {
        let mut state = lock_state(&self.state).map_err(CommitError::not_exposed)?;
        let Some(pending) = state.tx_held.remove(&token.key()) else {
            return Err(CommitError::not_exposed(unknown()));
        };
        if state.setup(pending.route).is_err() {
            drop(state);
            self.wake_all();
            return Err(CommitError::not_exposed(UStatus::from(UCode::NotFound)));
        }
        let body =
            match (&pending.payload, written) {
                (Some(buf), Some(n)) => Some(buf.get(..n).ok_or_else(|| {
                    CommitError::not_exposed(UStatus::from(UCode::InvalidArgument))
                })?),
                (None, None) => None,
                _ => {
                    return Err(CommitError::not_exposed(UStatus::from(
                        UCode::InvalidArgument,
                    )));
                }
            };
        let hdr_len = pending.encoded_header.len();
        let body_len = body.map(<[u8]>::len);

        // Publish through physical `SpscSlotPool::try_split` + `SlotWrite: TxBacking` -> `TxEnvelope`.
        let (mut tx, _rx) = state
            .pool
            .try_split()
            .map_err(|c| CommitError::not_exposed(UStatus::from(c.code())))?;
        let slot = tx
            .try_claim()
            .map_err(|c| CommitError::not_exposed(UStatus::from(c.code())))?;
        let mut env = slot
            .envelope(&pending.setup, hdr_len, body_len)
            .map_err(|c| CommitError::not_exposed(UStatus::from(c.code())))?;
        env.write_metadata(&pending.encoded_header)
            .map_err(|c| CommitError::not_exposed(UStatus::from(c.code())))?;
        if let Some(bytes) = body {
            env.fill_payload_writer(|w| w.put_slice(bytes))
                .map_err(|c| CommitError::not_exposed(UStatus::from(c.code())))?;
        }
        let payload_offset = env.layout().payload_offset();
        env.commit_no_prefix().map_err(|e| {
            let exposure = match e.exposure() {
                up_binding_core::Exposure::NotExposed => up_rust::Exposure::NotExposed,
                up_binding_core::Exposure::Uncertain => up_rust::Exposure::Uncertain,
            };
            match CommitError::try_new(UStatus::from(e.status()), exposure) {
                Ok(err) => err,
                Err(_) => match CommitError::try_new(UStatus::from(UCode::Internal), exposure) {
                    Ok(err) => err,
                    Err(_) => CommitError::not_exposed(UStatus::from(UCode::Internal)),
                },
            }
        })?;
        drop((tx, _rx));

        state
            .queued_routes
            .push_back((pending.route, hdr_len, payload_offset, body_len));
        let wakers = state.take_wakers();
        drop(state);
        for waker in wakers {
            waker.wake();
        }
        Ok(CommitReceipt::Ready)
    }

    fn service(&self) -> Result<u32, UStatus> {
        let mut state = lock_state(&self.state)?;
        let pending = std::mem::take(&mut state.deferred_returns);
        let mut reclaimed = 0u32;
        for token in pending {
            if state.rx_held.remove(&token.key()).is_some() {
                reclaimed = reclaimed.saturating_add(1);
            }
        }
        let wakers = state.take_wakers();
        drop(state);
        for waker in wakers {
            waker.wake();
        }
        Ok(reclaimed)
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
    pending: Option<PendingTx>,
}

impl<const SLOTS: usize> Drop for PutBack<'_, SLOTS> {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take()
            && let Ok(mut state) = lock_state(&self.transport.state)
        {
            state.tx_held.insert(self.key, pending);
        }
    }
}

impl<const SLOTS: usize> LoanPort for ShmTransport<SLOTS> {
    fn fill_slot(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused> {
        let pending = lock_state(&self.state)
            .map_err(FillRefused::Status)?
            .tx_held
            .remove(&token.key())
            .ok_or_else(|| FillRefused::Status(unknown()))?;
        let mut guard = PutBack {
            transport: self,
            key: token.key(),
            pending: Some(pending),
        };
        if let Some(pending) = &mut guard.pending
            && let Some(buf) = &mut pending.payload
        {
            fill(buf);
        }
        Ok(())
    }

    fn commit_slot(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'_>, CommitError> {
        self.commit_slot_now(token, written)
    }

    fn commit_slot_owned(
        self: Arc<Self>,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError> {
        self.commit_slot_now(token, written)
    }

    fn abort_slot(&self, token: LoanToken) {
        if let Ok(mut state) = lock_state(&self.state) {
            if let Some(mut pending) = state.tx_held.remove(&token.key())
                && let Some(buf) = &mut pending.payload
            {
                let _wipe = ZeroizeOnDrop::new(buf.as_mut_slice());
            }
            let wakers = state.take_wakers();
            drop(state);
            for waker in wakers {
                waker.wake();
            }
        }
    }

    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        let payload = lock_state(&self.state)?
            .rx_held
            .get(&token.key())
            .ok_or_else(unknown)?
            .payload
            .clone();
        visit(payload.as_deref());
        Ok(())
    }

    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused> {
        let mut state = match lock_state(&self.state) {
            Ok(s) => s,
            Err(status) => {
                return Err(TokenRefused {
                    status,
                    token: Some(token),
                });
            }
        };
        let Some(mut frame) = state.rx_held.remove(&token.key()) else {
            return Err(TokenRefused {
                status: unknown(),
                token: None,
            });
        };
        if let Some(buf) = &mut frame.payload {
            let _wipe = ZeroizeOnDrop::new(buf.as_mut_slice());
        }
        let wakers = state.take_wakers();
        drop(state);
        for waker in wakers {
            waker.wake();
        }
        Ok(())
    }

    fn defer_return_slot(&self, token: LoanToken) {
        if let Ok(mut state) = lock_state(&self.state) {
            state.deferred_returns.push(token);
        }
    }
}

impl<const SLOTS: usize> UZeroCopyByteTransport for ShmTransport<SLOTS> {
    fn domain(&self) -> ZeroCopyDomain {
        self.domain
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        let token = self
            .try_reserve_inner(&request)?
            .ok_or(UCode::ResourceExhausted)?;
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move {
            let token = poll_fn(|cx| match self.try_reserve_inner(&request) {
                Ok(Some(token)) => Poll::Ready(Ok(token)),
                Ok(None) => {
                    if let Ok(mut state) = lock_state(&self.state) {
                        state.wakers.push(cx.waker().clone());
                    }
                    Poll::Pending
                }
                Err(status) => Poll::Ready(Err(status)),
            })
            .await?;
            Ok(spi::write_loan(self, token, &request))
        })
    }

    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            let (token, attributes, payload_len) = poll_fn(|cx| {
                let mut state = match lock_state(&self.state) {
                    Ok(s) => s,
                    Err(status) => return Poll::Ready(Err(status)),
                };
                if let Err(err) = state.setup(route) {
                    return Poll::Ready(Err(err.into()));
                }
                loop {
                    let Some(&(head_route, hdr_len, payload_offset, body_len)) =
                        state.queued_routes.front()
                    else {
                        state.wakers.push(cx.waker().clone());
                        return Poll::Pending;
                    };
                    if head_route != route {
                        state.wakers.push(cx.waker().clone());
                        return Poll::Pending;
                    }
                    state.queued_routes.pop_front();
                    let (_tx, mut rx) = match state.pool.try_split() {
                        Ok(pair) => pair,
                        Err(c) => return Poll::Ready(Err(UStatus::from(c.code()))),
                    };
                    let Some(read) = rx.try_receive() else {
                        return Poll::Ready(Err(UStatus::from(UCode::Internal)));
                    };
                    let pin = match read.pin() {
                        Ok(p) => p,
                        Err(c) => return Poll::Ready(Err(UStatus::from(c.code()))),
                    };
                    let raw = pin.payload().unwrap_or(&[]);
                    let Some(hdr_bytes) = raw.get(..hdr_len) else {
                        drop(pin);
                        continue;
                    };
                    let mut decoded_attrs: Option<UAttributes> = None;
                    if decode_framed(&self.wire, &NoEnvelope, hdr_bytes, &mut decoded_attrs)
                        .is_err()
                    {
                        // Corrupt header: drop `pin` (volatile-zeroes slot) and keep draining.
                        drop(pin);
                        continue;
                    }
                    let Some(attrs) = decoded_attrs else {
                        drop(pin);
                        continue;
                    };
                    let payload = match body_len {
                        Some(len) => {
                            let end = payload_offset.saturating_add(len);
                            raw.get(payload_offset..end).map(<[u8]>::to_vec)
                        }
                        None => None,
                    };
                    // Dropping `pin` volatile-zeroes the physical slot and returns it to `free_ring`.
                    drop(pin);
                    drop((_tx, rx));

                    let generation = state.next_slot_tag;
                    state.next_slot_tag = state.next_slot_tag.saturating_add(1);
                    let token = match LoanToken::try_issue(0, generation) {
                        Ok(t) => t,
                        Err(status) => return Poll::Ready(Err(status)),
                    };
                    let payload_len = payload.as_ref().map(Vec::len);
                    state.rx_held.insert(token.key(), ReceivedFrame { payload });
                    return Poll::Ready(Ok((token, attrs, payload_len)));
                }
            })
            .await?;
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
fn shared_memory_spsc_pool_transport_and_cross_domain_forward() -> TestResult {
    let transport = Arc::new(ShmTransport::<2>::try_new(
        TransportId(6),
        60,
        Arc::new(TestCodec),
    )?);
    let hdr = header(1, true)?;

    let hostile = transport.prepare_route(WriterTrust::Unrestricted, 128);
    assert_eq!(code(hostile), Some(UCode::FailedPrecondition));
    let route = transport.prepare_route(WriterTrust::TrustedSealed, 128)?;

    let handle = TransportHandle::new(TransportId(6)).with_zero_copy(transport.clone())?;
    let port = handle.zero_copy().ok_or("registered above")?;
    for payload in [&b""[..], b"speed=65"] {
        publish(port.as_ref(), route, &hdr, payload)?;
        let loan = block_on(port.receive_loan(route))?;
        assert_eq!(loan.attributes(), &hdr);
        assert!(loan.with_payload(|seen| seen == Some(payload))?);
        loan.return_loan().map_err(|refused| refused.abandon())?;
        assert_eq!(transport.free_slots()?, 2);
        assert!(transport.verify_free_slots_wiped()?);
    }

    // Cross-domain forward between two independent SpscSlotPool-backed ShmTransport instances.
    let peer = Arc::new(ShmTransport::<2>::try_new(
        TransportId(7),
        61,
        Arc::new(TestCodec),
    )?);
    let peer_route = peer.prepare_route(WriterTrust::TrustedSealed, 128)?;
    publish(port.as_ref(), route, &hdr, b"crossing")?;
    let loan = block_on(port.receive_loan(route))?;
    let path = block_on(forward_loan(loan, peer.as_ref(), peer_route)).map_err(|r| r.abandon())?;
    assert_eq!(path, ForwardPath::Copied);
    let received = block_on(peer.receive_loan(peer_route))?;
    assert_eq!(received.attributes(), &hdr);
    assert!(received.with_payload(|seen| seen == Some(b"crossing"))?);
    received.return_loan().map_err(|r| r.abandon())?;

    // Failed write leaves zero residue and full slot pool capacity.
    let request = LoanRequest::new(route, &hdr, Some(4))?;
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
    assert_eq!(transport.service()?, 0);
    assert_eq!(transport.free_slots()?, 2);
    assert!(transport.verify_free_slots_wiped()?);
    Ok(())
}

#[test]
fn corrupt_headers_are_dropped_and_wiped_before_next_valid_frame() -> TestResult {
    struct FailFirstNDecode(Mutex<usize>);
    impl WireEncoder<UAttributes> for FailFirstNDecode {
        fn encode(&self, h: &UAttributes, out: &mut Vec<u8>) -> Result<(), UStatus> {
            TestCodec.encode(h, out)
        }
    }
    impl WireDecoder<UAttributes> for FailFirstNDecode {
        fn decode(&self, bytes: &[u8]) -> Result<UAttributes, UStatus> {
            let mut left = lock_state(&self.0)?;
            if let Some(next) = left.checked_sub(1) {
                *left = next;
                return Err(UStatus::fail(UCode::DataLoss, "corrupt peer header"));
            }
            TestCodec.decode(bytes)
        }
    }

    let transport = ShmTransport::<8>::try_new(
        TransportId(61),
        61,
        Arc::new(FailFirstNDecode(Mutex::new(4))),
    )?;
    let hdr = header(1, true)?;
    let route = transport.prepare_route(WriterTrust::TrustedSealed, 32)?;

    for i in 0u8..5 {
        let payload = [b'A'.saturating_add(i); 4];
        publish(&transport, route, &hdr, &payload)?;
    }

    let loan = block_on(transport.receive_loan(route))?;
    assert_eq!(
        loan.with_payload(|p| p.map(<[u8]>::to_vec))?,
        Some(b"EEEE".to_vec())
    );
    loan.return_loan().map_err(|r| r.abandon())?;
    assert_eq!(transport.free_slots()?, 8);
    assert!(transport.verify_free_slots_wiped()?);
    Ok(())
}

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
    let route = transport.prepare_route(WriterTrust::TrustedSealed, 32)?;
    assert_eq!(transport.free_slots()?, 2);

    let req = LoanRequest::new(route, &hdr, Some(4))?;
    let mut fut = transport.reserve_loan(req);
    match poll_once(fut.as_mut()) {
        Poll::Ready(Err(status)) => {
            assert_eq!(status.canonical_code(), Some(UCode::ResourceExhausted));
        }
        other => return Err(format!("expected immediate ResourceExhausted, got {other:?}").into()),
    }
    drop(fut);
    assert_eq!(transport.free_slots()?, 2);
    Ok(())
}

#[test]
fn cancelled_waiters_and_unwinding_codec_leave_zero_residue() -> TestResult {
    #[derive(Default)]
    struct Tracked(AtomicUsize);
    impl Wake for Tracked {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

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
    let route = transport.prepare_route(WriterTrust::TrustedSealed, 32)?;

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        if let Ok(req) = LoanRequest::new(route, &hdr, Some(8)) {
            let _ = block_on(transport.reserve_loan(req));
        }
    }));
    assert!(unwound.is_err());
    assert_eq!(transport.free_slots()?, 2);
    assert!(transport.verify_free_slots_wiped()?);

    codec.should_panic.store(false, Ordering::SeqCst);
    let held1 = block_on(transport.reserve_loan(LoanRequest::new(route, &hdr, Some(4))?))?;
    let held2 = block_on(transport.reserve_loan(LoanRequest::new(route, &hdr, Some(4))?))?;

    let arc = Arc::new(Tracked::default());
    let waker = Waker::from(arc.clone());
    let mut pending_res = transport.reserve_loan(LoanRequest::new(route, &hdr, Some(4))?);
    assert!(
        pending_res
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    drop(pending_res);
    held1.abort();
    held2.abort();
    assert!(arc.0.load(Ordering::Relaxed) >= 1);
    assert_eq!(transport.free_slots()?, 2);
    assert!(transport.verify_free_slots_wiped()?);
    Ok(())
}

#[test]
fn seqlock_zeroize_explicit_profiles_and_auth_token_interoperate() -> TestResult {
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

    let mut secret_tok = TokenBuf::<32>::from_bytes(b"shm-session-secret")?;
    {
        let guard = ZeroizeOnDrop::new(&mut secret_tok);
        assert_eq!(guard.expose_secret(), b"shm-session-secret");
    }
    assert!(secret_tok.is_empty());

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

    // Confirm ResultCustodyExt bridges cleanly into UStatusCode / RefusalCode.
    let refused = Err::<(), _>(up_binding_core::CustodyRefused::from_refusal(
        up_core::RefusalCode::UNAVAILABLE,
        123u32,
    ));
    assert_eq!(
        refused.abandon_err(),
        Err(up_core::RefusalCode::UNAVAILABLE)
    );
    let _ = AdmissionPath::DirectTrustedSealed;
    Ok(())
}
