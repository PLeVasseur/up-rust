//! The deadline service's pass and planning when a route's guarded clock read
//! fails or steps back: the route gets no deadline decision on an unknown
//! time, its `RxCommon::clock_failed` sink latches `missing_sample` and,
//! when that call sets it, notifies only the transport's signal, and `plan`
//! gives `ClockFailed` (DESIGN.md 2.c and 2.e).
//!
//! Every test runs over [`Recorder`] with routes that are in-crate monitor
//! doubles ([`Monitored`]): a real `RxCommon` on the fixture's own transport,
//! with an armed deadline monitor published directly, as no setup with a
//! monitored route is qualified (`ACCEPTED_TIMING` is empty), so none can be
//! entered into runtime mode. A double records each `service`
//! call and its reading. `Recorder::reads` counts the guarded reads. The pass
//! has no start read; its completion read is a guarded read too, taken only
//! when no route's read failed in the pass.
//!
//! The arming tests at the end drive `PreparedTiming::arm` over the same
//! doubles with their monitors placed and unpublished, on [`Ticking`], a
//! clock whose every guarded read has its own time.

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
use crate::platform::{
    ClockError, ClockFailure, Monotonic, MonotonicGuard, Platform, WaitResult, NATIVE,
};
use crate::signal::{Signal, SignalWait};
use crate::transport::deadline_monitor::{MonitorConfig, WaitRequest};
use crate::transport::deadline_service::{
    cycle, cycle_in, plan, service_pass, PreparedTiming, ARMING_READ,
};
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

/// Receive route `i` of a fixture: a [`Monitored`] double on `shared`, with
/// no monitor published.
fn double(
    memory: &StartupMemory,
    shared: &'static TransportShared,
    clock: &'static FaultPlatform,
    advance_ns: u64,
    i: usize,
) -> &'static Monitored {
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
        PeerTable::new_in(memory, 1).unwrap(),
        Qos::DEFAULT,
        RuntimeHeap::None,
        &[],
        shared,
    );
    memory
        .place(Monitored {
            common,
            services: AtomicU32::new(0),
            serviced_at: AtomicU64::new(0),
            clock,
            advance_ns,
        })
        .unwrap()
}

/// A placed deadline monitor at origin 0, neither armed by setup nor published.
fn unarmed(memory: &StartupMemory) -> &'static mut ArmedDeadline {
    memory
        .place(ArmedDeadline {
            monitor: CoherentDeadline::try_new(
                MonitorConfig::new(MONITOR_DEADLINE_NS, 0).unwrap(),
                0,
            )
            .unwrap(),
            report: DeadlineTimingReport::pending(None),
        })
        .unwrap()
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
        let route = double(&memory, shared, &recorder.clock, advance_ns, i);
        route.common.monitor.publish(unarmed(&memory)).unwrap();
        route
    });
    let rx: &'static [&'static dyn InboundDispatch] = memory
        .place(routes.map(|route| route as &'static dyn InboundDispatch))
        .unwrap();
    let core: &'static RuntimeCore = memory
        .place(RuntimeCore {
            activation_sample_ns: Some(0),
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
    let pass = service_pass(f.core, Some(500));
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
    assert_eq!(pass.oldest_sample_ns, Some(500));
    // The sink notified the transport's signal, not the deadline service's.
    assert_eq!(
        shared.signal().inspect(transport_token),
        Some(SignalWait::Notified)
    );
    assert_eq!(shared.deadline_signal.inspect(deadline_token), None);

    // Every route reads: the oldest reading is the cursor, as before.
    // The clock is at 1_200 after the first pass; each route moves it on.
    let pass = service_pass(f.core, Some(500));
    assert_eq!(f.services(), [2, 1, 2]);
    assert_eq!(pass.oldest_sample_ns, Some(START_NS + 200));

    // Every route's read fails: nothing is serviced, the cursor stays at the
    // one given, not at the clock's reading before the pass (`started`) or
    // any other time.
    let cursor = pass.oldest_sample_ns;
    for n in 1..=3 {
        fail_read(&R, n);
    }
    let started = Some(R.clock.now().0);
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
    let pass = service_pass(f.core, Some(0));
    assert_eq!(f.services(), [1, 0, 0]);
    assert_eq!(f.missing(), [false, true, true]);
    assert_eq!(pass.oldest_sample_ns, Some(0));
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
            cycle_in::<true>(f.core, Some(0))
        } else {
            cycle(f.core, Some(0))
        }
        .unwrap();
        assert_eq!(shared.deadline_signal.inspect(done.token), None);
        assert_eq!(done.next, WaitRequest::ClockFailed { cause: READ_FAILED });
        assert_eq!(done.oldest_sample_ns, Some(0));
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

/// A pass notifies the transport's signal for a route whose read fails only
/// when the sink sets that route's `missing_sample`: a second failing pass
/// over the same latched route notifies nothing, and a pass in which the
/// other routes' reads fail notifies for them. The deadline signal is never
/// notified. Each token is taken just before its pass, so it sees only that
/// pass's notifications.
#[test]
fn a_failing_pass_notifies_only_for_a_route_it_newly_latches() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    let shared = f.core.shared;
    let deadline_token = shared.deadline_signal.token();
    // The pass's guarded reads are one per route; route 1's is the second.
    fail_read(&R, 2);
    let token = shared.signal().token();
    let _ = service_pass(f.core, Some(0));
    assert_eq!(f.missing(), [false, true, false]);
    assert_eq!(shared.signal().inspect(token), Some(SignalWait::Notified));
    fail_read(&R, 2);
    let token = shared.signal().token();
    let _ = service_pass(f.core, Some(0));
    assert_eq!(f.services(), [2, 0, 2]);
    assert_eq!(f.missing(), [false, true, false]);
    assert_eq!(shared.signal().inspect(token), None, "already latched");
    R.clock.fail_monotonic(UNTIL_CLEARED);
    let token = shared.signal().token();
    let _ = service_pass(f.core, Some(0));
    assert_eq!(f.missing(), [true, true, true]);
    assert_eq!(shared.signal().inspect(token), Some(SignalWait::Notified));
    let token = shared.signal().token();
    let _ = service_pass(f.core, Some(0));
    assert_eq!(shared.signal().inspect(token), None, "all latched");
    R.clock.fail_monotonic(0);
    assert_eq!(f.services(), [2, 0, 2]);
    assert_eq!(shared.deadline_signal.inspect(deadline_token), None);
}

/// Two cycles whose every route read fails, the interrupt form then the
/// ordinary one, as in
/// `a_cycle_whose_every_route_read_fails_moves_no_deadline_epoch_and_stores_no_request`:
/// the first latches every route and notifies the transport's signal; the
/// second, with a transport token taken between them, notifies nothing.
#[test]
fn a_second_cycle_whose_every_route_read_fails_notifies_nothing() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    let shared = f.core.shared;
    R.clock.fail_monotonic(UNTIL_CLEARED);
    let before = shared.deadline_signal.token();
    let first = shared.signal().token();
    let done = cycle_in::<true>(f.core, Some(0)).unwrap();
    assert_eq!(done.next, WaitRequest::ClockFailed { cause: READ_FAILED });
    assert_eq!(f.missing(), [true, true, true]);
    assert_eq!(shared.signal().inspect(first), Some(SignalWait::Notified));
    let second = shared.signal().token();
    let done = cycle(f.core, Some(0)).unwrap();
    assert_eq!(done.next, WaitRequest::ClockFailed { cause: READ_FAILED });
    assert_eq!(shared.signal().inspect(second), None);
    assert_eq!(shared.deadline_signal.inspect(before), None);
    R.clock.fail_monotonic(0);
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
            plan(f.core, Some(0), START_NS, u64::MAX),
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
        plan(f.core, Some(0), 0, u64::MAX),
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
            plan(f.core, Some(previous), sampled, u64::MAX),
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
        let planned = plan(f.core, Some(previous), sampled, caller);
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

/// Once route 0 is latched, its failing read in the runtime wait's own pass
/// notifies nothing, so the wait goes on to its recheck read: when that read
/// fails too, the wait returns the failure, not `Notified`.
#[test]
fn a_route_read_failing_again_in_the_runtime_waits_own_pass_lets_it_report_the_failure() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 0);
    let runtime = TransportRuntime { core: f.core };
    let wait = || runtime.wait_checked(runtime.wait_token(), core::time::Duration::from_millis(1));
    // Reads: 1 the wait's start read, 2 route 0 (fails), 3 and 4 the others.
    fail_read(&R, 2);
    assert_eq!(wait(), Ok(SignalWait::Notified));
    assert_eq!(f.missing(), [true, false, false]);
    // The same, then 5 the recheck read after the pass (fails).
    fail_read(&R, 2);
    fail_read(&R, 5);
    assert_eq!(wait(), Err(READ_FAILED));
    assert_eq!(R.reads.load(Ordering::SeqCst), 4 + 5);
    assert_eq!(R.waits(), 0);
    assert_eq!(f.services(), [0, 2, 2]);
    assert_eq!(f.missing(), [true, false, false]);
}

// ---- Setup: arming ----

/// How far each guarded read of [`Ticking`] moves its clock on.
const TICK_NS: u64 = 100;

/// The arming tests' clock. Guarded read `n` (1-based) reads
/// `START_NS + n * TICK_NS`, so each read of a setup has its own time; the
/// reads whose bit is set in `fail` (bit `n - 1`) fail. `now` is counted and
/// reads `START_NS`. Waits and the wall clock are its `FaultPlatform`'s.
struct Ticking {
    base: FaultPlatform,
    guard: Option<&'static MonotonicGuard>,
    reads: AtomicU32,
    now_calls: AtomicU32,
    fail: AtomicU64,
}

impl Ticking {
    const fn new(guard: Option<&'static MonotonicGuard>) -> Self {
        Self {
            base: FaultPlatform::new(START_NS, WALL_MS),
            guard,
            reads: AtomicU32::new(0),
            now_calls: AtomicU32::new(0),
            fail: AtomicU64::new(0),
        }
    }
    fn reads(&self) -> u32 {
        self.reads.load(Ordering::SeqCst)
    }
    fn now_calls(&self) -> u32 {
        self.now_calls.load(Ordering::SeqCst)
    }
}

impl Platform for Ticking {
    fn now(&self) -> Monotonic {
        self.now_calls.fetch_add(1, Ordering::SeqCst);
        self.base.now()
    }
    fn try_now(&self) -> Result<Monotonic, ClockError> {
        let n = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        if self.fail.load(Ordering::SeqCst) & 1_u64.checked_shl(n - 1).unwrap_or(0) != 0 {
            return Err(ClockError::Os { code: -1 });
        }
        Ok(Monotonic(START_NS + u64::from(n) * TICK_NS))
    }
    fn unix_time_ms(&self) -> Option<u64> {
        self.base.unix_time_ms()
    }
    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        self.base.wait(word, expected, deadline)
    }
    fn wake_one(&self, _: &AtomicU32) {}
    fn wake_all(&self, _: &AtomicU32) {}
    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        self.guard
    }
}

/// A setup on `clock` with [`ROUTES`] monitored doubles, and its prepared
/// timing: the doubles' monitors placed and not yet armed or published, as
/// `PreparedTiming::prepare` leaves them, with no worker.
struct Armable {
    _memory: StartupMemory,
    _setup: TransportSetup,
    shared: &'static TransportShared,
    routes: [&'static Monitored; ROUTES],
}

impl Armable {
    /// Each route's published monitor's origin, `None` where none is published.
    fn origins(&self) -> [Option<u64>; ROUTES] {
        self.routes
            .map(|route| route.common.monitor.report().map(|report| report.origin_ns))
    }
}

fn armable(
    clock: &'static Ticking,
    region: &'static StartupRegion<FIXTURE>,
) -> (Armable, PreparedTiming) {
    let memory = region.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &clock.base, NullHandoff).unwrap();
    let signal: &'static mut Signal = memory.place(Signal::new()).unwrap();
    let shared: &'static TransportShared = memory
        .place(TransportShared {
            platform: clock,
            platform_guard: clock.monotonic_guard(),
            own_guard: MonotonicGuard::new(),
            signal: AtomicPtr::new(core::ptr::from_mut(signal)),
            binding: setup.binding(),
            lifetime_policy: PublishedLifetimePolicy::new(),
            deadline_signal: Signal::new(),
            deadline_cancelled: AtomicBool::new(false),
        })
        .unwrap();
    let routes: [&'static Monitored; ROUTES] =
        core::array::from_fn(|i| double(&memory, shared, &clock.base, 0, i));
    let prepared = PreparedTiming::placed_for_test(
        &memory,
        ROUTES,
        routes.map(|route| (route as &'static dyn InboundDispatch, unarmed(&memory))),
    )
    .unwrap();
    let armable = Armable {
        _memory: memory,
        _setup: setup,
        shared,
        routes,
    };
    (armable, prepared)
}

#[test]
fn arming_reads_once_per_monitored_route_and_starts_each_first_gap_at_its_own_reading() {
    static C: Ticking = Ticking::new(None);
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let (a, prepared) = armable(&C, &M);
    let armed = prepared
        .arm(a.shared)
        .map(|(worker, sample)| (worker.is_none(), sample));
    // The activation sample is the oldest arming reading, route 0's.
    assert_eq!(armed, Ok((true, Some(START_NS + TICK_NS))));
    assert_eq!(C.reads(), 3);
    assert_eq!(C.now_calls(), 0);
    assert_eq!(
        a.origins(),
        [
            Some(START_NS + TICK_NS),
            Some(START_NS + 2 * TICK_NS),
            Some(START_NS + 3 * TICK_NS)
        ]
    );
}

#[test]
fn a_failed_arming_read_refuses_setup_with_its_cause_and_publishes_no_monitor() {
    static C: Ticking = Ticking::new(None);
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let (a, prepared) = armable(&C, &M);
    // Route 0's read succeeds, route 1's fails.
    C.fail.store(0b10, Ordering::SeqCst);
    assert_eq!(
        prepared.arm(a.shared).map(|_| ()),
        Err(StartupError::ClockUnavailable {
            operation: ARMING_READ,
            failure: Some(READ_FAILED),
        })
    );
    // No read after the failed one, and no monitor published: not route 0's,
    // whose read succeeded, nor any other.
    assert_eq!(C.reads(), 2);
    assert_eq!(a.origins(), [None, None, None]);
}

#[test]
fn a_stepped_back_arming_read_refuses_setup_with_the_step_back() {
    static GUARD: MonotonicGuard = MonotonicGuard::new();
    static AHEAD: FaultPlatform = FaultPlatform::new(1_000_000, WALL_MS);
    static C: Ticking = Ticking::new(Some(&GUARD));
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let (a, prepared) = armable(&C, &M);
    // Another reader of the shared guard already holds a later reading.
    assert_eq!(GUARD.read(&AHEAD), Ok(Monotonic(1_000_000)));
    assert_eq!(
        prepared.arm(a.shared).map(|_| ()),
        Err(StartupError::ClockUnavailable {
            operation: ARMING_READ,
            failure: Some(ClockFailure::SteppedBack {
                held: Monotonic(1_000_000),
                read: Monotonic(START_NS + TICK_NS),
            }),
        })
    );
    assert_eq!(C.reads(), 1);
    assert_eq!(a.origins(), [None, None, None]);
}

#[test]
fn with_no_monitored_route_arming_reads_no_clock_and_gives_no_activation_sample() {
    static C: Ticking = Ticking::new(None);
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let (a, _monitored) = armable(&C, &M);
    let none = PreparedTiming::placed_for_test(&a._memory, 0, []).unwrap();
    let armed = none
        .arm(a.shared)
        .map(|(worker, sample)| (worker.is_none(), sample));
    assert_eq!(armed, Ok((true, None)));
    assert_eq!((C.reads(), C.now_calls()), (0, 0));
    assert_eq!(a.origins(), [None, None, None]);
}

// ---- The pass's own reads ----

#[test]
fn a_pass_with_no_route_takes_no_unguarded_read_and_keeps_its_cursor() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<{ super::REGION }> = StartupRegion::new();
    let f = super::fixture(&R, &M);
    // No start reading: with no route the cursor is the one given. The one
    // read is the completion read, through the guard.
    let pass = service_pass(f.core, Some(500));
    assert_eq!(pass.oldest_sample_ns, Some(500));
    assert_eq!(pass.completed_ns, Some(START_NS));
    assert_eq!(R.reads.load(Ordering::SeqCst), 1);
    assert_eq!(R.now_calls.load(Ordering::SeqCst), 0);
    // A failed completion read records no completion time and changes
    // nothing else.
    fail_read(&R, 1);
    let pass = service_pass(f.core, Some(500));
    assert_eq!(pass.oldest_sample_ns, Some(500));
    assert_eq!(pass.completed_ns, None);
    assert_eq!(R.reads.load(Ordering::SeqCst), 2);
    // Nor does a whole cycle read `now`: its pass, planning read and plan.
    let done = cycle(f.core, Some(500)).unwrap();
    assert_eq!(done.oldest_sample_ns, Some(500));
    assert_eq!(done.next, WaitRequest::Until(u64::MAX));
    assert_eq!(R.now_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_pass_over_routes_takes_no_unguarded_read() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let f = routed(&R, &M, 100);
    // One read per route, then the completion read: 1_000, 1_100 and 1_200,
    // each route moving the clock on, then 1_300.
    let pass = service_pass(f.core, Some(500));
    assert_eq!(pass.oldest_sample_ns, Some(START_NS));
    assert_eq!(pass.completed_ns, Some(START_NS + 300));
    assert_eq!(R.reads.load(Ordering::SeqCst), 4);
    // A route's read fails: no further read, no completion reading.
    fail_read(&R, 3);
    let pass = service_pass(f.core, Some(500));
    assert_eq!(pass.completed_ns, None);
    assert_eq!(R.reads.load(Ordering::SeqCst), 7);
    assert_eq!(R.now_calls.load(Ordering::SeqCst), 0);
}

// ---- Runtime entry ----

#[test]
fn runtime_entry_with_no_monitored_route_is_admitted_while_the_monotonic_clock_fails() {
    static P: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static M: StartupRegion<FIXTURE> = StartupRegion::new();
    let memory = M.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &P, NullHandoff).unwrap();
    let _role = crate::communication::two_mode::Subscriber::<u32>::on(
        &setup,
        TestUri(1).get_resource_uri(0x8001),
    )
    .wire(crate::transport::tests::TestWire { fail_encode: false })
    .build()
    .unwrap();
    // The monotonic clock's next guarded read fails. Entry is admitted and
    // leaves that failure for the next read: it took no guarded read. This
    // observes guarded reads only; that arming calls no `now` either is
    // `with_no_monitored_route_arming_reads_no_clock_and_gives_no_activation_sample`'s.
    P.fail_monotonic(1);
    assert!(setup.enter_runtime().is_ok());
    assert_eq!(
        P.try_now(),
        Err(crate::platform::ClockError::Os { code: -1 })
    );
    assert_eq!(P.try_now(), Ok(Monotonic(START_NS)));
}
