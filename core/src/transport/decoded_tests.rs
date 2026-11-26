// Copyright (c) 2026 Contributors to the Eclipse Foundation
// SPDX-License-Identifier: Apache-2.0
//! Ownership regressions. These deliberately invoke safe panicking callbacks;
//! they test containment, not production panic/resource qualification.
extern crate std;

use super::*;
#[cfg(test)]
use crate::test_support::FixtureResult as _;
use crate::{
    communication::{
        two_mode::{RpcClient, Subscriber},
        LocalUriProvider,
    },
    memory::StartupRegion,
    transport::{
        inbound::{PeerTable, RxCommon, TypedWire},
        rpc::CallTable,
        tests::{NullHandoff, TestUri, CLOCK},
        Envelope, LifetimePolicy, Qos, RouteDirection, RouteId, RouteName, RouteView, SetupCheck,
        TransportSetup, TransportView,
    },
    uattributes::{PayloadEncoding, UMessageType},
    wire::{
        CleanupDeclaration, EncodedSize, PayloadWriter, Ready, ReleaseWait, RuntimeHeap,
        WireIdentity, WireInfo, WirePayloadIdentity,
    },
};
use core::{
    any::TypeId,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::panic::{catch_unwind, AssertUnwindSafe};

struct Counts {
    made: AtomicUsize,
    dropped: AtomicUsize,
}
impl Counts {
    const fn new() -> Self {
        Self {
            made: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
        }
    }
}
struct Owned {
    counts: &'static Counts,
    panic_drop: bool,
}
impl Drop for Owned {
    fn drop(&mut self) {
        self.counts.dropped.fetch_add(1, SeqCst);
        assert!(!self.panic_drop, "intentional destructor unwind");
    }
}
struct OwnedWire {
    counts: &'static Counts,
    panic_init_at: usize,
    panic_drop: bool,
}
impl Wire<Owned> for OwnedWire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "owned-count",
            WireIdentity::new("test.owned", 0),
            WireIdentity::new("test.owned.family", 0),
            WirePayloadIdentity::serialized(PayloadEncoding::RAW),
            RuntimeHeap::Allocates("owned test value"),
            RuntimeHeap::Allocates("owned test value"),
        )
        .max_encoded_len(1)
        .exact()
    }
    fn encoded_size(&self, _: &Owned) -> EncodedSize {
        EncodedSize::Exact(1)
    }
    fn encode(&self, _: &Owned, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&[0])
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, Owned>) -> Ready<'s, Owned> {
        let ordinal = self.counts.made.load(SeqCst);
        assert_ne!(
            ordinal, self.panic_init_at,
            "intentional initializer unwind"
        );
        self.counts.made.fetch_add(1, SeqCst);
        slot.write(Owned {
            counts: self.counts,
            panic_drop: self.panic_drop,
        })
    }
    fn decode(&self, _: PayloadEncoding, _: &[u8], _: &mut Owned) -> Result<(), WireError> {
        Ok(())
    }
    // A fixture declaration, deliberately able to lie: when `panic_drop` is
    // set the destructor unwinds anyway, so the containment tests below show
    // that memory safety never depends on a declaration being true, and the
    // report shows it only as declared.
    fn cleanup_declaration(&self) -> Option<CleanupDeclaration> {
        Some(CleanupDeclaration::for_type::<Owned>(
            WireIdentity::new("test.owned", 0),
            "test global allocator",
            ReleaseWait::CannotWait,
            "decoded_tests fixture; not production evidence",
        ))
    }
}

/// A wire for admission controls: its decode class and declaration vary, and
/// it counts every value it creates in its own counter.
struct ChainWire {
    decode: RuntimeHeap,
    declaration: fn() -> Option<CleanupDeclaration>,
    made: &'static AtomicUsize,
}
static CHAIN_MADE: AtomicUsize = AtomicUsize::new(0);
static CHAIN_COUNTS: Counts = Counts::new();
const CHAIN_ID: WireIdentity = WireIdentity::new("test.chain", 0x8C01);
impl Wire<Owned> for ChainWire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "chain",
            CHAIN_ID,
            WireIdentity::new("test.chain.family", 0x8C02),
            WirePayloadIdentity::serialized(PayloadEncoding::RAW),
            RuntimeHeap::Allocates("chain test value"),
            self.decode,
        )
        .max_encoded_len(1)
        .exact()
    }
    fn encoded_size(&self, _: &Owned) -> EncodedSize {
        EncodedSize::Exact(1)
    }
    fn encode(&self, _: &Owned, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&[0])
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, Owned>) -> Ready<'s, Owned> {
        self.made.fetch_add(1, SeqCst);
        slot.write(Owned {
            counts: &CHAIN_COUNTS,
            panic_drop: false,
        })
    }
    fn decode(&self, _: PayloadEncoding, _: &[u8], _: &mut Owned) -> Result<(), WireError> {
        Ok(())
    }
    fn cleanup_declaration(&self) -> Option<CleanupDeclaration> {
        (self.declaration)()
    }
}
fn cannot_wait() -> Option<CleanupDeclaration> {
    Some(CleanupDeclaration::for_type::<Owned>(
        CHAIN_ID,
        "test domain",
        ReleaseWait::CannotWait,
        "fixture",
    ))
}
fn none_declared() -> Option<CleanupDeclaration> {
    None
}
fn other_type() -> Option<CleanupDeclaration> {
    Some(CleanupDeclaration::for_type::<u64>(
        CHAIN_ID,
        "test domain",
        ReleaseWait::CannotWait,
        "fixture",
    ))
}
fn other_wire() -> Option<CleanupDeclaration> {
    Some(CleanupDeclaration::for_type::<Owned>(
        WireIdentity::new("test.elsewhere", 0x8C03),
        "test domain",
        ReleaseWait::CannotWait,
        "fixture",
    ))
}
fn may_wait() -> Option<CleanupDeclaration> {
    Some(CleanupDeclaration::for_type::<Owned>(
        CHAIN_ID,
        "test domain",
        ReleaseWait::MayWait {
            dependency: "test domain lock",
        },
        "fixture",
    ))
}
// Decode `None` with drop glue: a counter-only destructor frees nothing.
static HEAP_FREE: ChainWire = ChainWire {
    decode: RuntimeHeap::None,
    declaration: none_declared,
    made: &CHAIN_MADE,
};
static BARE: ChainWire = ChainWire {
    decode: RuntimeHeap::Allocates("chain"),
    declaration: none_declared,
    made: &CHAIN_MADE,
};
static OTHER_TYPE: ChainWire = ChainWire {
    decode: RuntimeHeap::Allocates("chain"),
    declaration: other_type,
    made: &CHAIN_MADE,
};
static OTHER_WIRE: ChainWire = ChainWire {
    decode: RuntimeHeap::Allocates("chain"),
    declaration: other_wire,
    made: &CHAIN_MADE,
};
static WAITING: ChainWire = ChainWire {
    decode: RuntimeHeap::Allocates("chain"),
    declaration: may_wait,
    made: &CHAIN_MADE,
};
static DECLARED: ChainWire = ChainWire {
    decode: RuntimeHeap::Allocates("chain"),
    declaration: cannot_wait,
    made: &CHAIN_MADE,
};

fn chain_entry(wire: &'static ChainWire) -> TypedWire<Owned> {
    TypedWire {
        type_id: TypeId::of::<Owned>(),
        wire,
        info: wire.describe(),
    }
}
fn chain_name() -> RouteName {
    RouteName {
        direction: RouteDirection::Receive,
        kind: Some(UMessageType::Publish),
        source: TestUri(2).get_resource_uri(0x8001),
        sink: None,
    }
}
fn admit(
    wires: &[TypedWire<Owned>],
    native: bool,
    requested: ValueGuarantees,
) -> Result<AdmittedValues<Owned>, StartupError> {
    static REGION: StartupRegion<{ 1 << 15 }> = StartupRegion::new();
    static MEMORY: std::sync::OnceLock<StartupMemory> = std::sync::OnceLock::new();
    let memory = MEMORY.get_or_init(|| REGION.claim().require_fixture());
    admit_values::<Owned>(memory, wires, native, requested, chain_name)
}
fn one(guarantee: ValueGuarantee) -> ValueGuarantees {
    ValueGuarantees::NONE.with(guarantee)
}
use crate::transport::report::{
    DecodedValues, GuaranteeBasis, GuaranteeState, ProviderPolicy, ValueGuarantee, ValueGuarantees,
};

// PS-01: ordinary owning values need no declaration, and admission alone
// claims no stronger guarantee.
#[test]
fn ordinary_owning_values_are_admitted_without_any_declaration() {
    let admitted = admit(&[chain_entry(&BARE)], false, ValueGuarantees::NONE).require_fixture();
    let report = admitted.allocation();
    assert_eq!(report.values, DecodedValues::WithDropGlue);
    assert_eq!(report.requested, ValueGuarantees::NONE);
    assert_eq!(report.provider, ProviderPolicy::Unmodeled);
    assert_eq!(report.wires.len(), 1);
    let entry = report.wires.first().require_fixture();
    assert_eq!(entry.declaration, None);
    assert_eq!(entry.heap, RuntimeHeap::Allocates("chain"));
    for guarantee in [
        ValueGuarantee::NoPanicDestruction,
        ValueGuarantee::NonWaitingRelease,
        ValueGuarantee::NonWaitingAcquisition,
        ValueGuarantee::RecoverableAllocation,
    ] {
        assert_eq!(
            report.guarantee(guarantee),
            GuaranteeState::Unestablished,
            "{guarantee}"
        );
    }
}

// RSR-03: drop glue is not heap use. A heap-free declared lifecycle with a
// counter-only destructor is admitted and reported with its own class.
#[test]
fn heap_free_drop_glue_is_admitted_and_not_reported_as_heap_use() {
    let report = admit(&[chain_entry(&HEAP_FREE)], false, ValueGuarantees::NONE)
        .require_fixture()
        .allocation();
    assert_eq!(report.values, DecodedValues::WithDropGlue);
    assert_eq!(
        report.wires.first().require_fixture().heap,
        RuntimeHeap::None
    );
    assert!(!report.wire_allocates());
    // Only declared: nothing checks a wire's heap-free claim. A heap-free
    // lifecycle leaves no allocation to fail, vacuously, but says nothing
    // about waiting (R2-01).
    assert_eq!(
        report.guarantee(ValueGuarantee::RecoverableAllocation),
        GuaranteeState::Declared
    );
    assert_eq!(
        report.guarantee(ValueGuarantee::NonWaitingAcquisition),
        GuaranteeState::Unestablished
    );
    assert_eq!(
        report.guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Unestablished
    );
    // One allocating wire beside the heap-free one leaves allocation failure
    // unestablished: the vacuous declaration needs every wire.
    let mixed = admit(
        &[chain_entry(&HEAP_FREE), chain_entry(&BARE)],
        false,
        ValueGuarantees::NONE,
    )
    .require_fixture()
    .allocation();
    assert_eq!(
        mixed.guarantee(ValueGuarantee::RecoverableAllocation),
        GuaranteeState::Unestablished
    );
    assert_eq!(
        mixed.guarantee(ValueGuarantee::NonWaitingAcquisition),
        GuaranteeState::Unestablished
    );
}

// RSR-02: a declaration is reported as declared and never satisfies a
// requested guarantee, whatever it says.
#[test]
fn declarations_are_declared_never_established() {
    let report = admit(&[chain_entry(&DECLARED)], false, ValueGuarantees::NONE)
        .require_fixture()
        .allocation();
    let declaration = report
        .wires
        .first()
        .require_fixture()
        .declaration
        .require_fixture();
    assert!(declaration.covers::<Owned>() && declaration.wire == CHAIN_ID);
    assert_eq!(
        report.guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Declared
    );
    assert_eq!(
        report.guarantee(ValueGuarantee::NonWaitingRelease),
        GuaranteeState::Declared
    );
    for guarantee in [
        ValueGuarantee::NoPanicDestruction,
        ValueGuarantee::NonWaitingRelease,
    ] {
        assert!(matches!(
            admit(&[chain_entry(&DECLARED)], false, one(guarantee)),
            Err(StartupError::ValueGuaranteeRefused { guarantee: g, state: GuaranteeState::Declared, .. })
                if g == guarantee
        ));
    }
    // A waiting declaration is admitted for ordinary use and contradicts
    // non-waiting release by naming its dependency.
    let waiting = admit(&[chain_entry(&WAITING)], false, ValueGuarantees::NONE)
        .require_fixture()
        .allocation();
    assert_eq!(
        waiting.guarantee(ValueGuarantee::NonWaitingRelease),
        GuaranteeState::Contradicted("test domain lock")
    );
    assert!(matches!(
        admit(
            &[chain_entry(&WAITING)],
            false,
            one(ValueGuarantee::NonWaitingRelease)
        ),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::NonWaitingRelease,
            state: GuaranteeState::Contradicted("test domain lock"),
            ..
        })
    ));
    assert!(matches!(
        admit(
            &[chain_entry(&BARE)],
            false,
            one(ValueGuarantee::RecoverableAllocation)
        ),
        Err(StartupError::ValueGuaranteeRefused {
            state: GuaranteeState::Unestablished,
            ..
        })
    ));
}

#[test]
fn inconsistent_declarations_are_refused_by_name() {
    for (wire, needle) in [
        (&OTHER_TYPE, "different decoded type"),
        (&OTHER_WIRE, "different wire"),
    ] {
        assert!(matches!(
            admit(&[chain_entry(wire)], false, ValueGuarantees::NONE),
            Err(StartupError::CleanupDeclarationInvalid { wire: "chain", reason, .. }) if reason.contains(needle)
        ));
    }
}

// Native/mixed routes keep the sufficient no-drop-glue restriction, named as
// such rather than as heap use.
#[test]
fn native_or_mixed_routes_keep_the_no_drop_glue_restriction() {
    for wire in [&HEAP_FREE, &BARE, &DECLARED] {
        assert!(matches!(
            admit(&[chain_entry(wire)], true, ValueGuarantees::NONE),
            Err(StartupError::NativeValueNeedsDrop { .. })
        ));
    }
}

// RSR-04: a two-wire route keeps each wire's own declaration.
#[test]
fn a_two_wire_route_keeps_both_declarations() {
    let report = admit(
        &[chain_entry(&DECLARED), chain_entry(&WAITING)],
        false,
        ValueGuarantees::NONE,
    )
    .require_fixture()
    .allocation();
    assert_eq!(report.wires.len(), 2);
    let releases: std::vec::Vec<_> = report
        .wires
        .iter()
        .map(|entry| entry.declaration.map(|declaration| declaration.release))
        .collect();
    assert_eq!(
        releases,
        [
            Some(ReleaseWait::CannotWait),
            Some(ReleaseWait::MayWait {
                dependency: "test domain lock"
            })
        ]
    );
    assert_eq!(
        report.guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Declared
    );
    assert_eq!(
        report.guarantee(ValueGuarantee::NonWaitingRelease),
        GuaranteeState::Contradicted("test domain lock")
    );
    // One wire without a declaration leaves the route unestablished.
    let mixed = admit(
        &[chain_entry(&DECLARED), chain_entry(&BARE)],
        false,
        ValueGuarantees::NONE,
    )
    .require_fixture()
    .allocation();
    assert_eq!(mixed.wires.get(1).require_fixture().declaration, None);
    assert_eq!(
        mixed.guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Unestablished
    );
}

/// A no-drop-glue value type and wire: destruction runs no code.
struct PlainWire;
impl Wire<u64> for PlainWire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "plain",
            WireIdentity::new("test.plain", 0x8C04),
            WireIdentity::new("test.plain.family", 0x8C05),
            WirePayloadIdentity::serialized(PayloadEncoding::RAW),
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
        .max_encoded_len(8)
        .exact()
    }
    fn encoded_size(&self, _: &u64) -> EncodedSize {
        EncodedSize::Exact(8)
    }
    fn encode(&self, value: &u64, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, u64>) -> Ready<'s, u64> {
        slot.write(0)
    }
    fn decode(&self, _: PayloadEncoding, _: &[u8], _: &mut u64) -> Result<(), WireError> {
        Ok(())
    }
    fn cleanup_declaration(&self) -> Option<CleanupDeclaration> {
        PLAIN_CONSULTED.store(true, SeqCst);
        None
    }
}
static PLAIN: PlainWire = PlainWire;
static PLAIN_CONSULTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[test]
fn only_checked_facts_establish_a_requested_guarantee() {
    static REGION: StartupRegion<{ 1 << 12 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let destruction = ValueGuarantees::NONE
        .with(ValueGuarantee::NoPanicDestruction)
        .with(ValueGuarantee::NonWaitingRelease);
    let plain = [TypedWire {
        type_id: TypeId::of::<PlainWire>(),
        wire: &PLAIN as &dyn Wire<u64>,
        info: PLAIN.describe(),
    }];
    let report = admit_values::<u64>(&memory, &plain, false, destruction, chain_name)
        .require_fixture()
        .allocation();
    assert_eq!(report.values, DecodedValues::WithoutDropGlue);
    assert_eq!(report.requested, destruction);
    assert_eq!(
        report.guarantee(ValueGuarantee::NonWaitingRelease),
        GuaranteeState::Established(GuaranteeBasis::NoDropGlue)
    );
    // Allocation behavior stays a declaration even without drop glue, and
    // heap absence declares nothing about waiting (R2-01).
    assert!(matches!(
        admit_values::<u64>(
            &memory,
            &plain,
            false,
            one(ValueGuarantee::RecoverableAllocation),
            chain_name
        ),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::RecoverableAllocation,
            state: GuaranteeState::Declared,
            ..
        })
    ));
    assert!(matches!(
        admit_values::<u64>(
            &memory,
            &plain,
            false,
            one(ValueGuarantee::NonWaitingAcquisition),
            chain_name
        ),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::NonWaitingAcquisition,
            state: GuaranteeState::Unestablished,
            ..
        })
    ));
    let none = admit_values::<Owned>(
        &memory,
        &[],
        false,
        ValueGuarantees::NONE.with(ValueGuarantee::RecoverableAllocation),
        chain_name,
    )
    .require_fixture()
    .allocation();
    assert_eq!(none.values, DecodedValues::NotOwned);
    assert!(
        !PLAIN_CONSULTED.load(SeqCst),
        "a type without drop glue needs no declaration"
    );
    assert_eq!(
        none.guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Established(GuaranteeBasis::NoDecodedValues)
    );
}

// OWR-02/OWR-03 truth table: non-waiting acquisition and non-waiting release
// are independent requirements. Requiring one never requires the other, each
// is decided only by its own effects, and an established guarantee that was
// not required stays established without being admitted.
#[test]
fn acquisition_and_release_requirements_are_independent() {
    static REGION: StartupRegion<{ 1 << 13 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let plain = [TypedWire {
        type_id: TypeId::of::<PlainWire>(),
        wire: &PLAIN as &dyn Wire<u64>,
        info: PLAIN.describe(),
    }];
    let acquisition = ValueGuarantee::NonWaitingAcquisition;
    let release = ValueGuarantee::NonWaitingRelease;
    // No drop glue: release is established by that fact. Nothing declares
    // acquisition: the wire's heap-free class is not such a declaration
    // (R2-01), so acquisition is unestablished, not declared.
    let neither = admit_values::<u64>(&memory, &plain, false, ValueGuarantees::NONE, chain_name)
        .require_fixture()
        .allocation();
    assert!(neither.requested.is_empty());
    assert!(
        neither.established(release) && !neither.admitted(release),
        "established but not required"
    );
    assert!(!neither.established(acquisition) && !neither.admitted(acquisition));
    let release_only = admit_values::<u64>(&memory, &plain, false, one(release), chain_name)
        .require_fixture()
        .allocation();
    assert_eq!(release_only.requested, one(release));
    assert!(
        !release_only.requested.contains(acquisition),
        "release did not require acquisition"
    );
    assert!(release_only.admitted(release) && !release_only.admitted(acquisition));
    assert!(matches!(
        admit_values::<u64>(&memory, &plain, false, one(acquisition), chain_name),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::NonWaitingAcquisition,
            state: GuaranteeState::Unestablished,
            ..
        })
    ));
    // Both: refused for acquisition alone; release, being established, is not
    // what the refusal names.
    assert!(matches!(
        admit_values::<u64>(
            &memory,
            &plain,
            false,
            one(acquisition).with(release),
            chain_name
        ),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::NonWaitingAcquisition,
            ..
        })
    ));
    // An owning type: each requirement is refused for its own effect.
    assert!(matches!(
        admit(&[chain_entry(&BARE)], false, one(release)),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::NonWaitingRelease,
            state: GuaranteeState::Unestablished,
            ..
        })
    ));
    assert!(matches!(
        admit(&[chain_entry(&BARE)], false, one(acquisition)),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::NonWaitingAcquisition,
            state: GuaranteeState::Unestablished,
            ..
        })
    ));
    // A waiting release declaration contradicts release only, never acquisition.
    let waiting = admit(&[chain_entry(&WAITING)], false, ValueGuarantees::NONE)
        .require_fixture()
        .allocation();
    assert_eq!(
        waiting.guarantee(release),
        GuaranteeState::Contradicted("test domain lock")
    );
    assert_eq!(
        waiting.guarantee(acquisition),
        GuaranteeState::Unestablished
    );
    // No decoded values: all four combinations are admitted, each separately.
    for requested in [
        ValueGuarantees::NONE,
        one(acquisition),
        one(release),
        one(acquisition).with(release),
    ] {
        let none = admit_values::<Owned>(&memory, &[], false, requested, chain_name)
            .require_fixture()
            .allocation();
        assert_eq!(none.requested, requested);
        for guarantee in [acquisition, release] {
            assert!(none.established(guarantee));
            assert_eq!(none.admitted(guarantee), requested.contains(guarantee));
        }
    }
}

/// The R2-01 counterexample: a wire that truthfully declares a heap-free
/// lifecycle ([`RuntimeHeap::None`] both ways) but whose `init_slot` and
/// `decode` wait on a dependency that exists before them, a spin flag another
/// thread may hold. Waiting on it allocates nothing.
struct WaitingWire;
static DEPENDENCY_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DEPENDENCY_WAITS: AtomicUsize = AtomicUsize::new(0);
static WAITING_INITS: AtomicUsize = AtomicUsize::new(0);
static WAITING_WIRE: WaitingWire = WaitingWire;
fn wait_for_dependency() {
    while DEPENDENCY_HELD.load(SeqCst) {
        DEPENDENCY_WAITS.fetch_add(1, SeqCst);
        std::thread::yield_now();
    }
}
impl Wire<u32> for WaitingWire {
    fn describe(&self) -> WireInfo {
        WireInfo::new(
            "waiting",
            WireIdentity::new("test.waiting", 0x8C06),
            WireIdentity::new("test.waiting.family", 0x8C07),
            WirePayloadIdentity::serialized(PayloadEncoding::RAW),
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
        .max_encoded_len(4)
        .exact()
    }
    fn encoded_size(&self, _: &u32) -> EncodedSize {
        EncodedSize::Exact(4)
    }
    fn encode(&self, value: &u32, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, u32>) -> Ready<'s, u32> {
        wait_for_dependency();
        WAITING_INITS.fetch_add(1, SeqCst);
        slot.write(0)
    }
    fn decode(&self, _: PayloadEncoding, _: &[u8], _: &mut u32) -> Result<(), WireError> {
        wait_for_dependency();
        Ok(())
    }
}

// R2-01: heap absence is not a non-waiting acquisition declaration. The
// waiting heap-free wire gets no invented acquisition state; acquisition and
// release stay independent for neither, either and both requests; and no
// declared state is established or admitted.
#[test]
fn a_heap_free_decoder_that_waits_has_no_invented_acquisition_declaration() {
    static REGION: StartupRegion<{ 1 << 13 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let waiting = [TypedWire {
        type_id: TypeId::of::<WaitingWire>(),
        wire: &WAITING_WIRE as &dyn Wire<u32>,
        info: WAITING_WIRE.describe(),
    }];
    let acquisition = ValueGuarantee::NonWaitingAcquisition;
    let release = ValueGuarantee::NonWaitingRelease;
    let allocation = ValueGuarantee::RecoverableAllocation;
    let neither = admit_values::<u32>(&memory, &waiting, false, ValueGuarantees::NONE, chain_name)
        .require_fixture()
        .allocation();
    assert_eq!(neither.values, DecodedValues::WithoutDropGlue);
    assert_eq!(
        neither.wires.first().require_fixture().heap,
        RuntimeHeap::None
    );
    assert_eq!(
        neither.guarantee(acquisition),
        GuaranteeState::Unestablished,
        "no invented declaration"
    );
    assert_eq!(
        neither.guarantee(allocation),
        GuaranteeState::Declared,
        "vacuous, about the wires only"
    );
    for guarantee in [ValueGuarantee::NoPanicDestruction, release] {
        assert_eq!(
            neither.guarantee(guarantee),
            GuaranteeState::Established(GuaranteeBasis::NoDropGlue)
        );
    }
    assert!(neither.requested.is_empty());
    for guarantee in [
        ValueGuarantee::NoPanicDestruction,
        release,
        acquisition,
        allocation,
    ] {
        assert!(!neither.admitted(guarantee), "{guarantee} was not required");
        if neither.guarantee(guarantee) == GuaranteeState::Declared {
            assert!(
                !neither.established(guarantee),
                "a declaration never establishes {guarantee}"
            );
        }
    }
    // Release only: admitted on its own fact, acquisition not required.
    let release_only = admit_values::<u32>(&memory, &waiting, false, one(release), chain_name)
        .require_fixture()
        .allocation();
    assert!(release_only.admitted(release));
    assert!(!release_only.requested.contains(acquisition) && !release_only.admitted(acquisition));
    // Acquisition only, and both: refused by name for acquisition, unestablished.
    for requested in [one(acquisition), one(acquisition).with(release)] {
        assert!(matches!(
            admit_values::<u32>(&memory, &waiting, false, requested, chain_name),
            Err(StartupError::ValueGuaranteeRefused {
                guarantee: ValueGuarantee::NonWaitingAcquisition,
                state: GuaranteeState::Unestablished,
                ..
            })
        ));
    }
    // The vacuous allocation declaration is still only a declaration.
    assert!(matches!(
        admit_values::<u32>(&memory, &waiting, false, one(allocation), chain_name),
        Err(StartupError::ValueGuaranteeRefused {
            guarantee: ValueGuarantee::RecoverableAllocation,
            state: GuaranteeState::Declared,
            ..
        })
    ));
}

// R2-01 through the common receiving role: requiring non-waiting acquisition
// of the waiting heap-free wire is refused by name before the role takes its
// wire (PAIR-05: before placement and binding preparation, so the setup stays
// usable and `try_build` returns the builder); an ordinary subscriber is
// admitted, really waits on the dependency while its values are seeded, and
// still reports acquisition as unestablished.
#[test]
fn a_waiting_heap_free_subscriber_reports_acquisition_unestablished() {
    static REFUSED_REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let refused_memory = REFUSED_REGION.claim().require_fixture();
    let refused_setup =
        TransportSetup::handoff_on(&refused_memory, &CLOCK, NullHandoff).require_fixture();
    let inits_before = WAITING_INITS.load(SeqCst);
    let refused = Subscriber::<u32>::on(&refused_setup, TestUri(1).get_resource_uri(0x8001))
        .wire(WaitingWire)
        .require_value_guarantee(ValueGuarantee::NonWaitingAcquisition)
        .build();
    assert!(
        matches!(
            refused,
            Err(StartupError::ValueGuaranteeRefused {
                guarantee: ValueGuarantee::NonWaitingAcquisition,
                state: GuaranteeState::Unestablished,
                ..
            })
        ),
        "{:?}",
        refused.err()
    );
    assert_eq!(
        WAITING_INITS.load(SeqCst),
        inits_before,
        "refused before any value was seeded"
    );
    // The by-value form destroyed the returned builder (its zero-size wire's
    // destructor ran no code and completed); nothing was prepared or seeded.
    let disposition = refused_setup.last_refusal().require_fixture();
    assert_eq!(
        disposition.input,
        crate::transport::InputDisposition::Destroyed
    );
    assert!(!disposition.binding_prepared && !disposition.values_destroyed);
    assert_eq!(disposition.setup, crate::transport::SetupUsability::Usable);
    // `try_build` hands the builder and its wire back untouched instead.
    let retried = Subscriber::<u32>::on(&refused_setup, TestUri(1).get_resource_uri(0x8001))
        .wire(WaitingWire)
        .require_value_guarantee(ValueGuarantee::NonWaitingAcquisition)
        .try_build();
    let refusal = retried.err().require_fixture();
    assert_eq!(
        refusal.disposition().input,
        crate::transport::InputDisposition::Returned
    );
    assert_eq!(refused_setup.last_refusal(), Some(refusal.disposition()));
    assert!(refusal.into_builder().is_some(), "the builder came back");
    assert_eq!(WAITING_INITS.load(SeqCst), inits_before);
    // The refusal came before any binding preparation: the setup still enters runtime.
    assert!(refused_setup.enter_runtime().is_ok());

    let waits_before = DEPENDENCY_WAITS.load(SeqCst);
    DEPENDENCY_HELD.store(true, SeqCst);
    let built = std::thread::spawn(|| {
        static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
        let memory = REGION.claim().require_fixture();
        let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
        let _sub = Subscriber::<u32>::on(&setup, TestUri(1).get_resource_uri(0x8001))
            .wire(WaitingWire)
            .build()
            .require_fixture();
        let runtime = setup.enter_runtime().require_fixture();
        let allocation = runtime
            .routes()
            .first()
            .copied()
            .require_fixture()
            .allocation;
        (
            allocation.guarantee(ValueGuarantee::NonWaitingAcquisition),
            allocation.guarantee(ValueGuarantee::RecoverableAllocation),
            allocation.guarantee(ValueGuarantee::NonWaitingRelease),
            allocation.requested,
        )
    });
    // Hold the dependency until the build is seen waiting on it (bounded, so a
    // build that never initializes fails this test instead of hanging it).
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while DEPENDENCY_WAITS.load(SeqCst) == waits_before && std::time::Instant::now() < give_up {
        std::thread::yield_now();
    }
    let waited = DEPENDENCY_WAITS.load(SeqCst) > waits_before;
    DEPENDENCY_HELD.store(false, SeqCst);
    let joined = built.join();
    assert!(joined.is_ok(), "the subscriber build failed");
    assert!(waited, "seeding waited on the preexisting dependency");
    let Ok((acquisition, allocation, release, requested)) = joined else {
        return;
    };
    assert_eq!(acquisition, GuaranteeState::Unestablished);
    assert_eq!(allocation, GuaranteeState::Declared);
    assert_eq!(
        release,
        GuaranteeState::Established(GuaranteeBasis::NoDropGlue)
    );
    assert!(requested.is_empty(), "ordinary use requires nothing");
}

#[test]
fn a_required_release_guarantee_is_admitted_through_the_receiving_role() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
    let _sub = Subscriber::<u64>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(PlainWire)
        .require_value_guarantee(ValueGuarantee::NonWaitingRelease)
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let allocation = runtime
        .routes()
        .first()
        .copied()
        .require_fixture()
        .allocation;
    assert_eq!(allocation.requested, one(ValueGuarantee::NonWaitingRelease));
    assert!(allocation.admitted(ValueGuarantee::NonWaitingRelease));
    assert!(
        allocation.established(ValueGuarantee::NoPanicDestruction),
        "established without being required"
    );
    assert!(!allocation.admitted(ValueGuarantee::NoPanicDestruction));
    assert!(!allocation.admitted(ValueGuarantee::NonWaitingAcquisition));
}

#[test]
fn admission_and_refusal_create_no_value() {
    let before = CHAIN_MADE.load(SeqCst);
    for wire in [
        &BARE,
        &HEAP_FREE,
        &DECLARED,
        &WAITING,
        &OTHER_TYPE,
        &OTHER_WIRE,
    ] {
        let _ = admit(&[chain_entry(wire)], false, ValueGuarantees::NONE);
        let _ = admit(
            &[chain_entry(wire)],
            false,
            one(ValueGuarantee::NonWaitingRelease),
        );
        let _ = admit(&[chain_entry(wire)], true, ValueGuarantees::NONE);
    }
    // Other tests may seed through their own counters only.
    assert_eq!(CHAIN_MADE.load(SeqCst), before, "admission seeds nothing");
}

#[test]
fn seeding_needs_an_admission_that_covered_its_wire() {
    static REGION: StartupRegion<{ 1 << 14 }> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: usize::MAX,
        panic_drop: false,
    };
    let memory = REGION.claim().require_fixture();
    let uncovered = admit_values::<Owned>(&memory, &[], false, ValueGuarantees::NONE, chain_name)
        .require_fixture();
    assert_eq!(uncovered.allocation().values, DecodedValues::NotOwned);
    assert!(matches!(
        initialize(&memory, &WIRE, 2, &uncovered),
        Err(StartupError::InvalidConfig(_))
    ));
    assert_eq!(COUNTS.made.load(SeqCst), 0);
}

#[test]
fn an_ordinary_owning_subscriber_is_admitted_and_a_required_guarantee_refused_first() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let memory = REGION.claim().require_fixture();
    {
        let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
        let result = Subscriber::<Owned>::on(&setup, TestUri(1).get_resource_uri(0x8001))
            .wire(ChainWire {
                decode: RuntimeHeap::Allocates("chain"),
                declaration: cannot_wait,
                made: &MADE,
            })
            .require_value_guarantee(ValueGuarantee::NonWaitingRelease)
            .build();
        assert!(
            matches!(
                result,
                Err(StartupError::ValueGuaranteeRefused {
                    state: GuaranteeState::Declared,
                    ..
                })
            ),
            "{:?}",
            result.err()
        );
        assert_eq!(MADE.load(SeqCst), 0, "refused before any value");
    }
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
    let _sub = Subscriber::<Owned>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(ChainWire {
            decode: RuntimeHeap::Allocates("chain"),
            declaration: none_declared,
            made: &MADE,
        })
        .build()
        .require_fixture();
    assert!(
        MADE.load(SeqCst) > 0,
        "ordinary admission seeded owning values"
    );
}

#[test]
fn an_admitted_subscriber_reports_its_decode_classes_and_declaration() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
    let _sub = Subscriber::<Owned>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(OwnedWire {
            counts: &COUNTS,
            panic_init_at: usize::MAX,
            panic_drop: false,
        })
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let report = runtime.routes().first().copied().require_fixture();
    let allocation = report.allocation;
    assert_eq!(
        allocation.direction,
        crate::transport::WireDirection::Decode
    );
    assert_eq!(allocation.wires.len(), 1);
    let entry = allocation.wires.first().require_fixture();
    assert_eq!(entry.heap, RuntimeHeap::Allocates("owned test value"));
    assert_eq!(entry.wire, "owned-count");
    assert!(entry
        .declaration
        .is_some_and(|declaration| declaration.covers::<Owned>()));
    assert!(allocation.wire_allocates());
    assert_eq!(
        allocation.guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Declared
    );
    assert!(
        matches!(report.heap, RuntimeHeap::None),
        "the binding's own class stays separate"
    );
    assert!(!report.native_payload);
}

struct RefuseReceive;
impl SetupCheck for RefuseReceive {
    fn route(&self, _: &TransportView<'_>, route: &RouteView) -> Result<(), StartupError> {
        if route.report.route.direction == RouteDirection::Receive {
            Err(StartupError::InvalidConfig(
                "late receive admission refusal",
            ))
        } else {
            Ok(())
        }
    }
    fn transport(&self, _: &TransportView<'_>) -> Result<(), StartupError> {
        Ok(())
    }
}
static REFUSE_RECEIVE: RefuseReceive = RefuseReceive;

#[test]
fn owned_seeds_are_cleaned_after_late_subscriber_policy_refusal() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff)
        .require_fixture()
        .strict(&REFUSE_RECEIVE);
    let result = Subscriber::<Owned>::on(&setup, TestUri(1).get_resource_uri(0x8001))
        .wire(OwnedWire {
            counts: &COUNTS,
            panic_init_at: usize::MAX,
            panic_drop: false,
        })
        .build();
    assert!(matches!(
        result,
        Err(StartupError::InvalidConfig(
            "late receive admission refusal"
        ))
    ));
    assert!(COUNTS.made.load(SeqCst) > 0);
    assert_eq!(COUNTS.made.load(SeqCst), COUNTS.dropped.load(SeqCst));
}

#[test]
fn owned_seeds_are_cleaned_after_late_rpc_policy_refusal() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff)
        .require_fixture()
        .strict(&REFUSE_RECEIVE);
    let result = RpcClient::<Owned, Owned>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
        .wire(OwnedWire {
            counts: &COUNTS,
            panic_init_at: usize::MAX,
            panic_drop: false,
        })
        .max_in_flight(2)
        .build();
    assert!(matches!(
        result,
        Err(StartupError::InvalidConfig(
            "late receive admission refusal"
        ))
    ));
    assert_eq!(COUNTS.made.load(SeqCst), 2);
    assert_eq!(COUNTS.dropped.load(SeqCst), 2);
}

#[test]
fn owned_seeds_survive_until_response_owner_allocation_finishes() {
    static REGION: StartupRegion<16384> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: usize::MAX,
        panic_drop: false,
    };
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture();
    let source = TestUri(2).get_resource_uri(1);
    let sink = TestUri(1).get_source_uri();
    let name = memory
        .place(RouteName {
            direction: RouteDirection::Receive,
            kind: Some(UMessageType::Response),
            source: source.clone(),
            sink: Some(sink.clone()),
        })
        .require_fixture();
    let common = RxCommon::new(
        name,
        RouteId(0),
        super::super::BindingRoute(0),
        Some(UMessageType::Response),
        source,
        Some(sink),
        &[],
        Envelope::NativeWholeFrame,
        &[],
        crate::frame::header::HeaderLimits { max_token_len: 0 },
        PeerTable::new_in(&memory, 1).require_fixture(),
        Qos::DEFAULT,
        RuntimeHeap::None,
        &[],
        setup.shared(),
    );
    // Storage mechanics only: admission is decided by `prepare`; this seeds
    // without it to exercise the later-refusal seed cleanup.
    let table = CallTable::<Owned>::prepare_admitted(
        &memory,
        2,
        1,
        false,
        &[],
        Some(&WIRE),
        LifetimePolicy::default(),
        &AdmittedValues::unchecked_for_storage_tests(),
        &core::cell::Cell::new(false),
    )
    .require_fixture();
    assert_eq!(COUNTS.dropped.load(SeqCst), 0);
    // Exhaust only this 16 KiB test region after table preparation, forcing the
    // later ClientResponses placement to fail with all completed seeds owned.
    while memory.bytes(16).is_ok() {}
    while memory.bytes(1).is_ok() {}
    assert!(table.with_responses(&memory, common).is_err());
    assert_eq!(COUNTS.made.load(SeqCst), 2);
    assert_eq!(COUNTS.dropped.load(SeqCst), 2);
}

#[test]
fn completed_seeds_are_cleaned_when_a_later_initializer_unwinds() {
    static REGION: StartupRegion<16384> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: 2,
        panic_drop: false,
    };
    let memory = REGION.claim().require_fixture();
    assert!(catch_unwind(AssertUnwindSafe(|| initialize(
        &memory,
        &WIRE,
        4,
        &AdmittedValues::unchecked_for_storage_tests()
    )))
    .is_err());
    assert_eq!(COUNTS.made.load(SeqCst), 2);
    assert_eq!(COUNTS.dropped.load(SeqCst), 2);
}

#[test]
fn owned_clear_and_reinitialize_tracks_exactly_one_live_value() {
    static REGION: StartupRegion<16384> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: usize::MAX,
        panic_drop: false,
    };
    let memory = REGION.claim().require_fixture();
    let guard = initialize(
        &memory,
        &WIRE,
        1,
        &AdmittedValues::unchecked_for_storage_tests(),
    )
    .require_fixture();
    let slot = guard.slots().first().require_fixture();
    // SAFETY: this unpublished test owns the sole value obligation. No borrower,
    // index pool, route, or callback can access it; every temporary ends before
    // the next transition. Guard retains cleanup until the final drop below.
    unsafe {
        assert!(slot.get().is_some());
        slot.clear();
        assert!(slot.get().is_none());
        slot.clear();
        slot.get_or_init(&WIRE).require_fixture();
        assert!(slot.get().is_some());
    }
    assert_eq!(COUNTS.made.load(SeqCst), 2);
    assert_eq!(COUNTS.dropped.load(SeqCst), 1);
    drop(guard);
    assert_eq!(COUNTS.dropped.load(SeqCst), 2);
}

#[test]
fn destructor_unwind_does_not_authorize_a_second_drop() {
    static REGION: StartupRegion<16384> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: usize::MAX,
        panic_drop: true,
    };
    let memory = REGION.claim().require_fixture();
    let guard = initialize(
        &memory,
        &WIRE,
        1,
        &AdmittedValues::unchecked_for_storage_tests(),
    )
    .require_fixture();
    let slot = guard.slots().first().require_fixture();
    // SAFETY: the slot is exclusively owned and unpublished, with no live value
    // references. There is no index pool to return it to on unwind; the guard's
    // subsequent cleanup observes the cleared initialized flag.
    assert!(catch_unwind(AssertUnwindSafe(|| unsafe { slot.clear() })).is_err());
    drop(guard);
    assert_eq!(COUNTS.dropped.load(SeqCst), 1);
}

#[test]
fn forgotten_seed_owner_leaks_without_destroying_a_live_value() {
    static REGION: StartupRegion<16384> = StartupRegion::new();
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: usize::MAX,
        panic_drop: false,
    };
    let memory = REGION.claim().require_fixture();
    let guard = initialize(
        &memory,
        &WIRE,
        1,
        &AdmittedValues::unchecked_for_storage_tests(),
    )
    .require_fixture();
    core::mem::forget(guard);
    assert_eq!(COUNTS.made.load(SeqCst), 1);
    assert_eq!(COUNTS.dropped.load(SeqCst), 0);
}

#[test]
fn serialized_owned_decode_is_admitted_but_native_or_mixed_decode_still_refuses() {
    static COUNTS: Counts = Counts::new();
    static WIRE: OwnedWire = OwnedWire {
        counts: &COUNTS,
        panic_init_at: usize::MAX,
        panic_drop: false,
    };
    let serialized = WIRE.describe();
    let mut native = serialized;
    native.identity.native_type_token = Some(crate::frame::native::NativeTypeToken::from_u32(7));
    let entry = |info| TypedWire {
        type_id: TypeId::of::<Owned>(),
        wire: &WIRE as &dyn Wire<Owned>,
        info,
    };
    let name = || RouteName {
        direction: RouteDirection::Receive,
        kind: Some(UMessageType::Response),
        source: TestUri(2).get_resource_uri(1),
        sink: Some(TestUri(1).get_source_uri()),
    };
    assert!(super::super::rpc::check_decoders(&[entry(serialized)], name).is_ok());
    assert!(matches!(
        super::super::rpc::check_decoders(&[entry(native)], name),
        Err(StartupError::RouteNeedsHeapAtRuntime { .. })
    ));
    assert!(matches!(
        super::super::rpc::check_decoders(&[entry(serialized), entry(native)], name),
        Err(StartupError::RouteNeedsHeapAtRuntime { .. })
    ));
}

#[repr(align(128))]
struct AlignedZst;
struct ZstWire;
impl Wire<AlignedZst> for ZstWire {
    fn describe(&self) -> WireInfo {
        crate::transport::tests::TestWire { fail_encode: false }.describe()
    }
    fn encode(&self, _: &AlignedZst, _: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        Ok(())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, AlignedZst>) -> Ready<'s, AlignedZst> {
        slot.write(AlignedZst)
    }
    fn decode(&self, _: PayloadEncoding, _: &[u8], _: &mut AlignedZst) -> Result<(), WireError> {
        Ok(())
    }
}

#[test]
fn empty_and_aligned_zero_sized_slots_preserve_validity() {
    static REGION: StartupRegion<16384> = StartupRegion::new();
    static WIRE: ZstWire = ZstWire;
    let memory = REGION.claim().require_fixture();
    let empty = initialize(
        &memory,
        &WIRE,
        0,
        &AdmittedValues::unchecked_for_storage_tests(),
    )
    .require_fixture();
    assert!(empty.slots().is_empty());
    let seeds = initialize(
        &memory,
        &WIRE,
        3,
        &AdmittedValues::unchecked_for_storage_tests(),
    )
    .require_fixture();
    for slot in seeds.slots() {
        // SAFETY: each logical ZST slot is unpublished and exclusively owned;
        // shared borrows end before clear, and clear leaves no-drop T initialized.
        unsafe {
            let value = slot.get().require_fixture();
            assert_eq!((core::ptr::from_ref(value) as usize) % 128, 0);
            slot.clear();
            assert!(slot.get().is_some());
        }
    }
}
