// SPDX-License-Identifier: Apache-2.0
//! Deterministic cancellation tests for async transport operations.
//!
//! Mandatory Release Disclosures:
//! `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![deny(clippy::indexing_slicing)]

mod downstream;

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};

use downstream::network::NetworkTransport;
use downstream::waiting_loan::WaitingLoanTransport;
use downstream::{
    CountingWaker, Gate, RAW, Recorder, block_on, code, header, id, lock, message, topic,
};
use up_core::UStatusCode;
use up_core::wire::UNativeWire;
use up_rust::{
    AdmissionPath, BoxFuture, Exposure, InMemoryTransport, LayoutIdentity, LoanRequest,
    LocalAuthority, MessageFilter, OwnedBudget, OwnedRouteConfig, PayloadSizing, RouteBinding,
    RouteDirection, RouteSetup, TransportHandle, TransportId, TypedRoute, UCode, UListener,
    UMessage, UOwnedTransport, UStatus, UTransport, UTypedZeroCopyTransport,
    UZeroCopyByteTransport, UpNativeLayout, WireFormatId, ZeroCopyPool, forward_loan,
    forward_route, transport::spi::ServiceOwner,
};

fn execute_cut<F: Future + ?Sized>(mut fut: Pin<Box<F>>, cut: usize) {
    let waker = Waker::from(Arc::new(CountingWaker::default()));
    let mut cx = Context::from_waker(&waker);
    for _ in 0..cut {
        if fut.as_mut().poll(&mut cx).is_ready() {
            break;
        }
    }
    drop(fut);
}

/// Cancellation modes exercised across every poll cut `0..=P`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CutKind {
    DropAtPending,
    DropThenRetry,
}

const MODES: [CutKind; 2] = [CutKind::DropAtPending, CutKind::DropThenRetry];

fn loan_setup(max_payload_len: u32) -> Result<RouteSetup, UStatus> {
    Ok(RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        max_payload_len,
    )?)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct NativeSample(u64);

impl UpNativeLayout for NativeSample {
    const LAYOUT_ID: u32 = 0x5408;
    const SIZE: usize = 8;
    const ALIGN: usize = 8;
    const GENERATION: u32 = 1;
    const INITIALIZED: usize = 8;
    const LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
}

struct NativeSampleCodec;

impl UNativeWire for NativeSampleCodec {
    type Native = NativeSample;
    fn layout_id(&self) -> u32 {
        NativeSample::LAYOUT_ID
    }
    fn inspect(&self, bytes: &[u8]) -> Result<NativeSample, UStatusCode> {
        let arr: [u8; 8] = bytes.try_into().map_err(|_| UCode::InvalidArgument)?;
        Ok(NativeSample(u64::from_ne_bytes(arr)))
    }
    fn write_into(&self, sample: &NativeSample, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let dst = out.get_mut(..8).ok_or(UCode::InvalidArgument)?;
        dst.copy_from_slice(&sample.0.to_ne_bytes());
        Ok(8)
    }
}

fn fixed_sample_setup() -> Result<RouteSetup, UStatus> {
    Ok(RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        64,
        8,
    )?
    .with_sizing(PayloadSizing::Fixed))
}

#[test]
fn cancel_10_loan_receipt_witness_issue_and_cancel() -> downstream::TestResult {
    let mut checked = 0usize;
    for delay in [1usize, 2] {
        let mut dest = WaitingLoanTransport::with_capacity(TransportId(221), 1, 8)?;
        dest.delay_receipts(delay);
        let route = dest.prepare_route(loan_setup(8)?)?;
        let hdr = header(1, true)?;
        let loan = || dest.try_reserve_loan(LoanRequest::new(route, &hdr, Some(4))?);
        let send = || -> Result<_, Box<dyn std::error::Error>> {
            // A port that declines the optional cursor must not touch it.
            let refused = loan()?
                .fill_uninit(|cursor| cursor.put_slice(b"data"))
                .err()
                .ok_or("unexpected cursor support")?;
            let filled = refused
                .into_loan()
                .write_all(b"data")
                .map_err(|e| e.abandon())?;
            Ok(filled.commit()?)
        };
        let total = delay.saturating_mul(2).saturating_add(1);
        assert_eq!(send()?.cancel(), Some(Exposure::NotExposed));
        assert_eq!(dest.free_slots(), 1);
        for cut in 0..=total {
            for kind in MODES {
                let receipt = send()?;
                let witness = receipt.witness().ok_or("expected pending receipt")?;
                execute_cut(Box::pin(receipt), cut);
                let issued = cut > delay;
                assert_eq!(
                    witness.exposure(),
                    if issued {
                        Exposure::Uncertain
                    } else {
                        Exposure::NotExposed
                    }
                );
                assert_eq!(dest.free_slots(), usize::from(!issued));
                let retry = kind == CutKind::DropThenRetry && !issued;
                if retry {
                    block_on(send()?)?;
                }
                if issued || retry {
                    let rx = block_on(dest.receive_loan(route))?;
                    assert!(rx.with_payload(|p| p == Some(&b"data"[..]))?);
                }
                assert_eq!(dest.free_slots(), 1);
                assert!(dest.all_free_slots_zeroed());
                assert_eq!(dest.active_waiter_count(), 0);
                checked = checked.saturating_add(1);
            }
        }
    }
    assert_eq!(checked, 20);
    Ok(())
}

#[test]
fn cancel_11_classic_fast_path_handle_witness_and_split_drain() -> downstream::TestResult {
    struct Sink {
        calls: AtomicUsize,
        delay: usize,
    }
    impl UListener for Sink {
        fn try_on_receive(&self, msg: UMessage) -> Result<(), UMessage> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(msg.try_payload(), Ok(Some(&b"data"[..])));
            Err(msg)
        }
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(downstream::Yield(self.delay))
        }
    }
    let mut checked = 0usize;
    for delay in [1usize, 2] {
        for cut in 0..=delay.saturating_add(1) {
            for kind in MODES {
                let bus = Arc::new(InMemoryTransport::try_with_pool(
                    TransportId(223),
                    64,
                    ZeroCopyPool::try_new(0, 0)?,
                )?);
                let sink = Arc::new(Sink {
                    calls: AtomicUsize::new(0),
                    delay,
                });
                let id = block_on(bus.register_listener(&topic()?, None, sink.clone()))?;
                let handle = TransportHandle::new(TransportId(223)).with_classic(bus.clone())?;
                let chunk = up_rust::ByteChunk::from_owner(*b"data");
                let msg = UMessage::from_byte_chunk(header(2, true)?, Some(chunk))?;
                let send = handle.send(msg.clone());
                let witness = send.witness();
                execute_cut(Box::pin(send), cut);
                let seen = cut != 0;
                let expected = if seen {
                    Exposure::Uncertain
                } else {
                    Exposure::NotExposed
                };
                assert_eq!(witness.exposure(), expected);
                assert_eq!(sink.calls.load(Ordering::SeqCst), usize::from(seen));
                assert_eq!(bus.send(msg.clone()).cancel(), Exposure::NotExposed);
                assert_eq!(handle.send(msg.clone()).cancel(), Exposure::NotExposed);
                if kind == CutKind::DropThenRetry && !seen {
                    block_on(handle.send(msg.clone()))?;
                }
                id.revoke();
                let before = sink.calls.load(Ordering::SeqCst);
                execute_cut(Box::pin(id.drain()), cut);
                block_on(bus.send(msg))?;
                assert_eq!(sink.calls.load(Ordering::SeqCst), before);
                let retry = block_on(id.drain());
                assert!(retry.is_ok() || code(retry) == Some(UCode::NotFound));
                assert_eq!(bus.active_waiter_count(), 0);
                checked = checked.saturating_add(1);
            }
        }
    }
    assert_eq!(checked, 14);
    Ok(())
}

#[test]
fn cancel_13_publish_ttl_drop_cleanup() -> downstream::TestResult {
    let clock = downstream::Clock::at(id(1).timestamp_ms());
    let owner = ServiceOwner::with_clock(1, 2, 2, clock.clone())?;
    let auth = LocalAuthority::unnamed();
    let rec = Arc::new(Recorder::pausing(1));
    let (_m, g) = owner.attach(&auth, MessageFilter::new(&topic()?, None)?, rec.clone())?;

    let ttl_msg = UMessage::from_parts(header(1, false)?.with_ttl(1), None)?;
    clock.set(Some(id(1).timestamp_ms().saturating_add(2)));
    assert_eq!(
        code(owner.publish(&auth, ttl_msg.clone(), &AtomicBool::new(false))),
        Some(UCode::DeadlineExceeded)
    );
    clock.set(Some(id(1).timestamp_ms()));
    drop(owner.publish(&auth, ttl_msg, &AtomicBool::new(false))?);
    clock.set(None);
    block_on(owner.deliver_pending());
    assert_eq!(rec.counts(), (0, 0));
    block_on(g.drain())?;
    assert_eq!(owner.active_waiter_count(), 0);
    Ok(())
}

// Real suspension probes below poll the production operation itself.
#[test]
fn cancel_21_retirement_waits_for_destructors_even_on_unwind() -> downstream::TestResult {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;
    struct Stop {
        entered: Sender<()>,
        release: Mutex<Receiver<()>>,
        unwind: bool,
    }
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = self.entered.send(());
            let _ = lock(&self.release).recv_timeout(Duration::from_secs(5));
            if self.unwind {
                std::panic::resume_unwind(Box::new("drop"));
            }
        }
    }
    impl up_rust::StableByteOwner for Stop {
        fn as_bytes(&self) -> &[u8] {
            b"x"
        }
    }
    impl UListener for Stop {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }
    for (payload, unwind) in [(true, false), (true, true), (false, false), (false, true)] {
        let owner = ServiceOwner::try_new(1, 1, 1)?;
        let (enter, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let stop = Stop {
            entered: enter,
            release: Mutex::new(wait),
            unwind,
        };
        let (listener, msg): (Arc<dyn UListener>, Option<UMessage>) = if payload {
            (
                Arc::new(Recorder::default()),
                Some(UMessage::from_byte_chunk(
                    header(1, true)?,
                    Some(up_rust::ByteChunk::from_shared(stop)),
                )?),
            )
        } else {
            (Arc::new(stop), None)
        };
        let filter = MessageFilter::new(&topic()?, None)?;
        let (_mailbox, guard) =
            owner.attach(&LocalAuthority::unnamed(), filter.clone(), listener)?;
        let delivery = match msg {
            Some(m) => {
                Some(owner.publish(&LocalAuthority::unnamed(), m, &AtomicBool::new(false))?)
            }
            None => None,
        };
        guard.revoke();
        let worker = owner.clone();
        let closer = std::thread::spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(driver) = delivery {
                    assert!(block_on(driver).is_ok());
                } else {
                    worker.service(&mut Context::from_waker(Waker::noop()), 1);
                }
            }))
            .err()
            .is_some_and(|p| p.downcast_ref::<&str>() == Some(&"drop"))
        });
        entered.recv_timeout(Duration::from_secs(5))?;
        let wake = Arc::new(CountingWaker::default());
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);
        let mut drain = Box::pin(guard.drain());
        assert!(drain.as_mut().poll(&mut cx).is_pending());
        assert_eq!(owner.registration_count(), 1);
        drop(drain);
        let mut join = Box::pin(guard.unregister());
        assert!(join.as_mut().poll(&mut cx).is_pending());
        release.send(())?;
        assert_eq!(closer.join().map_err(|_| "closer failed")?, unwind);
        assert!(wake.0.load(Ordering::SeqCst) > 0);
        assert_eq!(join.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        assert_eq!(
            (owner.registration_count(), owner.active_waiter_count()),
            (0, 0)
        );
        let (_, next) = owner.attach(
            &LocalAuthority::unnamed(),
            filter,
            Arc::new(Recorder::default()),
        )?;
        block_on(next.drain())?;
    }
    Ok(())
}

#[test]
fn cancel_22_service_and_drain_real_pending() -> downstream::TestResult {
    let bus = InMemoryTransport::with_limits(
        TransportId(1),
        up_rust::InMemoryConfig {
            depth: 1,
            listeners: 1,
            waiters: 1,
        },
    )?;
    let rec = Arc::new(Recorder::pausing(4));
    let guard = block_on(bus.register_listener(&topic()?, None, rec.clone()))?;
    let mut idle = Box::pin(bus.service_once());
    assert!(downstream::poll_once(idle.as_mut()).is_pending());
    assert_eq!(bus.active_waiter_count(), 1);
    drop(idle);
    assert_eq!(bus.active_waiter_count(), 0);
    let mut worker = Box::pin(bus.service_once());
    let wake = Arc::new(CountingWaker::default());
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = Context::from_waker(&waker);
    assert!(worker.as_mut().poll(&mut cx).is_pending());
    let mut send = Box::pin(bus.send(message(1, None)?));
    assert!(downstream::poll_once(send.as_mut()).is_pending());
    drop(send);
    assert!(wake.0.load(Ordering::SeqCst) > 0);
    assert!(worker.as_mut().poll(&mut cx).is_pending());
    assert_eq!(rec.counts(), (1, 0));
    drop(worker);
    let mut drive = Box::pin(bus.deliver_pending());
    assert!(drive.as_mut().poll(&mut cx).is_pending());
    drop(drive);
    let mut drain = Box::pin(guard.drain());
    assert!(drain.as_mut().poll(&mut cx).is_pending());
    drop(drain);
    assert_eq!(rec.counts(), (1, 0));
    assert!(block_on(bus.service_once()));
    assert_eq!(rec.counts(), (1, 1));
    block_on(guard.drain())?;
    assert_eq!(bus.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn cancel_23_fused_reservation_and_receipt_real_pending() -> downstream::TestResult {
    use downstream::network::Link;
    let net = Arc::new(NetworkTransport::with_depth(
        TransportId(7),
        LocalAuthority::unnamed(),
        1,
    )?);
    let route = net.prepare_owned_route(OwnedRouteConfig::new(
        RouteDirection::Bidirectional,
        &topic()?,
        None,
        OwnedBudget::new()
            .with_sender_limit(1)
            .with_receiver_limit(1)
            .with_return_limit(1)
            .with_work_limit(1)
            .with_max_payload_bytes(8),
    )?);
    let handle = TransportHandle::new(TransportId(7)).with_owned(net.clone())?;
    net.set_link(Link::DelayedAck);
    for cut in 1..=3 {
        let held = block_on(net.reserve_owned(route, None))?;
        let mut request = handle.reserve_owned_static(route, None);
        assert!(downstream::poll_once(request.as_mut()).is_pending());
        assert_eq!(net.active_waiter_count(), 1);
        drop(request);
        assert_eq!(net.active_waiter_count(), 0);
        let mut send = Box::pin(up_rust::UOwnedTransportExt::send_owned(
            net.clone(),
            route,
            message(cut, None)?.into(),
        ));
        let witness = send.witness();
        assert!(downstream::poll_once(send.as_mut()).is_pending());
        assert_eq!(
            (
                net.active_waiter_count(),
                net.open_reservations(),
                net.queued_frames()
            ),
            (1, 1, 0)
        );
        drop(held);
        if cut > 1 {
            assert!(downstream::poll_once(send.as_mut()).is_pending());
            assert_eq!(
                (
                    net.active_waiter_count(),
                    net.open_reservations(),
                    net.queued_frames()
                ),
                (0, 0, 1)
            );
        }
        if cut == 3 {
            assert_eq!(downstream::poll_once(send.as_mut()), Poll::Ready(Ok(())));
        }
        drop(send);
        assert_eq!((net.active_waiter_count(), net.open_reservations()), (0, 0));
        if cut > 1 {
            assert_eq!(witness.exposure(), Exposure::Uncertain);
            assert_eq!(block_on(net.receive_owned(route))?.id(), id(cut));
        } else {
            assert_eq!(witness.exposure(), Exposure::NotExposed);
        }
        assert_eq!(net.queued_frames(), 0);
    }
    Ok(())
}

#[test]
fn cancel_24_static_typed_and_forward_real_pending() -> downstream::TestResult {
    let bus = Arc::new(WaitingLoanTransport::with_capacity(TransportId(8), 1, 64)?);
    let handle = TransportHandle::new(TransportId(8)).with_zero_copy(bus.clone())?;
    let setup = fixed_sample_setup()?;
    let hdr = header(1, true)?;
    let format = WireFormatId(41);
    let layout = LayoutIdentity::of::<NativeSample>();
    let key = bus.prepare_typed_route(setup, &hdr, format, layout)?;
    let binding = RouteBinding::new(key, setup, &hdr, format, RAW, layout)?;
    let typed = TypedRoute::try_from_shared(bus.clone(), binding)?;
    let pending = |count| assert_eq!(bus.active_waiter_count(), count);
    macro_rules! cut {
        ($operation:expr) => {{
            let mut operation = Box::pin($operation);
            assert!(downstream::poll_once(operation.as_mut()).is_pending());
            pending(1);
            drop(operation);
            pending(0);
        }};
    }
    cut!(handle.receive_loan_owned(key));
    cut!(typed.inspect_frame(format, &NativeSampleCodec));
    cut!(typed.inspect(format, &NativeSampleCodec));
    let grant = block_on(typed.loan_uninit::<NativeSample>(&hdr))?;
    cut!(typed.loan_uninit_owned::<NativeSample>(hdr.clone()));
    cut!(typed.loan_uninit::<NativeSample>(&hdr));
    cut!(handle.reserve_loan_owned(key, hdr.clone(), Some(8)));
    grant.abort();
    assert_eq!(bus.free_slots(), 1);
    let fresh = header(2, true)?;
    block_on(
        block_on(typed.loan_uninit::<NativeSample>(&fresh))?
            .write(&NativeSample(42), &NativeSampleCodec)?
            .commit()?,
    )?;
    assert_eq!(
        block_on(typed.inspect_frame(format, &NativeSampleCodec))?,
        (fresh, NativeSample(42))
    );
    assert!(bus.all_free_slots_zeroed());
    let mut dest = WaitingLoanTransport::with_capacity(TransportId(9), 1, 64)?;
    dest.delay_receipts(1);
    let target = dest.prepare_route(loan_setup(8)?)?;
    cut!(forward_route(&*bus, key, &dest, target));
    let source = InMemoryTransport::try_new(TransportId(2))?;
    let route = source.prepare_loan_route(loan_setup(8)?)?;
    for explicit_slot in [false, true] {
        let request = LoanRequest::new(route, &hdr, Some(8))?;
        let tx = source
            .try_reserve_loan(request)?
            .write_all(b"12345678")
            .map_err(|e| e.abandon())?;
        block_on(tx.commit()?)?;
        let read = block_on(source.receive_loan(route))?;
        let mut send: BoxFuture<'_, _> = if explicit_slot {
            let slot = dest.try_reserve_loan(LoanRequest::new(target, &hdr, Some(8))?)?;
            Box::pin(up_rust::forward_loan_into(read, slot))
        } else {
            Box::pin(forward_loan(read, &dest, target))
        };
        assert!(downstream::poll_once(send.as_mut()).is_pending());
        assert_eq!(source.pool().free_slots(), source.pool().slot_count());
        drop(send);
        assert_eq!(dest.free_slots(), 1);
    }
    Ok(())
}

#[test]
fn cancel_25_driver_quota_and_concurrent_poll() -> downstream::TestResult {
    let owner = ServiceOwner::try_new(65, 1, 2)?;
    let rec = Arc::new(Recorder::default());
    let filter = MessageFilter::new(&topic()?, None)?;
    let (_mailbox, guard) =
        owner.attach(&LocalAuthority::unnamed(), filter.clone(), rec.clone())?;
    for n in 1..=65 {
        drop(owner.publish(
            &LocalAuthority::unnamed(),
            message(n, None)?,
            &AtomicBool::new(false),
        )?);
    }
    let mut drive = Box::pin(owner.deliver_pending());
    let wake = Arc::new(CountingWaker::default());
    let waker = Waker::from(Arc::clone(&wake));
    assert!(
        drive
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    assert_eq!(rec.counts(), (64, 64));
    assert!(wake.0.load(Ordering::SeqCst) > 0);
    drop(drive);
    block_on(owner.deliver_pending());
    assert_eq!(rec.counts(), (65, 65));
    block_on(guard.drain())?;

    // A service tick is a single poll without an observer. Saturating the
    // observer table must not prevent that poll from completing a callback.
    struct ParkOnce(AtomicUsize);
    impl UListener for ParkOnce {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(poll_fn(|_| {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }))
        }
    }
    let one = ServiceOwner::try_new(1, 1, 1)?;
    let parked = Arc::new(ParkOnce(AtomicUsize::new(0)));
    let (_m, g) = one.attach(&LocalAuthority::unnamed(), filter.clone(), parked.clone())?;
    let mut observer = Box::pin(one.publish(
        &LocalAuthority::unnamed(),
        message(1, None)?,
        &AtomicBool::new(false),
    )?);
    assert!(downstream::poll_once(observer.as_mut()).is_pending());
    assert_eq!(one.active_waiter_count(), 1);
    assert_eq!(one.service(&mut Context::from_waker(Waker::noop()), 1), 1);
    assert_eq!(parked.0.load(Ordering::SeqCst), 2);
    assert_eq!(one.active_waiter_count(), 0);
    assert_eq!(
        downstream::poll_once(observer.as_mut()),
        Poll::Ready(Ok(()))
    );
    block_on(g.drain())?;

    struct Busy(
        std::sync::mpsc::Sender<()>,
        Mutex<std::sync::mpsc::Receiver<()>>,
    );
    impl UListener for Busy {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let _ = self.0.send(());
                let _ = lock(&self.1).recv_timeout(std::time::Duration::from_secs(5));
            })
        }
    }
    let (enter, entered) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let (_busy, g) = owner.attach(
        &LocalAuthority::unnamed(),
        filter,
        Arc::new(Busy(enter, Mutex::new(wait))),
    )?;
    let delivery = owner.publish(
        &LocalAuthority::unnamed(),
        message(66, None)?,
        &AtomicBool::new(false),
    )?;
    let worker = std::thread::spawn(move || block_on(delivery));
    entered.recv_timeout(std::time::Duration::from_secs(5))?;
    let mut contender = Box::pin(owner.deliver_pending());
    assert!(downstream::poll_once(contender.as_mut()).is_pending());
    assert_eq!(owner.active_waiter_count(), 3);
    drop(contender);
    assert_eq!(owner.active_waiter_count(), 1);
    release.send(())?;
    worker.join().map_err(|_| "worker")??;
    block_on(g.drain())?;
    assert_eq!(owner.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn cancel_27_tick_discards_pending_driver_and_resumes_callback() -> downstream::TestResult {
    for delay in [1, 2] {
        let owner = ServiceOwner::try_new(1, 1, 1)?;
        let sink = Arc::new(Recorder::pausing(delay));
        let (_mailbox, guard) = owner.attach(
            &LocalAuthority::unnamed(),
            MessageFilter::new(&topic()?, None)?,
            sink.clone(),
        )?;
        let msg = message(1, None)?;
        drop(owner.publish(
            &LocalAuthority::unnamed(),
            msg.clone(),
            &AtomicBool::new(false),
        )?);
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(sink.counts(), (0, 0));
        for _ in 0..delay {
            assert_eq!(owner.service(&mut cx, 1), 1);
            assert_eq!(sink.counts(), (1, 0));
            assert_eq!(owner.active_waiter_count(), 0);
        }
        assert_eq!(owner.service(&mut cx, 1), 1);
        assert_eq!(owner.service(&mut cx, 1), 0);
        assert_eq!(sink.counts(), (1, 1));
        assert_eq!(sink.finished(), [msg]);
        assert_eq!(owner.active_waiter_count(), 0);
        block_on(guard.drain())?;
    }
    Ok(())
}

#[test]
fn cancel_28_delayed_forward_route_cancellation() -> downstream::TestResult {
    let mut checked = 0usize;
    for delay in [1usize, 2] {
        let source = InMemoryTransport::try_new(TransportId(81))?;
        let from = source.prepare_loan_route(loan_setup(8)?)?;
        let mut dest = WaitingLoanTransport::with_capacity(TransportId(82), 1, 8)?;
        dest.delay_receipts(delay);
        let to = dest.prepare_route(loan_setup(8)?)?;
        let pending_polls = delay.saturating_mul(2);
        for cut in 0..=pending_polls.saturating_add(1) {
            for kind in MODES {
                let hdr = header(u64::try_from(checked)?.saturating_add(1), true)?;
                let enqueue = || -> downstream::TestResult {
                    let slot = source.try_reserve_loan(LoanRequest::new(from, &hdr, Some(4))?)?;
                    let filled = slot.write_all(b"data").map_err(|e| e.abandon())?;
                    block_on(filled.commit()?)?;
                    Ok(())
                };
                enqueue()?;
                let prior = dest.aborts();
                let mut pending = 0usize;
                let mut forwarded = Box::pin(forward_route(&source, from, &dest, to));
                let polls = &mut pending;
                let source_pool = source.pool();
                let target = &dest;
                let measured = poll_fn(move |cx| {
                    let polled = forwarded.as_mut().poll(cx);
                    assert_eq!(source_pool.free_slots(), source_pool.slot_count());
                    match &polled {
                        Poll::Pending => {
                            assert_eq!(target.free_slots(), 0);
                            *polls = polls.saturating_add(1);
                        }
                        Poll::Ready(result) => {
                            assert!(matches!(result, Ok(up_rust::ForwardPath::Copied)))
                        }
                    }
                    polled.map(|_| ())
                });
                execute_cut(Box::pin(measured), cut);
                assert_eq!(pending, cut.min(pending_polls));
                let issued = cut > delay;
                let aborted = cut != 0 && !issued;
                assert_eq!(dest.aborts(), prior.saturating_add(usize::from(aborted)));
                assert_eq!(dest.queued(to), usize::from(issued));
                assert_eq!(dest.free_slots(), usize::from(!issued));
                assert!(dest.all_free_slots_zeroed());
                let retry = kind == CutKind::DropThenRetry && !issued;
                if cut == 0 {
                    assert_eq!(
                        source.pool().free_slots().saturating_add(1),
                        source.pool().slot_count()
                    );
                    if !retry {
                        let retained = block_on(source.receive_loan(from))?;
                        assert_eq!(retained.attributes(), &hdr);
                        assert!(retained.with_payload(|p| p == Some(&b"data"[..]))?);
                    }
                } else {
                    assert_eq!(source.pool().free_slots(), source.pool().slot_count());
                    if retry {
                        enqueue()?;
                    }
                }
                if retry {
                    assert_eq!(
                        block_on(forward_route(&source, from, &dest, to))
                            .map_err(|e| e.abandon())?,
                        up_rust::ForwardPath::Copied
                    );
                }
                if issued || retry {
                    assert_eq!(dest.queued(to), 1);
                    let rx = block_on(dest.receive_loan(to))?;
                    assert_eq!(rx.attributes(), &hdr);
                    assert!(rx.with_payload(|p| p == Some(&b"data"[..]))?);
                }
                assert_eq!(source.pool().free_slots(), source.pool().slot_count());
                assert_eq!(source.active_waiter_count(), 0);
                assert_eq!(dest.queued(to), 0);
                assert_eq!(dest.free_slots(), 1);
                assert_eq!(dest.active_waiter_count(), 0);
                assert!(dest.all_free_slots_zeroed());
                checked = checked.saturating_add(1);
            }
        }
    }
    assert_eq!(checked, 20);
    Ok(())
}

#[test]
fn cancel_29_coalesced_nested_delivery_waits_for_parked_callback_on_close() -> downstream::TestResult
{
    // Part A: Self-mailbox coalescing (WorkItem::Delivery range (0, 1)) across mailbox close.
    struct SelfCoalescing {
        bus: Weak<InMemoryTransport>,
        gate: Arc<Gate>,
        started: AtomicUsize,
        finished: AtomicUsize,
        nested_msg: UMessage,
    }
    impl UListener for SelfCoalescing {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                if self.started.fetch_add(1, Ordering::SeqCst) == 0 {
                    if let Some(bus) = self.bus.upgrade() {
                        let _ = bus.send(self.nested_msg.clone()).await;
                    }
                    self.gate.wait().await;
                }
                self.finished.fetch_add(1, Ordering::SeqCst);
            })
        }
    }

    let bus = Arc::new(InMemoryTransport::try_new(TransportId(91))?);
    let gate = Arc::new(Gate::default());
    let listener = Arc::new(SelfCoalescing {
        bus: Arc::downgrade(&bus),
        gate: Arc::clone(&gate),
        started: AtomicUsize::new(0),
        finished: AtomicUsize::new(0),
        nested_msg: message(2, None)?,
    });
    let guard = block_on(bus.register_listener(&topic()?, None, listener.clone()))?;

    let mut send_0 = Box::pin(bus.send(message(1, None)?));
    assert!(downstream::poll_once(send_0.as_mut()).is_pending());
    assert_eq!(
        (
            listener.started.load(Ordering::SeqCst),
            listener.finished.load(Ordering::SeqCst)
        ),
        (1, 0)
    );

    // Closing drops queued message #1 while callback #0 is parked; coalesced range (0..=1) must stay pending.
    let mut unreg = Box::pin(guard.unregister());
    assert!(downstream::poll_once(unreg.as_mut()).is_pending());
    assert_eq!(bus.metrics().closed_dropped_messages, 1);
    assert!(downstream::poll_once(send_0.as_mut()).is_pending());
    assert_eq!(listener.finished.load(Ordering::SeqCst), 0);

    gate.open();
    assert_eq!(block_on(send_0), Ok(()));
    assert_eq!(
        (
            listener.started.load(Ordering::SeqCst),
            listener.finished.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
    assert_eq!(block_on(unreg), Ok(()));
    assert_eq!(bus.active_waiter_count(), 0);

    // Part B: ParkedCallback::deliveries cross-mailbox coalescing range (0, 1) across peer close.
    struct Caller {
        bus: Weak<InMemoryTransport>,
        gate: Arc<Gate>,
        msgs: [UMessage; 2],
    }
    impl UListener for Caller {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                if let Some(bus) = self.bus.upgrade() {
                    for msg in &self.msgs {
                        let _ = bus.send(msg.clone()).await;
                    }
                }
                self.gate.wait().await;
            })
        }
    }

    let bus_b = Arc::new(InMemoryTransport::try_new(TransportId(92))?);
    let (peer_gate, caller_gate) = (Arc::new(Gate::default()), Arc::new(Gate::default()));
    let topic_a: up_rust::UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
    let topic_b: up_rust::UUri = "//vehicle-1/10AB/1/1/8002".parse()?;
    let pub_msg = |n, t: &up_rust::UUri| -> Result<UMessage, Box<dyn std::error::Error>> {
        Ok(UMessage::from_parts(
            up_rust::UAttributes::publish(id(n), t.clone())?,
            None,
        )?)
    };
    let peer_guard = block_on(bus_b.register_listener(&topic_b, None, peer_gate.clone()))?;
    let caller_guard = block_on(bus_b.register_listener(
        &topic_a,
        None,
        Arc::new(Caller {
            bus: Arc::downgrade(&bus_b),
            gate: Arc::clone(&caller_gate),
            msgs: [pub_msg(11, &topic_b)?, pub_msg(12, &topic_b)?],
        }),
    ))?;

    let mut send_a = Box::pin(bus_b.send(pub_msg(10, &topic_a)?));
    assert!(downstream::poll_once(send_a.as_mut()).is_pending());
    assert_eq!(
        (
            peer_gate.inside.load(Ordering::SeqCst),
            peer_gate.done.load(Ordering::SeqCst)
        ),
        (1, 0)
    );

    let mut peer_unreg = Box::pin(peer_guard.unregister());
    assert!(downstream::poll_once(peer_unreg.as_mut()).is_pending());
    drop(send_a);

    let mut fresh = Box::pin(bus_b.deliver_pending());
    assert!(downstream::poll_once(fresh.as_mut()).is_pending());
    caller_gate.open();
    // Caller finishes, but peer #0 is still parked, so fresh driver must stay pending.
    assert!(downstream::poll_once(fresh.as_mut()).is_pending());
    assert_eq!(peer_gate.done.load(Ordering::SeqCst), 0);

    peer_gate.open();
    block_on(fresh);
    assert_eq!(peer_gate.done.load(Ordering::SeqCst), 1);
    assert_eq!(block_on(peer_unreg), Ok(()));
    assert_eq!(block_on(caller_guard.unregister()), Ok(()));
    assert_eq!(bus_b.active_waiter_count(), 0);
    Ok(())
}
