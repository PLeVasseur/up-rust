//! SDK-owned deadline execution. No application polling duty is introduced.
//! [impl->req~ssr-qos-deadline~3] [impl->req~ssr-atomic-windows~1]
//! Source only: PlatformInit must supply and qualify the prepared executor.

use super::deadline_monitor::WaitRequest;
use super::deadline_timing::{
    self as timing, ArmedDeadline, DeadlineConfiguration, DeadlineTimingReport, ServiceRoute,
    TimingGap,
};
use super::error::StartupError;
use super::inbound::InboundDispatch;
use super::metadata::CoherentDeadline as DeadlineMonitor;
use super::mode::RuntimeCore;
use crate::memory::{FixedVec, StartupMemory};
use crate::platform::atomic::Ordering;
use crate::platform::{ClockFailure, Monotonic, MonotonicGuard, PlatformInit};
use crate::signal::{Signal, SignalWait, TimeVerdict, WaitOutcome, WaitToken};

/// SDK-created view of the exact setup. No public constructor: safe platform
/// implementations may forward a request but cannot forge its binding or roster.
/// The pointers correlate one process-local instance; they do NOT authenticate
/// executable artifacts, middleware internals or scheduler configuration.
#[derive(Clone, Copy)]
pub struct DeadlineServiceRequest {
    pub(crate) configuration: DeadlineConfiguration,
    pub(crate) routes: &'static [ServiceRoute],
    pub(crate) binding_name: &'static str,
    pub(crate) binding_version: Option<&'static str>,
    pub(crate) shared: &'static super::mode::TransportShared,
    pub(crate) tx: &'static [&'static super::mode::TxRoute],
    pub(crate) rx: &'static [&'static dyn InboundDispatch],
    pub(crate) reports: &'static [super::report::RouteReport],
}

impl core::fmt::Debug for DeadlineServiceRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeadlineServiceRequest")
            .field("binding", &self.binding_name)
            .field("version", &self.binding_version)
            .field("routes", &self.routes)
            .finish_non_exhaustive()
    }
}
impl DeadlineServiceRequest {
    pub(crate) fn same_request(&self, other: &Self) -> bool {
        core::ptr::eq(self.shared, other.shared)
            && core::ptr::eq(self.tx, other.tx)
            && core::ptr::eq(self.rx, other.rx)
            && core::ptr::eq(self.reports, other.reports)
            && self.binding_name == other.binding_name
            && self.binding_version == other.binding_version
            && self.routes == other.routes
            && self.configuration.identity == other.configuration.identity
            && self.configuration.arrivals == other.configuration.arrivals
            && self.configuration.requested_j_ns == other.configuration.requested_j_ns
    }
}

/// Opaque SDK preparation, replacing the open safe worker-identity trait.
/// A caller cannot mint this value from strings, safe callbacks or a numeric J.
/// Public Drop only parks and retains resources; it never joins/exits/frees.
/// The SDK owns explicit initialization rollback through a private transaction.
/// Forget is memory-safe because control, stack and entry data are permanent.
/// No preparation value appears in TransportRuntime.
pub struct PreparedDeadlineService {
    pub(crate) request: DeadlineServiceRequest,
    pub(crate) worker: crate::platform::prepared::Worker,
}

impl core::fmt::Debug for PreparedDeadlineService {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PreparedDeadlineService")
            .finish_non_exhaustive()
    }
}

impl PreparedDeadlineService {
    #[cfg(any(
        all(target_os = "macos", target_pointer_width = "64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            target_pointer_width = "64",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "riscv64"
            )
        ),
        up_rust_native32_model = "cortex-m7-an500",
        up_rust_native32_model = "riscv32-sifive-e"
    ))]
    pub(crate) fn prepare_native(
        memory: &StartupMemory,
        native: &'static crate::platform::NativeInit,
        request: DeadlineServiceRequest,
    ) -> Result<Self, StartupError> {
        // Correlation only: the independent deployment observer must authenticate
        // the actual platform/artifacts. No safe trait string establishes that.
        // NativeInit::runtime copies its backend's one SDK-owned canonical
        // trait-object value; setup and worker control use that same value, not
        // fresh coercions.
        if !core::ptr::eq(request.shared.platform, native.runtime()) {
            return Err(timing::startup_error(TimingGap::WorkerRequestMismatch));
        }
        let worker =
            crate::platform::prepared::prepare(memory, native, &request.shared.deadline_signal)?;
        Ok(Self { request, worker })
    }

    fn refuse(&mut self, gap: TimingGap) -> StartupError {
        let cleanup_code = match self.worker.cancel() {
            Err(TimingGap::WorkerCleanupFailed(code)) => Some(code),
            _ => None,
        };
        StartupError::DeadlineTiming { gap, cleanup_code }
    }

    pub(crate) fn activate(&mut self, entry: DeadlineServiceEntry) -> Result<(), TimingGap> {
        if !core::ptr::eq(self.request.shared, entry.core.shared)
            || !core::ptr::eq(self.request.rx, entry.core.rx)
            || !core::ptr::eq(self.request.tx, entry.core.tx)
        {
            return Err(TimingGap::WorkerRequestMismatch);
        }
        self.worker.activate(entry)
    }
    pub(crate) fn commit(&mut self) {
        self.worker.commit();
    }
}

/// This guard never leaves SDK initialization; unlike the public opaque value,
/// it is authorized to join an unactivated worker on error/unwind. Its Drop is
/// resource cleanup only: all referenced memory is independently permanent.
pub(crate) struct StartupWorker {
    service: PreparedDeadlineService,
}
impl StartupWorker {
    pub(crate) fn activate(&mut self, entry: DeadlineServiceEntry) -> Result<(), TimingGap> {
        self.service.activate(entry)
    }
    pub(crate) fn commit(&mut self) {
        self.service.commit();
    }
}
impl Drop for StartupWorker {
    fn drop(&mut self) {
        let _ = self.service.worker.cancel();
    }
}

/// A concrete SDK entrypoint retained by a setup-created backend worker.
/// Non-Clone/non-Copy; it retains only permanent shared data, never a borrowed
/// guard whose destructor must stop a thread. Safe forget loses service, not memory.
pub struct DeadlineServiceEntry {
    core: &'static RuntimeCore,
}

impl core::fmt::Debug for DeadlineServiceEntry {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeadlineServiceEntry")
            .finish_non_exhaustive()
    }
}

impl DeadlineServiceEntry {
    pub(crate) fn new(core: &'static RuntimeCore) -> Self {
        Self { core }
    }
    pub(crate) fn core(&self) -> &'static RuntimeCore {
        self.core
    }

    /// Runs without a user waiter, receiver, counter reader or application tick.
    /// Only initialization failure cancellation ends this entry; no runtime
    /// teardown, thread creation, allocation or owning destructor is added here.
    ///
    /// Each wait goes through the element's wait helper on the deadline signal,
    /// with the transport's clock guard and the token the cycle took before its
    /// pass. The wait is the cycle's plan:
    ///
    /// - `Until(due)`: a wait until `due`;
    /// - `ServiceNow`: no wait; the next cycle starts at once;
    /// - `ClockFailed { cause }` (a planning read of the cycle failed or
    ///   stepped back, or a kept failure, below): when the cause carries no
    ///   reading, a wait until notified or until the platform's wait returns;
    ///   else until that reading plus the retry interval
    ///   (`WaitRequest::retry_at`). It is never treated as `ServiceNow`.
    ///
    /// A clock failure that a wait reports (`ClockFailed`, or a verdict
    /// `Unknown` with `Notified` or `Returned`) is kept, never retried as a
    /// timed wait, and becomes the next cycle's plan, `ClockFailed` with that
    /// cause, whatever that cycle planned and whatever its later reads show,
    /// even when work is already due. The kept failure is consumed when that
    /// wait is chosen. Like every wait of the worker, it ends at the helper's
    /// first value of any kind, and a new cycle follows; a new failure that the
    /// wait reports is kept the same way. What the platform's wait returned
    /// (`backend`) is never read, so a platform's untimed `TimedOut` is not
    /// taken for a passed deadline.
    ///
    /// A failing cycle does not notify itself: nothing in a cycle notifies the
    /// deadline signal (a route whose read fails in the pass notifies only the
    /// transport's signal). With no reading the untimed wait blocks until a
    /// notification or platform return; clock recovery alone does not wake it.
    /// With a reading, from planning or a kept failure, the wait targets
    /// `WaitRequest::retry_at` for that reading: reading plus the retry
    /// interval, saturating at `u64::MAX`, subject to early platform returns.
    /// The worker wakes at most once per notification, per retry time by the
    /// platform's clock, or per return of the platform's wait. Early returns
    /// are included: this is not a minimum delay between cycles. A kept
    /// failure's reading predates the pass that follows it. After a long pass
    /// the retry time may already have passed, so full passes can run back to
    /// back. With a clock that always reads, no plan is `ClockFailed` and waits
    /// follow the cycle plan.
    pub fn run(self) {
        let core = self.core;
        let platform = core.shared.platform;
        let guard = core.shared.clock_guard();
        let signal = &core.shared.deadline_signal;
        let mut previous = core.activation_sample_ns;
        // The failure the last wait reported, until it chooses the next wait.
        let mut kept: Option<ClockFailure> = None;
        loop {
            let Some(cycle) = cycle(core, previous) else {
                return;
            };
            previous = cycle.oldest_sample_ns;
            // A kept failure is consumed here: it is this cycle's plan, and
            // the cycle's own plan is not used. Without one, the plan decides.
            let next = match kept.take() {
                Some(cause) => WaitRequest::ClockFailed { cause },
                None => cycle.next,
            };
            let deadline = match next {
                WaitRequest::ServiceNow => continue,
                WaitRequest::Until(due) => Some(Monotonic(due)),
                WaitRequest::ClockFailed { cause } => {
                    WaitRequest::retry_at(WaitRequest::retry_from(cause))
                }
            };
            kept = reported_failure(signal.wait_until(platform, guard, cycle.token, deadline));
        }
    }
}

/// The clock failure a wait of the worker reported, if any: `ClockFailed`, or
/// the verdict `Unknown` carried by `Notified` or `Returned`. Every other
/// outcome leads to an ordinary cycle. `WrongSignal` cannot arise for the
/// worker's own token and is treated as a cycle. `Returned`'s `backend` is not
/// read.
fn reported_failure(outcome: WaitOutcome) -> Option<ClockFailure> {
    match outcome {
        WaitOutcome::ClockFailed(failure)
        | WaitOutcome::Notified(TimeVerdict::Unknown(failure))
        | WaitOutcome::Returned {
            verdict: TimeVerdict::Unknown(failure),
            ..
        } => Some(failure),
        WaitOutcome::Notified(_)
        | WaitOutcome::Returned { .. }
        | WaitOutcome::TimedOut
        | WaitOutcome::WrongSignal => None,
    }
}

/// A returning complete service cycle for both pthread and interrupt drivers.
/// Only `cycle` constructs this value after the full pass and planning return.
/// The saved cursor is the pass's cursor (`CompletedPass::oldest_sample_ns`),
/// never the planning time. This receipt establishes neither physical latency
/// nor a finite J.
pub(crate) struct ServiceCycle {
    pub(crate) oldest_sample_ns: Option<u64>,
    pub(crate) token: WaitToken,
    pub(crate) next: WaitRequest,
}

/// Run at most one complete pass, without sleeping or retaining a mutable
/// backend cursor across route/wake callbacks. Cancellation retains permanent
/// storage and yields no new cursor. An interrupt driver schedules ServiceNow
/// for a later dispatch rather than looping inside this call.
pub(crate) fn cycle(core: &'static RuntimeCore, previous: Option<u64>) -> Option<ServiceCycle> {
    cycle_in::<false>(core, previous)
}

/// `cycle` for an explicit execution context; same pass, plan and token rules.
/// In both contexts (CALLBACK-002) the pass runs no caller hook: route and call
/// wake requests are only recorded in SDK-owned state, and only SDK-owned
/// notification runs. The ordinary (pthread) driver serves every route of the
/// transport, native ones included, so a hook there would be caller code in
/// work native routes share. Recorded requests of serialized routes are
/// delivered later by an operation that does no work for a native route
/// (`TransportRuntime::deliver_deferred_wakes`, or the end of `wait`/`service`
/// on a transport with no native receive route); none is delivered from
/// interrupt context or on an interrupted thread's stack (R4-01).
/// `INTERRUPT` remains a compile-time flag for the interrupt driver's callers.
pub(crate) fn cycle_in<const INTERRUPT: bool>(
    core: &'static RuntimeCore,
    previous: Option<u64>,
) -> Option<ServiceCycle> {
    if core.shared.deadline_cancelled.load(Ordering::Acquire) {
        return None;
    }
    // Snapshot before the entire pass: a rearm during either scan must prevent
    // the host driver from sleeping on the stale plan. MCU kicks are sticky.
    let token = core.shared.deadline_signal.token();
    let receipt = service_pass_in::<INTERRUPT>(core, previous);
    if core.shared.deadline_cancelled.load(Ordering::Acquire) {
        return None;
    }
    // The planning read goes through the transport's guard. On a failed or
    // stepped-back read no wait is computed from an unknown time: the plan is
    // `ClockFailed` with the cause, and `plan` is not called. `plan`'s own
    // reads go through the guard too, with the same result.
    let next = match core.shared.clock_guard().read(core.shared.platform) {
        Ok(sampled) => plan(core, receipt.oldest_sample_ns, sampled.0, u64::MAX),
        Err(cause) => WaitRequest::ClockFailed { cause },
    };
    Some(ServiceCycle {
        oldest_sample_ns: receipt.oldest_sample_ns,
        token,
        next,
    })
}

/// Only service_pass constructs this receipt after every route, RPC expiry,
/// counter wrapper and requested wake has returned. It is not a physical WCET
/// certificate and does not assert completion of a concurrently stalled winner.
pub(crate) struct CompletedPass {
    // Retained complete-pass audit data, not another scheduler baseline.
    #[allow(dead_code)]
    pub(crate) previous_oldest_sample_ns: Option<u64>,
    /// The cursor for the next plan: a lower bound on the reading at which
    /// each route was last serviced, or `None` when no bound is known. `None`
    /// is never read as a time.
    ///
    /// - Every route's guarded read succeeded: the oldest of those readings.
    /// - A route's read failed (that route was not serviced): the smaller of
    ///   `previous`, the cursor the pass was given, and the serviced routes'
    ///   oldest reading; with no `previous`, that reading. Without a
    ///   `previous` it then bounds only the serviced routes: `previous` is
    ///   `None` only for a transport on which no deadline monitor was armed.
    ///   [`plan`] compares later readings with such a cursor and passes it to
    ///   each route's deadline schedule, which gives none without a monitor.
    /// - No route was serviced (no route at all, or every read failed):
    ///   `previous`, which may be `None`.
    ///
    /// No time is invented for a failed read, and none for a missing cursor.
    pub(crate) oldest_sample_ns: Option<u64>,
    // Retained complete-pass audit data: the pass's completion reading,
    // through the guard; `None` when that read failed or stepped back, and
    // when a route's read failed in the pass (no completion read is taken
    // then).
    #[allow(dead_code)]
    pub(crate) completed_ns: Option<u64>,
    pub(crate) completed_items: usize,
}

pub(crate) fn service_pass(core: &'static RuntimeCore, previous: Option<u64>) -> CompletedPass {
    service_pass_in::<false>(core, previous)
}

/// Each route's read goes through the transport's clock guard. A route whose
/// read succeeds is serviced with its own reading. A route whose
/// read fails or steps back is not serviced in this pass: no deadline decision
/// is made for it on an unknown time, its pending RPC calls end `TIMED_OUT`
/// (`expire_on_failed_clock`), and its `clock_failed` sink gets the cause.
///
/// The pass takes no other read before its routes': it has no start reading.
/// With no route the cursor is `previous`, so nothing needs one. After its
/// routes, where no route's read failed, the pass takes one more read through
/// the guard, its completion reading, which is audit data only and decides
/// nothing. A pass in which a route's read failed or stepped back still reads
/// each remaining route, but takes no completion read: it records no
/// completion reading. The pass makes no read other than through the guard.
fn service_pass_in<const INTERRUPT: bool>(
    core: &'static RuntimeCore,
    previous: Option<u64>,
) -> CompletedPass {
    let platform = core.shared.platform;
    let guard = core.shared.clock_guard();
    let mut oldest = None::<u64>;
    let mut skipped = false;
    let mut total = 0_usize;
    for route in core.rx {
        // Each check receives its ACTUAL sample, not the start of an earlier scan.
        let sampled = match guard.read(platform) {
            Ok(sampled) => sampled,
            Err(cause) => {
                // Not serviced, and given no time: its deadline check is not
                // made. An RPC route's pending calls depend on this reading,
                // so each ARMED call ends `TIMED_OUT` here, counted and woken
                // as an expiry is below; a call past ARMED keeps its outcome.
                // That comes before the sink, so a waiter the sink wakes finds
                // them ended. The sink notifies only the transport's signal.
                let ended = route.expire_on_failed_clock();
                total = total.saturating_add(ended);
                if ended != 0 {
                    // Recorded, never run here, in either context (CALLBACK-002).
                    route.wake_deferred();
                }
                route.common().clock_failed(cause);
                skipped = true;
                continue;
            }
        };
        oldest = Some(oldest.map_or(sampled.0, |old| old.min(sampled.0)));
        let completed = route.service(sampled);
        total = total.saturating_add(completed);
        if completed != 0 {
            // Recorded, never run here, in either context (CALLBACK-002).
            route.wake_deferred();
        }
    }
    // A skipped route was last serviced no earlier than `previous`, a lower
    // bound the cursor keeps: it does not move past `previous` for it. A
    // missing `previous` gives no bound, so the serviced readings stand.
    // With no route serviced (none, or every read failed), the cursor stays.
    let oldest_sample_ns = match (oldest, skipped) {
        (Some(oldest), false) => Some(oldest),
        (Some(oldest), true) => Some(previous.map_or(oldest, |previous| oldest.min(previous))),
        (None, _) => previous,
    };
    let completed_ns = if skipped {
        None
    } else {
        guard.read(platform).ok().map(|completed| completed.0)
    };
    // No early return, partial pass, callback or caller can synthesize this record.
    CompletedPass {
        previous_oldest_sample_ns: previous,
        oldest_sample_ns,
        completed_ns,
        completed_items: total,
    }
}

/// Plans the next wait from the cursor `previous` and the reading `sampled`,
/// with every route's read and the final read through the transport's clock
/// guard. A failed or stepped-back read gives `ClockFailed` with its cause,
/// never `ServiceNow`: nothing is due on an unknown time. So does a reading
/// below `sampled` or `previous`, which the guard does not hold when the
/// caller did not take them through it; the cause is then that step back.
///
/// With no cursor (`previous` is `None`), a route's reading is checked
/// against `sampled` alone, and no route is asked for a deadline schedule,
/// which needs a cursor to count from: the plan is then each route's call
/// deadline and the caller's deadline, decided on good readings only.
/// `previous` is `None` only when no deadline monitor was armed on the
/// transport, and a route with no published monitor gives no schedule
/// whatever cursor it is given.
pub(crate) fn plan(
    core: &'static RuntimeCore,
    previous: Option<u64>,
    sampled: u64,
    caller_deadline: u64,
) -> WaitRequest {
    let platform = core.shared.platform;
    let guard = core.shared.clock_guard();
    let held = previous.map_or(sampled, |previous| sampled.max(previous));
    let mut due = caller_deadline;
    for route in core.rx {
        // Scan time, RPC inspection and concurrent changes are charged to J;
        // this fresh sample does not replace the completed-pass baseline.
        let now = match guard.read(platform) {
            Ok(now) if now.0 < held => {
                return WaitRequest::ClockFailed {
                    cause: ClockFailure::SteppedBack {
                        held: Monotonic(held),
                        read: now,
                    },
                }
            }
            Ok(now) => now.0,
            Err(cause) => return WaitRequest::ClockFailed { cause },
        };
        if let Some(schedule) = previous.and_then(|previous| route.deadline_schedule(previous, now))
        {
            match schedule.wait_request(now, due) {
                WaitRequest::ServiceNow => return WaitRequest::ServiceNow,
                // A schedule is computed from a good reading and does not give
                // this; were it given, it would be the plan, as ServiceNow is.
                failed @ WaitRequest::ClockFailed { .. } => return failed,
                WaitRequest::Until(next) => due = due.min(next),
            }
        }
        if let Some(rpc) = route.rpc_deadline() {
            due = due.min(rpc.0);
        }
    }
    match guard.read(platform) {
        Ok(now) if due <= now.0 => WaitRequest::ServiceNow,
        Ok(_) => WaitRequest::Until(due),
        Err(cause) => WaitRequest::ClockFailed { cause },
    }
}

/// Absolute caller deadline is computed exactly once. The ORIGINAL token is
/// preserved even after an internal timeout; a racing notification remains real.
///
/// The start read, each recheck read and every read after a return of the
/// platform's wait go through the transport's clock guard; the inner wait is
/// the element's wait helper on the transport's signal. A failed or
/// stepped-back read ends the wait with `Err(cause)`, unless a notification is
/// seen at that point; `TransportRuntime::wait` maps `Err` to `TimedOut`.
pub(crate) fn wait(
    core: &'static RuntimeCore,
    token: WaitToken,
    timeout: core::time::Duration,
) -> Result<SignalWait, ClockFailure> {
    let platform = core.shared.platform;
    let guard = core.shared.clock_guard();
    let signal = core.shared.signal();
    if signal.inspect(token) == Some(SignalWait::WrongSignal) {
        return Ok(SignalWait::WrongSignal);
    }
    let nanos = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
    let caller_deadline = match guard.read(platform) {
        Ok(start) => start.saturating_add(nanos).0,
        // No deadline can be fixed on an unknown time: end at once.
        Err(failure) => return ended_on_failure(signal, token, failure),
    };
    let mut previous = core.activation_sample_ns;
    loop {
        let receipt = service_pass(core, previous);
        previous = receipt.oldest_sample_ns;
        // Notification precedence also covers zero budget and timeout/service races.
        if let Some(outcome) = signal.inspect(token) {
            return Ok(outcome);
        }
        let now = match guard.read(platform) {
            Ok(now) => now.0,
            Err(failure) => return ended_on_failure(signal, token, failure),
        };
        if now >= caller_deadline {
            // Recheck at the return boundary, matching Signal's timeout semantics.
            return Ok(signal.inspect(token).unwrap_or(SignalWait::TimedOut));
        }
        let next = plan(core, previous, now, caller_deadline);
        if let Some(ended) = wait_on_plan(core, previous, signal, guard, token, next) {
            return ended;
        }
    }
}

/// One step of the runtime wait on what planning gave (`next`): `Some` ends
/// the runtime wait with that result; `None` goes round its loop again.
///
/// - `ServiceNow`: no wait, `None`.
/// - `ClockFailed { cause }`: no wait on an unknown time. The runtime wait
///   ends as on any failed read of its own (`ended_on_failure`): a
///   notification seen then still gives `Notified`, otherwise `Err(cause)`,
///   which `TransportRuntime::wait` maps to `TimedOut`.
/// - `Until(due)`: the helper's wait until `due`, on the transport's signal
///   with the runtime wait's token.
pub(super) fn wait_on_plan(
    core: &'static RuntimeCore,
    previous: Option<u64>,
    signal: &Signal,
    guard: &MonotonicGuard,
    token: WaitToken,
    next: WaitRequest,
) -> Option<Result<SignalWait, ClockFailure>> {
    let platform = core.shared.platform;
    match next {
        WaitRequest::ServiceNow => None,
        WaitRequest::ClockFailed { cause } => Some(ended_on_failure(signal, token, cause)),
        WaitRequest::Until(due) => {
            match signal.wait_until(platform, guard, token, Some(Monotonic(due))) {
                WaitOutcome::WrongSignal => Some(Ok(SignalWait::WrongSignal)),
                // A notification wins over the verdict of the read after it,
                // a failed one included, as over a timeout.
                WaitOutcome::Notified(_) => {
                    let _ = service_pass(core, previous);
                    Some(Ok(SignalWait::Notified))
                }
                // The helper's own read is at or past `due`: internal expiry
                // is not a public timeout; the loop rechecks.
                WaitOutcome::TimedOut => None,
                WaitOutcome::ClockFailed(failure) => Some(ended_on_failure(signal, token, failure)),
                // `Returned` is for waits without a deadline, which this loop
                // never makes. Should it come, a failure in it ends the wait
                // as any other; otherwise the loop rechecks.
                WaitOutcome::Returned {
                    verdict: TimeVerdict::Unknown(failure),
                    ..
                } => Some(ended_on_failure(signal, token, failure)),
                WaitOutcome::Returned { .. } => None,
            }
        }
    }
}

/// The end of the runtime wait on a failed or stepped-back read: a
/// notification seen now still takes precedence; otherwise the cause.
fn ended_on_failure(
    signal: &Signal,
    token: WaitToken,
    failure: ClockFailure,
) -> Result<SignalWait, ClockFailure> {
    signal.inspect(token).ok_or(failure)
}

/// Prepares and arms the deadline service for enter_runtime in one out-of-line
/// frame, so the preparation value and its result never occupy the caller's.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(crate) fn prepare_and_arm(
    memory: &StartupMemory,
    init: &'static dyn PlatformInit,
    rx: &'static [&'static dyn InboundDispatch],
    configuration: &Option<DeadlineConfiguration>,
    binding_name: &'static str,
    binding_version: Option<&'static str>,
    shared: &'static super::mode::TransportShared,
    tx: &'static [&'static super::mode::TxRoute],
    reports: &'static [super::report::RouteReport],
) -> Result<(Option<StartupWorker>, Option<u64>), StartupError> {
    let prepared = PreparedTiming::prepare(
        memory,
        init,
        rx,
        *configuration,
        binding_name,
        binding_version,
        shared,
        tx,
        reports,
    )?;
    prepared.arm(shared)
}

/// Builds and validates the exact service-route roster, before any external
/// setup code runs. Same order and refusals as the former inline loop.
#[inline(never)]
fn service_routes(
    memory: &StartupMemory,
    rx: &'static [&'static dyn InboundDispatch],
    config: &DeadlineConfiguration,
) -> Result<&'static [ServiceRoute], StartupError> {
    let mut actual = memory.fixed_vec::<ServiceRoute>(rx.len())?;
    for route in rx {
        let report = route.report();
        let d = report
            .qos
            .deadline
            .duration()
            .map(|v| u64::try_from(v.as_nanos()))
            .transpose()
            .map_err(|_| timing::startup_error(TimingGap::InvalidDeadline))?;
        let mut matches = config.arrivals.iter().filter(|a| a.route == route.id());
        let arrival = matches.next().copied();
        if matches.next().is_some() {
            return Err(timing::startup_error(TimingGap::RouteConfigurationMismatch));
        }
        actual.push(ServiceRoute {
            route: route.id(),
            deadline_ns: d,
            arrival,
            rpc_slots: route.rpc_capacity(),
            slots: report.slots,
            slot_len: report.slot_len,
            depth: report.qos.depth,
        })?;
    }
    let actual = actual.into_static_slice();
    // Validate every exact monitor domain before invoking external setup code.
    for route in actual {
        let _ = timing::monitor_config(route).map_err(timing::startup_error)?;
    }
    Ok(actual)
}

/// Places every qualified monitor into startup memory and records it as a
/// pending exclusive owner. Same order and refusals as the former inline loop.
#[inline(never)]
fn place_monitors(
    memory: &StartupMemory,
    rx: &'static [&'static dyn InboundDispatch],
    actual: &'static [ServiceRoute],
    requested_j_ns: Option<u128>,
    j: timing::ValidatedJ,
    pending: &mut FixedVec<PendingMonitor>,
) -> Result<(), StartupError> {
    for (route, input) in rx.iter().zip(actual) {
        if let Some(monitor_config) =
            timing::monitor_config(input).map_err(timing::startup_error)?
        {
            let mut report = DeadlineTimingReport::qualified(monitor_config, j)
                .map_err(timing::startup_error)?;
            report.requested_j_ns = requested_j_ns;
            let value = memory.place(ArmedDeadline {
                monitor: DeadlineMonitor::try_new(monitor_config, 0).ok_or(
                    StartupError::InvalidConfig(
                        "deadline PAL requires lock-free host wide atomics supported by this CPU",
                    ),
                )?,
                report,
            })?;
            pending.push(PendingMonitor {
                route: *route,
                value,
            })?;
        }
    }
    Ok(())
}

struct PendingMonitor {
    route: &'static dyn InboundDispatch,
    // Exclusive reference exists only during initialization; never copied/shared.
    value: &'static mut ArmedDeadline,
}

/// The setup read that starts a monitored route's first deadline gap, as a
/// refusal names it.
pub(crate) const ARMING_READ: &str = "the deadline monitor's arming clock read";

pub(crate) struct PreparedTiming {
    worker: Option<StartupWorker>,
    pending: FixedVec<PendingMonitor>,
    // The arming readings, one per pending monitor, in `pending`'s order.
    // `None` exactly when no monitored route was found (no worker either);
    // otherwise reserved with room for every pending monitor.
    samples: Option<FixedVec<u64>>,
}

impl PreparedTiming {
    /// Reserves ALL storage and obtains the actual worker before the first arm,
    /// including the table of arming readings.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        memory: &StartupMemory,
        init: &'static dyn PlatformInit,
        rx: &'static [&'static dyn InboundDispatch],
        configuration: Option<DeadlineConfiguration>,
        binding_name: &'static str,
        binding_version: Option<&'static str>,
        shared: &'static super::mode::TransportShared,
        tx: &'static [&'static super::mode::TxRoute],
        reports: &'static [super::report::RouteReport],
    ) -> Result<Self, StartupError> {
        let monitored = rx
            .iter()
            .any(|r| r.common().qos.deadline.duration().is_some());
        let mut pending = memory.fixed_vec::<PendingMonitor>(rx.len())?;
        if !monitored {
            return Ok(Self {
                worker: None,
                pending,
                samples: None,
            });
        }
        let config =
            configuration.ok_or_else(|| timing::startup_error(TimingGap::ConfigurationMissing))?;
        // Each setup loop runs in its own out-of-line frame (same order, same
        // refusals), so route reports and armed values never share this frame
        // with the external preparation call below.
        let actual = service_routes(memory, rx, &config)?;
        let request = DeadlineServiceRequest {
            configuration: config,
            routes: actual,
            binding_name,
            binding_version,
            shared,
            tx,
            rx,
            reports,
        };
        let mut worker = StartupWorker {
            service: init.prepare_deadline_service(memory, request)?,
        };
        let j = match timing::qualify_prepared(&request, &worker.service) {
            Ok(j) => j,
            Err(gap) => return Err(worker.service.refuse(gap)),
        };
        place_monitors(memory, rx, actual, config.requested_j_ns, j, &mut pending)?;
        let samples = memory.fixed_vec::<u64>(pending.len())?;
        Ok(Self {
            worker: Some(worker),
            pending,
            samples: Some(samples),
        })
    }

    /// Consumes setup-only exclusive owners; no shared-to-mutable cast or live
    /// reset is used. Each clock read (`Platform::try_now`, through the guard)
    /// is an open safe callback: it may reenter, panic or stall. Every read comes before the first publication, while every
    /// monitor is still exclusively owned, and reentry cannot acquire this
    /// consumed setup's unpublished CoreCell. Unwind may leak storage or
    /// withhold progress but does not invalidate published references, whose
    /// backing is permanent and shared. Clock callback work is part
    /// of activation/J and R61 qualification; memory safety alone does not prove
    /// no allocation, no panic, timely activation or service progress.
    ///
    /// Each monitored route's first gap starts from its own arming reading, one
    /// read through the transport's clock guard per monitored route. Every
    /// arming read is taken first, in route order, before any monitor is armed
    /// or published. A failed or stepped-back read refuses setup with
    /// [`StartupError::ClockUnavailable`] naming [`ARMING_READ`] and the
    /// cause: no monitor has then been armed or published, so no route of the
    /// refused setup carries a monitor that no worker serves, and the prepared
    /// worker is cancelled as on every other refusal (the initialization guard's
    /// drop). Only when every read succeeded is each monitor armed at its own
    /// reading and published, in route order. The activation sample is the
    /// oldest arming reading.
    ///
    /// With no monitored route there is nothing to arm and no gap to start, so
    /// `arm` reads no clock and cannot be refused for an unreadable one; the
    /// activation sample is `None`.
    pub(crate) fn arm(
        self,
        shared: &super::mode::TransportShared,
    ) -> Result<(Option<StartupWorker>, Option<u64>), StartupError> {
        let platform = shared.platform;
        let Self {
            worker,
            pending,
            samples,
        } = self;
        let Some(mut samples) = samples else {
            return Ok((worker, None));
        };
        let guard = shared.clock_guard();
        for _ in pending.as_slice() {
            let sample =
                guard
                    .read(platform)
                    .map_err(|failure| StartupError::ClockUnavailable {
                        operation: ARMING_READ,
                        failure: Some(failure),
                    })?;
            samples.push(sample.0)?;
        }
        let mut oldest = None::<u64>;
        for (pending, &sample) in pending.into_iter().zip(samples.as_slice()) {
            pending.value.monitor.arm(sample);
            oldest = Some(oldest.map_or(sample, |old| old.min(sample)));
            pending
                .route
                .common()
                .monitor
                .publish(pending.value)
                .map_err(timing::startup_error)?;
        }
        Ok((worker, oldest))
    }

    /// A prepared setup with no worker whose `monitors` are placed, not yet
    /// armed or published, each for the route it names, as `prepare` leaves
    /// them. Test-only: no deadline timing record is accepted
    /// (`ACCEPTED_TIMING` is empty), so `prepare` refuses a setup with a
    /// monitored route before it reaches `arm`.
    #[cfg(test)]
    pub(crate) fn placed_for_test(
        memory: &StartupMemory,
        count: usize,
        monitors: impl IntoIterator<Item = (&'static dyn InboundDispatch, &'static mut ArmedDeadline)>,
    ) -> Result<Self, StartupError> {
        let mut pending = memory.fixed_vec::<PendingMonitor>(count)?;
        for (route, value) in monitors {
            pending.push(PendingMonitor { route, value })?;
        }
        let samples = if count == 0 {
            None
        } else {
            Some(memory.fixed_vec::<u64>(count)?)
        };
        Ok(Self {
            worker: None,
            pending,
            samples,
        })
    }
}

// The core gate's init-reach probe (see `init_reach_probe.rs`).
#[cfg(up_rust_init_reach_probe = "transport::deadline_service")]
#[path = "../init_reach_probe.rs"]
mod init_reach_probe;
