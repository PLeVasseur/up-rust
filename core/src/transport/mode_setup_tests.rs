// Copyright (c) 2026 Contributors to the Eclipse Foundation
// SPDX-License-Identifier: Apache-2.0
//! Force the dispatch-capacity failure after report capacity is available.
//! No setup in these controls enters runtime.
use super::*;
#[cfg(test)]
use crate::test_support::FixtureResult as _;
use crate::{
    communication::{
        two_mode::{Publisher, Subscriber},
        LocalUriProvider,
    },
    memory::StartupRegion,
    transport::tests::{NullHandoff, TestUri, TestWire, CLOCK},
};

fn exhaust(memory: &StartupMemory) {
    while memory.bytes(64).is_ok() {}
    while memory.bytes(1).is_ok() {}
}

#[test]
fn add_rx_capacity_failure_keeps_report_and_dispatch_lengths() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
    let _role = Subscriber::<u32>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .build()
        .require_fixture();
    let (route, reports, routes) = {
        let mut inner = setup.inner.borrow_mut();
        let route = *inner.rx.slice().first().require_fixture();
        // A first table reservation holds exactly one entry, so give the report
        // table a free entry (test-only duplicate report) before filling dispatch.
        if inner.reports.len() == inner.reports.capacity {
            let report = *inner.reports.slice().first().require_fixture();
            inner.reports.push(&setup.memory, report).require_fixture();
        }
        // Test-only setup geometry: duplicate immutable references fill the
        // dispatch table. No runtime/pool operation is reachable from this setup.
        while inner.rx.len() < inner.rx.capacity {
            inner.rx.push(&setup.memory, route).require_fixture();
        }
        assert!(inner.reports.len() < inner.reports.capacity);
        (route, inner.reports.len(), inner.rx.len())
    };
    exhaust(&memory);
    assert!(setup.add_rx(route).is_err());
    let inner = setup.inner.borrow();
    assert_eq!(inner.reports.len(), reports);
    assert_eq!(inner.rx.len(), routes);
}

#[test]
fn add_tx_capacity_failure_keeps_report_and_dispatch_lengths() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
    let _role = Publisher::<u32>::on(&setup, &TestUri(1), 0x8001_u16)
        .wire(TestWire { fail_encode: false })
        .build()
        .require_fixture();
    let (route, reports, routes) = {
        let mut inner = setup.inner.borrow_mut();
        let route = *inner.tx.slice().first().require_fixture();
        // A first table reservation holds exactly one entry, so give the report
        // table a free entry (test-only duplicate report) before filling dispatch.
        if inner.reports.len() == inner.reports.capacity {
            let report = *inner.reports.slice().first().require_fixture();
            inner.reports.push(&setup.memory, report).require_fixture();
        }
        // As in the RX control, only the unavailable dispatch-capacity boundary
        // is synthesized. No duplicate route is activated or executed.
        while inner.tx.len() < inner.tx.capacity {
            inner.tx.push(&setup.memory, route).require_fixture();
        }
        assert!(inner.reports.len() < inner.reports.capacity);
        (route, inner.reports.len(), inner.tx.len())
    };
    exhaust(&memory);
    assert!(setup.add_tx(route).is_err());
    let inner = setup.inner.borrow();
    assert_eq!(inner.reports.len(), reports);
    assert_eq!(inner.tx.len(), routes);
}

// Stack/arena repair: the first reservation holds one entry, growth then
// doubles with at least 8, and relocation preserves every entry in order.
#[test]
fn grow_table_reserves_one_then_eight_and_relocates_in_order() {
    static REGION: StartupRegion<{ 1 << 16 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let mut table = GrowTable::<u32>::new();
    table.push(&memory, 10).require_fixture();
    assert_eq!((table.len(), table.capacity), (1, 1));
    for value in 11..=17 {
        table.push(&memory, value).require_fixture();
    }
    assert_eq!((table.len(), table.capacity), (8, 8));
    table.push(&memory, 18).require_fixture();
    assert_eq!((table.len(), table.capacity), (9, 16));
    assert_eq!(table.slice(), &[10, 11, 12, 13, 14, 15, 16, 17, 18]);
    // A refused growth leaves the entries and capacity unchanged.
    exhaust(&memory);
    while table.len() < table.capacity {
        table.push(&memory, 0).require_fixture();
    }
    let before: [u32; 16] = table.slice().try_into().require_fixture();
    assert!(table.push(&memory, 99).is_err());
    assert_eq!(table.slice(), &before);
    assert_eq!(table.capacity, 16);
}

// OP-35b: every `Result` refusal of a `try_` setup call hands the caller's
// binding, builder or wire back untouched, so no destructor runs in setup;
// the by-value calls drop it as documented ordinary destruction.
mod setup_ownership {
    use super::*;
    use crate::transport::binding::{BindingRefusal, Capabilities, PreparedRoute, RouteKind};
    use crate::transport::{BindingRoute, BuildRefused, QosSupport, RouteDeclaration, RuntimePort};
    use crate::wire::{RuntimeHeap, Wire, WireInfo};
    use core::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// A handoff binding that counts its destruction and can refuse recovery.
    struct Counted {
        drops: &'static AtomicUsize,
        refuse_recovery: bool,
        recovered: &'static AtomicUsize,
    }
    impl Drop for Counted {
        fn drop(&mut self) {
            self.drops.fetch_add(1, SeqCst);
        }
    }
    impl BindingSetup for Counted {
        type Running = NullHandoff;
        fn name(&self) -> &'static str {
            "counted"
        }
        fn capabilities(&self) -> Capabilities {
            NullHandoff.capabilities()
        }
        fn qos_support(&self, kind: RouteKind) -> QosSupport {
            NullHandoff.qos_support(kind)
        }
        fn recover_predecessor(&mut self) -> Result<(), BindingRefusal> {
            self.recovered.fetch_add(1, SeqCst);
            if self.refuse_recovery {
                Err(BindingRefusal("no predecessor"))
            } else {
                Ok(())
            }
        }
        fn prepare_route(
            &mut self,
            _: &RouteDeclaration<'_>,
        ) -> Result<PreparedRoute, BindingRefusal> {
            Ok(PreparedRoute::new(BindingRoute(0), RuntimeHeap::None))
        }
        fn into_running(self, _: RuntimePort) -> Result<NullHandoff, BindingRefusal> {
            Ok(NullHandoff)
        }
    }

    #[test]
    fn a_refused_try_handoff_on_returns_the_binding_untouched() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        static RECOVERED: AtomicUsize = AtomicUsize::new(0);
        // Sealed memory: refused before the binding is touched.
        static SEALED: StartupRegion<{ 1 << 12 }> = StartupRegion::new();
        let sealed = SEALED.claim().require_fixture();
        let (handle, claim) = sealed.share_for_setup().require_fixture();
        drop(claim);
        let _ = sealed.seal();
        let binding = Counted {
            drops: &DROPS,
            refuse_recovery: false,
            recovered: &RECOVERED,
        };
        let refused = TransportSetup::try_handoff_on(&handle, &CLOCK, binding)
            .err()
            .require_fixture();
        assert!(matches!(
            refused.error(),
            StartupError::Memory(crate::memory::StartupError::RegionSealed)
        ));
        let binding = refused.into_value();
        assert_eq!(
            (DROPS.load(SeqCst), RECOVERED.load(SeqCst)),
            (0, 0),
            "untouched, not recovered"
        );
        // Exhausted memory: recovery ran, then every reservation is refused
        // before the binding is taken.
        static FULL: StartupRegion<{ 1 << 12 }> = StartupRegion::new();
        let full = FULL.claim().require_fixture();
        exhaust(&full);
        let refused = TransportSetup::try_handoff_on(&full, &CLOCK, binding)
            .err()
            .require_fixture();
        assert!(
            matches!(refused.error(), StartupError::Memory(_)),
            "{refused}"
        );
        let mut binding = refused.into_value();
        assert_eq!((DROPS.load(SeqCst), RECOVERED.load(SeqCst)), (0, 1));
        // A refused recovery returns it too.
        binding.refuse_recovery = true;
        static ROOM: StartupRegion<{ 1 << 14 }> = StartupRegion::new();
        let room = ROOM.claim().require_fixture();
        let refused = TransportSetup::try_handoff_on(&room, &CLOCK, binding)
            .err()
            .require_fixture();
        assert!(matches!(
            refused.error(),
            StartupError::Binding {
                binding: "counted",
                ..
            }
        ));
        let mut binding = refused.into_value();
        assert_eq!(DROPS.load(SeqCst), 0);
        // The by-value call drops a refused binding: ordinary destruction.
        assert!(TransportSetup::handoff_on(&room, &CLOCK, binding).is_err());
        assert_eq!(DROPS.load(SeqCst), 1);
        binding = Counted {
            drops: &DROPS,
            refuse_recovery: false,
            recovered: &RECOVERED,
        };
        let setup = TransportSetup::try_handoff_on(&room, &CLOCK, binding).require_fixture();
        assert_eq!(
            DROPS.load(SeqCst),
            1,
            "an admitted binding is placed, never dropped"
        );
        drop(setup);
    }

    /// A wire too large for the test region, counting its destruction.
    struct Huge {
        drops: &'static AtomicUsize,
        _bulk: [u8; 1 << 13],
    }
    impl Drop for Huge {
        fn drop(&mut self) {
            self.drops.fetch_add(1, SeqCst);
        }
    }
    impl Wire<u32> for Huge {
        fn describe(&self) -> WireInfo {
            TestWire { fail_encode: false }.describe()
        }
        fn encode(
            &self,
            value: &u32,
            out: &mut crate::wire::PayloadWriter<'_>,
        ) -> Result<(), crate::wire::WireError> {
            TestWire { fail_encode: false }.encode(value, out)
        }
        fn init_slot<'s>(
            &self,
            slot: crate::wire::StartupSlot<'s, u32>,
        ) -> crate::wire::Ready<'s, u32> {
            slot.write(0)
        }
        fn decode(
            &self,
            encoding: crate::uattributes::PayloadEncoding,
            bytes: &[u8],
            into: &mut u32,
        ) -> Result<(), crate::wire::WireError> {
            TestWire { fail_encode: false }.decode(encoding, bytes, into)
        }
    }

    #[test]
    fn a_refused_try_build_and_try_also_wire_return_the_wire_untouched() {
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        static REGION: StartupRegion<{ 1 << 12 }> = StartupRegion::new();
        let memory = REGION.claim().require_fixture();
        let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
        let huge = || Huge {
            drops: &DROPS,
            _bulk: [0; 1 << 13],
        };
        let refused = Subscriber::<u32>::on(&setup, TestUri(1).get_resource_uri(0x8001))
            .wire(huge())
            .try_build::<crate::wire::Encoded>()
            .err()
            .require_fixture();
        assert!(matches!(refused.error(), StartupError::Memory(_)));
        let builder = refused.into_builder().require_fixture();
        assert_eq!(
            DROPS.load(SeqCst),
            0,
            "the refused wire came back untouched"
        );
        drop(builder);
        assert_eq!(DROPS.load(SeqCst), 1, "its owner drops it, once");
        let refused = Publisher::<u32>::on(&setup, &TestUri(1), 0x8002)
            .wire(TestWire { fail_encode: false })
            .try_also_wire(huge())
            .err()
            .require_fixture();
        let (error, (_builder, wire)) = refused.into_parts();
        assert!(matches!(error, StartupError::Memory(_)));
        assert_eq!(DROPS.load(SeqCst), 1);
        drop(wire);
        assert_eq!(DROPS.load(SeqCst), 2);
        // The infallible spelling drops the refused extra wire and defers the
        // refusal to build.
        let deferred = Publisher::<u32>::on(&setup, &TestUri(1), 0x8003)
            .wire(TestWire { fail_encode: false })
            .also_wire(huge());
        assert_eq!(DROPS.load(SeqCst), 3);
        let refused: BuildRefused<_> = deferred
            .try_build::<crate::wire::Encoded>()
            .err()
            .require_fixture();
        assert!(matches!(
            refused.error(),
            StartupError::InvalidConfig("no startup memory for a wire")
        ));
        assert!(refused.into_builder().is_some(), "refused before placement");
    }
}

// Setup recording through the mode setup constructors, on memories whose
// recording word is preset: each refusal from `share_for_setup` comes before
// the binding's `recover_predecessor`, and returns the binding untouched.
mod setup_recording {
    extern crate std;
    use super::*;
    use crate::memory::{RecordingWords, StartupError as MemoryError};
    use crate::transport::binding::{BindingRefusal, Capabilities, PreparedRoute, RouteKind};
    use crate::transport::error::SetupRefused;
    use crate::transport::tests::PushLending;
    use crate::transport::{BindingRoute, QosSupport, RouteDeclaration, RuntimePort};
    use crate::wire::RuntimeHeap;
    use core::marker::PhantomData;
    use core::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::boxed::Box;

    /// The runtime forms of the two constructor kinds.
    trait Running: Send + Sync + 'static {
        fn make() -> Self;
    }
    impl Running for NullHandoff {
        fn make() -> Self {
            NullHandoff
        }
    }
    impl Running for PushLending {
        fn make() -> Self {
            PushLending
        }
    }

    /// A binding that counts its `recover_predecessor` calls and its drops.
    struct Tracked<R> {
        recovered: &'static AtomicUsize,
        drops: &'static AtomicUsize,
        running: PhantomData<fn() -> R>,
    }
    impl<R> Drop for Tracked<R> {
        fn drop(&mut self) {
            self.drops.fetch_add(1, SeqCst);
        }
    }
    impl<R: Running> BindingSetup for Tracked<R> {
        type Running = R;
        fn name(&self) -> &'static str {
            "tracked"
        }
        fn capabilities(&self) -> Capabilities {
            NullHandoff.capabilities()
        }
        fn qos_support(&self, kind: RouteKind) -> QosSupport {
            NullHandoff.qos_support(kind)
        }
        fn recover_predecessor(&mut self) -> Result<(), BindingRefusal> {
            self.recovered.fetch_add(1, SeqCst);
            Ok(())
        }
        fn prepare_route(
            &mut self,
            _: &RouteDeclaration<'_>,
        ) -> Result<PreparedRoute, BindingRefusal> {
            Ok(PreparedRoute::new(BindingRoute(0), RuntimeHeap::None))
        }
        fn into_running(self, _: RuntimePort) -> Result<R, BindingRefusal> {
            Ok(R::make())
        }
    }

    fn fresh_memory() -> StartupMemory {
        Box::leak(Box::new(StartupRegion::<{ 1 << 12 }>::new()))
            .claim()
            .require_fixture()
    }

    /// A memory with `preset` stored in its two initialization words, and no
    /// claim alive on it.
    fn preset_memory(preset: RecordingWords) -> StartupMemory {
        let memory = fresh_memory();
        let _ = memory.recording_words(Some(preset));
        memory
    }

    /// Calls `construct` with a fresh tracked binding, requires a refusal, and
    /// returns its error and the returned binding's recovery and drop counts,
    /// read before the returned binding is dropped.
    fn refusal<R: Running>(
        construct: impl FnOnce(Tracked<R>) -> Result<TransportSetup, SetupRefused<Tracked<R>>>,
    ) -> Refusal {
        let recovered: &'static AtomicUsize = Box::leak(Box::new(AtomicUsize::new(0)));
        let drops: &'static AtomicUsize = Box::leak(Box::new(AtomicUsize::new(0)));
        let refused = construct(Tracked {
            recovered,
            drops,
            running: PhantomData,
        })
        .err()
        .require_fixture();
        let (error, binding) = refused.into_parts();
        let counts = (recovered.load(SeqCst), drops.load(SeqCst));
        drop(binding);
        (error, counts.0, counts.1)
    }

    /// A refusal's error, and the returned binding's recovery and drop counts.
    type Refusal = (StartupError, usize, usize);

    fn lending(memory: &StartupMemory) -> Refusal {
        refusal::<PushLending>(|binding| TransportSetup::try_lending_on(memory, &CLOCK, binding))
    }

    fn handoff(memory: &StartupMemory) -> Refusal {
        refusal::<NullHandoff>(|binding| TransportSetup::try_handoff_on(memory, &CLOCK, binding))
    }

    /// A mode setup constructor, called with a fresh tracked binding.
    type ModeSetup = fn(&StartupMemory) -> Refusal;

    const MODE_SETUPS: [(&str, ModeSetup); 2] =
        [("try_lending_on", lending), ("try_handoff_on", handoff)];

    /// The constructor kind's expected refusal, with the binding returned
    /// unrecovered and undropped.
    fn refused_untouched(error: MemoryError) -> Refusal {
        (StartupError::Memory(error), 0, 0)
    }

    /// A setup whose recording would cross the completion of its memory's
    /// sealing is refused at construction. The interleaving is fixed by a
    /// preset: `S_CLOSED` set and `SEALED` clear, the state between a seal
    /// call's two writes. For each mode constructor the error is
    /// `RegionSealed`, the binding comes back with no `recover_predecessor`
    /// call and no drop, and the memory is then sealed with no setup recorded,
    /// so the refusal is ordered after the seal began. This does not run a
    /// concurrent seal.
    #[test]
    fn a_mode_setup_whose_recording_would_cross_a_seal_in_progress_is_refused_at_construction() {
        for (name, construct) in MODE_SETUPS {
            let preset = RecordingWords {
                closed: true,
                ..RecordingWords::default()
            };
            let memory = preset_memory(preset);
            assert_eq!(
                construct(&memory),
                refused_untouched(MemoryError::RegionSealed),
                "{name}"
            );
            assert_eq!(
                memory.recording_words(None),
                RecordingWords {
                    sealed: true,
                    ..preset
                },
                "{name}: sealed by the refusal, nothing recorded"
            );
        }
    }

    /// A memory whose setup count is preset at its width refuses a mode setup
    /// with `TableFull`, before `recover_predecessor`, with the binding
    /// returned, and neither initialization word changes.
    #[test]
    fn a_full_setup_count_refuses_a_mode_setup_with_table_full_before_recovery() {
        for (name, construct) in MODE_SETUPS {
            let preset = RecordingWords {
                count: usize::MAX >> 2,
                ..RecordingWords::default()
            };
            let memory = preset_memory(preset);
            assert_eq!(
                construct(&memory),
                refused_untouched(MemoryError::TableFull),
                "{name}"
            );
            assert_eq!(memory.recording_words(None), preset, "{name}");
        }
    }

    /// Error precedence at a mode setup's start: on a memory sealed by
    /// `StartupMemory::seal`, `RegionSealed` comes before `recover_predecessor`
    /// (no call); with `S_CLOSED` and a full count both preset, `RegionSealed`
    /// comes before `TableFull`; and with `S_RUNTIME` and a full count preset,
    /// the caller's handle gives `RegionSealed`.
    #[test]
    fn a_mode_setup_is_refused_by_sealing_before_its_width_and_before_recovery() {
        for (name, construct) in MODE_SETUPS {
            let memory = fresh_memory();
            let (setup, claim) = memory.share_for_setup().require_fixture();
            drop(claim);
            let _ = memory.seal();
            assert_eq!(
                construct(&setup),
                refused_untouched(MemoryError::RegionSealed),
                "{name}: sealed"
            );
            for (closed, runtime) in [(true, false), (false, true)] {
                let memory = preset_memory(RecordingWords {
                    count: usize::MAX >> 2,
                    closed,
                    runtime,
                    ..RecordingWords::default()
                });
                assert_eq!(
                    construct(&memory),
                    refused_untouched(MemoryError::RegionSealed),
                    "{name}: closed={closed} runtime={runtime}, full count"
                );
            }
        }
    }

    /// Seals `memory` through a group return, as `enter_runtime_all` does on
    /// return, from a setup of its own whose link it reserves first.
    fn group_seal(memory: &StartupMemory) -> impl FnOnce() {
        let (setup, claim) = memory.share_for_setup().require_fixture();
        let link = setup.reserve_group_link().require_fixture();
        move || {
            let mut group = crate::memory::GroupSeal::new();
            group.add(link);
            drop(group);
            drop(claim);
        }
    }

    /// The two-thread form of the crossing refusal, for each mode constructor:
    /// the constructor's recording parks after its early check (HS1); a seal
    /// call (a group return's) parks between its `S_CLOSED` and `SEALED`
    /// writes (HS3) and, from there, lets the constructor resume. The
    /// constructor is refused with `RegionSealed` before `recover_predecessor`
    /// (no call), with the binding returned undropped; then the seal completes.
    #[test]
    fn a_mode_setup_racing_a_seal_in_progress_is_refused_before_recovery() {
        use crate::memory::hooks::{self, Point};
        use std::sync::mpsc;
        let wait = std::time::Duration::from_secs(10);
        for (name, construct) in MODE_SETUPS {
            let memory = fresh_memory();
            let seal = group_seal(&memory);
            let (arrived_tx, arrived_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let (done_tx, done_rx) = mpsc::channel();
            let memory = &memory;
            std::thread::scope(|scope| {
                let q = scope.spawn(move || {
                    hooks::set(Point::HS1, move || {
                        arrived_tx.send(()).require_fixture();
                        release_rx.recv_timeout(wait).require_fixture();
                    });
                    let refusal = construct(memory);
                    done_tx.send(()).require_fixture();
                    refusal
                });
                arrived_rx.recv_timeout(wait).require_fixture();
                hooks::set(Point::HS3, move || {
                    release_tx.send(()).require_fixture();
                    done_rx.recv_timeout(wait).require_fixture();
                });
                seal();
                assert_eq!(
                    q.join().require_fixture(),
                    refused_untouched(MemoryError::RegionSealed),
                    "{name}"
                );
            });
            assert_eq!(
                memory.bytes(1).err(),
                Some(MemoryError::RegionSealed),
                "{name}"
            );
        }
    }

    /// TR-group. Two threads: a `try_lending_on` on a memory parks after its
    /// early check (HS1), then an `enter_runtime_all` over another setup on
    /// that memory returns; the parked call is refused with `RegionSealed`,
    /// with the binding returned and `recover_predecessor` never called. One
    /// thread: the group return's seal call, with a setup outside the call
    /// still alive so that it is the only seal, runs `try_lending_on` between
    /// its two writes (HS3); that call is refused the same way.
    #[test]
    fn a_mode_setup_racing_a_group_return_is_refused_before_recovery() {
        use crate::memory::hooks::{self, Point};
        use std::sync::mpsc;
        use std::vec::Vec;
        let wait = std::time::Duration::from_secs(10);

        let memory = fresh_memory();
        let entering = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
        let (arrived_tx, arrived_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let memory_ref = &memory;
        std::thread::scope(|scope| {
            let q = scope.spawn(move || {
                hooks::set(Point::HS1, move || {
                    arrived_tx.send(()).require_fixture();
                    release_rx.recv_timeout(wait).require_fixture();
                });
                lending(memory_ref)
            });
            arrived_rx.recv_timeout(wait).require_fixture();
            let entered: Vec<TransportRuntime> =
                crate::transport::enter_runtime_all([entering]).require_fixture();
            assert_eq!(entered.len(), 1);
            release_tx.send(()).require_fixture();
            assert_eq!(
                q.join().require_fixture(),
                refused_untouched(MemoryError::RegionSealed)
            );
        });

        let memory: &'static StartupMemory = Box::leak(Box::new(fresh_memory()));
        let _outside = TransportSetup::handoff_on(memory, &CLOCK, NullHandoff).require_fixture();
        let entering = TransportSetup::handoff_on(memory, &CLOCK, NullHandoff).require_fixture();
        let (seen_tx, seen_rx) = mpsc::channel();
        hooks::set(Point::HS3, move || {
            seen_tx.send(lending(memory)).require_fixture()
        });
        let entered: Vec<TransportRuntime> =
            crate::transport::enter_runtime_all([entering]).require_fixture();
        assert_eq!(entered.len(), 1);
        assert_eq!(
            seen_rx.recv_timeout(wait).require_fixture(),
            refused_untouched(MemoryError::RegionSealed)
        );
    }

    /// A source whose first region is 64 KiB and whose later requests each
    /// get a fresh 4 KiB slice.
    struct Growing;
    impl crate::memory::RegionSource for Growing {
        fn region(
            &'static self,
            min_len: usize,
        ) -> Option<&'static mut [core::mem::MaybeUninit<u8>]> {
            let len = min_len.max(4096);
            Some(Box::leak(
                std::vec![core::mem::MaybeUninit::uninit(); len].into_boxed_slice(),
            ))
        }
    }

    /// Sealing completes before the transition that performs it returns: a
    /// caller-handle growth is admitted and parks before its source call (H3);
    /// then the only setup on the memory enters runtime by `enter_runtime`
    /// (its last claim seals the memory) or by `enter_runtime_all`. Right
    /// after that call returns the figures are read by a report that must
    /// find every cursor frozen and the tail closed, so that it only loads
    /// them (`hooks::loads_only`); a report that helps would finish a sweep
    /// left undone itself. They are final: released, the growth is refused
    /// with `RegionSealed`, the figures do not change, and its slice is
    /// retained and settled.
    #[test]
    fn the_figures_are_fixed_when_a_runtime_entry_returns() {
        use crate::memory::hooks::{self, Point};
        use std::sync::mpsc;
        use std::vec::Vec;
        let wait = std::time::Duration::from_secs(10);
        for group in [false, true] {
            static SOURCE: Growing = Growing;
            let memory = StartupMemory::from_source(&SOURCE, 1 << 16).require_fixture();
            let observer = memory.observer();
            let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
            let (arrived_tx, arrived_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let caller = &memory;
            std::thread::scope(|scope| {
                let q = scope.spawn(move || {
                    hooks::set(Point::H3, move || {
                        arrived_tx.send(()).require_fixture();
                        release_rx.recv_timeout(wait).require_fixture();
                    });
                    caller.bytes(1 << 17).map(|_| ())
                });
                arrived_rx.recv_timeout(wait).require_fixture();
                if group {
                    let entered: Vec<TransportRuntime> =
                        crate::transport::enter_runtime_all([setup]).require_fixture();
                    assert_eq!(entered.len(), 1);
                } else {
                    let _runtime = setup.enter_runtime().require_fixture();
                }
                let (fixed, loads_only) = hooks::loads_only(|| observer.accounting());
                assert!(
                    loads_only,
                    "group={group}: every cursor is frozen and the tail closed when the call returns"
                );
                release_tx.send(()).require_fixture();
                assert_eq!(
                    q.join().require_fixture(),
                    Err(MemoryError::RegionSealed),
                    "group={group}"
                );
                assert_eq!(observer.accounting(), fixed, "group={group}");
                let retained = observer.retained_unlinked_bytes();
                assert!(retained.settled && retained.bytes > 0, "group={group}");
            });
        }
    }
}
