//! Opt-in final-image control of the actual MCU worker and TypedInbound route.
//! No application service/pump call, heap, or replacement deadline algorithm.
//! Private arming supplies mechanism evidence only; ACCEPTED_TIMING stays empty.
#![forbid(unsafe_code)]

use super::{RuntimeCore, TransportRuntime, TransportSetup};
use crate::communication::two_mode::Subscriber;
use crate::memory::StartupRegion;
use crate::platform::atomic::{AtomicU32, Ordering};
use crate::platform::{Monotonic, Platform, NATIVE};
use crate::transport::binding::{
    BindingRefusal, BindingSetup, Capabilities, HandoffRuntime, OutgoingFrame, PreparedRoute,
    RouteDeclaration, RouteKind,
};
use crate::transport::deadline_monitor::MonitorConfig;
use crate::transport::deadline_timing::ArmedDeadline;
use crate::transport::inbound::{InboundDispatch, RxCommon};
use crate::transport::metadata::CoherentDeadline;
use crate::transport::qos::{Qos, QosSupport};
use crate::transport::report::{Counters, RouteId, RouteReport};
use crate::transport::{
    BindingRoute, DeadlineServiceEntry, DeadlineTimingReport, Envelope, InboundFrame, InboundRoute,
    ReceiveError, RuntimePort,
};
use crate::uattributes::PayloadEncoding;
use crate::uri::UUri;
use crate::wire::{
    EncodedSize, PayloadWriter, Ready, RuntimeHeap, StartupSlot, Wire, WireError, WireIdentity,
    WireInfo, WirePayloadIdentity,
};

struct NullBinding;
impl BindingSetup for NullBinding {
    type Running = Self;
    fn name(&self) -> &'static str {
        "mcu-worker-control"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::new(
            Envelope::NativeWholeFrame,
            &[Envelope::NativeWholeFrame],
            4096,
        )
        .with_per_message_encoding(true)
        .with_truncate_payload(true)
    }
    fn qos_support(&self, _: RouteKind) -> QosSupport {
        QosSupport::new()
            .with_drop_oldest(true)
            .with_drop_newest(true)
            .with_wait(true)
            .with_max_depth(1)
    }
    fn prepare_route(&mut self, _: &RouteDeclaration<'_>) -> Result<PreparedRoute, BindingRefusal> {
        Ok(PreparedRoute::new(BindingRoute(0), RuntimeHeap::None))
    }
    fn into_running(self, _: RuntimePort) -> Result<Self, BindingRefusal> {
        Ok(self)
    }
}
impl HandoffRuntime for NullBinding {
    fn receive_bounded(
        &self,
        _: BindingRoute,
        _: &crate::transport::ReceiveBudget,
        _: &mut dyn FnMut(InboundFrame<'_>) -> crate::transport::Flow,
    ) -> usize {
        0
    }
    fn send(
        &self,
        _: BindingRoute,
        _: OutgoingFrame<'_>,
    ) -> Result<crate::transport::SendReport, crate::transport::HandoffFailure> {
        Ok(crate::transport::SendReport::exact(0, 0))
    }
}

#[derive(Clone, Copy)]
struct U32Wire;
impl Wire<u32> for U32Wire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "mcu-control-u32",
            WireIdentity::new("mcu-control-u32", 0),
            WireIdentity::new("mcu-control", 0),
            WirePayloadIdentity::serialized(PayloadEncoding::private_use(0xF002)),
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
        .max_encoded_len(4)
        .exact()
    }
    fn encoded_size(&self, _: &u32) -> EncodedSize {
        EncodedSize::Exact(4)
    }
    fn encode(&self, value: &u32, into: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        into.put(&value.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, u32>) -> Ready<'s, u32> {
        slot.write(0)
    }
    fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut u32) -> Result<(), WireError> {
        *into = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
}

// Only the actual worker calls this wrapper. The real route owns the monitor,
// counters and deadline schedule. This adds a separate observation word only.
struct Observed {
    route: &'static dyn InboundDispatch,
    credits: AtomicU32,
}
impl InboundDispatch for Observed {
    fn common(&self) -> &RxCommon {
        self.route.common()
    }
    fn deliver(&'static self, frame: InboundFrame<'_>) -> Result<(), ReceiveError> {
        self.route.deliver(frame)
    }
    fn pull_limit(&self) -> usize {
        self.route.pull_limit()
    }
    fn binding_route(&self) -> BindingRoute {
        self.route.binding_route()
    }
    fn startup_check(&self) -> Result<(), crate::transport::error::StartupError> {
        self.route.startup_check()
    }
    fn report(&self) -> RouteReport {
        self.route.report()
    }
    fn counters(&self) -> &Counters {
        self.route.counters()
    }
    fn id(&self) -> RouteId {
        self.route.id()
    }
    fn service(&'static self, now: Monotonic) -> usize {
        let count = self.route.service(now);
        if count != 0 {
            self.credits.fetch_add(1, Ordering::Release);
            NATIVE.wake_all(&self.credits);
        }
        count
    }
}

fn wait_credit(observed: &Observed, wanted: u32) -> Result<(), u32> {
    // Failure timeout only. It is never an admitted delay or numeric J.
    let until = NATIVE.now().saturating_add(5_000_000_000);
    loop {
        let count = observed.credits.load(Ordering::Acquire);
        if count == wanted {
            return Ok(());
        }
        if count > wanted {
            return Err(40);
        }
        if NATIVE.now() >= until {
            return Err(41);
        }
        NATIVE.wait(&observed.credits, count, Some(until));
    }
}

// Keep the large, inline-URI setup diagnostics in separate initialization
// frames. The final image still needs a complete call-path/interrupt stack
// bound; these attributes are not a stack-size proof.
#[inline(never)]
fn make_setup(memory: &crate::memory::StartupMemory) -> Result<TransportSetup, u32> {
    TransportSetup::handoff_in(memory, NullBinding).map_err(|_| 21_u32)
}

#[inline(never)]
fn make_worker(
    memory: &crate::memory::StartupMemory,
    setup: &TransportSetup,
) -> Result<crate::platform::mcu::service::Worker, u32> {
    crate::platform::mcu::prepare_control_worker(memory, &setup.shared.deadline_signal)
        .map_err(|_| 22_u32)
}

#[inline(never)]
fn make_subscriber(
    setup: &TransportSetup,
) -> Result<crate::communication::two_mode::SubscriberSetup<u32>, u32> {
    let uri = UUri::try_from_wire_parts("local", 0x10001, 1, 0x8001).map_err(|_| 23_u32)?;
    Subscriber::<u32>::on(setup, uri)
        .wire(U32Wire)
        .qos(Qos::DEFAULT.with_depth(1))
        .max_held(1)
        .max_peers(1)
        .build()
        .map_err(|_| 24_u32)
}

#[inline(never)]
fn start(setup: TransportSetup) -> Result<TransportRuntime, u32> {
    setup.enter_runtime().map_err(|_| 31_u32)
}

#[inline(never)]
fn activate(
    subscriber: crate::communication::two_mode::SubscriberSetup<u32>,
    runtime: &TransportRuntime,
) -> Result<RouteId, u32> {
    subscriber
        .activate(runtime)
        .map(|s| s.route_id())
        .map_err(|_| 32_u32)
}

// ARENA-001 exact fixture geometry (progress-arena-repair-3/geometry). The
// required bytes are the exact 32-bit planner results for this flow: the
// traced placement order replayed with the layouts printed by the target
// compiler (1.88.0, these image cfgs), including region header, chain and all
// alignment padding. They are recorded inputs: any layout or flow change must
// rerun the planner. The capacities are fixture choices, not application or
// route caps: M7 has 4 MiB RAM; the RV32 16 KiB DTIM keeps its separately
// reserved 9216-byte stack, and the linker's ebss <= stack_bottom assertion
// rejects any overlap. Startup placement still refuses insufficient capacity.
// Rerun for the requirements-source-reconciliation-1 flow (per-route allocation
// report, decode-heap list): M7 6859 -> 6939, RV32 6891 -> 6987
// (requirements-source-reconciliation-1/geometry/ARENA-PLAN-2.json). Rerun for
// requirements-source-reconciliation-2 (compact route allocation report, one
// declaration pointer per wire entry, reserve-first setup in the same order):
// M7 6939 -> 6907, RV32 6987 -> 6955
// (requirements-source-reconciliation-2/geometry/ARENA-PLAN-1.json). Rerun for
// requirements-source-reconciliation-4 (each route report and route record
// names its binding's resource declaration, each wire entry its policy, and an
// in-place route lists its wires): M7 6907 -> 6955, RV32 6955 -> 6987
// (requirements-source-reconciliation-4/geometry/ARENA-PLAN-1.json); RV32
// kept 53 bytes of arena headroom. Rerun for
// requirements-source-reconciliation-7 (a typed receive route keeps a
// release-due hint for owners ended inside native work, R5-01:
// TypedInbound<u32> grows 8 bytes with its alignment on both targets; the flow
// is unchanged): M7 6955 -> 6963, RV32 6987 -> 6995
// (requirements-source-reconciliation-7/geometry/ARENA-REPLAN-S7.json); RV32
// keeps 45 bytes of arena headroom. Rerun for each setup's group link for
// enter_runtime_all (one more placement, after the core cell: 8 bytes at
// alignment 4 on both targets): M7 6963 -> 7003, RV32 6995 -> 7035. The same
// replay without the link gives M7 6987 and RV32 7035, so those figures also
// take in layout changes made since the previous rerun; the link itself adds
// 16 bytes on M7 and none on RV32, where the 16-aligned RxSlot table absorbs
// the shift in its padding. The replay takes the placement trace of
// deadline_cycle_tests' worker_control_setup_flow_placement_trace, the target
// layouts from 1.88.0's -Zprint-type-sizes for these image cfgs, and the
// region bytes at an address of 1 mod 16 (StartupRegion is
// repr(C, align(16)) with the bytes after its flag); the same replay gives
// the recorded M7 6963 and RV32 6995 for the flow they were planned for. RV32
// keeps 5 bytes of arena headroom. The unchanged arenas still hold them; no
// executed image confirms placement.
#[cfg(up_rust_native32_model = "cortex-m7-an500")]
const FIXTURE_ARENA_REQUIRED: usize = 7003;
#[cfg(up_rust_native32_model = "cortex-m7-an500")]
const FIXTURE_ARENA: usize = 8192;
#[cfg(up_rust_native32_model = "riscv32-sifive-e")]
const FIXTURE_ARENA_REQUIRED: usize = 7035;
#[cfg(up_rust_native32_model = "riscv32-sifive-e")]
const FIXTURE_ARENA: usize = 7040;
const _: () = assert!(
    FIXTURE_ARENA >= FIXTURE_ARENA_REQUIRED,
    "fixture arena below exact plan"
);

#[inline(never)]
pub(crate) fn run() -> Result<(), u32> {
    static REGION: StartupRegion<FIXTURE_ARENA> = StartupRegion::new();
    let memory = REGION.claim().map_err(|_| 20_u32)?;
    let setup = make_setup(&memory)?;
    let mut worker = make_worker(&memory, &setup)?;
    let subscriber = make_subscriber(&setup)?;
    let observer_slot = memory
        .place(core::mem::MaybeUninit::<Observed>::uninit())
        .map_err(|_| 25_u32)?;
    let rx_slot = memory
        .place(core::mem::MaybeUninit::<[&'static dyn InboundDispatch; 1]>::uninit())
        .map_err(|_| 26_u32)?;
    let core_slot = memory
        .place(core::mem::MaybeUninit::<RuntimeCore>::uninit())
        .map_err(|_| 27_u32)?;
    let config = MonitorConfig::new(5_000_000, 0).map_err(|_| 28_u32)?;
    let armed = memory
        .place(ArmedDeadline {
            monitor: CoherentDeadline::try_new(config, 0).ok_or(29_u32)?,
            report: DeadlineTimingReport::pending(None),
        })
        .map_err(|_| 30_u32)?;
    let runtime = start(setup)?;
    let id = activate(subscriber, &runtime)?;
    let inner = *runtime.core.rx.first().ok_or(33_u32)?;
    if inner.id() != id {
        return Err(34);
    }
    // All placements were reserved before sealing. These exclusive slots are
    // initialized once, then coerced to permanent shared references; no unsafe
    // lifetime extension or mutable reference from a shared alias is involved.
    let observed: &'static Observed = observer_slot.write(Observed {
        route: inner,
        credits: AtomicU32::new(0),
    });
    let rx: &'static [&'static dyn InboundDispatch] = rx_slot.write([observed]);
    let origin = NATIVE.now().0;
    armed.monitor.arm(origin);
    inner.common().monitor.publish(armed).map_err(|_| 35_u32)?;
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
    worker
        .activate(DeadlineServiceEntry::new(core))
        .map_err(|_| 36_u32)?;
    wait_credit(observed, 1)?;
    let first = runtime.deadline_report(id).ok_or(42_u32)?;
    if first.origin_ns != origin
        || first.missed_gaps != 1
        || first.missing_sample
        || first.count_exhausted
        || runtime.counters(id).deadline_missed != 1
    {
        return Err(43);
    }
    // The first gap is counted. This arrival may rearm it but cannot generate
    // the second credit; the second service must come from the owned interrupt.
    let arrival = NATIVE.now();
    RuntimePort { core }
        .arrived(InboundRoute(0), arrival)
        .map_err(|_| 44_u32)?;
    wait_credit(observed, 2)?;
    let second = runtime.deadline_report(id).ok_or(45_u32)?;
    if second.origin_ns != arrival.0
        || second.missed_gaps != 2
        || second.missing_sample
        || second.count_exhausted
        || runtime.counters(id).deadline_missed != 2
    {
        return Err(46);
    }
    worker.cancel().map_err(|_| 47_u32)?;
    // Cancellation keeps all permanent memory live. No runtime teardown/free.
    Ok(())
}
