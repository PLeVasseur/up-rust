// Copyright (c) 2026 Contributors to the Eclipse Foundation
// SPDX-License-Identifier: Apache-2.0
//! Source4 controls: route-scope guarantee requests and refusals (PAIR-02),
//! contributor and startup composition (PAIR-03), declared resource policies
//! (PAIR-06), per-attempt setup disposition (PAIR-05) and the CALLBACK-002
//! hook policy (R2-05). Source5 adds attempt-local reentry and completion
//! controls (R4-03) and provider-chain controls (R4-04). Each test drives the
//! real role builders, report and service code; none establishes a guarantee
//! by declaration.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
extern crate std;

use super::*;
use crate::communication::{
    two_mode::{NotificationListener, Notifier, Publisher, RpcClient, RpcServer, Subscriber},
    LocalUriProvider,
};
use crate::memory::StartupRegion;
use crate::platform::{Monotonic, Platform, PlatformError, PlatformInit, WaitResult};
use crate::test_support::FixtureResult as _;
use crate::transport::binding::{
    BindingRefusal, BindingRoute, BindingSetup, Capabilities, PreparedRoute, RouteDeclaration,
    RouteKind, RuntimePort,
};
use crate::transport::qos::QosSupport;
use crate::transport::resource::{
    BindingResources, Exhaustion, Failure, FrameRelease, PolicyFact, ReleaseWaiting, RequestLimits,
    ResourcePolicy, Waiting,
};
use crate::transport::tests::{NullHandoff, TestUri, TestWire, CLOCK, ENCODING, FAMILY_ID};
use crate::transport::{
    CarriedWire, CarrierRoute, Envelope, InputDisposition, SetupCheck, SetupDisposition,
    SetupUsability, StartupError, TransportSetup, TransportView,
};
use crate::uattributes::PayloadEncoding;
use crate::wire::{
    CleanupDeclaration, EncodedSize, PayloadWriter, Ready, ReleaseWait, RuntimeHeap, StartupSlot,
    Wire, WireError, WireIdentity, WireInfo, WirePayloadIdentity,
};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::panic::{catch_unwind, AssertUnwindSafe};

const ALL: [ValueGuarantee; 4] = ALL_VALUE_GUARANTEES;

// ------------------------------------------------------------ providers

/// A provider that refuses at exhaustion and never waits, but whose release
/// may wait for its lock.
static LOCKED_RELEASE: ResourcePolicy =
    ResourcePolicy::undeclared("test provider: locked release", "test")
        .with_requests(RequestLimits::layout_only())
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::Never)
        .with_release(ReleaseWaiting::MayWait {
            dependency: "the provider's release lock",
            finite_deadline: false,
        })
        .with_failure(Failure::Never);

/// The converse: acquisition waits, release never does.
static LOCKED_ACQUISITION: ResourcePolicy =
    ResourcePolicy::undeclared("test provider: locked acquisition", "test")
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::MayWait("the provider's acquisition lock"))
        .with_release(ReleaseWaiting::Never)
        .with_failure(Failure::Never);

/// An allocator that may end the process on exhaustion; everything else unknown.
static ABORTING: ResourcePolicy =
    ResourcePolicy::undeclared("test provider: aborting", "not inspected")
        .with_exhaustion(Exhaustion::EndsProcess);

/// Each provider states its wait on its own side: the locked release
/// contradicts non-waiting release only, the locked acquisition non-waiting
/// acquisition only; every favourable stated fact is declared, never
/// established.
#[test]
fn provider_policies_state_each_wait_on_its_own_side() {
    assert_eq!(
        LOCKED_RELEASE.state(ValueGuarantee::NonWaitingRelease),
        GuaranteeState::Contradicted("the provider's release lock")
    );
    assert_eq!(
        LOCKED_RELEASE.state(ValueGuarantee::NonWaitingAcquisition),
        GuaranteeState::Declared
    );
    assert_eq!(
        LOCKED_ACQUISITION.state(ValueGuarantee::NonWaitingAcquisition),
        GuaranteeState::Contradicted("the provider's acquisition lock")
    );
    assert_eq!(
        LOCKED_ACQUISITION.state(ValueGuarantee::NonWaitingRelease),
        GuaranteeState::Declared
    );
    for policy in [&LOCKED_RELEASE, &LOCKED_ACQUISITION] {
        assert_eq!(
            policy.state(ValueGuarantee::NoPanicDestruction),
            GuaranteeState::Declared
        );
        assert_eq!(
            policy.state(ValueGuarantee::RecoverableAllocation),
            GuaranteeState::Declared
        );
    }
}

/// A wire's decode policy through the locked-release provider.
static DECODE_THROUGH_LOCKED_RELEASE: ResourcePolicy =
    ResourcePolicy::undeclared("test wire decode", "test")
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::Never)
        .with_release(ReleaseWaiting::Never)
        .with_failure(Failure::Never)
        .through(&LOCKED_RELEASE);

// ---------------------------------------------------------------- wires

static COUNTING_DESCRIBES: AtomicUsize = AtomicUsize::new(0);
static OTHER_DESCRIBES: AtomicUsize = AtomicUsize::new(0);

fn info(
    name: &'static str,
    id: WireIdentity,
    encode: RuntimeHeap,
    decode: RuntimeHeap,
) -> WireInfo {
    WireInfo::new(
        name,
        id,
        FAMILY_ID,
        WirePayloadIdentity::serialized(ENCODING),
        encode,
        decode,
    )
    .max_encoded_len(4)
    .exact()
}

macro_rules! u32_wire {
    ($name:ident, $counter:ident, $label:literal, $id:literal, $encode:expr, $decode:expr, $policy:expr) => {
        #[derive(Clone, Copy)]
        struct $name;
        impl Wire<u32> for $name {
            fn describe(&self) -> WireInfo {
                $counter.fetch_add(1, SeqCst);
                info($label, WireIdentity::new($label, $id), $encode, $decode)
            }
            fn encoded_size(&self, _: &u32) -> EncodedSize {
                EncodedSize::Exact(4)
            }
            fn encode(&self, value: &u32, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
                out.put(&value.to_le_bytes())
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
            fn resource_policy(&self, _: WireDirection) -> Option<&'static ResourcePolicy> {
                $policy
            }
        }
    };
}

u32_wire!(
    Counting,
    COUNTING_DESCRIBES,
    "test.counting",
    11,
    RuntimeHeap::None,
    RuntimeHeap::None,
    None
);
u32_wire!(
    AllocatesThroughLockedRelease,
    OTHER_DESCRIBES,
    "test.locked-release",
    12,
    RuntimeHeap::Allocates("test decode allocates"),
    RuntimeHeap::Allocates("test decode allocates"),
    Some(&DECODE_THROUGH_LOCKED_RELEASE)
);
u32_wire!(
    HeapFree,
    OTHER_DESCRIBES,
    "test.heap-free",
    13,
    RuntimeHeap::None,
    RuntimeHeap::None,
    None
);
u32_wire!(
    AllocatesUndeclared,
    OTHER_DESCRIBES,
    "test.undeclared",
    14,
    RuntimeHeap::Allocates("test encode allocates"),
    RuntimeHeap::Allocates("test decode allocates"),
    None
);
u32_wire!(
    AllocatesThroughAborting,
    OTHER_DESCRIBES,
    "test.aborting",
    15,
    RuntimeHeap::Allocates("test encode allocates"),
    RuntimeHeap::Allocates("test decode allocates"),
    Some(&ABORTING)
);

/// A drop-bearing value, counted.
struct Owning(u32);
static OWNING_DROPS: AtomicUsize = AtomicUsize::new(0);
impl Drop for Owning {
    fn drop(&mut self) {
        OWNING_DROPS.fetch_add(1, SeqCst);
    }
}

/// A wire for `Owning`, declaring cleanup per its mode.
#[derive(Clone, Copy)]
struct OwningWire {
    declare: Option<ReleaseWait>,
    wrong_type: bool,
}
const OWNING_ID: WireIdentity = WireIdentity::new("test.owning", 16);
impl Wire<Owning> for OwningWire {
    fn describe(&self) -> WireInfo {
        info(
            "test.owning",
            OWNING_ID,
            RuntimeHeap::Allocates("owning"),
            RuntimeHeap::Allocates("owning"),
        )
    }
    fn encode(&self, value: &Owning, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.0.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, Owning>) -> Ready<'s, Owning> {
        slot.write(Owning(0))
    }
    fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut Owning) -> Result<(), WireError> {
        into.0 = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
    fn cleanup_declaration(&self) -> Option<CleanupDeclaration> {
        let release = self.declare?;
        Some(if self.wrong_type {
            CleanupDeclaration::for_type::<u32>(OWNING_ID, "test domain", release, "test record")
        } else {
            CleanupDeclaration::for_type::<Owning>(OWNING_ID, "test domain", release, "test record")
        })
    }
}

/// A wire whose destruction is observed, and can unwind on demand.
struct DropProbeWire {
    panic: bool,
}
static PROBE_DROPS: AtomicUsize = AtomicUsize::new(0);
impl Drop for DropProbeWire {
    fn drop(&mut self) {
        PROBE_DROPS.fetch_add(1, SeqCst);
        assert!(!self.panic, "intentional wire destructor unwind");
    }
}
impl Wire<u32> for DropProbeWire {
    fn describe(&self) -> WireInfo {
        info(
            "test.drop-probe",
            WireIdentity::new("test.drop-probe", 17),
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
    }
    fn encode(&self, value: &u32, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, u32>) -> Ready<'s, u32> {
        slot.write(0)
    }
    fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut u32) -> Result<(), WireError> {
        *into = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
}

// ------------------------------------------------------------- bindings

/// A handoff binding that declares its per-route resources.
struct DeclaringHandoff {
    resources: &'static BindingResources,
}
impl BindingSetup for DeclaringHandoff {
    type Running = NullHandoff;
    fn name(&self) -> &'static str {
        "declaring-handoff"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::new(
            Envelope::NativeWholeFrame,
            &[Envelope::NativeWholeFrame],
            1 << 20,
        )
        .with_per_message_encoding(true)
        .with_truncate_payload(true)
    }
    fn qos_support(&self, _: RouteKind) -> QosSupport {
        QosSupport::new()
            .with_reliable(true)
            .with_drop_oldest(true)
            .with_drop_newest(true)
            .with_wait(true)
            .with_max_depth(64)
    }
    fn prepare_route(&mut self, _: &RouteDeclaration<'_>) -> Result<PreparedRoute, BindingRefusal> {
        Ok(PreparedRoute::new(BindingRoute(0), RuntimeHeap::None).with_resources(self.resources))
    }
    fn into_running(self, _: RuntimePort) -> Result<NullHandoff, BindingRefusal> {
        Ok(NullHandoff)
    }
}

static INLINE_NEVER: BindingResources = BindingResources::new(FrameRelease::Inline {
    wait: PolicyFact::Stated(Waiting::Never),
    failure: PolicyFact::Stated(Failure::Never),
});
static DEFERRED: BindingResources = BindingResources::new(FrameRelease::Deferred {
    dependency: "the port lock",
});

// ---------------------------------------------------------------- tests

fn setup_in<const N: usize>(region: &'static StartupRegion<N>) -> TransportSetup {
    let memory = region.claim().require_fixture();
    TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff).require_fixture()
}

fn refused_by_configuration(error: &StartupError, expected: ValueGuarantee) -> bool {
    matches!(error, StartupError::RouteGuaranteeRefused {
        guarantee,
        contributor: Contributor::Configuration,
        state: GuaranteeState::Unestablished,
        ..
    } if *guarantee == expected)
}

/// PAIR-02: every role family refuses a route-scope requirement by name,
/// before it runs any caller code or takes its wire, and the setup stays usable.
#[test]
fn every_role_family_refuses_a_route_scope_requirement_before_taking_anything() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    let before = COUNTING_DESCRIBES.load(SeqCst);
    for guarantee in ALL {
        let refused = Publisher::<u32>::on(&setup, &TestUri(1), 0x8001_u16)
            .wire(Counting)
            .require_route_guarantee(guarantee)
            .try_build()
            .err()
            .require_fixture();
        assert!(
            refused_by_configuration(refused.error(), guarantee),
            "{:?}",
            refused.error()
        );
        assert_eq!(
            refused.disposition(),
            crate::transport::SetupDisposition::RETURNED
        );
        assert!(refused.into_builder().is_some());

        let refused =
            Notifier::<u32>::on(&setup, &TestUri(1), 0x8002_u16, TestUri(2).get_source_uri())
                .wire(Counting)
                .require_route_guarantee(guarantee)
                .try_build()
                .err()
                .require_fixture();
        assert!(refused_by_configuration(refused.error(), guarantee));
        assert!(refused.into_builder().is_some());

        let refused = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
            .wire(Counting)
            .require_route_guarantee(guarantee)
            .try_build()
            .err()
            .require_fixture();
        assert!(refused_by_configuration(refused.error(), guarantee));
        assert!(refused.into_builder().is_some());

        let refused =
            NotificationListener::<u32>::on(&setup, TestUri(2).get_source_uri(), &TestUri(1))
                .wire(Counting)
                .require_route_guarantee(guarantee)
                .try_build()
                .err()
                .require_fixture();
        assert!(refused_by_configuration(refused.error(), guarantee));
        assert!(refused.into_builder().is_some());

        let refused =
            RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
                .wire(Counting)
                .require_route_guarantee(guarantee)
                .try_build()
                .err()
                .require_fixture();
        assert!(refused_by_configuration(refused.error(), guarantee));
        assert!(refused.into_builder().is_some());

        let refused = RpcServer::<u32, u32>::on(&setup, &TestUri(2), 1_u16)
            .wire(Counting)
            .require_route_guarantee(guarantee)
            .try_build()
            .err()
            .require_fixture();
        assert!(refused_by_configuration(refused.error(), guarantee));
        assert!(refused.into_builder().is_some());
    }
    assert_eq!(
        COUNTING_DESCRIBES.load(SeqCst),
        before,
        "no wire's describe ran: refused before caller code"
    );
    // Ordinary routes are still admitted on the same setup, and it enters runtime.
    let _publisher = Publisher::<u32>::on(&setup, &TestUri(1), 0x8001_u16)
        .wire(TestWire { fail_encode: false })
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let report = runtime.routes().first().copied().require_fixture();
    for guarantee in ALL {
        let whole = report.route_guarantee(guarantee);
        assert!(!whole.required && !whole.admitted(), "{whole:?}");
        assert_eq!(report.allocation.route_required, ValueGuarantees::NONE);
    }
}

/// PAIR-02/03/06: every wire, the binding, each provider and the configuration
/// are kept as separate contributors with their own states; the route state is
/// the worst of them and names its first blocking contributor. Required,
/// established and admitted stay separate; nothing unrequested is refused.
#[test]
fn contributors_keep_each_wire_binding_provider_and_the_configuration() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    let _sub = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(AllocatesThroughLockedRelease)
        .also_wire(HeapFree)
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let report = runtime.routes().first().copied().require_fixture();
    let states = |g| report.contributors(g).collect::<std::vec::Vec<_>>();
    let wire = |name| Contributor::Wire {
        wire: name,
        direction: WireDirection::Decode,
    };

    let release = states(ValueGuarantee::NonWaitingRelease);
    let contributors: std::vec::Vec<_> = release.iter().map(|state| state.contributor).collect();
    assert_eq!(
        contributors,
        std::vec![
            Contributor::Values,
            wire("test.locked-release"),
            wire("test.heap-free"),
            Contributor::Binding,
            Contributor::Provider {
                domain: Some("test provider: locked release")
            },
            Contributor::Configuration,
        ]
    );
    // `u32` has no drop glue: the values contributor alone is established.
    assert_eq!(
        release[0].state,
        GuaranteeState::Established(GuaranteeBasis::NoDropGlue)
    );
    assert_eq!(
        release[1].state,
        GuaranteeState::Declared,
        "the wire's own release never waits"
    );
    assert_eq!(
        release[2].state,
        GuaranteeState::Declared,
        "heap-free: nothing to release"
    );
    assert_eq!(
        release[3].state,
        GuaranteeState::Unestablished,
        "the binding declared no release"
    );
    assert_eq!(
        release[4].state,
        GuaranteeState::Contradicted("the provider's release lock")
    );
    assert_eq!(release[5].state, GuaranteeState::Unestablished);
    let whole = report.route_guarantee(ValueGuarantee::NonWaitingRelease);
    assert_eq!(
        whole.state,
        GuaranteeState::Contradicted("the provider's release lock")
    );
    assert_eq!(
        whole.blocking.map(|state| state.contributor),
        Some(Contributor::Provider {
            domain: Some("test provider: locked release")
        })
    );
    assert!(!whole.required && !whole.established() && !whole.admitted());

    // Acquisition is independent of release: the same provider never waits to acquire.
    let acquisition = states(ValueGuarantee::NonWaitingAcquisition);
    assert_eq!(
        acquisition[0].state,
        GuaranteeState::Unestablished,
        "R2-01 value scope"
    );
    assert_eq!(acquisition[1].state, GuaranteeState::Declared);
    assert_eq!(
        acquisition[2].state,
        GuaranteeState::Unestablished,
        "heap-free states no acquisition"
    );
    assert_eq!(acquisition[4].state, GuaranteeState::Declared);
    // Narrow value facts stay narrow: the value scope reports Established...
    assert_eq!(
        report
            .allocation
            .guarantee(ValueGuarantee::NoPanicDestruction),
        GuaranteeState::Established(GuaranteeBasis::NoDropGlue)
    );
    // ...while the whole route is not established for any guarantee.
    for guarantee in ALL {
        let whole = report.route_guarantee(guarantee);
        assert!(!whole.established(), "{guarantee:?}: {whole:?}");
        assert!(whole.blocking.is_some());
    }
    // Per-wire value-scope view (PAIR-03).
    assert_eq!(
        report
            .allocation
            .wire_value_guarantee(0, ValueGuarantee::NonWaitingRelease),
        Some(GuaranteeState::Established(GuaranteeBasis::NoDropGlue))
    );
    assert_eq!(
        report
            .allocation
            .wire_value_guarantee(2, ValueGuarantee::NonWaitingRelease),
        None
    );
    // Startup composition keeps the unknowns and contradictions.
    let summary = runtime.guarantee_summary();
    assert_eq!(summary.routes, 1);
    assert_eq!(summary.undeclared_bindings, 1);
    assert_eq!(summary.unnamed_providers, 0);
    let release_counts = summary
        .counts
        .iter()
        .find(|c| c.guarantee == ValueGuarantee::NonWaitingRelease)
        .copied()
        .require_fixture();
    assert_eq!(
        (
            release_counts.route_contradicted,
            release_counts.route_established
        ),
        (1, 0)
    );
    assert_eq!(
        (release_counts.route_required, release_counts.value_required),
        (0, 0)
    );
}

/// A send route owns no decoded value, yet its wires, binding, providers and
/// configuration still contribute: the narrow vacuous fact establishes only
/// the values contributor. An allocating wire that names no policy shows its
/// provider as unnamed; an aborting provider contradicts recoverable exhaustion.
#[test]
fn a_send_route_owning_no_values_still_reaches_its_contributors() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    let _publisher = Publisher::<u32>::on(&setup, &TestUri(1), 0x8001_u16)
        .wire(AllocatesUndeclared)
        .also_wire(AllocatesThroughAborting)
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let report = runtime.routes().first().copied().require_fixture();
    assert_eq!(report.allocation.direction, WireDirection::Encode);
    let exhaustion: std::vec::Vec<_> = report
        .contributors(ValueGuarantee::RecoverableAllocation)
        .collect();
    assert_eq!(exhaustion[0].contributor, Contributor::Values);
    assert_eq!(
        exhaustion[0].state,
        GuaranteeState::Established(GuaranteeBasis::NoDecodedValues)
    );
    assert_eq!(
        exhaustion[1].contributor,
        Contributor::Wire {
            wire: "test.undeclared",
            direction: WireDirection::Encode
        }
    );
    assert_eq!(exhaustion[1].state, GuaranteeState::Unestablished);
    assert_eq!(
        exhaustion[2].state,
        GuaranteeState::Contradicted("exhaustion can end the process")
    );
    assert!(exhaustion
        .iter()
        .any(|state| state.contributor == Contributor::Provider { domain: None }));
    assert!(exhaustion.iter().any(|state| state.contributor
        == Contributor::Provider {
            domain: Some("test provider: aborting")
        }));
    let whole = report.route_guarantee(ValueGuarantee::RecoverableAllocation);
    assert_eq!(
        whole.state,
        GuaranteeState::Contradicted("exhaustion can end the process")
    );
    assert_eq!(runtime.guarantee_summary().unnamed_providers, 1);
    // Ordinary use requires nothing, so nothing was refused for these facts.
    assert!(!whole.required);
}

/// A binding's declared inline, non-waiting release is reported Declared, and
/// a declared deferred return is refused by name whatever the route requires:
/// after the binding prepared the route, with the wire retained and the setup
/// to be discarded (PAIR-05, `req~ssr-release-lease-drop~4`).
#[test]
fn binding_release_declarations_are_reported_and_a_deferred_return_is_refused() {
    static DECLARED: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = DECLARED.claim().require_fixture();
    let setup = TransportSetup::handoff_on(
        &memory,
        &CLOCK,
        DeclaringHandoff {
            resources: &INLINE_NEVER,
        },
    )
    .require_fixture();
    let _sub = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let report = runtime.routes().first().copied().require_fixture();
    assert_eq!(report.binding_resources, Some(&INLINE_NEVER));
    let binding = report
        .contributors(ValueGuarantee::NonWaitingRelease)
        .find(|state| state.contributor == Contributor::Binding)
        .require_fixture();
    assert_eq!(binding.state, GuaranteeState::Declared);
    assert_eq!(runtime.guarantee_summary().undeclared_bindings, 0);

    static DEFERRING: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = DEFERRING.claim().require_fixture();
    let setup = TransportSetup::handoff_on(
        &memory,
        &CLOCK,
        DeclaringHandoff {
            resources: &DEFERRED,
        },
    )
    .require_fixture();
    let refused = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(TestWire { fail_encode: false })
        .try_build()
        .err()
        .require_fixture();
    assert!(
        matches!(
            refused.error(),
            StartupError::BindingReleaseRefused {
                binding: "declaring-handoff",
                ..
            }
        ),
        "{:?}",
        refused.error()
    );
    let disposition = refused.disposition();
    assert_eq!(disposition.input, InputDisposition::Retained);
    assert!(disposition.binding_prepared && !disposition.values_destroyed);
    assert_eq!(disposition.setup, SetupUsability::MustDiscard);
    assert!(refused.into_builder().is_none());
    assert!(
        setup.enter_runtime().is_err(),
        "a prepared binding route has no rollback"
    );
}

/// PAIR-05: value-scope refusals come before the wire is taken, with the
/// declarations read and placed once; an inconsistent declaration stops there.
#[test]
fn value_scope_refusals_return_the_builder_and_keep_the_setup_usable() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    for (wire, expected) in [
        (
            OwningWire {
                declare: None,
                wrong_type: false,
            },
            GuaranteeState::Unestablished,
        ),
        (
            OwningWire {
                declare: Some(ReleaseWait::CannotWait),
                wrong_type: false,
            },
            GuaranteeState::Declared,
        ),
        (
            OwningWire {
                declare: Some(ReleaseWait::MayWait { dependency: "lock" }),
                wrong_type: false,
            },
            GuaranteeState::Contradicted("lock"),
        ),
    ] {
        let refused = Subscriber::<Owning>::on(&setup, TestUri(2).get_resource_uri(0x8001))
            .wire(wire)
            .require_value_guarantee(ValueGuarantee::NonWaitingRelease)
            .try_build()
            .err()
            .require_fixture();
        assert!(
            matches!(refused.error(), StartupError::ValueGuaranteeRefused { state, .. } if *state == expected),
            "{:?}",
            refused.error()
        );
        assert_eq!(
            refused.disposition(),
            crate::transport::SetupDisposition::RETURNED
        );
        assert!(refused.into_builder().is_some());
    }
    let invalid = Subscriber::<Owning>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(OwningWire {
            declare: Some(ReleaseWait::CannotWait),
            wrong_type: true,
        })
        .try_build()
        .err()
        .require_fixture();
    assert!(matches!(
        invalid.error(),
        StartupError::CleanupDeclarationInvalid { .. }
    ));
    assert!(invalid.into_builder().is_some());
    // An ordinary owning subscriber is admitted on the same setup, which still enters runtime.
    let _owning = Subscriber::<Owning>::on(&setup, TestUri(2).get_resource_uri(0x8002))
        .wire(OwningWire {
            declare: None,
            wrong_type: false,
        })
        .build()
        .require_fixture();
    assert!(setup.enter_runtime().is_ok());
}

/// One by-value build whose early refusal drops a wire that panics in its
/// destructor; the unwind is caught here.
fn unwinding_by_value_build(setup: &TransportSetup, resource: u16) {
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        Subscriber::<u32>::on(setup, TestUri(2).get_resource_uri(resource))
            .wire(DropProbeWire { panic: true })
            .require_value_guarantee(ValueGuarantee::NonWaitingAcquisition)
            .build()
    }));
    assert!(unwound.is_err(), "the wire destructor unwound out of build");
}

/// PAIR-05, R4-03: the by-value form records the wire as destroyed only after
/// its destructor returned. A destructor that panics is not a completed
/// destruction: that attempt completes nothing and publishes nothing, so
/// `last_refusal` keeps exactly the previous completed record, and never
/// describes the aborted attempt (source4 published `Returned` for it before
/// dropping the wire; this test asserted that false record until source5).
#[test]
fn a_by_value_refusal_records_destruction_only_after_the_destructor_completed() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    assert_eq!(setup.last_refusal(), None);

    // No earlier record: an aborted attempt leaves none.
    let drops = PROBE_DROPS.load(SeqCst);
    unwinding_by_value_build(&setup, 0x8003);
    assert_eq!(
        PROBE_DROPS.load(SeqCst),
        drops + 1,
        "the destructor ran once and unwound"
    );
    assert_eq!(
        setup.last_refusal(),
        None,
        "the aborted attempt published nothing"
    );

    // A completed by-value refusal.
    let drops = PROBE_DROPS.load(SeqCst);
    let refused = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(DropProbeWire { panic: false })
        .require_route_guarantee(ValueGuarantee::NoPanicDestruction)
        .build();
    assert!(refused.is_err());
    assert_eq!(
        PROBE_DROPS.load(SeqCst),
        drops + 1,
        "the wire was destroyed once"
    );
    let record = setup.last_refusal().require_fixture();
    assert_eq!(record.input, InputDisposition::Destroyed);
    assert!(!record.binding_prepared && !record.values_destroyed);
    assert_eq!(record.setup, SetupUsability::Usable);

    // The aborted attempt after it: the completed record stays, unchanged.
    unwinding_by_value_build(&setup, 0x8002);
    assert_eq!(
        setup.last_refusal(),
        Some(record),
        "the previous completed refusal is kept; the aborted attempt is not described"
    );

    // A completed `try_build` refusal, then another aborted attempt: still
    // exactly the completed one, with its builder returned and not destroyed.
    let returned = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8004))
        .wire(DropProbeWire { panic: false })
        .require_route_guarantee(ValueGuarantee::NonWaitingRelease)
        .try_build()
        .err()
        .require_fixture();
    let completed = returned.disposition();
    assert_eq!(completed, crate::transport::SetupDisposition::RETURNED);
    assert_eq!(setup.last_refusal(), Some(completed));
    unwinding_by_value_build(&setup, 0x8005);
    assert_eq!(setup.last_refusal(), Some(completed));
    drop(returned);
    assert!(setup.enter_runtime().is_ok(), "no attempt took anything");
}

/// A refusal after seeding destroys the seeded values once on its refusing
/// path and says so; the prepared binding makes the setup one to discard.
#[test]
fn a_late_refusal_after_seeding_reports_destroyed_values() {
    struct RefuseReceive;
    impl SetupCheck for RefuseReceive {
        fn route(
            &self,
            _: &TransportView<'_>,
            route: &crate::transport::RouteView,
        ) -> Result<(), StartupError> {
            if route.report.allocation.direction == WireDirection::Decode {
                Err(StartupError::InvalidConfig("late receive refusal"))
            } else {
                Ok(())
            }
        }
        fn transport(&self, _: &TransportView<'_>) -> Result<(), StartupError> {
            Ok(())
        }
    }
    static REFUSE: RefuseReceive = RefuseReceive;
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff)
        .require_fixture()
        .strict(&REFUSE);
    let drops = OWNING_DROPS.load(SeqCst);
    let refused = Subscriber::<Owning>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(OwningWire {
            declare: None,
            wrong_type: false,
        })
        .try_build()
        .err()
        .require_fixture();
    assert!(matches!(
        refused.error(),
        StartupError::InvalidConfig("late receive refusal")
    ));
    assert!(
        OWNING_DROPS.load(SeqCst) > drops,
        "the seeded values were destroyed"
    );
    let disposition = refused.disposition();
    assert_eq!(disposition.input, InputDisposition::Retained);
    assert!(disposition.binding_prepared && disposition.values_destroyed);
    assert_eq!(disposition.setup, SetupUsability::MustDiscard);
}

// ------------------------------------------- R4-03: attempt-local reentry

/// What a reentering callback does on the setup it shares with its outer build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reentry {
    /// Nothing.
    None,
    /// An inner role build refused early, before it takes or prepares anything.
    EarlyRefusal,
    /// An inner by-value build whose wire destructor unwinds (caught inside).
    Unwinding,
}

/// An inner attempt's own record (`None` where it aborted), and the setup's
/// `last_refusal` right after it.
type InnerRecord = (Option<SetupDisposition>, Option<SetupDisposition>);

std::thread_local! {
    /// The setup an outer build and its reentering callbacks share. Callbacks
    /// reach it through this thread-local, with shared borrows only.
    static REENTRY_SETUP: core::cell::RefCell<Option<TransportSetup>> =
        const { core::cell::RefCell::new(None) };
    /// What the binding's next route preparation does.
    static IN_BINDING: core::cell::Cell<Reentry> = const { core::cell::Cell::new(Reentry::None) };
    /// What the next `Reentrant` seed initialization does.
    static IN_SEEDING: core::cell::Cell<Reentry> = const { core::cell::Cell::new(Reentry::None) };
    /// What the next `Reentrant` destruction does.
    static IN_DESTRUCTOR: core::cell::Cell<Reentry> = const { core::cell::Cell::new(Reentry::None) };
    /// The last inner attempt's record.
    static INNER: core::cell::Cell<Option<InnerRecord>> = const { core::cell::Cell::new(None) };
    /// Carrier legs declared from inside a role attempt.
    static CARRIER_LEGS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// A wire whose destructor unwinds, for the reentry controls only: kept apart
/// from `DropProbeWire`, whose drops another test counts while it runs.
struct UnwindingWire {
    panic: bool,
}
impl Drop for UnwindingWire {
    fn drop(&mut self) {
        assert!(!self.panic, "intentional reentry wire destructor unwind");
    }
}
impl Wire<u32> for UnwindingWire {
    fn describe(&self) -> WireInfo {
        info(
            "test.unwinding",
            WireIdentity::new("test.unwinding", 19),
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
    }
    fn encode(&self, value: &u32, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, u32>) -> Ready<'s, u32> {
        slot.write(0)
    }
    fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut u32) -> Result<(), WireError> {
        *into = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
}

/// An inner by-value build whose early refusal drops an `UnwindingWire`; the
/// unwind is caught here.
fn unwinding_reentry_build(setup: &TransportSetup, resource: u16) {
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        Subscriber::<u32>::on(setup, TestUri(2).get_resource_uri(resource))
            .wire(UnwindingWire { panic: true })
            .require_value_guarantee(ValueGuarantee::NonWaitingAcquisition)
            .build()
    }));
    assert!(unwound.is_err(), "the wire destructor unwound out of build");
}

/// Runs `action` as an inner attempt on the shared setup, from inside an outer
/// attempt's callback, and records what it published.
fn reenter(action: Reentry) {
    if action == Reentry::None {
        return;
    }
    REENTRY_SETUP.with(|cell| {
        let guard = cell.borrow();
        let setup = guard.as_ref().require_fixture();
        let own = match action {
            Reentry::EarlyRefusal => Some(
                Subscriber::<u32>::on(setup, TestUri(2).get_resource_uri(0x8F01))
                    .wire(HeapFree)
                    .require_route_guarantee(ValueGuarantee::NoPanicDestruction)
                    .try_build()
                    .err()
                    .require_fixture()
                    .disposition(),
            ),
            Reentry::Unwinding => {
                unwinding_reentry_build(setup, 0x8F02);
                None
            }
            Reentry::None => None,
        };
        INNER.with(|inner| inner.set(Some((own, setup.last_refusal()))));
    });
}

/// A handoff binding whose route preparation first reenters setup (as
/// `IN_BINDING` says), then declares a deferred return, so the outer route is
/// refused after its binding preparation ran.
struct ReenteringHandoff;
impl BindingSetup for ReenteringHandoff {
    type Running = NullHandoff;
    fn name(&self) -> &'static str {
        "reentering-handoff"
    }
    fn capabilities(&self) -> Capabilities {
        DeclaringHandoff {
            resources: &DEFERRED,
        }
        .capabilities()
    }
    fn qos_support(&self, kind: RouteKind) -> QosSupport {
        DeclaringHandoff {
            resources: &DEFERRED,
        }
        .qos_support(kind)
    }
    fn prepare_route(&mut self, _: &RouteDeclaration<'_>) -> Result<PreparedRoute, BindingRefusal> {
        reenter(IN_BINDING.with(|cell| cell.replace(Reentry::None)));
        Ok(PreparedRoute::new(BindingRoute(0), RuntimeHeap::None).with_resources(&DEFERRED))
    }
    fn into_running(self, _: RuntimePort) -> Result<NullHandoff, BindingRefusal> {
        Ok(NullHandoff)
    }
}

/// A drop-bearing value whose first seed initialization or first destruction
/// reenters setup (as `IN_SEEDING` / `IN_DESTRUCTOR` say).
struct Reentrant(u32);
static REENTRANT_DROPS: AtomicUsize = AtomicUsize::new(0);
impl Drop for Reentrant {
    fn drop(&mut self) {
        REENTRANT_DROPS.fetch_add(1, SeqCst);
        reenter(IN_DESTRUCTOR.with(|cell| cell.replace(Reentry::None)));
    }
}
#[derive(Clone, Copy)]
struct ReentrantWire;
impl Wire<Reentrant> for ReentrantWire {
    fn describe(&self) -> WireInfo {
        info(
            "test.reentrant",
            WireIdentity::new("test.reentrant", 18),
            RuntimeHeap::Allocates("reentrant"),
            RuntimeHeap::Allocates("reentrant"),
        )
    }
    fn encode(&self, value: &Reentrant, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.0.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, Reentrant>) -> Ready<'s, Reentrant> {
        reenter(IN_SEEDING.with(|cell| cell.replace(Reentry::None)));
        slot.write(Reentrant(0))
    }
    fn decode(
        &self,
        _: PayloadEncoding,
        bytes: &[u8],
        into: &mut Reentrant,
    ) -> Result<(), WireError> {
        into.0 = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
}

/// Refuses every receive route at its final check, after its binding
/// preparation and seeding.
struct RefuseDecode;
impl SetupCheck for RefuseDecode {
    fn route(
        &self,
        _: &TransportView<'_>,
        route: &crate::transport::RouteView,
    ) -> Result<(), StartupError> {
        if route.report.allocation.direction == WireDirection::Decode {
            Err(StartupError::InvalidConfig("late receive refusal"))
        } else {
            Ok(())
        }
    }
    fn transport(&self, _: &TransportView<'_>) -> Result<(), StartupError> {
        Ok(())
    }
}
static REFUSE_DECODE: RefuseDecode = RefuseDecode;

/// A wire whose cleanup declaration — read while the role's decoded values are
/// decided, inside the role attempt and before anything is taken — declares
/// one carrier ingress leg and one carrier egress leg on the shared setup.
#[derive(Clone, Copy)]
struct CarrierDeclaringWire;
impl Wire<Owning> for CarrierDeclaringWire {
    fn describe(&self) -> WireInfo {
        info(
            "test.carrier-declaring",
            WireIdentity::new("test.carrier-declaring", 20),
            RuntimeHeap::Allocates("owning"),
            RuntimeHeap::Allocates("owning"),
        )
    }
    fn encode(&self, value: &Owning, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.0.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, Owning>) -> Ready<'s, Owning> {
        slot.write(Owning(0))
    }
    fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut Owning) -> Result<(), WireError> {
        into.0 = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
    fn cleanup_declaration(&self) -> Option<CleanupDeclaration> {
        REENTRY_SETUP.with(|cell| {
            let guard = cell.borrow();
            let setup = guard.as_ref().require_fixture();
            let topic = TestUri(1).get_resource_uri(0x8F10);
            let wires = [CarriedWire::of(&TestWire { fail_encode: false }.describe())];
            let route = CarrierRoute::new(&topic, &wires, 4);
            let ingress = setup.carrier_ingress(&route);
            assert!(ingress.is_ok(), "{:?}", ingress.err());
            let egress = setup.carrier_egress(&route);
            assert!(egress.is_ok(), "{:?}", egress.err());
            CARRIER_LEGS.with(|legs| legs.set(legs.get() + 2));
        });
        None
    }
}

/// R4-03: a role build started from the outer attempt's binding callback is an
/// attempt of its own. It publishes its own record when it completes, or
/// nothing when it unwinds, and the outer attempt's facts survive it: the
/// outer refusal still reports its binding preparation, and is the setup's
/// last refusal. (Source4's nested `begin_attempt` reset the outer
/// `binding_prepared`, which prepare_route sets before the binding callback.)
#[test]
fn a_nested_attempt_in_a_binding_callback_keeps_the_outer_attempts_facts() {
    static EARLY: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static UNWINDING: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    for (region, action) in [
        (&EARLY, Reentry::EarlyRefusal),
        (&UNWINDING, Reentry::Unwinding),
    ] {
        let memory = region.claim().require_fixture();
        let setup =
            TransportSetup::handoff_on(&memory, &CLOCK, ReenteringHandoff).require_fixture();
        REENTRY_SETUP.with(|cell| *cell.borrow_mut() = Some(setup));
        INNER.with(|inner| inner.set(None));
        IN_SEEDING.with(|cell| cell.set(Reentry::None));
        IN_DESTRUCTOR.with(|cell| cell.set(Reentry::None));
        IN_BINDING.with(|cell| cell.set(action));
        let (outer, last) = REENTRY_SETUP.with(|cell| {
            let guard = cell.borrow();
            let setup = guard.as_ref().require_fixture();
            let refused = Subscriber::<u32>::on(setup, TestUri(2).get_resource_uri(0x8001))
                .wire(TestWire { fail_encode: false })
                .try_build()
                .err()
                .require_fixture();
            assert!(
                matches!(
                    refused.error(),
                    StartupError::BindingReleaseRefused {
                        binding: "reentering-handoff",
                        ..
                    }
                ),
                "{action:?}: {:?}",
                refused.error()
            );
            let outer = refused.disposition();
            assert!(
                refused.into_builder().is_none(),
                "the wire was placed before preparation"
            );
            (outer, setup.last_refusal())
        });
        assert_eq!(
            IN_BINDING.with(core::cell::Cell::get),
            Reentry::None,
            "the callback reentered once"
        );
        let (inner_own, inner_last) = INNER.with(core::cell::Cell::get).require_fixture();
        match action {
            Reentry::EarlyRefusal => {
                let inner = inner_own.require_fixture();
                assert_eq!(inner.input, InputDisposition::Returned);
                assert!(
                    !inner.binding_prepared && !inner.values_destroyed,
                    "{inner:?}"
                );
                assert_eq!(
                    inner.setup,
                    SetupUsability::MustDiscard,
                    "it completed while the outer binding preparation was unfinished"
                );
                assert_eq!(inner_last, Some(inner), "published when it completed");
            }
            Reentry::Unwinding | Reentry::None => {
                assert_eq!(
                    inner_own, None,
                    "the aborted inner attempt completed nothing"
                );
                assert_eq!(
                    inner_last, None,
                    "and published nothing on this fresh setup"
                );
            }
        }
        assert_eq!(outer.input, InputDisposition::Retained, "{action:?}");
        assert!(
            outer.binding_prepared,
            "{action:?}: the outer attempt's preparation survived: {outer:?}"
        );
        assert!(!outer.values_destroyed, "{action:?}: {outer:?}");
        assert_eq!(outer.setup, SetupUsability::MustDiscard);
        assert_eq!(
            last,
            Some(outer),
            "{action:?}: the outer record is the last completed refusal"
        );
        let setup = REENTRY_SETUP
            .with(|cell| cell.borrow_mut().take())
            .require_fixture();
        assert!(
            setup.enter_runtime().is_err(),
            "a prepared binding route has no rollback"
        );
    }
}

/// R4-03: role builds started while the outer attempt seeds its decoded values,
/// or while it destroys them on its refusing path, are attempts of their own;
/// the outer refusal still reports both its binding preparation and its
/// destroyed seeds. (Source4 lost the outer `binding_prepared` in the seeding
/// phase and `values_destroyed` in the destruction phase.)
#[test]
fn nested_attempts_in_seeding_and_seed_destruction_keep_the_outer_facts() {
    static SEEDING: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static DESTRUCTION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    for (region, phase, name) in [
        (&SEEDING, &IN_SEEDING, "seeding"),
        (&DESTRUCTION, &IN_DESTRUCTOR, "destruction"),
    ] {
        let memory = region.claim().require_fixture();
        let setup = TransportSetup::handoff_on(&memory, &CLOCK, NullHandoff)
            .require_fixture()
            .strict(&REFUSE_DECODE);
        REENTRY_SETUP.with(|cell| *cell.borrow_mut() = Some(setup));
        INNER.with(|inner| inner.set(None));
        IN_BINDING.with(|cell| cell.set(Reentry::None));
        IN_SEEDING.with(|cell| cell.set(Reentry::None));
        IN_DESTRUCTOR.with(|cell| cell.set(Reentry::None));
        phase.with(|cell| cell.set(Reentry::EarlyRefusal));
        let drops = REENTRANT_DROPS.load(SeqCst);
        let (outer, last) = REENTRY_SETUP.with(|cell| {
            let guard = cell.borrow();
            let setup = guard.as_ref().require_fixture();
            let refused = Subscriber::<Reentrant>::on(setup, TestUri(2).get_resource_uri(0x8001))
                .wire(ReentrantWire)
                .try_build()
                .err()
                .require_fixture();
            assert!(
                matches!(
                    refused.error(),
                    StartupError::InvalidConfig("late receive refusal")
                ),
                "{name}: {:?}",
                refused.error()
            );
            (refused.disposition(), setup.last_refusal())
        });
        assert!(
            REENTRANT_DROPS.load(SeqCst) > drops,
            "{name}: the seeded values were destroyed"
        );
        assert_eq!(
            phase.with(core::cell::Cell::get),
            Reentry::None,
            "{name}: the callback reentered once"
        );
        let (inner_own, inner_last) = INNER.with(core::cell::Cell::get).require_fixture();
        let inner = inner_own.require_fixture();
        assert_eq!(inner.input, InputDisposition::Returned, "{name}");
        assert!(
            !inner.binding_prepared && !inner.values_destroyed,
            "{name}: {inner:?}"
        );
        assert_eq!(
            inner.setup,
            SetupUsability::MustDiscard,
            "{name}: the outer preparation was unfinished"
        );
        assert_eq!(
            inner_last,
            Some(inner),
            "{name}: published when it completed"
        );
        assert_eq!(outer.input, InputDisposition::Retained, "{name}");
        assert!(
            outer.binding_prepared,
            "{name}: the outer preparation survived: {outer:?}"
        );
        assert!(
            outer.values_destroyed,
            "{name}: the outer seed destruction survived: {outer:?}"
        );
        assert_eq!(outer.setup, SetupUsability::MustDiscard, "{name}");
        assert_eq!(
            last,
            Some(outer),
            "{name}: the outer record is the last completed refusal"
        );
        let setup = REENTRY_SETUP
            .with(|cell| cell.borrow_mut().take())
            .require_fixture();
        assert!(
            setup.enter_runtime().is_err(),
            "{name}: a prepared binding route has no rollback"
        );
    }
}

/// R4-03, both carrier forms: carrier legs declared from inside a role build's
/// callback are attempts of their own, so the role's refusal does not report
/// their binding preparations as its own. (Without the carrier scope the role
/// would report `binding_prepared`.)
#[test]
fn a_carrier_leg_declared_inside_a_role_attempt_is_an_attempt_of_its_own() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    REENTRY_SETUP.with(|cell| *cell.borrow_mut() = Some(setup));
    CARRIER_LEGS.with(|legs| legs.set(0));
    let disposition = REENTRY_SETUP.with(|cell| {
        let guard = cell.borrow();
        let setup = guard.as_ref().require_fixture();
        let refused = Subscriber::<Owning>::on(setup, TestUri(2).get_resource_uri(0x8001))
            .wire(CarrierDeclaringWire)
            .require_value_guarantee(ValueGuarantee::NonWaitingRelease)
            .try_build()
            .err()
            .require_fixture();
        assert!(
            matches!(refused.error(), StartupError::ValueGuaranteeRefused { .. }),
            "{:?}",
            refused.error()
        );
        let disposition = refused.disposition();
        assert_eq!(setup.last_refusal(), Some(disposition));
        assert!(
            refused.into_builder().is_some(),
            "refused before the wire was taken"
        );
        disposition
    });
    assert_eq!(
        CARRIER_LEGS.with(core::cell::Cell::get),
        2,
        "both legs were declared inside the role attempt"
    );
    assert_eq!(
        disposition,
        SetupDisposition::RETURNED,
        "the carrier legs' preparations belong to their own attempts, not the role's"
    );
    let setup = REENTRY_SETUP
        .with(|cell| cell.borrow_mut().take())
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    assert_eq!(
        runtime.routes().len(),
        2,
        "both carrier legs are installed; the role is not"
    );
}

/// R4-03: an ordinary retry is an attempt of its own: a successful retry
/// publishes nothing, and a later refusal carries none of its facts. Coverage:
/// source4 also started each attempt from clean cells.
#[test]
fn a_retry_after_a_refusal_is_an_attempt_of_its_own() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    let first = Subscriber::<Owning>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(OwningWire {
            declare: None,
            wrong_type: false,
        })
        .require_value_guarantee(ValueGuarantee::NonWaitingRelease)
        .try_build()
        .err()
        .require_fixture()
        .disposition();
    assert_eq!(first, SetupDisposition::RETURNED);
    // The same route without the requirement: prepared, seeded and committed.
    let _owning = Subscriber::<Owning>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(OwningWire {
            declare: None,
            wrong_type: false,
        })
        .build()
        .require_fixture();
    assert_eq!(
        setup.last_refusal(),
        Some(first),
        "a successful attempt publishes nothing"
    );
    let later = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8002))
        .wire(HeapFree)
        .require_route_guarantee(ValueGuarantee::NoPanicDestruction)
        .try_build()
        .err()
        .require_fixture()
        .disposition();
    assert_eq!(
        later,
        SetupDisposition::RETURNED,
        "none of the retry's preparation or seeds"
    );
    assert_eq!(setup.last_refusal(), Some(later));
    let runtime = setup.enter_runtime().require_fixture();
    assert_eq!(runtime.routes().len(), 1);
}

/// R4-03 across the four builder families (send, receive, RPC server, RPC
/// client): `try_build` publishes its refusal when it returns it, and the
/// by-value `build` publishes `Destroyed` once the wire it dropped is gone.
#[test]
fn every_role_family_publishes_its_refusal_when_the_attempt_completes() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    let guarantee = ValueGuarantee::NoPanicDestruction;
    let destroyed = SetupDisposition {
        input: InputDisposition::Destroyed,
        ..SetupDisposition::RETURNED
    };
    macro_rules! both_forms {
        ($builder:expr) => {{
            let returned = $builder.try_build().err().require_fixture().disposition();
            assert_eq!(returned, SetupDisposition::RETURNED);
            assert_eq!(
                setup.last_refusal(),
                Some(SetupDisposition::RETURNED),
                "try_build published"
            );
            assert!($builder.build().is_err());
            assert_eq!(
                setup.last_refusal(),
                Some(destroyed),
                "build published after the destructor"
            );
        }};
    }
    both_forms!(Publisher::<u32>::on(&setup, &TestUri(1), 0x8001_u16)
        .wire(HeapFree)
        .require_route_guarantee(guarantee));
    both_forms!(
        Notifier::<u32>::on(&setup, &TestUri(1), 0x8002_u16, TestUri(2).get_source_uri())
            .wire(HeapFree)
            .require_route_guarantee(guarantee)
    );
    both_forms!(
        Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
            .wire(HeapFree)
            .require_route_guarantee(guarantee)
    );
    both_forms!(
        NotificationListener::<u32>::on(&setup, TestUri(2).get_source_uri(), &TestUri(1))
            .wire(HeapFree)
            .require_route_guarantee(guarantee)
    );
    both_forms!(
        RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
            .wire(HeapFree)
            .require_route_guarantee(guarantee)
    );
    both_forms!(RpcServer::<u32, u32>::on(&setup, &TestUri(2), 1_u16)
        .wire(HeapFree)
        .require_route_guarantee(guarantee));
    assert!(setup.enter_runtime().is_ok(), "no attempt took anything");
}

// ------------------------------------------------- R4-04: provider chains

static CHAIN_Q_WAITS: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: Q waits on release", "test")
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::Never)
        .with_release(ReleaseWaiting::MayWait {
            dependency: "Q's release lock",
            finite_deadline: false,
        })
        .with_failure(Failure::Never);
static CHAIN_P: ResourcePolicy = ResourcePolicy::undeclared("test chain: P", "test")
    .with_exhaustion(Exhaustion::Refused)
    .with_acquisition(Waiting::Never)
    .with_release(ReleaseWaiting::Never)
    .with_failure(Failure::Never)
    .through(&CHAIN_Q_WAITS);
static CHAIN_W: ResourcePolicy = ResourcePolicy::undeclared("test chain: W decode", "test")
    .with_exhaustion(Exhaustion::Refused)
    .with_acquisition(Waiting::Never)
    .with_release(ReleaseWaiting::Never)
    .with_failure(Failure::Never)
    .through(&CHAIN_P);
static CHAIN_W2: ResourcePolicy = ResourcePolicy::undeclared("test chain: W2 decode", "test")
    .with_exhaustion(Exhaustion::Refused)
    .with_acquisition(Waiting::Never)
    .with_release(ReleaseWaiting::Never)
    .with_failure(Failure::Never)
    .through(&CHAIN_P);
static CHAIN_Q_UNKNOWN: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: Q unknown", "Q states nothing");
static CHAIN_P_UNKNOWN: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: P over unknown", "test")
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::Never)
        .with_release(ReleaseWaiting::Never)
        .with_failure(Failure::Never)
        .through(&CHAIN_Q_UNKNOWN);
static CHAIN_W_UNKNOWN: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: W over unknown", "test")
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::Never)
        .with_release(ReleaseWaiting::Never)
        .with_failure(Failure::Never)
        .through(&CHAIN_P_UNKNOWN);
static SHARED_A: ResourcePolicy = ResourcePolicy::undeclared("test chain: one domain", "test")
    .with_release(ReleaseWaiting::Never);
static SHARED_B: ResourcePolicy = ResourcePolicy::undeclared("test chain: one domain", "test")
    .with_release(ReleaseWaiting::MayWait {
        dependency: "B's release lock",
        finite_deadline: false,
    });
static W_SHARED_A: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: wire through A", "test").through(&SHARED_A);
static W_SHARED_B: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: wire through B", "test").through(&SHARED_B);
static HEAP_FREE_LINKING: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: heap-free wire", "test").through(&LOCKED_RELEASE);
static CYCLE_A: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: cycle A", "test").through(&CYCLE_B);
static CYCLE_B: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: cycle B", "test").through(&CYCLE_A);
static SELF_LINKED: ResourcePolicy =
    ResourcePolicy::undeclared("test chain: self", "test").through(&SELF_LINKED);

const ALLOC: RuntimeHeap = RuntimeHeap::Allocates("test chain decode allocates");
u32_wire!(
    ChainWaits,
    OTHER_DESCRIBES,
    "test.chain-waits",
    21,
    ALLOC,
    ALLOC,
    Some(&CHAIN_W)
);
u32_wire!(
    ChainWaitsAgain,
    OTHER_DESCRIBES,
    "test.chain-waits-again",
    22,
    ALLOC,
    ALLOC,
    Some(&CHAIN_W2)
);
u32_wire!(
    ChainUnknown,
    OTHER_DESCRIBES,
    "test.chain-unknown",
    23,
    ALLOC,
    ALLOC,
    Some(&CHAIN_W_UNKNOWN)
);
u32_wire!(
    SharedDomainA,
    OTHER_DESCRIBES,
    "test.shared-a",
    24,
    ALLOC,
    ALLOC,
    Some(&W_SHARED_A)
);
u32_wire!(
    SharedDomainB,
    OTHER_DESCRIBES,
    "test.shared-b",
    25,
    ALLOC,
    ALLOC,
    Some(&W_SHARED_B)
);
u32_wire!(
    HeapFreeLinked,
    OTHER_DESCRIBES,
    "test.heap-free-linked",
    26,
    RuntimeHeap::None,
    RuntimeHeap::None,
    Some(&HEAP_FREE_LINKING)
);
u32_wire!(
    Cyclic,
    OTHER_DESCRIBES,
    "test.cyclic",
    27,
    ALLOC,
    ALLOC,
    Some(&CYCLE_A)
);
u32_wire!(
    SelfLinked,
    OTHER_DESCRIBES,
    "test.self-linked",
    28,
    ALLOC,
    ALLOC,
    Some(&SELF_LINKED)
);

/// R4-04 (PAIR-03): every provider a route's wires and binding reach through
/// provider links is reported, to the end of each chain, once per provider
/// policy: a two-link contradiction and a two-link unknown are kept; two wires
/// reaching one static report it once; distinct statics that share a domain
/// stay two; a heap-free wire's linked provider is kept; cycles end where they
/// repeat. (Source4 read one link: route 1 showed only P, route 3 dropped the
/// heap-free wire's provider and cycle A, and only route 2 was contradicted.)
#[test]
fn provider_chains_are_reported_to_their_end_once_per_provider() {
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let setup = setup_in(&REGION);
    let _first = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(ChainWaits)
        .also_wire(ChainWaitsAgain)
        .build()
        .require_fixture();
    let _second = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8002))
        .wire(ChainUnknown)
        .also_wire(SharedDomainA)
        .also_wire(SharedDomainB)
        .build()
        .require_fixture();
    let _third = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8003))
        .wire(HeapFreeLinked)
        .also_wire(Cyclic)
        .also_wire(SelfLinked)
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let routes = runtime.routes();
    assert_eq!(routes.len(), 3);
    // Picked by wire contributor: no assumption about route order.
    let route_of = |wire: &'static str| {
        routes
            .iter()
            .find(|report| {
                report
                    .contributors(ValueGuarantee::NonWaitingRelease)
                    .any(|state| {
                        state.contributor
                            == Contributor::Wire {
                                wire,
                                direction: WireDirection::Decode,
                            }
                    })
            })
            .require_fixture()
    };
    let providers = |report: &RouteReport| {
        report
            .contributors(ValueGuarantee::NonWaitingRelease)
            .filter_map(|state| {
                if let Contributor::Provider { domain } = state.contributor {
                    Some((domain, state.state, state.missing))
                } else {
                    None
                }
            })
            .collect::<std::vec::Vec<_>>()
    };
    let first = route_of("test.chain-waits");
    assert_eq!(
        providers(first),
        std::vec![
            (Some("test chain: P"), GuaranteeState::Declared, None),
            (
                Some("test chain: Q waits on release"),
                GuaranteeState::Contradicted("Q's release lock"),
                None
            ),
        ]
    );
    let whole = first.route_guarantee(ValueGuarantee::NonWaitingRelease);
    assert_eq!(
        whole.state,
        GuaranteeState::Contradicted("Q's release lock")
    );
    assert_eq!(
        whole.blocking.map(|state| state.contributor),
        Some(Contributor::Provider {
            domain: Some("test chain: Q waits on release")
        })
    );

    let second = route_of("test.chain-unknown");
    assert_eq!(
        providers(second),
        std::vec![
            (
                Some("test chain: P over unknown"),
                GuaranteeState::Declared,
                None
            ),
            (
                Some("test chain: Q unknown"),
                GuaranteeState::Unestablished,
                Some("Q states nothing")
            ),
            (
                Some("test chain: one domain"),
                GuaranteeState::Declared,
                None
            ),
            (
                Some("test chain: one domain"),
                GuaranteeState::Contradicted("B's release lock"),
                None
            ),
        ]
    );
    let unknown = second
        .contributors(ValueGuarantee::NonWaitingRelease)
        .find(|state| {
            state.contributor
                == Contributor::Provider {
                    domain: Some("test chain: Q unknown"),
                }
        })
        .require_fixture();
    assert_eq!(
        unknown.missing,
        Some("Q states nothing"),
        "the unknown two links away names what is missing"
    );

    let third = route_of("test.heap-free-linked");
    assert_eq!(
        providers(third),
        std::vec![
            (
                Some("test provider: locked release"),
                GuaranteeState::Contradicted("the provider's release lock"),
                None
            ),
            (
                Some("test chain: cycle B"),
                GuaranteeState::Unestablished,
                Some("test")
            ),
            (
                Some("test chain: cycle A"),
                GuaranteeState::Unestablished,
                Some("test")
            ),
            (
                Some("test chain: self"),
                GuaranteeState::Unestablished,
                Some("test")
            ),
        ]
    );
    // Every traversal ends, for every guarantee: bounded here rather than
    // trusted, so a regression fails instead of hanging the harness.
    for report in routes {
        for guarantee in ALL {
            assert!(
                report.contributors(guarantee).take(64).count() < 64,
                "{guarantee:?}"
            );
        }
    }
    let summary = runtime.guarantee_summary();
    let release = summary
        .counts
        .iter()
        .find(|count| count.guarantee == ValueGuarantee::NonWaitingRelease)
        .copied()
        .require_fixture();
    assert_eq!(
        release.route_contradicted, 3,
        "each route's chain reaches a waiting release"
    );
    assert_eq!(summary.unnamed_providers, 0);
}

// ------------------------------------------- R4-02: mixed routes are native

/// A serialized wire that claims a native type token: a route that admits it
/// carries native payloads as a mixed route, though nothing is in place.
#[derive(Clone, Copy)]
struct TokenClaiming;
impl Wire<u32> for TokenClaiming {
    fn describe(&self) -> WireInfo {
        let identity = WirePayloadIdentity {
            encoding: ENCODING,
            native_type_token: Some(crate::frame::native::NativeTypeToken::from_u32(0x5AFE)),
        };
        WireInfo::new(
            "test.token-claiming",
            WireIdentity::new("test.token-claiming", 29),
            FAMILY_ID,
            identity,
            RuntimeHeap::None,
            RuntimeHeap::None,
        )
        .max_encoded_len(4)
        .exact()
    }
    fn encode(&self, value: &u32, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
        out.put(&value.to_le_bytes())
    }
    fn init_slot<'s>(&self, slot: StartupSlot<'s, u32>) -> Ready<'s, u32> {
        slot.write(0)
    }
    fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut u32) -> Result<(), WireError> {
        *into = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
        Ok(())
    }
}

/// A handoff binding that declares `resources` for its receive routes only.
struct ReceiveDeclaring {
    resources: &'static BindingResources,
}
impl BindingSetup for ReceiveDeclaring {
    type Running = NullHandoff;
    fn name(&self) -> &'static str {
        "receive-declaring-handoff"
    }
    fn capabilities(&self) -> Capabilities {
        DeclaringHandoff {
            resources: self.resources,
        }
        .capabilities()
    }
    fn qos_support(&self, kind: RouteKind) -> QosSupport {
        DeclaringHandoff {
            resources: self.resources,
        }
        .qos_support(kind)
    }
    fn prepare_route(
        &mut self,
        route: &RouteDeclaration<'_>,
    ) -> Result<PreparedRoute, BindingRefusal> {
        let prepared = PreparedRoute::new(BindingRoute(0), RuntimeHeap::None);
        Ok(
            if route.direction == crate::transport::RouteDirection::Receive {
                prepared.with_resources(self.resources)
            } else {
                prepared
            },
        )
    }
    fn into_running(self, _: RuntimePort) -> Result<NullHandoff, BindingRefusal> {
        Ok(NullHandoff)
    }
}

static RELEASE_WAITS: BindingResources = BindingResources::new(FrameRelease::Inline {
    wait: PolicyFact::Stated(Waiting::MayWait("the binding's release lock")),
    failure: PolicyFact::Stated(Failure::Never),
});
static RELEASE_MAY_PANIC: BindingResources = BindingResources::new(FrameRelease::Inline {
    wait: PolicyFact::Stated(Waiting::Never),
    failure: PolicyFact::Stated(Failure::MayPanic),
});

/// R4-02: a route that carries native payloads as a mixed route (here a
/// serialized wire claiming a native type token) is a native response route
/// for the transport-wide pump and a native route for deferred-wake delivery,
/// so the native release rule binds it as well: a binding release stated to
/// wait, or to panic, is refused for it by name once the binding prepared it,
/// as for an in-place route. The same declaration on an ordinary serialized
/// response route is admitted and reported Contradicted. (Earlier revisions
/// refused it on in-place routes only.)
#[test]
fn a_mixed_route_is_bound_by_the_native_release_rule() {
    fn refusal_reason(error: &StartupError) -> Option<&'static str> {
        if let StartupError::BindingReleaseRefused {
            binding: "receive-declaring-handoff",
            route,
            reason,
        } = error
        {
            assert_eq!(
                route.direction,
                crate::transport::RouteDirection::Receive,
                "{error:?}"
            );
            Some(*reason)
        } else {
            None
        }
    }
    static WAITING_CLIENT: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static PANICKING_CLIENT: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static WAITING_SUBSCRIBER: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    static SERIALIZED_CLIENT: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    // The mixed RPC client's response route: the route the pump serves.
    for (region, resources, word) in [
        (&WAITING_CLIENT, &RELEASE_WAITS, "wait"),
        (&PANICKING_CLIENT, &RELEASE_MAY_PANIC, "panic"),
    ] {
        let memory = region.claim().require_fixture();
        let setup = TransportSetup::handoff_on(&memory, &CLOCK, ReceiveDeclaring { resources })
            .require_fixture();
        let refused =
            RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
                .wire(TokenClaiming)
                .try_build()
                .err()
                .require_fixture();
        let reason = refusal_reason(refused.error()).require_fixture();
        assert!(
            reason.contains("mixed") && reason.contains(word),
            "{reason}"
        );
        let disposition = refused.disposition();
        assert!(disposition.binding_prepared, "{disposition:?}");
        assert_eq!(disposition.setup, SetupUsability::MustDiscard);
        assert!(
            setup.enter_runtime().is_err(),
            "a prepared binding route has no rollback"
        );
    }
    // A mixed receive route of another role, refused alike.
    let memory = WAITING_SUBSCRIBER.claim().require_fixture();
    let setup = TransportSetup::handoff_on(
        &memory,
        &CLOCK,
        ReceiveDeclaring {
            resources: &RELEASE_WAITS,
        },
    )
    .require_fixture();
    let refused = Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
        .wire(TokenClaiming)
        .try_build()
        .err()
        .require_fixture();
    let reason = refusal_reason(refused.error()).require_fixture();
    assert!(
        reason.contains("mixed") && reason.contains("wait"),
        "{reason}"
    );
    // The same declaration on an ordinary serialized response route is
    // admitted, and the report shows the binding contradicting the release.
    let memory = SERIALIZED_CLIENT.claim().require_fixture();
    let setup = TransportSetup::handoff_on(
        &memory,
        &CLOCK,
        ReceiveDeclaring {
            resources: &RELEASE_WAITS,
        },
    )
    .require_fixture();
    let _client = RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
        .wire(HeapFree)
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let response = runtime
        .routes()
        .iter()
        .find(|report| report.binding_resources.is_some())
        .require_fixture();
    assert!(!response.native_payload);
    let release = response.route_guarantee(ValueGuarantee::NonWaitingRelease);
    assert_eq!(
        release.state,
        GuaranteeState::Contradicted("the binding's release lock")
    );
    assert_eq!(
        release.blocking.map(|state| state.contributor),
        Some(Contributor::Binding)
    );
}

// -------------------------------------------------- hooks and expiry

/// A clock the test steps.
struct SteppingClock(AtomicU64);
impl Platform for SteppingClock {
    fn now(&self) -> Monotonic {
        Monotonic(self.0.load(SeqCst))
    }
    fn unix_time_ms(&self) -> Option<u64> {
        Some(crate::transport::tests::WALL_MS)
    }
    fn wait(&self, _: &core::sync::atomic::AtomicU32, _: u32, _: Option<Monotonic>) -> WaitResult {
        WaitResult::TimedOut
    }
    fn wake_one(&self, _: &core::sync::atomic::AtomicU32) {}
    fn wake_all(&self, _: &core::sync::atomic::AtomicU32) {}
}
// The module is test-only; the attribute also marks this impl as test code
// for tools/ci/check_unsafe_inventory.py.
#[cfg(test)]
impl PlatformInit for SteppingClock {
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        out.fill(0x3C);
        Ok(())
    }
    unsafe fn prefault(&self, _: *mut u8, _: usize) -> Result<(), PlatformError> {
        Ok(())
    }
    fn runtime(&'static self) -> &'static dyn Platform {
        self
    }
}

static HOOK_RAN: AtomicUsize = AtomicUsize::new(0);
static SECOND_CLEARED: AtomicUsize = AtomicUsize::new(0);
std::thread_local! {
    static SECOND_CALL: core::cell::RefCell<Option<crate::transport::rpc::Call<u32>>> =
        const { core::cell::RefCell::new(None) };
}
/// The first call's hook: on its wake, it ends the second, distinct owned call.
fn ending_hook(_: &crate::transport::RouteWake, event: crate::transport::wake::WakeEvent) {
    if event == crate::transport::wake::WakeEvent::Wake {
        HOOK_RAN.fetch_add(1, SeqCst);
        SECOND_CALL.with(|second| drop(second.borrow_mut().take()));
    }
}
/// The second call's hook only observes that its owner was finished.
fn observing_hook(_: &crate::transport::RouteWake, event: crate::transport::wake::WakeEvent) {
    if event == crate::transport::wake::WakeEvent::Clear {
        SECOND_CLEARED.fetch_add(1, SeqCst);
    }
}

/// R2-05/CALLBACK-002 through the real RPC client route, call table and
/// service pass: an expired call's hook, which ends a distinct owned call, does
/// not run inside the pass. The pass marks the call timed out and records the
/// request; the delivery entry then runs the hook once, which ends the second
/// call there. The terminal outcome was decided before any hook ran.
#[test]
fn an_expiry_hook_that_ends_another_call_runs_only_in_delivery() {
    static STEPPING: SteppingClock = SteppingClock(AtomicU64::new(1_000_000_000));
    static REGION: StartupRegion<{ 1 << 18 }> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let setup = TransportSetup::handoff_on(&memory, &STEPPING, NullHandoff).require_fixture();
    let client = RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
        .wire(TestWire { fail_encode: false })
        .max_in_flight(2)
        .ttl(core::time::Duration::from_millis(10))
        .build()
        .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let client = client.activate(&runtime).require_fixture();
    let mut first = client.invoke(&1).require_fixture();
    let second = client.invoke(&2).require_fixture();
    first.__wake().require_fixture().install_hook(ending_hook);
    second
        .__wake()
        .require_fixture()
        .install_hook(observing_hook);
    SECOND_CALL.with(|slot| *slot.borrow_mut() = Some(second));
    HOOK_RAN.store(0, SeqCst);
    SECOND_CLEARED.store(0, SeqCst);
    STEPPING.0.fetch_add(1_000_000_000, SeqCst);

    // The pass itself: both calls expire, no hook runs, nothing is ended.
    let pass = crate::transport::deadline_service::service_pass(runtime.core, Some(0));
    assert!(pass.completed_items >= 2);
    assert_eq!(HOOK_RAN.load(SeqCst), 0, "no hook inside the service pass");
    assert_eq!(
        SECOND_CLEARED.load(SeqCst),
        0,
        "the second call was not ended inside the pass"
    );
    assert!(SECOND_CALL.with(|slot| slot.borrow().is_some()));

    // Delivery runs each recorded request once: the first call's hook ends the second call.
    let delivered = runtime.deliver_deferred_wakes();
    assert!(delivered >= 1);
    assert_eq!(HOOK_RAN.load(SeqCst), 1);
    assert_eq!(
        SECOND_CLEARED.load(SeqCst),
        1,
        "the second call ended in delivery"
    );
    assert!(SECOND_CALL.with(|slot| slot.borrow().is_none()));
    assert_eq!(runtime.deliver_deferred_wakes(), 0);
    // The outcome recorded before any hook stands.
    assert!(matches!(
        first.try_response(),
        Err(crate::transport::CallError::TimedOut)
    ));

    // The public manual service delivers what its own pass recorded.
    let third = client.invoke(&3).require_fixture();
    third.__wake().require_fixture().install_hook(ending_hook);
    STEPPING.0.fetch_add(1_000_000_000, SeqCst);
    let _ = runtime.service();
    assert_eq!(HOOK_RAN.load(SeqCst), 2, "service delivered after its pass");
    drop(third);
    drop(first);
}

/// PAIR-06: the SDK's own setup provider states its facts; a source that
/// declares none reports every fact unknown.
#[test]
fn setup_memory_reports_its_provider_policy() {
    static REGION: StartupRegion<4096> = StartupRegion::new();
    let memory = REGION.claim().require_fixture();
    let policy = memory.resource_policy();
    assert!(core::ptr::eq(policy, &crate::memory::FIXED_MEMORY_POLICY));
    assert_eq!(
        policy.state(ValueGuarantee::NonWaitingAcquisition),
        GuaranteeState::Declared
    );
    assert_eq!(
        policy.state(ValueGuarantee::RecoverableAllocation),
        GuaranteeState::Declared
    );

    struct Silent;
    impl crate::memory::RegionSource for Silent {
        fn region(&'static self, _: usize) -> Option<&'static mut [core::mem::MaybeUninit<u8>]> {
            static BACKING: StartupRegion<4096> = StartupRegion::new();
            BACKING.claim().ok()?.bytes(2048).ok()
        }
    }
    static SILENT: Silent = Silent;
    let sourced = crate::memory::StartupMemory::from_source(&SILENT, 512).require_fixture();
    let unknown = sourced.resource_policy();
    for guarantee in ALL {
        assert_eq!(
            unknown.state(guarantee),
            GuaranteeState::Unestablished,
            "{guarantee:?}"
        );
    }
    // A cyclic provider chain is harmless: equality compares the linked
    // provider by address and `Debug` prints only its domain, so neither
    // recurses; route reports follow a chain and stop at its first repeated
    // provider (R4-04, `provider_chains_are_reported_to_their_end_once_per_provider`).
    static CYCLIC: ResourcePolicy = ResourcePolicy::undeclared("cyclic", "test").through(&CYCLIC);
    assert_eq!(CYCLIC, CYCLIC);
    let _ = std::format!("{CYCLIC:?}");
}
