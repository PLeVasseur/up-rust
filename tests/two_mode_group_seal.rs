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

//! `enter_runtime_all` seals, when it returns, the startup memories of the
//! setups it pulled, and only those.
//!
//! The oracles are public observations only: whether a placement, a route
//! build, a setup start or a runtime entry on a memory is refused with
//! `RegionSealed`, a counting `RegionSource`, `accounting()`, and caller-code
//! inputs, collectors and bindings. Sealing is shown through a setup kept alive
//! outside the call wherever the caller's own handle would be refused anyway,
//! because a transport on its memory entered runtime.
//!
//! Not shown here: which of the seal paths sealed a memory. In particular
//! the last-claim seal is not distinguished from the group return when both
//! apply. The two tests at the end observe growths whose source calls are in
//! progress while a group return seals their memory: through a channel in
//! caller code, not through a test hook of the SDK.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::wildcard_enum_match_arm,
    clippy::too_many_lines,
    clippy::result_large_err,
    missing_docs
)]

use core::cell::RefCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[path = "support/review_doubles.rs"]
mod doubles;
use doubles::*;

use up_rust_core::communication::two_mode::Subscriber;
use up_rust_core::memory::{RegionSource, StartupMemory};
use up_rust_core::transport::binding::{
    BindingRefusal, BindingRoute, BindingSetup, Capabilities, PreparedRoute, RouteDeclaration,
    RouteKind, RuntimePort,
};
use up_rust_core::transport::local::{
    LocalBindingSetup, LocalError, LocalReceive, LocalRetainedFrame, LocalTransportSetup,
};
use up_rust_core::transport::qos::QosSupport;
use up_rust_core::transport::{
    enter_runtime_all, ReceiveBudget, StartupError, TransportRuntime, TransportSetup,
};
use up_rust_core::wire::RuntimeHeap;

type MemoryError = up_rust_core::memory::StartupError;

const WALL: u64 = 2_000_000_000_000;

fn clock() -> &'static Clock {
    Clock::leak(1_000_000_000, WALL)
}

/// A clock whose wall time cannot be read: `enter_runtime` refuses it before
/// it places anything.
fn unreadable_wall_clock() -> &'static Clock {
    Clock::leak(1_000_000_000, u64::MAX)
}

/// A heap-backed region source that counts its requests.
struct CountingHeap(AtomicUsize);

impl RegionSource for CountingHeap {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Some(Box::leak(Box::new_uninit_slice(min_len)))
    }
}

fn counting_memory() -> (StartupMemory, &'static CountingHeap) {
    let source: &'static CountingHeap = Box::leak(Box::new(CountingHeap(AtomicUsize::new(0))));
    (
        StartupMemory::from_source(source, 64 * 1024).unwrap(),
        source,
    )
}

fn wire() -> U32Wire {
    U32Wire { hook: None }
}

fn handoff(memory: &StartupMemory) -> TransportSetup {
    TransportSetup::handoff_on(memory, clock(), HandoffDouble(Shared::leak())).unwrap()
}

/// Builds one receive route on `setup`, each with its own topic.
fn route(setup: &TransportSetup) -> Result<(), StartupError> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let resource = 0x8001 + u16::try_from(NEXT.fetch_add(1, Ordering::SeqCst) % 0x7000).unwrap();
    Subscriber::<u32>::on(setup, uri(9, resource))
        .wire(wire())
        .build()
        .map(|_| ())
}

fn sealed(result: Result<(), StartupError>) -> bool {
    matches!(result, Err(StartupError::Memory(MemoryError::RegionSealed)))
}

fn placement_sealed(memory: &StartupMemory) -> bool {
    matches!(memory.bytes(64), Err(MemoryError::RegionSealed))
}

/// A handoff binding that runs `hook` in its `into_running`, which a setup's
/// runtime entry calls after its last placement (through `binding.start`).
struct Hooked {
    shared: &'static Shared,
    hook: Box<dyn FnOnce() -> Result<(), BindingRefusal> + Send>,
}

impl BindingSetup for Hooked {
    type Running = HandoffRunning;
    fn name(&self) -> &'static str {
        "hooked-double"
    }
    fn capabilities(&self) -> Capabilities {
        capabilities()
    }
    fn qos_support(&self, _: RouteKind) -> QosSupport {
        all_qos()
    }
    fn prepare_route(
        &mut self,
        route: &RouteDeclaration<'_>,
    ) -> Result<PreparedRoute, BindingRefusal> {
        if let Some(inbound) = route.inbound {
            self.shared.inbound.lock().unwrap().push(inbound);
        }
        Ok(PreparedRoute::new(BindingRoute(0), RuntimeHeap::None))
    }
    fn into_running(self, port: RuntimePort) -> Result<HandoffRunning, BindingRefusal> {
        (self.hook)()?;
        let _ = self.shared.port.set(port);
        Ok(HandoffRunning(self.shared))
    }
}

fn hooked(
    memory: &StartupMemory,
    hook: impl FnOnce() -> Result<(), BindingRefusal> + Send + 'static,
) -> TransportSetup {
    TransportSetup::handoff_on(
        memory,
        clock(),
        Hooked {
            shared: Shared::leak(),
            hook: Box::new(hook),
        },
    )
    .unwrap()
}

/// A setup whose binding refuses to start.
fn refusing(memory: &StartupMemory) -> TransportSetup {
    hooked(memory, || Err(BindingRefusal("refused by the test")))
}

/// Keeps only the first runtime and stops pulling: an early-stopping collector.
struct First(Option<TransportRuntime>);

impl FromIterator<TransportRuntime> for First {
    fn from_iter<I: IntoIterator<Item = TransportRuntime>>(iter: I) -> Self {
        Self(iter.into_iter().next())
    }
}

/// G1 (oracle M-G and, through the refused setup start, M-R). After a group
/// over one setup returns `Ok`, a setup on the same memory that stayed outside
/// the call is refused a route and runtime entry, also after a refused new
/// setup, the caller's handle is refused, and none of those refusals asks the
/// source for memory or changes the memory's accounting.
#[test]
fn a_group_return_seals_the_memory_for_a_setup_kept_outside_it() {
    let (memory, source) = counting_memory();
    let outside = handoff(&memory);
    let pulled = handoff(&memory);
    let runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![pulled]).unwrap();
    assert_eq!(runtimes.len(), 1);
    let asked = source.0.load(Ordering::SeqCst);
    let accounting = memory.accounting();
    assert!(
        sealed(route(&outside)),
        "a route on the outside setup is refused"
    );
    assert!(
        matches!(
            TransportSetup::try_handoff_on(&memory, clock(), HandoffDouble(Shared::leak())),
            Err(refused) if matches!(refused.error(), StartupError::Memory(MemoryError::RegionSealed))
        ),
        "a new setup is refused"
    );
    assert!(
        sealed(route(&outside)),
        "a refused setup start leaves the memory sealed"
    );
    assert!(placement_sealed(&memory), "the caller's handle is refused");
    assert!(
        matches!(
            outside.enter_runtime(),
            Err(StartupError::Memory(MemoryError::RegionSealed))
        ),
        "the outside setup's runtime entry is refused"
    );
    assert_eq!(
        source.0.load(Ordering::SeqCst),
        asked,
        "no refusal asked the source"
    );
    assert_eq!(
        memory.accounting(),
        accounting,
        "no refusal changed the memory"
    );
}

/// G2 (oracles M-G, M-G-ok and M-G-late). A group whose only setup refuses
/// still seals that setup's memory when it returns: a placement, a value
/// placement (which returns the value) and a new setup are refused, with no
/// source request. Two refusals are run: one by the binding's start, after
/// every placement, and one by the unreadable wall clock, before any. A new
/// initialization on a fresh memory succeeds.
#[test]
fn a_refused_group_seals_the_memory_of_the_setup_that_refused() {
    let unreadable = |memory: &StartupMemory| {
        TransportSetup::handoff_on(
            memory,
            unreadable_wall_clock(),
            HandoffDouble(Shared::leak()),
        )
        .unwrap()
    };
    type Make = fn(&StartupMemory) -> TransportSetup;
    let cases: [(&str, Make); 2] = [("binding start", refusing), ("wall clock", unreadable)];
    for (label, make) in cases {
        let (memory, source) = counting_memory();
        let refused = enter_runtime_all::<Vec<TransportRuntime>, _>(vec![make(&memory)]);
        assert!(refused.is_err(), "{label}: the group refused");
        let asked = source.0.load(Ordering::SeqCst);
        assert!(placement_sealed(&memory), "{label}: a placement is refused");
        let value = memory.try_place(String::from("kept")).unwrap_err();
        assert_eq!(value.error(), MemoryError::RegionSealed, "{label}");
        assert_eq!(value.into_value(), "kept", "{label}: the value came back");
        let shared = Shared::leak();
        let setup =
            TransportSetup::try_handoff_on(&memory, clock(), HandoffDouble(shared)).unwrap_err();
        assert!(
            matches!(
                setup.error(),
                StartupError::Memory(MemoryError::RegionSealed)
            ),
            "{label}: a new setup is refused"
        );
        let HandoffDouble(back) = setup.into_value();
        assert!(
            core::ptr::eq(back, shared),
            "{label}: the binding came back"
        );
        assert_eq!(
            source.0.load(Ordering::SeqCst),
            asked,
            "{label}: no refusal asked the source"
        );
    }
    let (fresh, _) = counting_memory();
    let setup = handoff(&fresh);
    route(&setup).expect("a fresh memory serves a new setup");
    let runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![setup]).unwrap();
    assert_eq!(runtimes.len(), 1, "and it enters runtime");
}

/// G3 (oracle M-G). A borrowed input: `by_ref().take(1)` pulls only the first
/// setup. A setup left in the iterator on the pulled setup's memory is refused
/// a route and runtime entry; one left there on another memory is served and
/// enters runtime, and its memory still takes placements.
#[test]
fn a_setup_left_in_a_borrowed_input_shares_only_its_memorys_seal() {
    let shared_memory = memory();
    let other_memory = memory();
    let mut input = vec![handoff(&shared_memory), handoff(&shared_memory)].into_iter();
    let entered: Vec<TransportRuntime> = enter_runtime_all(input.by_ref().take(1)).unwrap();
    assert_eq!(entered.len(), 1);
    let left = input.next().unwrap();
    assert!(sealed(route(&left)), "same memory: route refused");
    assert!(
        matches!(
            left.enter_runtime(),
            Err(StartupError::Memory(MemoryError::RegionSealed))
        ),
        "same memory: entry refused"
    );

    let third = memory();
    let mut input = vec![handoff(&third), handoff(&other_memory)].into_iter();
    let entered: Vec<TransportRuntime> = enter_runtime_all(input.by_ref().take(1)).unwrap();
    assert_eq!(entered.len(), 1);
    let left = input.next().unwrap();
    assert!(
        !placement_sealed(&other_memory),
        "another memory: still takes placements"
    );
    route(&left).expect("another memory: the left setup is served");
    left.enter_runtime().expect("and enters runtime");
}

/// A lazy input with a constructor counter, collected by an early-stopping
/// collector: only one setup is constructed, and its memory is sealed (a
/// setup kept outside on it is refused a route).
#[test]
fn a_lazy_input_constructs_one_setup_for_an_early_stopping_collector_and_seals_its_memory() {
    let first = memory();
    let outside = handoff(&first);
    let constructed = AtomicUsize::new(0);
    let input = (0..4).map(|_| {
        constructed.fetch_add(1, Ordering::SeqCst);
        handoff(&first)
    });
    let First(runtime) = enter_runtime_all(input).unwrap();
    assert!(runtime.is_some());
    assert_eq!(
        constructed.load(Ordering::SeqCst),
        1,
        "only one setup was constructed"
    );
    assert!(sealed(route(&outside)), "its memory is sealed");
}

/// An early-stopping collector over setups on two memories: the first, pulled,
/// memory is sealed; the second setup is dropped without entering runtime, and
/// its memory still takes placements and serves a setup.
#[test]
fn an_early_stopping_collector_seals_only_the_pulled_setups_memory() {
    let first = memory();
    let second = memory();
    let outside_first = handoff(&first);
    let outside_second = handoff(&second);
    let First(runtime) = enter_runtime_all(vec![handoff(&first), handoff(&second)]).unwrap();
    assert!(runtime.is_some());
    assert!(
        sealed(route(&outside_first)),
        "the pulled setup's memory is sealed"
    );
    assert!(
        !placement_sealed(&second),
        "the unpulled setup's memory still takes placements"
    );
    route(&outside_second).expect("and still serves a setup");
}

/// A nested call inside the input's `next`. Before the outer call pulls
/// anything, the nested call over a setup on M2 returns: M2 is sealed, and M1
/// still places and serves a setup. The outer call then pulls a setup on M1,
/// which enters, and one on M2, built before the nested call, which is refused
/// `RegionSealed`. After the outer return M1 is sealed too.
#[test]
fn a_call_nested_in_the_input_seals_its_own_memories_when_it_returns() {
    let m1: &'static StartupMemory = Box::leak(Box::new(memory()));
    let m2: &'static StartupMemory = Box::leak(Box::new(memory()));
    let outside_m1 = handoff(m1);
    let outside_m2 = handoff(m2);
    let mut pending = vec![handoff(m2), handoff(m1)];
    let mut nested = Some(handoff(m2));
    let observed = RefCell::new(None);
    let input = core::iter::from_fn(|| {
        if let Some(inner) = nested.take() {
            let entered: Vec<TransportRuntime> = enter_runtime_all(vec![inner]).unwrap();
            *observed.borrow_mut() = Some((
                entered.len(),
                sealed(route(&outside_m2)),
                placement_sealed(m1),
                route(&outside_m1).is_ok(),
            ));
        }
        pending.pop()
    });
    let outer = enter_runtime_all::<Vec<TransportRuntime>, _>(input);
    assert_eq!(
        observed.into_inner(),
        Some((1, true, false, true)),
        "after the nested return: one runtime, M2 sealed, M1 still places and serves a setup"
    );
    assert!(
        matches!(outer, Err(StartupError::Memory(MemoryError::RegionSealed))),
        "the outer pull of a setup on M2 is refused by its own entry"
    );
    assert!(sealed(route(&outside_m1)), "the outer return sealed M1");
}

thread_local! {
    static BEFORE_COLLECT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// Runs the thread's `BEFORE_COLLECT` action, then collects everything.
struct NestingCollector(Vec<TransportRuntime>);

impl FromIterator<TransportRuntime> for NestingCollector {
    fn from_iter<I: IntoIterator<Item = TransportRuntime>>(iter: I) -> Self {
        if let Some(action) = BEFORE_COLLECT.with(|slot| slot.borrow_mut().take()) {
            action();
        }
        Self(iter.into_iter().collect())
    }
}

/// A nested call inside the collector's `from_iter`, before it pulls: the
/// nested return seals M2 and leaves M1 placing; the outer call then enters
/// its setup on M1, and its return seals M1.
#[test]
fn a_call_nested_in_the_collector_seals_its_own_memories_when_it_returns() {
    let m1: &'static StartupMemory = Box::leak(Box::new(memory()));
    let m2: &'static StartupMemory = Box::leak(Box::new(memory()));
    let outside_m1 = handoff(m1);
    let outside_m2 = handoff(m2);
    let observed: &'static Mutex<Option<(bool, bool)>> = Box::leak(Box::new(Mutex::new(None)));
    let inner = handoff(m2);
    BEFORE_COLLECT.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            let _: Vec<TransportRuntime> = enter_runtime_all(vec![inner]).unwrap();
            *observed.lock().unwrap() = Some((sealed(route(&outside_m2)), placement_sealed(m1)));
        }));
    });
    let NestingCollector(outer) = enter_runtime_all(vec![handoff(m1)]).unwrap();
    assert_eq!(outer.len(), 1, "the outer setup entered");
    assert_eq!(
        *observed.lock().unwrap(),
        Some((true, false)),
        "after the nested return: M2 sealed, M1 still places"
    );
    assert!(sealed(route(&outside_m1)), "the outer return sealed M1");
}

/// A nested call inside a binding's `start`, during the outer setup's entry
/// on M1: the nested return seals M2 and leaves a setup on M1 served; the
/// outer setup still enters, and the outer return seals M1.
#[test]
fn a_call_nested_in_a_binding_start_seals_its_own_memories_when_it_returns() {
    let m1: &'static StartupMemory = Box::leak(Box::new(memory()));
    let m2: &'static StartupMemory = Box::leak(Box::new(memory()));
    let outside_m1: &'static Mutex<TransportSetup> = Box::leak(Box::new(Mutex::new(handoff(m1))));
    let outside_m2 = handoff(m2);
    let inner: &'static Mutex<Option<TransportSetup>> =
        Box::leak(Box::new(Mutex::new(Some(handoff(m2)))));
    let observed: &'static Mutex<Option<(bool, bool)>> = Box::leak(Box::new(Mutex::new(None)));
    let probe_m2: &'static Mutex<TransportSetup> = Box::leak(Box::new(Mutex::new(outside_m2)));
    let outer = hooked(m1, move || {
        let setup = inner.lock().unwrap().take().unwrap();
        let _: Vec<TransportRuntime> = enter_runtime_all(vec![setup]).unwrap();
        *observed.lock().unwrap() = Some((
            sealed(route(&probe_m2.lock().unwrap())),
            route(&outside_m1.lock().unwrap()).is_ok(),
        ));
        Ok(())
    });
    let entered: Vec<TransportRuntime> = enter_runtime_all(vec![outer]).unwrap();
    assert_eq!(entered.len(), 1, "the outer setup entered");
    assert_eq!(
        *observed.lock().unwrap(),
        Some((true, true)),
        "after the nested return: M2 sealed, a setup on M1 still served"
    );
    assert!(
        sealed(route(&outside_m1.lock().unwrap())),
        "the outer return sealed M1"
    );
}

/// How long a [`Rendezvous`] waits for the other thread before it panics.
const RENDEZVOUS_LIMIT: Duration = Duration::from_secs(60);

/// A single-use meeting point of two threads. `wait` returns once both have
/// arrived, and panics if the other thread has not arrived within
/// [`RENDEZVOUS_LIMIT`], so a regression that leaves one thread stuck fails
/// the test instead of hanging it until the check's timeout.
#[derive(Default)]
struct Rendezvous {
    arrived: Mutex<usize>,
    all_arrived: Condvar,
}

impl Rendezvous {
    fn wait(&self) {
        let mut arrived = self.arrived.lock().unwrap();
        *arrived += 1;
        self.all_arrived.notify_all();
        let (arrived, waited) = self
            .all_arrived
            .wait_timeout_while(arrived, RENDEZVOUS_LIMIT, |arrived| *arrived < 2)
            .unwrap();
        assert!(
            !waited.timed_out(),
            "the other thread did not reach the rendezvous within {RENDEZVOUS_LIMIT:?} \
             ({} of 2 arrived)",
            *arrived
        );
    }
}

/// Overlapping calls on two threads, made deterministic by bounded
/// rendezvous points in the first call's binding `start`: the first call
/// parks there; the second call, over a setup on M2, returns; then M2 is
/// sealed and a setup on M1 is still served. The first call resumes and
/// returns, and M1 is sealed.
#[test]
fn overlapping_calls_on_two_threads_each_seal_their_own_memories() {
    let m1: &'static StartupMemory = Box::leak(Box::new(memory()));
    let m2: &'static StartupMemory = Box::leak(Box::new(memory()));
    let parked = Arc::new(Rendezvous::default());
    let resume = Arc::new(Rendezvous::default());
    let outside_m1 = handoff(m1);
    let outside_m2 = handoff(m2);
    let second_setup = handoff(m2);
    let (first_parked, first_resume) = (parked.clone(), resume.clone());
    let first_setup = hooked(m1, move || {
        first_parked.wait();
        first_resume.wait();
        Ok(())
    });
    let (outside_m1, first) = std::thread::scope(|scope| {
        let first = scope.spawn(move || {
            enter_runtime_all::<Vec<TransportRuntime>, _>(vec![first_setup]).map(|v| v.len())
        });
        let second = scope.spawn(move || {
            parked.wait();
            let entered =
                enter_runtime_all::<Vec<TransportRuntime>, _>(vec![second_setup]).map(|v| v.len());
            let m2_sealed = sealed(route(&outside_m2));
            let m1_served = route(&outside_m1).is_ok();
            resume.wait();
            (entered, m2_sealed, m1_served, outside_m1)
        });
        let (entered, m2_sealed, m1_served, outside_m1) = second.join().unwrap();
        assert_eq!(entered, Ok(1), "the second call entered its setup");
        assert!(m2_sealed, "the second call's return sealed M2");
        assert!(
            m1_served,
            "while the first call is parked, M1 still serves a setup"
        );
        (outside_m1, first.join().unwrap())
    });
    assert_eq!(first, Ok(1), "the first call entered its setup");
    assert!(
        sealed(route(&outside_m1)),
        "the first call's return sealed M1"
    );
}

/// Overlapping calls on two threads that pull setups from one memory: the
/// first call parks in its binding's `start`, after its setup's placements;
/// the second call's return seals the memory, so a setup kept outside is
/// refused a route while the first call is still parked; the first call then
/// resumes and its setup enters (oracle: one membership per memory).
#[test]
fn the_first_of_two_overlapping_calls_on_one_memory_to_return_seals_it() {
    let shared_memory: &'static StartupMemory = Box::leak(Box::new(memory()));
    let parked = Arc::new(Rendezvous::default());
    let resume = Arc::new(Rendezvous::default());
    let outside = handoff(shared_memory);
    let second_setup = handoff(shared_memory);
    let (first_parked, first_resume) = (parked.clone(), resume.clone());
    let first_setup = hooked(shared_memory, move || {
        first_parked.wait();
        first_resume.wait();
        Ok(())
    });
    let first = std::thread::scope(|scope| {
        let first = scope.spawn(move || {
            enter_runtime_all::<Vec<TransportRuntime>, _>(vec![first_setup]).map(|v| v.len())
        });
        let second = scope.spawn(move || {
            parked.wait();
            let entered =
                enter_runtime_all::<Vec<TransportRuntime>, _>(vec![second_setup]).map(|v| v.len());
            let sealed_while_parked = sealed(route(&outside));
            resume.wait();
            (entered, sealed_while_parked)
        });
        let (entered, sealed_while_parked) = second.join().unwrap();
        assert_eq!(entered, Ok(1), "the second call entered its setup");
        assert!(
            sealed_while_parked,
            "the second call's return sealed the memory while the first was parked"
        );
        first.join().unwrap()
    });
    assert_eq!(first, Ok(1), "the parked call's setup entered");
}

/// Unwinding (oracle M-G-unwind; M-G-ok for the refused variants). With
/// `catch_unwind` around the call, the memory of each pulled setup is sealed
/// when the unwind leaves it:
/// - the input panics on its second pull, after one setup entered: a setup
///   kept outside is refused a route;
/// - the only setup refuses, then the input's destructor panics: the caller's
///   handle is refused;
/// - the binding's `start` panics during the only setup's entry: the caller's
///   handle is refused.
///
/// In the last two no transport on the memory entered runtime, so only a
/// seal refuses the caller's handle.
#[cfg(panic = "unwind")]
#[test]
fn an_unwind_out_of_the_call_seals_the_pulled_setups_memories() {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    let entered_then_panic = memory();
    let outside = handoff(&entered_then_panic);
    let mut pending = vec![handoff(&entered_then_panic)];
    let input = core::iter::from_fn(|| match pending.pop() {
        Some(setup) => Some(setup),
        None => panic!("the input panics on its second pull"),
    });
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _: Result<Vec<TransportRuntime>, _> = enter_runtime_all(input);
    }));
    assert!(unwound.is_err());
    assert!(sealed(route(&outside)), "entered, then the input panicked");

    struct PanicsOnDrop(std::vec::IntoIter<TransportSetup>);
    impl Iterator for PanicsOnDrop {
        type Item = TransportSetup;
        fn next(&mut self) -> Option<TransportSetup> {
            self.0.next()
        }
    }
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                panic!("the input's destructor panics");
            }
        }
    }
    let refused_then_panic = memory();
    let input = PanicsOnDrop(vec![refusing(&refused_then_panic)].into_iter());
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _: Result<Vec<TransportRuntime>, _> = enter_runtime_all(input);
    }));
    assert!(unwound.is_err());
    assert!(
        placement_sealed(&refused_then_panic),
        "refused, then the input's destructor panicked"
    );

    let start_panics = memory();
    let setup = hooked(&start_panics, || panic!("the binding's start panics"));
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _: Result<Vec<TransportRuntime>, _> = enter_runtime_all(vec![setup]);
    }));
    assert!(unwound.is_err());
    assert!(
        placement_sealed(&start_panics),
        "the binding's start panicked during entry"
    );
}

/// Several setups enter, then one refuses: with a setup kept outside, the
/// memory is sealed, so the outside setup is refused a route.
#[test]
fn a_group_that_refuses_after_entering_setups_seals_their_memory() {
    let memory = memory();
    let outside = handoff(&memory);
    let refused = enter_runtime_all::<Vec<TransportRuntime>, _>(vec![
        handoff(&memory),
        handoff(&memory),
        refusing(&memory),
    ]);
    assert!(matches!(refused, Err(StartupError::Binding { .. })));
    assert!(sealed(route(&outside)));
}

/// A group spanning two memories seals both; a third memory, used only by a
/// setup outside the call, still takes placements and serves that setup.
#[test]
fn a_group_seals_every_memory_it_pulled_a_setup_from_and_no_other() {
    let (m1, m2, m3) = (memory(), memory(), memory());
    let (o1, o2, o3) = (handoff(&m1), handoff(&m2), handoff(&m3));
    let entered: Vec<TransportRuntime> =
        enter_runtime_all(vec![handoff(&m1), handoff(&m2)]).unwrap();
    assert_eq!(entered.len(), 2);
    assert!(sealed(route(&o1)), "M1 sealed");
    assert!(sealed(route(&o2)), "M2 sealed");
    assert!(!placement_sealed(&m3), "M3 still takes placements");
    route(&o3).expect("and serves its setup");
}

/// One group with two setups on one memory: both enter (`Ok`), so the memory
/// is not sealed before the later setup on it has entered (oracle M-G-eager).
#[test]
fn every_setup_of_a_group_on_one_memory_enters_before_the_seal() {
    let memory = memory();
    let first = handoff(&memory);
    let second = handoff(&memory);
    route(&first).unwrap();
    route(&second).unwrap();
    let entered: Vec<TransportRuntime> = enter_runtime_all(vec![first, second]).unwrap();
    assert_eq!(entered.len(), 2);
}

/// A forgotten setup holds nothing open: after a group over the other setup
/// on the memory returns, with `Ok` or after a refusal, the memory is sealed
/// though the forgotten setup's claim never ends. On `Ok`, a setup kept
/// outside is refused a route; after a refusal, where no transport on the
/// memory entered runtime, the caller's handle is refused.
#[test]
fn a_forgotten_setup_does_not_keep_a_group_sealed_memory_open() {
    let entered = memory();
    let outside = handoff(&entered);
    core::mem::forget(handoff(&entered));
    let _: Vec<TransportRuntime> = enter_runtime_all(vec![handoff(&entered)]).unwrap();
    assert!(sealed(route(&outside)), "Ok: the outside setup is refused");

    let refused = memory();
    core::mem::forget(handoff(&refused));
    assert!(enter_runtime_all::<Vec<TransportRuntime>, _>(vec![refusing(&refused)]).is_err());
    assert!(
        placement_sealed(&refused),
        "refusal: the caller's handle is refused"
    );
}

/// A lending setup kept outside a group on its memory is refused a route and
/// runtime entry once the group returns.
#[test]
fn a_lending_setup_kept_outside_a_group_is_refused_after_it_returns() {
    let memory = memory();
    let lending =
        TransportSetup::lending_on(&memory, clock(), LendingDouble(Shared::leak())).unwrap();
    let _: Vec<TransportRuntime> = enter_runtime_all(vec![handoff(&memory)]).unwrap();
    assert!(sealed(route(&lending)), "route refused");
    assert!(
        matches!(
            lending.enter_runtime(),
            Err(StartupError::Memory(MemoryError::RegionSealed))
        ),
        "runtime entry refused"
    );
}

struct LocalBinding;
struct LocalRunning;

impl LocalBindingSetup for LocalBinding {
    type Running = LocalRunning;
    fn held_capacity(&self) -> usize {
        1
    }
    fn activate(self) -> Result<LocalRunning, LocalError> {
        Ok(LocalRunning)
    }
}

impl LocalReceive for LocalRunning {
    fn receive(&self, _: &ReceiveBudget) -> Result<Option<LocalRetainedFrame>, LocalError> {
        Ok(None)
    }
}

/// A local setup on a memory a group sealed: its runtime entry is refused with
/// `LocalError::Memory(RegionSealed)`, and so is a new local setup, which
/// returns its binding. (`LocalTransportSetup::native` reports a sealed memory
/// as `LocalError::Refused("native envelope preparation")`; not run here.)
#[test]
fn a_local_setup_on_a_group_sealed_memory_is_refused_entry() {
    let memory = memory();
    let local = LocalTransportSetup::new_in(&memory, LocalBinding).unwrap();
    let _: Vec<TransportRuntime> = enter_runtime_all(vec![handoff(&memory)]).unwrap();
    assert!(matches!(
        local.enter_runtime(),
        Err(LocalError::Memory(MemoryError::RegionSealed))
    ));
    let Err(refused) = LocalTransportSetup::try_new_in(&memory, LocalBinding) else {
        panic!("a new local setup on a sealed memory was served");
    };
    assert_eq!(
        refused.error(),
        &LocalError::Memory(MemoryError::RegionSealed)
    );
    let LocalBinding = refused.into_value();
}

/// Successful runtimes keep their backing through a group seal: values placed
/// before it stay unchanged through traffic on the running transport, the
/// memory's accounting neither shrinks nor grows, and the source is asked for
/// nothing. A setup kept outside is refused a route, so the memory is sealed.
/// The oracles are figures and placed values; a deallocation of a source's
/// backing is not observed.
#[test]
fn runtimes_keep_startup_storage_placed_before_a_group_seal() {
    let (memory, source) = counting_memory();
    let kept = memory.place([0xA5_u8; 256]).unwrap();
    let shared = Shared::leak();
    let setup = TransportSetup::handoff_on(&memory, clock(), HandoffDouble(shared)).unwrap();
    let outside = handoff(&memory);
    let topic = uri(9, 0x8000);
    let sub = Subscriber::<u32>::on(&setup, topic.clone())
        .wire(wire())
        .build()
        .unwrap();
    let mut runtimes: Vec<TransportRuntime> = enter_runtime_all(vec![setup]).unwrap();
    let runtime = runtimes.pop().unwrap();
    let sub = sub.activate(&runtime).unwrap();
    let entered = memory.accounting();
    let asked = source.0.load(Ordering::SeqCst);
    assert!(sealed(route(&outside)));
    for n in 1..=32_u32 {
        let frame = publish_frame(
            &topic,
            uuid_at(WALL, u64::from(n)),
            None,
            None,
            &n.to_le_bytes(),
        );
        shared
            .port()
            .deliver(
                shared.route(0),
                up_rust_core::transport::binding::InboundFrame {
                    metadata: &[],
                    payload: up_rust_core::transport::binding::PayloadBytes::one(&frame),
                    peer: peer(7, 1),
                    reply: up_rust_core::transport::binding::ReplyToken::default(),
                },
            )
            .unwrap();
        assert_eq!(*sub.try_recv().unwrap().expect("the frame"), n);
    }
    assert!(
        kept.iter().all(|byte| *byte == 0xA5),
        "placed bytes changed"
    );
    assert_eq!(memory.accounting(), entered, "the accounting changed");
    assert_eq!(
        source.0.load(Ordering::SeqCst),
        asked,
        "the source was asked"
    );
}

/// A fixed memory over exactly `len` bytes at a 64-byte-aligned address, so
/// every memory this makes pads its placements alike.
fn fixed(len: usize) -> StartupMemory {
    let parent: &'static StartupMemory = Box::leak(Box::new(memory()));
    StartupMemory::new(parent.aligned_bytes(len, 64).unwrap()).unwrap()
}

/// A memory one byte short of a setup's whole reservation, the group link
/// included, refuses the setup with `MemoryExhausted` and returns its binding.
/// A memory past initialization with less room left than a setup needs
/// refuses a setup with `RegionSealed`, not `MemoryExhausted`, and returns the
/// binding. The size of the slot that did not fit is in the message; which
/// slot it was is not asserted. The second case does not tell the group seal
/// from the caller-handle rule: a group entered a setup on that memory, so
/// both refuse the caller's handle.
#[test]
fn a_memory_one_byte_short_of_a_setup_refuses_it_and_returns_the_binding() {
    let probe = fixed(4096);
    let before = probe.accounting().used;
    let _setup = handoff(&probe);
    let whole = probe.accounting().used;
    let short = fixed(whole - 1);
    assert_eq!(short.accounting().used, before);
    let shared = Shared::leak();
    let refused =
        TransportSetup::try_handoff_on(&short, clock(), HandoffDouble(shared)).unwrap_err();
    let error = format!("{:?}", refused.error());
    assert!(
        matches!(
            refused.error(),
            StartupError::Memory(MemoryError::MemoryExhausted { .. })
        ),
        "{error}"
    );
    let HandoffDouble(back) = refused.into_value();
    assert!(
        core::ptr::eq(back, shared),
        "the binding came back ({error})"
    );

    // Room for one setup and one byte short of a second; the first enters
    // through a group, which seals the memory, and its entry places more.
    let sealed_short = fixed(before + 2 * (whole - before) - 1);
    let _: Vec<TransportRuntime> = enter_runtime_all(vec![handoff(&sealed_short)]).unwrap();
    let shared = Shared::leak();
    let refused =
        TransportSetup::try_handoff_on(&sealed_short, clock(), HandoffDouble(shared)).unwrap_err();
    assert!(
        matches!(
            refused.error(),
            StartupError::Memory(MemoryError::RegionSealed)
        ),
        "{:?}",
        refused.error()
    );
    let HandoffDouble(back) = refused.into_value();
    assert!(core::ptr::eq(back, shared), "the binding came back");
}

/// The group link is a setup's last reservation. A fixed memory one byte
/// short of a setup's whole reservation refuses the setup with
/// `MemoryExhausted` whose `requested` is the link's size, two words, and
/// returns the binding: every slot before the link fitted. Were the link
/// reserved earlier, it would fit and the refusal would name the size of the
/// last slot reserved instead.
#[test]
fn a_memory_one_byte_short_of_a_setup_refuses_it_at_the_group_link_by_the_links_size() {
    let probe = fixed(4096);
    let _setup = handoff(&probe);
    let short = fixed(probe.accounting().used - 1);
    let shared = Shared::leak();
    let refused =
        TransportSetup::try_handoff_on(&short, clock(), HandoffDouble(shared)).unwrap_err();
    match refused.error() {
        StartupError::Memory(MemoryError::MemoryExhausted { requested, .. }) => assert_eq!(
            *requested,
            2 * core::mem::size_of::<usize>(),
            "the refused reservation is the two-word group link"
        ),
        other => panic!("expected MemoryExhausted, got {other:?}"),
    }
    let HandoffDouble(back) = refused.into_value();
    assert!(core::ptr::eq(back, shared), "the binding came back");
}

/// Startup cost of one setup, printed for the record; nothing is asserted
/// beyond the constructions succeeding. Prints, on this target: the size of
/// `TransportSetup`; the `accounting().used` delta of three `handoff_on` and
/// three `lending_on` setups on fresh fixed memories; the length of a fixed
/// memory that fits exactly three handoff setups; and the sequence of source
/// requests for a fixed construction script.
#[test]
fn records_the_startup_cost_of_setups() {
    println!(
        "group-seal-cost size_of_TransportSetup={} align_of_TransportSetup={}",
        core::mem::size_of::<TransportSetup>(),
        core::mem::align_of::<TransportSetup>()
    );
    for kind in ["handoff_on", "lending_on"] {
        let memory = fixed(1 << 16);
        let mut deltas = Vec::new();
        let mut kept = Vec::new();
        for _ in 0..3 {
            let before = memory.accounting().used;
            kept.push(if kind == "handoff_on" {
                handoff(&memory)
            } else {
                TransportSetup::lending_on(&memory, clock(), LendingDouble(Shared::leak())).unwrap()
            });
            deltas.push(memory.accounting().used - before);
        }
        println!("group-seal-cost kind={kind} used_deltas={deltas:?}");
    }
    let probe = fixed(1 << 16);
    let kept: Vec<_> = (0..3).map(|_| handoff(&probe)).collect();
    println!(
        "group-seal-cost exact_len_for_3={}",
        probe.accounting().used
    );
    drop(kept);
    struct Recording(Mutex<Vec<usize>>);
    impl RegionSource for Recording {
        fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
            self.0.lock().unwrap().push(min_len);
            Some(Box::leak(Box::new_uninit_slice(min_len)))
        }
    }
    let source: &'static Recording = Box::leak(Box::new(Recording(Mutex::new(Vec::new()))));
    let memory = StartupMemory::from_source(source, 1024).unwrap();
    let kept: Vec<_> = (0..6)
        .map(|i| {
            if i % 3 == 2 {
                TransportSetup::lending_on(&memory, clock(), LendingDouble(Shared::leak())).unwrap()
            } else {
                handoff(&memory)
            }
        })
        .collect();
    let accounting = memory.accounting();
    println!(
        "group-seal-cost script=from_source(1024)+[h,h,l,h,h,l] requests={:?} used={} capacity={} regions={}",
        source.0.lock().unwrap(),
        accounting.used,
        accounting.capacity,
        accounting.regions
    );
    drop(kept);
}

/// One request's script for [`Straddle`]: an action run inside the call, then
/// the length of the fresh slice it returns.
type StraddleAnswer = (Box<dyn FnOnce() + Send>, usize);

/// A source that hands out fresh slices of fixed lengths, counts its
/// requests after the first, and runs a per-request action first.
struct Straddle {
    calls: AtomicUsize,
    first_done: std::sync::atomic::AtomicBool,
    actions: Mutex<std::collections::VecDeque<StraddleAnswer>>,
}

impl RegionSource for Straddle {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        if !self.first_done.swap(true, Ordering::SeqCst) {
            return Some(Box::leak(Box::new_uninit_slice(min_len.max(64 * 1024))));
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (action, len) = self.actions.lock().unwrap().pop_front()?;
        action();
        Some(Box::leak(Box::new_uninit_slice(len)))
    }
}

fn straddle_source() -> &'static Straddle {
    Box::leak(Box::new(Straddle {
        calls: AtomicUsize::new(0),
        first_done: std::sync::atomic::AtomicBool::new(false),
        actions: Mutex::new(std::collections::VecDeque::new()),
    }))
}

/// TS-straddle, with no test hook compiled into the SDK. P's growth through
/// the caller's handle is inside its source call, parked in caller code,
/// when `enter_runtime_all` over a setup on the same memory returns. The
/// figures are sampled; P is then released. P is refused with `RegionSealed`
/// after its one request, the figures are unchanged, and the slice P's
/// source returned is retained and reported, settled.
#[test]
fn a_growth_inside_its_source_call_across_a_group_return_is_refused_and_retained() {
    const LEN: usize = 256 * 1024;
    let source = straddle_source();
    let memory = StartupMemory::from_source(source, 0).unwrap();
    let observer = memory.observer();
    let setup = handoff(&memory);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    source.actions.lock().unwrap().push_back((
        Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        }),
        LEN,
    ));
    let memory = &memory;
    std::thread::scope(|scope| {
        let p = scope.spawn(move || memory.bytes(LEN / 2).map(|_| ()));
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let runtimes: Vec<TransportRuntime> = enter_runtime_all([setup]).unwrap();
        assert_eq!(runtimes.len(), 1);
        let sample = observer.accounting();
        assert!(!observer.retained_unlinked_bytes().settled);
        release_tx.send(()).unwrap();
        assert_eq!(p.join().unwrap(), Err(MemoryError::RegionSealed));
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);
        assert_eq!(observer.accounting(), sample);
        let retained = observer.retained_unlinked_bytes();
        assert_eq!((retained.bytes, retained.settled), (LEN, true));
    });
}

/// TB-2straddle, with no test hook compiled into the SDK. A growth through
/// the caller's handle whose source callback makes a nested growth on the
/// same memory, whose own callback builds a setup on it and runs
/// `enter_runtime_all`: both growths are refused with `RegionSealed`, and the
/// retained figure is the sum of both slices, settled.
#[test]
fn nested_growths_across_a_group_return_in_a_callback_are_both_refused_and_retained() {
    const OUTER: usize = 256 * 1024;
    const NESTED: usize = 192 * 1024;
    let source = straddle_source();
    let memory: &'static StartupMemory =
        Box::leak(Box::new(StartupMemory::from_source(source, 0).unwrap()));
    let observer = memory.observer();
    let (nested_tx, nested_rx) = std::sync::mpsc::channel();
    source.actions.lock().unwrap().push_back((
        Box::new(move || {
            nested_tx
                .send(memory.bytes(NESTED / 2).map(|_| ()))
                .unwrap();
        }),
        OUTER,
    ));
    source.actions.lock().unwrap().push_back((
        Box::new(move || {
            let setup = handoff(memory);
            let runtimes: Vec<TransportRuntime> = enter_runtime_all([setup]).unwrap();
            assert_eq!(runtimes.len(), 1);
        }),
        NESTED,
    ));
    assert_eq!(
        memory.bytes(OUTER / 2).map(|_| ()),
        Err(MemoryError::RegionSealed)
    );
    assert_eq!(
        nested_rx.recv_timeout(Duration::from_secs(10)).unwrap(),
        Err(MemoryError::RegionSealed)
    );
    let retained = observer.retained_unlinked_bytes();
    assert_eq!((retained.bytes, retained.settled), (OUTER + NESTED, true));
}
