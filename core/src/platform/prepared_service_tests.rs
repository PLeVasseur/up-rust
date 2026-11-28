//! Actual-worker development fixture. Private arming is not setup admission.
//! Execute only in a separately supervised process: activated pthread resources
//! remain permanent until process exit, including after service cancellation.
extern crate std;

use super::*;
use crate::communication::two_mode::retirement_integration_tests::native_worker_heap_window_active;
use crate::communication::{two_mode::Subscriber, LocalUriProvider};
use crate::platform::atomic::AtomicU64;
use crate::platform::{Monotonic, MonotonicGuard, NATIVE};
use crate::transport::inbound::{InboundDispatch, RxCommon};
use crate::transport::report::{Counters, RouteId, RouteReport};
use crate::transport::test_access::{ArmedDeadline, CoherentDeadline, MonitorConfig};
use crate::transport::tests::{TestUri, TestWire};
use crate::transport::DeadlineTimingReport;
use crate::transport::{
    BindingRoute, InboundFrame, InboundRoute, ReceiveError, RuntimePort, TransportRuntime,
};

// The real TypedInbound still performs service, monitor/counter publication and
// wake. This permanent test observer only publishes completion evidence. It is
// not another payload queue, scheduler, clock or deadline state machine.
struct ObservedRoute {
    inner: &'static dyn InboundDispatch,
    credits: AtomicU32,
    wrong_thread: AtomicBool,
    first_ns: AtomicU64,
    second_ns: AtomicU64,
}

impl InboundDispatch for ObservedRoute {
    fn common(&self) -> &RxCommon {
        self.inner.common()
    }
    fn deliver(&'static self, frame: InboundFrame<'_>) -> Result<(), ReceiveError> {
        self.inner.deliver(frame)
    }
    fn pull_limit(&self) -> usize {
        self.inner.pull_limit()
    }
    fn binding_route(&self) -> BindingRoute {
        self.inner.binding_route()
    }
    fn startup_check(&self) -> Result<(), crate::transport::error::StartupError> {
        self.inner.startup_check()
    }
    fn report(&self) -> RouteReport {
        self.inner.report()
    }
    fn counters(&self) -> &Counters {
        self.inner.counters()
    }
    fn id(&self) -> RouteId {
        self.inner.id()
    }
    fn service(&'static self, now: Monotonic) -> usize {
        if !native_worker_heap_window_active() {
            self.wrong_thread.store(true, Ordering::Relaxed);
        }
        let completed = self.inner.service(now);
        if completed != 0 {
            // This wrapper is reached by exactly one worker in this fixture.
            // Main never invokes service/wait/pump on either runtime.
            let next = self.credits.load(Ordering::Relaxed).saturating_add(1);
            if next == 1 {
                self.first_ns.store(now.0, Ordering::Relaxed);
            }
            if next == 2 {
                self.second_ns.store(now.0, Ordering::Relaxed);
            }
            self.credits.store(next, Ordering::Release);
            NATIVE.wake_all(&self.credits);
        }
        completed
    }
}

// A test failure timeout is not an admitted service delay or production J.
fn wait_for_credit(route: &ObservedRoute, expected: u32) {
    let limit = NATIVE.now().saturating_add(5_000_000_000);
    loop {
        let seen = route.credits.load(Ordering::Acquire);
        if seen >= expected {
            assert_eq!(seen, expected);
            return;
        }
        assert!(
            NATIVE.now() < limit,
            "actual worker failed to publish a deadline credit"
        );
        NATIVE.wait(&route.credits, seen, Some(limit));
    }
}

// [utest->req~ssr-qos-deadline~3] [utest->req~ssr-runtime-no-heap~1]
// [utest->req~ssr-release-lease-drop~2]
#[test]
#[ignore = "requires fresh source/artifact review and one supervised process; retains activated pthread"]
fn native_worker_counts_rearms_and_counts_without_application_service() {
    static REGION: StartupRegion<{ 16 * 1024 * 1024 }> = StartupRegion::new();
    let memory = REGION.claim().unwrap();
    let mut worker = native::prepare(&memory, crate::platform::native_init_for_tests()).unwrap();
    assert!(worker.control.heap.calibrated.load(Ordering::Relaxed));
    assert!(worker.control.core().is_none());

    let setup = TransportSetup::handoff_on(&memory, &NATIVE, NullHandoff).unwrap();
    let subscriber = Subscriber::<u32>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .build()
        .unwrap();
    // Reserve every permanent object before setup seals the shared memory.
    // After setup, only these exclusive uninitialized slots are written; no
    // runtime placement/allocation or shared-to-mutable conversion is needed.
    let observer_slot = memory
        .place(core::mem::MaybeUninit::<ObservedRoute>::uninit())
        .unwrap();
    let rx_slot = memory
        .place(core::mem::MaybeUninit::<[&'static dyn InboundDispatch; 1]>::uninit())
        .unwrap();
    let core_slot = memory
        .place(core::mem::MaybeUninit::<RuntimeCore>::uninit())
        .unwrap();
    let config = MonitorConfig::new(5_000_000, 0).unwrap();
    let armed = memory
        .place(ArmedDeadline {
            monitor: CoherentDeadline::try_new(config, 0).unwrap(),
            report: DeadlineTimingReport::pending(None),
        })
        .unwrap();
    let runtime = setup.enter_runtime().unwrap();
    let id = subscriber.activate(&runtime).unwrap().route_id();
    let inner = *runtime.core.rx.first().unwrap();
    assert_eq!(inner.id(), id);
    let observed: &'static ObservedRoute = observer_slot.write(ObservedRoute {
        inner,
        credits: AtomicU32::new(0),
        wrong_thread: AtomicBool::new(false),
        first_ns: AtomicU64::new(0),
        second_ns: AtomicU64::new(0),
    });
    let rx: &'static [&'static dyn InboundDispatch] =
        rx_slot.write([observed as &'static dyn InboundDispatch]);
    let origin = NATIVE.now().0;
    armed.monitor.arm(origin);
    // Test-private permanent construction: the public deadline setup path still
    // refuses absent qualification. No ValidatedJ or ACCEPTED_TIMING is changed.
    inner.common().monitor.publish(armed).unwrap();
    let core: &'static RuntimeCore = core_slot.write(RuntimeCore {
        activation_sample_ns: Some(origin),
        id: runtime.core.id,
        binding: runtime.core.binding,
        shared: runtime.core.shared,
        tx: runtime.core.tx,
        rx,
        waivers: runtime.core.waivers,
        reports: runtime.core.reports,
    });
    let runtime = TransportRuntime { core };
    assert_eq!(runtime.deadline_report(id).unwrap().missed_gaps, 0);
    assert!(!native_worker_heap_window_active());

    worker.activate(DeadlineServiceEntry::new(core)).unwrap();
    wait_for_credit(observed, 1);
    let first = runtime.deadline_report(id).unwrap();
    assert_eq!((first.origin_ns, first.missed_gaps), (origin, 1));
    assert_eq!(runtime.counters(id).deadline_missed, 1);
    // The first gap is already counted. This one ingress rearm cannot itself
    // supply another credit; only the worker's later service can do so.
    let arrival = NATIVE.now();
    RuntimePort { core }
        .arrived(InboundRoute(0), arrival)
        .unwrap();
    wait_for_credit(observed, 2);
    let second = runtime.deadline_report(id).unwrap();
    assert_eq!((second.origin_ns, second.missed_gaps), (arrival.0, 2));
    assert_eq!(runtime.counters(id).deadline_missed, 2);
    assert!(!first.missing_sample && !second.missing_sample);
    assert!(!first.count_exhausted && !second.count_exhausted);
    assert!(!observed.wrong_thread.load(Ordering::Relaxed));
    assert!(observed.first_ns.load(Ordering::Relaxed) >= origin);
    assert!(observed.second_ns.load(Ordering::Relaxed) >= arrival.0);

    // Initialization-rollback semantics after activation: cancel service and
    // retain the pthread. This does not join, exit or reclaim runtime resources.
    worker.cancel().unwrap();
    let limit = NATIVE.now().saturating_add(5_000_000_000);
    while worker.control.heap.finished.load(Ordering::Acquire) == 0 {
        assert!(
            NATIVE.now() < limit,
            "worker did not finish its observation window"
        );
        NATIVE.wait(&worker.control.heap.finished, 0, Some(limit));
    }
    assert!(worker.join.is_none());
    assert_eq!(
        worker.control.command.load(Ordering::Acquire),
        RETAIN_FOREVER
    );
    assert!(worker.control.heap.valid.load(Ordering::Relaxed));
    let allocs = worker.control.heap.allocs.load(Ordering::Relaxed);
    let frees = worker.control.heap.frees.load(Ordering::Relaxed);
    assert_eq!((allocs, frees), (0, 0));
    std::println!("actual worker: 2 service credits, rearm preserved, Rust allocs={allocs}, frees={frees}; initialization calibration=1 alloc/1 free; no J claim");
}

// ---- The readiness wait ----

/// The readiness tests' backend: the native clock, waits and wakes, except
/// that every guarded read fails while `fail` is set. Reads are counted.
struct Readiness {
    fail: AtomicBool,
    reads: AtomicU32,
}

impl Platform for Readiness {
    fn now(&self) -> Monotonic {
        NATIVE.now()
    }
    fn try_now(&self) -> Result<Monotonic, crate::platform::ClockError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(crate::platform::ClockError::Os { code: -1 });
        }
        NATIVE.try_now()
    }
    fn unix_time_ms(&self) -> Option<u64> {
        NATIVE.unix_time_ms()
    }
    fn wait(
        &self,
        word: &AtomicU32,
        expected: u32,
        deadline: Option<Monotonic>,
    ) -> crate::platform::WaitResult {
        NATIVE.wait(word, expected, deadline)
    }
    fn wake_one(&self, word: &AtomicU32) {
        NATIVE.wake_one(word);
    }
    fn wake_all(&self, word: &AtomicU32) {
        NATIVE.wake_all(word);
    }
}

/// A created, unactivated worker whose thread is a stand-in for the real
/// worker's: a joinable thread that, as the worker's park loop does, returns
/// once the command word is `CANCEL_INITIALIZATION`, and that reports itself
/// ready after `ready_after` (if it has not been cancelled by then). No stack
/// is locked and no native worker entry runs.
fn stand_in(
    memory: &crate::memory::StartupMemory,
    platform: &'static dyn Platform,
    ready_after: core::time::Duration,
) -> PthreadWorker {
    use std::os::unix::thread::JoinHandleExt;
    let control: &'static Control = memory.place(Control::new(platform)).unwrap();
    let started = std::time::Instant::now();
    let thread = std::thread::spawn(move || loop {
        let command = control.command.load(Ordering::Acquire);
        if command == CANCEL_INITIALIZATION {
            return;
        }
        if started.elapsed() >= ready_after && !control.ready.swap(true, Ordering::AcqRel) {
            control.platform.wake_all(&control.command);
        }
        NATIVE.wait(
            &control.command,
            command,
            Some(NATIVE.now().saturating_add(1_000_000)),
        );
    });
    let raw = thread.into_pthread_t();
    #[cfg(target_os = "macos")]
    let join = Join::Darwin(core::ptr::with_exposed_provenance_mut(raw));
    #[cfg(target_os = "linux")]
    let join = Join::Glibc(raw);
    PthreadWorker {
        control,
        join: Some(join),
        observation: PthreadObservation {
            implementation: WorkerImplementation::PthreadV1,
            clock: ClockImplementation::LinuxMonotonic,
            stack_bytes: 0,
            scheduler_policy: 0,
            scheduler_priority: 0,
        },
        activated: false,
        committed: false,
    }
}

#[test]
fn a_failed_read_refuses_readiness_and_the_worker_is_cancelled_and_joined() {
    static P: Readiness = Readiness {
        fail: AtomicBool::new(true),
        reads: AtomicU32::new(0),
    };
    static REGION: StartupRegion<65536> = StartupRegion::new();
    let memory = REGION.claim().unwrap();
    // Not ready for 2 s: a readiness wait that kept going on a failed read
    // would end only then, ready, and so give `Ok`.
    let mut worker = stand_in(&memory, &P, core::time::Duration::from_secs(2));
    let guard = MonotonicGuard::new();
    assert_eq!(
        native::ready_or_refused(&mut worker, &P, &guard),
        Err(crate::transport::error::StartupError::ClockUnavailable {
            operation: native::READINESS_READ,
            failure: Some(crate::platform::ClockFailure::Read(
                crate::platform::ClockError::Os { code: -1 }
            )),
        })
    );
    // One read, which failed; the worker was cancelled and its thread joined
    // (the join returned 0) before it reported ready.
    assert_eq!(P.reads.load(Ordering::SeqCst), 1);
    assert!(worker.join.is_none());
    assert_eq!(
        worker.control.command.load(Ordering::Acquire),
        CANCEL_INITIALIZATION
    );
    assert_eq!(worker.control.cleanup_error.load(Ordering::Acquire), 0);
    assert!(!worker.control.ready.load(Ordering::Acquire));
}

#[test]
fn with_a_clock_that_reads_the_readiness_wait_ends_when_the_worker_is_ready() {
    static P: Readiness = Readiness {
        fail: AtomicBool::new(false),
        reads: AtomicU32::new(0),
    };
    static REGION: StartupRegion<65536> = StartupRegion::new();
    let memory = REGION.claim().unwrap();
    let mut worker = stand_in(&memory, &P, core::time::Duration::from_millis(50));
    let guard = MonotonicGuard::new();
    assert_eq!(native::ready_or_refused(&mut worker, &P, &guard), Ok(()));
    assert!(worker.control.ready.load(Ordering::Acquire));
    assert!(
        P.reads.load(Ordering::SeqCst) >= 1,
        "it waited on a reading"
    );
    assert_eq!(worker.control.command.load(Ordering::Acquire), PARKED);
    // Initialization rollback joins the stand-in, as for a real worker.
    worker.cancel().unwrap();
    assert!(worker.join.is_none());
}
