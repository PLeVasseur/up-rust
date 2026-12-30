// SPDX-License-Identifier: Apache-2.0
//! Cancellation, listener progress and cleanup across transport operations.

// A wrong count or index should stop the test.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod downstream;

use std::error::Error;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, OnceLock, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use downstream::network::NetworkTransport;
use downstream::waiting_loan::WaitingLoanTransport;
use downstream::{
    CountingWaker, Gate, Recorder, TestResult, block_on, code, drop_after, header, id, lock,
    message, poll_once, topic,
};
use up_rust::{
    AdmissionPath, BoxFuture, InMemoryTransport, ListenerGuard, LoanRequest, OwnedBudget,
    OwnedFrame, OwnedRouteConfig, RouteDirection, RouteSetup, TransportHandle, TransportId,
    UAttributes, UCode, UListener, UMessage, UOwnedTransport, UStatus, UTransport, UUri,
    UZeroCopyByteTransport, ZeroCopyPool,
};

fn bus() -> Result<Arc<InMemoryTransport>, UStatus> {
    Ok(Arc::new(InMemoryTransport::try_with_pool(
        TransportId(1),
        InMemoryTransport::DEFAULT_CAPACITY,
        ZeroCopyPool::try_new(0, 0)?,
    )?))
}

// --- Classic ---------------------------------------------------------------

#[test]
fn a_send_dropped_at_any_poll_reaches_every_listener_or_none() -> TestResult {
    let mut completed = false;
    for cut in 0..8 {
        for through_handle in [false, true] {
            let bus = bus()?;
            let handle = TransportHandle::new(TransportId(1)).with_classic(bus.clone())?;
            let listeners = [
                Recorder::pausing(1),
                Recorder::pausing(4),
                Recorder::default(),
            ];
            let listeners = listeners.map(Arc::new);
            let mut guards = Vec::new();
            for listener in &listeners {
                guards.push(block_on(bus.register_listener(
                    &topic()?,
                    None,
                    listener.clone(),
                ))?);
            }
            let sent = message(1, Some(b"x"))?;
            let outcome = if through_handle {
                let send = handle.send(sent.clone());
                drop_after(Box::pin(async { send.await.map(|_| ()) }), cut)
            } else {
                drop_after(bus.send(sent.clone()), cut)
            };
            for polls in 0..3 {
                let _ = drop_after(Box::pin(bus.deliver_pending()), polls);
            }
            block_on(bus.deliver_pending());

            let expected = if cut == 0 { vec![] } else { vec![sent] };
            for listener in &listeners {
                assert_eq!(listener.finished(), expected, "dropped after {cut} polls");
                assert_eq!(listener.counts(), (expected.len(), expected.len()));
            }
            assert_eq!(bus.queued_messages(), 0);
            assert_eq!(bus.active_waiter_count(), 0);
            completed |= outcome == Some(Ok(()));
        }
    }
    assert!(completed, "the last cuts must lie behind the end");
    Ok(())
}

#[test]
fn a_message_that_does_not_fit_every_queue_reaches_no_listener() -> TestResult {
    let pool = ZeroCopyPool::try_new(0, 0)?;
    let bus = InMemoryTransport::try_with_pool(TransportId(1), 1, pool)?;
    let (slow, fast) = (
        Arc::new(Recorder::pausing(3)),
        Arc::new(Recorder::default()),
    );
    let any: UUri = "//*/FFFF/FFFF/FF/FFFF".parse()?;
    let _guard0 = block_on(bus.register_listener(&any, None, fast.clone()))?;
    let _guard1 = block_on(bus.register_listener(&topic()?, None, slow.clone()))?;
    for number in [1, 2] {
        assert_eq!(drop_after(bus.send(message(number, None)?), 1), None);
    }
    assert_eq!(fast.counts(), (2, 2));
    let refused = block_on(bus.send(message(3, None)?)).map_err(|e| e.into_parts().0);
    assert_eq!(code(refused), Some(UCode::ResourceExhausted));
    block_on(bus.deliver_pending());
    assert_eq!((fast.counts(), slow.counts()), ((2, 2), (2, 2)));
    assert_eq!(bus.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn futures_that_complete_at_once_do_nothing_unpolled() -> TestResult {
    let bus = bus()?;
    let handle = TransportHandle::new(TransportId(1)).with_classic(bus.clone())?;
    let topic = topic()?;
    drop(bus.register_listener(&topic, None, Arc::new(Recorder::default())));
    drop(handle.send(message(99, None)?));
    assert_eq!(bus.queued_messages(), 0, "an unpolled handle.send sent it");
    block_on(bus.send(message(1, None)?))?;
    assert_eq!(bus.queued_messages(), 1, "an unpolled registration listens");
    drop(bus.receive(&topic, None));
    assert_eq!(bus.queued_messages(), 1, "an unpolled receive took it");
    let rec = Arc::new(Recorder::pausing(2));
    let guard = block_on(bus.register_listener(&topic, None, rec.clone()))?;
    drop(guard.unregister());
    assert_eq!(drop_after(bus.send(message(2, None)?), 1), None);
    drop(bus.deliver_pending());
    drop(bus.service_once());
    assert_eq!(rec.counts(), (1, 0), "unpolled drain/service advanced work");
    block_on(bus.deliver_pending());
    assert_eq!(rec.counts(), (1, 1));
    block_on(guard.unregister())?;
    let received = drop_after(bus.receive(&topic, None), 1).ok_or("ready at once")?;
    assert_eq!(received?.id(), id(1));
    assert_eq!(
        code(block_on(bus.receive(&topic, None))),
        Some(UCode::NotFound)
    );
    Ok(())
}

#[test]
fn an_unregistration_dropped_at_any_poll_can_be_repeated_or_driven_by_deliver_pending() -> TestResult
{
    for cut in 0..6 {
        let bus = bus()?;
        let listener = Arc::new(Recorder::pausing(3));
        let registered = block_on(bus.register_listener(&topic()?, None, listener.clone()))?;
        for number in [1, 2] {
            assert_eq!(drop_after(bus.send(message(number, None)?), 1), None);
        }
        let outcome = drop_after(registered.unregister(), cut);
        if cut == 1 {
            // Closed mailbox drops msg 2; deliver_pending drives callback 1 without a second unregister.
            assert_eq!(bus.metrics().closed_dropped_messages, 1);
            block_on(bus.deliver_pending());
            assert_eq!((listener.counts(), bus.leaving_count()), ((1, 1), 0));
            assert_eq!(drop_after(registered.unregister(), 1), Some(Ok(())));
            assert_eq!(
                code(block_on(registered.unregister())),
                Some(UCode::NotFound)
            );
        } else {
            let again = block_on(registered.unregister());
            match outcome {
                Some(first) => {
                    assert_eq!(first, Ok(()));
                    assert_eq!(code(again), Some(UCode::NotFound));
                }
                None => assert_eq!(again, Ok(())),
            }
            assert_eq!(listener.counts(), (1, 1), "dropped after {cut} polls");
        }
        block_on(bus.send(message(3, None)?))?;
        assert_eq!(
            (
                listener.counts(),
                bus.queued_messages(),
                bus.active_waiter_count()
            ),
            ((1, 1), 1, 0)
        );
    }
    Ok(())
}

#[test]
fn self_unregister_with_queued_successor_retires_via_deliver_pending() -> TestResult {
    let bus = bus()?;
    let gate = Arc::new(Gate::default());
    let gate_clone = gate.clone();
    let self_unreg = Reentrant::new(&bus, move |_bus: Arc<InMemoryTransport>, own, _| {
        let gate = gate_clone.clone();
        Box::pin(async move {
            gate.wait().await;
            own.unregister().await
        })
    });
    let own = Arc::new(block_on(bus.register_listener(
        &topic()?,
        None,
        self_unreg.clone(),
    ))?);
    self_unreg.own_id.set(own).map_err(|_| "set once")?;
    assert_eq!(drop_after(bus.send(message(1, None)?), 1), None);
    assert_eq!(drop_after(bus.send(message(2, None)?), 1), None);

    gate.open();
    assert_eq!(drop_after(Box::pin(bus.deliver_pending()), 1), None);
    assert_eq!(
        (bus.metrics().closed_dropped_messages, bus.leaving_count()),
        (1, 1)
    );
    block_on(bus.deliver_pending());
    assert_eq!(*lock(&self_unreg.outcomes), [Ok(())]);
    assert_eq!((bus.leaving_count(), bus.active_waiter_count()), (0, 0));
    Ok(())
}

/// Does something with the transport from inside its callback.
struct Reentrant<F> {
    bus: Weak<InMemoryTransport>,
    act: F,
    own_id: OnceLock<Arc<ListenerGuard>>,
    outcomes: Mutex<Vec<Result<(), UStatus>>>,
    active: AtomicBool,
}

impl<F> Reentrant<F>
where
    F: Fn(
        Arc<InMemoryTransport>,
        Arc<ListenerGuard>,
        UMessage,
    ) -> BoxFuture<'static, Result<(), UStatus>>,
{
    fn new(bus: &Arc<InMemoryTransport>, act: F) -> Arc<Self> {
        Arc::new(Reentrant {
            bus: Arc::downgrade(bus),
            act,
            own_id: OnceLock::new(),
            outcomes: Mutex::default(),
            active: AtomicBool::new(false),
        })
    }
}

impl<F> UListener for Reentrant<F>
where
    F: Fn(
            Arc<InMemoryTransport>,
            Arc<ListenerGuard>,
            UMessage,
        ) -> BoxFuture<'static, Result<(), UStatus>>
        + Send
        + Sync,
{
    fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            assert!(
                !self.active.swap(true, Ordering::SeqCst),
                "callbacks overlap"
            );
            if let (Some(bus), Some(own)) = (self.bus.upgrade(), self.own_id.get()) {
                let outcome = (self.act)(bus, own.clone(), message).await;
                downstream::Yield(1).await;
                lock(&self.outcomes).push(outcome);
            }
            self.active.store(false, Ordering::SeqCst);
        })
    }
}

#[test]
fn a_callback_can_unregister_itself() -> TestResult {
    const MAX_POLLS: usize = 16;
    let bus = bus()?;
    let listener = Reentrant::new(&bus, |_bus: Arc<InMemoryTransport>, own, _| {
        Box::pin(async move { own.unregister().await })
    });
    let own = block_on(bus.register_listener(&topic()?, None, listener.clone()))?;
    let own = Arc::new(own);
    listener.own_id.set(own.clone()).map_err(|_| "set once")?;

    // Bound polls so a callback waiting on itself fails deterministically instead of hanging.
    let mut fut = bus.send(message(1, None)?);
    let wakes = Arc::new(CountingWaker::default());
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    let mut finished = None;
    for _ in 0..MAX_POLLS {
        let before = wakes.0.load(Ordering::SeqCst);
        match std::pin::Pin::new(&mut fut).poll(&mut cx) {
            Poll::Ready(out) => {
                finished = Some(out);
                break;
            }
            Poll::Pending => assert!(wakes.0.load(Ordering::SeqCst) > before),
        }
    }
    finished.ok_or("self-unregister exceeded poll bound")??;
    assert_eq!(*lock(&listener.outcomes), [Ok(())]);
    assert_eq!(code(block_on(own.unregister())), Some(UCode::NotFound));
    block_on(bus.send(message(2, None)?))?;
    assert_eq!(bus.queued_messages(), 1);
    Ok(())
}

#[test]
fn a_callback_can_send_on_its_own_transport_even_with_one_waiter() -> TestResult {
    let bus = Arc::new(InMemoryTransport::with_limits(
        TransportId(1),
        up_rust::InMemoryConfig {
            depth: 4,
            listeners: 4,
            waiters: 1,
        },
    )?);
    let listener = Reentrant::new(&bus, |bus: Arc<InMemoryTransport>, _, message: UMessage| {
        Box::pin(async move {
            let number = message.id().lsb() & 0xFF;
            if number < 3 {
                let source = message.attributes().source().clone();
                let next = UAttributes::publish(id(number + 1), source)?;
                bus.send(UMessage::from_parts(next, None)?)
                    .await
                    .map_err(|e| e.into_parts().0)?;
                bus.deliver_pending().await;
            }
            Ok(())
        })
    });
    let own = Arc::new(block_on(bus.register_listener(
        &topic()?,
        None,
        listener.clone(),
    ))?);
    listener.own_id.set(own).map_err(|_| "set once")?;
    block_on(bus.send(message(1, None)?))?;
    assert_eq!(*lock(&listener.outcomes), [Ok(()), Ok(()), Ok(())]);
    assert_eq!(bus.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn foreign_unregister_and_drain_abort_immediately_inside_callback() -> TestResult {
    let bus = bus()?;
    let peer_gate = Arc::new(Gate::default());
    let peer = Arc::new(block_on(bus.register_listener(
        &topic()?,
        None,
        peer_gate.clone(),
    ))?);
    let peer_for_cb = peer.clone();
    let caller = Reentrant::new(&bus, move |_, own, _| {
        let peer = peer_for_cb.clone();
        Box::pin(async move {
            assert_eq!(code(peer.unregister().await), Some(UCode::Aborted));
            assert_eq!(code(peer.drain().await), Some(UCode::Aborted));
            own.unregister().await
        })
    });
    let own = Arc::new(block_on(bus.register_listener(
        &topic()?,
        None,
        caller.clone(),
    ))?);
    caller.own_id.set(own).map_err(|_| "set once")?;

    let mut send = Box::pin(bus.send(message(1, None)?));
    assert!(poll_once(send.as_mut()).is_pending());
    peer_gate.open();
    block_on(send)?;
    assert_eq!(*lock(&caller.outcomes), [Ok(())]);
    // Outside any callback, unregistering the peer still succeeds cleanly.
    block_on(peer.unregister())?;
    assert_eq!(bus.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn reentrant_listener_drop_does_not_deadlock_deliver_pending_or_unregister() -> TestResult {
    struct ReentrantDropListener {
        bus: Weak<InMemoryTransport>,
        own_id: OnceLock<Arc<ListenerGuard>>,
        drops: Arc<AtomicUsize>,
        observed_queued: Arc<AtomicUsize>,
    }

    impl UListener for ReentrantDropListener {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                if let (Some(_bus), Some(own)) = (self.bus.upgrade(), self.own_id.get()) {
                    let _ = own.unregister().await;
                }
                downstream::Yield(1).await;
            })
        }
    }

    impl Drop for ReentrantDropListener {
        fn drop(&mut self) {
            if let Some(bus) = self.bus.upgrade() {
                // Re-enters `bus.classic` mutex inside `UListener::drop`!
                self.observed_queued
                    .store(bus.queued_messages(), Ordering::SeqCst);
            }
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    for via_unregister in [false, true] {
        let bus = bus()?;
        let drops = Arc::new(AtomicUsize::new(0));
        let observed = Arc::new(AtomicUsize::new(usize::MAX));
        let listener = Arc::new(ReentrantDropListener {
            bus: Arc::downgrade(&bus),
            own_id: OnceLock::new(),
            drops: drops.clone(),
            observed_queued: observed.clone(),
        });
        let own = Arc::new(block_on(bus.register_listener(
            &topic()?,
            None,
            listener.clone(),
        ))?);
        listener.own_id.set(own).map_err(|_| "set once")?;
        drop(listener); // Transport now holds the only Arc to listener!
        if via_unregister {
            let other_topic: UUri = "//vehicle-1/10AB/1/1/8002".parse()?;
            let other_id =
                block_on(bus.register_listener(&other_topic, None, Arc::new(Recorder::default())))?;
            block_on(bus.send(message(1, None)?))?;
            block_on(other_id.unregister())?;
        } else {
            assert_eq!(drop_after(bus.send(message(1, None)?), 1), None);
            block_on(bus.deliver_pending());
        }
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(observed.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

#[test]
fn cancelled_drain_wakers_are_reclaimed_immediately() -> TestResult {
    let bus = bus()?;
    let gate = Arc::new(Gate::default());
    let _guard3 = block_on(bus.register_listener(&topic()?, None, gate.clone()))?;
    let mut sender = bus.send(message(1, None)?);
    assert!(poll_once(std::pin::Pin::new(&mut sender)).is_pending());
    drop(sender);

    let rounds: usize = 32;
    let mut weaks = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let token = Arc::new(CountingWaker::default());
        weaks.push(Arc::downgrade(&token));
        let waker = Waker::from(token);
        let mut drain = Box::pin(bus.deliver_pending());
        assert!(
            drain
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        drop(drain);
    }
    // Every single cancelled waker must already be dropped (strong_count == 0) WITHOUT waking the callback!
    for (idx, weak) in weaks.iter().enumerate() {
        assert_eq!(
            weak.strong_count(),
            0,
            "cancelled waker {idx} leaked inside mailbox Waiters!"
        );
    }
    assert_eq!(bus.active_waiter_count(), 0);

    gate.open();
    block_on(bus.deliver_pending());
    assert_eq!(gate.done.load(Ordering::SeqCst), 1);
    assert_eq!(bus.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn a_panicking_listener_does_not_block_the_others() -> TestResult {
    struct Panics;
    impl UListener for Panics {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async { resume_unwind(Box::new("listener defect")) })
        }
    }
    let bus = bus()?;
    let registered = block_on(bus.register_listener(&topic()?, None, Arc::new(Panics)))?;
    let recorder = Arc::new(Recorder::default());
    let _guard4 = block_on(bus.register_listener(&topic()?, None, recorder.clone()))?;
    let sent = message(1, None)?;
    let unwound = catch_unwind(AssertUnwindSafe(|| block_on(bus.send(sent))));
    assert!(unwound.is_err());
    block_on(bus.deliver_pending());
    assert_eq!(recorder.counts(), (1, 1));
    block_on(registered.unregister())?;
    block_on(bus.send(message(2, None)?))?;
    assert_eq!(recorder.counts(), (2, 2));

    struct PanicFast;
    impl UListener for PanicFast {
        fn try_on_receive(&self, _: UMessage) -> Result<(), UMessage> {
            resume_unwind(Box::new("fast"))
        }
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }
    let fast_guard = block_on(bus.register_listener(&topic()?, None, Arc::new(PanicFast)))?;
    let msg = message(3, None)?;
    assert!(catch_unwind(AssertUnwindSafe(|| block_on(bus.send(msg)))).is_err());
    block_on(fast_guard.drain())?;
    Ok(())
}

#[test]
fn large_fanout_sleeps_across_quota_yields_and_keeps_racing_wakes() -> TestResult {
    use up_rust::InMemoryConfig;

    // Poll only when scheduled, bounding a broken self-wake loop.
    fn run(driver: &mut BoxFuture<'_, bool>, wakes: &Arc<CountingWaker>) -> Poll<bool> {
        let waker = Waker::from(wakes.clone());
        for _ in 0..12 {
            if wakes.0.swap(0, Ordering::SeqCst) == 0 {
                return Poll::Pending;
            }
            let result = driver.as_mut().poll(&mut Context::from_waker(&waker));
            if result.is_ready() {
                return result;
            }
        }
        assert_eq!(
            wakes.0.load(Ordering::SeqCst),
            0,
            "idle driver kept rescheduling"
        );
        Poll::Pending
    }

    for n in [65, 129] {
        for owner in [false, true] {
            for race in [false, true] {
                let bus = InMemoryTransport::with_limits(
                    TransportId(1),
                    InMemoryConfig {
                        depth: 1,
                        listeners: n,
                        waiters: 2,
                    },
                )?;
                let gates = (0..n)
                    .map(|_| Arc::new(Gate::default()))
                    .collect::<Vec<_>>();
                let mut guards = Vec::new();
                for gate in &gates {
                    guards.push(block_on(bus.register_listener(
                        &topic()?,
                        None,
                        gate.clone(),
                    ))?);
                }
                let mut sending = Box::pin(bus.send(message(1, None)?));
                let mut driver: BoxFuture<'_, bool> = if owner {
                    assert!(poll_once(sending.as_mut()).is_pending());
                    drop(sending);
                    assert_eq!(bus.active_waiter_count(), 0);
                    Box::pin(bus.service_once())
                } else {
                    Box::pin(async move { sending.await.is_ok() })
                };
                let wakes = Arc::new(CountingWaker::default());
                let first = Waker::from(wakes.clone());
                assert!(
                    driver
                        .as_mut()
                        .poll(&mut Context::from_waker(&first))
                        .is_pending()
                );
                assert!(wakes.0.load(Ordering::SeqCst) > 0);
                assert_eq!(
                    gates
                        .iter()
                        .filter(|g| g.inside.load(Ordering::SeqCst) != 0)
                        .count(),
                    64
                );
                if race {
                    // Coalesce an earlier callback's wake with the quota notification.
                    std::thread::scope(|s| {
                        s.spawn(|| gates[0].open());
                    });
                }
                assert!(run(&mut driver, &wakes).is_pending());
                assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
                assert!(gates.iter().all(|g| g.inside.load(Ordering::SeqCst) == 1));
                if !race {
                    for (i, gate) in gates.iter().enumerate() {
                        assert_eq!(
                            gate.polls.load(Ordering::SeqCst),
                            1 + usize::from(owner && i < 64)
                        );
                    }
                    gates[0].open();
                    assert!(run(&mut driver, &wakes).is_pending());
                }
                assert_eq!(gates[0].done.load(Ordering::SeqCst), 1);
                assert!(
                    gates[1..]
                        .iter()
                        .all(|g| g.done.load(Ordering::SeqCst) == 0)
                );
                assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
                if race {
                    drop(driver);
                    assert_eq!(bus.active_waiter_count(), 0);
                    driver = Box::pin(bus.service_once());
                    wakes.0.store(1, Ordering::SeqCst);
                    assert!(run(&mut driver, &wakes).is_pending());
                }
                for gate in &gates[1..] {
                    gate.open();
                }
                assert_eq!(run(&mut driver, &wakes), Poll::Ready(true));
                drop(driver);
                assert!(gates.iter().all(|g| g.done.load(Ordering::SeqCst) == 1));
                assert_eq!(bus.active_waiter_count(), 0);
            }
        }
    }
    Ok(())
}

#[test]
fn periodic_service_visits_each_idle_gate_once_without_self_wakes() -> TestResult {
    use up_rust::{LocalAuthority, MessageFilter, transport::spi::ServiceOwner};
    for n in [65, 129] {
        let owner = ServiceOwner::try_new(1, n, 1)?;
        let authority = LocalAuthority::unnamed();
        let filter = MessageFilter::new(&topic()?, None)?;
        let mut guards = Vec::new();
        let gates = (0..n)
            .map(|_| Arc::new(Gate::default()))
            .collect::<Vec<_>>();
        for gate in &gates {
            guards.push(owner.attach(&authority, filter.clone(), gate.clone())?.1);
        }
        drop(owner.publish(&authority, message(1, None)?, &AtomicBool::new(false))?);
        let wakes = Arc::new(CountingWaker::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        assert_eq!(owner.service(&mut cx, n), n);
        assert!(gates.iter().all(|g| g.polls.load(Ordering::SeqCst) == 1));
        gates[0].open();
        assert_eq!(owner.service(&mut cx, n), n);
        assert_eq!(gates[0].done.load(Ordering::SeqCst), 1);
        for gate in &gates[1..] {
            gate.open();
        }
        assert_eq!(owner.service(&mut cx, n), n - 1);
        assert!(gates.iter().all(|g| g.done.load(Ordering::SeqCst) == 1));
        assert_eq!(owner.active_waiter_count(), 0);
        assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

#[test]
fn expired_unmatched_pull_releases_credit_on_publish_and_service() -> TestResult {
    use up_rust::{LocalAuthority, MessageFilter, transport::spi::ServiceOwner};
    let authority = LocalAuthority::unnamed();
    let other: UUri = "//vehicle-1/10AB/1/1/8002".parse()?;
    for service in [true, false] {
        let base = id(1).timestamp_ms();
        let clock = downstream::Clock::at(base);
        let owner = ServiceOwner::with_clock(1, 1, 1, clock.clone())?;
        let send = |msg| owner.publish(&authority, msg, &AtomicBool::new(false));
        let old = UMessage::from_parts(header(1, false)?.with_ttl(50), None)?;
        let new = UMessage::from_parts(UAttributes::publish(id(2), other.clone())?, None)?;
        drop(send(old)?);
        for now in [None, Some(base + 50)] {
            clock.set(now);
            assert_eq!(code(send(new.clone())), Some(UCode::ResourceExhausted));
        }
        clock.set(Some(base + 51));
        if service {
            owner.service(&mut Context::from_waker(Waker::noop()), 1);
            // A second read would now fail. Credit must already be available.
            clock.set(None);
        }
        drop(send(new.clone())?);
        assert_eq!(
            owner.receive(&authority, &MessageFilter::new(&other, None)?)?,
            new
        );
        assert_eq!(
            code(owner.receive(&authority, &MessageFilter::new(&topic()?, None)?)),
            Some(UCode::NotFound)
        );
    }
    Ok(())
}

#[test]
fn unregistering_waits_for_a_callback_on_another_thread() -> TestResult {
    let bus = bus()?;
    let gate = Arc::new(Gate::default());
    let registered = block_on(bus.register_listener(&topic()?, None, gate.clone()))?;
    let (sent, waiting) = (message(1, None)?, message(2, None)?);
    let finished = AtomicBool::new(false);
    let pause = Duration::from_millis(20);
    std::thread::scope(|scope| -> TestResult {
        let sender = scope.spawn(|| block_on(bus.send(sent)));
        while gate.inside.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        let second = scope.spawn(|| block_on(bus.send(waiting)));
        std::thread::sleep(pause);
        let barrier = scope.spawn(|| {
            let outcome = block_on(registered.unregister());
            finished.store(true, Ordering::SeqCst);
            (outcome, gate.done.load(Ordering::SeqCst))
        });
        assert_eq!(second.join().map_err(|_| "sender")?, Ok(()));
        std::thread::sleep(pause);
        let too_early = finished.load(Ordering::SeqCst);
        gate.open();
        assert!(!too_early, "it did not wait");
        let (outcome, done) = barrier.join().map_err(|_| "barrier")?;
        assert_eq!((outcome, done), (Ok(()), 1));
        assert_eq!(sender.join().map_err(|_| "sender")?, Ok(()));
        Ok(())
    })?;
    assert_eq!(gate.inside.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn many_threads_deliver_every_message_once_and_in_order() -> TestResult {
    const THREADS: u64 = 4;
    let each: u64 = 16;
    let bus = bus()?;
    let listeners = [Recorder::pausing(1), Recorder::pausing(3)].map(Arc::new);
    let mut guards = Vec::new();
    for listener in &listeners {
        guards.push(block_on(bus.register_listener(
            &topic()?,
            None,
            listener.clone(),
        ))?);
    }
    let messages: Vec<Vec<UMessage>> = (0..THREADS)
        .map(|thread| {
            (0..each)
                .map(|n| message(thread * each + n, None))
                .collect()
        })
        .collect::<Result<_, Box<dyn Error>>>()?;
    std::thread::scope(|scope| {
        for (thread, messages) in messages.iter().enumerate() {
            let bus = &bus;
            scope.spawn(move || {
                for (n, message) in messages.iter().enumerate() {
                    if (n + thread) % 5 == 0 {
                        while code(
                            drop_after(bus.send(message.clone()), 1)
                                .unwrap_or(Ok(()))
                                .map_err(|e| e.into_parts().0),
                        )
                        .is_some()
                        {
                            block_on(bus.deliver_pending());
                        }
                    } else {
                        assert_eq!(block_on(bus.send(message.clone())), Ok(()));
                    }
                }
            });
        }
    });
    block_on(bus.deliver_pending());
    for listener in &listeners {
        let seen = listener.finished();
        assert_eq!(seen.len() as u64, THREADS * each);
        for sent in &messages {
            let own: Vec<&UMessage> = seen.iter().filter(|m| sent.contains(m)).collect();
            assert!(own.iter().copied().eq(sent), "one sender's order changed");
        }
    }
    Ok(())
}

// --- Owned -----------------------------------------------------------------

#[test]
fn waiting_for_owned_room_or_frames_holds_nothing() -> TestResult {
    let net = NetworkTransport::new(TransportId(7), "vehicle-1".parse()?)?;
    let budget = OwnedBudget::new()
        .with_sender_limit(1)
        .with_receiver_limit(4)
        .with_return_limit(4)
        .with_work_limit(8)
        .with_max_payload_bytes(8);
    let both = RouteDirection::Bidirectional;
    let route = net.prepare_owned_route(OwnedRouteConfig::new(both, &topic()?, None, budget)?);

    assert!(drop_after(net.reserve_owned(route, None), 0).is_none());
    assert_eq!(net.open_reservations(), 0);
    let held = block_on(net.reserve_owned(route, None))?;
    for polls in 0..3 {
        assert!(drop_after(net.reserve_owned(route, None), polls).is_none());
        assert_eq!(net.open_reservations(), 1);
        assert_eq!(net.active_waiter_count(), 0);
    }
    let mut waiting = net.reserve_owned(route, None);
    assert!(poll_once(waiting.as_mut()).is_pending());
    assert_eq!(net.active_waiter_count(), 1);
    drop(held);
    assert_eq!(net.open_reservations(), 0);
    let ready = drop_after(waiting, 1).ok_or("room is free")?;
    assert_eq!(net.open_reservations(), 1);
    drop(ready);
    assert_eq!(net.open_reservations(), 0);
    assert_eq!(net.active_waiter_count(), 0);

    for polls in 0..3 {
        assert!(drop_after(net.receive_owned(route), polls).is_none());
        assert_eq!(net.active_waiter_count(), 0);
    }
    let frame = OwnedFrame::from(message(1, None)?);
    block_on(
        block_on(net.reserve_owned(route, None))?
            .commit(frame)
            .map_err(|e| e.abandon())?,
    )?;
    assert!(drop_after(net.receive_owned(route), 0).is_none());
    assert_eq!(net.queued_frames(), 1);
    assert_eq!(block_on(net.receive_owned(route))?.id(), id(1));
    Ok(())
}

// --- Zero-copy -------------------------------------------------------------

#[test]
fn waiting_for_a_slot_or_a_loan_holds_nothing() -> TestResult {
    let transport = WaitingLoanTransport::with_capacity(TransportId(6), 1, 64)?;
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        8,
    )?;
    let header = header(1, true)?;
    let route = transport.prepare_route(setup)?;
    let request = || LoanRequest::new(route, &header, Some(1));

    assert!(drop_after(transport.reserve_loan(request()?), 0).is_none());
    assert_eq!(transport.free_slots(), 1);
    let held = block_on(transport.reserve_loan(request()?))?;
    for polls in 0..3 {
        assert!(drop_after(transport.reserve_loan(request()?), polls).is_none());
        assert!(drop_after(transport.receive_loan(route), polls).is_none());
        assert_eq!(transport.active_waiter_count(), 0);
    }
    let mut receiver = transport.receive_loan(route);
    assert!(poll_once(receiver.as_mut()).is_pending());
    assert_eq!(transport.active_waiter_count(), 1);
    block_on(held.write_all(b"1").map_err(|r| r.abandon())?.commit()?)?;
    assert!(drop_after(transport.receive_loan(route), 0).is_none());
    let loan = drop_after(receiver, 1).ok_or("one frame is queued")??;
    assert_eq!(loan.payload_len(), Some(1));
    drop(loan);
    assert_eq!(transport.free_slots(), 1);
    assert_eq!(transport.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn expired_successor_cannot_settle_the_running_sender() -> TestResult {
    let clock = downstream::Clock::at(id(2).timestamp_ms());
    let bus = InMemoryTransport::try_new_with_clock(TransportId(1), clock.clone())?;
    let gate = Arc::new(Gate::default());
    let reg = block_on(bus.register_listener(&topic()?, None, gate.clone()))?;
    let mut first = Box::pin(bus.send(message(1, None)?));
    assert!(poll_once(first.as_mut()).is_pending());
    let expired = UMessage::from_parts(header(2, false)?.with_ttl(1), None)?;
    let mut second = Box::pin(bus.send(expired));
    assert!(poll_once(second.as_mut()).is_pending());
    clock.set(Some(id(2).timestamp_ms().saturating_add(2)));
    assert!(drop_after(bus.deliver_pending(), 1).is_none());
    assert_eq!(bus.metrics().expired_messages, 0);
    assert!(poll_once(first.as_mut()).is_pending());
    gate.open();
    block_on(first)?;
    block_on(second)?;
    assert_eq!(bus.metrics().expired_messages, 1);
    assert_eq!(gate.done.load(Ordering::SeqCst), 1);
    block_on(reg.unregister())?;
    Ok(())
}

#[test]
fn callback_and_foreign_helper_can_revoke_before_external_drain() -> TestResult {
    struct Fence {
        bus: Weak<InMemoryTransport>,
        id: OnceLock<Arc<ListenerGuard>>,
        gate: Gate,
        fast: AtomicUsize,
    }
    impl UListener for Fence {
        fn try_on_receive(&self, msg: UMessage) -> Result<(), UMessage> {
            self.fast.fetch_add(1, Ordering::SeqCst);
            let (Some(bus), Some(id)) = (self.bus.upgrade(), self.id.get()) else {
                return Err(msg);
            };
            assert!(bus.owns_listener(id));
            id.revoke();
            let id = id.clone();
            assert_eq!(code(block_on(id.drain())), Some(UCode::Aborted));
            // A helper has no access to the caller's stack. It must finish before
            // this callback can return. Waiting for quiescence here would deadlock.
            assert_eq!(
                std::thread::spawn(move || id.revoke()).join().ok(),
                Some(())
            );
            Err(msg)
        }
        fn on_receive(&self, msg: UMessage) -> BoxFuture<'_, ()> {
            self.gate.on_receive(msg)
        }
    }
    let bus = bus()?;
    let listener = Arc::new(Fence {
        bus: Arc::downgrade(&bus),
        id: OnceLock::new(),
        gate: Gate::default(),
        fast: AtomicUsize::new(0),
    });
    let id = block_on(bus.register_listener(&topic()?, None, listener.clone()))?;
    let id = Arc::new(id);
    listener.id.set(id.clone()).map_err(|_| "id")?;

    assert!(drop_after(bus.send(message(1, None)?), 1).is_none());
    assert!(drop_after(id.drain(), 1).is_none());
    block_on(bus.send(message(2, None)?))?;
    assert_eq!(bus.queued_messages(), 1);
    assert_eq!(listener.gate.done.load(Ordering::SeqCst), 0);
    listener.gate.open();
    block_on(id.drain())?;
    assert_eq!(listener.gate.done.load(Ordering::SeqCst), 1);
    assert_eq!(listener.fast.load(Ordering::SeqCst), 1);
    id.revoke();
    block_on(id.drain())?;
    assert_eq!(bus.active_waiter_count(), 0);
    Ok(())
}

#[test]
fn drain_drives_nested_delivery_needed_by_target() -> TestResult {
    let bus = bus()?;
    let peer: UUri = "//vehicle-1/10AB/1/1/8002".parse()?;
    let listener = Arc::new(Recorder::pausing(1));
    let peer_id = block_on(bus.register_listener(&peer, None, listener.clone()))?;
    let reply = listener.clone();
    let target = Reentrant::new(&bus, move |bus: Arc<InMemoryTransport>, _, _| {
        let reply = reply.clone();
        let peer = peer.clone();
        Box::pin(async move {
            downstream::Yield(1).await;
            let attrs = UAttributes::publish(id(2), peer)?;
            let request = UMessage::from_parts(attrs, None)?;
            bus.send(request).await.map_err(|e| e.into_parts().0)?;
            poll_fn(|_| {
                if reply.counts().1 == 1 {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
            Ok(())
        })
    });
    let reg = block_on(bus.register_listener(&topic()?, None, target.clone()))?;
    let reg = Arc::new(reg);
    target.own_id.set(reg.clone()).map_err(|_| "id")?;
    assert!(drop_after(bus.send(message(1, None)?), 1).is_none());
    reg.revoke();
    // Cancel after the peer is parked. A fresh drain must rediscover the work.
    assert!(drop_after(reg.drain(), 1).is_none());
    assert_eq!(listener.counts(), (1, 0));
    assert_eq!(drop_after(reg.drain(), 8), Some(Ok(())));
    assert_eq!(listener.counts(), (1, 1));
    assert_eq!(*lock(&target.outcomes), [Ok(())]);
    block_on(peer_id.unregister())?;
    Ok(())
}

#[test]
fn last_guard_races_open_and_start() -> TestResult {
    let bus = bus()?;
    let peer = InMemoryTransport::try_new(TransportId(1))?;
    let rec = Arc::new(Recorder::default());
    let first = block_on(bus.register_listener(&topic()?, None, rec.clone()))?;
    let duplicate = block_on(bus.register_listener(&topic()?, None, rec.clone()))?;
    assert_eq!(first.id(), duplicate.id());
    assert!(bus.owns_listener(&first) && !peer.owns_listener(&first));
    drop(first);
    block_on(bus.send(message(1, None)?))?;
    let stale = block_on(bus.register_listener(&topic()?, None, rec.clone()))?;
    duplicate.revoke();
    let fresh = block_on(bus.register_listener(&topic()?, None, rec.clone()))?;
    assert_ne!(fresh.id(), stale.id());
    stale.revoke();
    block_on(stale.drain())?;
    block_on(bus.send(message(2, None)?))?;
    drop(fresh);
    block_on(bus.send(message(3, None)?))?;
    block_on(bus.deliver_pending());
    assert_eq!(rec.finished(), [message(1, None)?, message(2, None)?]);
    assert_eq!(bus.queued_messages(), 1);
    assert_eq!(bus.active_waiter_count(), 0);
    let method: UUri = "/B/1/1/7".parse()?;
    assert_eq!(
        code(block_on(bus.register_listener(&method, None, rec))),
        Some(UCode::InvalidArgument)
    );
    Ok(())
}

#[test]
fn configurable_queue_listener_and_observer_limits() -> TestResult {
    use up_rust::InMemoryConfig;
    for (depth, listeners, waiters) in [(1, 2, 3), (1025, 2, 3), (1, 1025, 3), (1, 2, 1025)] {
        let bus = InMemoryTransport::with_limits(
            TransportId(8),
            InMemoryConfig {
                depth,
                listeners,
                waiters,
            },
        )?;
        let source = topic()?;
        let sample = message(1, None)?;
        for _ in 0..depth {
            block_on(bus.send(sample.clone()))?;
        }
        let full = block_on(bus.send(message(2, None)?))
            .err()
            .ok_or("queue overflow")?;
        assert_eq!(
            full.status().canonical_code(),
            Some(UCode::ResourceExhausted)
        );
        assert_eq!(bus.queued_messages(), depth);
        let _ = block_on(bus.receive(&source, None))?;
        block_on(bus.send(message(3, None)?))?;
        for _ in 0..depth {
            let _ = block_on(bus.receive(&source, None))?;
        }
        let register =
            || block_on(bus.register_listener(&source, None, Arc::new(Recorder::default())));
        let mut guards = (0..listeners)
            .map(|_| register())
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(code(register()), Some(UCode::ResourceExhausted));
        block_on(guards.pop().ok_or("missing registration")?.drain())?;
        guards.push(register()?);
        let mut observers = Vec::new();
        for _ in 0..waiters {
            let mut wait = Box::pin(bus.service_once());
            assert!(poll_once(wait.as_mut()).is_pending());
            observers.push(wait);
        }
        assert_eq!(bus.active_waiter_count(), waiters);
        assert_eq!(
            poll_once(Box::pin(bus.service_once()).as_mut()),
            Poll::Ready(false)
        );
        drop(observers.pop());
        let mut next = Box::pin(bus.service_once());
        assert!(poll_once(next.as_mut()).is_pending());
        assert_eq!(bus.active_waiter_count(), waiters);
        drop((observers, next, guards));
        block_on(bus.deliver_pending());
        assert_eq!(bus.active_waiter_count(), 0);
    }
    Ok(())
}

#[test]
fn saturated_owner_yields_to_gate_opener_on_one_thread() -> TestResult {
    for cancel_before_open in [false, true] {
        let bus = InMemoryTransport::with_limits(
            TransportId(1),
            up_rust::InMemoryConfig {
                depth: 1,
                listeners: 1,
                waiters: 1,
            },
        )?;
        let gate = Arc::new(Gate::default());
        let guard = block_on(bus.register_listener(&topic()?, None, gate.clone()))?;
        let mut send = Box::pin(bus.send(message(1, None)?));
        let wakes = Arc::new(CountingWaker::default());
        let waker = Waker::from(wakes.clone());
        assert!(
            send.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
        assert_eq!(bus.active_waiter_count(), 1);

        // Two ready tasks on a single cooperative executor. The cap turns
        // starvation into a deterministic failure inside the first poll.
        let owner = async {
            let mut turns = 0;
            while bus.service_once().await {
                turns += 1;
                assert!(turns < 128, "owner monopolized the executor");
            }
            assert_eq!(turns, 0);
            assert_eq!(bus.active_waiter_count(), 1);
        };
        let opener = async {
            if cancel_before_open {
                drop(send);
                assert_eq!(bus.active_waiter_count(), 0);
                gate.open();
            } else {
                gate.open();
                assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
                drop(send);
            }
        };
        let tasks: [BoxFuture<'_, ()>; 2] = [Box::pin(owner), Box::pin(opener)];
        for mut task in tasks {
            assert_eq!(poll_once(task.as_mut()), Poll::Ready(()));
        }
        assert!(gate.is_open.load(Ordering::SeqCst));
        assert_eq!(gate.polls.load(Ordering::SeqCst), 1);
        assert_eq!(bus.active_waiter_count(), 0);
        assert_eq!(
            poll_once(Box::pin(bus.service_once()).as_mut()),
            Poll::Ready(true)
        );
        block_on(guard.drain())?;
        assert_eq!(gate.inside.load(Ordering::SeqCst), 1);
        assert_eq!(gate.done.load(Ordering::SeqCst), 1);
        assert_eq!(bus.active_waiter_count(), 0);
    }
    Ok(())
}

#[test]
fn last_classic_sender_lives_until_completion_or_cancellation() -> TestResult {
    struct Nested {
        endpoint: Weak<dyn UTransport>,
        message: UMessage,
        calls: AtomicUsize,
    }
    impl UListener for Nested {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                // Do not let an upgraded reference keep the endpoint alive across the yield.
                assert!(self.endpoint.upgrade().is_some());
                downstream::Yield(1).await;
                let Some(endpoint) = self.endpoint.upgrade() else {
                    return;
                };
                assert!(endpoint.send(self.message.clone()).await.is_ok());
                self.calls.fetch_add(1, Ordering::SeqCst);
            })
        }
    }
    for network in [false, true] {
        for polls in 0..=2 {
            let endpoint: Arc<dyn UTransport> = if network {
                Arc::new(NetworkTransport::new(
                    TransportId(1),
                    up_rust::LocalAuthority::unnamed(),
                )?)
            } else {
                bus()?
            };
            let weak = Arc::downgrade(&endpoint);
            let other: UUri = "//vehicle-1/10AB/1/1/8002".parse()?;
            let nested = Arc::new(Nested {
                endpoint: weak.clone(),
                message: UMessage::from_parts(UAttributes::publish(id(2), other)?, None)?,
                calls: AtomicUsize::new(0),
            });
            let _guard = block_on(endpoint.register_listener(&topic()?, None, nested.clone()))?;
            let mut send = endpoint.send_owned(message(1, None)?);
            let witness = send.witness();
            assert!(weak.upgrade().is_some());
            assert_eq!(witness.exposure(), up_rust::Exposure::NotExposed);
            if polls > 0 {
                assert!(poll_once(std::pin::Pin::new(&mut send)).is_pending());
                assert!(weak.upgrade().is_some());
                assert_eq!(weak.strong_count(), 1);
                assert_eq!(witness.exposure(), up_rust::Exposure::Uncertain);
            }
            if polls == 2 {
                assert_eq!(
                    poll_once(std::pin::Pin::new(&mut send)),
                    Poll::Ready(Ok(()))
                );
                assert!(weak.upgrade().is_none());
            } else {
                assert_eq!(send.cancel(), witness.exposure());
            }
            assert!(weak.upgrade().is_none());
            assert_eq!(nested.calls.load(Ordering::SeqCst), usize::from(polls == 2));
            let expected = if polls == 0 {
                up_rust::Exposure::NotExposed
            } else {
                up_rust::Exposure::Uncertain
            };
            assert_eq!(witness.exposure(), expected);
        }
    }
    Ok(())
}

#[test]
fn saturated_observer_cannot_starve_orphan_in_either_order() -> TestResult {
    struct OpenAfterYield(Arc<Gate>, AtomicUsize);
    impl UListener for OpenAfterYield {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                downstream::Yield(1).await;
                self.1.fetch_add(1, Ordering::SeqCst);
                self.0.open();
            })
        }
    }
    for left_first in [true, false] {
        let bus = InMemoryTransport::with_limits(
            TransportId(1),
            up_rust::InMemoryConfig {
                depth: 1,
                listeners: 2,
                waiters: 1,
            },
        )?;
        let left = Arc::new(Gate::default());
        let right = Arc::new(OpenAfterYield(left.clone(), AtomicUsize::new(0)));
        let a = topic()?;
        let b: UUri = "//vehicle-1/10AB/1/1/8002".parse()?;
        let register_a = || block_on(bus.register_listener(&a, None, left.clone()));
        let register_b = || block_on(bus.register_listener(&b, None, right.clone()));
        let (_ga, _gb) = if left_first {
            (register_a()?, register_b()?)
        } else {
            let gb = register_b()?;
            (register_a()?, gb)
        };
        let mut sender = Box::pin(bus.send(message(1, None)?));
        let seen = Arc::new(CountingWaker::default());
        let waker = Waker::from(seen.clone());
        assert!(
            sender
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        let msg = UMessage::from_parts(UAttributes::publish(id(2), b)?, None)?;
        let mut orphan = Box::pin(bus.send(msg));
        assert!(poll_once(orphan.as_mut()).is_pending());
        drop(orphan);
        assert_eq!(bus.active_waiter_count(), 1);
        assert_eq!(right.1.load(Ordering::SeqCst), 0);
        assert_eq!(seen.0.load(Ordering::SeqCst), 0);
        assert_eq!(
            poll_once(Box::pin(bus.service_once()).as_mut()),
            Poll::Ready(true)
        );
        assert_eq!(right.1.load(Ordering::SeqCst), 1);
        assert_eq!(seen.0.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(sender.as_mut()), Poll::Ready(Ok(())));
        assert_eq!(left.done.load(Ordering::SeqCst), 1);
        assert_eq!(bus.active_waiter_count(), 0);
    }
    Ok(())
}

#[test]
fn publish_survives_concurrent_service_during_clock_validation() -> TestResult {
    use up_rust::{LocalAuthority, MessageFilter, transport::spi::ServiceOwner};
    struct PauseClock(Barrier, AtomicBool);
    impl up_rust::platform::WallClock for PauseClock {
        fn now_ms(&self) -> Option<u64> {
            if self.1.swap(false, Ordering::SeqCst) {
                self.0.wait();
                self.0.wait();
            }
            Some(id(1).timestamp_ms())
        }
    }
    let clock = Arc::new(PauseClock(Barrier::new(2), AtomicBool::new(true)));
    let owner = ServiceOwner::with_clock(1, 2, 1, clock.clone())?;
    let authority = LocalAuthority::unnamed();
    let left = Arc::new(Recorder::default());
    let right = Arc::new(Recorder::default());
    let filter = MessageFilter::new(&topic()?, None)?;
    let (_ma, _ga) = owner.attach(&authority, filter.clone(), left.clone())?;
    let (_mb, _gb) = owner.attach(&authority, filter, right.clone())?;
    let published = AtomicBool::new(false);
    let msg = UMessage::from_parts(header(1, false)?.with_ttl(1), None)?;
    let driver = std::thread::scope(|scope| {
        scope.spawn(|| {
            clock.0.wait();
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..2 {
                owner.service(&mut cx, 2);
            }
            clock.0.wait();
        });
        owner.publish(&authority, msg.clone(), &published)
    })?;
    assert!(published.load(Ordering::Acquire));
    block_on(driver)?;
    assert_eq!(left.finished(), [msg]);
    assert_eq!(left.finished(), right.finished());
    assert_eq!(owner.active_waiter_count(), 0);
    Ok(())
}
