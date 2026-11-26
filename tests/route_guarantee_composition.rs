/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! Route guarantees composed over every contributor, from a consumer's side
//! (PAIR-02, PAIR-03, PAIR-05, CALLBACK-002, R3-G01).
//!
//! The core's unit tests decide each contributor's state. This binary uses the
//! facade only: a binding that declares how it releases frames, through
//! `PreparedRoute::with_resources`; a native route refusing a release that can
//! wait; the transport-wide pump beside a native route, serving native response
//! routes only (R4-02); whole-route requirements refused on RPC and carrier
//! routes before anything is taken; hooks delivered only after the pass that
//! recorded them, and on a transport with a native receive route only by the
//! explicit delivery operation (R4-01); and the reports read without heap use.

// Auto-discovered: gated on the features `two_mode_release_order` requires.
#![cfg(all(
    feature = "test-util",
    feature = "zero-copy-transport",
    feature = "native-identity"
))]
#![allow(clippy::indexing_slicing, clippy::wildcard_enum_match_arm)]

use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use up_rust::heap_guard::{observe, HeapGuard, Scope};
use up_rust::startup::LEAKED_HEAP_REGIONS;
use up_rust::test_util::lending::{
    LendFrame, LendTx, LendingBus, LendingParticipant, RunningLender,
};
use up_rust::test_util::wires::{DoorState, DoorWire};
use up_rust::test_util::TestClock;
use up_rust::transport::wake::{RouteWake, WakeEvent};
use up_rust::transport::{
    BindingResources, Contributor, ContributorState, Failure, FrameRelease, GuaranteeBasis,
    GuaranteeState, InputDisposition, PolicyFact, ResourcePolicy, SetupUsability, ValueGuarantee,
    ValueGuarantees, Waiting,
};
use up_rust::two_mode::*;
use up_rust::{
    NativeProfile, NativeProfileAgreement, PayloadEncoding, StablePayloadExt, StaticUriProvider,
    UEntityId, UUri,
};

#[global_allocator]
static ALLOCATOR: HeapGuard = HeapGuard::new(std::alloc::System);

/// Long enough to outlast every call that is not meant to expire.
const TTL: Duration = Duration::from_secs(3600);
const METHOD: u16 = 0x0001;

const GUARANTEES: [ValueGuarantee; 4] = [
    ValueGuarantee::NoPanicDestruction,
    ValueGuarantee::NonWaitingRelease,
    ValueGuarantee::NonWaitingAcquisition,
    ValueGuarantee::RecoverableAllocation,
];

/// A frame release that never waits and cannot panic. A declaration, not evidence.
static INLINE_NEVER: BindingResources = BindingResources::new(FrameRelease::Inline {
    wait: PolicyFact::Stated(Waiting::Never),
    failure: PolicyFact::Stated(Failure::Never),
})
.with_record("tests/route_guarantee_composition.rs: INLINE_NEVER");

/// A frame release that never waits but can panic.
static INLINE_MAY_PANIC: BindingResources = BindingResources::new(FrameRelease::Inline {
    wait: PolicyFact::Stated(Waiting::Never),
    failure: PolicyFact::Stated(Failure::MayPanic),
})
.with_record("tests/route_guarantee_composition.rs: INLINE_MAY_PANIC");

/// A frame release that can wait on the binding's own lock.
static INLINE_WAITING: BindingResources = BindingResources::new(FrameRelease::Inline {
    wait: PolicyFact::Stated(Waiting::MayWait("the test binding's release lock")),
    failure: PolicyFact::Stated(Failure::Never),
})
.with_record("tests/route_guarantee_composition.rs: INLINE_WAITING");

/// The binding's own allocation for a route: acquisition can wait.
static ACQUISITION_WAITS: ResourcePolicy =
    ResourcePolicy::undeclared("test binding: acquisition", "test")
        .with_acquisition(Waiting::MayWait("the test binding's acquisition lock"));

/// R4-02's counterexample: a heap-free release declared never to wait or
/// panic, beside a binding acquisition that can wait. Source4 admitted a route
/// declaring this into a pump pass that serves a native response route.
static RELEASE_NEVER_ACQUISITION_WAITS: BindingResources =
    BindingResources::new(FrameRelease::Inline {
        wait: PolicyFact::Stated(Waiting::Never),
        failure: PolicyFact::Stated(Failure::Never),
    })
    .with_allocation(&ACQUISITION_WAITS)
    .with_record("tests/route_guarantee_composition.rs: RELEASE_NEVER_ACQUISITION_WAITS");

fn entity(authority: &str, type_id: u16) -> StaticUriProvider {
    StaticUriProvider::for_entity(authority, UEntityId::first_instance(type_id), 1).expect("uri")
}

fn memory() -> StartupMemory {
    StartupMemory::from_source(&LEAKED_HEAP_REGIONS, 64 * 1024).expect("memory")
}

fn door(id: u32, open: u8) -> DoorState {
    DoorState { id, open }
}

fn client_uri() -> UUri {
    entity("door", 1).get_source_uri()
}

fn method_uri() -> UUri {
    entity("door", 2).get_resource_uri(METHOD)
}

fn topic() -> UUri {
    entity("door", 3).get_resource_uri(0x8001)
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, up_rust::StablePayload, up_rust::StablePayloadInit,
)]
#[repr(C)]
#[stable_payload(type_name = "uprotocol.test.CompositionDoor")]
struct NativeDoor {
    id: u32,
    open: u32,
}

fn native_agreement() -> &'static NativeAgreement {
    let profile = NativeProfile::new(
        "route-guarantee-composition",
        1,
        PayloadEncoding::private_use(0xF778),
        [NativeDoor::native_representation()],
    )
    .expect("profile");
    let agreement = NativeProfileAgreement::new(std::sync::Arc::new(profile.clone()), &profile)
        .expect("agreement");
    native_agreement_table(&agreement)
}

// ------------------------------------------------------------- the probes

thread_local! {
    /// Binding receive calls made on this thread.
    static RECEIVES: Cell<usize> = const { Cell::new(0) };
    /// Those made on a route the binding prepared as serialized.
    static SERIALIZED_RECEIVES: Cell<usize> = const { Cell::new(0) };
    /// The binding routes `Declaring` prepared as native, on this thread.
    static NATIVE_ROUTES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// Wake hooks run on this thread.
    static HOOKS: Cell<usize> = const { Cell::new(0) };
    /// The receive count when the first of them ran.
    static FIRST_HOOK_AT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Resets the counters; the record of native routes is kept for the setup.
fn reset_probes() {
    RECEIVES.with(|count| count.set(0));
    SERIALIZED_RECEIVES.with(|count| count.set(0));
    HOOKS.with(|count| count.set(0));
    FIRST_HOOK_AT.with(|at| at.set(None));
}

/// Forgets the native routes of an earlier setup on this thread.
fn forget_native_routes() {
    NATIVE_ROUTES.with(|routes| routes.borrow_mut().clear());
}

/// Counts one binding receive call on `route`.
fn count_receive(route: BindingRoute) {
    RECEIVES.with(|count| count.set(count.get() + 1));
    if !NATIVE_ROUTES.with(|routes| routes.borrow().contains(&route.0)) {
        SERIALIZED_RECEIVES.with(|count| count.set(count.get() + 1));
    }
}

fn receives() -> usize {
    RECEIVES.with(Cell::get)
}

fn serialized_receives() -> usize {
    SERIALIZED_RECEIVES.with(Cell::get)
}

fn hooks() -> usize {
    HOOKS.with(Cell::get)
}

fn first_hook_at() -> Option<usize> {
    FIRST_HOOK_AT.with(Cell::get)
}

/// The wake hook: a plain `fn`, as `up-rust-tokio`'s is. Hooks run in the
/// caller's context, so a thread-local sees them.
fn hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        HOOKS.with(|count| count.set(count.get() + 1));
        let seen = receives();
        FIRST_HOOK_AT.with(|at| {
            if at.get().is_none() {
                at.set(Some(seen));
            }
        });
    }
}

/// The in-memory lending binding, declaring `resources` for each serialized
/// route and `native` for each native route it prepares, recording which
/// routes are native, and counting its receive calls per class.
struct Declaring {
    inner: LendingParticipant,
    resources: Option<&'static BindingResources>,
    native: Option<&'static BindingResources>,
}

struct DeclaringRunning {
    inner: RunningLender,
}

impl BindingSetup for Declaring {
    type Running = DeclaringRunning;

    fn name(&self) -> &'static str {
        "declaring-lender"
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn qos_support(&self, kind: RouteKind) -> QosSupport {
        self.inner.qos_support(kind)
    }

    fn prepare_route(
        &mut self,
        route: &RouteDeclaration<'_>,
    ) -> Result<PreparedRoute, BindingRefusal> {
        let prepared = self.inner.prepare_route(route)?;
        if route.native {
            NATIVE_ROUTES.with(|routes| routes.borrow_mut().push(prepared.route.0));
        }
        let declared = if route.native {
            self.native
        } else {
            self.resources
        };
        Ok(match declared {
            Some(resources) => prepared.with_resources(resources),
            None => prepared,
        })
    }

    fn into_running(self, port: RuntimePort) -> Result<DeclaringRunning, BindingRefusal> {
        Ok(DeclaringRunning {
            inner: self.inner.into_running(port)?,
        })
    }
}

impl LendingRuntime for DeclaringRunning {
    type Tx<'a> = LendTx<'a>;
    type Rx = LendFrame;

    fn loan(&self, route: BindingRoute, layout: TxFrameLayout) -> Result<LendTx<'_>, LoanError> {
        self.inner.loan(route, layout)
    }

    fn publish<'a>(
        &'a self,
        route: BindingRoute,
        frame: InitializedTx<LendTx<'a>>,
    ) -> Result<SendReport, SendError> {
        self.inner.publish(route, frame)
    }

    fn receive(&self, route: BindingRoute) -> Option<LendFrame> {
        count_receive(route);
        self.inner.receive(route)
    }

    fn receive_bounded(&self, route: BindingRoute, budget: &ReceiveBudget) -> Option<LendFrame> {
        count_receive(route);
        self.inner.receive_bounded(route, budget)
    }

    fn has_capacity(&self, route: BindingRoute) -> bool {
        self.inner.has_capacity(route)
    }
}

fn declaring(
    bus: LendingBus,
    peer: u64,
    resources: Option<&'static BindingResources>,
) -> TransportSetup {
    declaring_split(bus, peer, resources, resources)
}

/// As [`declaring`], with a separate declaration for native routes.
fn declaring_split(
    bus: LendingBus,
    peer: u64,
    resources: Option<&'static BindingResources>,
    native: Option<&'static BindingResources>,
) -> TransportSetup {
    TransportSetup::lending_in(
        &memory(),
        Declaring {
            inner: bus.participant(peer),
            resources,
            native,
        },
    )
    .expect("setup")
}

// ------------------------------------------------------------- the tests

/// R3-G01: a native route admits no frame release that can wait. A binding
/// declaring one is refused by name once it has prepared the route, with the
/// wire retained and the setup to be discarded. The same declaration on a
/// serialized route is admitted for ordinary use, and for the value-scope
/// requirement, which covers the decoded values only; the route's report shows
/// the binding contradicting the whole-route release guarantee.
#[test]
#[allow(
    clippy::err_expect,
    reason = "expect_err would change the failure message: it adds the Ok value's Debug output"
)]
fn a_native_route_refuses_a_waiting_release_that_a_serialized_route_reports() {
    let bus = LendingBus::new();
    let native = declaring(bus, 1, Some(&INLINE_WAITING));
    let refused = Subscriber::<NativeDoor>::on(&native, topic())
        .wire(NativeWire::new(native_agreement()))
        .try_build()
        .err()
        .expect("a native route with a waiting release is refused");
    match refused.error() {
        StartupError::BindingReleaseRefused {
            route,
            binding,
            reason,
        } => {
            assert_eq!(route.direction, RouteDirection::Receive);
            assert_eq!(*binding, "declaring-lender");
            assert!(reason.contains("native"), "{reason}");
        }
        other => panic!("not named: {other}"),
    }
    let disposition = refused.disposition();
    assert_eq!(disposition.input, InputDisposition::Retained);
    assert!(disposition.binding_prepared && !disposition.values_destroyed);
    assert_eq!(disposition.setup, SetupUsability::MustDiscard);
    assert!(refused.into_builder().is_none());
    assert!(
        native.enter_runtime().is_err(),
        "a prepared binding route has no rollback"
    );
    // Nor a release stated to panic, whatever its wait.
    let panicking = declaring(bus, 3, Some(&INLINE_MAY_PANIC));
    let refused = Subscriber::<NativeDoor>::on(&panicking, topic())
        .wire(NativeWire::new(native_agreement()))
        .try_build()
        .err()
        .expect("a native route with a panicking release is refused");
    assert!(
        matches!(refused.error(), StartupError::BindingReleaseRefused { reason, .. } if reason.contains("panic")),
        "{:?}",
        refused.error()
    );

    let serialized = declaring(bus, 2, Some(&INLINE_WAITING));
    let subscriber = Subscriber::<DoorState>::on(&serialized, topic())
        .wire(DoorWire)
        .require_value_guarantee(ValueGuarantee::NonWaitingRelease)
        .build()
        .expect("DoorState has no drop glue: its values release nothing");
    let runtime = serialized.enter_runtime().expect("runtime");
    let _subscriber = subscriber.activate(&runtime).expect("activate");
    assert_eq!(runtime.routes().len(), 1);
    let report = &runtime.routes()[0];
    assert_eq!(report.binding_resources, Some(&INLINE_WAITING));
    assert!(report
        .allocation
        .admitted(ValueGuarantee::NonWaitingRelease));
    let release = report.route_guarantee(ValueGuarantee::NonWaitingRelease);
    assert_eq!(
        release.state,
        GuaranteeState::Contradicted("the test binding's release lock")
    );
    assert_eq!(
        release.blocking.map(|state| state.contributor),
        Some(Contributor::Binding)
    );
    assert!(!release.required && !release.admitted());
    // A release declared panic-free leaves the configuration to decide.
    let panic_free = report.route_guarantee(ValueGuarantee::NoPanicDestruction);
    assert_eq!(panic_free.state, GuaranteeState::Unestablished);
    assert_eq!(
        panic_free.blocking.map(|state| state.contributor),
        Some(Contributor::Configuration)
    );
    let counts = runtime
        .guarantee_summary()
        .counts
        .into_iter()
        .find(|counts| counts.guarantee == ValueGuarantee::NonWaitingRelease)
        .expect("counted");
    assert_eq!(
        (
            counts.value_required,
            counts.value_admitted,
            counts.route_required,
            counts.route_contradicted
        ),
        (1, 1, 0, 1)
    );
}

/// Which native route shares the client's transport in the pump test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beside {
    Nothing,
    /// A native subscriber: a typed route the pump never serves.
    NativeSubscriber,
    /// A native RPC client: a response route the pump serves.
    NativeClient,
}

/// CALLBACK-002 and R4-02: where the transport-wide pump serves a native
/// response route, the pass is work that route shares, so it serves native
/// response routes only. A serialized response route is never pulled there,
/// whatever its binding declares: no declaration, a release that can panic, a
/// release declared never to wait or panic (which source4 admitted), or such a
/// release beside a binding acquisition that can wait (R4-02's
/// counterexample). The skipped route is left to its own operations: each
/// call's own poll still takes its response, and the waiting acquisition is
/// reported. A native route the pump never serves (a subscriber) does not
/// share the pass, and a pass that serves no native response route serves
/// every response route; its completions' hooks then run after the pass's
/// last binding receive, never inside it. The binding's arrival readiness for
/// the one route records a wake request for its waiting calls and runs no hook
/// (R5-01): the pass that serves no native route delivers them after it, and
/// beside a native response route the explicit delivery does. (Renamed by source5 from
/// `the_pump_serves_a_serialized_response_route_beside_a_native_one_only_when_declared_safe`,
/// whose `INLINE_NEVER` case expected 2.)
#[test]
fn the_pump_never_serves_a_serialized_response_route_beside_a_native_response_route() {
    for (beside, resources, pumped) in [
        (Beside::Nothing, None, 2),
        (Beside::NativeSubscriber, None, 2),
        (Beside::NativeClient, None, 0),
        (Beside::NativeClient, Some(&INLINE_MAY_PANIC), 0),
        (Beside::NativeClient, Some(&INLINE_NEVER), 0),
        (
            Beside::NativeClient,
            Some(&RELEASE_NEVER_ACQUISITION_WAITS),
            0,
        ),
    ] {
        reset_probes();
        forget_native_routes();
        let case = format!("beside: {beside:?}, binding: {resources:?}");
        let bus = LendingBus::new();
        // Native routes declare a release that never waits or panics, so the
        // native client is admitted whatever the serialized routes declare.
        let a = declaring_split(bus, 1, resources, resources.map(|_| &INLINE_NEVER));
        let b = TransportSetup::lending_in(&memory(), bus.participant(2)).expect("setup");
        let native_subscriber = (beside == Beside::NativeSubscriber).then(|| {
            Subscriber::<NativeDoor>::on(&a, topic())
                .wire(NativeWire::new(native_agreement()))
                .build()
                .expect("a native subscriber")
        });
        let native_client = (beside == Beside::NativeClient).then(|| {
            RpcClient::<NativeDoor, NativeDoor>::on(
                &a,
                &entity("door", 1),
                entity("door", 4).get_resource_uri(METHOD),
            )
            .wire(NativeWire::new(native_agreement()))
            .max_in_flight(1)
            .ttl(TTL)
            .build()
            .expect("a native client")
        });
        let client = RpcClient::<DoorState, DoorState>::on(&a, &entity("door", 1), method_uri())
            .wire(DoorWire)
            .max_in_flight(2)
            .ttl(TTL)
            .build()
            .expect("client");
        let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
            .wire(DoorWire)
            .clients(std::slice::from_ref(&client_uri()))
            .build()
            .expect("server");
        let a_runtime = a.enter_runtime().expect("runtime");
        let b_runtime = b.enter_runtime().expect("runtime");
        let _native_subscriber: Option<Subscriber<NativeDoor, InPlace>> =
            native_subscriber.map(|native| native.activate(&a_runtime).expect("activate"));
        let _native_client: Option<RpcClient<NativeDoor, NativeDoor, InPlace>> =
            native_client.map(|native| native.activate(&a_runtime).expect("activate"));
        let client = client.activate(&a_runtime).expect("activate");
        let server = server.activate(&b_runtime).expect("activate");
        if resources
            .is_some_and(|declared| std::ptr::eq(declared, &RELEASE_NEVER_ACQUISITION_WAITS))
        {
            assert!(
                a_runtime.routes().iter().any(|report| {
                    report
                        .route_guarantee(ValueGuarantee::NonWaitingAcquisition)
                        .state
                        == GuaranteeState::Contradicted("the test binding's acquisition lock")
                }),
                "{case}: the serialized routes report the binding's waiting acquisition"
            );
        }

        let mut calls = [1, 2].map(|id| {
            let call = client.invoke(&door(id, 0)).expect("a slot");
            call.__wake()
                .expect("the call's waker cell")
                .install_hook(hook);
            call
        });
        for _ in 0..2 {
            let request = server.try_recv().expect("receive").expect("a request");
            let id = request.id;
            request.respond(&door(id + 100, 1)).expect("respond");
        }
        assert_eq!(
            hooks(),
            0,
            "{case}: each arrival's readiness report recorded its wakes and ran no hook (R5-01)"
        );
        assert!(
            a_runtime.deferred_wakes_pending(),
            "{case}: the readiness requests are recorded for delivery"
        );
        reset_probes();
        assert_eq!(a_runtime.pump(), pumped, "{case}");
        if pumped == 0 {
            assert_eq!(
                serialized_receives(),
                0,
                "{case}: no serialized route was pulled inside the pass"
            );
            assert!(
                receives() >= 1,
                "{case}: the pass pulled the native response route"
            );
            assert_eq!(hooks(), 0, "{case}: nothing was delivered, so no hook ran");
            // The two calls' requests and the route's own (hookless) cell.
            assert!(
                a_runtime.deliver_deferred_wakes() >= 2,
                "{case}: the explicit delivery consumes the recorded readiness"
            );
            assert_eq!(
                hooks(),
                2,
                "{case}: each call's hook ran once, in the delivery"
            );
        } else {
            assert_eq!(hooks(), 2, "{case}: each completion's hook ran once");
            assert!(receives() >= 2, "{case}: both frames were received");
            assert_eq!(
                serialized_receives(),
                receives(),
                "{case}: no native response route shares this pass"
            );
            assert_eq!(
                first_hook_at(),
                Some(receives()),
                "{case}: the first hook ran after the pass's last binding receive"
            );
            assert_eq!(
                a_runtime.deliver_deferred_wakes(),
                0,
                "{case}: delivered once"
            );
        }
        for (call, id) in calls.iter_mut().zip([1_u32, 2]) {
            let reply = call
                .try_response()
                .expect("poll")
                .expect("the call's own poll takes its response");
            assert_eq!(reply.id, id + 100, "{case}");
        }
    }
}

/// CALLBACK-002: a service pass records an expired call's wake request and runs
/// no hook; `service` delivers it after the pass, once.
#[test]
fn service_delivers_an_expiry_hook_once_after_its_pass() {
    reset_probes();
    let clock = TestClock::leak(1_000, 1_000_000);
    let bus = LendingBus::new();
    let a = TransportSetup::lending_on(
        &memory(),
        clock,
        Declaring {
            inner: bus.participant(1),
            resources: None,
            native: None,
        },
    )
    .expect("setup");
    let b = TransportSetup::lending_in(&memory(), bus.participant(2)).expect("setup");
    let client = RpcClient::<DoorState, DoorState>::on(&a, &entity("door", 1), method_uri())
        .wire(DoorWire)
        .max_in_flight(1)
        .ttl(Duration::from_millis(5))
        .build()
        .expect("client");
    let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&client_uri()))
        .build()
        .expect("server");
    let runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let client = client.activate(&runtime).expect("activate");
    let _server = server.activate(&b_runtime).expect("activate");
    let mut call = client.invoke(&door(1, 0)).expect("a slot");
    call.__wake()
        .expect("the call's waker cell")
        .install_hook(hook);
    assert_eq!(
        runtime.deliver_deferred_wakes(),
        0,
        "nothing is recorded yet"
    );
    clock.advance_ns(10_000_000);
    let _ = runtime.service();
    assert_eq!(hooks(), 1, "the expiry's hook ran once, after the pass");
    assert_eq!(
        runtime.deliver_deferred_wakes(),
        0,
        "and is not delivered again"
    );
    assert!(matches!(call.try_response(), Err(CallError::TimedOut)));
}

// ------------------------------------------- R4-01: the delivery boundary

thread_local! {
    /// The second serialized call, which the first call's hook ends.
    static SECOND: RefCell<Option<Call<DoorState>>> = const { RefCell::new(None) };
    /// The third serialized call, which the first call's hook polls.
    static THIRD: RefCell<Option<Call<DoorState>>> = const { RefCell::new(None) };
    /// Clear events the second call's hook saw.
    static SECOND_CLEARED: Cell<usize> = const { Cell::new(0) };
    /// Whether the first call's hook saw the third call timed out when it polled it.
    static THIRD_POLL: Cell<Option<bool>> = const { Cell::new(None) };
    /// Wakes a native call's hook saw.
    static NATIVE_WAKES: Cell<usize> = const { Cell::new(0) };
    /// Whether the panicking hook has panicked yet.
    static PANICKED: Cell<bool> = const { Cell::new(false) };
}

/// The first call's hook, on its wake: ends the second call (a distinct owned
/// call), polls the third, allocates and frees a box, and waits a bounded
/// moment. None of that may run inside work a native route shares.
fn ending_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        HOOKS.with(|count| count.set(count.get() + 1));
        SECOND.with(|second| drop(second.borrow_mut().take()));
        THIRD.with(|third| {
            if let Some(call) = third.borrow_mut().as_mut() {
                let timed_out = matches!(call.try_response(), Err(CallError::TimedOut));
                THIRD_POLL.with(|poll| poll.set(Some(timed_out)));
            }
        });
        drop(std::hint::black_box(Box::new([0_u8; 64])));
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The second call's hook: observes that its owner was finished.
fn observing_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Clear {
        SECOND_CLEARED.with(|count| count.set(count.get() + 1));
    }
}

/// A native call's hook: counts wakes.
fn native_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        NATIVE_WAKES.with(|count| count.set(count.get() + 1));
    }
}

/// R4-01: on a transport with a native receive route, `service` and `wait`
/// serve that route too, and beside a native response route so does `pump`;
/// they run no caller hook and record each request. So an expiry hook that ends
/// a distinct owned call, allocates and frees, waits and reenters the SDK never
/// runs inside work a native route shares: those calls use no heap. The
/// explicit `deliver_deferred_wakes` runs it once, in the caller's context, and
/// every effect, the second call's end included, is that call's. Beside a
/// native subscriber only, the pump serves no native route and delivers after
/// its pass, as on a serialized transport. A native call's recorded request is
/// delivered by the explicit delivery too, once, in that call's context and never
/// inside a pass (R5-01); its own poll sees its expiry. The wait uses a zero
/// budget because the test clock never advances by itself: one pass is the
/// bounded observation. Abort is covered by source proof only.
#[test]
fn shared_passes_beside_a_native_route_leave_hooks_to_the_explicit_delivery() {
    for beside in [Beside::NativeSubscriber, Beside::NativeClient] {
        reset_probes();
        forget_native_routes();
        SECOND_CLEARED.with(|count| count.set(0));
        THIRD_POLL.with(|poll| poll.set(None));
        NATIVE_WAKES.with(|count| count.set(0));
        let case = format!("beside: {beside:?}");
        let clock = TestClock::leak(1_000, 1_000_000);
        let bus = LendingBus::new();
        let a = TransportSetup::lending_on(
            &memory(),
            clock,
            Declaring {
                inner: bus.participant(1),
                resources: None,
                native: None,
            },
        )
        .expect("setup");
        let b = TransportSetup::lending_in(&memory(), bus.participant(2)).expect("setup");
        let native_subscriber = (beside == Beside::NativeSubscriber).then(|| {
            Subscriber::<NativeDoor>::on(&a, topic())
                .wire(NativeWire::new(native_agreement()))
                .build()
                .expect("an unhooked native subscriber")
        });
        let native_client = (beside == Beside::NativeClient).then(|| {
            RpcClient::<NativeDoor, NativeDoor>::on(
                &a,
                &entity("door", 1),
                entity("door", 4).get_resource_uri(METHOD),
            )
            .wire(NativeWire::new(native_agreement()))
            .max_in_flight(1)
            .ttl(Duration::from_millis(5))
            .build()
            .expect("a native client")
        });
        let native_server = (beside == Beside::NativeClient).then(|| {
            RpcServer::<NativeDoor, NativeDoor>::on(&b, &entity("door", 4), METHOD)
                .wire(NativeWire::new(native_agreement()))
                .clients(std::slice::from_ref(&client_uri()))
                .build()
                .expect("a native server")
        });
        let client = RpcClient::<DoorState, DoorState>::on(&a, &entity("door", 1), method_uri())
            .wire(DoorWire)
            .max_in_flight(3)
            .ttl(Duration::from_millis(5))
            .build()
            .expect("client");
        let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
            .wire(DoorWire)
            .clients(std::slice::from_ref(&client_uri()))
            .build()
            .expect("server");
        let runtime = a.enter_runtime().expect("runtime");
        let b_runtime = b.enter_runtime().expect("runtime");
        let _native_subscriber: Option<Subscriber<NativeDoor, InPlace>> =
            native_subscriber.map(|native| native.activate(&runtime).expect("activate"));
        let native_client: Option<RpcClient<NativeDoor, NativeDoor, InPlace>> =
            native_client.map(|native| native.activate(&runtime).expect("activate"));
        let _native_server: Option<RpcServer<NativeDoor, NativeDoor, InPlace>> =
            native_server.map(|native| native.activate(&b_runtime).expect("activate"));
        let client = client.activate(&runtime).expect("activate");
        let _server = server.activate(&b_runtime).expect("activate");

        let mut first = client.invoke(&door(1, 0)).expect("a slot");
        first
            .__wake()
            .expect("the call's waker cell")
            .install_hook(ending_hook);
        let second = client.invoke(&door(2, 0)).expect("a slot");
        second
            .__wake()
            .expect("the call's waker cell")
            .install_hook(observing_hook);
        SECOND.with(|slot| *slot.borrow_mut() = Some(second));
        let third = client.invoke(&door(3, 0)).expect("a slot");
        THIRD.with(|slot| *slot.borrow_mut() = Some(third));
        let mut native_call = native_client.map(|native| {
            let call = native
                .invoke_in_place(|init| init.into_initializer().id(9).open(0).finish())
                .expect("the native slot");
            call.__wake()
                .expect("the native call's waker cell")
                .install_hook(native_hook);
            call
        });
        clock.advance_ns(10_000_000);

        let (_, report) = observe(Scope::Enrolled, || runtime.service());
        report.assert_no_heap(&format!("{case}: service records and delivers nothing"));
        assert_eq!(hooks(), 0, "{case}: no hook ran inside service");
        assert_eq!(
            SECOND_CLEARED.with(Cell::get),
            0,
            "{case}: the second call was not ended inside service"
        );

        let token = runtime.wait_token();
        let (_, report) = observe(Scope::Enrolled, || runtime.wait(token, Duration::ZERO));
        report.assert_no_heap(&format!("{case}: wait records and delivers nothing"));
        assert_eq!(hooks(), 0, "{case}: no hook ran inside wait");

        let serialized_before = serialized_receives();
        let (pumped, report) = observe(Scope::Enrolled, || runtime.pump());
        assert_eq!(pumped, 0, "{case}: no response arrived");
        match beside {
            Beside::NativeClient => {
                report.assert_no_heap(&format!(
                    "{case}: a pump serving a native response route delivers nothing"
                ));
                assert_eq!(hooks(), 0, "{case}: no hook ran inside the pump");
                assert_eq!(
                    serialized_receives(),
                    serialized_before,
                    "{case}: the skipped serialized route was not pulled"
                );
            }
            _ => {
                assert_eq!(
                    hooks(),
                    1,
                    "{case}: a pump that served no native route delivers after its pass"
                );
                assert_eq!(
                    SECOND_CLEARED.with(Cell::get),
                    1,
                    "{case}: the hook ended the second call in that delivery"
                );
                let counts = report.counts();
                assert!(
                    counts.allocations >= 1 && counts.deallocations >= 1,
                    "{case}: the hook's own heap use, in the pump's delivery: {report}"
                );
            }
        }

        let (delivered, report) = observe(Scope::Enrolled, || runtime.deliver_deferred_wakes());
        match beside {
            Beside::NativeClient => {
                assert!(
                    delivered >= 1,
                    "{case}: the explicit delivery consumed the recorded requests"
                );
                assert_eq!(hooks(), 1, "{case}: the first call's hook ran once, here");
                assert_eq!(
                    SECOND_CLEARED.with(Cell::get),
                    1,
                    "{case}: it ended the second call here"
                );
                let counts = report.counts();
                assert!(
                    counts.allocations >= 1 && counts.deallocations >= 1,
                    "{case}: the hook's heap use belongs to the delivery: {report}"
                );
            }
            _ => {
                assert_eq!(delivered, 0, "{case}: the pump already delivered");
                report.assert_no_heap(&format!("{case}: nothing was left to deliver"));
            }
        }
        assert_eq!(
            THIRD_POLL.with(Cell::get),
            Some(true),
            "{case}: the hook's reentrant poll saw the third call's expiry"
        );
        assert!(SECOND.with(|slot| slot.borrow().is_none()), "{case}");
        assert_eq!(
            runtime.deliver_deferred_wakes(),
            0,
            "{case}: each request was delivered once"
        );
        assert_eq!(
            NATIVE_WAKES.with(Cell::get),
            usize::from(beside == Beside::NativeClient),
            "{case}: a native call's recorded request ran once, in the explicit delivery only (R5-01)"
        );
        assert!(
            matches!(first.try_response(), Err(CallError::TimedOut)),
            "{case}: the outcome decided in the pass stands"
        );
        if let Some(call) = native_call.as_mut() {
            assert!(
                matches!(call.try_response(), Err(CallError::TimedOut)),
                "{case}: the native call's own poll sees its expiry"
            );
        }
        drop(native_call);
        THIRD.with(|slot| drop(slot.borrow_mut().take()));
        drop(first);
    }
}

/// Panics on the first wake it is given on this thread, then counts wakes.
fn panicking_once_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        if !PANICKED.with(|panicked| panicked.replace(true)) {
            panic!("intentional hook panic inside deliver_deferred_wakes");
        }
        HOOKS.with(|count| count.set(count.get() + 1));
    }
}

/// R4-01: a hook is caller code and may panic. Inside the explicit delivery a
/// panic unwinds out of that one call; the requests it had not reached stay
/// recorded, and the next delivery runs them. The service pass recorded both
/// requests and ran neither, because a native receive route shares it.
#[test]
fn a_hook_that_panics_in_delivery_leaves_the_other_requests_recorded() {
    reset_probes();
    forget_native_routes();
    PANICKED.with(|panicked| panicked.set(false));
    let clock = TestClock::leak(1_000, 1_000_000);
    let bus = LendingBus::new();
    let a = TransportSetup::lending_on(
        &memory(),
        clock,
        Declaring {
            inner: bus.participant(1),
            resources: None,
            native: None,
        },
    )
    .expect("setup");
    let b = TransportSetup::lending_in(&memory(), bus.participant(2)).expect("setup");
    let native = Subscriber::<NativeDoor>::on(&a, topic())
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native subscriber");
    let client = RpcClient::<DoorState, DoorState>::on(&a, &entity("door", 1), method_uri())
        .wire(DoorWire)
        .max_in_flight(2)
        .ttl(Duration::from_millis(5))
        .build()
        .expect("client");
    let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&client_uri()))
        .build()
        .expect("server");
    let runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let _native: Subscriber<NativeDoor, InPlace> = native.activate(&runtime).expect("activate");
    let client = client.activate(&runtime).expect("activate");
    let _server = server.activate(&b_runtime).expect("activate");
    let mut calls = [1, 2].map(|id| {
        let call = client.invoke(&door(id, 0)).expect("a slot");
        call.__wake()
            .expect("the call's waker cell")
            .install_hook(panicking_once_hook);
        call
    });
    clock.advance_ns(10_000_000);
    let _ = runtime.service();
    assert_eq!(
        hooks(),
        0,
        "the pass recorded both requests and ran neither"
    );
    let unwound = catch_unwind(AssertUnwindSafe(|| runtime.deliver_deferred_wakes()));
    assert!(
        unwound.is_err(),
        "the first delivered hook panicked out of the delivery"
    );
    assert_eq!(hooks(), 0);
    assert_eq!(
        runtime.deliver_deferred_wakes(),
        1,
        "the other call's request stayed recorded for the next delivery"
    );
    assert_eq!(hooks(), 1);
    assert_eq!(
        runtime.deliver_deferred_wakes(),
        0,
        "each request was consumed once"
    );
    for call in &mut calls {
        assert!(matches!(call.try_response(), Err(CallError::TimedOut)));
    }
    let _ = runtime.service();
    assert_eq!(
        hooks(),
        1,
        "the SDK goes on after a hook's panic; nothing new was recorded"
    );
}

/// PAIR-02 and PAIR-05 through the facade: a whole-route requirement on an RPC
/// route is refused by name before anything is taken. The builder comes back,
/// the refusal records that nothing was taken, and the setup stays usable.
#[test]
#[allow(
    clippy::err_expect,
    reason = "expect_err would change the failure message: it adds the Ok value's Debug output"
)]
fn rpc_routes_refuse_a_whole_route_requirement_before_taking_anything() {
    let bus = LendingBus::new();
    let setup = TransportSetup::lending_in(&memory(), bus.participant(1)).expect("setup");
    let client = RpcClient::<DoorState, DoorState>::on(&setup, &entity("door", 1), method_uri())
        .wire(DoorWire)
        .require_route_guarantee(ValueGuarantee::NoPanicDestruction)
        .try_build()
        .err()
        .expect("refused");
    assert!(
        matches!(
            client.error(),
            StartupError::RouteGuaranteeRefused {
                guarantee: ValueGuarantee::NoPanicDestruction,
                contributor: Contributor::Configuration,
                state: GuaranteeState::Unestablished,
                ..
            }
        ),
        "{:?}",
        client.error()
    );
    let returned = client.disposition();
    assert_eq!(returned.input, InputDisposition::Returned);
    assert!(!returned.binding_prepared && !returned.values_destroyed);
    assert_eq!(returned.setup, SetupUsability::Usable);
    assert!(client.into_builder().is_some(), "the builder comes back");

    let server = RpcServer::<DoorState, DoorState>::on(&setup, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&client_uri()))
        .require_route_guarantee(ValueGuarantee::RecoverableAllocation)
        .build();
    assert!(matches!(
        server,
        Err(StartupError::RouteGuaranteeRefused {
            guarantee: ValueGuarantee::RecoverableAllocation,
            ..
        })
    ));
    let record = setup
        .last_refusal()
        .expect("the by-value form records its refusal");
    assert_eq!(record.input, InputDisposition::Destroyed);
    assert!(!record.binding_prepared && !record.values_destroyed);
    assert_eq!(record.setup, SetupUsability::Usable);
    assert!(setup.enter_runtime().is_ok(), "the refusals took nothing");
}

/// PAIR-02 on carrier routes: a whole-route requirement is refused by name
/// before anything is prepared, and the setup stays usable. The routes then
/// report every contributor: the values a carrier never owns, the undeclared
/// binding and the configuration, in that order.
#[test]
fn carrier_forms_refuse_a_route_requirement_and_report_their_contributors() {
    let bus = LendingBus::new();
    let setup = TransportSetup::lending_in(&memory(), bus.participant(1)).expect("setup");
    let filter = topic();
    let carried = [CarriedWire::of(&Wire::<DoorState>::describe(&DoorWire))];
    let route = CarrierRoute::new(&filter, &carried, 64);
    let required = ValueGuarantees::NONE.with(ValueGuarantee::NonWaitingRelease);
    for (direction, refused) in [
        (
            RouteDirection::Receive,
            setup.carrier_ingress_requiring(&route, required).err(),
        ),
        (
            RouteDirection::Send,
            setup.carrier_egress_requiring(&route, required).err(),
        ),
    ] {
        match refused.expect("refused") {
            StartupError::RouteGuaranteeRefused {
                route,
                guarantee,
                contributor,
                state,
            } => {
                assert_eq!(route.direction, direction);
                assert_eq!(guarantee, ValueGuarantee::NonWaitingRelease);
                assert_eq!(contributor, Contributor::Configuration);
                assert_eq!(state, GuaranteeState::Unestablished);
            }
            other => panic!("not named: {other}"),
        }
    }
    let _ingress = setup
        .carrier_ingress_requiring(&route, ValueGuarantees::NONE)
        .expect("an empty set is carrier_ingress");
    let _egress = setup.carrier_egress(&route).expect("egress");
    let runtime = setup
        .enter_runtime()
        .expect("the refusals prepared nothing");
    assert_eq!(runtime.routes().len(), 2);
    for report in runtime.routes() {
        for guarantee in GUARANTEES {
            let states: Vec<ContributorState> = report.contributors(guarantee).collect();
            let order: Vec<Contributor> = states.iter().map(|state| state.contributor).collect();
            assert_eq!(
                order,
                [
                    Contributor::Values,
                    Contributor::Binding,
                    Contributor::Configuration
                ],
                "{guarantee:?}: a carrier names no wire of its own and a heap-free binding no provider"
            );
            assert_eq!(
                states[0].state,
                GuaranteeState::Established(GuaranteeBasis::NoDecodedValues)
            );
            assert_eq!(states[2].state, GuaranteeState::Unestablished);
            assert!(!report.route_guarantee(guarantee).established());
        }
        let release = report.route_guarantee(ValueGuarantee::NoPanicDestruction);
        let blocking = release.blocking.expect("not established");
        assert_eq!(blocking.contributor, Contributor::Binding);
        assert!(
            blocking
                .missing
                .is_some_and(|missing| missing.contains("frame-release")),
            "{blocking:?}"
        );
        let exhaustion = report.route_guarantee(ValueGuarantee::RecoverableAllocation);
        assert_eq!(
            exhaustion.blocking.map(|state| state.contributor),
            Some(Contributor::Configuration),
            "a heap-free binding declares nothing to exhaust"
        );
    }
    let summary = runtime.guarantee_summary();
    assert_eq!((summary.routes, summary.undeclared_bindings), (2, 2));
}

/// PAIR-03: contributors, whole-route states, the startup summary and
/// deferred-wake delivery read fixed reports and run nothing else: no heap
/// operation on the calling thread.
#[test]
fn reports_and_deferred_delivery_use_no_heap() {
    let bus = LendingBus::new();
    let a = declaring(bus, 1, Some(&INLINE_NEVER));
    let b = TransportSetup::lending_in(&memory(), bus.participant(2)).expect("setup");
    let native = Subscriber::<NativeDoor>::on(&a, topic())
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native route");
    let client = RpcClient::<DoorState, DoorState>::on(&a, &entity("door", 1), method_uri())
        .wire(DoorWire)
        .max_in_flight(1)
        .ttl(TTL)
        .build()
        .expect("client");
    let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&client_uri()))
        .build()
        .expect("server");
    let runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let _native: Subscriber<NativeDoor, InPlace> = native.activate(&runtime).expect("activate");
    let _client = client.activate(&runtime).expect("activate");
    let _server = server.activate(&b_runtime).expect("activate");
    let (read, report) = observe(Scope::Enrolled, || {
        let mut read = 0_usize;
        for route in runtime.routes() {
            for guarantee in GUARANTEES {
                read += route.contributors(guarantee).count();
                read += usize::from(route.route_guarantee(guarantee).blocking.is_some());
            }
        }
        read += runtime.guarantee_summary().routes;
        read += runtime.deliver_deferred_wakes();
        read
    });
    report.assert_no_heap("route guarantee reports and deferred-wake delivery");
    assert!(read > runtime.routes().len(), "the reads did work");
}
