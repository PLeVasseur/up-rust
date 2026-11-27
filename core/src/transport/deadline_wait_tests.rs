//! The runtime wait (`deadline_service::wait`, behind `TransportRuntime::wait`
//! and `TransportRuntime::wait_checked`) and the deadline worker
//! (`DeadlineServiceEntry::run`) on the element's wait helper, with the
//! transport's clock guard, and their handling of a `WaitRequest::ClockFailed`
//! plan (DESIGN.md 3.c and 3.e).
//!
//! Every test drives the fault-injected backend through [`Recorder`], which
//! serves the clock and the scripted waits from a `FaultPlatform` and records
//! what the loops did: each wait's kind (timed or untimed), its deadline, and
//! how many clock reads and cycles came before it. The fixture's transport has
//! no route, so the runtime wait's inner deadline is the caller's deadline and
//! the worker plans `Until(u64::MAX)` while its reads succeed;
//! `a_due_route_starts_the_next_cycle_without_a_wait` adds one route. Each
//! test uses its own statics, because tests run in parallel.
//!
//! The worker tests run the worker on the test thread: the recorder cancels
//! the deadline service at the first guarded read of the cycle after a chosen
//! wait, so `run` returns at the end of that cycle's pass. Only
//! `a_worker_that_saw_a_failed_read_blocks_in_one_untimed_native_wait` and
//! `a_worker_whose_clock_never_reads_blocks_in_one_untimed_native_wait` run it
//! on a thread, over the native backend's untimed wait.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]

extern crate std;

use super::{
    PublishedLifetimePolicy, RuntimeCore, TransportRuntime, TransportSetup, TransportShared,
};
use crate::communication::{two_mode::Subscriber, LocalUriProvider};
use crate::memory::{StartupMemory, StartupRegion};
use crate::platform::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicU8, Ordering};
use crate::platform::fault::{FaultPlatform, WaitStep, UNTIL_CLEARED};
use crate::platform::{
    ClockError, ClockFailure, Monotonic, MonotonicGuard, Platform, WaitResult, NATIVE,
};
use crate::signal::{Signal, SignalWait};
use crate::transport::deadline_monitor::WaitRequest;
use crate::transport::inbound::{InboundDispatch, RxCommon};
use crate::transport::report::{Counters, RouteId, RouteReport};
use crate::transport::tests::{NullHandoff, TestUri, TestWire};
use crate::transport::DeadlineServiceEntry;
use crate::transport::{BindingRoute, InboundFrame, ReceiveError};
use core::time::Duration;
use std::sync::OnceLock;

// The deadline service's pass and planning on a failed route read, over the
// same recorder.
#[path = "deadline_pass_tests.rs"]
mod pass;

const START_NS: u64 = 1_000;
const WALL_MS: u64 = 1_700_000_000_000;
/// The runtime wait's timeout: its deadline is `START_NS + 4_000`.
const TIMEOUT: Duration = Duration::from_nanos(4_000);
const DEADLINE_NS: u64 = 5_000;
const READ_FAILED: ClockFailure = ClockFailure::Read(ClockError::Os { code: -1 });
const REGION: usize = 65_536;
const RECORDED: usize = 16;
const TIMED: u8 = 1;
const UNTIMED: u8 = 2;
/// How far the recorder's `step_reads` steps the clock back.
const STEP_NS: u64 = 500;
/// A backstop on the native untimed wait of the threaded test, so that no wait
/// is unbounded; a wait that ends by it shows as a second untimed wait.
const BACKSTOP_NS: u64 = 5_000_000_000;

/// A `FaultPlatform` that records what the element's loops do with it.
struct Recorder {
    clock: FaultPlatform,
    /// The transport whose deadline service `cancel_after_wait` cancels.
    shared: OnceLock<&'static TransportShared>,
    /// Calls of `try_now` so far.
    reads: AtomicU32,
    /// Bit `i` set: `try_now` call `i + 1` fails with `Os { code: -1 }`.
    fail_reads: AtomicU64,
    /// Bit `i` set: before `try_now` call `i + 1`, the clock steps back by `STEP_NS`.
    step_reads: AtomicU64,
    /// `k` > 0: the first guarded read of a cycle after the `k`-th wait
    /// cancels the deadline service. After each wait the helper takes one
    /// guarded read; any later read before the next wait is a cycle's.
    cancel_after_wait: AtomicU32,
    cancelled: AtomicBool,
    /// Calls of `now` so far.
    now_calls: AtomicU32,
    waits: AtomicU32,
    kinds: [AtomicU8; RECORDED],
    /// The deadline each timed wait was given (0 for an untimed wait).
    deadlines: [AtomicU64; RECORDED],
    /// The guarded reads made before each wait.
    reads_at_wait: [AtomicU32; RECORDED],
    /// Untimed waits go to the native backend, bounded by `BACKSTOP_NS`.
    native_untimed: bool,
    untimed_entered: AtomicU32,
}

impl Recorder {
    const fn on(clock: FaultPlatform, native_untimed: bool) -> Self {
        Self {
            clock,
            shared: OnceLock::new(),
            reads: AtomicU32::new(0),
            fail_reads: AtomicU64::new(0),
            step_reads: AtomicU64::new(0),
            cancel_after_wait: AtomicU32::new(0),
            cancelled: AtomicBool::new(false),
            now_calls: AtomicU32::new(0),
            waits: AtomicU32::new(0),
            kinds: [const { AtomicU8::new(0) }; RECORDED],
            deadlines: [const { AtomicU64::new(0) }; RECORDED],
            reads_at_wait: [const { AtomicU32::new(0) }; RECORDED],
            native_untimed,
            untimed_entered: AtomicU32::new(0),
        }
    }

    const fn new() -> Self {
        Self::on(FaultPlatform::new(START_NS, WALL_MS), false)
    }

    fn script(&self, steps: &[WaitStep]) {
        assert!(self.clock.script_waits(steps));
    }

    fn waits(&self) -> u32 {
        self.waits.load(Ordering::SeqCst)
    }

    /// The kinds of the waits so far, `TIMED` or `UNTIMED`, in order.
    fn kinds(&self) -> std::vec::Vec<u8> {
        self.kinds
            .iter()
            .take(self.waits() as usize)
            .map(|kind| kind.load(Ordering::SeqCst))
            .collect()
    }

    /// The deadline of wait `i` (0-based), `None` for an untimed wait.
    fn deadline(&self, i: usize) -> Option<u64> {
        (self.kinds.get(i).unwrap().load(Ordering::SeqCst) == TIMED)
            .then(|| self.deadlines.get(i).unwrap().load(Ordering::SeqCst))
    }

    /// Whether a cycle came between wait `i` and wait `i + 1` (0-based): a
    /// guarded read beyond the one the helper takes after wait `i`.
    fn cycle_between(&self, i: usize) -> bool {
        let at = |n: usize| self.reads_at_wait.get(n).unwrap().load(Ordering::SeqCst);
        at(i + 1) > at(i) + 1
    }

    /// No scripted step left and no unscripted untimed wait.
    fn assert_script_spent(&self) {
        assert_eq!(self.clock.steps_left(), 0, "scripted steps left");
        assert_eq!(self.clock.unscripted(), 0, "unscripted untimed waits");
    }
}

impl Platform for Recorder {
    fn now(&self) -> Monotonic {
        self.now_calls.fetch_add(1, Ordering::SeqCst);
        self.clock.now()
    }

    fn try_now(&self) -> Result<Monotonic, ClockError> {
        let index = self.reads.fetch_add(1, Ordering::SeqCst);
        let after = self.cancel_after_wait.load(Ordering::SeqCst);
        let waits = self.waits();
        if after != 0 && waits >= after {
            // Read `index` (0-based) is the helper's when it is the first
            // after the latest wait; a later one is a cycle's.
            let latest = self
                .reads_at_wait
                .get(waits as usize - 1)
                .map_or(0, |at| at.load(Ordering::SeqCst));
            if index > latest && !self.cancelled.swap(true, Ordering::SeqCst) {
                if let Some(shared) = self.shared.get() {
                    shared.cancel_deadline_service();
                }
            }
        }
        let bit = 1_u64.checked_shl(index).unwrap_or(0);
        if self.step_reads.load(Ordering::SeqCst) & bit != 0 {
            self.clock.step_back(STEP_NS);
        }
        if self.fail_reads.load(Ordering::SeqCst) & bit != 0 {
            return Err(ClockError::Os { code: -1 });
        }
        self.clock.try_now()
    }

    fn unix_time_ms(&self) -> Option<u64> {
        self.clock.unix_time_ms()
    }

    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        let index = self.waits.fetch_add(1, Ordering::SeqCst) as usize;
        if let (Some(kind), Some(at), Some(due)) = (
            self.kinds.get(index),
            self.reads_at_wait.get(index),
            self.deadlines.get(index),
        ) {
            kind.store(
                if deadline.is_some() { TIMED } else { UNTIMED },
                Ordering::SeqCst,
            );
            due.store(deadline.map_or(0, |d| d.0), Ordering::SeqCst);
            at.store(self.reads.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        if deadline.is_none() && self.native_untimed {
            self.untimed_entered.fetch_add(1, Ordering::SeqCst);
            NATIVE.wake_all(&self.untimed_entered);
            return NATIVE.wait(
                word,
                expected,
                Some(NATIVE.now().saturating_add(BACKSTOP_NS)),
            );
        }
        self.clock.wait(word, expected, deadline)
    }

    fn wake_one(&self, word: &AtomicU32) {
        if self.native_untimed {
            NATIVE.wake_one(word);
        }
    }

    fn wake_all(&self, word: &AtomicU32) {
        if self.native_untimed {
            NATIVE.wake_all(word);
        }
    }

    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        self.clock.monotonic_guard()
    }
}

/// A transport with no route whose platform is `recorder`, in runtime form.
/// The handoff setup supplies the binding; the fixture's own `TransportShared`
/// is built as `TransportSetup::assemble` builds one, on the recorder.
struct Fixture {
    _memory: StartupMemory,
    _setup: TransportSetup,
    core: &'static RuntimeCore,
}

fn fixture(recorder: &'static Recorder, region: &'static StartupRegion<REGION>) -> Fixture {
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
    let core: &'static RuntimeCore = memory
        .place(RuntimeCore {
            activation_sample_ns: None,
            id: 1,
            binding: "SL-06a wait fixture",
            shared,
            tx: &[],
            rx: &[],
            waivers: &[],
            reports: &[],
        })
        .unwrap();
    Fixture {
        _memory: memory,
        _setup: setup,
        core,
    }
}

// ---- The transport's clock guard ----

#[test]
fn a_transport_reads_through_the_platforms_guard_else_its_own() {
    static GUARD: MonotonicGuard = MonotonicGuard::new();
    static SHARED: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS).with_shared_guard(&GUARD);
    static PLAIN: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static REGION_A: StartupRegion<REGION> = StartupRegion::new();
    static REGION_B: StartupRegion<REGION> = StartupRegion::new();
    let memory = REGION_A.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &SHARED, NullHandoff).unwrap();
    assert!(core::ptr::eq(setup.shared().clock_guard(), &GUARD));
    let memory = REGION_B.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &PLAIN, NullHandoff).unwrap();
    let shared = setup.shared();
    assert!(core::ptr::eq(shared.clock_guard(), &shared.own_guard));
}

#[test]
fn the_runtime_wait_uses_the_platforms_shared_guard() {
    static GUARD: MonotonicGuard = MonotonicGuard::new();
    static AHEAD: FaultPlatform = FaultPlatform::new(2_000, WALL_MS);
    static R: Recorder = Recorder::on(
        FaultPlatform::new(START_NS, WALL_MS).with_shared_guard(&GUARD),
        false,
    );
    static M: StartupRegion<REGION> = StartupRegion::new();
    // Another reader of the shared guard has held 2_000.
    assert_eq!(GUARD.read(&AHEAD), Ok(Monotonic(2_000)));
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Err(ClockFailure::SteppedBack {
            held: Monotonic(2_000),
            read: Monotonic(START_NS),
        })
    );
    assert_eq!(R.waits(), 0);
}

// ---- The runtime wait: failed reads ----

#[test]
fn a_failed_start_read_ends_the_wait_at_once() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    R.fail_reads.store(0b11, Ordering::SeqCst);
    assert_eq!(
        runtime.wait(runtime.wait_token(), TIMEOUT),
        SignalWait::TimedOut
    );
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Err(READ_FAILED)
    );
    // At once: one read each, no service pass (its completion read would be a
    // second read of each wait), no wait.
    assert_eq!(R.reads.load(Ordering::SeqCst), 2);
    assert_eq!(R.now_calls.load(Ordering::SeqCst), 0);
    assert_eq!(R.waits(), 0);
}

#[test]
fn a_notification_takes_precedence_over_a_failed_start_read() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    let token = runtime.wait_token();
    f.core.notify();
    R.fail_reads.store(u64::MAX, Ordering::SeqCst);
    assert_eq!(runtime.wait(token, TIMEOUT), SignalWait::Notified);
    assert_eq!(
        runtime.wait_checked(token, TIMEOUT),
        Ok(SignalWait::Notified)
    );
    assert_eq!(R.waits(), 0);
}

#[test]
fn a_failed_recheck_read_ends_the_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    // Reads: 1 start, 2 the pass's completion read (fails, which decides
    // nothing), 3 recheck (fails); 4 start, 5 the pass's (fails), 6 recheck
    // (fails). A wait that skipped its pass would read its recheck at 2 and
    // end there, and the second wait's start read, 3, would fail: three reads
    // in all, which the two counts below reject.
    R.fail_reads.store(0b11_0110, Ordering::SeqCst);
    assert_eq!(
        runtime.wait(runtime.wait_token(), TIMEOUT),
        SignalWait::TimedOut
    );
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Err(READ_FAILED)
    );
    assert_eq!(R.reads.load(Ordering::SeqCst), 6);
    assert!(
        R.reads.load(Ordering::SeqCst) > 2 * 2,
        "more than two guarded reads per wait: each wait's pass took its completion read"
    );
    assert_eq!(R.waits(), 0);
}

#[test]
fn a_stepped_back_recheck_read_is_its_cause() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    // The start read holds 1_000 in the transport's own guard (read 2, the
    // pass's completion read, reads it again); the recheck, read 3, reads 500.
    R.step_reads.store(0b100, Ordering::SeqCst);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Err(ClockFailure::SteppedBack {
            held: Monotonic(START_NS),
            read: Monotonic(START_NS - STEP_NS),
        })
    );
    assert_eq!(R.waits(), 0);
}

#[test]
fn a_failed_read_after_a_backend_return_ends_the_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    R.script(&[WaitStep::FailClock]);
    assert_eq!(
        runtime.wait(runtime.wait_token(), TIMEOUT),
        SignalWait::TimedOut
    );
    assert_eq!(R.waits(), 1);
    R.assert_script_spent();
    R.script(&[WaitStep::FailClock]);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Err(READ_FAILED)
    );
    assert_eq!(R.waits(), 2);
    R.assert_script_spent();
    // Neither wait ended by time: the clock never reached the deadline.
    assert_eq!(R.clock.now(), Monotonic(START_NS));
}

#[test]
fn a_notification_racing_a_failed_read_after_a_return_is_notified() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    // Reads: 1 start, 2 the pass's completion read, 3 recheck, 4 planning's
    // final read, 5 after the return (fails), 6 the pass after the
    // notification; then 7 to 12, of which 11 fails.
    R.fail_reads.store(0b100_0001_0000, Ordering::SeqCst);
    R.script(&[WaitStep::Notify]);
    assert_eq!(
        runtime.wait(runtime.wait_token(), TIMEOUT),
        SignalWait::Notified
    );
    R.script(&[WaitStep::Notify]);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Ok(SignalWait::Notified)
    );
    assert_eq!(R.waits(), 2);
    R.assert_script_spent();
}

#[test]
fn a_token_from_another_signal_reads_nothing() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    let other = Signal::new();
    assert_eq!(
        runtime.wait_checked(other.token(), TIMEOUT),
        Ok(SignalWait::WrongSignal)
    );
    assert_eq!(
        runtime.wait(other.token(), TIMEOUT),
        SignalWait::WrongSignal
    );
    assert_eq!(R.reads.load(Ordering::SeqCst), 0);
    assert_eq!(R.waits(), 0);
}

// ---- The runtime wait: early and late returns are rechecked ----

#[test]
fn the_runtime_wait_waits_again_after_a_spurious_return_with_time_left() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    // Then an unscripted timed wait: the clock goes to the deadline.
    R.script(&[WaitStep::Spurious]);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Ok(SignalWait::TimedOut)
    );
    assert_eq!(R.waits(), 2);
    assert_eq!(R.kinds(), [TIMED, TIMED]);
    assert!(
        !R.cycle_between(0),
        "the helper waited again, without a pass"
    );
    assert_eq!(R.clock.now(), Monotonic(DEADLINE_NS));
    R.assert_script_spent();
}

#[test]
fn the_runtime_wait_waits_again_after_an_interrupted_return_with_time_left() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    R.script(&[WaitStep::Interrupted { elapsed_ns: 1_000 }]);
    assert_eq!(
        runtime.wait(runtime.wait_token(), TIMEOUT),
        SignalWait::TimedOut
    );
    assert_eq!(R.waits(), 2);
    assert_eq!(R.clock.now(), Monotonic(DEADLINE_NS));
    R.assert_script_spent();
}

#[test]
fn a_late_return_ends_the_runtime_wait_after_exactly_one_backend_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    // `Returned` past the deadline: before this slice the inner wait called
    // the backend again; now its own read ends it.
    R.script(&[WaitStep::Late { overshoot_ns: 10 }]);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Ok(SignalWait::TimedOut)
    );
    assert_eq!(R.waits(), 1);
    assert_eq!(R.clock.now(), Monotonic(DEADLINE_NS + 10));
    R.assert_script_spent();
}

#[test]
fn an_early_backend_timed_out_does_not_end_the_runtime_wait_before_its_deadline() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    R.script(&[WaitStep::EarlyTimedOut]);
    assert_eq!(
        runtime.wait(runtime.wait_token(), TIMEOUT),
        SignalWait::TimedOut
    );
    assert_eq!(R.waits(), 2);
    assert_eq!(R.clock.now(), Monotonic(DEADLINE_NS));
    R.assert_script_spent();
}

#[test]
fn a_notification_during_the_runtime_wait_is_notified() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    R.script(&[WaitStep::Notify]);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Ok(SignalWait::Notified)
    );
    assert_eq!(R.waits(), 1);
    R.assert_script_spent();
}

#[test]
fn the_runtime_wait_runs_a_pass_after_an_inner_notification_before_it_returns() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let runtime = TransportRuntime { core: f.core };
    R.script(&[WaitStep::Notify]);
    assert_eq!(
        runtime.wait_checked(runtime.wait_token(), TIMEOUT),
        Ok(SignalWait::Notified)
    );
    assert_eq!(R.waits(), 1);
    // After the inner wait the helper takes one guarded read; a service pass
    // of the fixture, which has no route, takes one too, its completion read.
    // So the second guarded read after the wait is the pass that follows the
    // notification.
    let at_wait = R.reads_at_wait.first().unwrap().load(Ordering::SeqCst);
    assert_eq!(R.reads.load(Ordering::SeqCst), at_wait + 2);
    R.assert_script_spent();
}

#[test]
fn the_runtime_wait_ends_on_a_clock_failed_plan() {
    use crate::transport::deadline_service::wait_on_plan;
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    let shared = f.core.shared;
    let signal = shared.signal();
    let guard = shared.clock_guard();
    let token = signal.token();
    let stepped = ClockFailure::SteppedBack {
        held: Monotonic(2_000),
        read: Monotonic(START_NS),
    };
    // The plan's own cause, as it is: no wait, no read, no pass.
    for cause in [READ_FAILED, stepped] {
        assert_eq!(
            wait_on_plan(
                f.core,
                Some(0),
                signal,
                guard,
                token,
                WaitRequest::ClockFailed { cause }
            ),
            Some(Err(cause))
        );
    }
    // A notification seen then still takes precedence.
    f.core.notify();
    assert_eq!(
        wait_on_plan(
            f.core,
            Some(0),
            signal,
            guard,
            token,
            WaitRequest::ClockFailed { cause: stepped }
        ),
        Some(Ok(SignalWait::Notified))
    );
    assert_eq!(R.waits(), 0);
    assert_eq!(R.reads.load(Ordering::SeqCst), 0);
    assert_eq!(R.now_calls.load(Ordering::SeqCst), 0);
}

// ---- The worker ----

/// Runs the worker on this thread over `steps`; the cycle after wait
/// `cancel_after` cancels the deadline service, so `run` returns.
fn run_worker(
    recorder: &'static Recorder,
    core: &'static RuntimeCore,
    steps: &[WaitStep],
    cancel_after: u32,
) {
    recorder.script(steps);
    recorder
        .cancel_after_wait
        .store(cancel_after, Ordering::SeqCst);
    DeadlineServiceEntry::new(core).run();
    assert_eq!(recorder.waits(), cancel_after);
    assert!(core.shared.deadline_cancelled.load(Ordering::SeqCst));
    recorder.assert_script_spent();
}

#[test]
fn the_worker_waits_on_its_plan_while_every_read_succeeds() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    run_worker(&R, f.core, &[WaitStep::Notify, WaitStep::Notify], 2);
    assert_eq!(R.kinds(), [TIMED, TIMED]);
    assert!(R.cycle_between(0));
}

#[test]
fn the_worker_rechecks_spurious_interrupted_and_early_returns_within_one_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    run_worker(
        &R,
        f.core,
        &[
            WaitStep::Spurious,
            WaitStep::Interrupted { elapsed_ns: 1_000 },
            WaitStep::EarlyTimedOut,
            WaitStep::Notify,
        ],
        4,
    );
    assert_eq!(R.kinds(), [TIMED, TIMED, TIMED, TIMED]);
    // The helper waited again after each early return, with no cycle between.
    assert!(!R.cycle_between(0) && !R.cycle_between(1) && !R.cycle_between(2));
}

#[test]
fn a_late_return_ends_the_workers_wait_after_exactly_one_backend_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // The plan's deadline is u64::MAX; the late return reaches it. Before this
    // slice the wait called the backend again; now the next cycle runs (and
    // cancels).
    run_worker(&R, f.core, &[WaitStep::Late { overshoot_ns: 0 }], 1);
    assert_eq!(R.kinds(), [TIMED]);
}

#[test]
fn a_transient_failure_chooses_an_untimed_wait_then_ordinary_cycles_resume() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // Wait 1: the read after the return fails (ClockFailed); the cycle after
    // it reads well, yet the kept failure chooses the untimed wait 2. Its
    // successful untimed return (Returned, read good) ends it, and the cycle
    // after is ordinary: wait 3 is the planned timed wait.
    run_worker(
        &R,
        f.core,
        &[WaitStep::FailClock, WaitStep::Spurious, WaitStep::Notify],
        3,
    );
    assert_eq!(R.kinds(), [TIMED, UNTIMED, TIMED]);
    assert!(R.cycle_between(0) && R.cycle_between(1));
}

#[test]
fn an_untimed_backend_timed_out_is_not_a_passed_deadline_for_the_worker() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // Wait 2 is untimed and the backend returns TimedOut with the read after
    // it succeeding: the worker runs the next cycle, which plans as usual.
    run_worker(
        &R,
        f.core,
        &[
            WaitStep::FailClock,
            WaitStep::EarlyTimedOut,
            WaitStep::Notify,
        ],
        3,
    );
    assert_eq!(R.kinds(), [TIMED, UNTIMED, TIMED]);
    assert!(R.cycle_between(1));
    assert_eq!(R.clock.now(), Monotonic(START_NS), "no time passed");
}

#[test]
fn a_racing_notification_ends_the_untimed_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    run_worker(
        &R,
        f.core,
        &[WaitStep::FailClock, WaitStep::Notify, WaitStep::Notify],
        3,
    );
    assert_eq!(R.kinds(), [TIMED, UNTIMED, TIMED]);
}

#[test]
fn a_failure_reported_with_a_notification_is_kept() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // The worker's first read is cycle 1's pass's completion read, its second
    // the cycle's planning read, its third the plan's final read; its fourth
    // is the helper's, after wait 1's return: it fails, with the epoch moved
    // (Notified with Unknown).
    R.fail_reads.store(0b1000, Ordering::SeqCst);
    run_worker(
        &R,
        f.core,
        &[WaitStep::Notify, WaitStep::Notify, WaitStep::Notify],
        3,
    );
    assert_eq!(R.kinds(), [TIMED, UNTIMED, TIMED]);
}

#[test]
fn a_new_failure_inside_the_untimed_wait_is_kept_the_same_way() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // Wait 2 (untimed) returns with the read after it failing (Returned with
    // Unknown): wait 3 is untimed too; its good notified return lets the next
    // cycle plan the timed wait 4.
    run_worker(
        &R,
        f.core,
        &[
            WaitStep::FailClock,
            WaitStep::FailClock,
            WaitStep::Notify,
            WaitStep::Notify,
        ],
        4,
    );
    assert_eq!(R.kinds(), [TIMED, UNTIMED, UNTIMED, TIMED]);
}

#[test]
fn a_stepped_back_read_in_the_workers_wait_is_kept() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // Wait 1's spurious return reads 1_000 into the transport's own guard and
    // waits again; wait 2 steps the clock back to 500: ClockFailed(SteppedBack).
    // The mark is never lowered, so reads fail until the clock reaches it
    // again. The failure carries the reading 500, so wait 3 is the timed
    // retry until 500 plus the retry interval (before the retry was added, it
    // was untimed). It returns with the clock moved to 1_100; its read
    // succeeds and is before the retry time, so the helper waits again (wait
    // 4), whose notification ends it, and the next cycle is ordinary.
    run_worker(
        &R,
        f.core,
        &[
            WaitStep::Spurious,
            WaitStep::StepBack { ns: STEP_NS },
            WaitStep::Interrupted { elapsed_ns: 600 },
            WaitStep::Notify,
        ],
        4,
    );
    assert_eq!(R.kinds(), [TIMED, TIMED, TIMED, TIMED]);
    assert!(!R.cycle_between(0) && R.cycle_between(1));
    assert_eq!(
        R.deadline(2),
        Some(START_NS - STEP_NS + WaitRequest::CLOCK_FAILED_RETRY_NS)
    );
    assert!(!R.cycle_between(2));
}

#[test]
fn after_a_stepped_back_read_in_the_workers_wait_the_next_cycle_is_ordinary() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // As in the test above, up to wait 4: wait 2 steps the clock back to 500,
    // the kept failure plans the timed retry (wait 3), the clock reaches
    // 1_100 and the helper waits again (wait 4), which a notification ends.
    // The cycle after it reads 1_100 and plans as before the step back:
    // wait 5 is its timed wait until u64::MAX, and its notification ends the
    // run at the next cycle.
    run_worker(
        &R,
        f.core,
        &[
            WaitStep::Spurious,
            WaitStep::StepBack { ns: STEP_NS },
            WaitStep::Interrupted { elapsed_ns: 600 },
            WaitStep::Notify,
            WaitStep::Notify,
        ],
        5,
    );
    assert_eq!(R.kinds(), [TIMED, TIMED, TIMED, TIMED, TIMED]);
    assert_eq!(
        R.deadline(2),
        Some(START_NS - STEP_NS + WaitRequest::CLOCK_FAILED_RETRY_NS)
    );
    assert!(!R.cycle_between(2));
    assert!(R.cycle_between(3), "a cycle came after the retry's wait");
    assert_eq!(R.deadline(4), Some(u64::MAX));
    assert_eq!(R.clock.now(), Monotonic(START_NS - STEP_NS + 600));
}

/// A route whose call deadline is due at the first plan only: it forwards
/// everything else to a real route and counts the plans that asked it.
struct DueOnce {
    inner: &'static dyn InboundDispatch,
    plans: AtomicU32,
}

impl InboundDispatch for DueOnce {
    fn common(&self) -> &RxCommon {
        self.inner.common()
    }
    fn rpc_deadline(&self) -> Option<Monotonic> {
        (self.plans.fetch_add(1, Ordering::SeqCst) == 0).then_some(Monotonic(0))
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
}

#[test]
fn a_due_route_starts_the_next_cycle_without_a_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = M.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &R.clock, NullHandoff).unwrap();
    let _role = Subscriber::<u32>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .build()
        .unwrap();
    // The worker's transport is on the recorder, as in `fixture`; its one
    // route is the double over the subscriber's route. Everything is placed
    // before entering runtime seals the memory.
    let signal: &'static mut Signal = memory.place(Signal::new()).unwrap();
    let shared: &'static TransportShared = memory
        .place(TransportShared {
            platform: &R,
            platform_guard: R.monotonic_guard(),
            own_guard: MonotonicGuard::new(),
            signal: AtomicPtr::new(core::ptr::from_mut(signal)),
            binding: setup.binding(),
            lifetime_policy: PublishedLifetimePolicy::new(),
            deadline_signal: Signal::new(),
            deadline_cancelled: AtomicBool::new(false),
        })
        .unwrap();
    assert!(R.shared.set(shared).is_ok());
    let double_slot = memory
        .place(core::mem::MaybeUninit::<DueOnce>::uninit())
        .unwrap();
    let rx_slot = memory
        .place(core::mem::MaybeUninit::<[&'static dyn InboundDispatch; 1]>::uninit())
        .unwrap();
    let core_slot = memory
        .place(core::mem::MaybeUninit::<RuntimeCore>::uninit())
        .unwrap();
    let runtime = setup.enter_runtime().unwrap();
    let double: &'static DueOnce = double_slot.write(DueOnce {
        inner: *runtime.core.rx.first().unwrap(),
        plans: AtomicU32::new(0),
    });
    let rx: &'static [&'static dyn InboundDispatch] =
        rx_slot.write([double as &'static dyn InboundDispatch]);
    let core: &'static RuntimeCore = core_slot.write(RuntimeCore {
        activation_sample_ns: None,
        id: 1,
        binding: "due route fixture",
        shared,
        tx: &[],
        rx,
        waivers: &[],
        reports: &[],
    });
    // Cycle 1 plans ServiceNow (the call deadline 0 is due) and the next
    // cycle starts with no wait; cycle 2 plans Until(u64::MAX), wait 1. Its
    // notification ends it, and cycle 3 is cancelled.
    run_worker(&R, core, &[WaitStep::Notify], 1);
    assert_eq!(double.plans.load(Ordering::SeqCst), 2);
    assert_eq!(R.kinds(), [TIMED]);
    assert_eq!(R.deadline(0), Some(u64::MAX));
}

// ---- The worker: the cycle's planning read ----

#[test]
fn a_failed_planning_read_plans_an_untimed_wait() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // Read 2, cycle 1's planning read (after its pass's completion read),
    // fails: no reading, so wait 1 is untimed. Its notified return reads
    // well; cycle 2 plans the timed wait 2.
    R.fail_reads.store(0b10, Ordering::SeqCst);
    run_worker(&R, f.core, &[WaitStep::Notify, WaitStep::Notify], 2);
    assert_eq!(R.kinds(), [UNTIMED, TIMED]);
    assert_eq!(R.deadline(1), Some(u64::MAX));
    assert!(R.cycle_between(0));
}

#[test]
fn a_stepped_back_planning_read_plans_the_timed_retry_from_its_reading() {
    static R: Recorder = Recorder::new();
    static M: StartupRegion<REGION> = StartupRegion::new();
    let f = fixture(&R, &M);
    // Read 1, cycle 1's pass's completion read, holds 1_000 in the
    // transport's own guard; read 2 is the cycle's planning read, read 3 the
    // plan's final read and read 4 the helper's after wait 1's notified
    // return; read 5 is cycle 2's pass's. Before read 6, cycle 2's planning
    // read, the clock steps back to 500: the plan is ClockFailed from that
    // cause, so wait 2 lasts until 500 plus the retry interval, whatever the
    // cycle would have planned.
    R.step_reads.store(0b10_0000, Ordering::SeqCst);
    run_worker(&R, f.core, &[WaitStep::Notify, WaitStep::Notify], 2);
    assert_eq!(R.kinds(), [TIMED, TIMED]);
    assert_eq!(R.deadline(0), Some(u64::MAX));
    assert_eq!(
        R.deadline(1),
        Some(START_NS - STEP_NS + WaitRequest::CLOCK_FAILED_RETRY_NS)
    );
}

/// Waits, bounded by `within_ns` of the native clock, until `word` is nonzero.
fn native_wait_for_nonzero(word: &AtomicU32, within_ns: u64) -> bool {
    let end = NATIVE.now().saturating_add(within_ns);
    loop {
        if word.load(Ordering::SeqCst) != 0 {
            return true;
        }
        if NATIVE.now() >= end {
            return false;
        }
        let _ = NATIVE.wait(word, 0, Some(end));
    }
}

/// The worker on a thread, over a recorder whose monotonic read fails from
/// its fourth read on (the first three are cycle 1's, its pass's completion
/// read and its planning reads, which plan the timed wait 1) and whose untimed waits are the native backend's (Linux futex, macOS
/// `os_sync_wait_on_address`), bounded by `BACKSTOP_NS`. On this backend, with
/// no notification, its one untimed wait stays blocked: over a 100 ms window
/// no further backend wait begins. Ordering does not rest on a sleep: the test
/// waits until the recorder reports that the untimed wait began; the 100 ms
/// sleep only spans the observation window. A backend whose untimed wait
/// returns at once would make the worker cycle; this shows no-spin for the
/// native backend only. Every wait in the test is bounded.
#[test]
fn a_worker_that_saw_a_failed_read_blocks_in_one_untimed_native_wait() {
    static R: Recorder = Recorder::on(FaultPlatform::new(START_NS, WALL_MS), true);
    static M: StartupRegion<REGION> = StartupRegion::new();
    static DONE: AtomicU32 = AtomicU32::new(0);
    let f = fixture(&R, &M);
    let core = f.core;
    // Every read but cycle 1's three fails (the recorder's mask covers the
    // first 64 reads; this test makes far fewer).
    R.fail_reads.store(!0b111, Ordering::SeqCst);
    // Wait 1, timed, returns at once; the read after it fails.
    R.script(&[WaitStep::Spurious]);
    let worker = std::thread::spawn(move || {
        DeadlineServiceEntry::new(core).run();
        DONE.store(1, Ordering::SeqCst);
        NATIVE.wake_all(&DONE);
    });
    assert!(
        native_wait_for_nonzero(&R.untimed_entered, 10_000_000_000),
        "the untimed wait began"
    );
    assert_eq!(R.waits(), 2);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(R.waits(), 2, "no further backend wait over the window");
    assert_eq!(R.untimed_entered.load(Ordering::SeqCst), 1);
    assert_eq!(R.kinds(), [TIMED, UNTIMED]);
    assert_eq!(
        DONE.load(Ordering::SeqCst),
        0,
        "the worker is still waiting"
    );
    // The notification ends the untimed wait; the next cycle sees the
    // cancellation and the worker returns.
    core.shared.cancel_deadline_service();
    assert!(
        native_wait_for_nonzero(&DONE, 10_000_000_000),
        "the worker returned"
    );
    worker.join().unwrap();
    assert_eq!(R.waits(), 2);
    R.assert_script_spent();
}

/// The worker on a thread, over a recorder whose monotonic read always fails,
/// so that cycle 1's planning read gives `ClockFailed` with no reading, and
/// whose untimed waits are the native backend's, bounded by `BACKSTOP_NS`.
/// Its first wait is untimed, and with no notification it stays blocked: over
/// a 100 ms window no further backend wait begins (a spin would make
/// thousands). Ordering does not rest on a sleep, as in the test above; the
/// claim is for the native backend only. `cancel_deadline_service` notifies
/// the deadline signal, which ends the wait, and the worker returns. Every
/// wait in the test is bounded.
#[test]
fn a_worker_whose_clock_never_reads_blocks_in_one_untimed_native_wait() {
    static R: Recorder = Recorder::on(FaultPlatform::new(START_NS, WALL_MS), true);
    static M: StartupRegion<REGION> = StartupRegion::new();
    static DONE: AtomicU32 = AtomicU32::new(0);
    let f = fixture(&R, &M);
    let core = f.core;
    R.clock.fail_monotonic(UNTIL_CLEARED);
    let worker = std::thread::spawn(move || {
        DeadlineServiceEntry::new(core).run();
        DONE.store(1, Ordering::SeqCst);
        NATIVE.wake_all(&DONE);
    });
    assert!(
        native_wait_for_nonzero(&R.untimed_entered, 10_000_000_000),
        "the untimed wait began"
    );
    assert_eq!(R.waits(), 1);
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
        native_wait_for_nonzero(&DONE, 10_000_000_000),
        "the worker returned"
    );
    worker.join().unwrap();
    assert_eq!(R.waits(), 1);
    R.assert_script_spent();
}
