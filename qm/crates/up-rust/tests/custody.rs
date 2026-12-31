// SPDX-License-Identifier: Apache-2.0
//! Custody of loans, reservations, tokens, route identity, backing budgets, local authority,
//! pool bounds, and faulty transports.

// A wrong count or index should stop the test.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod downstream;
mod support;

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex};

use downstream::{RAW, Recorder, TestResult, block_on, code, header, id, lock, message, topic};
use up_rust::transport::spi::{
    self, FillRefused, LoanPort, LoanToken, ReservationPort, ReservationTicket, TokenRefused,
};
use up_rust::{
    AdmissionPath, AuthToken, BoxFuture, CommitError, Exposure, FillCause, ForwardPath,
    InMemoryTransport, LoanRequest, LocalAuthority, MessageFilter, MessageFilterError, OwnedBudget,
    OwnedFrame, OwnedRouteConfig, ReadLoan, RouteDirection, RouteHandle, RouteSetup, TransportId,
    TransportIdentity, TransportOrigin, UAttributes, UCode, UMessage, UOwnedTransport, UStatus,
    UTransport, UUID, UUri, UZeroCopyByteTransport, WriteLoan, ZeroCopyDomain, ZeroCopyPool,
    forward_loan, forward_loan_into,
};

fn setup(align: u32, max_payload_len: u32) -> Result<RouteSetup, UStatus> {
    let path = AdmissionPath::DirectTrustedSealed;
    let both = RouteDirection::Bidirectional;
    Ok(RouteSetup::new(path, both, align, max_payload_len)?)
}

/// One transport with a pool of `slots`, and a route on it.
fn bus(slots: usize) -> Result<(InMemoryTransport, RouteHandle), UStatus> {
    let bus =
        InMemoryTransport::try_with_pool(TransportId(1), 4, ZeroCopyPool::try_new(slots, 64)?)?;
    let route = bus.prepare_loan_route(setup(8, 64)?)?;
    Ok((bus, route))
}

fn publish(
    bus: &dyn UZeroCopyByteTransport,
    route: RouteHandle,
    payload: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
    let header = header(1, true)?;
    let request = LoanRequest::new(route, &header, Some(payload.len()))?;
    let filled = block_on(bus.reserve_loan(request))?.write_all(payload);
    Ok(block_on(
        filled.map_err(|refused| refused.abandon())?.commit()?,
    )?)
}

fn owned_route(
    sender: u32,
    receiver: u32,
    max_payload: u32,
) -> Result<OwnedRouteConfig, Box<dyn std::error::Error>> {
    let budget = OwnedBudget::new()
        .with_sender_limit(sender)
        .with_receiver_limit(receiver)
        .with_return_limit(receiver)
        .with_work_limit(1)
        .with_max_payload_bytes(max_payload);
    Ok(OwnedRouteConfig::new(
        RouteDirection::Bidirectional,
        &topic()?,
        None,
        budget,
    )?)
}

fn payload_of(loan: &ReadLoan<'_>) -> Result<Option<Vec<u8>>, UStatus> {
    loan.with_payload(|payload| payload.map(<[u8]>::to_vec))
}

// --- Loans -----------------------------------------------------------------

#[test]
fn a_panicking_fill_publishes_nothing_and_frees_the_slot() -> TestResult {
    let (bus, route) = bus(1)?;
    let header = header(1, true)?;
    let request = || LoanRequest::new(route, &header, Some(8));
    let loan = block_on(bus.reserve_loan(request()?))?;
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _ = loan.fill::<Infallible>(|slot| {
            slot.fill(0xEE);
            resume_unwind(Box::new("writer defect"))
        });
    }));
    assert!(unwound.is_err());
    assert_eq!(bus.pool().free_slots(), 1);
    assert_eq!(
        code(block_on(bus.receive_loan(route))),
        Some(UCode::Unavailable)
    );

    // A closure may call back into the transport, and the next writer sees zeros.
    let filled = block_on(bus.reserve_loan(request()?))?.fill(|slot| {
        assert_eq!(slot, [0; 8]);
        let second = block_on(bus.reserve_loan(request()?));
        assert_eq!(code(second), Some(UCode::ResourceExhausted));
        slot.copy_from_slice(b"complete");
        Ok::<_, Box<dyn std::error::Error>>(8)
    });
    block_on(filled.map_err(|refused| refused.to_string())?.commit()?)?;
    let loan = block_on(bus.receive_loan(route))?;
    assert_eq!(payload_of(&loan)?, Some(b"complete".to_vec()));
    Ok(())
}

#[test]
fn no_byte_of_an_earlier_frame_is_visible() -> TestResult {
    let (bus, route) = bus(1)?;
    let header = header(1, true)?;
    for published in [true, false] {
        let request = LoanRequest::new(route, &header, Some(64))?;
        let filled = block_on(bus.reserve_loan(request))?.write_all(&[0xA5; 64]);
        let filled = filled.map_err(|refused| refused.abandon())?;
        if published {
            block_on(filled.commit()?)?;
            drop(block_on(bus.receive_loan(route))?);
        } else {
            filled.abort();
        }
        let request = LoanRequest::new(route, &header, Some(64))?;
        let filled = block_on(bus.reserve_loan(request))?.fill(|slot| {
            assert_eq!(slot, [0; 64]);
            slot[..5].copy_from_slice(b"12345");
            Ok::<_, Infallible>(3)
        });
        let filled = filled.map_err(|refused| refused.abandon())?;
        assert_eq!(filled.payload_len(), Some(3));
        block_on(filled.commit()?)?;
        let loan = block_on(bus.receive_loan(route))?;
        assert_eq!(payload_of(&loan)?, Some(b"123".to_vec()));
    }
    Ok(())
}

#[test]
fn nested_and_concurrent_reads_see_the_whole_payload() -> TestResult {
    let iters = 128;
    let (bus, route) = bus(1)?;
    let payload: Vec<u8> = (0..64).collect();
    publish(&bus, route, &payload)?;
    let loan = Mutex::new(block_on(bus.receive_loan(route))?);
    let seen_wrong = Mutex::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..iters {
                    let guard = lock(&loan);
                    let whole = guard.with_payload(|outer| {
                        let inner = guard.with_payload(|inner| inner == Some(&payload[..]));
                        outer == Some(&payload[..]) && inner == Ok(true)
                    });
                    drop(guard);
                    if whole != Ok(true) {
                        *lock(&seen_wrong) += 1;
                    }
                }
            });
        }
    });
    assert_eq!(*lock(&seen_wrong), 0);
    let loan = loan.into_inner().unwrap_or_else(|e| e.into_inner());
    loan.return_loan().map_err(|refused| refused.abandon())?;
    assert_eq!(bus.pool().free_slots(), 1);
    Ok(())
}

#[test]
fn slots_have_the_alignment_of_their_route() -> TestResult {
    let bus = InMemoryTransport::try_with_pool(TransportId(1), 4, ZeroCopyPool::try_new(2, 100)?)?;
    let header = header(1, true)?;
    for align in [1, 8, 64, 4096] {
        let route = bus.prepare_loan_route(setup(align, 100)?)?;
        let _other = block_on(bus.reserve_loan(LoanRequest::new(route, &header, Some(1))?))?;
        let loan = block_on(bus.reserve_loan(LoanRequest::new(route, &header, Some(100))?))?;
        let filled = loan.fill(|slot| {
            assert_eq!(slot.as_ptr().align_offset(align as usize), 0);
            Ok::<_, Infallible>(slot.len())
        });
        block_on(filled.map_err(|refused| refused.abandon())?.commit()?)?;
        let loan = block_on(bus.receive_loan(route))?;
        assert_eq!(payload_of(&loan)?, Some(vec![0; 100]));
    }
    Ok(())
}

#[test]
fn a_loan_is_adopted_only_where_it_fits() -> TestResult {
    let shared = ZeroCopyPool::try_new(2, 64)?;
    let a = InMemoryTransport::try_with_pool(TransportId(1), 4, shared.clone())?;
    let b = InMemoryTransport::try_with_pool(TransportId(2), 4, shared.clone())?;
    let (at_a, short, wide) = (
        a.prepare_loan_route(setup(1, 64)?)?,
        b.prepare_loan_route(setup(1, 4)?)?,
        b.prepare_loan_route(setup(1, 64)?)?,
    );
    publish(&a, at_a, b"eight b.")?;
    let loan = block_on(a.receive_loan(at_a))?;
    let refused = loan.try_adopt(&b, short).err().ok_or("too long")?;
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::FailedPrecondition)
    );
    let refused = refused
        .into_loan()
        .ok_or("lost custody")?
        .try_adopt(&b, at_a);
    let refused = refused.err().ok_or("`b` does not know the route")?;
    assert_eq!(refused.status().canonical_code(), Some(UCode::NotFound));
    let elsewhere = InMemoryTransport::try_new(TransportId(3))?;
    let far = elsewhere.prepare_loan_route(setup(1, 64)?)?;
    let refused = refused
        .into_loan()
        .ok_or("lost custody")?
        .try_adopt(&elsewhere, far);
    let refused = refused.err().ok_or("another domain")?;
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::FailedPrecondition)
    );

    let loan = refused.into_loan().ok_or("lost custody")?;
    assert_eq!(payload_of(&loan)?, Some(b"eight b.".to_vec()));
    loan.try_adopt(&b, wide)
        .map_err(|refused| refused.abandon())?;
    assert_eq!(shared.free_slots(), 1);
    drop(b);
    assert_eq!(shared.free_slots(), 2);
    Ok(())
}

// --- Tokens ----------------------------------------------------------------

#[test]
fn invented_tokens_match_nothing() -> TestResult {
    let (bus, route) = bus(1)?;
    let header = header(1, true)?;
    let request = LoanRequest::new(route, &header, Some(2))?;
    let live = block_on(bus.reserve_loan(request.clone()))?;
    let refused = Some(UCode::FailedPrecondition);
    for generation in 0..3 {
        let forge = || LoanToken::try_issue(0, generation);
        let commit = bus.commit_slot(forge()?, Some(2)).err().ok_or("forged")?;
        assert_eq!(commit.status().canonical_code(), refused);
        bus.abort_slot(forge()?);
        let returned = bus.return_slot(forge()?).err().ok_or("forged")?;
        assert_eq!(returned.status.canonical_code(), refused);
        let forged = spi::write_loan(&bus, forge()?, &request);
        let fill = forged.write_all(b"no").err().ok_or("forged")?;
        assert_eq!(fill.abandon().into_status().canonical_code(), refused);
    }
    let filled = live.write_all(b"ok").map_err(|r| r.abandon())?;
    block_on(filled.commit()?)?;
    let read = block_on(bus.receive_loan(route))?;
    let forged = spi::read_loan(&bus, LoanToken::try_issue(0, 0)?, header.clone(), Some(2))?;
    assert_eq!(code(payload_of(&forged)), refused);
    assert!(forged.return_loan().is_err());
    assert_eq!(payload_of(&read)?, Some(b"ok".to_vec()));
    drop(read);
    assert_eq!(bus.pool().free_slots(), 1);

    let (other, _) = self::bus(1)?;
    assert_eq!(
        code(block_on(other.reserve_loan(request))),
        Some(UCode::NotFound)
    );
    let guessed = RouteHandle::new(TransportOrigin(1), 0, 0);
    assert_eq!(
        code(block_on(bus.receive_loan(guessed))),
        Some(UCode::NotFound)
    );
    Ok(())
}

#[test]
fn invented_tickets_match_nothing_and_precede_clock_faults() -> TestResult {
    let clock = downstream::Clock::at(id(1).timestamp_ms());
    let bus = InMemoryTransport::try_new_with_clock(TransportId(1), clock.clone())?;
    for now in [Some(id(1).timestamp_ms() + 51), None] {
        clock.set(now);
        let msg = UMessage::from_parts(header(1, false)?.with_ttl(50), None)?;
        let before = bus.metrics();
        let err = bus
            .commit_reserved(ReservationTicket::try_issue(None)?, msg.into())
            .err()
            .ok_or("accepted unknown reservation")?;
        assert_eq!(
            err.status().canonical_code(),
            Some(UCode::FailedPrecondition)
        );
        assert_eq!(err.frame().id(), id(1));
        assert_eq!(bus.metrics(), before);
    }
    clock.set(Some(id(1).timestamp_ms()));
    let route = bus.prepare_owned_route(owned_route(1, 1, 4)?)?;
    let live = block_on(bus.reserve_owned(route, Some(4)))?;
    let frame = OwnedFrame::from(message(1, Some(b"live"))?);
    let refused = bus
        .commit_reserved(ReservationTicket::try_issue(Some(4))?, frame)
        .err()
        .ok_or("forged")?;
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::FailedPrecondition)
    );
    bus.abort_reserved(ReservationTicket::try_issue(Some(4))?);
    assert_eq!(
        (bus.outstanding_reservations(), bus.queued_frames()),
        (1, 0)
    );

    let elsewhere = UAttributes::publish(id(2), "//vehicle-1/10AB/1/1/9000".parse()?)?;
    drop(live);
    let stray = block_on(bus.reserve_owned(route, None))?
        .commit(OwnedFrame::from(UMessage::from_parts(elsewhere, None)?))
        .err()
        .ok_or("another topic")?;
    assert_eq!(
        stray.status().canonical_code(),
        Some(UCode::InvalidArgument)
    );

    let receipt = block_on(bus.reserve_owned(route, Some(4)))?
        .commit(refused.into_parts().1)
        .map_err(|e| e.abandon())?;
    assert!(
        matches!(receipt, up_rust::CommitReceipt::Ready)
            && receipt.is_committed()
            && receipt.exposure().is_none()
    );
    block_on(receipt)?;
    assert_eq!(block_on(bus.receive_owned(route))?.id(), id(1));
    Ok(())
}

// --- Transports that misbehave and deferred return debt -----------------

#[derive(Clone, Copy, Default, PartialEq)]
enum Fault {
    #[default]
    None,
    /// The first `n` returns are refused.
    RefuseReturns(usize),
    WriteOnce,
    /// The first fill runs, and is refused afterwards.
    RefuseAfterFill,
    Raw,
    RawWrongCount,
    RawLateUnsupported,
    RawSkipped,
    RawTwice,
    RawShort,
    RawOversized,
    WrongSlotLength,
    NoSlot,
    WrongPayload,
    AckLost,
    SpentReturn,
}

type RawFrame = (UAttributes, Option<Vec<u8>>);

struct Faulty {
    fault: Mutex<Fault>,
    domain: ZeroCopyDomain,
    frame: RawFrame,
    slot: Mutex<Vec<u8>>,
    fills: Mutex<usize>,
    raw_calls: Mutex<usize>,
    open: Mutex<usize>,
    capacity: usize,
    deferred_returns: Mutex<Vec<LoanToken>>,
}

const FAULTY_ROUTE: RouteHandle = RouteHandle::new(TransportOrigin(99), 0, 0);

impl Faulty {
    fn try_new(fault: Fault, frame: RawFrame) -> Result<Self, UStatus> {
        Ok(Faulty {
            fault: Mutex::new(fault),
            domain: ZeroCopyDomain::try_issue()?,
            frame,
            slot: Mutex::new(vec![0; 4]),
            fills: Mutex::new(0),
            raw_calls: Mutex::new(0),
            open: Mutex::new(0),
            capacity: 1,
            deferred_returns: Mutex::new(Vec::with_capacity(4)),
        })
    }

    fn fault(&self) -> Fault {
        *lock(&self.fault)
    }

    fn open(&self) -> usize {
        *lock(&self.open)
    }

    fn deferred_len(&self) -> usize {
        lock(&self.deferred_returns).len()
    }

    /// Retries deferred returns up to `work_limit`, reclaiming each once `return_slot` succeeds.
    fn service_returns(&self, work_limit: usize) -> usize {
        let mut reclaimed = 0usize;
        let mut remaining = Vec::new();
        let batch = std::mem::take(&mut *lock(&self.deferred_returns));
        for token in batch {
            if reclaimed >= work_limit {
                remaining.push(token);
                continue;
            }
            match self.return_slot(token) {
                Ok(()) => reclaimed += 1,
                Err(TokenRefused { token, .. }) => remaining.extend(token),
            }
        }
        lock(&self.deferred_returns).extend(remaining);
        reclaimed
    }

    fn write_loan(&self) -> Result<WriteLoan<'_>, Box<dyn std::error::Error>> {
        let header = header(1, true)?;
        let request = LoanRequest::new(FAULTY_ROUTE, &header, Some(4))?;
        Ok(block_on(self.reserve_loan(request))?)
    }

    fn commit_slot_now(
        &self,
        _: LoanToken,
        _: Option<usize>,
    ) -> Result<up_rust::CommitReceipt<'static>, CommitError> {
        *lock(&self.open) -= 1;
        match self.fault() {
            Fault::AckLost => Err(CommitError::try_new(
                UStatus::fail(UCode::Unknown, "acknowledgement lost"),
                Exposure::Uncertain,
            )
            .unwrap_or_else(CommitError::not_exposed)),
            _ => Ok(up_rust::CommitReceipt::Ready),
        }
    }
}

impl TransportIdentity for Faulty {
    fn transport_id(&self) -> TransportId {
        TransportId(99)
    }
}

impl LoanPort for Faulty {
    fn fill_slot(&self, _: &LoanToken, fill: &mut dyn FnMut(&mut [u8])) -> Result<(), FillRefused> {
        *lock(&self.fills) += 1;
        match self.fault() {
            Fault::WriteOnce if *lock(&self.fills) > 1 => return Err(FillRefused::WriteOnce),
            Fault::RefuseAfterFill if *lock(&self.fills) == 1 => {
                fill(&mut lock(&self.slot));
                let status = UStatus::fail(UCode::Unavailable, "gone");
                return Err(FillRefused::Status(status));
            }
            Fault::WrongSlotLength => fill(&mut [0; 9]),
            Fault::NoSlot => {}
            _ => fill(&mut lock(&self.slot)),
        }
        Ok(())
    }

    fn fill_slot_uninit(
        &self,
        _: &LoanToken,
        fill: &mut dyn FnMut(&mut dyn up_rust::transport::spi::ByteSink) -> bool,
    ) -> Result<usize, FillRefused> {
        let fault = self.fault();
        let unsupported = FillRefused::Status(UCode::Unimplemented.into());
        if !matches!(
            fault,
            Fault::Raw
                | Fault::RawWrongCount
                | Fault::RawLateUnsupported
                | Fault::RawSkipped
                | Fault::RawTwice
                | Fault::RawShort
                | Fault::RawOversized
        ) {
            return Err(unsupported);
        }
        *lock(&self.raw_calls) += 1;
        let mut slot = [std::mem::MaybeUninit::uninit(); 4];
        match fault {
            Fault::RawSkipped => return Ok(0),
            Fault::RawOversized => {
                struct Oversized(usize);
                impl spi::ByteSink for Oversized {
                    fn filled_len(&self) -> usize {
                        self.0
                    }
                    fn remaining(&self) -> usize {
                        4usize.saturating_sub(self.0)
                    }
                    fn overrun(&self) -> Option<usize> {
                        None
                    }
                    fn put_slice(&mut self, b: &[u8]) -> Result<(), UStatus> {
                        self.put_zeros(b.len())
                    }
                    fn put_zeros(&mut self, n: usize) -> Result<(), UStatus> {
                        self.0 += n;
                        Ok(())
                    }
                }
                let mut sink = Oversized(0);
                assert!(!fill(&mut sink));
                return Ok(sink.0);
            }
            Fault::RawShort => {
                let _ = up_rust::UninitWriteCursor::initialize(&mut slot[..3], &mut |c| fill(c));
                return Ok(3);
            }
            _ => {}
        }
        let written = up_rust::UninitWriteCursor::initialize(&mut slot, &mut |cursor| fill(cursor))
            .ok_or(FillRefused::WriteOnce)?;
        match fault {
            Fault::RawTwice => {
                let _ = up_rust::UninitWriteCursor::initialize(&mut slot, &mut |c| fill(c));
                Ok(written)
            }
            Fault::RawWrongCount => Ok(written + 1),
            Fault::RawLateUnsupported => Err(unsupported),
            _ => Ok(written),
        }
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

    fn abort_slot(&self, _: LoanToken) {
        *lock(&self.open) -= 1;
    }

    fn read_slot(
        &self,
        _: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        match self.fault() {
            Fault::WrongPayload => visit(None),
            _ => visit(self.frame.1.as_deref()),
        }
        Ok(())
    }

    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused> {
        let mut fault = lock(&self.fault);
        if matches!(*fault, Fault::SpentReturn) {
            *lock(&self.open) -= 1;
            return Err(TokenRefused {
                status: UCode::Unknown.into(),
                token: None,
            });
        }
        if let Fault::RefuseReturns(left @ 1..) = *fault {
            *fault = Fault::RefuseReturns(left - 1);
            let status = UStatus::fail(UCode::Unavailable, "return refused");
            return Err(TokenRefused {
                status,
                token: Some(token),
            });
        }
        *lock(&self.open) -= 1;
        Ok(())
    }

    fn defer_return_slot(&self, token: LoanToken) {
        // Leaves `open` charged until `service_returns` physically completes the return.
        lock(&self.deferred_returns).push(token);
    }
}

impl UZeroCopyByteTransport for Faulty {
    fn domain(&self) -> ZeroCopyDomain {
        self.domain
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        let mut open = lock(&self.open);
        if *open >= self.capacity {
            return Err(UStatus::fail(
                UCode::ResourceExhausted,
                "faulty transport full",
            ));
        }
        let token = LoanToken::try_issue(0, 0)?;
        *open += 1;
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move { self.try_reserve_loan(request) })
    }

    fn receive_loan(&self, _: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            let token = LoanToken::try_issue(0, 0)?;
            *lock(&self.open) += 1;
            let (header, payload) = &self.frame;
            let len = payload.as_ref().map(Vec::len);
            spi::read_loan(self, token, header.clone(), len)
        })
    }
}

fn frame() -> Result<RawFrame, Box<dyn std::error::Error>> {
    Ok((header(1, true)?, Some(b"keep".to_vec())))
}

#[test]
fn refused_final_return_records_serviceable_debt_across_all_terminal_paths() -> TestResult {
    let reclaim = |source: &Faulty, empty_ticks: usize| {
        assert_eq!((source.open(), source.deferred_len()), (1, 1));
        for _ in 0..empty_ticks {
            assert_eq!(source.service_returns(4), 0);
        }
        assert_eq!(source.service_returns(4), 1);
        assert_eq!((source.open(), source.deferred_len()), (0, 0));
    };

    // 1. Explicit return_loan refusal keeps custody for retry; forward_loan returns source first.
    let source = Faulty::try_new(Fault::RefuseReturns(2), frame()?)?;
    let loan = block_on(source.receive_loan(FAULTY_ROUTE))?;
    let refused = loan.return_loan().err().ok_or("refused once")?;
    assert_eq!(refused.status().canonical_code(), Some(UCode::Unavailable));
    let loan = refused.into_loan().ok_or("lost custody")?;
    assert_eq!(
        (payload_of(&loan)?, source.open()),
        (Some(b"keep".to_vec()), 1)
    );
    assert_eq!(
        loan.return_loan()
            .err()
            .ok_or("refused twice")?
            .abandon()
            .canonical_code(),
        Some(UCode::Unavailable)
    );
    assert_eq!((source.open(), source.deferred_len()), (0, 0));

    let source = Faulty::try_new(Fault::RefuseReturns(1), frame()?)?;
    let (dst, route) = bus(1)?;
    let refused = block_on(forward_loan(
        block_on(source.receive_loan(FAULTY_ROUTE))?,
        &dst,
        route,
    ))
    .err()
    .ok_or("source refused")?;
    assert_eq!(
        (refused.exposure(), dst.pool().free_slots()),
        (Exposure::NotExposed, 1)
    );
    let loan = refused.into_loan().ok_or("still held")?;
    assert_eq!(
        (
            block_on(forward_loan(loan, &dst, route)).map_err(|r| r.abandon())?,
            source.open()
        ),
        (ForwardPath::Copied, 0)
    );

    // 2. Direct drop(loan) retains debt until service_returns, then restores full budget.
    let source = Faulty::try_new(Fault::RefuseReturns(1), frame()?)?;
    drop(block_on(source.receive_loan(FAULTY_ROUTE))?);
    reclaim(&source, 0);
    let full = source.write_loan()?;
    let hdr = header(1, true)?;
    assert_eq!(
        code(source.try_reserve_loan(LoanRequest::new(FAULTY_ROUTE, &hdr, Some(4))?)),
        Some(UCode::ResourceExhausted)
    );
    full.abort();
    assert_eq!(source.open(), 0);

    // 3. abandon() with 3 refusals (explicit + drop + 1st service).
    let source = Faulty::try_new(Fault::RefuseReturns(3), frame()?)?;
    let err = block_on(source.receive_loan(FAULTY_ROUTE))?
        .return_loan()
        .err()
        .ok_or("refused 1")?;
    assert_eq!(err.abandon().canonical_code(), Some(UCode::Unavailable));
    reclaim(&source, 1);

    // 4. Malformed ingress via spi::read_loan + unpolled forward_loan.
    let bad = Faulty::try_new(
        Fault::RefuseReturns(1),
        (header(1, false)?, Some(b"x".to_vec())),
    )?;
    assert_eq!(
        code(block_on(bad.receive_loan(FAULTY_ROUTE))),
        Some(UCode::DataLoss)
    );
    reclaim(&bad, 0);

    let source = Faulty::try_new(Fault::RefuseReturns(1), frame()?)?;
    let (target, to) = bus(1)?;
    drop(forward_loan(
        block_on(source.receive_loan(FAULTY_ROUTE))?,
        &target,
        to,
    ));
    assert_eq!(target.pool().free_slots(), 1);
    reclaim(&source, 0);
    Ok(())
}

#[test]
fn reciprocal_saturated_one_slot_pools_never_deadlock_and_forward_loan_into_works() -> TestResult {
    let (a, route_a) = bus(1)?;
    let (b, route_b) = bus(1)?;
    publish(&a, route_a, b"from-a")?;
    publish(&b, route_b, b"from-b")?;

    // Neither direction waits for capacity when both pools are full.
    let loan_a = block_on(a.receive_loan(route_a))?;
    let loan_b = block_on(b.receive_loan(route_b))?;
    let err_ab = block_on(forward_loan(loan_a, &b, route_b))
        .err()
        .ok_or("b is full")?;
    assert_eq!(
        err_ab.status().canonical_code(),
        Some(UCode::ResourceExhausted)
    );
    assert_eq!(err_ab.exposure(), Exposure::NotExposed);
    let loan_a = err_ab.into_loan().ok_or("loan_a preserved")?;

    let err_ba = block_on(forward_loan(loan_b, &a, route_a))
        .err()
        .ok_or("a is full")?;
    assert_eq!(
        err_ba.status().canonical_code(),
        Some(UCode::ResourceExhausted)
    );
    assert_eq!(err_ba.exposure(), Exposure::NotExposed);
    let loan_b = err_ba.into_loan().ok_or("loan_b preserved")?;

    // Release loan_b so pool `b` frees a slot; now `loan_a` forwards via pre-reserved `forward_loan_into`.
    loan_b.return_loan().map_err(|r| r.abandon())?;
    assert_eq!(b.pool().free_slots(), 1);
    let req = LoanRequest::new(route_b, loan_a.attributes(), loan_a.payload_len())?;
    let slot_b = block_on(b.reserve_loan(req))?;
    let path = block_on(forward_loan_into(loan_a, slot_b)).map_err(|r| r.abandon())?;
    assert_eq!(path, ForwardPath::Copied);
    assert_eq!(a.pool().free_slots(), 1);
    let rx = block_on(b.receive_loan(route_b))?;
    assert_eq!(payload_of(&rx)?, Some(b"from-a".to_vec()));
    rx.return_loan().map_err(|r| r.abandon())?;
    assert_eq!(b.pool().free_slots(), 1);
    Ok(())
}

#[test]
fn owned_and_loan_route_handles_are_disjoint_in_both_orders() -> TestResult {
    let owned_cfg = owned_route(2, 2, 16)?;
    let loan_cfg = setup(8, 16)?;
    let hdr = header(1, true)?;

    for owned_first in [true, false] {
        let bus =
            InMemoryTransport::try_with_pool(TransportId(11), 4, ZeroCopyPool::try_new(2, 32)?)?;
        let (owned, loan) = if owned_first {
            (
                bus.prepare_owned_route(owned_cfg.clone())?,
                bus.prepare_loan_route(loan_cfg)?,
            )
        } else {
            let loan = bus.prepare_loan_route(loan_cfg)?;
            (bus.prepare_owned_route(owned_cfg.clone())?, loan)
        };
        assert_ne!(owned, loan);
        assert_eq!(
            code(block_on(bus.reserve_owned(loan, Some(4)))),
            Some(UCode::NotFound)
        );
        assert_eq!(
            code(block_on(bus.receive_owned(loan))),
            Some(UCode::NotFound)
        );
        let bad_req = LoanRequest::new(owned, &hdr, Some(4))?;
        assert_eq!(
            code(block_on(bus.reserve_loan(bad_req.clone()))),
            Some(UCode::NotFound)
        );
        assert_eq!(code(bus.try_reserve_loan(bad_req)), Some(UCode::NotFound));
        assert_eq!(
            code(block_on(bus.receive_loan(owned))),
            Some(UCode::NotFound)
        );

        publish(&bus, loan, b"ok")?;
        let adopt_err = block_on(bus.receive_loan(loan))?
            .try_adopt(&bus, owned)
            .err()
            .ok_or("adopt onto owned handle")?;
        assert_eq!(adopt_err.status().canonical_code(), Some(UCode::NotFound));
        adopt_err
            .into_loan()
            .ok_or("missing readable loan")?
            .return_loan()
            .map_err(|r| r.abandon())?;

        assert_eq!(
            (bus.pool().free_slots(), bus.outstanding_reservations()),
            (2, 0)
        );
        let frame = OwnedFrame::from(message(2, Some(b"own"))?);
        block_on(
            block_on(bus.reserve_owned(owned, frame.payload_len()))?
                .commit(frame)
                .map_err(|e| e.abandon())?,
        )?;
        assert_eq!(block_on(bus.receive_owned(owned))?.id(), id(2));
    }
    Ok(())
}

#[test]
fn owned_reservations_enforce_backing_bytes_and_repayment() -> TestResult {
    let bus = InMemoryTransport::try_new(TransportId(12))?;
    let budget = OwnedBudget::new()
        .with_sender_limit(2)
        .with_receiver_limit(2)
        .with_return_limit(2)
        .with_max_payload_bytes(8)
        .with_sender_backing_bytes(8)
        .with_work_limit(1);
    let route = bus.prepare_owned_route(OwnedRouteConfig::new(
        RouteDirection::Bidirectional,
        &topic()?,
        None,
        budget,
    )?)?;
    let sibling = bus.prepare_owned_route(owned_route(4, 4, 4)?)?;
    let mut sibling_held = Vec::new();
    for _ in 0..4 {
        sibling_held.push(block_on(bus.reserve_owned(sibling, Some(4)))?);
    }

    let first = block_on(bus.reserve_owned(route, Some(8)))?;
    assert_eq!(
        code(block_on(bus.reserve_owned(route, Some(8)))),
        Some(UCode::ResourceExhausted)
    );
    let absent = block_on(bus.reserve_owned(route, None))?;
    assert_eq!(
        code(block_on(bus.reserve_owned(route, Some(0)))),
        Some(UCode::ResourceExhausted)
    );
    absent.abort();
    drop(block_on(bus.reserve_owned(route, Some(0)))?);

    first.abort();
    drop(block_on(bus.reserve_owned(route, Some(8)))?);

    let wrong_topic =
        UAttributes::publish(id(9), "//vehicle-1/10AB/1/1/9000".parse()?)?.with_encoding(RAW);
    let err = block_on(bus.reserve_owned(route, Some(8)))?
        .commit(OwnedFrame::from(UMessage::from_parts(
            wrong_topic,
            Some(b"12345678".to_vec()),
        )?))
        .err()
        .ok_or("wrong topic")?;
    assert_eq!(err.status().canonical_code(), Some(UCode::InvalidArgument));

    block_on(
        block_on(bus.reserve_owned(route, Some(8)))?
            .commit(OwnedFrame::from(message(1, Some(b"12345678"))?))
            .map_err(|e| e.abandon())?,
    )?;
    let _ = block_on(bus.receive_owned(route))?;

    let a = block_on(bus.reserve_owned(route, Some(5)))?;
    let b = block_on(bus.reserve_owned(route, Some(3)))?;
    assert_eq!(
        code(block_on(bus.reserve_owned(route, Some(1)))),
        Some(UCode::ResourceExhausted)
    );
    b.abort();
    assert_eq!(
        code(block_on(bus.reserve_owned(route, Some(4)))),
        Some(UCode::ResourceExhausted)
    );
    let c = block_on(bus.reserve_owned(route, Some(3)))?;
    drop((a, c, sibling_held));
    assert_eq!(bus.outstanding_reservations(), 0);
    Ok(())
}

#[test]
fn pool_dimensions_fail_closed_without_panicking() -> TestResult {
    let empty = ZeroCopyPool::try_new(0, 0)?;
    assert_eq!(
        (empty.slot_count(), empty.slot_size(), empty.free_slots()),
        (0, 0, 0)
    );

    for (slots, slot_size) in [
        (1, usize::MAX),
        (1, usize::MAX - 10),
        (usize::MAX, 16),
        (1, isize::MAX as usize),
    ] {
        let err = ZeroCopyPool::try_new(slots, slot_size);
        assert_eq!(
            code(err),
            Some(UCode::InvalidArgument),
            "slots={slots} slot_size={slot_size}"
        );
    }

    assert_ne!(TransportId::try_issue()?, TransportId::try_issue()?);
    Ok(())
}

#[test]
fn fanout_shares_single_auth_token_allocation() -> TestResult {
    // The issuer and both admission checks share one deterministic clock domain.
    let clock = downstream::Clock::at(id(1).timestamp_ms());
    let bus = InMemoryTransport::try_with_pool_and_clocks(
        TransportId(15),
        InMemoryTransport::DEFAULT_CAPACITY,
        ZeroCopyPool::try_new(0, 0)?,
        clock.clone(),
        Arc::new(up_rust::platform::StdMonotonicClock::new()),
    )?;
    let (first_recorder, second_recorder) =
        (Arc::new(Recorder::default()), Arc::new(Recorder::default()));
    let caller: UUri = "/A/1/1/0".parse()?;
    let method: UUri = "/B/1/1/7".parse()?;
    let _guard0 = block_on(bus.register_listener(&caller, Some(&method), first_recorder.clone()))?;
    let _guard1 = block_on(bus.register_listener(&caller, Some(&method), second_recorder.clone()))?;

    struct ExampleDraw;
    impl up_rust::platform::EntropySource for ExampleDraw {
        fn fill_u64(&self) -> Result<u64, up_rust::UStatus> {
            Ok(42)
        }
    }
    // Example only. Supply a vetted entropy source in production.
    let ids = up_rust::UuidGenerator::with_providers(clock, Arc::new(ExampleDraw));
    let fresh_id = ids.generate()?;
    let req = UAttributes::request(fresh_id, caller, method, 60_000)?
        .with_token(AuthToken::try_new(b"shared-secret-credential")?);
    block_on(bus.send(UMessage::from_parts(req, None)?))?;

    let m1 = first_recorder.finished();
    let m2 = second_recorder.finished();
    assert_eq!((m1.len(), m2.len()), (1, 1));
    let t1 = m1[0].attributes().token().ok_or("token 1")?;
    let t2 = m2[0].attributes().token().ok_or("token 2")?;
    assert_eq!(t1, b"shared-secret-credential");
    assert!(
        std::ptr::eq(t1.as_ptr(), t2.as_ptr()),
        "classic fan-out must share one Arc<AuthToken> allocation without duplicating credential bytes"
    );
    Ok(())
}

#[test]
fn a_lost_acknowledgement_after_forwarding_is_not_hidden() -> TestResult {
    let (bus, route) = bus(1)?;
    publish(&bus, route, b"once")?;
    let target = Faulty::try_new(Fault::AckLost, frame()?)?;
    let loan = block_on(bus.receive_loan(route))?;
    let refused = block_on(forward_loan(loan, &target, FAULTY_ROUTE))
        .err()
        .ok_or("no acknowledgement")?;
    assert_eq!(refused.exposure(), Exposure::Uncertain);
    assert!(refused.into_loan().is_none(), "the source was returned");
    assert_eq!((bus.pool().free_slots(), target.open()), (1, 0));

    let filled = target
        .write_loan()?
        .write_all(b"data")
        .map_err(|e| e.abandon())?;
    let failure = filled.commit().err().ok_or("lost acknowledgement")?;
    assert_eq!(failure.exposure(), Exposure::Uncertain);
    assert_eq!(failure.status().canonical_code(), Some(UCode::Unknown));
    assert_eq!(target.open(), 0);
    target.write_loan()?.abort();
    assert_eq!(target.open(), 0);
    Ok(())
}

#[test]
fn faulty_loan_port_refusals_write_once_and_guard_clearing() -> TestResult {
    for fault in [Fault::WrongSlotLength, Fault::NoSlot] {
        let port = Faulty::try_new(fault, frame()?)?;
        let cause = port
            .write_loan()?
            .write_all(b"data")
            .err()
            .ok_or("defect")?
            .abandon();
        assert_eq!(cause.into_status().canonical_code(), Some(UCode::Internal));
        assert_eq!(port.open(), 0);
    }
    let port = Faulty::try_new(Fault::WrongPayload, frame()?)?;
    assert_eq!(
        code(payload_of(&block_on(port.receive_loan(FAULTY_ROUTE))?)),
        Some(UCode::Internal)
    );
    for (hdr, payload) in [
        (header(1, false)?, Some(b"body".to_vec())),
        (header(1, true)?, None),
    ] {
        let port = Faulty::try_new(Fault::None, (hdr, payload))?;
        assert_eq!(
            code(block_on(port.receive_loan(FAULTY_ROUTE))),
            Some(UCode::DataLoss)
        );
        assert_eq!(port.open(), 0);
    }

    let port = Faulty::try_new(Fault::None, frame()?)?;
    let loan = port
        .write_loan()?
        .fill(|slot| {
            slot.fill(0xEE);
            Err(UCode::Aborted)
        })
        .err()
        .ok_or("writer failed")?
        .into_loan();
    assert_eq!(*lock(&port.slot), [0; 4]);
    let filled = loan.fill(|slot| {
        slot.copy_from_slice(b"abcd");
        Ok::<_, Infallible>(2)
    });
    block_on(filled.map_err(|r| r.abandon())?.commit()?)?;
    assert_eq!(*lock(&port.slot), *b"ab\0\0");

    let port = Faulty::try_new(Fault::RefuseAfterFill, frame()?)?;
    let refused = port
        .write_loan()?
        .write_all(b"abcd")
        .err()
        .ok_or("refused")?;
    assert!(matches!(refused.cause(), FillCause::Transport(_)));
    refused
        .into_loan()
        .fill(|slot| {
            assert_eq!(slot, [0; 4]);
            Ok::<_, Infallible>(4)
        })
        .map_err(|r| r.abandon())?
        .abort();

    let port = Faulty::try_new(Fault::WriteOnce, frame()?)?;
    let refused = port
        .write_loan()?
        .fill(|_| Err::<usize, _>(UCode::Aborted))
        .err()
        .ok_or("writer failed")?;
    assert_eq!(refused.cause(), &FillCause::Writer(UCode::Aborted));
    let cause = refused
        .into_loan()
        .write_all(b"data")
        .err()
        .ok_or("written before")?
        .abandon();
    assert_eq!(cause, FillCause::WriteOnce);
    assert_eq!(
        cause.into_status().canonical_code(),
        Some(UCode::FailedPrecondition)
    );
    assert_eq!(port.open(), 0);
    Ok(())
}

// --- Classic ---------------------------------------------------------------

#[test]
fn pulls_take_the_oldest_match_and_leave_the_rest() -> TestResult {
    let bus = InMemoryTransport::try_new(TransportId(1))?;
    let other: UUri = "//vehicle-1/10AB/1/1/9000".parse()?;
    let on = |number, topic: &UUri| -> Result<UMessage, Box<dyn std::error::Error>> {
        Ok(UMessage::from_parts(
            UAttributes::publish(id(number), topic.clone())?,
            None,
        )?)
    };
    for (number, topic) in [(1, &other), (2, &topic()?), (3, &other), (4, &topic()?)] {
        block_on(bus.send(on(number, topic)?))?;
    }
    assert_eq!(block_on(bus.receive(&topic()?, None))?.id(), id(2));
    let wild: UUri = "//*/10AB/1/1/FFFF".parse()?;
    for number in [1, 3, 4] {
        assert_eq!(block_on(bus.receive(&wild, None))?.id(), id(number));
    }
    assert_eq!(
        code(block_on(bus.receive(&wild, None))),
        Some(UCode::NotFound)
    );
    Ok(())
}

#[test]
fn a_filter_follows_the_specification() -> TestResult {
    let uri = |text: &str| text.parse::<UUri>();
    let accepts = |source: &str, sink: Option<&str>| -> Result<bool, Box<dyn std::error::Error>> {
        let sink = sink.map(uri).transpose()?;
        Ok(MessageFilter::new(&uri(source)?, sink.as_ref()).is_ok())
    };
    for (source, sink, valid) in [
        ("/1/1/1/8000", None, true),
        ("/1/1/1/FFFF", None, true),
        ("/1/1/1/7FFF", None, false),
        ("/1/1/1/0", None, false),
        ("/1/1/1/8000", Some("/2/1/1/0"), true),
        ("/1/1/1/0", Some("/2/1/1/0"), false),
        ("/1/1/1/0", Some("/2/1/1/7"), true),
        ("/1/1/1/1", Some("/2/1/1/7"), false),
        ("/1/1/1/0", Some("/2/1/1/8000"), false),
        ("/1/1/1/FFFF", Some("/2/1/1/FFFF"), true),
        ("/1/1/1/8000", Some("/2/1/1/FFFF"), false),
    ] {
        assert_eq!(accepts(source, sink)?, valid, "{source} to {sink:?}");
    }
    let zero_instance = UUri::try_from_fields("a".parse()?, 1, 0, 1, 0x8000)?;
    let refused = MessageFilter::new(&zero_instance, None);
    assert!(matches!(refused, Err(MessageFilterError::Source(_))));

    let (local, filter): (LocalAuthority, _) =
        ("device1".parse()?, MessageFilter::new(&topic()?, None)?);
    let publish = UAttributes::publish(id(1), topic()?)?;
    assert!(filter.accepts(&local, &publish));
    for (sink, matches) in [
        ("//device1/FFFF/FFFF/FF/FFFF", true),
        ("//device2/FFFF/FFFF/FF/FFFF", false),
    ] {
        let restricted = publish.clone().with_sink(uri(sink)?);
        assert_eq!(restricted.validate(false), Ok(()));
        assert_eq!(filter.accepts(&local, &restricted), matches);
    }
    let directed = UAttributes::notification(id(1), topic()?, uri("//device1/EF/3/4/0")?)?;
    assert!(!filter.accepts(&local, &directed));
    Ok(())
}

// --- Values ----------------------------------------------------------------

#[test]
fn headers_and_explicit_core_profiles_round_trip_without_truncation() -> TestResult {
    let request = UAttributes::request(id(1), "/A/1/1/0".parse()?, "/B/1/1/7".parse()?, 500)?
        .with_priority(up_rust::UPriority::CS5)
        .with_token(AuthToken::try_new(b"secret")?)
        .with_permission_level(3)
        .with_traceparent("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")?
        .with_encoding(RAW);
    assert_eq!(request.validate(true), Ok(()));
    let core: up_rust::up_core::UAttributes<16, 55> = request.to_core()?;
    assert_eq!(UAttributes::try_from(&core)?, request);
    let short = request
        .to_core::<5, 55>()
        .err()
        .ok_or("token has 6 bytes")?;
    assert_eq!(
        UStatus::from(short).canonical_code(),
        Some(UCode::ResourceExhausted)
    );
    let mut view = request.as_attributes_ref();
    view.ttl = 0;
    assert!(UAttributes::try_from(&view).is_err());

    let ecu_req = request
        .clone()
        .with_token(AuthToken::try_from(vec![b'a'; 512])?);
    let ecu: up_core::profiles::EcuAttributes = ecu_req.to_core()?;
    assert_eq!(UAttributes::try_from(&ecu)?, ecu_req);
    let too_big: Result<up_core::profiles::EcuAttributes, _> = request
        .clone()
        .with_token(AuthToken::try_from(vec![b'a'; 513])?)
        .to_core();
    assert_eq!(
        UStatus::from(too_big.err().ok_or("oversized")?).canonical_code(),
        Some(UCode::ResourceExhausted)
    );
    let std_req = request
        .clone()
        .with_token(AuthToken::try_from(vec![b'b'; 2048])?);
    let std_core: up_core::profiles::StandardAttributes = std_req.to_core()?;
    assert_eq!(UAttributes::try_from(&std_core)?, std_req);
    let large_req = request.with_token(AuthToken::try_from(vec![b'c'; AuthToken::MAX_LEN])?);
    let large_core: up_core::profiles::LargeTokenAttributes = large_req.to_core()?;
    assert_eq!(UAttributes::try_from(&large_core)?, large_req);
    assert!(large_req.to_core::<2048, 55>().is_err());
    Ok(())
}

#[test]
fn concurrent_uuid_generation_never_reports_a_clock_rollback() {
    const THREADS: usize = 4;
    let each: usize = 32;
    let generator = support::generator();
    let generate = || -> Result<Vec<UUID>, UStatus> {
        let mut ids = Vec::with_capacity(each);
        for _ in 0..each {
            ids.push(generator.generate()?);
        }
        Ok(ids)
    };
    let mut all = BTreeSet::new();
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(generate)).collect();
        for thread in threads {
            let ids = thread
                .join()
                .map_err(|_| "panicked")
                .and_then(|ids| ids.map_err(|_| "refused"));
            assert!(ids.is_ok());
            let ids = ids.unwrap_or_default();
            assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
            all.extend(ids);
        }
    });
    assert_eq!(all.len(), THREADS * each);
    assert_eq!(generator.issued(), (THREADS * each) as u64);
}

#[test]
fn abandoning_a_failed_fill_never_reports_success() -> TestResult {
    use up_rust::UStatusCode;
    let (bus, route) = bus(1)?;
    let attrs = header(1, true)?;
    let reserve = || bus.try_reserve_loan(LoanRequest::new(route, &attrs, Some(1))?);
    let error = reserve()?
        .fill(|slot| {
            slot.fill(1);
            Err(UCode::Ok)
        })
        .err()
        .ok_or("writer error lost")?;
    assert_eq!(error.cause(), &FillCause::Writer(UCode::Ok));
    let refusal = error.abandon().into_status();
    assert_eq!(refusal.canonical_code(), Some(UCode::Internal));
    assert!(refusal.into_result().is_err());
    assert_eq!(
        (
            bus.pool().free_slots(),
            code(block_on(bus.receive_loan(route)))
        ),
        (1, Some(UCode::Unavailable))
    );

    for raw in [0, 700] {
        let status = UStatus::with_details(
            UStatusCode::from_raw(raw),
            Some("failed".into()),
            vec![vec![1, 2]],
        );
        let err = reserve()?
            .fill_uninit(|sink| {
                sink.put_u8(2)?;
                Err(status.clone())
            })
            .err()
            .ok_or("raw writer error lost")?;
        assert_eq!(err.cause(), &FillCause::Writer(status.clone()));
        let refusal = err.abandon().into_status();
        assert_eq!(
            refusal,
            FillCause::<UCode>::Transport(status.clone()).into_status()
        );
        assert_eq!(
            refusal.raw_code(),
            if raw == 0 {
                UCode::Internal.to_i32()
            } else {
                raw
            }
        );
        assert_eq!(
            (refusal.message(), refusal.details()),
            (status.message(), status.details())
        );
        assert!(refusal.into_result().is_err());
        assert_eq!(
            (
                bus.pool().free_slots(),
                code(block_on(bus.receive_loan(route)))
            ),
            (1, Some(UCode::Unavailable))
        );
    }
    reserve()?.abort();
    Ok(())
}

#[test]
fn raw_fill_checks_length_refusals_and_fallback() -> TestResult {
    let raw = Faulty::try_new(Fault::Raw, frame()?)?;
    let loan = raw.write_loan()?;
    assert_eq!(loan.attributes(), &header(1, true)?);
    let failed = loan
        .fill_uninit(|slot| {
            assert!(slot.put_u8(0xA5).is_ok());
            Err::<(), _>(UCode::Aborted)
        })
        .err()
        .ok_or("writer error was lost")?;
    assert_eq!(failed.cause(), &FillCause::Writer(UCode::Aborted));
    let failed = failed
        .into_loan()
        .write_all(b"12345")
        .err()
        .ok_or("overrun accepted")?;
    assert_eq!(
        failed.cause(),
        &FillCause::TooLong {
            offered: 5,
            reserved: 4
        }
    );
    let filled = failed
        .into_loan()
        .fill_uninit(|slot| {
            assert_eq!(slot.remaining(), 4);
            slot.put_u8(0x42)?;
            slot.put_zeros(1)?;
            assert_eq!(slot.filled_len(), 2);
            assert_eq!(slot.remaining(), 2);
            Ok::<_, UStatus>(())
        })
        .map_err(|e| e.abandon())?;
    assert_eq!(filled.payload_len(), Some(2));
    block_on(filled.commit()?)?;
    let filled = raw
        .write_loan()?
        .write_all(b"abc")
        .map_err(|e| e.abandon())?;
    assert_eq!(filled.payload_len(), Some(3));
    block_on(filled.commit()?)?;
    assert_eq!(*lock(&raw.raw_calls), 4);
    assert_eq!(*lock(&raw.fills), 0);
    assert_eq!(raw.open(), 0);

    let legacy = Faulty::try_new(Fault::None, frame()?)?;
    block_on(
        legacy
            .write_loan()?
            .write_all(b"abc")
            .map_err(|e| e.abandon())?
            .commit()?,
    )?;
    assert_eq!(*lock(&legacy.slot), b"abc\0");
    assert_eq!(*lock(&legacy.fills), 1);

    for fault in [
        Fault::RawWrongCount,
        Fault::RawLateUnsupported,
        Fault::RawSkipped,
        Fault::RawTwice,
        Fault::RawShort,
    ] {
        let broken = Faulty::try_new(fault, frame()?)?;
        let err = broken
            .write_loan()?
            .write_all(b"abc")
            .err()
            .ok_or("bad raw port")?;
        assert_eq!(
            err.abandon().into_status().canonical_code(),
            Some(UCode::Internal)
        );
        assert_eq!(*lock(&broken.fills), 0);
        assert_eq!(broken.open(), 0);
    }
    let bad = Faulty::try_new(Fault::RawOversized, frame()?)?;
    let error = bad
        .write_loan()?
        .fill_uninit(|sink| sink.put_zeros(5))
        .err()
        .ok_or("accepted five bytes on a four-byte loan")?;
    assert_eq!(
        error.abandon().into_status().canonical_code(),
        Some(UCode::Internal)
    );
    assert_eq!(bad.open(), 0);
    let failed = raw
        .write_loan()?
        .fill_uninit(|cursor| {
            let _ = cursor.put_u8(9);
            let _ = cursor.put_zeros(usize::MAX);
            Ok::<_, Infallible>(())
        })
        .err()
        .ok_or("overflow")?;
    assert_eq!(
        failed.abandon(),
        FillCause::TooLong {
            offered: usize::MAX,
            reserved: 4
        }
    );
    let loan = raw.write_loan()?;
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _ = loan.fill_uninit::<Infallible>(|cursor| {
                let _ = cursor.put_u8(42);
                resume_unwind(Box::new("writer defect"))
            });
        }))
        .is_err()
    );
    assert_eq!(raw.open(), 0);
    assert!(std::mem::size_of::<up_rust::FillError<'_, Infallible>>() <= 128);
    Ok(())
}

#[test]
fn forward_refuses_relabel_and_length_without_losing_source() -> TestResult {
    use up_rust::RxLoanPoll;
    let (source, from) = bus(1)?;
    let (target, to) = bus(1)?;
    let ingress: &dyn UZeroCopyByteTransport = &source;
    assert_eq!(ingress.try_receive_loan(from)?, RxLoanPoll::Empty);
    publish(ingress, from, b"data")?;
    let RxLoanPoll::Frame(mut rx) = ingress.try_receive_loan(from)? else {
        return Err("missing source".into());
    };
    for (seq, len) in [(2, 4), (1, 5)] {
        let attr = header(seq, true)?;
        let slot = target.try_reserve_loan(LoanRequest::new(to, &attr, Some(len))?)?;
        let refused = block_on(forward_loan_into(rx, slot))
            .err()
            .ok_or("mismatch was published")?;
        assert_eq!(
            refused.status().canonical_code(),
            Some(UCode::InvalidArgument)
        );
        assert_eq!(refused.exposure(), Exposure::NotExposed);
        rx = refused.into_loan().ok_or("source lost")?;
        assert_eq!(rx.attributes(), &header(1, true)?);
        assert_eq!(payload_of(&rx)?, Some(b"data".to_vec()));
        assert_eq!(source.pool().free_slots(), 0);
        assert_eq!(target.pool().free_slots(), 1);
        assert_eq!(target.try_receive_loan(to)?, RxLoanPoll::Empty);
    }
    let slot = target.try_reserve_loan(LoanRequest::new(to, rx.attributes(), Some(4))?)?;
    assert_eq!(
        block_on(forward_loan_into(rx, slot)).map_err(|e| e.abandon())?,
        ForwardPath::Copied
    );
    assert_eq!(source.pool().free_slots(), 1);
    let RxLoanPoll::Frame(delivered) = target.try_receive_loan(to)? else {
        return Err("missing forwarded frame".into());
    };
    assert_eq!(delivered.attributes(), &header(1, true)?);
    assert_eq!(payload_of(&delivered)?, Some(b"data".to_vec()));
    delivered.return_loan().map_err(|e| e.abandon())?;
    assert_eq!(
        ingress.service(0)?,
        up_rust::ServiceReport {
            completed: 0,
            faulted: 0,
            more_work: false,
        }
    );
    Ok(())
}

#[test]
fn spent_return_is_never_retried_or_recorded_as_live_debt() -> TestResult {
    let source = Faulty::try_new(Fault::SpentReturn, frame()?)?;
    let acquire = || block_on(source.receive_loan(FAULTY_ROUTE));
    let refusal = acquire()?.return_loan().err().ok_or("expected a fault")?;
    assert_eq!(refusal.status().canonical_code(), Some(UCode::Unknown));
    assert!(refusal.into_loan().is_none());
    drop(acquire()?);
    let (dest, route) = bus(1)?;
    let failure = block_on(forward_loan(acquire()?, &dest, route))
        .err()
        .ok_or("published")?;
    assert_eq!(failure.exposure(), Exposure::NotExposed);
    assert!(failure.into_loan().is_none());
    assert_eq!(
        (
            source.open(),
            source.deferred_len(),
            dest.pool().free_slots()
        ),
        (0, 0, 1)
    );
    Ok(())
}

#[test]
fn refusals_preserve_parts_and_uncertainty() -> TestResult {
    use up_rust::{OwnedSendError, UStatusCode};
    for exposure in [Exposure::NotExposed, Exposure::Uncertain] {
        for raw in [0, -17, 14] {
            let status = UStatus::with_details(
                UStatusCode::from_raw(raw),
                Some(String::new()),
                vec![vec![1], vec![], vec![2]],
            );
            let err = OwnedSendError::new(
                status.clone(),
                exposure,
                OwnedFrame::from(message(101, Some(b"custody"))?),
            );
            assert_eq!(err.exposure(), exposure);
            if raw == 0 {
                assert_eq!(err.status().canonical_code(), Some(UCode::Internal));
                assert_eq!(err.into_parts().1.id(), id(101));
                assert_eq!(
                    CommitError::try_new(status.clone(), exposure),
                    Err(status.clone())
                );
                assert_eq!(
                    CommitError::not_exposed(status).status().canonical_code(),
                    Some(UCode::Internal)
                );
            } else {
                assert_eq!(err.status(), &status);
                let reason = err.abandon();
                assert!(std::error::Error::source(&reason).is_some());
                assert_eq!(reason.into_parts(), (status, exposure));
            }
        }
    }
    Ok(())
}

#[test]
fn ttl_matrix_all_paths() -> TestResult {
    let base = id(1).timestamp_ms();
    for offset in [Some(49), Some(50), Some(51), None] {
        let fresh = offset.is_some_and(|t| t <= 50);
        let now = offset.and_then(|t| base.checked_add(t));
        for delayed in [false, true] {
            let clock = downstream::Clock::at(base);
            let bus = InMemoryTransport::try_new_with_clock(TransportId(55), clock.clone())?;
            let hdr = header(1, false)?.with_ttl(50);
            let msg = UMessage::from_parts(hdr.clone(), None)?;
            let owned = bus.prepare_owned_route(owned_route(1, 1, 8)?)?;
            let loan = bus.prepare_loan_route(setup(8, 8)?)?;
            if !delayed {
                clock.set(now);
            }
            let sent = block_on(bus.send(msg.clone()));
            let committed = block_on(bus.reserve_owned(owned, None))?.commit(msg.into());
            let write = bus.try_reserve_loan(LoanRequest::new(loan, &hdr, None)?)?;
            let published = write.without_payload().map_err(|e| e.abandon())?.commit();
            let accept = delayed || fresh;
            assert_eq!(
                (sent.is_ok(), committed.is_ok(), published.is_ok()),
                (accept, accept, accept)
            );
            if let Ok(r) = committed {
                block_on(r)?;
            }
            if let Ok(r) = published {
                block_on(r)?;
            }
            clock.set(now);
            assert_eq!(
                (
                    block_on(bus.receive(&topic()?, None)).is_ok(),
                    block_on(bus.receive_owned(owned)).is_ok(),
                    block_on(bus.receive_loan(loan)).is_ok(),
                ),
                (fresh, fresh, fresh)
            );
            let metrics = bus.metrics();
            assert_eq!(
                metrics.expired_messages,
                if offset == Some(51) { 3 } else { 0 }
            );
            assert_eq!(metrics.clock_faults, if offset.is_none() { 3 } else { 0 });
            block_on(bus.send(message(2, None)?))?;
            assert_eq!(block_on(bus.receive(&topic()?, None))?.id(), id(2));
        }
    }
    Ok(())
}

#[test]
fn cursor_region_parity_overflow_and_unwind() {
    use up_rust::UninitWriteCursor;
    for n in [0, 1, 4, 5, usize::MAX] {
        for success in [false, true] {
            let mut initialized = [9u8; 4];
            let mut raw = [std::mem::MaybeUninit::uninit(); 4];
            let mut fill = |cur: &mut UninitWriteCursor<'_>| {
                if n == usize::MAX {
                    let _ = cur.put_zeros(n);
                } else {
                    let data = [7; 5];
                    let _ = cur.put_slice(&data[..n]);
                }
                success
            };
            let want = (success && n <= 4).then_some(n);
            assert_eq!(
                UninitWriteCursor::initialize_initialized(&mut initialized, &mut fill),
                want
            );
            assert_eq!(UninitWriteCursor::initialize(&mut raw, &mut fill), want);
            let mut expected = [0; 4];
            if let Some(count) = want {
                expected[..count].fill(7);
            }
            assert_eq!(initialized, expected);
        }
    }
    let mut region = [9u8; 4];
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            UninitWriteCursor::initialize_initialized(&mut region, &mut |cur| {
                let _ = cur.put_u8(1);
                resume_unwind(Box::new("writer"))
            })
        }))
        .is_err()
    );
    assert_eq!(region, [0; 4]);
}

#[test]
fn destination_clock_unwind_returns_original_keyed_read() -> TestResult {
    use up_rust::platform::{StdMonotonicClock, WallClock};
    struct Clock(u8);
    impl WallClock for Clock {
        fn now_ms(&self) -> Option<u64> {
            match self.0 {
                0 => Some(id(1).timestamp_ms()),
                1 => None,
                _ => resume_unwind(Box::new("destination clock")),
            }
        }
    }
    for mode in 0..3 {
        let pool = ZeroCopyPool::try_new(1, 8)?;
        let make = |n, mode| {
            InMemoryTransport::try_with_pool_and_clocks(
                TransportId(n),
                1,
                pool.clone(),
                Arc::new(Clock(mode)),
                Arc::new(StdMonotonicClock::new()),
            )
        };
        let from = make(1, 0)?;
        let to = make(2, mode)?;
        let source = from.prepare_loan_route(setup(8, 8)?)?;
        let target = to.prepare_loan_route(setup(8, 8)?)?;
        let hdr = header(1, false)?.with_ttl(50);
        let request = LoanRequest::new(source, &hdr, None)?;
        let write = from.try_reserve_loan(request.clone())?;
        block_on(write.without_payload().map_err(|e| e.abandon())?.commit()?)?;
        let read = block_on(from.receive_loan(source))?;
        let outcome = catch_unwind(AssertUnwindSafe(|| read.try_adopt(&to, target)));
        match (mode, outcome) {
            (0, Ok(Ok(()))) => drop(block_on(to.receive_loan(target))?),
            (1, Ok(Err(refusal))) => {
                assert_eq!(pool.free_slots(), 0);
                assert_eq!(
                    refusal.status().canonical_code(),
                    Some(UCode::FailedPrecondition)
                );
                drop(refusal.into_loan());
            }
            (2, Err(_)) => {}
            _ => return Err("incorrect clock disposition".into()),
        }
        assert_eq!((pool.free_slots(), pool.pending_returns()), (1, 0));
        from.try_reserve_loan(request)?.abort();
        from.close_route(source)?;
        to.close_route(target)?;
        assert_eq!(pool.service_returns(1), 0);
        assert_eq!((pool.free_slots(), pool.pending_returns()), (1, 0));
    }
    Ok(())
}
