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

//! R5-01: the causal boundary between binding reports, native work and caller
//! code, from a consumer's side.
//!
//! A binding may report to the SDK from inside a call the SDK made to it: a
//! receive inside the native-serving pump or a native call's own poll, a
//! publish inside a native send, a frame's release inside a native lease's
//! drop. Each report here is made from exactly there, through a saved
//! `RuntimePort`, to this transport's serialized response route and to another
//! transport's. A serialized call's hook on the reported route destroys a
//! separate owning call (freeing its decoded owning value), reenters the
//! explicit delivery, allocates, frees and waits. The tests bind where each of
//! those effects runs, not only how often: probes taken inside the binding
//! call, right after the reports return, see no hook run and the owning call
//! alive; the hook, the owning value's destructor and the cleared registration
//! all record that they ran in the explicit delivery, outside any binding call.
//! A native route's own wake and clear record and run no hook, and an encoded
//! frame a report delivers is decoded at its take, never inside the report.

// Auto-discovered: gated on the features the native routes need.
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
    LendFrame, LendTx, LendingBus, LendingOptions, LendingParticipant, RunningLender,
};
use up_rust::test_util::wires::{DoorState, DoorWire, DOOR_ENCODING};
use up_rust::transport::wake::{RouteWake, WakeEvent};
use up_rust::two_mode::*;
use up_rust::{
    NativeProfile, NativeProfileAgreement, PayloadEncoding, StablePayloadExt, StaticUriProvider,
    UEntityId, UUri,
};
use up_rust_core::uattributes::UMessageType;

#[global_allocator]
static ALLOCATOR: HeapGuard = HeapGuard::new(std::alloc::System);

/// Long enough to outlast every call in these tests.
const TTL: Duration = Duration::from_secs(3600);
const METHOD: u16 = 0x0001;
/// The transport whose binding reports from inside native work.
const A: u64 = 1;
/// The other transport, reported to across transports.
const B: u64 = 2;
/// A peer no route has seen, for peer reports that fail no call.
const STRANGER: PeerRef = PeerRef {
    peer: 9,
    incarnation: 1,
};

fn entity(authority: &str, type_id: u16) -> StaticUriProvider {
    StaticUriProvider::for_entity(authority, UEntityId::first_instance(type_id), 1).expect("uri")
}

fn memory() -> StartupMemory {
    StartupMemory::from_source(&LEAKED_HEAP_REGIONS, 64 * 1024).expect("memory")
}

fn door(id: u32, open: u8) -> DoorState {
    DoorState { id, open }
}

fn caller(type_id: u16) -> UUri {
    entity("door", type_id).get_source_uri()
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, up_rust::StablePayload, up_rust::StablePayloadInit,
)]
#[repr(C)]
#[stable_payload(type_name = "uprotocol.test.CausalDoor")]
struct NativeDoor {
    id: u32,
    open: u32,
}

fn native_agreement() -> &'static NativeAgreement {
    let profile = NativeProfile::new(
        "causal-boundary",
        1,
        PayloadEncoding::private_use(0xF77A),
        [NativeDoor::native_representation()],
    )
    .expect("profile");
    let agreement = NativeProfileAgreement::new(std::sync::Arc::new(profile.clone()), &profile)
        .expect("agreement");
    native_agreement_table(&agreement)
}

// ------------------------------------------------------- where code runs

/// The operation the test thread is in, set by the test around each call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Idle,
    /// `TransportRuntime::pump` on a transport serving a native response route.
    Pump,
    /// A native call's own poll.
    NativePoll,
    /// A native subscriber's own receive.
    NativeRecv,
    /// A native lease's drop: the SDK releases the binding's frame.
    NativeRelease,
    /// A native publisher's in-place send.
    NativeSend,
    /// A serialized send.
    Send,
    /// `TransportRuntime::deliver_deferred_wakes` on the given transport.
    Deliver(u64),
    /// A route's or call's own poll or take.
    OwnTake,
    /// An owner's drop.
    OwnDrop,
}

/// Where a piece of caller code ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    op: Op,
    /// Inside a call the SDK made to the binding.
    in_binding: bool,
}

/// What a callback sees about its context. `try_with`, so a destructor run
/// during thread teardown does not panic.
fn seen() -> Seen {
    Seen {
        op: OP.try_with(Cell::get).unwrap_or(Op::Idle),
        in_binding: IN_BINDING.try_with(Cell::get).unwrap_or(0) > 0,
    }
}

fn set_op(op: Op) {
    OP.with(|current| current.set(op));
}

/// One binding call the SDK made, for as long as it runs.
struct BindingCall;

impl BindingCall {
    fn enter() -> Self {
        IN_BINDING.with(|depth| depth.set(depth.get() + 1));
        BindingCall
    }
}

impl Drop for BindingCall {
    fn drop(&mut self) {
        let _ = IN_BINDING.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Where a binding reports from, when armed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Point {
    /// Inside `receive` or `receive_bounded` of a native route.
    Receive,
    /// Inside `publish` of a native route.
    Send,
    /// Inside the release of a frame a native route received.
    Release,
}

/// A route a `Reporting` binding prepared. Copy fields only, so lookups at
/// runtime use no heap.
#[derive(Clone, Copy, Debug)]
struct RouteRecord {
    peer: u64,
    binding: BindingRoute,
    inbound: Option<InboundRoute>,
    native: bool,
    kind: Option<UMessageType>,
    encoding: Option<PayloadEncoding>,
}

thread_local! {
    static OP: Cell<Op> = const { Cell::new(Op::Idle) };
    /// Depth of binding calls the SDK made on this thread.
    static IN_BINDING: Cell<u32> = const { Cell::new(0) };
    /// The armed report point, for one transport; taken when it fires.
    static TRIGGER: Cell<Option<(u64, Point)>> = const { Cell::new(None) };
    /// Whether the binding observes the heap around its own reports (when the
    /// test does not observe the whole operation).
    static OBSERVE_REPORTS: Cell<bool> = const { Cell::new(false) };
    /// Routes and ports the `Reporting` bindings saved at setup.
    static ROUTES: RefCell<Vec<RouteRecord>> = const { RefCell::new(Vec::new()) };
    static PORTS: RefCell<Vec<(u64, RuntimePort)>> = const { RefCell::new(Vec::new()) };
    /// For the hook's reentry into the explicit delivery.
    static RUNTIME: Cell<Option<TransportRuntime>> = const { Cell::new(None) };

    // Probes taken inside the binding call, right after its reports returned.
    static REPORTS: Cell<usize> = const { Cell::new(0) };
    static HOOKS_AT_REPORT: Cell<Option<usize>> = const { Cell::new(None) };
    static SECOND_ALIVE_AT_REPORT: Cell<Option<bool>> = const { Cell::new(None) };
    static NOTE_DROPS_AT_REPORT: Cell<Option<usize>> = const { Cell::new(None) };
    static REPORT_HEAP_CLEAN: Cell<Option<bool>> = const { Cell::new(None) };

    /// The separate owning call the first call's hook destroys.
    static SECOND: RefCell<Option<Call<Note>>> = const { RefCell::new(None) };

    // What each hook saw.
    static ENDING_RUNS: Cell<usize> = const { Cell::new(0) };
    static ENDING_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static NESTED: Cell<Option<usize>> = const { Cell::new(None) };
    static THIRD_RUNS: Cell<usize> = const { Cell::new(0) };
    static THIRD_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static OTHER_RUNS: Cell<usize> = const { Cell::new(0) };
    static OTHER_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static SECOND_CLEARS: Cell<usize> = const { Cell::new(0) };
    static SECOND_CLEAR_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };

    // Native and serialized own-path hooks.
    static NATIVE_CALL_WAKES: Cell<usize> = const { Cell::new(0) };
    static NATIVE_CALL_CLEARS: Cell<usize> = const { Cell::new(0) };
    static NATIVE_CALL_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static NATIVE_ROUTE_WAKES: Cell<usize> = const { Cell::new(0) };
    static NATIVE_ROUTE_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static SERIAL_CALL_CLEARS: Cell<usize> = const { Cell::new(0) };
    static SERIAL_CALL_CLEAR_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static ROUTE_WAKES: Cell<usize> = const { Cell::new(0) };
    static ROUTE_WAKES_IN_SEND: Cell<usize> = const { Cell::new(0) };

    // The owning wire.
    static NOTE_DROPS: Cell<usize> = const { Cell::new(0) };
    static NOTE_DROP_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };
    static DECODES: Cell<usize> = const { Cell::new(0) };
    static DECODE_SEEN: Cell<Option<Seen>> = const { Cell::new(None) };

    // The replacement wire.
    static SEED_DROPS: Cell<usize> = const { Cell::new(0) };
    static REPLACEMENT_DROPS: Cell<usize> = const { Cell::new(0) };
    static PANIC_SEED_DROP: Cell<bool> = const { Cell::new(false) };
}

fn count(cell: &'static std::thread::LocalKey<Cell<usize>>) -> usize {
    cell.with(Cell::get)
}

fn bump(cell: &'static std::thread::LocalKey<Cell<usize>>) {
    cell.with(|value| value.set(value.get() + 1));
}

fn note_seen(cell: &'static std::thread::LocalKey<Cell<Option<Seen>>>) {
    cell.with(|value| value.set(Some(seen())));
}

fn last_seen(cell: &'static std::thread::LocalKey<Cell<Option<Seen>>>) -> Option<Seen> {
    cell.with(Cell::get)
}

/// Every probe back to its start, and the routes and ports of an earlier setup
/// forgotten.
fn reset() {
    OP.with(|op| op.set(Op::Idle));
    TRIGGER.with(|trigger| trigger.set(None));
    OBSERVE_REPORTS.with(|observe| observe.set(false));
    ROUTES.with(|routes| routes.borrow_mut().clear());
    PORTS.with(|ports| ports.borrow_mut().clear());
    RUNTIME.with(|runtime| runtime.set(None));
    REPORTS.with(|value| value.set(0));
    for cell in [&HOOKS_AT_REPORT, &NOTE_DROPS_AT_REPORT] {
        cell.with(|value| value.set(None));
    }
    for cell in [&SECOND_ALIVE_AT_REPORT, &REPORT_HEAP_CLEAN] {
        cell.with(|value| value.set(None));
    }
    NESTED.with(|value| value.set(None));
    for cell in [
        &ENDING_RUNS,
        &THIRD_RUNS,
        &OTHER_RUNS,
        &SECOND_CLEARS,
        &NATIVE_CALL_WAKES,
        &NATIVE_CALL_CLEARS,
        &NATIVE_ROUTE_WAKES,
        &SERIAL_CALL_CLEARS,
        &ROUTE_WAKES,
        &ROUTE_WAKES_IN_SEND,
        &DECODES,
    ] {
        cell.with(|value| value.set(0));
    }
    for cell in [
        &ENDING_SEEN,
        &THIRD_SEEN,
        &OTHER_SEEN,
        &SECOND_CLEAR_SEEN,
        &NATIVE_CALL_SEEN,
        &NATIVE_ROUTE_SEEN,
        &SERIAL_CALL_CLEAR_SEEN,
        &NOTE_DROP_SEEN,
        &DECODE_SEEN,
    ] {
        cell.with(|value| value.set(None));
    }
}

/// Every caller hook run on this thread, of the hooks that count wakes.
fn hook_runs() -> usize {
    count(&ENDING_RUNS) + count(&THIRD_RUNS) + count(&OTHER_RUNS)
}

// ------------------------------------------------------- the owning wire

/// An ordinary owning value: its bytes live on the heap, and its destructor
/// records where it ran.
#[derive(Debug)]
struct Note {
    bytes: Vec<u8>,
}

impl Drop for Note {
    fn drop(&mut self) {
        let _ = NOTE_DROPS.try_with(|drops| drops.set(drops.get() + 1));
        let _ = NOTE_DROP_SEEN.try_with(|at| at.set(Some(seen())));
    }
}

fn note(text: &str) -> Note {
    Note {
        bytes: text.as_bytes().to_vec(),
    }
}

const NOTE_ENCODING: PayloadEncoding = PayloadEncoding::private_use(0xF10A);

/// An allocating wire with honest `Allocates` classes. Decoding counts and
/// records where it ran; the bytes `bad` do not decode.
#[derive(Clone, Copy, Debug, Default)]
struct NoteWire;

impl Wire<Note> for NoteWire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "note",
            WireIdentity::new("test.causal-note", 0x8B21),
            WireIdentity::new("test.causal-note-family", 0x8B22),
            WirePayloadIdentity::serialized(NOTE_ENCODING),
            RuntimeHeap::Allocates("a note owns its bytes"),
            RuntimeHeap::Allocates("a note owns its bytes"),
        )
        .max_encoded_len(64)
    }

    fn encoded_size(&self, value: &Note) -> EncodedSize {
        EncodedSize::Exact(value.bytes.len())
    }

    fn encode(&self, value: &Note, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.bytes)
    }

    // Initialization allocates: each slot starts with an owned buffer.
    fn init_slot<'s>(&self, slot: StartupSlot<'s, Note>) -> Ready<'s, Note> {
        slot.write(Note {
            bytes: Vec::with_capacity(16),
        })
    }

    fn decode(
        &self,
        encoding: PayloadEncoding,
        bytes: &[u8],
        into: &mut Note,
    ) -> Result<(), WireError> {
        bump(&DECODES);
        note_seen(&DECODE_SEEN);
        if encoding != NOTE_ENCODING {
            return Err(WireError::UnknownEncoding(encoding));
        }
        if bytes == b"bad" {
            return Err(WireError::Malformed("an undecodable note"));
        }
        into.bytes.clear();
        into.bytes.extend_from_slice(bytes);
        Ok(())
    }
}

// ------------------------------------------------------- the hooks

/// The first serialized call's hook, on its wake: destroys the separate owning
/// call (its decoded `Note` is freed), reenters the explicit delivery,
/// allocates and frees a box and waits a bounded moment. Caller code that must
/// never run inside native work or a binding call.
fn ending_hook(_cell: &RouteWake, event: WakeEvent) {
    if event != WakeEvent::Wake {
        return;
    }
    bump(&ENDING_RUNS);
    note_seen(&ENDING_SEEN);
    SECOND.with(|second| drop(second.borrow_mut().take()));
    if let Some(runtime) = RUNTIME.with(Cell::get) {
        let nested = runtime.deliver_deferred_wakes();
        NESTED.with(|value| value.set(Some(nested)));
    }
    drop(std::hint::black_box(Box::new([0_u8; 64])));
    std::thread::sleep(Duration::from_millis(1));
}

/// The third serialized call's hook: counts wakes, to show each recorded
/// request runs once even when the delivery is reentered.
fn third_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        bump(&THIRD_RUNS);
        note_seen(&THIRD_SEEN);
    }
}

/// The other transport's serialized call hook.
fn other_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        bump(&OTHER_RUNS);
        note_seen(&OTHER_SEEN);
    }
}

/// The owning call's hook: records where its owner was finished.
fn second_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Clear {
        bump(&SECOND_CLEARS);
        note_seen(&SECOND_CLEAR_SEEN);
    }
}

fn native_call_hook(_cell: &RouteWake, event: WakeEvent) {
    match event {
        WakeEvent::Wake => bump(&NATIVE_CALL_WAKES),
        WakeEvent::Clear => bump(&NATIVE_CALL_CLEARS),
    }
    note_seen(&NATIVE_CALL_SEEN);
}

fn native_route_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        bump(&NATIVE_ROUTE_WAKES);
        note_seen(&NATIVE_ROUTE_SEEN);
    }
}

fn serial_call_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Clear {
        bump(&SERIAL_CALL_CLEARS);
        note_seen(&SERIAL_CALL_CLEAR_SEEN);
    }
}

/// A serialized subscriber's hook: counts wakes, and those run inside a send.
fn route_hook(_cell: &RouteWake, event: WakeEvent) {
    if event == WakeEvent::Wake {
        bump(&ROUTE_WAKES);
        if seen().op == Op::Send {
            bump(&ROUTE_WAKES_IN_SEND);
        }
    }
}

// ------------------------------------------------------- the binding

/// The in-memory lending binding, saving its port and its routes, and, when
/// armed, reporting from inside the binding call the SDK made: a receive or a
/// publish on a native route, or the release of a frame a native route
/// received.
struct Reporting {
    inner: LendingParticipant,
    peer: u64,
}

struct ReportingRunning {
    inner: RunningLender,
    peer: u64,
}

impl BindingSetup for Reporting {
    type Running = ReportingRunning;

    fn name(&self) -> &'static str {
        "reporting-lender"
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
        let record = RouteRecord {
            peer: self.peer,
            binding: prepared.route,
            inbound: route.inbound,
            native: route.native,
            kind: route.kind,
            encoding: route.encodings.first().copied(),
        };
        ROUTES.with(|routes| routes.borrow_mut().push(record));
        Ok(prepared)
    }

    fn into_running(self, port: RuntimePort) -> Result<ReportingRunning, BindingRefusal> {
        PORTS.with(|ports| ports.borrow_mut().push((self.peer, port)));
        Ok(ReportingRunning {
            inner: self.inner.into_running(port)?,
            peer: self.peer,
        })
    }
}

fn route_where(peer: u64, wanted: impl Fn(&RouteRecord) -> bool) -> Option<RouteRecord> {
    ROUTES.with(|routes| {
        routes
            .borrow()
            .iter()
            .find(|route| route.peer == peer && wanted(route))
            .copied()
    })
}

fn is_native(peer: u64, binding: BindingRoute) -> bool {
    route_where(peer, |route| route.binding == binding).is_some_and(|route| route.native)
}

/// The transport's serialized response route for `DoorState` calls.
fn serialized_responses(peer: u64) -> Option<RouteRecord> {
    route_where(peer, |route| {
        route.inbound.is_some()
            && !route.native
            && route.kind == Some(UMessageType::Response)
            && route.encoding == Some(DOOR_ENCODING)
    })
}

fn port_of(peer: u64) -> Option<RuntimePort> {
    PORTS.with(|ports| {
        ports
            .borrow()
            .iter()
            .find(|(owner, _)| *owner == peer)
            .map(|(_, port)| *port)
    })
}

fn take_trigger(peer: u64, point: Point) -> bool {
    TRIGGER.with(|trigger| {
        if trigger.get() == Some((peer, point)) {
            trigger.set(None);
            true
        } else {
            false
        }
    })
}

/// The reports, made from inside a binding call of transport `peer`: the
/// response it pulled from its own serialized response route's queue (as a
/// binding that dispatches every ready frame would), readiness for that route,
/// a restart and a loss of a peer no call is bound to, and readiness for the
/// other transport's serialized response route. Then the probes.
fn report_inside(peer: u64, pulled: Option<LendFrame>) {
    let reports = || {
        let mut made = 0_usize;
        if let (Some(port), Some(route)) = (port_of(peer), serialized_responses(peer)) {
            let inbound = route.inbound.expect("a receive route");
            if let Some(frame) = pulled {
                port.deliver_frame(inbound, frame)
                    .expect("the pulled response is admitted");
                made += 1;
            }
            port.readable(inbound);
            port.peer_restarted(
                inbound,
                PeerRef {
                    incarnation: 2,
                    ..STRANGER
                },
            );
            let _ = port.report_peer_lost(inbound, STRANGER);
            made += 3;
        }
        for other in [A, B] {
            if other == peer {
                continue;
            }
            if let (Some(port), Some(route)) = (port_of(other), serialized_responses(other)) {
                port.readable(route.inbound.expect("a receive route"));
                made += 1;
            }
        }
        made
    };
    let made = if OBSERVE_REPORTS.with(Cell::get) {
        let (made, report) = observe(Scope::Enrolled, reports);
        REPORT_HEAP_CLEAN.with(|clean| clean.set(Some(report.is_clean())));
        made
    } else {
        reports()
    };
    REPORTS.with(|value| value.set(value.get() + made));
    HOOKS_AT_REPORT.with(|value| value.set(Some(hook_runs())));
    SECOND_ALIVE_AT_REPORT
        .with(|value| value.set(Some(SECOND.with(|second| second.borrow().is_some()))));
    NOTE_DROPS_AT_REPORT.with(|value| value.set(Some(count(&NOTE_DROPS))));
    // RES-1's binding edge: the binding, still inside the call the SDK made to
    // it, uses an application handle it holds to run the explicit delivery.
    if DELIVER_FROM_BINDING.with(Cell::get) {
        if let Some(runtime) = RUNTIME.with(Cell::get) {
            let notes = count(&NOTE_DROPS);
            let (nested, report) = observe(Scope::Enrolled, || runtime.deliver_deferred_wakes());
            BINDING_NESTED.with(|value| value.set(Some(nested)));
            BINDING_NESTED_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            BINDING_NESTED_HOOKS.with(|value| value.set(Some(hook_runs())));
            BINDING_NESTED_NOTE_DROPS.with(|value| value.set(Some(count(&NOTE_DROPS) - notes)));
        }
    }
}

impl ReportingRunning {
    /// Pulls this transport's serialized response route's next frame, if any.
    fn pull_serialized_response(&self) -> Option<LendFrame> {
        let route = serialized_responses(self.peer)?;
        self.inner.receive(route.binding)
    }

    fn after_receive(
        &self,
        route: BindingRoute,
        frame: Option<LendFrame>,
    ) -> Option<ReportingFrame> {
        let native = is_native(self.peer, route);
        if native && take_trigger(self.peer, Point::Receive) {
            let pulled = self.pull_serialized_response();
            report_inside(self.peer, pulled);
        }
        let frame = frame?;
        let fires = native && take_trigger(self.peer, Point::Release);
        let stash = if fires {
            self.pull_serialized_response()
        } else {
            None
        };
        Some(ReportingFrame {
            inner: frame,
            peer: self.peer,
            stash,
            fires,
        })
    }
}

impl LendingRuntime for ReportingRunning {
    type Tx<'a> = LendTx<'a>;
    type Rx = ReportingFrame;

    fn loan(&self, route: BindingRoute, layout: TxFrameLayout) -> Result<LendTx<'_>, LoanError> {
        let _call = BindingCall::enter();
        self.inner.loan(route, layout)
    }

    fn publish<'a>(
        &'a self,
        route: BindingRoute,
        frame: InitializedTx<LendTx<'a>>,
    ) -> Result<SendReport, SendError> {
        let _call = BindingCall::enter();
        let sent = self.inner.publish(route, frame);
        if is_native(self.peer, route) && take_trigger(self.peer, Point::Send) {
            let pulled = self.pull_serialized_response();
            report_inside(self.peer, pulled);
        }
        sent
    }

    fn receive(&self, route: BindingRoute) -> Option<ReportingFrame> {
        let _call = BindingCall::enter();
        let frame = self.inner.receive(route);
        self.after_receive(route, frame)
    }

    fn receive_bounded(
        &self,
        route: BindingRoute,
        budget: &ReceiveBudget,
    ) -> Option<ReportingFrame> {
        let _call = BindingCall::enter();
        let frame = self.inner.receive_bounded(route, budget);
        self.after_receive(route, frame)
    }

    fn has_capacity(&self, route: BindingRoute) -> bool {
        self.inner.has_capacity(route)
    }
}

/// A received frame that, when armed, reports from inside its own release:
/// the binding's destructor, which the SDK runs.
struct ReportingFrame {
    inner: LendFrame,
    peer: u64,
    /// A serialized response pulled when this frame was received, delivered
    /// by the report.
    stash: Option<LendFrame>,
    fires: bool,
}

impl Frame for ReportingFrame {
    fn encoded_metadata(&self) -> &[u8] {
        self.inner.encoded_metadata()
    }

    fn payload(&self) -> Option<LoanedPayload<'_>> {
        self.inner.payload()
    }

    fn peer(&self) -> PeerRef {
        self.inner.peer()
    }
}

impl Drop for ReportingFrame {
    fn drop(&mut self) {
        let _call = BindingCall::enter();
        if self.fires {
            report_inside(self.peer, self.stash.take());
        }
    }
}

fn reporting(bus: LendingBus, peer: u64) -> TransportSetup {
    TransportSetup::lending_in(
        &memory(),
        Reporting {
            inner: bus.participant(peer),
            peer,
        },
    )
    .expect("setup")
}

// ------------------------------------------------------- the tests

/// R5-01's discriminator and its siblings. In each case transport A's binding
/// reports from inside a call that native work made: the native-serving
/// pump's receive (the review's case), a native call's own poll, a native
/// publisher's send, and the release of a native lease's frame. The reports go
/// to A's serialized response route (a real response it pulled, readiness, and
/// peer reports) and to B's. A's first serialized call has a hook that
/// destroys the separate owning call `SECOND`, whose decoded `Note` owns heap,
/// reenters the explicit delivery, allocates, frees and waits; the native
/// routes have no hook.
///
/// Inside the binding call, right after the reports return, no hook has run,
/// `SECOND` is alive and its value not destroyed; the native operation itself
/// uses no heap where the bus does not. Every recorded request runs once, in
/// the explicit delivery of its own transport: the hook, the owning value's
/// destructor and the owner's clear all record that they ran there, outside
/// any binding call, and the nested delivery runs nothing twice. The response
/// the report delivered is then the call's own to take.
#[test]
#[allow(
    clippy::drop_non_drop,
    reason = "Reply borrows its call; the explicit drop ends that borrow before the call is dropped"
)]
fn reports_from_inside_native_work_run_no_caller_code_until_the_explicit_delivery() {
    for point in [
        (Point::Receive, Op::Pump),
        (Point::Receive, Op::NativePoll),
        (Point::Send, Op::NativeSend),
        (Point::Release, Op::NativeRelease),
    ] {
        reset();
        let case = format!("{point:?}");
        let (point, op) = point;
        let bus = LendingBus::new();
        let a = reporting(bus, A);
        let b = reporting(bus, B);
        let native_client = RpcClient::<NativeDoor, NativeDoor>::on(
            &a,
            &entity("door", 1),
            entity("door", 4).get_resource_uri(METHOD),
        )
        .wire(NativeWire::new(native_agreement()))
        .max_in_flight(1)
        .ttl(TTL)
        .build()
        .expect("a native client");
        let native_subscriber =
            Subscriber::<NativeDoor>::on(&a, entity("door", 3).get_resource_uri(0x8001))
                .wire(NativeWire::new(native_agreement()))
                .build()
                .expect("a native subscriber");
        let native_publisher = Publisher::<NativeDoor>::on(&a, &entity("door", 8), 0x8002_u16)
            .wire(NativeWire::new(native_agreement()))
            .build()
            .expect("a native publisher");
        let client = RpcClient::<DoorState, DoorState>::on(
            &a,
            &entity("door", 1),
            entity("door", 2).get_resource_uri(METHOD),
        )
        .wire(DoorWire)
        .max_in_flight(2)
        .ttl(TTL)
        .build()
        .expect("a serialized client");
        let owning_client = RpcClient::<Note, Note>::on(
            &a,
            &entity("door", 1),
            entity("door", 5).get_resource_uri(METHOD),
        )
        .wire(NoteWire)
        .max_in_flight(1)
        .ttl(TTL)
        .build()
        .expect("an owning client");
        let a_server = RpcServer::<DoorState, DoorState>::on(&a, &entity("door", 7), METHOD)
            .wire(DoorWire)
            .clients(std::slice::from_ref(&caller(6)))
            .build()
            .expect("a server for B's client");

        let native_server = RpcServer::<NativeDoor, NativeDoor>::on(&b, &entity("door", 4), METHOD)
            .wire(NativeWire::new(native_agreement()))
            .clients(std::slice::from_ref(&caller(1)))
            .build()
            .expect("a native server");
        let b_publisher = Publisher::<NativeDoor>::on(&b, &entity("door", 3), 0x8001_u16)
            .wire(NativeWire::new(native_agreement()))
            .build()
            .expect("a native publisher");
        let b_subscriber =
            Subscriber::<NativeDoor>::on(&b, entity("door", 8).get_resource_uri(0x8002))
                .wire(NativeWire::new(native_agreement()))
                .build()
                .expect("a native subscriber");
        let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
            .wire(DoorWire)
            .clients(std::slice::from_ref(&caller(1)))
            .build()
            .expect("a serialized server");
        let owning_server = RpcServer::<Note, Note>::on(&b, &entity("door", 5), METHOD)
            .wire(NoteWire)
            .clients(std::slice::from_ref(&caller(1)))
            .build()
            .expect("an owning server");
        let b_client = RpcClient::<DoorState, DoorState>::on(
            &b,
            &entity("door", 6),
            entity("door", 7).get_resource_uri(METHOD),
        )
        .wire(DoorWire)
        .max_in_flight(1)
        .ttl(TTL)
        .build()
        .expect("B's serialized client");

        let a_runtime = a.enter_runtime().expect("runtime");
        let b_runtime = b.enter_runtime().expect("runtime");
        let native_client: RpcClient<NativeDoor, NativeDoor, InPlace> =
            native_client.activate(&a_runtime).expect("activate");
        let native_subscriber: Subscriber<NativeDoor, InPlace> =
            native_subscriber.activate(&a_runtime).expect("activate");
        let native_publisher: Publisher<NativeDoor, InPlace> =
            native_publisher.activate(&a_runtime).expect("activate");
        let client = client.activate(&a_runtime).expect("activate");
        let owning_client = owning_client.activate(&a_runtime).expect("activate");
        let _a_server = a_server.activate(&a_runtime).expect("activate");
        let _native_server: RpcServer<NativeDoor, NativeDoor, InPlace> =
            native_server.activate(&b_runtime).expect("activate");
        let b_publisher: Publisher<NativeDoor, InPlace> =
            b_publisher.activate(&b_runtime).expect("activate");
        let _b_subscriber: Subscriber<NativeDoor, InPlace> =
            b_subscriber.activate(&b_runtime).expect("activate");
        let server = server.activate(&b_runtime).expect("activate");
        let owning_server = owning_server.activate(&b_runtime).expect("activate");
        let b_client = b_client.activate(&b_runtime).expect("activate");

        // The separate owning call: its response decoded into an owning value.
        let mut second = owning_client.invoke(&note("request")).expect("a slot");
        let request = owning_server
            .try_recv()
            .expect("receive")
            .expect("the owning request");
        request.respond(&note("owned")).expect("respond");
        {
            let reply = second.try_response().expect("poll").expect("its response");
            assert_eq!(reply.bytes, b"owned", "{case}");
        }
        second
            .__wake()
            .expect("the owning call's waker cell")
            .install_hook(second_hook);
        SECOND.with(|slot| *slot.borrow_mut() = Some(second));

        // The first call's response waits in the binding's queue; the third
        // call is never answered.
        let mut first = client.invoke(&door(1, 0)).expect("a slot");
        let third = client.invoke(&door(3, 0)).expect("a slot");
        let request = server
            .try_recv()
            .expect("receive")
            .expect("the first request");
        assert_eq!(request.id, 1, "{case}");
        request.respond(&door(101, 1)).expect("respond");
        let other = b_client.invoke(&door(7, 0)).expect("B's slot");
        let native_call = (op == Op::NativePoll).then(|| {
            native_client
                .invoke_in_place(|init| init.into_initializer().id(9).open(0).finish())
                .expect("the native slot")
        });
        if point == Point::Release {
            b_publisher
                .publish_in_place(|init| init.into_initializer().id(5).open(1).finish())
                .expect("publish");
        }
        // Everything recorded so far is delivered before any hook is installed.
        let _ = a_runtime.deliver_deferred_wakes();
        let _ = b_runtime.deliver_deferred_wakes();
        first
            .__wake()
            .expect("the first call's waker cell")
            .install_hook(ending_hook);
        third
            .__wake()
            .expect("the third call's waker cell")
            .install_hook(third_hook);
        other
            .__wake()
            .expect("B's call's waker cell")
            .install_hook(other_hook);
        let notes_before = count(&NOTE_DROPS);
        RUNTIME.with(|runtime| runtime.set(Some(a_runtime)));

        // The native operation, with the binding's reports inside it.
        TRIGGER.with(|trigger| trigger.set(Some((A, point))));
        let mut lease = None;
        if point == Point::Release {
            set_op(Op::NativeRecv);
            lease = Some(
                native_subscriber
                    .try_recv()
                    .expect("receive")
                    .expect("the native frame"),
            );
        }
        set_op(op);
        let report = match op {
            Op::Pump => {
                let (pumped, report) = observe(Scope::Enrolled, || a_runtime.pump());
                assert_eq!(pumped, 0, "{case}: no native response arrived");
                Some(report)
            }
            Op::NativePoll => {
                let mut call = native_call.expect("the native call");
                let (polled, report) = observe(Scope::Enrolled, || {
                    call.try_response().map(|reply| reply.is_some())
                });
                assert!(
                    matches!(polled, Ok(false)),
                    "{case}: no native response arrived"
                );
                drop(call);
                Some(report)
            }
            Op::NativeRelease => {
                let lease = lease.take().expect("the native lease");
                let ((), report) = observe(Scope::Enrolled, || drop(lease));
                Some(report)
            }
            _ => {
                // The bus's own publish allocates (it clones routing), so the
                // binding observes only its reports.
                OBSERVE_REPORTS.with(|observe| observe.set(true));
                native_publisher
                    .publish_in_place(|init| init.into_initializer().id(8).open(0).finish())
                    .expect("the native send");
                OBSERVE_REPORTS.with(|observe| observe.set(false));
                None
            }
        };
        set_op(Op::Idle);

        assert!(
            REPORTS.with(Cell::get) >= 5,
            "{case}: the binding reported from inside the call"
        );
        assert_eq!(
            HOOKS_AT_REPORT.with(Cell::get),
            Some(0),
            "{case}: no hook had run when the reports returned"
        );
        assert_eq!(
            SECOND_ALIVE_AT_REPORT.with(Cell::get),
            Some(true),
            "{case}: the owning call was alive when the reports returned"
        );
        assert_eq!(
            NOTE_DROPS_AT_REPORT.with(Cell::get),
            Some(notes_before),
            "{case}: no owning value was destroyed by the reports"
        );
        match report {
            Some(report) => report.assert_no_heap(&format!(
                "{case}: the native operation, its binding call and the reports inside it"
            )),
            None => assert_eq!(
                REPORT_HEAP_CLEAN.with(Cell::get),
                Some(true),
                "{case}: the reports used no heap"
            ),
        }
        assert_eq!(
            hook_runs(),
            0,
            "{case}: no hook ran inside the native operation"
        );
        assert!(SECOND.with(|slot| slot.borrow().is_some()), "{case}");
        assert!(
            a_runtime.deferred_wakes_pending(),
            "{case}: A's requests are recorded"
        );
        assert!(
            b_runtime.deferred_wakes_pending(),
            "{case}: B's request is recorded"
        );

        // The explicit delivery: A's requests run here, in its caller's context.
        set_op(Op::Deliver(A));
        let (delivered, report) = observe(Scope::Enrolled, || a_runtime.deliver_deferred_wakes());
        set_op(Op::Idle);
        RUNTIME.with(|runtime| runtime.set(None));
        assert!(
            delivered >= 1,
            "{case}: the delivery consumed the recorded requests"
        );
        let in_delivery = Some(Seen {
            op: Op::Deliver(A),
            in_binding: false,
        });
        assert_eq!(
            count(&ENDING_RUNS),
            1,
            "{case}: the first call's hook ran once"
        );
        assert_eq!(
            last_seen(&ENDING_SEEN),
            in_delivery,
            "{case}: ... in A's delivery"
        );
        assert_eq!(
            count(&THIRD_RUNS),
            1,
            "{case}: the third call's request ran once, reentry or not"
        );
        assert_eq!(last_seen(&THIRD_SEEN), in_delivery, "{case}");
        assert!(
            NESTED.with(Cell::get).is_some(),
            "{case}: the hook reentered the delivery"
        );
        assert!(
            SECOND.with(|slot| slot.borrow().is_none()),
            "{case}: the hook ended the owning call"
        );
        assert_eq!(
            count(&NOTE_DROPS),
            notes_before + 1,
            "{case}: its owning value was destroyed once"
        );
        assert_eq!(
            last_seen(&NOTE_DROP_SEEN),
            in_delivery,
            "{case}: ... in A's delivery"
        );
        assert_eq!(
            count(&SECOND_CLEARS),
            1,
            "{case}: its registration was cleared once"
        );
        assert_eq!(
            last_seen(&SECOND_CLEAR_SEEN),
            in_delivery,
            "{case}: ... in A's delivery"
        );
        let counts = report.counts();
        assert!(
            counts.allocations >= 1 && counts.deallocations >= 2,
            "{case}: the hook's heap use and the owning value's free belong to the delivery: {report}"
        );
        assert_eq!(
            count(&OTHER_RUNS),
            0,
            "{case}: B's request waits for B's delivery"
        );

        set_op(Op::Deliver(B));
        assert!(b_runtime.deliver_deferred_wakes() >= 1, "{case}");
        set_op(Op::Idle);
        assert_eq!(count(&OTHER_RUNS), 1, "{case}: B's call's hook ran once");
        assert_eq!(
            last_seen(&OTHER_SEEN),
            Some(Seen {
                op: Op::Deliver(B),
                in_binding: false
            }),
            "{case}: ... in B's delivery"
        );
        assert_eq!(
            a_runtime.deliver_deferred_wakes(),
            0,
            "{case}: each request ran once"
        );
        assert_eq!(b_runtime.deliver_deferred_wakes(), 0, "{case}");

        // The response the report delivered is the first call's own to take.
        set_op(Op::OwnTake);
        let reply = first
            .try_response()
            .expect("poll")
            .expect("the delivered response");
        assert_eq!(*reply, door(101, 1), "{case}");
        drop(reply);
        set_op(Op::Idle);
        drop(first);
        drop(third);
        drop(other);
        drop(lease);
    }
}

/// R5-01, native own paths: a native call's own poll and a native subscriber's
/// own receive record their wakes and run no hook, inline or otherwise, until
/// the explicit delivery runs each once; the SDK's release of a native call
/// runs no clear hook. The adapter's own `clear` runs in its caller's context.
/// A serialized call's release, its own path, clears inline. Reports from the
/// other transport's sends recorded and ran nothing.
#[test]
fn a_native_routes_own_wake_and_clear_record_and_run_no_hook() {
    reset();
    let bus = LendingBus::new();
    let a = TransportSetup::lending_in(&memory(), bus.participant(A)).expect("setup");
    let b = TransportSetup::lending_in(&memory(), bus.participant(B)).expect("setup");
    let native_client = RpcClient::<NativeDoor, NativeDoor>::on(
        &a,
        &entity("door", 1),
        entity("door", 4).get_resource_uri(METHOD),
    )
    .wire(NativeWire::new(native_agreement()))
    .max_in_flight(1)
    .ttl(TTL)
    .build()
    .expect("a native client");
    let native_subscriber =
        Subscriber::<NativeDoor>::on(&a, entity("door", 3).get_resource_uri(0x8001))
            .wire(NativeWire::new(native_agreement()))
            .build()
            .expect("a native subscriber");
    let client = RpcClient::<DoorState, DoorState>::on(
        &a,
        &entity("door", 1),
        entity("door", 2).get_resource_uri(METHOD),
    )
    .wire(DoorWire)
    .max_in_flight(1)
    .ttl(TTL)
    .build()
    .expect("a serialized client");
    let native_server = RpcServer::<NativeDoor, NativeDoor>::on(&b, &entity("door", 4), METHOD)
        .wire(NativeWire::new(native_agreement()))
        .clients(std::slice::from_ref(&caller(1)))
        .build()
        .expect("a native server");
    let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&caller(1)))
        .build()
        .expect("a serialized server");
    let publisher = Publisher::<NativeDoor>::on(&b, &entity("door", 3), 0x8001_u16)
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native publisher");
    let a_runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let native_client: RpcClient<NativeDoor, NativeDoor, InPlace> =
        native_client.activate(&a_runtime).expect("activate");
    let native_subscriber: Subscriber<NativeDoor, InPlace> =
        native_subscriber.activate(&a_runtime).expect("activate");
    let client = client.activate(&a_runtime).expect("activate");
    let native_server: RpcServer<NativeDoor, NativeDoor, InPlace> =
        native_server.activate(&b_runtime).expect("activate");
    let server = server.activate(&b_runtime).expect("activate");
    let publisher: Publisher<NativeDoor, InPlace> =
        publisher.activate(&b_runtime).expect("activate");

    let mut native_call = native_client
        .invoke_in_place(|init| init.into_initializer().id(1).open(0).finish())
        .expect("the native slot");
    native_call
        .__wake()
        .expect("the native call's waker cell")
        .install_hook(native_call_hook);
    native_subscriber
        .__route_wake()
        .install_hook(native_route_hook);
    let call = client.invoke(&door(2, 0)).expect("a slot");
    call.__wake()
        .expect("the serialized call's waker cell")
        .install_hook(serial_call_hook);

    // B answers both calls and publishes: each send reports to A's routes.
    set_op(Op::Send);
    let request = native_server
        .try_recv()
        .expect("receive")
        .expect("the native request");
    request
        .respond_in_place(|init| init.into_initializer().id(101).open(1).finish())
        .expect("respond");
    let request = server
        .try_recv()
        .expect("receive")
        .expect("the serialized request");
    request.respond(&door(102, 1)).expect("respond");
    publisher
        .publish_in_place(|init| init.into_initializer().id(103).open(1).finish())
        .expect("publish");
    set_op(Op::Idle);
    assert_eq!(count(&NATIVE_CALL_WAKES), 0, "B's reports ran no hook");
    assert_eq!(count(&NATIVE_ROUTE_WAKES), 0, "B's reports ran no hook");
    assert!(
        a_runtime.deferred_wakes_pending(),
        "they recorded the requests"
    );

    // The native routes' own operations record and run no hook.
    set_op(Op::OwnTake);
    {
        let reply = native_call
            .try_response()
            .expect("poll")
            .expect("the native response");
        assert_eq!(
            *reply.payload().expect("in place"),
            NativeDoor { id: 101, open: 1 }
        );
    }
    let lease = native_subscriber
        .try_recv()
        .expect("receive")
        .expect("the native frame");
    set_op(Op::Idle);
    assert_eq!(
        count(&NATIVE_CALL_WAKES),
        0,
        "the native call's own poll ran no hook"
    );
    assert_eq!(
        count(&NATIVE_ROUTE_WAKES),
        0,
        "the native receive ran no hook"
    );

    // The explicit delivery runs each recorded (coalesced) request once.
    set_op(Op::Deliver(A));
    assert!(a_runtime.deliver_deferred_wakes() >= 2);
    set_op(Op::Idle);
    let in_delivery = Some(Seen {
        op: Op::Deliver(A),
        in_binding: false,
    });
    assert_eq!(
        count(&NATIVE_CALL_WAKES),
        1,
        "the native call's request ran once"
    );
    assert_eq!(
        last_seen(&NATIVE_CALL_SEEN),
        in_delivery,
        "... in the delivery"
    );
    assert_eq!(
        count(&NATIVE_ROUTE_WAKES),
        1,
        "the native route's request ran once"
    );
    assert_eq!(
        last_seen(&NATIVE_ROUTE_SEEN),
        in_delivery,
        "... in the delivery"
    );
    assert_eq!(a_runtime.deliver_deferred_wakes(), 0, "nothing ran twice");

    // Releases. The adapter's own clear runs in its caller's context; the SDK's
    // release of a native call runs no hook; a serialized call's release clears
    // inline, on its own path.
    set_op(Op::OwnDrop);
    native_call
        .__wake()
        .expect("the native call's waker cell")
        .clear();
    assert_eq!(
        count(&NATIVE_CALL_CLEARS),
        1,
        "the adapter's own clear ran its hook"
    );
    drop(native_call);
    assert_eq!(
        count(&NATIVE_CALL_CLEARS),
        1,
        "the SDK's native release ran no hook"
    );
    drop(lease);
    drop(call);
    set_op(Op::Idle);
    assert_eq!(
        count(&SERIAL_CALL_CLEARS),
        1,
        "the serialized release cleared inline"
    );
    assert_eq!(
        last_seen(&SERIAL_CALL_CLEAR_SEEN),
        Some(Seen {
            op: Op::OwnDrop,
            in_binding: false
        }),
        "... on the owner's own path"
    );
    assert_eq!(
        count(&NATIVE_CALL_WAKES),
        1,
        "no later wake reached the native hook"
    );
    assert_eq!(a_runtime.deliver_deferred_wakes(), 0);
}

/// R5-01 for wire code: a report delivers an encoded frame without decoding
/// it, even from inside another transport's send. The receiver's own take
/// decodes it; an undecodable frame is refused at that take, and a parked
/// frame evicted under `DropOldest` is released without a decode or any value
/// destructor. The owning wire's real heap lifecycle still runs, in the
/// receiver's own operations.
#[test]
fn an_encoded_frame_reported_inside_a_send_is_decoded_at_its_take() {
    reset();
    let bus = LendingBus::new();
    let a = TransportSetup::lending_in(&memory(), bus.participant(A)).expect("setup");
    let push = LendingOptions {
        push: true,
        ..LendingOptions::default()
    };
    let b = TransportSetup::lending_in(&memory(), bus.participant(B).with_options(push))
        .expect("setup");
    let publisher = Publisher::<Note>::on(&a, &entity("door", 9), 0x8003_u16)
        .wire(NoteWire)
        .build()
        .expect("publisher");
    let subscriber = Subscriber::<Note>::on(&b, entity("door", 9).get_resource_uri(0x8003))
        .wire(NoteWire)
        .qos(
            Qos::DEFAULT
                .with_depth(1)
                .with_overflow(Overflow::DropOldest),
        )
        .max_held(2)
        .build()
        .expect("subscriber");
    let a_runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let publisher = publisher.activate(&a_runtime).expect("activate");
    let subscriber = subscriber.activate(&b_runtime).expect("activate");
    subscriber.__route_wake().install_hook(route_hook);
    let notes = [note("one"), note("two"), note("three"), note("bad")];
    let before = subscriber.counters();

    // The push report runs inside A's send: it parks the frame undecoded.
    set_op(Op::Send);
    publisher.publish(&notes[0]).expect("publish");
    set_op(Op::Idle);
    assert_eq!(count(&DECODES), 0, "the report ran no decode");
    assert_eq!(count(&ROUTE_WAKES), 0, "the report ran no hook");
    assert!(b_runtime.deferred_wakes_pending(), "it recorded the wake");
    assert_eq!(
        subscriber.counters().carried,
        before.carried + 1,
        "the frame was accepted"
    );

    set_op(Op::OwnTake);
    let lease = subscriber.try_recv().expect("receive").expect("the note");
    set_op(Op::Idle);
    assert_eq!(lease.bytes, b"one");
    assert_eq!(count(&DECODES), 1, "the take decoded it");
    assert_eq!(
        last_seen(&DECODE_SEEN),
        Some(Seen {
            op: Op::OwnTake,
            in_binding: false
        }),
        "... in the receiver's own operation"
    );
    let drops = count(&NOTE_DROPS);
    drop(lease);
    assert_eq!(
        count(&NOTE_DROPS),
        drops + 1,
        "the lease's drop destroyed its value once"
    );

    // DropOldest evicts a parked frame: no decode, no value destructor.
    set_op(Op::Send);
    publisher.publish(&notes[1]).expect("publish");
    publisher.publish(&notes[2]).expect("publish");
    set_op(Op::Idle);
    assert_eq!(
        subscriber.counters().dropped_oldest,
        before.dropped_oldest + 1
    );
    assert_eq!(count(&DECODES), 1, "the evicted frame was never decoded");
    assert_eq!(
        count(&NOTE_DROPS),
        drops + 1,
        "its eviction destroyed no value"
    );
    set_op(Op::OwnTake);
    let lease = subscriber
        .try_recv()
        .expect("receive")
        .expect("the newest note");
    set_op(Op::Idle);
    assert_eq!(
        lease.bytes, b"three",
        "the slot's value was intact for the next decode"
    );
    assert_eq!(count(&DECODES), 2);
    drop(lease);

    // An undecodable frame is accepted by the report and refused at the take.
    let refused = subscriber.counters().refused;
    set_op(Op::Send);
    publisher.publish(&notes[3]).expect("publish");
    set_op(Op::Idle);
    assert_eq!(count(&DECODES), 2, "no decode inside the send");
    assert_eq!(
        subscriber.counters().refused,
        refused,
        "nothing refused yet"
    );
    set_op(Op::OwnTake);
    let taken = subscriber.try_recv().expect("receive");
    set_op(Op::Idle);
    assert!(
        taken.is_none(),
        "the undecodable frame is skipped at the take"
    );
    assert_eq!(count(&DECODES), 3, "it was decoded there");
    assert_eq!(
        subscriber.counters().refused,
        refused + 1,
        "and refused there"
    );
    assert_eq!(
        count(&ROUTE_WAKES_IN_SEND),
        0,
        "no report inside a send ran the route's hook"
    );
    // The route's own takes may wake it inline (its own path); the reports'
    // requests stay recorded for the explicit delivery, which runs them once.
    let own = count(&ROUTE_WAKES);
    set_op(Op::Deliver(B));
    assert!(b_runtime.deliver_deferred_wakes() >= 1);
    set_op(Op::Idle);
    assert_eq!(
        count(&ROUTE_WAKES),
        own + 1,
        "the explicit delivery ran the recorded request once"
    );
    assert_eq!(b_runtime.deliver_deferred_wakes(), 0);
    drop(notes);
}

/// Where a `Tracked` value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// The wire's initial slot value.
    Seed,
    /// Written by a decode.
    Replacement,
    /// A sender's own value.
    Input,
}

/// A value whose destructor counts by origin; a seed's destructor can unwind once.
#[derive(Debug)]
struct Tracked {
    origin: Origin,
    value: u8,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        match self.origin {
            Origin::Seed => {
                let _ = SEED_DROPS.try_with(|drops| drops.set(drops.get() + 1));
                if PANIC_SEED_DROP
                    .try_with(|armed| armed.replace(false))
                    .unwrap_or(false)
                {
                    panic!("the old value's destructor unwinds once");
                }
            }
            Origin::Replacement => {
                let _ = REPLACEMENT_DROPS.try_with(|drops| drops.set(drops.get() + 1));
            }
            Origin::Input => {}
        }
    }
}

const TRACKED_ENCODING: PayloadEncoding = PayloadEncoding::private_use(0xF10B);

/// A heap-free wire whose decode is ordinary safe assignment.
#[derive(Clone, Copy, Debug, Default)]
struct TrackedWire;

impl Wire<Tracked> for TrackedWire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "tracked",
            WireIdentity::new("test.causal-tracked", 0x8B23),
            WireIdentity::new("test.causal-tracked-family", 0x8B24),
            WirePayloadIdentity::serialized(TRACKED_ENCODING),
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
        .max_encoded_len(1)
        .exact()
    }

    fn encoded_size(&self, _value: &Tracked) -> EncodedSize {
        EncodedSize::Exact(1)
    }

    fn encode(&self, value: &Tracked, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&[value.value])
    }

    fn init_slot<'s>(&self, slot: StartupSlot<'s, Tracked>) -> Ready<'s, Tracked> {
        slot.write(Tracked {
            origin: Origin::Seed,
            value: 0,
        })
    }

    fn decode(
        &self,
        encoding: PayloadEncoding,
        bytes: &[u8],
        into: &mut Tracked,
    ) -> Result<(), WireError> {
        if encoding != TRACKED_ENCODING {
            return Err(WireError::UnknownEncoding(encoding));
        }
        let [value] = *bytes else {
            return Err(WireError::InvalidLength {
                expected: 1,
                actual: bytes.len(),
            });
        };
        // Ordinary safe assignment: Rust installs the replacement on the normal
        // path and when the old value's destructor unwinds.
        *into = Tracked {
            origin: Origin::Replacement,
            value,
        };
        Ok(())
    }
}

/// R5-01 with a decode that unwinds, the property the source4 protobuf fixture
/// checks with its delivery-time decode (its
/// `rx_safe_assignment_old_drop_unwind_cleans_the_installed_replacement_once`).
/// A push report inside a send runs no decode, so the send succeeds and the
/// unwind comes at the take: the old seed's destructor runs once, the
/// replacement that safe assignment installed is destroyed once by the take's
/// cleanup, no partial value is published and the frame is refused. The slot
/// is then reused safely: the next take initializes a new seed and decodes.
#[test]
fn a_decode_that_unwinds_at_the_take_cleans_its_installed_replacement_once() {
    reset();
    SEED_DROPS.with(|drops| drops.set(0));
    REPLACEMENT_DROPS.with(|drops| drops.set(0));
    let bus = LendingBus::new();
    let a = TransportSetup::lending_in(&memory(), bus.participant(A)).expect("setup");
    let push = LendingOptions {
        push: true,
        ..LendingOptions::default()
    };
    let b = TransportSetup::lending_in(&memory(), bus.participant(B).with_options(push))
        .expect("setup");
    let publisher = Publisher::<Tracked>::on(&a, &entity("door", 10), 0x8004_u16)
        .wire(TrackedWire)
        .build()
        .expect("publisher");
    let subscriber = Subscriber::<Tracked>::on(&b, entity("door", 10).get_resource_uri(0x8004))
        .wire(TrackedWire)
        .max_held(1)
        .build()
        .expect("subscriber");
    let a_runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let publisher = publisher.activate(&a_runtime).expect("activate");
    let subscriber = subscriber.activate(&b_runtime).expect("activate");
    let input = Tracked {
        origin: Origin::Input,
        value: 42,
    };

    PANIC_SEED_DROP.with(|armed| armed.set(true));
    publisher
        .publish(&input)
        .expect("the push report runs no decode");
    assert_eq!(
        SEED_DROPS.with(Cell::get),
        0,
        "nothing decoded inside the send"
    );
    let refused = subscriber.counters().refused;
    let taken = catch_unwind(AssertUnwindSafe(|| {
        subscriber
            .try_recv()
            .map(|message| message.map(|value| value.value))
    }));
    assert!(taken.is_err(), "the decode unwinds at the take");
    assert_eq!(
        SEED_DROPS.with(Cell::get),
        1,
        "the old seed was destroyed once"
    );
    assert_eq!(
        REPLACEMENT_DROPS.with(Cell::get),
        1,
        "the installed replacement was destroyed once, by the take's cleanup"
    );
    assert_eq!(
        subscriber.counters().refused,
        refused + 1,
        "the frame is refused"
    );
    assert!(
        subscriber.try_recv().expect("receive").is_none(),
        "no partial value"
    );

    publisher.publish(&input).expect("publish");
    let received = subscriber.try_recv().expect("receive").expect("the value");
    assert_eq!((received.origin, received.value), (Origin::Replacement, 42));
    assert_eq!(
        SEED_DROPS.with(Cell::get),
        2,
        "a new seed was made and replaced"
    );
    drop(received);
    assert_eq!(
        REPLACEMENT_DROPS.with(Cell::get),
        2,
        "the lease drop destroyed its value once"
    );
}

// ------------------------------------------------------- RES-1: reentry from caller code

// RES-1 (R5-01's remaining edge): caller code that the SDK runs inside native
// work can hold application handles and call public SDK operations with them,
// before the native operation returns. The tests below make exactly those
// calls from the two places a safe client controls: an in-place send's fill
// closure (application code) and a binding method (a safe trait's
// implementation). They assert the boundary the native rule requires, not a
// mechanism: inside the native operation no hook runs, no owned value ends,
// nothing is decoded and the nested call uses no heap; nothing recorded is lost,
// and the requests run later, once, in an explicit delivery outside native work.
// A last test checks that a thread not inside native work still delivers while a
// native send on another thread is suspended: a process-wide suppression would
// fail it.

thread_local! {
    static FILL_HOOKS: Cell<Option<usize>> = const { Cell::new(None) };
    static FILL_NESTED: Cell<Option<usize>> = const { Cell::new(None) };
    static FILL_HEAP_CLEAN: Cell<Option<bool>> = const { Cell::new(None) };
    static FILL_NOTE_DROPS: Cell<Option<usize>> = const { Cell::new(None) };
    static FILL_DECODES: Cell<Option<usize>> = const { Cell::new(None) };
    static FILL_CLEARS: Cell<Option<usize>> = const { Cell::new(None) };
    static FILL_NESTED_SEND: Cell<Option<bool>> = const { Cell::new(None) };
    /// When set, `report_inside` follows its reports, inside the same binding
    /// call, with the explicit delivery on the saved application handle.
    static DELIVER_FROM_BINDING: Cell<bool> = const { Cell::new(false) };
    static BINDING_NESTED: Cell<Option<usize>> = const { Cell::new(None) };
    static BINDING_NESTED_HOOKS: Cell<Option<usize>> = const { Cell::new(None) };
    static BINDING_NESTED_HEAP_CLEAN: Cell<Option<bool>> = const { Cell::new(None) };
    static BINDING_NESTED_NOTE_DROPS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn reset_reentry() {
    for cell in [
        &FILL_HOOKS,
        &FILL_NESTED,
        &FILL_NOTE_DROPS,
        &FILL_DECODES,
        &FILL_CLEARS,
    ] {
        cell.with(|value| value.set(None));
    }
    for cell in [
        &BINDING_NESTED,
        &BINDING_NESTED_HOOKS,
        &BINDING_NESTED_NOTE_DROPS,
    ] {
        cell.with(|value| value.set(None));
    }
    for cell in [
        &FILL_HEAP_CLEAN,
        &FILL_NESTED_SEND,
        &BINDING_NESTED_HEAP_CLEAN,
    ] {
        cell.with(|value| value.set(None));
    }
    DELIVER_FROM_BINDING.with(|armed| armed.set(false));
}

/// Transport A, whose binding saves its port and can reenter, with a native
/// in-place publisher and serialized and owning clients of transport B; B
/// with a native publisher, the servers and its own serialized client of A.
struct Reentry {
    a_runtime: TransportRuntime,
    b_runtime: TransportRuntime,
    native_publisher: Publisher<NativeDoor, InPlace>,
    b_publisher: Publisher<NativeDoor, InPlace>,
    client: RpcClient<DoorState, DoorState>,
    owning_client: RpcClient<Note, Note>,
    server: RpcServer<DoorState, DoorState>,
    owning_server: RpcServer<Note, Note>,
    a_server: RpcServer<DoorState, DoorState>,
    b_client: RpcClient<DoorState, DoorState>,
}

fn reentry_world() -> Reentry {
    let bus = LendingBus::new();
    let a = reporting(bus, A);
    let b = reporting(bus, B);
    let native_publisher = Publisher::<NativeDoor>::on(&a, &entity("door", 8), 0x8002_u16)
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native publisher");
    let a_subscriber = Subscriber::<NativeDoor>::on(&a, entity("door", 3).get_resource_uri(0x8001))
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native subscriber");
    let client = RpcClient::<DoorState, DoorState>::on(
        &a,
        &entity("door", 1),
        entity("door", 2).get_resource_uri(METHOD),
    )
    .wire(DoorWire)
    .max_in_flight(2)
    .ttl(TTL)
    .build()
    .expect("a serialized client");
    let owning_client = RpcClient::<Note, Note>::on(
        &a,
        &entity("door", 1),
        entity("door", 5).get_resource_uri(METHOD),
    )
    .wire(NoteWire)
    .max_in_flight(2)
    .ttl(TTL)
    .build()
    .expect("an owning client");
    let a_server = RpcServer::<DoorState, DoorState>::on(&a, &entity("door", 7), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&caller(6)))
        .build()
        .expect("a server for B's client");
    let b_publisher = Publisher::<NativeDoor>::on(&b, &entity("door", 3), 0x8001_u16)
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("B's native publisher");
    let b_subscriber = Subscriber::<NativeDoor>::on(&b, entity("door", 8).get_resource_uri(0x8002))
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("B's native subscriber");
    let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&caller(1)))
        .build()
        .expect("a serialized server");
    let owning_server = RpcServer::<Note, Note>::on(&b, &entity("door", 5), METHOD)
        .wire(NoteWire)
        .clients(std::slice::from_ref(&caller(1)))
        .build()
        .expect("an owning server");
    let b_client = RpcClient::<DoorState, DoorState>::on(
        &b,
        &entity("door", 6),
        entity("door", 7).get_resource_uri(METHOD),
    )
    .wire(DoorWire)
    .max_in_flight(1)
    .ttl(TTL)
    .build()
    .expect("B's serialized client");
    let a_runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    let native_publisher: Publisher<NativeDoor, InPlace> =
        native_publisher.activate(&a_runtime).expect("activate");
    let _a_subscriber: Subscriber<NativeDoor, InPlace> =
        a_subscriber.activate(&a_runtime).expect("activate");
    let b_publisher: Publisher<NativeDoor, InPlace> =
        b_publisher.activate(&b_runtime).expect("activate");
    let _b_subscriber: Subscriber<NativeDoor, InPlace> =
        b_subscriber.activate(&b_runtime).expect("activate");
    Reentry {
        a_runtime,
        b_runtime,
        native_publisher,
        b_publisher,
        client: client.activate(&a_runtime).expect("activate"),
        owning_client: owning_client.activate(&a_runtime).expect("activate"),
        server: server.activate(&b_runtime).expect("activate"),
        owning_server: owning_server.activate(&b_runtime).expect("activate"),
        a_server: a_server.activate(&a_runtime).expect("activate"),
        b_client: b_client.activate(&b_runtime).expect("activate"),
    }
}

/// A separate owning call: its response decoded into a heap-owning `Note`, its
/// clear hook recording where its owner finished.
fn owning_call(world: &Reentry, text: &str) -> Call<Note> {
    let mut call = world
        .owning_client
        .invoke(&note("request"))
        .expect("a slot");
    let request = world
        .owning_server
        .try_recv()
        .expect("receive")
        .expect("the owning request");
    request.respond(&note(text)).expect("respond");
    {
        let reply = call.try_response().expect("poll").expect("its response");
        assert_eq!(reply.bytes, text.as_bytes());
    }
    call.__wake()
        .expect("the owning call's waker cell")
        .install_hook(second_hook);
    call
}

/// A serialized call of A whose response waits in A's binding queue, with
/// `hook` installed after everything recorded by setup was delivered.
fn answered_call(world: &Reentry, id: u32, hook: fn(&RouteWake, WakeEvent)) -> Call<DoorState> {
    let call = world.client.invoke(&door(id, 0)).expect("a slot");
    let request = world
        .server
        .try_recv()
        .expect("receive")
        .expect("the request");
    request.respond(&door(id + 100, 1)).expect("respond");
    let _ = world.a_runtime.deliver_deferred_wakes();
    let _ = world.b_runtime.deliver_deferred_wakes();
    call.__wake()
        .expect("the call's waker cell")
        .install_hook(hook);
    call
}

/// Records a wake request for transport `peer`'s serialized calls: its binding
/// reports readiness for that route, from outside any SDK operation.
fn record_readable(peer: u64) {
    let port = port_of(peer).expect("the transport's port");
    let route = serialized_responses(peer).expect("the serialized response route");
    port.readable(route.inbound.expect("a receive route"));
}

fn violation(violations: &mut Vec<String>, broken: bool, what: impl FnOnce() -> String) {
    if broken {
        violations.push(what());
    }
}

/// RES-1, the review's trace, from an in-place send's fill closure: the closure
/// calls the explicit delivery of its own transport and of another one. A's
/// recorded request runs a hook that ends a separate owning call. A nested
/// native send of the other transport stays possible inside the fill.
// [utest->req~ssr-heap-none~3]
// [utest->req~ssr-heap-slot-types~3]
#[test]
fn res1_an_in_place_fill_reentering_the_explicit_delivery_runs_no_hook_inside_the_native_send() {
    reset();
    reset_reentry();
    let world = reentry_world();
    SECOND.with(|slot| *slot.borrow_mut() = Some(owning_call(&world, "owned")));
    let first = answered_call(&world, 1, ending_hook);
    let other = world.b_client.invoke(&door(7, 0)).expect("B's slot");
    let request = world
        .a_server
        .try_recv()
        .expect("receive")
        .expect("B's request");
    request.respond(&door(107, 1)).expect("respond");
    let _ = world.a_runtime.deliver_deferred_wakes();
    let _ = world.b_runtime.deliver_deferred_wakes();
    other
        .__wake()
        .expect("B's call's waker cell")
        .install_hook(other_hook);
    record_readable(A);
    record_readable(B);
    assert!(
        world.a_runtime.deferred_wakes_pending(),
        "A's request is recorded"
    );
    assert!(
        world.b_runtime.deferred_wakes_pending(),
        "B's request is recorded"
    );
    let notes_before = count(&NOTE_DROPS);
    let (a_runtime, b_runtime, b_publisher) = (world.a_runtime, world.b_runtime, world.b_publisher);

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| {
            let (nested, report) = observe(Scope::Enrolled, || {
                a_runtime.deliver_deferred_wakes() + b_runtime.deliver_deferred_wakes()
            });
            FILL_NESTED.with(|value| value.set(Some(nested)));
            FILL_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            FILL_HOOKS.with(|value| value.set(Some(hook_runs())));
            FILL_NOTE_DROPS.with(|value| value.set(Some(count(&NOTE_DROPS))));
            let nested_send = b_publisher
                .publish_in_place(|init| init.into_initializer().id(5).open(1).finish())
                .is_ok();
            FILL_NESTED_SEND.with(|value| value.set(Some(nested_send)));
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    set_op(Op::Idle);

    let mut violations = Vec::new();
    violation(
        &mut violations,
        FILL_HOOKS.with(Cell::get) != Some(0),
        || {
            format!(
                "hooks ran inside the native send: {:?} (first's hook at {:?}, B's at {:?})",
                FILL_HOOKS.with(Cell::get),
                last_seen(&ENDING_SEEN),
                last_seen(&OTHER_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_NOTE_DROPS.with(Cell::get) != Some(notes_before),
        || {
            format!(
                "an owned value was destroyed inside the native send (at {:?})",
                last_seen(&NOTE_DROP_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "the nested SDK calls used the heap inside the native send".to_owned(),
    );
    violation(
        &mut violations,
        SECOND.with(|slot| slot.borrow().is_none()),
        || "the owning call was ended inside the native send".to_owned(),
    );
    violation(
        &mut violations,
        FILL_NESTED_SEND.with(Cell::get) != Some(true),
        || "a nested native send of the other transport was refused".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary (nested delivery returned {:?}):\n{}",
        FILL_NESTED.with(Cell::get),
        violations.join("\n")
    );

    // Nothing recorded was lost: each request runs once, outside native work.
    assert!(a_runtime.deferred_wakes_pending() && b_runtime.deferred_wakes_pending());
    set_op(Op::Deliver(A));
    assert!(a_runtime.deliver_deferred_wakes() >= 1);
    set_op(Op::Deliver(B));
    assert!(b_runtime.deliver_deferred_wakes() >= 1);
    set_op(Op::Idle);
    assert_eq!(count(&ENDING_RUNS), 1, "first's hook ran once");
    assert_eq!(
        last_seen(&ENDING_SEEN),
        Some(Seen {
            op: Op::Deliver(A),
            in_binding: false
        })
    );
    assert_eq!(count(&OTHER_RUNS), 1, "B's call's hook ran once");
    assert_eq!(
        last_seen(&OTHER_SEEN),
        Some(Seen {
            op: Op::Deliver(B),
            in_binding: false
        })
    );
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before + 1,
        "the owning value was destroyed once"
    );
    assert_eq!(
        last_seen(&NOTE_DROP_SEEN),
        Some(Seen {
            op: Op::Deliver(A),
            in_binding: false
        })
    );
    drop(first);
    drop(other);
}

/// RES-1 from a binding method: inside the native send's `publish`, the
/// binding reports, then runs the explicit delivery on an application handle
/// it holds.
// [utest->req~ssr-heap-none~3]
// [utest->req~ssr-heap-slot-types~3]
#[test]
fn res1_a_binding_reentering_the_explicit_delivery_runs_no_hook_inside_its_native_call() {
    reset();
    reset_reentry();
    let world = reentry_world();
    SECOND.with(|slot| *slot.borrow_mut() = Some(owning_call(&world, "owned")));
    let first = answered_call(&world, 1, ending_hook);
    let notes_before = count(&NOTE_DROPS);
    RUNTIME.with(|runtime| runtime.set(Some(world.a_runtime)));
    DELIVER_FROM_BINDING.with(|armed| armed.set(true));
    TRIGGER.with(|trigger| trigger.set(Some((A, Point::Send))));

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| init.into_initializer().id(8).open(0).finish())
        .expect("the native send");
    set_op(Op::Idle);
    DELIVER_FROM_BINDING.with(|armed| armed.set(false));
    RUNTIME.with(|runtime| runtime.set(None));

    assert!(
        REPORTS.with(Cell::get) >= 5,
        "the binding reported from inside its call"
    );
    let mut violations = Vec::new();
    violation(
        &mut violations,
        BINDING_NESTED_HOOKS.with(Cell::get) != Some(0),
        || {
            format!(
                "hooks ran inside the binding call: {:?} (at {:?})",
                BINDING_NESTED_HOOKS.with(Cell::get),
                last_seen(&ENDING_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        BINDING_NESTED_NOTE_DROPS.with(Cell::get) != Some(0),
        || {
            format!(
                "an owned value was destroyed inside the binding call (at {:?})",
                last_seen(&NOTE_DROP_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        BINDING_NESTED_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "the nested delivery used the heap inside the binding call".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary (nested delivery returned {:?}):\n{}",
        BINDING_NESTED.with(Cell::get),
        violations.join("\n")
    );

    set_op(Op::Deliver(A));
    assert!(world.a_runtime.deliver_deferred_wakes() >= 1);
    set_op(Op::Idle);
    assert_eq!(count(&ENDING_RUNS), 1, "first's hook ran once");
    assert_eq!(
        last_seen(&ENDING_SEEN),
        Some(Seen {
            op: Op::Deliver(A),
            in_binding: false
        })
    );
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before + 1,
        "the owning value was destroyed once"
    );
    let reply = {
        let mut first = first;
        set_op(Op::OwnTake);
        let value = first.try_response().expect("poll").map(|reply| *reply);
        set_op(Op::Idle);
        value
    };
    assert_eq!(
        reply,
        Some(door(101, 1)),
        "the reported response is the call's own to take"
    );
}

/// RES-1, the public cell edges: the fill wakes one call's cell and clears
/// another's. The hooks they would run inline are caller code.
// [utest->req~ssr-heap-none~3]
#[test]
fn res1_an_in_place_fill_waking_or_clearing_a_cell_runs_no_hook_inside_the_native_send() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let third = answered_call(&world, 3, third_hook);
    let fifth = answered_call(&world, 5, serial_call_hook);
    let (third_cell, fifth_cell) = (
        third.__wake().expect("the third call's cell"),
        fifth.__wake().expect("the fifth call's cell"),
    );
    // Setup's own deliveries may already have run these hooks: count from here.
    let (wakes_before, clears_before) = (count(&THIRD_RUNS), count(&SERIAL_CALL_CLEARS));

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| {
            let ((), report) = observe(Scope::Enrolled, || {
                third_cell.wake();
                fifth_cell.clear();
            });
            FILL_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            FILL_HOOKS.with(|value| value.set(Some(count(&THIRD_RUNS) - wakes_before)));
            FILL_CLEARS.with(|value| value.set(Some(count(&SERIAL_CALL_CLEARS) - clears_before)));
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    set_op(Op::Idle);

    let mut violations = Vec::new();
    violation(
        &mut violations,
        FILL_HOOKS.with(Cell::get) != Some(0),
        || {
            format!(
                "the wake hook ran inside the native send (at {:?})",
                last_seen(&THIRD_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_CLEARS.with(Cell::get) != Some(0),
        || {
            format!(
                "the clear hook ran inside the native send (at {:?})",
                last_seen(&SERIAL_CALL_CLEAR_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "the cell calls used the heap inside the native send".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary:\n{}",
        violations.join("\n")
    );

    // The wake is not lost: the explicit delivery runs it once, outside.
    set_op(Op::Deliver(A));
    assert!(world.a_runtime.deliver_deferred_wakes() >= 1);
    set_op(Op::Idle);
    assert_eq!(
        count(&THIRD_RUNS),
        wakes_before + 1,
        "the recorded wake ran once"
    );
    assert_eq!(
        last_seen(&THIRD_SEEN),
        Some(Seen {
            op: Op::Deliver(A),
            in_binding: false
        })
    );
    assert_eq!(
        count(&SERIAL_CALL_CLEARS),
        clears_before,
        "the clear left no deferred hook behind"
    );
    drop(third);
    drop(fifth);
}

/// RES-1, a direct serialized owner edge: the fill drops a separate owning
/// call. Its owned value and registration end only outside native work, on
/// the route's next own operation, and exactly once.
// [utest->req~ssr-heap-none~3]
// [utest->req~ssr-heap-slot-types~3]
#[test]
fn res1_an_in_place_fill_dropping_an_owning_call_ends_no_value_inside_the_native_send() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let mut second = Some(owning_call(&world, "owned"));
    let notes_before = count(&NOTE_DROPS);

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| {
            let ((), report) = observe(Scope::Enrolled, || drop(second.take()));
            FILL_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            FILL_NOTE_DROPS.with(|value| value.set(Some(count(&NOTE_DROPS))));
            FILL_CLEARS.with(|value| value.set(Some(count(&SECOND_CLEARS))));
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    set_op(Op::Idle);

    let mut violations = Vec::new();
    violation(
        &mut violations,
        FILL_NOTE_DROPS.with(Cell::get) != Some(notes_before),
        || {
            format!(
                "the owned value was destroyed inside the native send (at {:?})",
                last_seen(&NOTE_DROP_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_CLEARS.with(Cell::get) != Some(0),
        || {
            format!(
                "the clear hook ran inside the native send (at {:?})",
                last_seen(&SECOND_CLEAR_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "the drop used the heap inside the native send".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary:\n{}",
        violations.join("\n")
    );

    // The route's next own operation, outside native work, finishes the end.
    let request = note("next");
    set_op(Op::OwnTake);
    let next = world.owning_client.invoke(&request).expect("a slot");
    set_op(Op::Idle);
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before + 1,
        "the owned value was destroyed once"
    );
    assert_eq!(
        last_seen(&NOTE_DROP_SEEN),
        Some(Seen {
            op: Op::OwnTake,
            in_binding: false
        })
    );
    assert_eq!(
        count(&SECOND_CLEARS),
        1,
        "its registration was cleared once"
    );
    // The next call may reuse the freed slot, whose cell still carries the
    // owning call's hook: give it one that counts no clear before it ends.
    next.__wake()
        .expect("the next call's cell")
        .install_hook(third_hook);
    drop(next);
    drop(request);
    assert_eq!(count(&SECOND_CLEARS), 1, "and never again");
}

/// RES-1, a serialized own poll edge: the fill polls a separate owning call
/// whose response waits in the binding's queue. Nothing is pulled or decoded
/// inside native work; the response stays the call's own to take afterwards.
// [utest->req~ssr-heap-none~3]
#[test]
fn res1_an_in_place_fill_polling_an_owning_call_decodes_nothing_inside_the_native_send() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let mut fourth = world
        .owning_client
        .invoke(&note("request"))
        .expect("a slot");
    let request = world
        .owning_server
        .try_recv()
        .expect("receive")
        .expect("the owning request");
    request.respond(&note("answer")).expect("respond");
    let decodes_before = count(&DECODES);

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| {
            let (_, report) = observe(Scope::Enrolled, || {
                fourth.try_response().map(|reply| reply.is_some())
            });
            FILL_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            FILL_DECODES.with(|value| value.set(Some(count(&DECODES))));
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    set_op(Op::Idle);

    let mut violations = Vec::new();
    violation(
        &mut violations,
        FILL_DECODES.with(Cell::get) != Some(decodes_before),
        || {
            format!(
                "a value was decoded inside the native send (at {:?})",
                last_seen(&DECODE_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "the nested poll used the heap inside the native send".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary:\n{}",
        violations.join("\n")
    );

    set_op(Op::OwnTake);
    let text = fourth
        .try_response()
        .expect("poll")
        .map(|reply| reply.bytes.clone());
    set_op(Op::Idle);
    assert_eq!(
        text.as_deref(),
        Some(&b"answer"[..]),
        "the response is still the call's to take"
    );
    assert_eq!(
        last_seen(&DECODE_SEEN),
        Some(Seen {
            op: Op::OwnTake,
            in_binding: false
        })
    );
}

/// RES-1's progress control: while a native send on another thread is
/// suspended inside its fill, this thread, which is not inside native work,
/// runs the explicit delivery and its hooks. A boundary enforced by
/// process-wide suppression would leave the request recorded here.
#[test]
fn res1_independent_thread_delivery_progresses_while_a_native_send_is_suspended() {
    reset();
    reset_reentry();
    let world = reentry_world();
    SECOND.with(|slot| *slot.borrow_mut() = Some(owning_call(&world, "owned")));
    let first = answered_call(&world, 1, ending_hook);
    record_readable(A);
    let notes_before = count(&NOTE_DROPS);
    let (entered, entered_seen) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let publisher = world.native_publisher;
    let sender = std::thread::spawn(move || {
        publisher
            .publish_in_place(|init| {
                let _ = entered.send(());
                // Bounded: the test releases it, or it gives up.
                let _ = released.recv_timeout(Duration::from_secs(20));
                init.into_initializer().id(8).open(0).finish()
            })
            .is_ok()
    });
    entered_seen
        .recv_timeout(Duration::from_secs(20))
        .expect("the native send entered its fill");

    set_op(Op::Deliver(A));
    let delivered = world.a_runtime.deliver_deferred_wakes();
    set_op(Op::Idle);
    let _ = release.send(());
    assert!(
        sender.join().expect("the sender thread"),
        "the native send completed"
    );

    assert!(
        delivered >= 1,
        "the independent delivery ran while the native send was suspended"
    );
    assert_eq!(count(&ENDING_RUNS), 1, "first's hook ran once, here");
    assert_eq!(
        last_seen(&ENDING_SEEN),
        Some(Seen {
            op: Op::Deliver(A),
            in_binding: false
        })
    );
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before + 1,
        "the owning value ended here, once"
    );
    drop(first);
}

/// RES-1, serialized request owners ended inside native work: the fill drops
/// two received owning requests. Their decoded values end only outside native
/// work, on the request route's next own operation, once each. Neither
/// explicit delivery is a path of that route, so neither ends them.
// [utest->req~ssr-heap-none~3]
// [utest->req~ssr-heap-slot-types~3]
#[test]
fn res1_an_in_place_fill_ending_serialized_requests_destroys_nothing_until_the_routes_next_take() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let (one, two) = (note("one"), note("two"));
    let first_call = world.owning_client.invoke(&one).expect("a slot");
    let second_call = world.owning_client.invoke(&two).expect("a slot");
    let mut requests = vec![
        world
            .owning_server
            .try_recv()
            .expect("receive")
            .expect("the first request"),
        world
            .owning_server
            .try_recv()
            .expect("receive")
            .expect("the second request"),
    ];
    let notes_before = count(&NOTE_DROPS);

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| {
            let ((), report) = observe(Scope::Enrolled, || requests.clear());
            FILL_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            FILL_NOTE_DROPS.with(|value| value.set(Some(count(&NOTE_DROPS))));
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    set_op(Op::Idle);

    let mut violations = Vec::new();
    violation(
        &mut violations,
        FILL_NOTE_DROPS.with(Cell::get) != Some(notes_before),
        || {
            format!(
                "a request's owned value was destroyed inside the native send (at {:?})",
                last_seen(&NOTE_DROP_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "ending the requests used the heap inside the native send".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary:\n{}",
        violations.join("\n")
    );

    set_op(Op::Deliver(A));
    let _ = world.a_runtime.deliver_deferred_wakes();
    set_op(Op::Deliver(B));
    let _ = world.b_runtime.deliver_deferred_wakes();
    set_op(Op::Idle);
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before,
        "no explicit delivery ends a due request"
    );

    set_op(Op::OwnTake);
    let next = world.owning_server.try_recv().expect("receive");
    set_op(Op::Idle);
    assert!(next.is_none(), "no third request");
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before + 2,
        "both request values destroyed, once each"
    );
    assert_eq!(
        last_seen(&NOTE_DROP_SEEN),
        Some(Seen {
            op: Op::OwnTake,
            in_binding: false
        })
    );
    drop((first_call, second_call, one, two));
}

/// RES-1, a by-value input of a refused call: the fill responds to a received
/// owning request on its serialized response route. The respond is refused by
/// name and sends nothing; the request it consumed ends nothing inside native
/// work and is released by the request route's next own operation.
// [utest->req~ssr-heap-none~3]
// [utest->req~ssr-heap-slot-types~3]
#[test]
fn res1_an_in_place_fill_responding_on_a_serialized_route_is_refused_and_ends_nothing() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let ask = note("request");
    let mut call = world.owning_client.invoke(&ask).expect("a slot");
    let mut request = Some(
        world
            .owning_server
            .try_recv()
            .expect("receive")
            .expect("the request"),
    );
    let answer = note("answer");
    let notes_before = count(&NOTE_DROPS);
    let mut refused = None;

    set_op(Op::NativeSend);
    world
        .native_publisher
        .publish_in_place(|init| {
            let (outcome, report) = observe(Scope::Enrolled, || {
                request.take().map(|request| request.respond(&answer))
            });
            refused = outcome;
            FILL_HEAP_CLEAN.with(|value| value.set(Some(report.is_clean())));
            FILL_NOTE_DROPS.with(|value| value.set(Some(count(&NOTE_DROPS))));
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    set_op(Op::Idle);

    let mut violations = Vec::new();
    violation(
        &mut violations,
        !matches!(refused, Some(Err(SendError::InsideNativeWork))),
        || format!("the nested respond was not refused by name: {refused:?}"),
    );
    violation(
        &mut violations,
        FILL_NOTE_DROPS.with(Cell::get) != Some(notes_before),
        || {
            format!(
                "the consumed request's value was destroyed inside the native send (at {:?})",
                last_seen(&NOTE_DROP_SEEN)
            )
        },
    );
    violation(
        &mut violations,
        FILL_HEAP_CLEAN.with(Cell::get) != Some(true),
        || "the refused respond used the heap inside the native send".to_owned(),
    );
    assert!(
        violations.is_empty(),
        "RES-1 boundary:\n{}",
        violations.join("\n")
    );

    assert!(
        call.try_response().expect("poll").is_none(),
        "the refused response was never sent"
    );
    set_op(Op::OwnTake);
    assert!(world.owning_server.try_recv().expect("receive").is_none());
    set_op(Op::Idle);
    assert_eq!(
        count(&NOTE_DROPS),
        notes_before + 1,
        "the consumed request's value, once"
    );
    assert_eq!(
        last_seen(&NOTE_DROP_SEEN),
        Some(Seen {
            op: Op::OwnTake,
            in_binding: false
        })
    );
    drop((call, ask, answer));
}

thread_local! {
    static HOOK_PUBLISHER: RefCell<Option<Publisher<NativeDoor, InPlace>>> = const { RefCell::new(None) };
    static HOOK_RUNTIME: Cell<Option<TransportRuntime>> = const { Cell::new(None) };
    static HOOK_NESTED: Cell<Option<usize>> = const { Cell::new(None) };
    static HOOK_SENT: Cell<Option<bool>> = const { Cell::new(None) };
}

/// A hook that, from the explicit delivery, starts a native send whose fill
/// reenters the delivery; then, back outside native work, delivers again.
fn native_sending_hook(_cell: &RouteWake, event: WakeEvent) {
    if event != WakeEvent::Wake {
        return;
    }
    let Some(runtime) = HOOK_RUNTIME.with(Cell::get) else {
        return;
    };
    HOOK_PUBLISHER.with(|publisher| {
        let publisher = publisher.borrow();
        let Some(publisher) = publisher.as_ref() else {
            return;
        };
        let sent = publisher.publish_in_place(|init| {
            HOOK_NESTED.with(|nested| nested.set(Some(runtime.deliver_deferred_wakes())));
            init.into_initializer().id(9).open(0).finish()
        });
        HOOK_SENT.with(|value| value.set(Some(sent.is_ok())));
    });
    let _ = runtime.deliver_deferred_wakes();
}

/// RES-1 nesting from the outside in: a hook that the explicit delivery runs
/// starts a native send. Its fill's delivery runs nothing; once the send has
/// returned, the hook is outside native work again and can deliver. Every
/// recorded request runs exactly once.
#[test]
fn res1_a_hook_starting_a_native_send_delivers_nothing_from_its_fill() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let first = answered_call(&world, 1, native_sending_hook);
    let third = answered_call(&world, 3, third_hook);
    HOOK_PUBLISHER.with(|slot| *slot.borrow_mut() = Some(world.native_publisher));
    HOOK_RUNTIME.with(|slot| slot.set(Some(world.a_runtime)));
    HOOK_NESTED.with(|slot| slot.set(None));
    HOOK_SENT.with(|slot| slot.set(None));
    let third_before = count(&THIRD_RUNS);
    record_readable(A);

    set_op(Op::Deliver(A));
    let delivered = world.a_runtime.deliver_deferred_wakes();
    set_op(Op::Idle);
    HOOK_RUNTIME.with(|slot| slot.set(None));
    HOOK_PUBLISHER.with(|slot| *slot.borrow_mut() = None);

    assert!(delivered >= 1);
    assert_eq!(
        HOOK_SENT.with(Cell::get),
        Some(true),
        "the hook's native send completed"
    );
    assert_eq!(
        HOOK_NESTED.with(Cell::get),
        Some(0),
        "the fill's delivery ran nothing"
    );
    assert_eq!(
        count(&THIRD_RUNS),
        third_before + 1,
        "the other request ran exactly once"
    );
    assert_eq!(
        world.a_runtime.deliver_deferred_wakes(),
        0,
        "nothing was left or repeated"
    );
    drop((first, third));
}

/// RES-1 keeps coalescing: several wakes of one cell inside native work leave
/// one recorded request, and the explicit delivery runs its hook once.
#[test]
fn res1_wakes_recorded_inside_native_work_coalesce_and_run_once() {
    reset();
    reset_reentry();
    let world = reentry_world();
    let third = answered_call(&world, 3, third_hook);
    let cell = third.__wake().expect("the call's cell");
    let before = count(&THIRD_RUNS);

    world
        .native_publisher
        .publish_in_place(|init| {
            cell.wake();
            cell.wake();
            cell.wake();
            init.into_initializer().id(8).open(0).finish()
        })
        .expect("the native send");
    assert_eq!(count(&THIRD_RUNS), before, "no hook inside native work");

    set_op(Op::Deliver(A));
    assert!(world.a_runtime.deliver_deferred_wakes() >= 1);
    set_op(Op::Idle);
    assert_eq!(
        count(&THIRD_RUNS),
        before + 1,
        "three wakes, one request, one run"
    );
    assert_eq!(world.a_runtime.deliver_deferred_wakes(), 0, "nothing left");
    drop(third);
}
