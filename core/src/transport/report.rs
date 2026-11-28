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

//! Route reports and counters: what each route got, and what it has carried.

use crate::platform::atomic::{AtomicU32, Ordering};

use super::envelope::Envelope;
use super::error::RouteName;
use super::qos::Qos;
use super::resource::{
    BindingResources, Failure, FrameRelease, PolicyFact, ResourcePolicy, Waiting,
};
use crate::wire::RuntimeHeap;

/// How a send route hands frames to its transport, reported at startup (R16).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendMode {
    /// The payload is written once into a loan the transport lent.
    Lend,
    /// A value is written once into a startup slot and copied at handoff.
    SlotCopy,
    /// Already-encoded bytes go straight to the transport; no slot holds the payload.
    Direct,
}

/// Identifies one route for [`counters`](super::TransportRuntime::counters).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct RouteId(pub(crate) u32);

/// One route's outcome, reported by `TransportRuntime::routes`.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct RouteReport {
    /// Separate detection/quantization and qualified reporting bound. Missing
    /// evidence is explicit; a requested number cannot validate J.
    pub deadline_timing: super::deadline_timing::DeadlineTimingReport,
    /// Configured hottest-slot warning margin. Target timing still requires qualification.
    pub lifetime_policy: super::LifetimePolicy,
    /// The route.
    pub route: &'static RouteName,
    /// The route's id, for reading its counters.
    pub id: RouteId,
    /// How it sends, for send routes.
    pub send_mode: Option<SendMode>,
    /// Reserved startup slots.
    pub slots: usize,
    /// Bytes reserved per slot.
    pub slot_len: usize,
    /// The envelope.
    pub envelope: Envelope,
    /// The QoS this route was admitted with.
    pub qos: Qos,
    /// What the route's binding declares for the heap in runtime mode, for its
    /// own work and its middleware's (`PreparedRoute::heap`): `None`,
    /// `Allocates` (permitted only on a serialized route) or `Middleware` with a
    /// named waiver. It does not cover the wires or the decoded values; see
    /// [`Self::allocation`].
    pub heap: RuntimeHeap,
    /// Whether any admitted payload is native, including a native member of a
    /// mixed carrier route. This classifies heap policy independently of the
    /// physical loan mode; forwarding native bytes does not serialize them.
    pub native_payload: bool,
    /// Binding deviations that apply to this route.
    pub deviations: &'static [&'static super::Deviation],
    /// What each of the route's wires declares for the direction the route
    /// uses, how the route owns the decoded values it ends, which value
    /// guarantees it requested and what is established about them. With
    /// `heap` (the binding's class) and `native_payload` (whether the native
    /// rule binds the route), this is the route's composed heap report
    /// (`req~ssr-heap-declared~2`). Declarations are reported as declared,
    /// never as established.
    pub allocation: RouteAllocation,
    /// The binding's own declaration for this route: how it releases the
    /// route's frames and loans, and the policy of its own allocation. `None`
    /// means the binding declared neither, so both are unknown. A declaration,
    /// never evidence.
    pub binding_resources: Option<&'static BindingResources>,
}

/// The direction in which a route uses its wires. Stated by the route itself,
/// never inferred from an empty wire list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum WireDirection {
    /// The route encodes values: a send route.
    Encode,
    /// The route decodes values: a receive, RPC request or RPC response route.
    Decode,
    /// The route forwards frames without encoding or decoding a value: both
    /// directions of a carrier.
    Forward,
}

/// One wire's declarations in the direction a route uses it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct WireHeap {
    /// The wire's declared heap class in that direction. A decode class covers
    /// the full decoded-value lifecycle: initialization, replacement and
    /// destruction. A declaration, not evidence.
    pub heap: RuntimeHeap,
    /// The wire's name.
    pub wire: &'static str,
    /// This wire's own cleanup declaration for the route's decoded type, if it
    /// supplied one. Consulted only for a decoded type with drop glue; `None`
    /// means none was supplied or none was needed, never "cannot panic".
    pub declaration: Option<&'static crate::wire::CleanupDeclaration>,
    /// The resource and failure policy the wire declares for its operations
    /// in this direction ([`Wire::resource_policy`](crate::wire::Wire::resource_policy)),
    /// read once at setup. `None`: it declared none, so every fact is unknown.
    pub policy: Option<&'static ResourcePolicy>,
}

impl WireHeap {
    pub(crate) const fn new(heap: RuntimeHeap, wire: &'static str) -> Self {
        Self {
            heap,
            wire,
            declaration: None,
            policy: None,
        }
    }

    pub(crate) const fn declared(
        heap: RuntimeHeap,
        wire: &'static str,
        declaration: Option<&'static crate::wire::CleanupDeclaration>,
    ) -> Self {
        Self {
            heap,
            wire,
            declaration,
            policy: None,
        }
    }

    /// This entry with the wire's declared policy for its direction.
    pub(crate) const fn with_policy(mut self, policy: Option<&'static ResourcePolicy>) -> Self {
        self.policy = policy;
        self
    }

    /// This wire's own contribution to the route's decoded-value scope
    /// ([`RouteAllocation::guarantee`]): the type facts, then its own cleanup
    /// declaration. The value-scope state folds these over every wire.
    fn value_state(&self, values: DecodedValues, guarantee: ValueGuarantee) -> GuaranteeState {
        match values {
            DecodedValues::NotOwned => {
                return GuaranteeState::Established(GuaranteeBasis::NoDecodedValues)
            }
            DecodedValues::WithoutDropGlue => {
                if matches!(
                    guarantee,
                    ValueGuarantee::NoPanicDestruction | ValueGuarantee::NonWaitingRelease
                ) {
                    return GuaranteeState::Established(GuaranteeBasis::NoDropGlue);
                }
            }
            DecodedValues::WithDropGlue => {}
        }
        match guarantee {
            ValueGuarantee::NoPanicDestruction | ValueGuarantee::NonWaitingRelease => {
                match self.declaration {
                    None => GuaranteeState::Unestablished,
                    Some(declaration) => match (guarantee, declaration.release) {
                        (
                            ValueGuarantee::NonWaitingRelease,
                            crate::wire::ReleaseWait::MayWait { dependency },
                        ) => GuaranteeState::Contradicted(dependency),
                        _ => GuaranteeState::Declared,
                    },
                }
            }
            // R2-01: no wire declaration states non-waiting acquisition.
            ValueGuarantee::NonWaitingAcquisition => GuaranteeState::Unestablished,
            ValueGuarantee::RecoverableAllocation => {
                if matches!(self.heap, RuntimeHeap::None) {
                    GuaranteeState::Declared
                } else {
                    GuaranteeState::Unestablished
                }
            }
        }
    }

    /// This wire's own operations in `direction` (encoding, or initializing,
    /// decoding and replacing), and what they allocate and release, for
    /// `guarantee`, with what is missing where it is unknown. Decoded-value
    /// destruction is the values contributor's, not this.
    ///
    /// A heap-free class leaves nothing to release or exhaust, so it declares
    /// the release, panic-free and exhaustion guarantees vacuously. It states
    /// nothing about waiting to acquire (R2-01): a heap-free operation can still
    /// wait on a lock it holds. A stated policy can only lower these.
    fn own_state(&self, guarantee: ValueGuarantee) -> (GuaranteeState, Option<&'static str>) {
        if let RuntimeHeap::Middleware(_) = self.heap {
            return (
                GuaranteeState::Unestablished,
                Some("a wire may not declare a middleware heap class"),
            );
        }
        class_state(
            self.heap,
            self.policy,
            guarantee,
            "the allocating wire declares no resource policy",
        )
    }
}

/// Rank for composition: higher is worse. Established < Declared <
/// Unestablished < Contradicted.
const fn rank(state: GuaranteeState) -> u8 {
    match state {
        GuaranteeState::Established(_) => 0,
        GuaranteeState::Declared => 1,
        GuaranteeState::Unestablished => 2,
        GuaranteeState::Contradicted(_) => 3,
    }
}

/// The worse of two contributor states; the first on a tie.
fn worse(
    left: (GuaranteeState, Option<&'static str>),
    right: (GuaranteeState, Option<&'static str>),
) -> (GuaranteeState, Option<&'static str>) {
    if rank(right.0) > rank(left.0) {
        right
    } else {
        left
    }
}

/// How a route owns the decoded values it ends (`req~ssr-heap-slot-types~2`).
///
/// Every owned value is destroyed exactly once, by the transition that ends
/// it, under the SDK's slot protocol. This classifies the type; it does not
/// say what its destructor does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DecodedValues {
    /// The route owns no decoded value: it encodes, forwards or borrows native storage.
    NotOwned,
    /// The decoded type has no drop glue: ending a value runs no code (std
    /// `mem::needs_drop` returned false).
    WithoutDropGlue,
    /// The decoded type has drop glue. Its destructor is caller code: it may
    /// free heap, wait or panic as its own implementation does. Drop glue alone
    /// shows none of these, and the SDK establishes none of them for it.
    WithDropGlue,
}

/// A guarantee a route can require about the decoded values it owns, beyond
/// ordinary ownership. Requested with `.require_value_guarantee(..)` on a
/// receiving role; admitted only when [`GuaranteeState::Established`], and
/// refused by name otherwise. A QM or ASIL label, a strict policy state or a
/// declaration never establishes one.
///
/// Scope: the route's decoded values only — their initialization,
/// replacement, destruction and the release of what they own. These
/// guarantees say nothing about the binding's frames, a send route's encoding
/// or the SDK's own slot return, which keep their own contracts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ValueGuarantee {
    /// Destroying each decoded value, and releasing what it owns, cannot panic
    /// or abort, through everything that destruction reaches.
    NoPanicDestruction,
    /// Destroying each decoded value, and releasing what it owns, never waits:
    /// no lock or other blocking step that can wait behind other work. A waiting
    /// release would need an isolated release service, which this revision does
    /// not have.
    NonWaitingRelease,
    /// Initializing or decoding a value never waits for an allocation lock or
    /// other dependency. Nothing in this revision declares or establishes it
    /// for a route that decodes values: a wire's heap class states heap effects
    /// only, and a heap-free decoder may still wait on a lock, atomic or other
    /// dependency it already holds a reference to. Such a route reports it
    /// [`GuaranteeState::Unestablished`] and refuses a request for it. Only a
    /// route that owns no decoded value establishes it, vacuously.
    NonWaitingAcquisition,
    /// An allocation failure anywhere in the decoded-value lifecycle is
    /// reported as an error and never aborts. A route whose every wire declares
    /// a heap-free decoded-value lifecycle ([`RuntimeHeap::None`]) reports it
    /// [`GuaranteeState::Declared`]: by that declaration there is no allocation
    /// to fail. That is a declaration about the wires, not about any provider,
    /// and does not satisfy a request.
    RecoverableAllocation,
}

impl ValueGuarantee {
    const fn bit(self) -> u8 {
        match self {
            Self::NoPanicDestruction => 1,
            Self::NonWaitingRelease => 2,
            Self::RecoverableAllocation => 4,
            Self::NonWaitingAcquisition => 8,
        }
    }
}

impl core::fmt::Display for ValueGuarantee {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NoPanicDestruction => "no-panic destruction",
            Self::NonWaitingRelease => "non-waiting release",
            Self::NonWaitingAcquisition => "non-waiting acquisition",
            Self::RecoverableAllocation => "recoverable allocation failure",
        })
    }
}

/// The value guarantees a route requested. Empty by default: ordinary use.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ValueGuarantees(u8);

impl ValueGuarantees {
    /// No guarantee beyond ordinary ownership.
    pub const NONE: Self = Self(0);

    /// Every guarantee in this set, in a fixed order.
    pub fn iter(self) -> impl Iterator<Item = ValueGuarantee> {
        ALL_VALUE_GUARANTEES
            .into_iter()
            .filter(move |guarantee| self.contains(*guarantee))
    }

    /// This set with `guarantee` added.
    #[must_use]
    pub const fn with(self, guarantee: ValueGuarantee) -> Self {
        Self(self.0 | guarantee.bit())
    }

    /// Whether `guarantee` is in this set.
    #[must_use]
    pub const fn contains(self, guarantee: ValueGuarantee) -> bool {
        self.0 & guarantee.bit() != 0
    }

    /// Whether the set is empty.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Every [`ValueGuarantee`], in a fixed order.
pub(crate) const ALL_VALUE_GUARANTEES: [ValueGuarantee; 4] = [
    ValueGuarantee::NoPanicDestruction,
    ValueGuarantee::NonWaitingRelease,
    ValueGuarantee::NonWaitingAcquisition,
    ValueGuarantee::RecoverableAllocation,
];

/// What is known about one [`ValueGuarantee`] for a route's composition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GuaranteeState {
    /// The SDK establishes it from the named checked fact.
    Established(GuaranteeBasis),
    /// Every wire's declarations state it and none contradicts it. Declarations
    /// are safe values from caller code and nothing checks them, so this is not
    /// established and does not satisfy a request.
    ///
    /// Which declaration states which guarantee: a
    /// [`CleanupDeclaration`](crate::wire::CleanupDeclaration) from every wire
    /// states [`ValueGuarantee::NoPanicDestruction`], and, when none declares
    /// a waiting release, [`ValueGuarantee::NonWaitingRelease`]; a heap-free
    /// decode class ([`RuntimeHeap::None`]) on every wire states
    /// [`ValueGuarantee::RecoverableAllocation`], vacuously. No declaration
    /// states [`ValueGuarantee::NonWaitingAcquisition`], so it is never
    /// `Declared`.
    Declared,
    /// A wire's declaration says it does not hold, naming why: for a waiting
    /// release, the dependency it can wait for.
    Contradicted(&'static str),
    /// Nothing declares or establishes it for this composition.
    Unestablished,
}

impl core::fmt::Display for GuaranteeState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Established(basis) => write!(f, "established: {basis}"),
            Self::Declared => f.write_str("only declared by the wires, which is not evidence"),
            Self::Contradicted(why) => write!(f, "contradicted: {why}"),
            Self::Unestablished => f.write_str("not established for this composition"),
        }
    }
}

/// The checked fact behind [`GuaranteeState::Established`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GuaranteeBasis {
    /// The route owns no decoded value, so the guarantee has nothing to cover.
    NoDecodedValues,
    /// The decoded type has no drop glue, so ending a value runs no code
    /// (std `mem::needs_drop`). Allocation is still the wires' declaration.
    NoDropGlue,
}

impl core::fmt::Display for GuaranteeBasis {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NoDecodedValues => "the route owns no decoded value",
            Self::NoDropGlue => "the decoded type has no drop glue",
        })
    }
}

/// A compatibility summary field of [`RouteAllocation`] that carries no
/// provider facts.
///
/// Providers are modelled per contributor: each wire's and the binding's
/// declared [`ResourcePolicy`] names its allocation
/// domain and the provider policy it allocates through, and
/// [`RouteReport::contributors`] reports each provider, each provider those
/// providers link in turn, and each allocating contributor that names none,
/// with its own state. Unknown is never none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ProviderPolicy {
    /// This summary does not carry provider facts; see
    /// [`RouteReport::contributors`].
    Unmodeled,
}

/// One route's declared heap use per component and direction, and the state
/// of its value guarantees. Fixed-size and computed at setup, so reading it
/// allocates nothing.
///
/// The binding's own class is [`RouteReport::heap`]; whether the native rule
/// binds the route is [`RouteReport::native_payload`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RouteAllocation {
    /// The direction the wire entries describe.
    pub direction: WireDirection,
    /// Each admitted wire's declared class in that direction, with its name and
    /// its own cleanup declaration. A route with several wires keeps every
    /// entry; none stands for another.
    pub wires: &'static [WireHeap],
    /// How the route owns the decoded values it ends.
    pub values: DecodedValues,
    /// The guarantees the route required for its decoded values only
    /// (`require_value_guarantee`), not for the whole route; see
    /// [`Self::route_required`]. Setup refuses a route whose required value
    /// guarantee is not established at value scope, so each one here is
    /// admitted at that scope. Required and established stay independent: a
    /// guarantee established but not required is not listed here.
    pub requested: ValueGuarantees,
    /// A placeholder kept for compatibility: it carries no provider facts.
    /// Each provider a wire or the binding declares, and each allocating
    /// contributor that names none, is reported by
    /// [`RouteReport::contributors`].
    pub provider: ProviderPolicy,
    /// The guarantees the route required for the whole route
    /// (`require_route_guarantee`), as distinct from [`Self::requested`],
    /// which covers decoded values only. Setup refuses a route whose required
    /// route guarantee is not established, so each one here is admitted; in
    /// this revision no route guarantee can be established, so an admitted
    /// route always reports this empty.
    pub route_required: ValueGuarantees,
}

impl RouteAllocation {
    /// A route that encodes through these wires and owns no decoded value.
    pub(crate) const fn encode(wires: &'static [WireHeap]) -> Self {
        Self {
            direction: WireDirection::Encode,
            wires,
            values: DecodedValues::NotOwned,
            requested: ValueGuarantees::NONE,
            provider: ProviderPolicy::Unmodeled,
            route_required: ValueGuarantees::NONE,
        }
    }

    /// A route that only forwards frames.
    pub(crate) const fn forward() -> Self {
        Self {
            direction: WireDirection::Forward,
            wires: &[],
            values: DecodedValues::NotOwned,
            requested: ValueGuarantees::NONE,
            provider: ProviderPolicy::Unmodeled,
            route_required: ValueGuarantees::NONE,
        }
    }

    /// A route that decodes values through these wires.
    pub(crate) const fn decode(
        wires: &'static [WireHeap],
        values: DecodedValues,
        requested: ValueGuarantees,
    ) -> Self {
        Self {
            direction: WireDirection::Decode,
            wires,
            values,
            requested,
            provider: ProviderPolicy::Unmodeled,
            route_required: ValueGuarantees::NONE,
        }
    }

    /// One wire's own contribution to the decoded-value scope of
    /// [`Self::guarantee`]: the type facts, then that wire's own cleanup
    /// declaration (PAIR-03). `None` for an index with no wire entry. The
    /// value-scope state is the worst of these over every wire, and is
    /// unestablished when the route lists no wire but owns values.
    #[must_use]
    pub fn wire_value_guarantee(
        &self,
        index: usize,
        guarantee: ValueGuarantee,
    ) -> Option<GuaranteeState> {
        self.wires
            .get(index)
            .map(|entry| entry.value_state(self.values, guarantee))
    }

    /// Whether any wire entry declares allocation in the route's direction.
    #[must_use]
    pub fn wire_allocates(&self) -> bool {
        self.wires
            .iter()
            .any(|entry| matches!(entry.heap, RuntimeHeap::Allocates(_)))
    }

    /// Whether `guarantee` is established for this route from a checked fact
    /// ([`GuaranteeState::Established`]), whether or not the route required it.
    #[must_use]
    pub fn established(&self, guarantee: ValueGuarantee) -> bool {
        matches!(self.guarantee(guarantee), GuaranteeState::Established(_))
    }

    /// Whether `guarantee` is admitted: required by the route AND established.
    /// An established guarantee the route did not require stays established
    /// and is not admitted; requiring one guarantee never requires another.
    #[must_use]
    pub fn admitted(&self, guarantee: ValueGuarantee) -> bool {
        self.requested.contains(guarantee) && self.established(guarantee)
    }

    /// What is known about `guarantee` for this route's decoded values. Reads
    /// only the fields above: no allocation, callback or panic. Only a checked
    /// fact gives [`GuaranteeState::Established`]; a declaration gives at most
    /// [`GuaranteeState::Declared`]. This is the value scope only; the whole
    /// route is [`RouteReport::route_guarantee`].
    #[must_use]
    pub fn guarantee(&self, guarantee: ValueGuarantee) -> GuaranteeState {
        ValueFacts::of(
            self.values,
            self.wires.iter().map(|entry| {
                (
                    entry.heap,
                    entry.declaration.map(|declaration| declaration.release),
                )
            }),
        )
        .state(guarantee)
    }
}

/// The facts the decoded-value scope is decided from, folded over a route's
/// wires in wire order: each wire's decode class and own cleanup declaration.
/// Setup computes the same facts before it takes the route's wire, so the
/// admission decision and the report agree.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ValueFacts {
    values: DecodedValues,
    any_wire: bool,
    all_declared: bool,
    first_may_wait: Option<&'static str>,
    all_heap_free: bool,
}

impl ValueFacts {
    pub(crate) fn of(
        values: DecodedValues,
        wires: impl Iterator<Item = (RuntimeHeap, Option<crate::wire::ReleaseWait>)>,
    ) -> Self {
        let mut facts = Self {
            values,
            any_wire: false,
            all_declared: true,
            first_may_wait: None,
            all_heap_free: true,
        };
        for (heap, release) in wires {
            facts.any_wire = true;
            if !matches!(heap, RuntimeHeap::None) {
                facts.all_heap_free = false;
            }
            match release {
                None => facts.all_declared = false,
                Some(crate::wire::ReleaseWait::MayWait { dependency }) => {
                    if facts.first_may_wait.is_none() {
                        facts.first_may_wait = Some(dependency);
                    }
                }
                Some(_) => {}
            }
        }
        facts
    }

    pub(crate) fn state(&self, guarantee: ValueGuarantee) -> GuaranteeState {
        let basis = match self.values {
            DecodedValues::NotOwned => {
                return GuaranteeState::Established(GuaranteeBasis::NoDecodedValues)
            }
            DecodedValues::WithoutDropGlue => Some(GuaranteeBasis::NoDropGlue),
            DecodedValues::WithDropGlue => None,
        };
        match guarantee {
            ValueGuarantee::NoPanicDestruction | ValueGuarantee::NonWaitingRelease => {
                if let Some(basis) = basis {
                    return GuaranteeState::Established(basis);
                }
                if guarantee == ValueGuarantee::NonWaitingRelease {
                    if let Some(dependency) = self.first_may_wait {
                        return GuaranteeState::Contradicted(dependency);
                    }
                }
                if self.any_wire && self.all_declared {
                    GuaranteeState::Declared
                } else {
                    GuaranteeState::Unestablished
                }
            }
            // R2-01: acquisition happens in initialization and decoding, so
            // drop glue says nothing about it, and neither does heap absence:
            // `RuntimeHeap::None` states heap effects, while a heap-free
            // decoder may wait on a dependency it already holds. No wire
            // declaration states non-waiting acquisition, so nothing here is
            // even declared, whatever the wires' heap classes say.
            ValueGuarantee::NonWaitingAcquisition => GuaranteeState::Unestablished,
            // A heap-free declared lifecycle on every wire leaves no allocation
            // to fail: declared, vacuously, about the wires only. Anything else
            // (an allocating or middleware class, or no wire entry) reaches
            // providers this scope does not cover and is unestablished.
            ValueGuarantee::RecoverableAllocation => {
                if self.any_wire && self.all_heap_free {
                    GuaranteeState::Declared
                } else {
                    GuaranteeState::Unestablished
                }
            }
        }
    }
}

/// Who contributes to a route's allocation and cleanup, as a route guarantee
/// composes them (`req~ssr-heap-guarantees~1`): the exact message type, each
/// wire in the route's direction, the binding, each allocation provider, and
/// the build, execution contexts and setup's own requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Contributor {
    /// The decoded values the route owns: [`RouteAllocation::guarantee`].
    Values,
    /// One wire's own operations in the route's direction, and what they
    /// allocate and release.
    Wire {
        /// The wire's name.
        wire: &'static str,
        /// The direction the route uses it in.
        direction: WireDirection,
    },
    /// The route's binding: how it releases frames and loans, and its own
    /// allocation for the route.
    Binding,
    /// An allocation provider a wire or the binding allocates through,
    /// directly or through the provider links of other providers. `None`
    /// where an allocating contributor names no domain at all.
    Provider {
        /// The provider's allocation domain.
        domain: Option<&'static str>,
    },
    /// The build, the execution contexts that can run the route's work and
    /// setup's own requests for it. Only a supported configuration package, or
    /// an explicit extension with evidence of its own, covers these; this
    /// revision has neither, so this contributor is never established.
    Configuration,
}

impl core::fmt::Display for Contributor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Values => f.write_str("the decoded values"),
            Self::Wire { wire, direction } => write!(f, "wire {wire} ({direction:?})"),
            Self::Binding => f.write_str("the binding"),
            Self::Provider {
                domain: Some(domain),
            } => write!(f, "allocation provider {domain}"),
            Self::Provider { domain: None } => f.write_str("an unnamed allocation provider"),
            Self::Configuration => {
                f.write_str("the configuration (build, contexts and setup requests)")
            }
        }
    }
}

/// One contributor's state for one guarantee.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct ContributorState {
    /// The contributor.
    pub contributor: Contributor,
    /// What is known about the guarantee for this contributor alone. Only a
    /// checked fact gives `Established`; a declaration gives at most `Declared`.
    pub state: GuaranteeState,
    /// Where the state is not established, what is missing to establish it,
    /// when it can be named.
    pub missing: Option<&'static str>,
}

/// One guarantee for a whole route: whether the route requires it, what is
/// established for it, and whether it is admitted.
///
/// Required and established are independent facts; admitted is their
/// conjunction. A guarantee the route does not require is never admitted and
/// never refuses the route, established or not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RouteGuarantee {
    /// The guarantee.
    pub guarantee: ValueGuarantee,
    /// Whether the route required it for the whole route.
    pub required: bool,
    /// The composition over every contributor: established only where every
    /// contributor is, otherwise the worst contributor state
    /// (`Contradicted`, then `Unestablished`, then `Declared`).
    pub state: GuaranteeState,
    /// The first contributor, in contributor order, whose state is that
    /// worst state; `None` only when every contributor is established.
    pub blocking: Option<ContributorState>,
}

impl RouteGuarantee {
    /// Whether the guarantee is established for the whole route.
    #[must_use]
    pub fn established(&self) -> bool {
        matches!(self.state, GuaranteeState::Established(_))
    }

    /// Whether the guarantee is admitted: required and established.
    #[must_use]
    pub fn admitted(&self) -> bool {
        self.required && self.established()
    }
}

const CONFIGURATION_MISSING: &str =
    "no supported configuration package or evidenced extension binds the \
    build, the execution contexts and setup's own requests in this revision";

/// The state a heap class, with an optional stated policy, gives an
/// allocating or heap-free contributor (a wire's own operations, or a binding's
/// allocation) for `guarantee`. A heap-free class declares nothing to release
/// or exhaust, so release, panic-free and exhaustion hold vacuously by that
/// declaration and a policy can only lower them; acquisition is the policy's
/// alone (R2-01).
fn class_state(
    heap: RuntimeHeap,
    policy: Option<&'static ResourcePolicy>,
    guarantee: ValueGuarantee,
    no_policy: &'static str,
) -> (GuaranteeState, Option<&'static str>) {
    let stated = policy.map(|policy| policy.state_with_missing(guarantee));
    match heap {
        RuntimeHeap::Allocates(_) | RuntimeHeap::Middleware(_) => {
            stated.unwrap_or((GuaranteeState::Unestablished, Some(no_policy)))
        }
        RuntimeHeap::None => {
            let vacuous = (guarantee != ValueGuarantee::NonWaitingAcquisition)
                .then_some((GuaranteeState::Declared, None));
            match (vacuous, stated) {
                (Some(vacuous), Some(stated)) => worse(vacuous, stated),
                (Some(vacuous), None) => vacuous,
                (None, Some(stated)) => stated,
                (None, None) => (
                    GuaranteeState::Unestablished,
                    Some("a heap-free class does not state that acquisition cannot wait"),
                ),
            }
        }
    }
}

/// The binding contributor's state: its frame-release declaration for the
/// two release guarantees, and its allocation class and policy for all four.
fn binding_state(
    heap: RuntimeHeap,
    resources: Option<&'static BindingResources>,
    guarantee: ValueGuarantee,
) -> (GuaranteeState, Option<&'static str>) {
    let allocation = class_state(
        heap,
        resources.and_then(|resources| resources.allocation),
        guarantee,
        "the allocating binding declares no allocation policy for this route",
    );
    let release = match guarantee {
        ValueGuarantee::NonWaitingAcquisition | ValueGuarantee::RecoverableAllocation => {
            return allocation
        }
        ValueGuarantee::NoPanicDestruction | ValueGuarantee::NonWaitingRelease => match resources {
            None => (
                GuaranteeState::Unestablished,
                Some("the binding declares no frame-release behaviour for this route"),
            ),
            Some(resources) => match (resources.release, guarantee) {
                (FrameRelease::Inline { failure, .. }, ValueGuarantee::NoPanicDestruction) => {
                    match failure {
                        PolicyFact::Stated(Failure::Never) => (GuaranteeState::Declared, None),
                        PolicyFact::Stated(_) => (
                            GuaranteeState::Contradicted(
                                "the binding's frame release can panic or end the process",
                            ),
                            None,
                        ),
                        PolicyFact::Unknown(missing) => {
                            (GuaranteeState::Unestablished, Some(missing))
                        }
                    }
                }
                (FrameRelease::Inline { wait, .. }, _) => match wait {
                    PolicyFact::Stated(Waiting::Never) => (GuaranteeState::Declared, None),
                    PolicyFact::Stated(Waiting::MayWait(dependency)) => {
                        (GuaranteeState::Contradicted(dependency), None)
                    }
                    PolicyFact::Unknown(missing) => (GuaranteeState::Unestablished, Some(missing)),
                },
                (FrameRelease::Deferred { .. }, _) => (
                    GuaranteeState::Unestablished,
                    Some("the isolation of the binding's deferred return is not established"),
                ),
            },
        },
    };
    worse(release, allocation)
}

/// Where the provider chain of one source (a wire entry's policy, or the
/// binding's allocation policy) starts (PAIR-03, R4-04).
#[derive(Clone, Copy)]
enum ProviderHead {
    /// The source's policy links this provider policy. The chain continues
    /// through each provider's own `provider` link.
    Linked(&'static ResourcePolicy),
    /// An allocating source names this domain and no provider policy for it.
    Unlinked(&'static str),
    /// An allocating source names no allocation domain at all.
    Unnamed,
}

impl ProviderHead {
    /// The chain head of a source with this heap class and policy. A linked
    /// provider is kept whatever the source's class: a heap-free source that
    /// names a provider keeps that provider's facts in the report instead of
    /// dropping them. A source with no link names a provider only when its
    /// class admits allocation.
    fn of(heap: RuntimeHeap, policy: Option<&'static ResourcePolicy>) -> Option<Self> {
        match policy {
            Some(policy) => match policy.provider {
                Some(provider) => Some(Self::Linked(provider)),
                None if matches!(heap, RuntimeHeap::None) => None,
                None => Some(Self::Unlinked(policy.domain)),
            },
            None if matches!(heap, RuntimeHeap::None) => None,
            None => Some(Self::Unnamed),
        }
    }

    /// Whether this head's source reaches `provider`. A linked provider is
    /// looked for, by address, over this head's whole chain; an unlinked
    /// domain is matched by its text; unnamed providers are one class.
    fn names(self, provider: ProviderNode) -> bool {
        match (self, provider) {
            (Self::Linked(first), ProviderNode::Linked(node)) => chain_contains(first, node),
            (Self::Unlinked(left), ProviderNode::Unlinked(right)) => left == right,
            (Self::Unnamed, ProviderNode::Unnamed) => true,
            _ => false,
        }
    }
}

/// One provider contributor: a provider policy on some chain, an unlinked
/// domain or an unnamed provider.
#[derive(Clone, Copy)]
enum ProviderNode {
    Linked(&'static ResourcePolicy),
    Unlinked(&'static str),
    Unnamed,
}

impl ProviderNode {
    fn state(self, guarantee: ValueGuarantee) -> ContributorState {
        let (contributor, (state, missing)) = match self {
            // Each provider on a chain states its own facts; the providers it
            // links are their own contributors further down the chain.
            Self::Linked(provider) => (
                Contributor::Provider {
                    domain: Some(provider.domain),
                },
                provider.state_with_missing(guarantee),
            ),
            Self::Unlinked(domain) => (
                Contributor::Provider {
                    domain: Some(domain),
                },
                (
                    GuaranteeState::Unestablished,
                    Some("no provider policy is declared for this domain"),
                ),
            ),
            Self::Unnamed => (
                Contributor::Provider { domain: None },
                (
                    GuaranteeState::Unestablished,
                    Some("an allocating contributor names no allocation domain"),
                ),
            ),
        };
        ContributorState {
            contributor,
            state,
            missing,
        }
    }
}

/// The provider `depth` links down the chain that starts at `first` (`first`
/// itself at depth 0), or `None` past the chain's last link. Follows at most
/// `depth` immutable links: no allocation, callback or panic.
fn chain_node(first: &'static ResourcePolicy, depth: usize) -> Option<&'static ResourcePolicy> {
    let mut node = first;
    for _ in 0..depth {
        node = node.provider?;
    }
    Some(node)
}

/// Whether `node` is one of the first `depth` providers of the chain from
/// `first`: that is, whether reaching `node` at `depth` closes a cycle.
fn repeats_earlier(
    first: &'static ResourcePolicy,
    depth: usize,
    node: &'static ResourcePolicy,
) -> bool {
    let mut current = Some(first);
    for _ in 0..depth {
        match current {
            Some(earlier) if core::ptr::eq(earlier, node) => return true,
            Some(earlier) => current = earlier.provider,
            None => return false,
        }
    }
    false
}

/// Whether `node` is on the chain from `first`. The walk stops at the chain's
/// last link or at its first provider that repeats an earlier one, after which
/// the chain has no provider it has not already shown. A chain has finitely
/// many distinct providers, so the walk ends.
fn chain_contains(first: &'static ResourcePolicy, node: &'static ResourcePolicy) -> bool {
    let mut depth = 0_usize;
    while let Some(current) = chain_node(first, depth) {
        if repeats_earlier(first, depth, current) {
            return false;
        }
        if core::ptr::eq(current, node) {
            return true;
        }
        depth = depth.saturating_add(1);
    }
    false
}

/// Every contributor to one guarantee of one route, in contributor order:
/// the decoded values, each wire, the binding, every distinct provider that the
/// wires' and the binding's policies reach through provider links, to the end
/// of each chain, and the configuration. Reads only the route's report and the
/// immutable policies it names: no allocation, callback or panic. From
/// [`RouteReport::contributors`].
#[derive(Clone, Debug)]
pub struct Contributors<'a> {
    report: &'a RouteReport,
    guarantee: ValueGuarantee,
    phase: u8,
    index: usize,
    /// Position on the current source's provider chain.
    depth: usize,
}

impl Contributors<'_> {
    /// The provider source at `index`: a wire entry, then the binding.
    fn provider_source(&self, index: usize) -> Option<Option<ProviderHead>> {
        let wires = self.report.allocation.wires;
        if let Some(entry) = wires.get(index) {
            return Some(ProviderHead::of(entry.heap, entry.policy));
        }
        if index == wires.len() {
            let policy = self
                .report
                .binding_resources
                .and_then(|resources| resources.allocation);
            return Some(ProviderHead::of(self.report.heap, policy));
        }
        None
    }

    /// Whether a source before `at` already reaches `provider`, so it was
    /// reported there.
    fn reported_earlier(&self, at: usize, provider: ProviderNode) -> bool {
        (0..at).any(|earlier| {
            matches!(self.provider_source(earlier), Some(Some(head)) if head.names(provider))
        })
    }

    /// The next source's chain.
    fn next_source(&mut self) {
        self.index = self.index.saturating_add(1);
        self.depth = 0;
    }
}

impl Iterator for Contributors<'_> {
    type Item = ContributorState;

    fn next(&mut self) -> Option<ContributorState> {
        let report = self.report;
        let guarantee = self.guarantee;
        loop {
            match self.phase {
                0 => {
                    self.phase = 1;
                    let state = report.allocation.guarantee(guarantee);
                    let missing = match state {
                        GuaranteeState::Unestablished => Some(match guarantee {
                            ValueGuarantee::NonWaitingAcquisition => "no wire declaration states non-waiting acquisition",
                            ValueGuarantee::RecoverableAllocation => "a wire's decode class admits allocation",
                            ValueGuarantee::NoPanicDestruction | ValueGuarantee::NonWaitingRelease => {
                                "a wire supplied no cleanup declaration for the drop-bearing decoded type"
                            }
                        }),
                        GuaranteeState::Established(_) | GuaranteeState::Declared | GuaranteeState::Contradicted(_) => None,
                    };
                    return Some(ContributorState {
                        contributor: Contributor::Values,
                        state,
                        missing,
                    });
                }
                1 => {
                    if let Some(entry) = report.allocation.wires.get(self.index) {
                        self.index += 1;
                        let (state, missing) = entry.own_state(guarantee);
                        return Some(ContributorState {
                            contributor: Contributor::Wire {
                                wire: entry.wire,
                                direction: report.allocation.direction,
                            },
                            state,
                            missing,
                        });
                    }
                    self.phase = 2;
                    self.index = 0;
                }
                2 => {
                    self.phase = 3;
                    let (state, missing) =
                        binding_state(report.heap, report.binding_resources, guarantee);
                    return Some(ContributorState {
                        contributor: Contributor::Binding,
                        state,
                        missing,
                    });
                }
                3 => {
                    let Some(source) = self.provider_source(self.index) else {
                        self.phase = 4;
                        continue;
                    };
                    let at = self.index;
                    let Some(head) = source else {
                        self.next_source();
                        continue;
                    };
                    let provider = match head {
                        ProviderHead::Linked(first) => {
                            let depth = self.depth;
                            // The chain ends at its last link, or where it
                            // reaches a provider it has already shown (a
                            // cycle): every provider on it has then been seen.
                            let Some(node) = chain_node(first, depth)
                                .filter(|node| !repeats_earlier(first, depth, node))
                            else {
                                self.next_source();
                                continue;
                            };
                            self.depth = depth.saturating_add(1);
                            ProviderNode::Linked(node)
                        }
                        ProviderHead::Unlinked(domain) => {
                            self.next_source();
                            ProviderNode::Unlinked(domain)
                        }
                        ProviderHead::Unnamed => {
                            self.next_source();
                            ProviderNode::Unnamed
                        }
                    };
                    // Each provider once: skip one that an earlier source's
                    // chain already reached.
                    if !self.reported_earlier(at, provider) {
                        return Some(provider.state(guarantee));
                    }
                }
                4 => {
                    self.phase = 5;
                    return Some(ContributorState {
                        contributor: Contributor::Configuration,
                        state: GuaranteeState::Unestablished,
                        missing: Some(CONFIGURATION_MISSING),
                    });
                }
                _ => return None,
            }
        }
    }
}

impl RouteReport {
    /// Every contributor's state for `guarantee` on this route, in
    /// contributor order (PAIR-02, PAIR-03). Every wire and direction, the
    /// binding and each provider are kept; none stands for another, and an
    /// unknown or a contradiction is never dropped.
    ///
    /// Providers are followed through their whole chain (R4-04): a wire or
    /// binding policy that links provider P, which links Q, reports P and Q,
    /// each with its own facts. Each distinct provider policy is reported
    /// once, identified by its address (distinct statics that share a domain
    /// name stay distinct); a chain that links back to a provider it already
    /// reached ends there, having shown every provider on it. An allocating
    /// contributor whose policy names a domain without a provider policy, or
    /// names nothing, is reported as such.
    ///
    /// Reads only the fixed report and the immutable `'static` policies it
    /// names, keeping no storage beyond the iterator's fixed fields (phase,
    /// source index, chain depth): O(1) auxiliary storage, and no allocation,
    /// callback or panic. The work is bounded, but it is not quadratic (R5-03).
    /// Let S be the number of provider sources (the wire entries and the
    /// binding) and L the most distinct providers on one chain. Each chain step
    /// walks its chain again from the head, for the node and for the cycle
    /// check (O(L) link reads), and the each-provider-once check walks the
    /// chains of the earlier sources the same way, stopping at the first one
    /// that reaches the provider (O(S·L²) link reads). A whole traversal
    /// therefore takes O(S²·L³ + S·L² + S) link reads, plus one domain-name
    /// comparison, bounded by the two names' lengths, per pair of unlinked
    /// sources. The bound is reached: S pairwise disjoint chains of L providers
    /// each take Θ(S²·L³) reads, because every provider fails that check
    /// against every earlier chain and so walks all of them. Sources that share
    /// one chain cost less, because the check stops at the first earlier source:
    /// S sources sharing one chain of L providers take Θ(L² + (S−1)·L³ + S)
    /// reads, still cubic in L, so two sources sharing a chain of N providers
    /// take Θ(N³). S, L and the names are fixed when the route is admitted.
    #[must_use]
    pub fn contributors(&self, guarantee: ValueGuarantee) -> Contributors<'_> {
        Contributors {
            report: self,
            guarantee,
            phase: 0,
            index: 0,
            depth: 0,
        }
    }

    /// `guarantee` for the whole route: required, established over every
    /// contributor, and admitted (`req~ssr-heap-guarantees~1`).
    ///
    /// Established only where every contributor is established. The narrow
    /// facts `NoDecodedValues` and `NoDropGlue` establish the values
    /// contributor alone; the wires' own operations, the binding, each
    /// provider and the configuration need evidence of their own, which this
    /// revision has no supported configuration package to supply. So no
    /// route guarantee is established here, and a route that requires one is
    /// refused at setup by name.
    #[must_use]
    pub fn route_guarantee(&self, guarantee: ValueGuarantee) -> RouteGuarantee {
        let mut worst: Option<ContributorState> = None;
        let mut all_established = true;
        for contributor in self.contributors(guarantee) {
            if !matches!(contributor.state, GuaranteeState::Established(_)) {
                all_established = false;
            }
            if worst.is_none_or(|current| rank(contributor.state) > rank(current.state)) {
                worst = Some(contributor);
            }
        }
        let required = self.allocation.route_required.contains(guarantee);
        match worst {
            Some(blocking) if !all_established => RouteGuarantee {
                guarantee,
                required,
                state: blocking.state,
                blocking: Some(blocking),
            },
            // Unreachable while the configuration contributor is never
            // established; kept total rather than asserting.
            _ => RouteGuarantee {
                guarantee,
                required,
                state: GuaranteeState::Unestablished,
                blocking: worst,
            },
        }
    }
}

/// The refusal a route-scope requirement meets in this revision, decided
/// before a role or carrier takes anything (`req~ssr-heap-guarantees~1`).
///
/// A route guarantee is established only by evidence that a supported
/// configuration package, or an explicit extension with evidence of its own,
/// binds to the whole route, its build and contexts. No such package exists
/// here, so the configuration contributor alone decides the outcome: every
/// required route guarantee is refused, naming the first required one and that
/// contributor. Running no caller code, it can come before the wire's own
/// `describe`.
pub(crate) fn route_guarantee_refusal(
    required: ValueGuarantees,
    route: impl FnOnce() -> RouteName,
) -> Option<super::StartupError> {
    let guarantee = required.iter().next()?;
    Some(super::StartupError::RouteGuaranteeRefused {
        route: route(),
        guarantee,
        contributor: Contributor::Configuration,
        state: GuaranteeState::Unestablished,
    })
}

/// Counts for one guarantee across a transport's routes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct GuaranteeCounts {
    /// The guarantee.
    pub guarantee: ValueGuarantee,
    /// Routes that required it for their decoded values.
    pub value_required: usize,
    /// Of those, routes where it is admitted for their decoded values.
    pub value_admitted: usize,
    /// Routes that required it for the whole route.
    pub route_required: usize,
    /// Of those, routes where it is admitted for the whole route.
    pub route_admitted: usize,
    /// Routes where it is established for the whole route.
    pub route_established: usize,
    /// Routes whose whole-route state is only declared.
    pub route_declared: usize,
    /// Routes whose whole-route state is contradicted by a declaration.
    pub route_contradicted: usize,
    /// Routes whose whole-route state is unestablished.
    pub route_unestablished: usize,
}

/// The startup composition of every route's guarantees (PAIR-03).
///
/// Counts are kept per guarantee and per scope; no count stands for a
/// route that did not require the guarantee, and no unknown or contradiction
/// is folded into a favourable figure. Which route required what stays in
/// each route's report: see [`RouteReport::route_guarantee`] and
/// [`RouteAllocation::requested`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct GuaranteeSummary {
    /// Routes summarized.
    pub routes: usize,
    /// One entry per guarantee, in [`ValueGuarantees::iter`] order.
    pub counts: [GuaranteeCounts; 4],
    /// Routes whose binding declared no frame-release behaviour.
    pub undeclared_bindings: usize,
    /// Routes with an allocating contributor that names no allocation domain.
    pub unnamed_providers: usize,
}

impl GuaranteeSummary {
    /// Folds route reports. Reads only the reports: no allocation, callback or panic.
    #[must_use]
    pub fn of(routes: &[RouteReport]) -> Self {
        let mut counts = ALL_VALUE_GUARANTEES.map(|guarantee| GuaranteeCounts {
            guarantee,
            value_required: 0,
            value_admitted: 0,
            route_required: 0,
            route_admitted: 0,
            route_established: 0,
            route_declared: 0,
            route_contradicted: 0,
            route_unestablished: 0,
        });
        let mut undeclared_bindings = 0_usize;
        let mut unnamed_providers = 0_usize;
        for route in routes {
            if route.binding_resources.is_none() {
                undeclared_bindings = undeclared_bindings.saturating_add(1);
            }
            let unnamed = route
                .contributors(ValueGuarantee::RecoverableAllocation)
                .any(|state| state.contributor == Contributor::Provider { domain: None });
            if unnamed {
                unnamed_providers = unnamed_providers.saturating_add(1);
            }
            for count in &mut counts {
                let guarantee = count.guarantee;
                if route.allocation.requested.contains(guarantee) {
                    count.value_required = count.value_required.saturating_add(1);
                    if route.allocation.admitted(guarantee) {
                        count.value_admitted = count.value_admitted.saturating_add(1);
                    }
                }
                let whole = route.route_guarantee(guarantee);
                if whole.required {
                    count.route_required = count.route_required.saturating_add(1);
                    if whole.admitted() {
                        count.route_admitted = count.route_admitted.saturating_add(1);
                    }
                }
                let slot = match whole.state {
                    GuaranteeState::Established(_) => &mut count.route_established,
                    GuaranteeState::Declared => &mut count.route_declared,
                    GuaranteeState::Contradicted(_) => &mut count.route_contradicted,
                    GuaranteeState::Unestablished => &mut count.route_unestablished,
                };
                *slot = slot.saturating_add(1);
            }
        }
        Self {
            routes: routes.len(),
            counts,
            undeclared_bindings,
            unnamed_providers,
        }
    }
}

/// One coherent observation of an armed receive route's deadline state.
///
/// Obtain this from `TransportRuntime::deadline_report`. Every field is copied
/// within one SDK metadata interval. It does not qualify clock/arrival evidence,
/// autonomous service, reporting delay J, restart custody or the target backend.
/// The owning runtime and RouteId identify a process-local, never-reset monitor;
/// this value is not a persistent restart identity or a mutation capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct DeadlineReport {
    /// Full activation sample or latest accepted forward arrival sample.
    /// Units and nonwrapping epoch are the owning runtime's monotonic clock.
    /// This need not identify the latest physical arrival when samples are missing.
    pub origin_ns: u64,
    /// Accumulated gap credits folded from accepted timestamp observations.
    /// Arithmetic is exact while `count_exhausted` is false, including at
    /// `u128::MAX`; a further credit saturates and latches that flag.
    ///
    /// `missing_sample` permanently invalidates a complete/exact physical-gap
    /// interpretation, even after later valid arrivals. With missing samples this
    /// value is neither a universal upper nor lower bound on physical gaps.
    /// Even both health flags being false does not authenticate the clock or
    /// ingress: physical-route interpretation requires qualified clock, queue
    /// arrival and recording contracts, which these flags do not establish.
    pub missed_gaps: u128,
    /// Sticky evidence that an arrival timestamp was unavailable, or that a
    /// deadline check of this route (by the deadline service, or on the
    /// receive path) could not read the clock (the read failed, or gave a time
    /// earlier than one already held), so that check was not made. An arrival
    /// timestamp is unavailable when a binding reports it missing, when the
    /// read for a push arrival's sample fails in that way, and when
    /// `RuntimePort::arrived` does not admit a binding's sample: one later
    /// than a fresh read of the clock, or checked against a fresh read that
    /// failed. It does not invent an arrival or a check time, rearm the
    /// monitor or clear after a later valid sample.
    pub missing_sample: bool,
    /// Sticky evidence that an increment beyond u128::MAX was required.
    /// The count remains at its maximum and existing arrivals continue to rearm.
    pub count_exhausted: bool,
}

/// Fixed counters for one route, read without touching the heap.
///
/// Each field is an independent atomic observation, not a globally atomic
/// snapshot. `carried`, `busy` and `parked` wrap modulo 2^32; every fault counter
/// saturates at `u32::MAX`. Compare reads of the same route using [`Self::since`].
/// Flow deltas are exact only with fewer than 2^32 increments between reads
/// (about 429 seconds at ten million increments/second). At saturation a fault
/// delta is unknown, even when both samples equal the maximum.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct RouteCounters {
    /// Frames sent or received. On a receive route this includes frames evicted
    /// later under `DropOldest`, in the SDK's queue or the binding's own.
    /// Wrapping flow counter.
    pub carried: u32,
    /// Refused because every startup slot was in use.
    /// Saturating fault counter.
    pub slots_exhausted: u32,
    /// Refused because the transport was busy. On a receive route: a frame refused
    /// because its `Wait` queue was full, which its sender keeps and retries; it is
    /// not a drop.
    /// Wrapping flow counter.
    pub busy: u32,
    /// Refused or dropped for any other reason.
    /// Saturating fault counter.
    pub refused: u32,
    /// Frames refused under contention (the bounded eviction retry ran out).
    /// Saturating fault counter.
    pub refused_contention: u32,
    /// Inbound frames dropped as stale.
    /// Saturating fault counter.
    pub stale_peer: u32,
    /// Queued frames discarded to make room (`DropOldest`), in the SDK's queue or,
    /// as reported by the binding, in the binding's own.
    /// Saturating fault counter.
    pub dropped_oldest: u32,
    /// Inbound frames refused because the queue was full (`DropNewest`), in the
    /// SDK's queue or, as reported by the binding, in the binding's own.
    /// Saturating fault counter.
    pub dropped_newest: u32,
    /// Frames dropped because their time-to-live had passed.
    /// Saturating fault counter.
    pub expired: u32,
    /// Frames refused because the wall clock could not be read.
    /// Saturating fault counter.
    pub clock_unavailable: u32,
    /// Qualifying gaps in binding-queue arrivals, including later-refused frames.
    /// Legacy u32 diagnostic mirror; it can lag the joint full-width publication.
    /// Use `TransportRuntime::deadline_report` for the coherent deadline state.
    /// Reads here remain per-field, and timing/observation evidence is separate.
    /// Saturating fault counter.
    pub deadline_missed: u32,
    /// Requests from clients outside the deployment list.
    /// Saturating fault counter.
    pub unknown_client: u32,
    /// Frames a carrier kept to send later.
    /// Wrapping flow counter.
    pub parked: u32,
}

/// Per-field changes from [`RouteCounters::since`].
/// Saturated or backwards fault observations are unknown (`None`); flow fields
/// use modular subtraction. This value does not make a snapshot globally atomic.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct RouteCounterDelta {
    /// Change in [`RouteCounters::carried`].
    pub carried: u32,
    /// Change in [`RouteCounters::slots_exhausted`]. Unknown at saturation.
    pub slots_exhausted: Option<u32>,
    /// Change in [`RouteCounters::busy`].
    pub busy: u32,
    /// Change in [`RouteCounters::refused`]. Unknown at saturation.
    pub refused: Option<u32>,
    /// Change in [`RouteCounters::refused_contention`]. Unknown at saturation.
    pub refused_contention: Option<u32>,
    /// Change in [`RouteCounters::stale_peer`]. Unknown at saturation.
    pub stale_peer: Option<u32>,
    /// Change in [`RouteCounters::dropped_oldest`]. Unknown at saturation.
    pub dropped_oldest: Option<u32>,
    /// Change in [`RouteCounters::dropped_newest`]. Unknown at saturation.
    pub dropped_newest: Option<u32>,
    /// Change in [`RouteCounters::expired`]. Unknown at saturation.
    pub expired: Option<u32>,
    /// Change in [`RouteCounters::clock_unavailable`]. Unknown at saturation.
    pub clock_unavailable: Option<u32>,
    /// Change in [`RouteCounters::deadline_missed`]. Unknown at saturation.
    pub deadline_missed: Option<u32>,
    /// Change in [`RouteCounters::unknown_client`]. Unknown at saturation.
    pub unknown_client: Option<u32>,
    /// Change in [`RouteCounters::parked`].
    pub parked: u32,
}

impl RouteCounters {
    /// Compares two observations of the same route, earlier then later.
    /// See the wrapping window and saturation limits on [`RouteCounters`].
    #[must_use]
    pub fn since(self, earlier: Self) -> RouteCounterDelta {
        let fault = |later: u32, before: u32| {
            if later == u32::MAX {
                None
            } else {
                later.checked_sub(before)
            }
        };
        RouteCounterDelta {
            carried: self.carried.wrapping_sub(earlier.carried),
            slots_exhausted: fault(self.slots_exhausted, earlier.slots_exhausted),
            busy: self.busy.wrapping_sub(earlier.busy),
            refused: fault(self.refused, earlier.refused),
            refused_contention: fault(self.refused_contention, earlier.refused_contention),
            stale_peer: fault(self.stale_peer, earlier.stale_peer),
            dropped_oldest: fault(self.dropped_oldest, earlier.dropped_oldest),
            dropped_newest: fault(self.dropped_newest, earlier.dropped_newest),
            expired: fault(self.expired, earlier.expired),
            clock_unavailable: fault(self.clock_unavailable, earlier.clock_unavailable),
            deadline_missed: fault(self.deadline_missed, earlier.deadline_missed),
            unknown_client: fault(self.unknown_client, earlier.unknown_client),
            parked: self.parked.wrapping_sub(earlier.parked),
        }
    }
}

/// Internal choice is fixed by the field type; all callers retain `add(&field)`.
#[derive(Debug, Default)]
pub(crate) struct Counter<const SATURATING: bool>(AtomicU32);

impl<const SATURATING: bool> Counter<SATURATING> {
    pub(crate) fn get(&self) -> u32 {
        // Stage 4 plan 11.3, counters: each independent figure is relaxed.
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Counters {
    pub(crate) carried: Counter<false>,
    pub(crate) slots_exhausted: Counter<true>,
    pub(crate) busy: Counter<false>,
    pub(crate) refused: Counter<true>,
    pub(crate) refused_contention: Counter<true>,
    pub(crate) stale_peer: Counter<true>,
    pub(crate) dropped_oldest: Counter<true>,
    pub(crate) dropped_newest: Counter<true>,
    pub(crate) expired: Counter<true>,
    pub(crate) clock_unavailable: Counter<true>,
    pub(crate) deadline_missed: Counter<true>,
    pub(crate) unknown_client: Counter<true>,
    pub(crate) parked: Counter<false>,
}

impl Counters {
    pub(crate) fn snapshot(&self) -> RouteCounters {
        RouteCounters {
            carried: self.carried.get(),
            slots_exhausted: self.slots_exhausted.get(),
            busy: self.busy.get(),
            refused: self.refused.get(),
            refused_contention: self.refused_contention.get(),
            stale_peer: self.stale_peer.get(),
            dropped_oldest: self.dropped_oldest.get(),
            dropped_newest: self.dropped_newest.get(),
            expired: self.expired.get(),
            clock_unavailable: self.clock_unavailable.get(),
            deadline_missed: self.deadline_missed.get(),
            unknown_client: self.unknown_client.get(),
            parked: self.parked.get(),
        }
    }
}

pub(crate) fn add<const SATURATING: bool>(counter: &Counter<SATURATING>) {
    // Stage 4 plan 11.3, counters: modification order of this word is enough;
    // none of these relaxed accesses publishes payload or ownership.
    if !SATURATING {
        counter.0.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let mut value = counter.0.load(Ordering::Relaxed);
    loop {
        let Some(next) = value.checked_add(1) else {
            return;
        };
        match counter
            .0
            .compare_exchange_weak(value, next, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => return,
            Err(actual) => value = actual,
        }
    }
}

#[cfg(test)]
mod counter_tests {
    use super::*;

    // Neutral spec req~ssr-error-no-silent-loss~3; actual u32 CAS path, not a model.
    // Requirement mapping: req~ssr-error-no-silent-loss~3.
    // Scoped regression only; G3/OFT closure pending.
    #[test]
    fn route_fault_counter_increments_and_sticks_at_maximum() {
        let counter = Counter::<true>::default();
        add(&counter);
        assert_eq!(counter.get(), 1);
        counter.0.store(u32::MAX - 1, Ordering::Relaxed);
        add(&counter);
        assert_eq!(counter.get(), u32::MAX);
        add(&counter);
        assert_eq!(counter.get(), u32::MAX);
    }

    // Requirement mapping: req~ssr-error-no-silent-loss~3.
    // Scoped regression only; G3/OFT closure pending.
    #[test]
    fn route_flow_counters_wrap_and_deltas_cross_zero() {
        let counters = Counters::default();
        for counter in [&counters.carried, &counters.busy, &counters.parked] {
            counter.0.store(u32::MAX - 1, Ordering::Relaxed);
        }
        let before = counters.snapshot();
        for counter in [&counters.carried, &counters.busy, &counters.parked] {
            for _ in 0..3 {
                add(counter);
            }
            assert_eq!(counter.get(), 1);
        }
        let delta = counters.snapshot().since(before);
        assert_eq!((delta.carried, delta.busy, delta.parked), (3, 3, 3));
    }

    // Requirement mapping: req~ssr-error-no-silent-loss~3.
    // Scoped regression only; G3/OFT closure pending.
    #[test]
    fn route_all_fault_fields_saturate_and_saturated_deltas_are_unknown() {
        let counters = Counters::default();
        let before = counters.snapshot();
        for counter in [
            &counters.slots_exhausted,
            &counters.refused,
            &counters.refused_contention,
            &counters.stale_peer,
            &counters.dropped_oldest,
            &counters.dropped_newest,
            &counters.expired,
            &counters.clock_unavailable,
            &counters.deadline_missed,
            &counters.unknown_client,
        ] {
            counter.0.store(u32::MAX - 1, Ordering::Relaxed);
            add(counter);
            add(counter);
            assert_eq!(counter.get(), u32::MAX);
        }
        let later = counters.snapshot();
        for delta in [later.since(before), later.since(later)] {
            assert_eq!(delta.slots_exhausted, None);
            assert_eq!(delta.refused, None);
            assert_eq!(delta.refused_contention, None);
            assert_eq!(delta.stale_peer, None);
            assert_eq!(delta.dropped_oldest, None);
            assert_eq!(delta.dropped_newest, None);
            assert_eq!(delta.expired, None);
            assert_eq!(delta.clock_unavailable, None);
            assert_eq!(delta.deadline_missed, None);
            assert_eq!(delta.unknown_client, None);
        }
    }

    // Requirement mapping: req~ssr-error-no-silent-loss~3.
    // Scoped regression only; G3/OFT closure pending.
    #[test]
    fn route_unsaturated_fault_deltas_are_exact_and_backwards_are_unknown() {
        let earlier = RouteCounters {
            refused: 4,
            ..RouteCounters::default()
        };
        let later = RouteCounters {
            refused: 9,
            ..RouteCounters::default()
        };
        assert_eq!(later.since(earlier).refused, Some(5));
        assert_eq!(earlier.since(later).refused, None);
        assert_eq!(earlier.since(earlier).slots_exhausted, Some(0));
    }
}

#[cfg(test)]
#[path = "../../tests/support/route_counter_contention.rs"]
mod counter_contention_tests;

#[cfg(test)]
#[path = "route_guarantee_tests.rs"]
mod route_guarantee_tests;
