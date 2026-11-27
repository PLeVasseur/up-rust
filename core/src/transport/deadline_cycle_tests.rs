//! New returning-cycle/kick discriminators. No native worker or timing admission.
#![allow(clippy::unwrap_used, clippy::panic)]
use super::deadline_service::cycle;
use super::mode::{RuntimeCore, TransportSetup};
use super::tests::NullHandoff;
use crate::memory::StartupRegion;
use crate::platform::atomic::{AtomicPtr, AtomicU32, Ordering};
use crate::platform::{Monotonic, Platform, PlatformError, PlatformInit, WaitResult};
use crate::signal::{Signal, SignalWait};

struct Clock {
    ticks: AtomicU32,
    wakes: AtomicU32,
    // Safety invariant: null or an initialized permanent shared Signal. The
    // fixture publishes only a reference from permanent RuntimeCore storage.
    rearm: AtomicPtr<Signal>,
}
impl Clock {
    const fn new() -> Self {
        Self {
            ticks: AtomicU32::new(1),
            wakes: AtomicU32::new(0),
            rearm: AtomicPtr::new(core::ptr::null_mut()),
        }
    }
}
impl Platform for Clock {
    fn now(&self) -> Monotonic {
        let signal = self.rearm.swap(core::ptr::null_mut(), Ordering::AcqRel);
        if !signal.is_null() {
            // SAFETY: the field invariant supplies one aligned initialized
            // permanent shared Signal; Acquire observes its Release publication.
            // No mutation except its atomic API and no lifetime extension.
            unsafe { &*signal }.notify_service_on(self);
        }
        Monotonic(u64::from(self.ticks.fetch_add(1, Ordering::Relaxed)))
    }
    fn unix_time_ms(&self) -> Option<u64> {
        Some(2_000_000_000_000)
    }
    fn wait(&self, _: &AtomicU32, _: u32, _: Option<Monotonic>) -> WaitResult {
        panic!("returning service cycle must never park")
    }
    fn wake_one(&self, _: &AtomicU32) {
        self.wakes.fetch_add(1, Ordering::Relaxed);
    }
    fn wake_all(&self, word: &AtomicU32) {
        self.wake_one(word);
    }
}
impl PlatformInit for Clock {
    fn runtime(&'static self) -> &'static dyn Platform {
        self
    }
    fn entropy(&self, bytes: &mut [u8]) -> Result<(), PlatformError> {
        bytes.fill(1);
        Ok(())
    }
    // No access to caller memory; this fixture models already-resident storage.
    unsafe fn prefault(&self, _: *mut u8, _: usize) -> Result<(), PlatformError> {
        Ok(())
    }
}

// [utest->req~ssr-qos-deadline~3]
#[test]
fn mcu_cycle_returns_and_retains_notification_during_pass() {
    static REGION: StartupRegion<65536> = StartupRegion::new();
    static CLOCK: Clock = Clock::new();
    let memory = REGION.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).unwrap();
    let core = memory
        .place(RuntimeCore {
            activation_sample_ns: None,
            id: 1,
            binding: "cycle fixture",
            shared: setup.shared(),
            tx: &[],
            rx: &[],
            waivers: &[],
            reports: &[],
        })
        .unwrap();
    CLOCK.rearm.store(
        core::ptr::from_ref(&core.shared.deadline_signal).cast_mut(),
        Ordering::Release,
    );
    let pass = cycle(core, Some(0)).unwrap();
    assert_eq!(
        core.shared.deadline_signal.inspect(pass.token),
        Some(SignalWait::Notified)
    );
    assert_eq!(CLOCK.wakes.load(Ordering::Relaxed), 1);
    assert!(pass.oldest_sample_ns < Some(u64::from(CLOCK.ticks.load(Ordering::Relaxed))));
    core.shared.cancel_deadline_service();
    let before = CLOCK.ticks.load(Ordering::Relaxed);
    assert!(cycle(core, pass.oldest_sample_ns).is_none());
    assert_eq!(CLOCK.ticks.load(Ordering::Relaxed), before);
}

// [utest->req~ssr-qos-deadline~3]
#[test]
fn mcu_service_kick_does_not_require_a_blocking_waiter() {
    let signal = Signal::new();
    let clock = Clock::new();
    let first = signal.token();
    signal.notify_on(&clock);
    assert_eq!(clock.wakes.load(Ordering::Relaxed), 0);
    assert_eq!(signal.inspect(first), Some(SignalWait::Notified));
    let second = signal.token();
    signal.notify_service_on(&clock);
    assert_eq!(clock.wakes.load(Ordering::Relaxed), 1);
    assert_eq!(signal.inspect(second), Some(SignalWait::Notified));
}

// CALLBACK-001 discriminator: an owned-interrupt pass performs only SDK-owned
// notification and records the route hook; ordinary context delivers it once.
mod deferred_wake {
    use super::Clock;
    use crate::communication::{two_mode::Subscriber, LocalUriProvider};
    use crate::memory::StartupRegion;
    use crate::platform::atomic::{AtomicU32, Ordering};
    use crate::platform::Monotonic;
    use crate::transport::deadline_service::{cycle, cycle_in};
    use crate::transport::inbound::{InboundDispatch, RxCommon};
    use crate::transport::mode::{RuntimeCore, TransportRuntime, TransportSetup};
    use crate::transport::report::{Counters, RouteId, RouteReport};
    use crate::transport::tests::{NullHandoff, TestUri, TestWire};
    use crate::transport::wake::{RouteWake, WakeEvent};
    use crate::transport::{BindingRoute, InboundFrame, ReceiveError};

    static HOOK_WAKES: AtomicU32 = AtomicU32::new(0);
    fn counting_hook(_: &RouteWake, event: WakeEvent) {
        if event == WakeEvent::Wake {
            HOOK_WAKES.fetch_add(1, Ordering::Relaxed);
        }
    }

    // Test double: reports one completed item per pass and counts the recorded
    // (hook-free) wakes a pass gives it; it then records through the trait's
    // production form, `common().defer_wake_waiters()`.
    struct Completing {
        inner: &'static dyn InboundDispatch,
        recorded_wakes: AtomicU32,
    }
    impl InboundDispatch for Completing {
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
        fn service(&'static self, _: Monotonic) -> usize {
            1
        }
        fn wake_deferred(&'static self) {
            self.recorded_wakes.fetch_add(1, Ordering::Relaxed);
            self.common().defer_wake_waiters();
        }
    }

    // CALLBACK-002: no pass that serves every route runs a caller hook, in the
    // owned interrupt cycle or the ordinary (pthread) cycle alike. Each records
    // a coalescing request and notifies the SDK signal; an ordinary context
    // that does no route work delivers it exactly once.
    // [utest->req~ssr-async-seam~1]
    #[test]
    fn service_cycles_record_route_hooks_and_ordinary_delivery_runs_each_once() {
        static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
        static CLOCK: Clock = Clock::new();
        let memory = REGION.claim().unwrap();
        let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).unwrap();
        let _role = Subscriber::<u32>::on(&setup, TestUri(1).get_resource_uri(0x8001))
            .wire(TestWire { fail_encode: false })
            .build()
            .unwrap();
        // Reserve permanent slots before entering runtime seals the memory.
        let double_slot = memory
            .place(core::mem::MaybeUninit::<Completing>::uninit())
            .unwrap();
        let rx_slot = memory
            .place(core::mem::MaybeUninit::<[&'static dyn InboundDispatch; 1]>::uninit())
            .unwrap();
        let core_slot = memory
            .place(core::mem::MaybeUninit::<RuntimeCore>::uninit())
            .unwrap();
        let runtime = setup.enter_runtime().unwrap();
        let inner = *runtime.core.rx.first().unwrap();
        let double: &'static Completing = double_slot.write(Completing {
            inner,
            recorded_wakes: AtomicU32::new(0),
        });
        let rx: &'static [&'static dyn InboundDispatch] =
            rx_slot.write([double as &'static dyn InboundDispatch]);
        let core: &'static RuntimeCore = core_slot.write(RuntimeCore {
            activation_sample_ns: None,
            id: 1,
            binding: "deferred wake fixture",
            shared: runtime.core.shared,
            tx: &[],
            rx,
            waivers: &[],
            reports: &[],
        });
        inner.common().wake.install_hook(counting_hook);
        HOOK_WAKES.store(0, Ordering::Relaxed);
        let token = core.shared.signal().token();

        // Interrupt context: no hook, but the SDK-owned signal is notified.
        assert!(cycle_in::<true>(core, Some(0)).is_some());
        assert_eq!(HOOK_WAKES.load(Ordering::Relaxed), 0);
        assert_eq!(double.recorded_wakes.load(Ordering::Relaxed), 1);
        assert_eq!(
            core.shared.signal().inspect(token),
            Some(crate::signal::SignalWait::Notified)
        );
        // The ordinary (pthread) cycle records too: it serves every route.
        assert!(cycle(core, Some(0)).is_some());
        assert_eq!(
            HOOK_WAKES.load(Ordering::Relaxed),
            0,
            "no hook inside an ordinary service pass"
        );
        assert_eq!(double.recorded_wakes.load(Ordering::Relaxed), 2);
        assert!(double.deferred_wakes_pending());

        // Delivery, in an ordinary context, runs the coalesced request once.
        assert_eq!(double.run_deferred_wakes(), 1);
        assert_eq!(HOOK_WAKES.load(Ordering::Relaxed), 1);
        assert_eq!(double.run_deferred_wakes(), 0);
        assert_eq!(HOOK_WAKES.load(Ordering::Relaxed), 1);
        assert!(!double.deferred_wakes_pending());

        // The public delivery entry does the same over the runtime's routes.
        let runtime = TransportRuntime { core };
        assert!(cycle(core, Some(0)).is_some());
        assert_eq!(HOOK_WAKES.load(Ordering::Relaxed), 1);
        assert_eq!(runtime.deliver_deferred_wakes(), 1);
        assert_eq!(HOOK_WAKES.load(Ordering::Relaxed), 2);
        assert_eq!(runtime.deliver_deferred_wakes(), 0);
        core.shared.cancel_deadline_service();
    }
}

// ARENA-001 host model: the MCU worker-control fixture's setup flow, with its
// exact NullBinding/U32Wire definitions and placement order, on the host
// platform. 64-bit layouts here are at least the 32-bit sizes for these types;
// this is a host measurement, not a target-image execution or arena proof.
mod fixture_arena_model {
    #![allow(clippy::unwrap_used)]
    extern crate std;
    use crate::communication::two_mode::Subscriber;
    use crate::memory::StartupRegion;
    use crate::platform::NATIVE;
    use crate::transport::binding::{
        BindingRefusal, BindingSetup, Capabilities, HandoffRuntime, OutgoingFrame, PreparedRoute,
        RouteDeclaration, RouteKind,
    };
    use crate::transport::deadline_monitor::MonitorConfig;
    use crate::transport::deadline_timing::ArmedDeadline;
    use crate::transport::inbound::InboundDispatch;
    use crate::transport::metadata::CoherentDeadline;
    use crate::transport::mode::{RuntimeCore, TransportSetup};
    use crate::transport::qos::{Qos, QosSupport};
    use crate::transport::{
        BindingRoute, DeadlineTimingReport, Envelope, InboundFrame, RuntimePort,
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
        fn prepare_route(
            &mut self,
            _: &RouteDeclaration<'_>,
        ) -> Result<PreparedRoute, BindingRefusal> {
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
        fn decode(
            &self,
            _: PayloadEncoding,
            bytes: &[u8],
            into: &mut u32,
        ) -> Result<(), WireError> {
            *into = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
            Ok(())
        }
    }

    // Remaining bytes, read from a refused oversize probe; refusal reserves nothing.
    fn remaining(memory: &crate::memory::StartupMemory) -> usize {
        match memory.bytes(1 << 40) {
            Err(crate::memory::StartupError::MemoryExhausted { remaining, .. }) => remaining,
            other => panic!("unexpected probe outcome {other:?}"),
        }
    }

    // Measurement on host (64-bit) layouts, recorded per phase. It cannot be
    // used as a 32-bit target arena proof; see the package REPORT for limits.
    #[test]
    fn worker_control_setup_flow_arena_use_on_host_layouts() {
        static REGION: StartupRegion<{ 1 << 16 }> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let total = remaining(&memory);
        let mut last = total;
        let mut phase = |name: &str, memory: &crate::memory::StartupMemory| {
            let now = remaining(memory);
            std::println!(
                "fixture-arena-model phase={name} bytes={} cumulative={}",
                last - now,
                total - now
            );
            last = now;
        };
        let setup = TransportSetup::handoff_on(&memory, &NATIVE, NullBinding).unwrap();
        phase("handoff_on", &memory);
        // Same-shape stand-in for the MCU worker's permanent service Node.
        let _node = memory
            .place(core::mem::MaybeUninit::<[u64; 9]>::uninit())
            .unwrap();
        phase("worker_node_standin", &memory);
        let uri = UUri::try_from_wire_parts("local", 0x10001, 1, 0x8001).unwrap();
        let subscriber = Subscriber::<u32>::on(&setup, uri)
            .wire(U32Wire)
            .qos(Qos::DEFAULT.with_depth(1))
            .max_held(1)
            .max_peers(1)
            .build()
            .unwrap();
        phase("subscriber_build", &memory);
        // Observed stand-in (one &dyn plus one AtomicU32), rx table and core.
        let _observer = memory
            .place(core::mem::MaybeUninit::<[usize; 3]>::uninit())
            .unwrap();
        let _rx = memory
            .place(core::mem::MaybeUninit::<[&'static dyn InboundDispatch; 1]>::uninit())
            .unwrap();
        let _core = memory
            .place(core::mem::MaybeUninit::<RuntimeCore>::uninit())
            .unwrap();
        let config = MonitorConfig::new(5_000_000, 0).unwrap();
        let _armed = memory
            .place(ArmedDeadline {
                monitor: CoherentDeadline::try_new(config, 0).unwrap(),
                report: DeadlineTimingReport::pending(None),
            })
            .unwrap();
        phase("fixture_slots_and_armed_deadline", &memory);
        let runtime = setup.enter_runtime().unwrap();
        let _id = subscriber.activate(&runtime).unwrap().route_id();
        // Entering runtime sealed the memory; seal() reports the final total.
        let report = memory.seal();
        std::println!(
            "fixture-arena-model phase=enter_runtime bytes={} cumulative={}",
            report.used - (total - last),
            report.used
        );
        std::println!(
            "fixture-arena-model used={} fixture_capacity=6144",
            report.used
        );
    }

    // ARENA-001 exact-planner input: the ordered placement trace of the same
    // fixture flow (stand-ins at the Node/Observed positions). The planner
    // replays it with the exact 32-bit target layouts; this test only records.
    #[test]
    fn worker_control_setup_flow_placement_trace() {
        use crate::memory::placement_trace;
        static REGION: StartupRegion<{ 1 << 16 }> = StartupRegion::new();
        placement_trace::start();
        let memory = REGION.claim().unwrap();
        let setup = TransportSetup::handoff_on(&memory, &NATIVE, NullBinding).unwrap();
        let _node = memory
            .place(core::mem::MaybeUninit::<[u64; 9]>::uninit())
            .unwrap();
        let uri = UUri::try_from_wire_parts("local", 0x10001, 1, 0x8001).unwrap();
        let subscriber = Subscriber::<u32>::on(&setup, uri)
            .wire(U32Wire)
            .qos(Qos::DEFAULT.with_depth(1))
            .max_held(1)
            .max_peers(1)
            .build()
            .unwrap();
        let _observer = memory
            .place(core::mem::MaybeUninit::<[usize; 3]>::uninit())
            .unwrap();
        let _rx = memory
            .place(core::mem::MaybeUninit::<[&'static dyn InboundDispatch; 1]>::uninit())
            .unwrap();
        let _core = memory
            .place(core::mem::MaybeUninit::<RuntimeCore>::uninit())
            .unwrap();
        let config = MonitorConfig::new(5_000_000, 0).unwrap();
        let _armed = memory
            .place(ArmedDeadline {
                monitor: CoherentDeadline::try_new(config, 0).unwrap(),
                report: DeadlineTimingReport::pending(None),
            })
            .unwrap();
        let runtime = setup.enter_runtime().unwrap();
        let _id = subscriber.activate(&runtime).unwrap().route_id();
        let report = memory.seal();
        let trace = placement_trace::take();
        let base = placement_trace::region_base(&REGION);
        std::println!(
            "fixture-arena-trace base_mod16={} used={} entries={}",
            base % 16,
            report.used,
            trace.len()
        );
        for (i, e) in trace.iter().enumerate() {
            std::println!(
                "fixture-arena-trace i={i} kind={} size={} align={} count={} offset={} type={}",
                e.kind,
                e.elem_size,
                e.align,
                e.count,
                e.addr - base,
                e.type_name
            );
        }
    }
}
