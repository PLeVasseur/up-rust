//! The deadline service's pass and planning when a route's guarded clock read
//! fails or steps back: the route gets no deadline decision on an unknown
//! time, its `RxCommon::clock_failed` sink latches `missing_sample` and
//! notifies only the transport's signal, and `plan` gives `ClockFailed`
//! (DESIGN.md 2.c and 2.e).
//!
//! Every test runs over [`Recorder`] with routes that are in-crate monitor
//! doubles ([`Monitored`]): a real `RxCommon` on the fixture's own transport,
//! with an armed deadline monitor published directly, as a native setup with
//! a monitored route cannot be built today. A double records each `service`
//! call and its reading. `Recorder::reads` counts the guarded reads; the
//! pass's start and completion reads are `now` calls and are not among them.

extern crate std;

use super::{
    PublishedLifetimePolicy, Recorder, RuntimeCore, TransportRuntime, TransportSetup,
    TransportShared, READ_FAILED, START_NS, STEP_NS, UNTIMED, WALL_MS,
};
use crate::communication::LocalUriProvider;
use crate::frame::header::HeaderLimits;
use crate::memory::{StartupMemory, StartupRegion};
use crate::platform::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use crate::platform::fault::{FaultPlatform, UNTIL_CLEARED};
use crate::platform::{ClockFailure, Monotonic, MonotonicGuard, Platform, NATIVE};
use crate::signal::{Signal, SignalWait};
use crate::transport::deadline_monitor::{MonitorConfig, WaitRequest};
use crate::transport::deadline_service::{cycle, cycle_in, plan, service_pass};
use crate::transport::deadline_timing::{ArmedDeadline, DeadlineTimingReport};
use crate::transport::error::StartupError;
use crate::transport::inbound::{InboundDispatch, PeerTable, RxCommon};
use crate::transport::metadata::CoherentDeadline;
use crate::transport::report::{Counters, RouteAllocation, RouteId, RouteReport};
use crate::transport::tests::{NullHandoff, TestUri};
use crate::transport::{
    BindingRoute, DeadlineServiceEntry, Envelope, InboundFrame, Qos, ReceiveError, RouteDirection,
    RouteName,
};
use crate::uattributes::UMessageType;
use crate::wire::RuntimeHeap;

const ROUTES: usize = 3;
const FIXTURE: usize = 1 << 18;
/// The monitors' deadline: far beyond every reading of these tests, so no
/// check counts a gap and no route completes an item.
const MONITOR_DEADLINE_NS: u64 = 5_000_000;

/// An in-crate monitor double: a receive route over a real `RxCommon` on the
/// fixture's transport, whose monitor the fixture arms. `service` makes the
/// route's deadline check at the reading it is given, as a subscriber's does,
/// records the call, then moves the recorder's clock by `advance_ns`, so that
/// the routes of one pass read different times.
struct Monitored {
    common: RxCommon,
    services: AtomicU32,
    serviced_at: AtomicU64,
    clock: &'static FaultPlatform,
    advance_ns: u64,
}

impl InboundDispatch for Monitored {
    fn common(&self) -> &RxCommon {
        &self.common
    }
    fn deliver(&'static self, _: InboundFrame<'_>) -> Result<(), ReceiveError> {
        Err(ReceiveError::WrongRoute)
    }
    fn pull_limit(&self) -> usize {
        0
    }
    fn binding_route(&self) -> BindingRoute {
        self.common.binding_route
    }
    fn startup_check(&self) -> Result<(), StartupError> {
        Ok(())
    }
    fn report(&self) -> RouteReport {
        self.common.report(0, 0, RouteAllocation::forward())
    }
    fn counters(&self) -> &Counters {
        &self.common.counters
    }
    fn id(&self) -> RouteId {
        self.common.id
    }
    fn service(&'static self, now: Monotonic) -> usize {
        self.services.fetch_add(1, Ordering::SeqCst);
        self.serviced_at.store(now.0, Ordering::SeqCst);
        let counted = self.common.check_deadline_at(now);
        self.clock.advance(self.advance_ns);
        usize::from(counted)
    }
}

impl Monitored {
    fn services(&self) -> u32 {
        self.services.load(Ordering::SeqCst)
    }
    fn serviced_at(&self) -> u64 {
        self.serviced_at.load(Ordering::SeqCst)
    }
    fn missing_sample(&self) -> bool {
        self.common.monitor.report().unwrap().missing_sample
    }
}

/// A transport on `recorder` with [`ROUTES`] monitored doubles, each armed at
/// origin 0, in runtime form; built as the parent module's `fixture` builds
/// its transport.
struct Routed {
    _memory: StartupMemory,
    _setup: TransportSetup,
    core: &'static RuntimeCore,
    routes: [&'static Monitored; ROUTES],
}

impl Routed {
    fn services(&self) -> [u32; ROUTES] {
        self.routes.map(Monitored::services)
    }
    fn missing(&self) -> [bool; ROUTES] {
        self.routes.map(Monitored::missing_sample)
    }
}

fn routed(
    recorder: &'static Recorder,
    region: &'static StartupRegion<FIXTURE>,
    advance_ns: u64,
) -> Routed {
    let memory = region.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &recorder.clock, NullHandoff).unwrap();
    let signal: &'static mut Signal = memory.place(Signal::new()).unwrap();
    let shared: &'static TransportShared = memory
        .place(TransportShared {
            platform: recorder,
            platform_guard: recorder.monotonic_guard(),
            own_guard: MonotonicGuard::new(),
            signal: AtomicPtr::new(core::ptr::from_mut(signal)),
            binding: setup.binding(),
            lifetime_policy: PublishedLifetimePolicy::new(),
            deadline_signal: Signal::new(),
            deadline_cancelled: AtomicBool::new(false),
        })
        .unwrap();
    assert!(recorder.shared.set(shared).is_ok());
    let routes: [&'static Monitored; ROUTES] = core::array::from_fn(|i| {
        let index = u16::try_from(i).unwrap();
        let source = TestUri(1).get_resource_uri(0x8001 + index);
        let name = memory
            .place(RouteName {
                direction: RouteDirection::Receive,
                kind: Some(UMessageType::Publish),
                source: source.clone(),
                sink: None,
            })
            .unwrap();
        let common = RxCommon::new(
            name,
            RouteId(u32::from(index)),
            BindingRoute(u32::from(index)),
            Some(UMessageType::Publish),
            source,
            None,
            &[],
            Envelope::NativeWholeFrame,
            &[],
            HeaderLimits { max_token_len: 0 },
            PeerTable::new_in(&memory, 1).unwrap(),
            Qos::DEFAULT,
            RuntimeHeap::None,
            &[],
            shared,
        );
        let route: &'static Monitored = memory
            .place(Monitored {
                common,
                services: AtomicU32::new(0),
                serviced_at: AtomicU64::new(0),
                clock: &recorder.clock,
                advance_ns,
            })
            .unwrap();
        let armed: &'static ArmedDeadline = memory
            .place(ArmedDeadline {
                monitor: CoherentDeadline::try_new(
                    MonitorConfig::new(MONITOR_DEADLINE_NS, 0).unwrap(),
                    0,
                )
                .unwrap(),
                report: DeadlineTimingReport::pending(None),
            })
            .unwrap();
        route.common.monitor.publish(armed).unwrap();
        route
    });
    let rx: &'static [&'static dyn InboundDispatch] = memory
        .place(routes.map(|route| route as &'static dyn InboundDispatch))
        .unwrap();
    let core: &'static RuntimeCore = memory
        .place(RuntimeCore {
            activation_sample_ns: 0,
            id: 1,
            binding: "pass fixture",
            shared,
            tx: &[],
            rx,
            waivers: &[],
            reports: &[],
        })
        .unwrap();
    for route in routes {
        assert!(!route.missing_sample(), "armed with no missing sample");
    }
    Routed {
        _memory: memory,
        _setup: setup,
        core,
        routes,
    }
}

/// Makes the recorder's `n`-th guarded read from now (1-based) fail.
fn fail_read(recorder: &Recorder, n: u32) {
    let at = recorder.reads.load(Ordering::SeqCst) + n - 1;
    recorder
        .fail_reads
        .fetch_or(1_u64.checked_shl(at).unwrap(), Ordering::SeqCst);
}

// ---- The service pass ----

#[test]
fn a_route_whose_read_fails_gets_no_deadline_decision_and_the_others_are_serviced_with_their_own_readings(
) {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 100);
    let shared = f.core.shared;
    let deadline_token = shared.deadline_signal.token();
    let transport_token = shared.signal().token();
    // The pass's guarded reads are one per route; the second fails.
    fail_read(&R, 2);
    let pass = service_pass(f.core, 500);
    assert_eq!(R.reads.load(Ordering::SeqCst), 3);
    // Route 0 reads 1_000 and moves the clock to 1_100; route 1's read
    // fails; route 2 reads 1_100: each serviced route has its own reading.
    assert_eq!(f.services(), [1, 0, 1]);
    assert_eq!(f.routes[0].serviced_at(), START_NS);
    assert_eq!(f.routes[2].serviced_at(), START_NS + 100);
    assert_eq!(f.missing(), [false, true, false]);
    assert_eq!(pass.completed_items, 0);
    // A route was skipped: the cursor stays at the one the pass was given,
    // not at a reading of the serviced routes.
    assert_eq!(pass.oldest_sample_ns, 500);
    // The sink notified the transport's signal, not the deadline service's.
    assert_eq!(
        shared.signal().inspect(transport_token),
        Some(SignalWait::Notified)
    );
    assert_eq!(shared.deadline_signal.inspect(deadline_token), None);

    // Every route reads: the oldest reading is the cursor, as before.
    // The clock is at 1_200 after the first pass; each route moves it on.
    let pass = service_pass(f.core, 500);
    assert_eq!(f.services(), [2, 1, 2]);
    assert_eq!(pass.oldest_sample_ns, START_NS + 200);

    // Every route's read fails: nothing is serviced, the cursor stays at the
    // one given, not at the pass's start reading or any other time.
    let cursor = pass.oldest_sample_ns;
    for n in 1..=3 {
        fail_read(&R, n);
    }
    let started = R.clock.now().0;
    let pass = service_pass(f.core, cursor);
    assert_ne!(started, cursor);
    assert_eq!(f.services(), [2, 1, 2]);
    assert_eq!(pass.oldest_sample_ns, cursor);
    assert_eq!(f.missing(), [true, true, true]);
    assert_eq!(shared.deadline_signal.inspect(deadline_token), None);
}

#[test]
fn a_stepped_back_route_read_gets_no_deadline_decision() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    // Route 0 reads 1_000 into the transport's own guard; before route 1's
    // read the clock steps back to 500: SteppedBack, and so is route 2's.
    R.step_reads.store(0b10, Ordering::SeqCst);
    let pass = service_pass(f.core, 0);
    assert_eq!(f.services(), [1, 0, 0]);
    assert_eq!(f.missing(), [false, true, true]);
    assert_eq!(pass.oldest_sample_ns, 0);
}

// ---- No re-trigger of the deadline service ----

/// After a cycle in which every route's guarded read fails, the deadline
/// signal's epoch equals the token taken before the pass, in the interrupt
/// form of the cycle (the MCU dispatch's) and the ordinary one. The plan is
/// `ClockFailed` with no reading, for which the MCU dispatch's decision
/// stores no request, and `rearm` then pends nothing: the cycle does not
/// re-trigger the dispatch.
#[test]
fn a_cycle_whose_every_route_read_fails_moves_no_deadline_epoch_and_stores_no_request() {
    use crate::platform::mcu_decision::{dispatched, rearm, Rearm};
    use crate::platform::ClockError;
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    let shared = f.core.shared;
    R.clock.fail_monotonic(UNTIL_CLEARED);
    let before = shared.deadline_signal.token();
    let transport_token = shared.signal().token();
    for interrupt in [true, false] {
        let done = if interrupt {
            cycle_in::<true>(f.core, 0)
        } else {
            cycle(f.core, 0)
        }
        .unwrap();
        assert_eq!(shared.deadline_signal.inspect(done.token), None);
        assert_eq!(done.next, WaitRequest::ClockFailed { cause: READ_FAILED });
        assert_eq!(done.oldest_sample_ns, 0);
        let node = dispatched(done.next);
        assert!(!node.request, "the dispatch stores no request");
        assert_eq!(node.next, u64::MAX);
        assert_eq!(
            rearm(
                Err(ClockError::Os { code: -1 }),
                node.request,
                node.next,
                |_| u64::MAX
            ),
            Rearm::Retry
        );
        assert_eq!(
            rearm(Ok(Monotonic(START_NS)), node.request, node.next, |_| {
                u64::MAX
            }),
            Rearm::Arm {
                due: u64::MAX,
                pend: false,
            }
        );
    }
    assert_eq!(f.services(), [0, 0, 0]);
    assert_eq!(f.missing(), [true, true, true]);
    assert_eq!(
        shared.signal().inspect(transport_token),
        Some(SignalWait::Notified)
    );
    assert_eq!(shared.deadline_signal.inspect(before), None);
}

/// The worker on a thread, over a recorder whose every guarded monotonic read
/// fails (the pass's route reads, the planning reads and the wait's) and
/// whose waits and wakes are the native backend's, bounded by the parent's
/// backstop. Each cycle's routes call the sink, which notifies the
/// transport's signal only. So the worker makes one backend wait, untimed
/// after `ClockFailed` with no reading, and no further one over a 100 ms
/// window (a spin would make thousands), then returns once the deadline
/// service is cancelled. Ordering rests on the recorder's report that the
/// untimed wait began, not on a sleep; the sleep only spans the window. The
/// claim is for the native backend only: a backend whose wait returns at once
/// would make the worker cycle. Every wait in the test is bounded.
#[test]
fn a_worker_whose_every_route_read_fails_blocks_in_one_untimed_native_wait() {
    static R: Recorder = Recorder::on(FaultPlatform::new(START_NS, WALL_MS), true);
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    static DONE: AtomicU32 = AtomicU32::new(0);
    let f = routed(&R, &M, 0);
    let core = f.core;
    R.clock.fail_monotonic(UNTIL_CLEARED);
    let worker = std::thread::spawn(move || {
        DeadlineServiceEntry::new(core).run();
        DONE.store(1, Ordering::SeqCst);
        NATIVE.wake_all(&DONE);
    });
    assert!(
        super::native_wait_for_nonzero(&R.untimed_entered, 10_000_000_000),
        "the untimed wait began"
    );
    assert_eq!(R.waits(), 1);
    // The cycle's pass ran its routes' sinks before the wait.
    assert_eq!(f.missing(), [true, true, true]);
    assert_eq!(f.services(), [0, 0, 0]);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(R.waits(), 1, "no further backend wait over the window");
    assert_eq!(R.untimed_entered.load(Ordering::SeqCst), 1);
    assert_eq!(R.kinds(), [UNTIMED]);
    assert_eq!(
        DONE.load(Ordering::SeqCst),
        0,
        "the worker is still waiting"
    );
    core.shared.cancel_deadline_service();
    assert!(
        super::native_wait_for_nonzero(&DONE, 10_000_000_000),
        "the worker returned"
    );
    worker.join().unwrap();
    assert_eq!(R.waits(), 1);
    R.assert_script_spent();
}

// ---- Planning ----

/// `plan` as it was before its reads went through the guard: the reference
/// for "with a clock that reads, today's values".
fn plan_before(
    core: &'static RuntimeCore,
    previous: u64,
    sampled: u64,
    caller_deadline: u64,
) -> WaitRequest {
    let mut due = caller_deadline;
    for route in core.rx {
        let now = core.shared.platform.now().0;
        if now < sampled || now < previous {
            return WaitRequest::ServiceNow;
        }
        if let Some(schedule) = route.deadline_schedule(previous, now) {
            match schedule.wait_request(now, due) {
                WaitRequest::ServiceNow => return WaitRequest::ServiceNow,
                failed @ WaitRequest::ClockFailed { .. } => return failed,
                WaitRequest::Until(next) => due = due.min(next),
            }
        }
        if let Some(rpc) = route.rpc_deadline() {
            due = due.min(rpc.0);
        }
    }
    if due <= core.shared.platform.now().0 {
        WaitRequest::ServiceNow
    } else {
        WaitRequest::Until(due)
    }
}

#[test]
fn plan_gives_clock_failed_with_the_cause_on_a_failed_or_stepped_back_read() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    // A route's read fails, or the final read does.
    for n in [1, 2, ROUTES as u32 + 1] {
        fail_read(&R, n);
        assert_eq!(
            plan(f.core, 0, START_NS, u64::MAX),
            WaitRequest::ClockFailed { cause: READ_FAILED }
        );
    }
    // The guard holds 1_000; the clock steps back to 500.
    R.clock.step_back(STEP_NS);
    let stepped = ClockFailure::SteppedBack {
        held: Monotonic(START_NS),
        read: Monotonic(START_NS - STEP_NS),
    };
    assert_eq!(
        plan(f.core, 0, 0, u64::MAX),
        WaitRequest::ClockFailed { cause: stepped }
    );
    // Before this change, the same step back gave ServiceNow.
    assert_eq!(
        plan_before(f.core, 0, START_NS, u64::MAX),
        WaitRequest::ServiceNow
    );
    R.clock.advance(STEP_NS);
    // A reading below a `sampled` or `previous` the guard does not hold.
    for (previous, sampled) in [(0, 2_000), (3_000, 0), (3_000, 2_000)] {
        assert_eq!(
            plan(f.core, previous, sampled, u64::MAX),
            WaitRequest::ClockFailed {
                cause: ClockFailure::SteppedBack {
                    held: Monotonic(previous.max(sampled)),
                    read: Monotonic(START_NS),
                }
            }
        );
    }
    // Planning makes no deadline decision and reaches no sink.
    assert_eq!(f.services(), [0, 0, 0]);
    assert_eq!(f.missing(), [false, false, false]);
}

#[test]
fn with_a_clock_that_reads_plan_gives_todays_values() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    let mut monitor_due = false;
    for (previous, sampled, caller) in [
        (0, START_NS, u64::MAX),
        (0, START_NS, START_NS + 10),
        (0, START_NS, START_NS),
        (0, START_NS, 0),
        (START_NS, START_NS, u64::MAX),
        (500, 700, 2_000_000),
    ] {
        let planned = plan(f.core, previous, sampled, caller);
        assert_eq!(planned, plan_before(f.core, previous, sampled, caller));
        monitor_due |= matches!(planned, WaitRequest::Until(due) if due != caller);
        assert!(!matches!(planned, WaitRequest::ClockFailed { .. }));
    }
    assert!(monitor_due, "a monitor's schedule decided a plan");
    assert_eq!(R.fail_reads.load(Ordering::SeqCst), 0);
}

// ---- The runtime wait ----

#[test]
fn a_route_read_failing_in_the_runtime_waits_own_pass_ends_it_as_notified() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    let runtime = TransportRuntime { core: f.core };
    // Reads: 1 the wait's start read, 2 route 0 (fails), 3 and 4 the others.
    fail_read(&R, 2);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), core::time::Duration::from_millis(1)),
        Ok(SignalWait::Notified)
    );
    assert_eq!(R.waits(), 0);
    assert_eq!(R.reads.load(Ordering::SeqCst), 4);
    assert_eq!(f.services(), [0, 1, 1]);
    assert_eq!(f.missing(), [true, false, false]);
}
