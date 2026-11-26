// Copyright (c) 2026 Contributors to the Eclipse Foundation
// SPDX-License-Identifier: Apache-2.0

//! Declared resource and failure policies (`req~ssr-heap-declared~3`).
//!
//! A [`ResourcePolicy`] names an allocation domain and states, fact by fact,
//! what that domain's allocator contract establishes on the paths a route can
//! reach, or says that a fact is unknown and what is missing to state it. An
//! unknown is never read or reported as the favourable answer.
//!
//! Every value here is a disclosure: a safe value from wire, binding or
//! provider code that the SDK does not check. Stating a policy admits ordinary
//! ownership under it and establishes nothing stronger
//! (`req~ssr-heap-guarantees~1`): the SDK derives at most
//! [`GuaranteeState::Declared`] from it, reports it as declared, and no
//! memory-safety argument relies on it. A guarantee is established for a route
//! only by evidence that a supported configuration package binds to the whole
//! route; see [`RouteReport::route_guarantee`](super::RouteReport::route_guarantee).
//!
//! The policy of one provider is never evidence for another configuration,
//! however similar its implementation: each provider names its own domain.

use core::fmt;

use super::report::{GuaranteeState, ValueGuarantee};

/// One fact a declaration states, or what is missing to state it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyFact<T> {
    /// The declaration states this.
    Stated(T),
    /// The declaration does not state this fact. Names the missing
    /// inspection, contract or evidence. Never read as the favourable answer.
    Unknown(&'static str),
}

/// What exhaustion does in an allocation domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Exhaustion {
    /// Exhaustion is returned to the requesting operation as a refusal.
    Refused,
    /// Exhaustion can end the process, for example by aborting.
    EndsProcess,
    /// Exhaustion can panic.
    Panics,
    /// Exhaustion can panic or end the process.
    PanicsOrEndsProcess,
}

/// Whether an acquisition can wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Waiting {
    /// It takes no lock or other dependency that can wait behind other work.
    Never,
    /// It can wait for the named dependency, such as an allocator's lock.
    MayWait(&'static str),
}

/// Whether a release can wait, and whether it returns by a finite logical deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReleaseWaiting {
    /// It takes no lock or other dependency that can wait behind other work.
    Never,
    /// It can wait for the named dependency.
    MayWait {
        /// What it can wait for, such as an allocator's lock.
        dependency: &'static str,
        /// Whether its own mechanism returns by a finite logical deadline.
        /// Running it elsewhere, or timing it from outside, does not make it so.
        finite_deadline: bool,
    },
}

/// Whether a destruction or release can panic or end the process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Failure {
    /// It can neither panic nor end the process.
    Never,
    /// It can panic.
    MayPanic,
    /// It can end the process.
    MayEndProcess,
    /// It can panic or end the process.
    MayPanicOrEndProcess,
}

/// The contexts an allocation domain may be called from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Contexts {
    /// Any thread, concurrently.
    AnyThread,
    /// One caller at a time; a concurrent or reentrant call is refused, never
    /// unsound.
    OneAtATime,
    /// Initialization only.
    SetupOnly,
    /// As the named record states.
    Named(&'static str),
}

/// The requests an allocation domain accepts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RequestLimits {
    /// The largest request the contract accepts before refusing; `None` means
    /// only `Layout`'s own limit and the domain's remaining capacity.
    pub max_size: Option<usize>,
    /// The largest alignment it honours; `None` means every power of two that
    /// `Layout` allows.
    pub max_alignment: Option<usize>,
    /// Whether a zero-size request is accepted.
    pub zero_size: bool,
}

impl RequestLimits {
    /// Limits of `Layout` alone, with zero-size requests accepted.
    #[must_use]
    pub const fn layout_only() -> Self {
        Self {
            max_size: None,
            max_alignment: None,
            zero_size: true,
        }
    }

    /// These limits with a largest accepted request.
    #[must_use]
    pub const fn with_max_size(mut self, max_size: usize) -> Self {
        self.max_size = Some(max_size);
        self
    }

    /// These limits with a largest honoured alignment.
    #[must_use]
    pub const fn with_max_alignment(mut self, max_alignment: usize) -> Self {
        self.max_alignment = Some(max_alignment);
        self
    }
}

/// What happens to released memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Retention {
    /// Released memory may be reissued by later acquisitions.
    Reused,
    /// Released memory is retained for the life of the process, never reissued.
    RetainedForever,
}

/// How growth and shrink behave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Resizing {
    /// Growth and shrink take a fresh reservation and copy, and release the old
    /// block as [`Retention`] states. Either can be refused at exhaustion.
    FreshReservation,
    /// Growth and shrink may complete in place or move, as the contract states.
    InPlaceOrMove,
    /// The domain does not resize; an attempt is refused.
    NotSupported,
}

/// An allocation domain's resource and failure policy, or the policy one
/// contributor (a wire in one direction, or a binding on one route) follows
/// when it allocates (`req~ssr-heap-declared~3`).
///
/// Construct it with [`Self::undeclared`] and state each known fact with the
/// `with_*` methods; every fact left alone stays unknown, naming what is
/// missing. A contributor's policy may name the provider policy it allocates
/// through ([`Self::through`]), and a provider's policy may name the provider
/// it allocates through in turn. Route reports follow that whole chain and show
/// each provider on it as its own contributor, once, so a contradiction or an
/// unknown two links away is never lost; a chain that links back to a provider
/// it already reached ends there, so a cyclic chain of statics is reported in
/// full and terminates ([`RouteReport::contributors`](super::RouteReport::contributors)).
/// A provider policy with no `provider` link is the end of its chain: it
/// declares that it allocates through no other provider.
///
/// Equality compares the linked provider by address and `Debug` prints only
/// its domain, so neither recurses.
///
/// Declare a provider's policy as a `static` and link it by reference: route
/// reports identify a provider by the address a policy links, so a `const`
/// copied at each use would count as a distinct provider each time.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct ResourcePolicy {
    /// The allocation domain, by name. Two domains with equal names are not
    /// assumed to be one.
    pub domain: &'static str,
    /// The requests the domain accepts.
    pub requests: PolicyFact<RequestLimits>,
    /// What exhaustion does.
    pub exhaustion: PolicyFact<Exhaustion>,
    /// Whether an acquisition can wait, and for what.
    pub acquisition: PolicyFact<Waiting>,
    /// Whether a release can wait, for what, and whether it returns by a
    /// finite logical deadline.
    pub release: PolicyFact<ReleaseWaiting>,
    /// Whether a destruction or release can panic or end the process.
    pub failure: PolicyFact<Failure>,
    /// The contexts it may be called from.
    pub contexts: PolicyFact<Contexts>,
    /// What happens to released memory.
    pub retention: PolicyFact<Retention>,
    /// How growth and shrink behave.
    pub resizing: PolicyFact<Resizing>,
    /// The provider policy this policy allocates through, if it names one.
    pub provider: Option<&'static ResourcePolicy>,
    /// Where the maintainer keeps the supporting material. Not evidence.
    pub record: &'static str,
}

impl ResourcePolicy {
    /// A policy for `domain` that states nothing yet: every fact is unknown,
    /// naming `missing` as what is missing to state it.
    #[must_use]
    pub const fn undeclared(domain: &'static str, missing: &'static str) -> Self {
        Self {
            domain,
            requests: PolicyFact::Unknown(missing),
            exhaustion: PolicyFact::Unknown(missing),
            acquisition: PolicyFact::Unknown(missing),
            release: PolicyFact::Unknown(missing),
            failure: PolicyFact::Unknown(missing),
            contexts: PolicyFact::Unknown(missing),
            retention: PolicyFact::Unknown(missing),
            resizing: PolicyFact::Unknown(missing),
            provider: None,
            record: "",
        }
    }

    /// States the requests the domain accepts.
    #[must_use]
    pub const fn with_requests(mut self, requests: RequestLimits) -> Self {
        self.requests = PolicyFact::Stated(requests);
        self
    }

    /// States what exhaustion does.
    #[must_use]
    pub const fn with_exhaustion(mut self, exhaustion: Exhaustion) -> Self {
        self.exhaustion = PolicyFact::Stated(exhaustion);
        self
    }

    /// States whether an acquisition can wait.
    #[must_use]
    pub const fn with_acquisition(mut self, acquisition: Waiting) -> Self {
        self.acquisition = PolicyFact::Stated(acquisition);
        self
    }

    /// States whether a release can wait.
    #[must_use]
    pub const fn with_release(mut self, release: ReleaseWaiting) -> Self {
        self.release = PolicyFact::Stated(release);
        self
    }

    /// States whether a destruction or release can panic or end the process.
    #[must_use]
    pub const fn with_failure(mut self, failure: Failure) -> Self {
        self.failure = PolicyFact::Stated(failure);
        self
    }

    /// States the contexts it may be called from.
    #[must_use]
    pub const fn with_contexts(mut self, contexts: Contexts) -> Self {
        self.contexts = PolicyFact::Stated(contexts);
        self
    }

    /// States what happens to released memory.
    #[must_use]
    pub const fn with_retention(mut self, retention: Retention) -> Self {
        self.retention = PolicyFact::Stated(retention);
        self
    }

    /// States how growth and shrink behave.
    #[must_use]
    pub const fn with_resizing(mut self, resizing: Resizing) -> Self {
        self.resizing = PolicyFact::Stated(resizing);
        self
    }

    /// Names the provider policy this policy allocates through.
    #[must_use]
    pub const fn through(mut self, provider: &'static ResourcePolicy) -> Self {
        self.provider = Some(provider);
        self
    }

    /// Names where the supporting material is kept. Not evidence.
    #[must_use]
    pub const fn with_record(mut self, record: &'static str) -> Self {
        self.record = record;
        self
    }

    /// What this policy's own facts state about `guarantee`: at most
    /// [`GuaranteeState::Declared`], a [`GuaranteeState::Contradicted`] where a
    /// stated fact shows it violated, and [`GuaranteeState::Unestablished`]
    /// where the fact is unknown. The linked provider is not consulted; it is
    /// its own contributor. Reads only this value: no allocation, callback or
    /// panic.
    #[must_use]
    pub fn state(&self, guarantee: ValueGuarantee) -> GuaranteeState {
        self.state_with_missing(guarantee).0
    }

    /// As [`Self::state`], with what is missing where the fact is unknown.
    pub(crate) fn state_with_missing(
        &self,
        guarantee: ValueGuarantee,
    ) -> (GuaranteeState, Option<&'static str>) {
        match guarantee {
            ValueGuarantee::NoPanicDestruction => match self.failure {
                PolicyFact::Stated(Failure::Never) => (GuaranteeState::Declared, None),
                PolicyFact::Stated(Failure::MayPanic) => (
                    GuaranteeState::Contradicted("a destruction or release can panic"),
                    None,
                ),
                PolicyFact::Stated(Failure::MayEndProcess) => (
                    GuaranteeState::Contradicted("a destruction or release can end the process"),
                    None,
                ),
                PolicyFact::Stated(Failure::MayPanicOrEndProcess) => (
                    GuaranteeState::Contradicted(
                        "a destruction or release can panic or end the process",
                    ),
                    None,
                ),
                PolicyFact::Unknown(missing) => (GuaranteeState::Unestablished, Some(missing)),
            },
            ValueGuarantee::NonWaitingRelease => match self.release {
                PolicyFact::Stated(ReleaseWaiting::Never) => (GuaranteeState::Declared, None),
                PolicyFact::Stated(ReleaseWaiting::MayWait { dependency, .. }) => {
                    (GuaranteeState::Contradicted(dependency), None)
                }
                PolicyFact::Unknown(missing) => (GuaranteeState::Unestablished, Some(missing)),
            },
            ValueGuarantee::NonWaitingAcquisition => match self.acquisition {
                PolicyFact::Stated(Waiting::Never) => (GuaranteeState::Declared, None),
                PolicyFact::Stated(Waiting::MayWait(dependency)) => {
                    (GuaranteeState::Contradicted(dependency), None)
                }
                PolicyFact::Unknown(missing) => (GuaranteeState::Unestablished, Some(missing)),
            },
            ValueGuarantee::RecoverableAllocation => match self.exhaustion {
                PolicyFact::Stated(Exhaustion::Refused) => (GuaranteeState::Declared, None),
                PolicyFact::Stated(Exhaustion::EndsProcess) => (
                    GuaranteeState::Contradicted("exhaustion can end the process"),
                    None,
                ),
                PolicyFact::Stated(Exhaustion::Panics) => {
                    (GuaranteeState::Contradicted("exhaustion can panic"), None)
                }
                PolicyFact::Stated(Exhaustion::PanicsOrEndsProcess) => (
                    GuaranteeState::Contradicted("exhaustion can panic or end the process"),
                    None,
                ),
                PolicyFact::Unknown(missing) => (GuaranteeState::Unestablished, Some(missing)),
            },
        }
    }
}

impl fmt::Debug for ResourcePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourcePolicy")
            .field("domain", &self.domain)
            .field("requests", &self.requests)
            .field("exhaustion", &self.exhaustion)
            .field("acquisition", &self.acquisition)
            .field("release", &self.release)
            .field("failure", &self.failure)
            .field("contexts", &self.contexts)
            .field("retention", &self.retention)
            .field("resizing", &self.resizing)
            // The provider's domain only: never recurse into a linked chain.
            .field("provider", &self.provider.map(|provider| provider.domain))
            .field("record", &self.record)
            .finish()
    }
}

impl PartialEq for ResourcePolicy {
    fn eq(&self, other: &Self) -> bool {
        let same_provider = match (self.provider, other.provider) {
            (None, None) => true,
            (Some(left), Some(right)) => core::ptr::eq(left, right),
            _ => false,
        };
        same_provider
            && self.domain == other.domain
            && self.requests == other.requests
            && self.exhaustion == other.exhaustion
            && self.acquisition == other.acquisition
            && self.release == other.release
            && self.failure == other.failure
            && self.contexts == other.contexts
            && self.retention == other.retention
            && self.resizing == other.resizing
            && self.record == other.record
    }
}

impl Eq for ResourcePolicy {}

/// How a binding releases what a route's retained frames and loans hold
/// (`req~ssr-binding-frame-drop~5`), as the binding declares it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameRelease {
    /// Dropping a frame or loan releases what it holds inline, on the drop's
    /// own path.
    Inline {
        /// Whether that release can wait. The only wait a drop may meet is one
        /// inside a declared allocation domain, on a serialized route that
        /// admits the binding's allocation; a native route admits none.
        wait: PolicyFact<Waiting>,
        /// Whether that release can panic or end the process. A native route
        /// admits neither: setup refuses a native route whose binding states
        /// either, and reports an unknown fact as unestablished.
        failure: PolicyFact<Failure>,
    },
    /// The drop hands the retained owner, without waiting, to the binding's
    /// deferred return, which releases it later as pending cleanup. Pending
    /// cleanup must be isolated (`req~ssr-release-lease-drop~4`) whatever the
    /// route requires; this revision cannot establish that isolation, so setup
    /// refuses such a route by name.
    Deferred {
        /// What the deferred return can wait for, such as a port's lock.
        dependency: &'static str,
    },
}

/// A binding's declaration, for one prepared route, of how it releases the
/// route's frames and loans and which policy its own allocation follows.
///
/// Returned through [`PreparedRoute::with_resources`](super::PreparedRoute::with_resources).
/// A binding that supplies none leaves both unknown; the route is still
/// admitted for ordinary use, and its report shows the binding as undeclared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct BindingResources {
    /// How frames and loans are released.
    pub release: FrameRelease,
    /// The policy the binding's own allocation follows on this route, when its
    /// heap class admits allocation.
    pub allocation: Option<&'static ResourcePolicy>,
    /// Where the maintainer keeps the supporting material. Not evidence.
    pub record: &'static str,
}

impl BindingResources {
    /// A declaration of how frames and loans are released, with no
    /// allocation policy.
    #[must_use]
    pub const fn new(release: FrameRelease) -> Self {
        Self {
            release,
            allocation: None,
            record: "",
        }
    }

    /// This declaration with the policy of the binding's own allocation.
    #[must_use]
    pub const fn with_allocation(mut self, allocation: &'static ResourcePolicy) -> Self {
        self.allocation = Some(allocation);
        self
    }

    /// This declaration with the location of its supporting material.
    #[must_use]
    pub const fn with_record(mut self, record: &'static str) -> Self {
        self.record = record;
        self
    }
}
