//! Arrival samples, the receive path's deadline check and a send route's
//! message-ID seed when a clock read fails, on the fault-injected backend.
//!
//! The arrival and check tests build a real subscriber on a transport over its
//! own `FaultPlatform` and `NullHandoff` (which carries no frame), enter
//! runtime mode, and then publish an armed deadline monitor into the
//! subscriber's route directly, as `route_controls.rs` does: no setup with a
//! monitored route can be entered into runtime mode, so the monitor is
//! exercised only through this in-crate arming. A frame is a whole frame built
//! here and delivered through `RuntimePort`. `fail_monotonic(n)` fails the
//! next `n` calls of `try_now`, which each guarded read makes once.
//!
//! The tests of `RuntimePort::arrived` use a second port, over a runtime core
//! that shares the transport's routes but whose platform counts the port's
//! `try_now` calls ([`Counted`]), so a test can see how many reads a report
//! takes. That port has its own clock guard, over the same clock.
//!
//! What these tests do not show: a monitored route through a qualified setup
//! (none exists); a backend whose failed reads come from a real device.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    clippy::indexing_slicing
)]

extern crate std;

use super::{PublishedLifetimePolicy, RuntimeCore, TransportShared};
use crate::communication::two_mode::{Publisher, RpcClient, Subscriber, ID_SEED_READ};
use crate::communication::LocalUriProvider;
use crate::frame::header::{write_header, TxHeaderParts};
use crate::memory::{StartupMemory, StartupRegion};
use crate::platform::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use crate::platform::fault::{FaultPlatform, UNTIL_CLEARED};
use crate::platform::{ClockError, ClockFailure, Monotonic, MonotonicGuard, Platform, WaitResult};
use crate::signal::{Signal, SignalWait};
use crate::transport::binding::{InboundRoute, PeerRef, ReplyToken, RuntimePort};
use crate::transport::deadline_monitor::MonitorConfig;
use crate::transport::deadline_service::service_pass;
use crate::transport::deadline_timing::{ArmedDeadline, DeadlineTimingReport};
use crate::transport::error::{SetupUsability, StartupError};
use crate::transport::inbound::{PeerTable, RxCommon};
use crate::transport::metadata::CoherentDeadline;
use crate::transport::report::{DeadlineReport, RouteId};
use crate::transport::tests::{NullHandoff, StaticFrame, TestUri, TestWire, ENCODING};
use crate::transport::{
    CallError, InboundFrame, PayloadBytes, ReceiveError, TransportRuntime, TransportSetup,
};
use crate::uattributes::UMessageType;
use crate::uuid::UUID;
use core::time::Duration;
use std::boxed::Box;
use std::vec::Vec;

const START_NS: u64 = 1_000_000_000;
const WALL_MS: u64 = 1_700_000_000_000;
const REGION: usize = 1 << 18;
/// The monitor's deadline. Its origin is `START_NS`, so a check at
/// `START_NS + DEADLINE_NS + 1` or later counts one missed gap.
const DEADLINE_NS: u64 = 1024;
/// The subscriber's route: the transport's only receive route.
const ROUTE: InboundRoute = InboundRoute(0);

/// A platform over a `FaultPlatform` that counts the calls of `try_now`.
struct Counted {
    clock: &'static FaultPlatform,
    reads: AtomicU32,
}

impl Counted {
    fn reads(&self) -> u32 {
        self.reads.load(Ordering::SeqCst)
    }
}

impl Platform for Counted {
    fn now(&self) -> Monotonic {
        self.clock.now()
    }

    fn try_now(&self) -> Result<Monotonic, ClockError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.clock.try_now()
    }

    fn unix_time_ms(&self) -> Option<u64> {
        self.clock.unix_time_ms()
    }

    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        self.clock.wait(word, expected, deadline)
    }

    fn wake_one(&self, word: &AtomicU32) {
        self.clock.wake_one(word);
    }

    fn wake_all(&self, word: &AtomicU32) {
        self.clock.wake_all(word);
    }
}

/// A transport over `clock` with one subscriber whose route has a published
/// deadline monitor (origin `START_NS`, deadline `DEADLINE_NS`), in runtime
/// mode; and a second port over the same routes whose reads are counted.
struct Arrivals {
    _memory: StartupMemory,
    runtime: TransportRuntime,
    subscriber: Subscriber<u32>,
    route: RouteId,
    counted: &'static Counted,
    counted_core: &'static RuntimeCore,
}

fn arrivals(clock: &'static FaultPlatform, region: &'static StartupRegion<REGION>) -> Arrivals {
    let memory = region.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, clock, NullHandoff).unwrap();
    let subscriber = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .build()
        .unwrap();
    let armed = memory
        .place(ArmedDeadline {
            monitor: CoherentDeadline::try_new(
                MonitorConfig::new(DEADLINE_NS, 0).unwrap(),
                START_NS,
            )
            .unwrap(),
            report: DeadlineTimingReport::pending(None),
        })
        .unwrap();
    let binding = setup.binding();
    let runtime = setup.enter_runtime().unwrap();
    let subscriber = subscriber.activate(&runtime).unwrap();
    let route = subscriber.route_id();
    runtime.core.rx[ROUTE.0 as usize]
        .common()
        .monitor
        .publish(armed)
        .unwrap();
    let counted: &'static Counted = Box::leak(Box::new(Counted {
        clock,
        reads: AtomicU32::new(0),
    }));
    let signal: &'static mut Signal = Box::leak(Box::new(Signal::new()));
    let shared: &'static TransportShared = Box::leak(Box::new(TransportShared {
        platform: counted,
        platform_guard: None,
        own_guard: MonotonicGuard::new(),
        signal: AtomicPtr::new(core::ptr::from_mut(signal)),
        binding,
        lifetime_policy: PublishedLifetimePolicy::new(),
        deadline_signal: Signal::new(),
        deadline_cancelled: AtomicBool::new(false),
    }));
    let counted_core: &'static RuntimeCore = Box::leak(Box::new(RuntimeCore {
        activation_sample_ns: None,
        id: runtime.core.id,
        binding: "counted port",
        shared,
        tx: &[],
        rx: runtime.core.rx,
        waivers: &[],
        reports: &[],
    }));
    let f = Arrivals {
        _memory: memory,
        runtime,
        subscriber,
        route,
        counted,
        counted_core,
    };
    let report = f.report();
    assert_eq!((report.origin_ns, report.missed_gaps), (START_NS, 0));
    assert!(!report.missing_sample, "armed with no missing sample");
    f
}

impl Arrivals {
    fn port(&self) -> RuntimePort {
        RuntimePort {
            core: self.runtime.core,
        }
    }

    /// The port whose reads `counted` counts, with its own clock guard.
    fn counted_port(&self) -> RuntimePort {
        RuntimePort {
            core: self.counted_core,
        }
    }

    fn report(&self) -> DeadlineReport {
        self.runtime.deadline_report(self.route).unwrap()
    }

    fn take(&self) -> Option<u32> {
        self.subscriber
            .try_recv()
            .unwrap()
            .map(|received| *received)
    }
}

/// A whole frame (`NativeWholeFrame`) with these header parts and payload, in
/// leaked test memory so that a retained frame can hold it.
fn frame(parts: &TxHeaderParts<'_>, payload: &[u8]) -> &'static [u8] {
    // With no prefix, `write_header` writes the field block's length (four
    // bytes), then the block.
    let mut header = [0_u8; 260];
    let written = write_header(&[], parts, &mut header).unwrap();
    let fields = &header[4..written.len];
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"UPFE");
    bytes.extend_from_slice(&[1, 1, 0, 0]);
    bytes.extend_from_slice(&u32::try_from(fields.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    bytes.extend_from_slice(fields);
    bytes.extend_from_slice(payload);
    Box::leak(bytes.into_boxed_slice())
}

/// A publish of `value` on the subscriber's topic, with time-to-live `ttl`.
fn publish(value: u32, ttl: Option<Duration>) -> &'static [u8] {
    let topic = TestUri(2).get_resource_uri(0x8001);
    let id = UUID::try_from_wire_pair(
        (WALL_MS << 16) | 0x7000,
        0x8000_0000_0000_0000 | u64::from(value),
    )
    .unwrap();
    frame(
        &TxHeaderParts {
            kind: UMessageType::Publish,
            priority: None,
            id: &id,
            reqid: None,
            ttl,
            comm_status: None,
            permission_level: None,
            source: &topic,
            sink: None,
            token: None,
            traceparent: None,
            payload_encoding: Some(ENCODING),
            native_type_token: None,
        },
        &value.to_le_bytes(),
    )
}

fn copied(bytes: &'static [u8]) -> InboundFrame<'static> {
    InboundFrame {
        metadata: &[],
        payload: PayloadBytes::one(bytes),
        peer: PeerRef::UNKNOWN,
        reply: ReplyToken(0),
    }
}

fn retained(bytes: &'static [u8]) -> StaticFrame {
    StaticFrame {
        bytes,
        peer: PeerRef::UNKNOWN,
    }
}

/// A receive whose deadline check cannot read the clock makes no check: with
/// the clock past the deadline, no gap is counted, the route's
/// `missing_sample` is set and its origin is unchanged. The transport's signal
/// is notified and the deadline service's is not. Once the clock reads again,
/// the next receive's check counts the gap, so the first result is not for
/// want of a due gap.
#[test]
fn a_receive_whose_check_read_fails_makes_no_check_and_latches_missing_sample() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let shared = f.runtime.core.shared;
    let counters = f.runtime.counters(f.route);
    CLOCK.advance(DEADLINE_NS + 1);
    let transport = shared.signal().token();
    let service = shared.deadline_signal.token();
    // The receive takes nothing (no frame is queued), then checks: its
    // check's read is the receive's only guarded read.
    CLOCK.fail_monotonic(1);
    assert_eq!(f.take(), None);
    let report = f.report();
    assert_eq!((report.origin_ns, report.missed_gaps), (START_NS, 0));
    assert!(report.missing_sample);
    assert_eq!(
        f.runtime.counters(f.route).deadline_missed,
        counters.deadline_missed
    );
    assert!(shared.signal().inspect(transport).is_some(), "notified");
    assert_eq!(shared.deadline_signal.inspect(service), None);
    assert_eq!(f.take(), None);
    let report = f.report();
    assert_eq!((report.origin_ns, report.missed_gaps), (START_NS, 1));
    assert_eq!(
        f.runtime.counters(f.route).deadline_missed,
        counters.deadline_missed + 1
    );
}

/// A receive-path deadline check whose read succeeds takes exactly one guarded
/// read of the clock, and makes its check with that reading. `check_deadline`
/// runs on a route state built here from the subscriber's route, but over the
/// counted port's transport state, so [`Counted`] counts its reads; the route
/// has a deadline monitor (origin `START_NS`, deadline `DEADLINE_NS`) and the
/// clock is past the deadline. One `try_now` is counted, the check counts the
/// missed gap, and `missing_sample` stays clear.
///
/// The count covers `check_deadline` alone, not the rest of a receive: a
/// subscriber's own route state reads through its transport's platform, a
/// `FaultPlatform`, which does not count reads.
#[test]
fn a_receive_path_deadline_check_whose_read_succeeds_takes_one_guarded_read() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    static PLACED: StartupRegion<16384> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let placed = PLACED.claim().unwrap();
    let base = f.runtime.core.rx[ROUTE.0 as usize].common();
    let route = RxCommon::new(
        base.name,
        base.id,
        base.binding_route,
        base.kind,
        base.source_filter.clone(),
        base.sink_filter.clone(),
        base.clients,
        base.envelope,
        base.admitted,
        base.limits,
        PeerTable::new_in(&placed, 1).unwrap(),
        base.qos,
        base.heap,
        base.deviations,
        f.counted_core.shared,
    );
    let armed = placed
        .place(ArmedDeadline {
            monitor: CoherentDeadline::try_new(
                MonitorConfig::new(DEADLINE_NS, 0).unwrap(),
                START_NS,
            )
            .unwrap(),
            report: DeadlineTimingReport::pending(None),
        })
        .unwrap();
    route.monitor.publish(armed).unwrap();
    CLOCK.advance(DEADLINE_NS + 1);
    let before = f.counted.reads();
    assert!(route.check_deadline(), "the check counted the missed gap");
    assert_eq!(f.counted.reads() - before, 1, "one guarded read");
    let report = route.monitor.get().unwrap().monitor.report();
    assert_eq!((report.origin_ns, report.missed_gaps), (START_NS, 1));
    assert!(!report.missing_sample);
}

/// While the monotonic clock fails, the receive that first sets a monitored
/// route's `missing_sample` notifies the transport's signal, so a runtime
/// wait whose token was taken before that receive returns `Ok(Notified)`,
/// not the failure. Without the receive, the same wait returns the failure.
/// A later receive from the same route notifies nothing:
/// `a_monitored_route_notifies_on_its_first_failing_receive_only`.
#[test]
fn a_receive_while_the_clock_fails_is_seen_by_a_later_wait_as_a_notification() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    let token = f.runtime.wait_token();
    assert_eq!(
        f.runtime.wait_checked(token, Duration::from_millis(1)),
        Err(ClockFailure::Read(ClockError::Os { code: -1 }))
    );
    let token = f.runtime.wait_token();
    assert_eq!(f.take(), None);
    assert_eq!(
        f.runtime.wait_checked(token, Duration::from_millis(1)),
        Ok(SignalWait::Notified)
    );
    CLOCK.fail_monotonic(0);
}

/// A transport over its own clock with one subscriber whose route has no
/// deadline monitor, in runtime mode.
struct Unmonitored {
    _memory: StartupMemory,
    runtime: TransportRuntime,
    subscriber: Subscriber<u32>,
}

fn unmonitored(
    clock: &'static FaultPlatform,
    region: &'static StartupRegion<REGION>,
) -> Unmonitored {
    let memory = region.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, clock, NullHandoff).unwrap();
    let subscriber = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .build()
        .unwrap();
    let runtime = setup.enter_runtime().unwrap();
    let subscriber = subscriber.activate(&runtime).unwrap();
    assert!(
        runtime.deadline_report(subscriber.route_id()).is_none(),
        "no monitor"
    );
    Unmonitored {
        _memory: memory,
        runtime,
        subscriber,
    }
}

impl Unmonitored {
    fn take(&self) -> Option<u32> {
        self.subscriber
            .try_recv()
            .unwrap()
            .map(|received| *received)
    }
}

/// The transport signal's epoch: each notification moves it by one. The
/// epoch is private to `signal`, and on the host a fresh token's derived
/// `Debug` text is the one view of it, so this reads it from that text.
fn epoch(shared: &TransportShared) -> u32 {
    let text = std::format!("{:?}", shared.signal().token());
    text.split("epoch: ")
        .nth(1)
        .and_then(|rest| rest.split(',').next())
        .and_then(|digits| digits.parse().ok())
        .expect("WaitToken's Debug text names its epoch")
}

const READ_FAILED: ClockFailure = ClockFailure::Read(ClockError::Os { code: -1 });

/// A route without a deadline monitor latches nothing when a receive's check
/// read fails, so its receives notify nothing: while the clock fails, three
/// receives leave the transport's epoch where it was, and a wait whose token
/// was taken before them returns the failure.
#[test]
fn failing_receives_from_an_unmonitored_route_notify_nothing_and_the_wait_reports_the_failure() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = unmonitored(&CLOCK, &MEMORY);
    let shared = f.runtime.core.shared;
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    let token = f.runtime.wait_token();
    let service = shared.deadline_signal.token();
    let before = epoch(shared);
    for _ in 0..3 {
        assert_eq!(f.take(), None);
    }
    assert_eq!(epoch(shared), before);
    assert_eq!(shared.signal().inspect(token), None);
    assert_eq!(shared.deadline_signal.inspect(service), None);
    assert_eq!(
        f.runtime.wait_checked(token, Duration::from_millis(1)),
        Err(READ_FAILED)
    );
    CLOCK.fail_monotonic(0);
}

/// On a monitored route the first receive whose check read fails sets
/// `missing_sample` and notifies the transport's signal once. A second such
/// receive, with a token taken after the first, notifies nothing, so a wait
/// on that token returns the failure. The deadline service's signal is
/// notified neither time.
#[test]
fn a_monitored_route_notifies_on_its_first_failing_receive_only() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let shared = f.runtime.core.shared;
    let service = shared.deadline_signal.token();
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    let first = f.runtime.wait_token();
    let before = epoch(shared);
    assert_eq!(f.take(), None);
    assert!(f.report().missing_sample);
    assert_eq!(shared.signal().inspect(first), Some(SignalWait::Notified));
    assert_eq!(epoch(shared), before.wrapping_add(1), "one notification");
    let second = f.runtime.wait_token();
    assert_eq!(f.take(), None);
    assert_eq!(shared.signal().inspect(second), None, "already set");
    assert_eq!(epoch(shared), before.wrapping_add(1));
    assert_eq!(
        f.runtime.wait_checked(second, Duration::from_millis(1)),
        Err(READ_FAILED)
    );
    assert_eq!(shared.deadline_signal.inspect(service), None);
    CLOCK.fail_monotonic(0);
}

/// The loop of the migration guide's "Waits recheck the time and can report
/// a failed clock": take a token, receive, wait with `wait_checked`, and go
/// round again on `Ok`. Returns the 1-based iteration whose wait gave `Err`,
/// with the failure; `None` if none did within `cap` iterations.
fn serve(
    runtime: &TransportRuntime,
    receive: impl Fn(),
    cap: usize,
) -> Option<(usize, ClockFailure)> {
    for iteration in 1..=cap {
        let token = runtime.wait_token();
        receive();
        match runtime.wait_checked(token, Duration::from_millis(1)) {
            Ok(SignalWait::Notified | SignalWait::TimedOut) => {}
            Ok(SignalWait::WrongSignal) => panic!("token from this runtime"),
            Err(failure) => return Some((iteration, failure)),
        }
    }
    None
}

/// That loop, capped at 16 iterations, while the monotonic clock fails and no
/// frame arrives: over a route without a monitor it reaches its `Err` arm on
/// the first iteration; over a monitored route, on the second, after the one
/// notification of the receive that set `missing_sample`. Frames that keep
/// arriving would keep notifying; this test sends none.
#[test]
fn the_guides_receive_then_wait_loop_reaches_err_while_the_clock_fails() {
    static PLAIN_CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static PLAIN_MEMORY: StartupRegion<REGION> = StartupRegion::new();
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let plain = unmonitored(&PLAIN_CLOCK, &PLAIN_MEMORY);
    PLAIN_CLOCK.fail_monotonic(UNTIL_CLEARED);
    assert_eq!(
        serve(&plain.runtime, || assert_eq!(plain.take(), None), 16),
        Some((1, READ_FAILED))
    );
    PLAIN_CLOCK.fail_monotonic(0);
    let monitored = arrivals(&CLOCK, &MEMORY);
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    assert_eq!(
        serve(
            &monitored.runtime,
            || assert_eq!(monitored.take(), None),
            16
        ),
        Some((2, READ_FAILED))
    );
    CLOCK.fail_monotonic(0);
}

/// After the first failing receive has set `missing_sample` and notified, the
/// clock recovers: the next receive's check counts the due gap and notifies
/// nothing. The clock fails again: a failing receive notifies nothing, as the
/// fact is still set. A push arrival whose sample read fails still notifies
/// both signals, on every frame, since it records work; its frames are
/// received while the clock fails.
#[test]
fn a_latched_route_stays_quiet_after_recovery_and_push_arrivals_still_notify() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let shared = f.runtime.core.shared;
    CLOCK.advance(DEADLINE_NS + 1);
    CLOCK.fail_monotonic(1);
    let token = shared.signal().token();
    assert_eq!(f.take(), None);
    assert!(f.report().missing_sample);
    assert_eq!(shared.signal().inspect(token), Some(SignalWait::Notified));
    let token = shared.signal().token();
    assert_eq!(f.take(), None);
    let report = f.report();
    assert_eq!((report.origin_ns, report.missed_gaps), (START_NS, 1));
    assert!(report.missing_sample, "sticky");
    assert_eq!(shared.signal().inspect(token), None);
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    let token = shared.signal().token();
    assert_eq!(f.take(), None);
    assert_eq!(shared.signal().inspect(token), None, "still set");
    for value in [1, 2] {
        let token = shared.signal().token();
        let service = shared.deadline_signal.token();
        assert_eq!(
            f.port().deliver(ROUTE, copied(publish(value, None))),
            Ok(())
        );
        assert_eq!(shared.signal().inspect(token), Some(SignalWait::Notified));
        assert_eq!(
            shared.deadline_signal.inspect(service),
            Some(SignalWait::Notified)
        );
    }
    assert_eq!(f.take(), Some(1));
    assert_eq!(f.take(), Some(2));
    assert_eq!(f.report().origin_ns, START_NS);
    CLOCK.fail_monotonic(0);
}

/// Failing receives racing on one monitored route, from eight threads: the
/// transport's epoch moves by exactly one, the notification of the receive
/// whose latch call set `missing_sample`. The test does not control the
/// schedule; the oracle holds for every interleaving.
#[test]
fn racing_failing_receives_on_one_route_notify_once() {
    const THREADS: usize = 8;
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let shared = f.runtime.core.shared;
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    let before = epoch(shared);
    let subscriber = &f.subscriber;
    let start = std::sync::Barrier::new(THREADS);
    let taken = std::thread::scope(|scope| {
        let receivers: [_; THREADS] = core::array::from_fn(|_| {
            scope.spawn(|| {
                start.wait();
                (0..4)
                    .filter(|_| match subscriber.try_recv() {
                        Ok(taken) => taken.is_some(),
                        // A racing receive holds the route's one lease; the
                        // check still ran (it follows the take attempt).
                        Err(refused) => {
                            assert_eq!(refused, ReceiveError::MaxHeldExceeded);
                            false
                        }
                    })
                    .count()
            })
        });
        receivers
            .into_iter()
            .map(|receiver| receiver.join().unwrap())
            .sum::<usize>()
    });
    assert_eq!(taken, 0);
    assert_eq!(epoch(shared), before.wrapping_add(1));
    assert!(f.report().missing_sample);
    CLOCK.fail_monotonic(0);
}

/// A service pass over a real transport whose read for its one route, which
/// has no monitor, fails: it ends nothing and notifies neither signal.
#[test]
fn a_failing_pass_over_an_unmonitored_route_notifies_nothing() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = unmonitored(&CLOCK, &MEMORY);
    let shared = f.runtime.core.shared;
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    let token = shared.signal().token();
    let service = shared.deadline_signal.token();
    let before = epoch(shared);
    assert_eq!(service_pass(f.runtime.core, None).completed_items, 0);
    assert_eq!(epoch(shared), before);
    assert_eq!(shared.signal().inspect(token), None);
    assert_eq!(shared.deadline_signal.inspect(service), None);
    CLOCK.fail_monotonic(0);
}

/// An RPC client whose response route has a published monitor. A first
/// service pass whose read for that route fails latches `missing_sample` and
/// notifies; a second notifies nothing. With a call pending, a failing pass
/// on the already-latched route still ends the ARMED call `TIMED_OUT`, counts
/// it in `completed_items`, and moves the transport's signal: that
/// notification is the ended call's recorded wake, since the sink, as the
/// second pass shows, adds none. The two passes without a call do not notify
/// the deadline service. (The call's start does, to plan its deadline, so
/// the third pass is not checked for it.)
#[test]
fn a_call_ended_on_a_failed_clock_on_a_latched_route_is_counted_and_still_notifies() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let memory = MEMORY.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).unwrap();
    let client = RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
        .wire(TestWire { fail_encode: false })
        .ttl(Duration::from_millis(10))
        .build()
        .unwrap();
    let armed = memory
        .place(ArmedDeadline {
            monitor: CoherentDeadline::try_new(
                MonitorConfig::new(DEADLINE_NS, 0).unwrap(),
                START_NS,
            )
            .unwrap(),
            report: DeadlineTimingReport::pending(None),
        })
        .unwrap();
    let runtime = setup.enter_runtime().unwrap();
    let client = client.activate(&runtime).unwrap();
    // The client's response route is the transport's only receive route.
    let responses = runtime.core.rx[0];
    responses.common().monitor.publish(armed).unwrap();
    let missing = || {
        runtime
            .deadline_report(responses.id())
            .unwrap()
            .missing_sample
    };
    let shared = runtime.core.shared;
    let service = shared.deadline_signal.token();
    // Each pass's first guarded read is its one route's.
    CLOCK.fail_monotonic(1);
    let token = shared.signal().token();
    assert_eq!(service_pass(runtime.core, None).completed_items, 0);
    assert!(missing());
    assert_eq!(shared.signal().inspect(token), Some(SignalWait::Notified));
    CLOCK.fail_monotonic(1);
    let token = shared.signal().token();
    assert_eq!(service_pass(runtime.core, None).completed_items, 0);
    assert_eq!(shared.signal().inspect(token), None, "already latched");
    assert_eq!(shared.deadline_signal.inspect(service), None);
    let mut call = client.invoke(&1).unwrap();
    CLOCK.fail_monotonic(1);
    let token = shared.signal().token();
    assert_eq!(
        service_pass(runtime.core, None).completed_items,
        1,
        "the ended call is counted"
    );
    assert_eq!(shared.signal().inspect(token), Some(SignalWait::Notified));
    assert!(missing());
    assert!(matches!(call.try_response(), Err(CallError::TimedOut)));
}

/// A direct push arrival whose sample read fails is not timestamped: the
/// route's origin is unchanged and its `missing_sample` is set. The frame is
/// delivered as with a good read, on the copied path (`deliver`) and the
/// retained one (`deliver_frame`). A frame refused with a good read is refused
/// with the same error on a failed one. A good read then records the arrival
/// at its reading.
#[test]
fn a_push_arrival_whose_read_fails_is_not_timestamped_and_the_frame_is_handled_alike() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    CLOCK.advance(100);
    // Each delivery's first guarded read is its arrival sample; a publish
    // without time-to-live reads no other clock.
    CLOCK.fail_monotonic(1);
    assert_eq!(f.port().deliver(ROUTE, copied(publish(1, None))), Ok(()));
    let report = f.report();
    assert_eq!(report.origin_ns, START_NS);
    assert!(report.missing_sample);
    CLOCK.fail_monotonic(1);
    assert_eq!(
        f.port().deliver_frame(ROUTE, retained(publish(2, None))),
        Ok(())
    );
    assert_eq!(f.report().origin_ns, START_NS);
    assert_eq!(f.take(), Some(1));
    assert_eq!(f.take(), Some(2));
    // A frame the route refuses (not a whole frame) gets the same refusal
    // whether or not its arrival sample could be read.
    let garbage: &'static [u8] = Box::leak(Box::new([0_u8; 8]));
    let refused = f.port().deliver(ROUTE, copied(garbage));
    assert!(refused.is_err());
    CLOCK.fail_monotonic(1);
    assert_eq!(f.port().deliver(ROUTE, copied(garbage)), refused);
    // With a good read the arrival is recorded at the reading.
    assert_eq!(f.port().deliver(ROUTE, copied(publish(3, None))), Ok(()));
    assert_eq!(f.report().origin_ns, START_NS + 100);
    assert_eq!(f.take(), Some(3));
}

/// Work that reads no clock is not refused while both clocks fail: a publish
/// whose time-to-live is 0 is delivered on both paths and received, and only
/// its arrival sample is missing.
#[test]
fn a_ttl_zero_publish_is_received_while_both_clocks_fail() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    CLOCK.fail_wall(UNTIL_CLEARED);
    assert_eq!(
        f.port()
            .deliver(ROUTE, copied(publish(4, Some(Duration::ZERO)))),
        Ok(())
    );
    assert_eq!(
        f.port()
            .deliver_frame(ROUTE, retained(publish(5, Some(Duration::ZERO)))),
        Ok(())
    );
    assert_eq!(f.take(), Some(4));
    assert_eq!(f.take(), Some(5));
    let report = f.report();
    assert_eq!(report.origin_ns, START_NS);
    assert!(report.missing_sample);
    CLOCK.fail_monotonic(0);
    CLOCK.fail_wall(0);
}

/// `try_arrival_now` gives the cause of a failed read: the backend's failure,
/// or a reading below one the transport's guard holds. `arrival_now` returns
/// the platform's `now()` in both cases, as it does with a good read, and
/// takes no guarded read (it does not use up an injected failure).
#[test]
fn try_arrival_now_reports_a_failed_read_and_arrival_now_is_unchanged() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let port = f.port();
    CLOCK.fail_monotonic(1);
    assert_eq!(port.arrival_now(), Monotonic(START_NS));
    assert_eq!(
        port.try_arrival_now(),
        Err(ClockFailure::Read(ClockError::Os { code: -1 }))
    );
    CLOCK.advance(1_000);
    assert_eq!(port.try_arrival_now(), Ok(Monotonic(START_NS + 1_000)));
    assert_eq!(port.arrival_now(), Monotonic(START_NS + 1_000));
    CLOCK.step_back(400);
    assert_eq!(
        port.try_arrival_now(),
        Err(ClockFailure::SteppedBack {
            held: Monotonic(START_NS + 1_000),
            read: Monotonic(START_NS + 600),
        })
    );
    assert_eq!(port.arrival_now(), Monotonic(START_NS + 600));
}

/// A binding sample later than a fresh read of the clock is latched as a
/// missing sample: the origin is unchanged and the report still returns
/// `Ok`. The check took one read, and the guard's mark was not raised to the
/// sample: a read at the clock's own time still succeeds.
#[test]
fn arrived_latches_a_sample_later_than_a_fresh_read_as_missing() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let port = f.counted_port();
    CLOCK.advance(100);
    assert_eq!(port.arrived(ROUTE, Monotonic(START_NS + 101)), Ok(()));
    assert_eq!(f.counted.reads(), 1);
    let report = f.report();
    assert_eq!(report.origin_ns, START_NS);
    assert!(report.missing_sample);
    assert_eq!(port.try_arrival_now(), Ok(Monotonic(START_NS + 100)));
}

/// A sample read from the same clock before the report, above the guard's
/// mark, is admitted after one fresh read: it becomes the origin, with no
/// missing sample. A sample at or below the mark takes no read: one equal to
/// the mark, and an older one, which changes nothing, as an older arrival
/// does with a good clock.
#[test]
fn arrived_admits_a_sample_taken_before_the_report_and_one_at_or_below_the_mark() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let port = f.counted_port();
    CLOCK.advance(200);
    let sampled = CLOCK.now();
    CLOCK.advance(50);
    assert_eq!(port.arrived(ROUTE, sampled), Ok(()));
    assert_eq!(f.counted.reads(), 1, "one fresh read");
    let report = f.report();
    assert_eq!(report.origin_ns, START_NS + 200);
    assert!(!report.missing_sample);
    // The fresh read raised the mark to `START_NS + 250`.
    CLOCK.advance(50);
    assert_eq!(port.arrived(ROUTE, Monotonic(START_NS + 250)), Ok(()));
    assert_eq!(f.counted.reads(), 1, "at the mark: no read");
    assert_eq!(f.report().origin_ns, START_NS + 250);
    assert_eq!(port.arrived(ROUTE, Monotonic(START_NS + 220)), Ok(()));
    assert_eq!(f.counted.reads(), 1, "below the mark: no read");
    let report = f.report();
    assert_eq!(
        report.origin_ns,
        START_NS + 250,
        "an older arrival changes nothing"
    );
    assert!(!report.missing_sample);
}

/// A sample above the guard's mark that is checked against a failed fresh
/// read is latched as missing, though it is not later than the clock: the
/// check takes that one read, and no other. A sample at or below the mark is
/// still admitted while the clock fails, since it takes no read.
#[test]
fn arrived_latches_a_sample_checked_against_a_failed_read_as_missing() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let port = f.counted_port();
    assert_eq!(port.try_arrival_now(), Ok(Monotonic(START_NS)));
    CLOCK.advance(300);
    let reads = f.counted.reads();
    CLOCK.fail_monotonic(1);
    assert_eq!(port.arrived(ROUTE, Monotonic(START_NS + 300)), Ok(()));
    assert_eq!(f.counted.reads(), reads + 1);
    let report = f.report();
    assert_eq!(report.origin_ns, START_NS);
    assert!(report.missing_sample);
    // At the mark, while every read fails: admitted, with no read.
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    assert_eq!(port.arrived(ROUTE, Monotonic(START_NS)), Ok(()));
    assert_eq!(f.counted.reads(), reads + 1);
    CLOCK.fail_monotonic(0);
    // An unknown route is refused before any read.
    assert_eq!(
        port.arrived(InboundRoute(1), Monotonic(START_NS + 300)),
        Err(ReceiveError::UnknownRoute)
    );
    assert_eq!(f.counted.reads(), reads + 1);
}

/// With a clock that always reads, every result is the one an unguarded read
/// gave: a push arrival is recorded at the clock's time; a binding sample
/// from the clock is recorded; a receive past the deadline counts the gap;
/// `try_arrival_now` and `arrival_now` give the clock's time.
#[test]
fn with_a_clock_that_always_reads_arrivals_and_checks_are_unchanged() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = arrivals(&CLOCK, &MEMORY);
    let port = f.port();
    CLOCK.advance(10);
    assert_eq!(port.try_arrival_now(), Ok(Monotonic(START_NS + 10)));
    assert_eq!(port.arrival_now(), Monotonic(START_NS + 10));
    assert_eq!(port.deliver(ROUTE, copied(publish(6, None))), Ok(()));
    assert_eq!(f.report().origin_ns, START_NS + 10);
    assert_eq!(f.take(), Some(6));
    CLOCK.advance(10);
    assert_eq!(port.arrived(ROUTE, port.arrival_now()), Ok(()));
    assert_eq!(f.report().origin_ns, START_NS + 20);
    assert_eq!(
        port.deliver_frame(ROUTE, retained(publish(7, None))),
        Ok(())
    );
    assert_eq!(f.take(), Some(7));
    CLOCK.advance(DEADLINE_NS + 1);
    assert_eq!(f.take(), None);
    let report = f.report();
    assert_eq!((report.origin_ns, report.missed_gaps), (START_NS + 20, 1));
    assert!(!report.missing_sample);
}

/// A send route whose message-ID seed cannot read the wall clock is refused
/// with `ClockUnavailable` (`failure: None`, the wall clock), for a publisher
/// and an RPC client's request route. The refusal comes before the binding
/// prepares the route, so the setup stays usable: the same roles build once
/// the wall clock reads, and the transport enters runtime mode.
#[test]
fn a_send_route_is_refused_when_its_id_seed_wall_read_fails() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let memory = MEMORY.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).unwrap();
    let refusal = || StartupError::ClockUnavailable {
        operation: ID_SEED_READ,
        failure: None,
    };
    let publisher = || {
        Publisher::<u32>::on(&setup, &TestUri(1), 0x8004_u16)
            .wire(TestWire { fail_encode: false })
            .build()
    };
    let client = || {
        RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
            .wire(TestWire { fail_encode: false })
            .build()
    };
    CLOCK.fail_wall(UNTIL_CLEARED);
    assert_eq!(publisher().err(), Some(refusal()));
    assert_eq!(setup.usability(), SetupUsability::Usable);
    assert_eq!(client().err(), Some(refusal()));
    assert_eq!(setup.usability(), SetupUsability::Usable);
    CLOCK.fail_wall(0);
    let publisher = publisher().unwrap();
    let client = client().unwrap();
    let runtime = setup.enter_runtime().unwrap();
    assert!(publisher.activate(&runtime).is_ok());
    assert!(client.activate(&runtime).is_ok());
}
