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

//! Refusals: fixed-size at runtime, and naming the route during initialization.
//!
//! `SendError`, [`ReceiveError`] and [`CallError`] are `Copy` and carry no heap
//! data, so reporting a refused send cannot touch the heap. `up-rust` converts
//! only [`StartupError`], from initialization, into a `UStatus`.

use core::fmt;

use super::qos::QosSetting;
use super::SendError;
use crate::frame::header::UFrameHeaderError;
use crate::memory;
use crate::uattributes::UMessageType;
use crate::ucode::UCode;
use crate::uri::UUri;
use crate::wire::WireError;

/// Which way a route carries frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteDirection {
    /// The route sends frames.
    Send,
    /// The route receives frames.
    Receive,
}

/// Names one route in a refusal or report. Fixed size: URIs are inline.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteName {
    /// Direction of the route.
    pub direction: RouteDirection,
    /// Message kind, or `None` for a carrier route that forwards every kind.
    pub kind: Option<UMessageType>,
    /// Source URI or source filter.
    pub source: UUri,
    /// Sink URI or sink filter.
    pub sink: Option<UUri>,
}

impl fmt::Display for RouteName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {:?} {}", self.direction, self.kind, self.source)?;
        if let Some(sink) = &self.sink {
            write!(f, " -> {sink}")?;
        }
        Ok(())
    }
}

/// A refusal raised during initialization, naming the offending route.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StartupError {
    /// A strict policy refused initialization, with an actionable diagnosis.
    Strict {
        /// Route, or None for a transport-wide finding.
        route: Option<RouteName>,
        /// Stable rule identifier.
        rule: &'static str,
        /// Normative requirement identifier.
        requirement: &'static str,
        /// What the integrator must change.
        fix: &'static str,
    },
    /// A route's wire would need the heap in runtime mode.
    RouteNeedsHeapAtRuntime {
        /// The refused route.
        route: RouteName,
        /// The wire's named reason.
        wire: &'static str,
    },
    /// The route required a value guarantee that is not established for its
    /// decoded values (`req~ssr-heap-slot-types~3`). Ordinary use, without the
    /// requirement, is unaffected; a declaration or label never establishes a
    /// guarantee.
    ///
    /// Refused before the role takes anything (PAIR-05): before its wire is
    /// placed, before any binding preparation and before any decoded value
    /// exists, so a `try_build` returns the builder and its wire and the setup
    /// stays usable. Already done by then: the wire's `describe`, each wire's
    /// `cleanup_declaration` for a type with drop glue, and the placement of
    /// those declarations, which stay in startup memory; an earlier
    /// `also_wire` keeps its placed wires. A `RegionSource` asked for growth
    /// and a wire's callbacks may run first; a panic there unwinds.
    ValueGuaranteeRefused {
        /// The refused route.
        route: RouteName,
        /// The decoded type.
        value_type: &'static str,
        /// The required guarantee.
        guarantee: super::report::ValueGuarantee,
        /// What is known about it instead.
        state: super::report::GuaranteeState,
    },
    /// A wire's cleanup declaration does not match the route it was asked for:
    /// it names another decoded type or another wire. Refused before the role
    /// takes anything, as [`Self::ValueGuaranteeRefused`]. Declarations are
    /// read and placed in wire order, so this can stop partway with the
    /// earlier wires' declarations retained in startup memory; an inconsistent
    /// declaration cannot be reported.
    CleanupDeclarationInvalid {
        /// The refused route.
        route: RouteName,
        /// The decoded type.
        value_type: &'static str,
        /// The wire whose declaration is inconsistent.
        wire: &'static str,
        /// What does not match.
        reason: &'static str,
    },
    /// A native or mixed route would decode a type with drop glue. Such routes
    /// admit only decoded types without drop glue: a sufficient restriction for
    /// the native no-runtime-heap/free/panic rule, because the SDK cannot
    /// establish what an arbitrary destructor does. Drop glue is not itself
    /// heap use. Refused before the role takes anything, and before any
    /// cleanup declaration is read.
    NativeValueNeedsDrop {
        /// The refused route.
        route: RouteName,
        /// The decoded type.
        value_type: &'static str,
    },
    /// The route required a guarantee for the whole route
    /// (`require_route_guarantee`) that is not established for it
    /// (`req~ssr-heap-guarantees~1`). Names the contributor that blocks it.
    ///
    /// A route guarantee is established only by evidence that a supported
    /// configuration package, or an explicit extension with evidence of its
    /// own, binds to the message type, every wire and direction, the binding,
    /// each provider and its dependencies, the build and the contexts. This
    /// revision has none, so every such request is refused, before the role or
    /// carrier takes anything: a `try_build` returns the builder and its wire,
    /// and the setup stays usable. Ordinary use, without the requirement, is
    /// unaffected.
    RouteGuaranteeRefused {
        /// The refused route.
        route: RouteName,
        /// The required guarantee.
        guarantee: super::report::ValueGuarantee,
        /// The contributor for which it is not established.
        contributor: super::report::Contributor,
        /// What is known about it for that contributor.
        state: super::report::GuaranteeState,
    },
    /// The binding declared a frame release that setup cannot admit on this
    /// route (`req~ssr-binding-frame-drop~5`, `req~ssr-release-lease-drop~4`):
    /// a deferred return, whose pending cleanup this revision cannot establish
    /// to be isolated, on any route whatever it requires; or, on a native
    /// route, a release stated to wait, panic or end the process. An unknown
    /// fact is reported, not refused. Refused after the binding's `prepare_route`,
    /// before the route takes any frame or owner; that preparation has no
    /// rollback, so the setup must then be discarded.
    BindingReleaseRefused {
        /// The refused route.
        route: RouteName,
        /// The binding.
        binding: &'static str,
        /// Why.
        reason: &'static str,
    },
    /// A route's middleware needs a waiver that was not given.
    MiddlewareHeapNeedsWaiver {
        /// The refused route.
        route: RouteName,
        /// The permit's identifier.
        permit: &'static str,
    },
    /// A waiver was rejected.
    WaiverRefused {
        /// The waiver's identifier.
        waiver: &'static str,
        /// Why it was refused.
        problem: &'static str,
    },
    /// The transport cannot honor the route's QoS. Never silently downgraded.
    QosNotHonored {
        /// The refused route.
        route: RouteName,
        /// The setting that cannot be honored.
        setting: QosSetting,
        /// The value asked for.
        requested: u32,
        /// The most the binding can do; 0 where the setting is unsupported.
        available: u32,
    },
    /// The role requires lending and this transport copies at handoff (R16).
    LendingRequired {
        /// The refused route.
        route: RouteName,
    },
    /// A native route on a handoff transport (R20: no silent fallback).
    NativeNeedsLending {
        /// The refused route.
        route: RouteName,
    },
    /// A native or mixed route needs an execution-context backend governing
    /// this SDK instance, so that its native work can refuse nested SDK work
    /// (R5-01), and none can govern here. An incomplete configuration, refused
    /// before the binding prepared the route: install a backend
    /// (`platform::context::install_execution_contexts`) and set up again.
    ExecutionContextsUnavailable {
        /// The refused route.
        route: RouteName,
        /// Why no backend can govern.
        reason: &'static str,
    },
    /// The transport does not carry this envelope.
    EnvelopeNotAccepted {
        /// The refused route.
        route: RouteName,
    },
    /// The transport carries one encoding per route, and several were listed.
    SingleEncodingOnly {
        /// The refused route.
        route: RouteName,
    },
    /// Two wires of one type on a route: `publish_using::<W>` could not pick.
    DuplicateWireType {
        /// The refused route.
        route: RouteName,
    },
    /// The route's reservation exceeds what the transport carries.
    FrameTooLarge {
        /// The refused route.
        route: RouteName,
        /// The route's largest frame.
        requested: usize,
        /// The transport's largest frame.
        maximum: usize,
    },
    /// A wire with no size bound and no `.max_payload` on this route.
    PayloadUnbounded {
        /// The refused route.
        route: RouteName,
    },
    /// A variable-size wire on a binding that cannot carry a short payload.
    TruncationNotSupported {
        /// The refused route.
        route: RouteName,
    },
    /// A server on a binding that declares clients at setup, built without `.clients(..)`.
    ClientsRequired {
        /// The refused route.
        route: RouteName,
    },
    /// A carrier route was refused, naming the route, the binding and the reason.
    CarrierRefused {
        /// The refused route.
        route: RouteName,
        /// The binding that was asked.
        binding: &'static str,
        /// Why: an SDK rule or the binding's own reason.
        reason: &'static str,
    },
    /// Deployment configuration or a route declaration was refused (R43).
    InvalidConfig(&'static str),
    /// The binding refused during setup.
    Binding {
        /// The binding.
        binding: &'static str,
        /// The binding's reason.
        reason: &'static str,
    },
    /// A role was activated against a runtime other than the one it was set up on.
    WrongTransport,
    /// Exact deadline admission failure; an optional initialization join error
    /// is retained alongside the primary refusal.
    DeadlineTiming {
        /// Missing or mismatched timing prerequisite.
        gap: super::TimingGap,
        /// Retained initialization cleanup error, if cleanup also failed.
        cleanup_code: Option<i32>,
    },
    /// Actual pthread preparation failure, preserving any secondary attribute or
    /// join cleanup error and an underlying startup-memory refusal.
    DeadlineWorker {
        /// Backend operation that failed during initialization.
        operation: &'static str,
        /// Error code returned by that operation.
        code: i32,
        /// Error from cleaning up worker attributes, if any.
        attribute_cleanup: Option<i32>,
        /// Error from joining the initialization worker, if any.
        join_cleanup: Option<i32>,
        /// Associated startup memory reservation failure, if any.
        memory: Option<memory::StartupError>,
    },
    /// Setup needed a clock reading and the read failed, so setup is refused
    /// rather than continued on a time that is not known.
    ///
    /// Returned where a setup step's contract requires a reading: the read
    /// that starts a monitored route's first deadline gap, the read that
    /// times the native deadline worker's readiness wait, and the wall-clock
    /// read that starts a send route's message IDs (`failure: None`). A setup
    /// step that needs no reading is not refused for an unreadable clock.
    ClockUnavailable {
        /// The setup read that failed.
        operation: &'static str,
        /// Why the monotonic clock could not be used: the backend's failed
        /// read, or a reading earlier than one the element already held. `None`
        /// when the clock that could not be read is the wall clock.
        failure: Option<crate::platform::ClockFailure>,
    },
    /// Startup memory or a fixed table.
    Memory(memory::StartupError),
}

impl From<memory::StartupError> for StartupError {
    fn from(value: memory::StartupError) -> Self {
        Self::Memory(value)
    }
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Strict { route, rule, requirement, fix } => {
                if let Some(route) = route { write!(f, "route {route}: ")?; }
                write!(f, "strict {rule} ({requirement}): {fix}")
            }
            Self::RouteNeedsHeapAtRuntime { route, wire } => {
                write!(f, "route {route}: wire {wire} needs the heap at runtime")
            }
            Self::ValueGuaranteeRefused { route, value_type, guarantee, state } => write!(
                f,
                "route {route}: required {guarantee} for decoded {value_type} is not available: {state}"
            ),
            Self::CleanupDeclarationInvalid { route, value_type, wire, reason } => write!(
                f,
                "route {route}: wire {wire}'s cleanup declaration for decoded {value_type} is inconsistent: {reason}"
            ),
            Self::NativeValueNeedsDrop { route, value_type } => write!(
                f,
                "route {route}: decoded {value_type} has drop glue; a native or mixed route admits only \
                 decoded types without drop glue"
            ),
            Self::RouteGuaranteeRefused { route, guarantee, contributor, state } => write!(
                f,
                "route {route}: required {guarantee} for the whole route is not established for {contributor}: {state}"
            ),
            Self::BindingReleaseRefused { route, binding, reason } => {
                write!(f, "route {route}: binding {binding}'s frame release is refused: {reason}")
            }
            Self::MiddlewareHeapNeedsWaiver { route, permit } => write!(
                f,
                "route {route}: middleware permit {permit} needs a named waiver; add `.with_waiver(..)`"
            ),
            Self::WaiverRefused { waiver, problem } => write!(f, "waiver {waiver}: {problem}"),
            Self::QosNotHonored {
                route,
                setting,
                requested,
                available,
            } => write!(
                f,
                "route {route}: the transport cannot honor {setting}: requested {requested}, available {available}"
            ),
            Self::LendingRequired { route } => write!(
                f,
                "route {route}: the role requires lending, and this transport copies at handoff"
            ),
            Self::ExecutionContextsUnavailable { route, reason } => {
                write!(f, "native route {route} needs an execution-context backend: {reason}")
            }
            Self::NativeNeedsLending { route } => {
                write!(f, "route {route}: native carriage needs a lending transport")
            }
            Self::EnvelopeNotAccepted { route } => {
                write!(f, "route {route}: the transport does not carry this envelope")
            }
            Self::SingleEncodingOnly { route } => {
                write!(f, "route {route}: the transport carries a single declared encoding per route")
            }
            Self::DuplicateWireType { route } => write!(
                f,
                "route {route}: two wires of one type; `publish_using` could not choose"
            ),
            Self::FrameTooLarge {
                route,
                requested,
                maximum,
            } => write!(
                f,
                "route {route}: frame of {requested} bytes exceeds transport maximum {maximum}"
            ),
            Self::PayloadUnbounded { route } => write!(
                f,
                "route {route}: the wire has no size bound; set `.max_payload(n)`"
            ),
            Self::TruncationNotSupported { route } => write!(
                f,
                "route {route}: this binding cannot carry a payload shorter than its loan; use an exact-size wire"
            ),
            Self::ClientsRequired { route } => write!(
                f,
                "route {route}: this binding declares clients at setup; add `.clients(..)` from deployment data"
            ),
            Self::CarrierRefused {
                route,
                binding,
                reason,
            } => write!(f, "carrier route {route} on {binding}: {reason}"),
            Self::InvalidConfig(reason) => write!(f, "invalid configuration: {reason}"),
            Self::Binding { binding, reason } => write!(f, "transport {binding}: {reason}"),
            Self::WrongTransport => f.write_str("activation against a different transport"),
            Self::DeadlineTiming { gap, cleanup_code } =>
                write!(f, "deadline admission: {gap:?}; cleanup: {cleanup_code:?}"),
            Self::DeadlineWorker { operation, code, attribute_cleanup, join_cleanup, memory } =>
                write!(f, "deadline worker {operation}: {code}; attribute cleanup: {attribute_cleanup:?}; join cleanup: {join_cleanup:?}; memory: {memory:?}"),
            Self::ClockUnavailable { operation, failure } =>
                write!(f, "clock unavailable for {operation}; failure: {failure:?}"),
            Self::Memory(error) => write!(f, "{error}"),
        }
    }
}

impl StartupError {
    /// The uProtocol status code for this refusal. Heap-free.
    #[must_use]
    pub fn code(&self) -> UCode {
        match self {
            Self::DeadlineTiming { .. } => UCode::FailedPrecondition,
            Self::DeadlineWorker { .. } => UCode::Internal,
            Self::ClockUnavailable { .. } => UCode::Unavailable,
            Self::Memory(_) => UCode::ResourceExhausted,
            Self::WrongTransport
            | Self::Strict { .. }
            | Self::ExecutionContextsUnavailable { .. } => UCode::FailedPrecondition,
            Self::Binding { .. } => UCode::Internal,
            Self::RouteNeedsHeapAtRuntime { .. }
            | Self::ValueGuaranteeRefused { .. }
            | Self::CleanupDeclarationInvalid { .. }
            | Self::NativeValueNeedsDrop { .. }
            | Self::RouteGuaranteeRefused { .. }
            | Self::BindingReleaseRefused { .. }
            | Self::MiddlewareHeapNeedsWaiver { .. }
            | Self::WaiverRefused { .. }
            | Self::QosNotHonored { .. }
            | Self::LendingRequired { .. }
            | Self::NativeNeedsLending { .. }
            | Self::EnvelopeNotAccepted { .. }
            | Self::SingleEncodingOnly { .. }
            | Self::DuplicateWireType { .. }
            | Self::FrameTooLarge { .. }
            | Self::PayloadUnbounded { .. }
            | Self::TruncationNotSupported { .. }
            | Self::ClientsRequired { .. }
            | Self::CarrierRefused { .. }
            | Self::InvalidConfig(_) => UCode::InvalidArgument,
        }
    }
}

impl core::error::Error for StartupError {}

/// Why an inbound frame was not accepted. Reported to the delivering binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReceiveError {
    /// This pool incarnation retired. Held frames and calls remain valid.
    PoolRetired,
    /// The inbound route index is unknown.
    UnknownRoute,
    /// Every startup slot of the route is in use.
    SlotsExhausted,
    /// The frame does not fit the route's receive slots.
    TooLarge,
    /// Header validation failed.
    Header(UFrameHeaderError),
    /// The frame's addressing or kind does not belong on this route.
    WrongRoute,
    /// The frame's payload encoding is not in the route's closed set.
    UnknownEncoding(u32),
    /// The wire could not decode the payload.
    Wire(WireError),
    /// The sender is an earlier incarnation of a peer.
    StalePeer,
    /// The route's fixed peer table is full.
    PeerTableFull,
    /// A response matched no outstanding call. It may be late or duplicated.
    ///
    /// Also returned when the read of the call's deadline clock as the
    /// response was being accepted failed, or gave a reading earlier than one
    /// the transport's clock guard holds: the outstanding call the response
    /// matched, if any, then ended, and its poll gives
    /// [`CallError::TimedOut`].
    NoMatchingCall,
    /// The route is not ready for this delivery form.
    Unsupported(&'static str),
    /// The frame's time-to-live expired before it could be processed.
    Expired,
    /// The wall clock could not be read, so expiry cannot be judged (fail closed).
    ClockUnavailable,
    /// The caller holds every lease the route reserved. Drop one and try again.
    MaxHeldExceeded,
    /// A request came from a client outside the deployment's `.clients(..)` list.
    UnknownClient,
    /// Called from caller code that the SDK is running inside native work: a
    /// serialized or carrier receive there would pull, decode or end owned
    /// values, which the native rule forbids (R5-01). Nothing was taken; the
    /// frames stay queued. Receive from outside that native operation.
    InsideNativeWork,
}

impl fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRoute => f.write_str("unknown inbound route"),
            Self::PoolRetired => f.write_str("pool incarnation retired"),
            Self::SlotsExhausted => f.write_str("every receive slot is in use"),
            Self::TooLarge => f.write_str("the frame exceeds the receive slot"),
            Self::Header(error) => write!(f, "{error}"),
            Self::WrongRoute => f.write_str("frame does not match its route"),
            Self::UnknownEncoding(encoding) => {
                write!(
                    f,
                    "payload encoding {encoding} is not admitted on this route"
                )
            }
            Self::Wire(error) => write!(f, "payload could not be decoded: {error}"),
            Self::StalePeer => f.write_str("frame is from a stale peer incarnation"),
            Self::PeerTableFull => f.write_str("the route's peer table is full"),
            Self::NoMatchingCall => f.write_str("no outstanding call matches this response"),
            Self::Unsupported(reason) => write!(f, "route cannot accept this delivery: {reason}"),
            Self::Expired => f.write_str("the message expired before it could be processed"),
            Self::ClockUnavailable => {
                f.write_str("the wall clock could not be read to judge expiry")
            }
            Self::MaxHeldExceeded => f.write_str("every lease of this route is in use"),
            Self::UnknownClient => f.write_str("the request came from an undeclared client"),
            Self::InsideNativeWork => {
                f.write_str("a serialized or carrier receive was refused inside native SDK work")
            }
        }
    }
}

impl core::error::Error for ReceiveError {}

/// A failed RPC call. Fixed size; the slot is reclaimed when the call is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallError {
    /// A local call-table invariant failed before the request was sent.
    /// This is neither capacity exhaustion nor a response from the peer.
    InternalState,
    /// This pool incarnation retired. Held frames and calls remain valid.
    PoolRetired,
    /// Every call slot of this client is reserved.
    SlotsExhausted,
    /// The request could not be sent.
    NotSent(SendError),
    /// The call ended before a response to it was complete: its deadline
    /// passed, or a read of its deadline clock failed or gave a reading
    /// earlier than one the transport's clock guard holds (at a poll, in a
    /// service pass for its response route, or as a response to it was being
    /// accepted).
    TimedOut,
    /// The server restarted while this call was outstanding.
    PeerRestarted,
    /// The transport reported the server gone.
    PeerLost,
    /// The server answered with a failure status.
    Rejected(UCode),
    /// The response could not be decoded.
    Decode(WireError),
    /// The response exceeds the reservation made for it at setup.
    ResponseTooLarge,
    /// The response carried an encoding outside the admitted set.
    UnknownEncoding,
    /// The response was already taken.
    AlreadyTaken,
    /// Called from caller code that the SDK is running inside native work: a
    /// serialized call's invoke or poll there would encode, pull or decode,
    /// which the native rule forbids (R5-01). Nothing was reserved, sent or
    /// taken; an existing call keeps its response for a later poll.
    InsideNativeWork,
}

impl CallError {
    /// The uProtocol status code for this failure. Heap-free.
    #[must_use]
    pub fn code(&self) -> UCode {
        match self {
            Self::InternalState => UCode::Internal,
            Self::PoolRetired => UCode::FailedPrecondition,
            Self::SlotsExhausted | Self::ResponseTooLarge => UCode::ResourceExhausted,
            Self::NotSent(refusal) => refusal.code(),
            Self::TimedOut => UCode::DeadlineExceeded,
            Self::PeerRestarted | Self::PeerLost => UCode::Unavailable,
            Self::Rejected(code) => *code,
            Self::Decode(_) | Self::UnknownEncoding => UCode::InvalidArgument,
            Self::AlreadyTaken | Self::InsideNativeWork => UCode::FailedPrecondition,
        }
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InternalState => f.write_str("local call-table invariant failed before send"),
            Self::PoolRetired => f.write_str("pool incarnation retired"),
            Self::SlotsExhausted => f.write_str("every call slot is in use"),
            Self::NotSent(refusal) => write!(f, "request was not sent: {refusal}"),
            Self::TimedOut => f.write_str("the call timed out"),
            Self::PeerRestarted => f.write_str("the server restarted"),
            Self::PeerLost => f.write_str("the server is gone"),
            Self::Rejected(code) => write!(f, "the server replied with {code:?}"),
            Self::Decode(error) => write!(f, "the response could not be decoded: {error}"),
            Self::ResponseTooLarge => f.write_str("the response exceeds its reservation"),
            Self::UnknownEncoding => {
                f.write_str("the response used an encoding that is not admitted")
            }
            Self::AlreadyTaken => f.write_str("the response was already taken"),
            Self::InsideNativeWork => {
                f.write_str("a serialized call operation was refused inside native SDK work")
            }
        }
    }
}

impl core::error::Error for CallError {}

/// Header refusals convert into receive refusals.
impl From<UFrameHeaderError> for ReceiveError {
    fn from(error: UFrameHeaderError) -> Self {
        Self::Header(error)
    }
}

impl From<super::PoolError> for ReceiveError {
    fn from(error: super::PoolError) -> Self {
        match error {
            super::PoolError::Full => Self::SlotsExhausted,
            super::PoolError::PoolRetired => Self::PoolRetired,
        }
    }
}
impl From<super::PoolError> for super::SendError {
    fn from(error: super::PoolError) -> Self {
        match error {
            super::PoolError::Full => Self::SlotsExhausted,
            super::PoolError::PoolRetired => Self::PoolRetired,
        }
    }
}
impl From<super::PoolError> for CallError {
    fn from(error: super::PoolError) -> Self {
        match error {
            super::PoolError::Full => Self::SlotsExhausted,
            super::PoolError::PoolRetired => Self::PoolRetired,
        }
    }
}

/// What happened to an input a refused setup attempt was given
/// (`req~ssr-mode-init-failure~4`). Exactly one applies; it is the one that
/// happened, never a possibility.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum InputDisposition {
    /// Handed back untouched, inside the returned refusal. Not a rollback:
    /// callbacks into it that ran keep their effects.
    Returned,
    /// Kept in startup memory for the rest of the process, never dropped. Not
    /// returned.
    Retained,
    /// Destroyed once by setup on the refusing path, after its destructor (if
    /// any) ran to completion. A destructor that panicked is not a completed
    /// destruction: that unwinds, the attempt records nothing, and
    /// `TransportSetup::last_refusal` keeps describing the previous completed
    /// refusal.
    Destroyed,
}

/// Whether a setup can go on after a refusal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SetupUsability {
    /// Further routes and `enter_runtime` remain available.
    Usable,
    /// A binding preparation has no rollback: the setup refuses further routes
    /// and `enter_runtime` ("incomplete route admission"); discard it and start
    /// a new one.
    MustDiscard,
}

/// What one refused setup attempt actually did (PAIR-05): the disposition of
/// its input, the partial effects it left and whether the setup is usable.
/// Fixed-size, computed when the attempt completes.
///
/// Each record describes exactly one attempt (R4-03). An attempt started from
/// caller code inside another attempt — a wire, binding, provider or destructor
/// callback that builds another role on the same setup — has its own facts and
/// its own record, and never changes the enclosing attempt's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct SetupDisposition {
    /// The attempt's input: a role's wire (with its builder), or the value a
    /// `try_` call was given.
    pub input: InputDisposition,
    /// Whether the binding's `prepare_route` ran in this attempt. Its effects
    /// have no rollback.
    pub binding_prepared: bool,
    /// Whether this attempt seeded decoded values and then destroyed them, once
    /// each, on its refusing path. Their destructors ran to completion.
    pub values_destroyed: bool,
    /// Whether the setup could go on when the attempt completed, read from the
    /// setup then, after any caller code the attempt ran. An attempt that
    /// completes inside another attempt whose binding preparation is still
    /// unfinished reports [`SetupUsability::MustDiscard`]; that enclosing
    /// attempt's own completion decides whether the setup stays so.
    pub setup: SetupUsability,
}

impl SetupDisposition {
    /// An attempt that returned its input before taking or preparing anything.
    pub(crate) const RETURNED: Self = Self {
        input: InputDisposition::Returned,
        binding_prepared: false,
        values_destroyed: false,
        setup: SetupUsability::Usable,
    };
}

/// A refused setup call that hands the caller's input back without running
/// its destructor.
///
/// Returned by the `try_` setup calls ([`TransportSetup::try_lending_on`](super::TransportSetup::try_lending_on),
/// [`TransportSetup::try_handoff_on`](super::TransportSetup::try_handoff_on),
/// `LocalTransportSetup::try_new_in` and a role builder's `try_also_wire`).
/// They reserve every slot before they take ownership, so an ordinary `Result`
/// refusal never runs the input's destructor and never moves it into startup
/// memory. Returning it is not a rollback:
///
/// - Callbacks into the input that ran before the refusal, such as a
///   binding's `recover_predecessor` (which takes `&mut self`), `name` and
///   `capabilities`, or a wire's `describe`, keep whatever effects they had,
///   including on the returned value itself.
/// - Startup memory reserved before the refusal stays consumed and is never
///   reissued; for `try_also_wire` on a receiving role this includes the wire
///   set, which the returned builder keeps placed.
/// - A panic in caller or provider code, such as one of those callbacks or a
///   `RegionSource` asked for growth while slots are reserved, is not a
///   refusal: it unwinds, and the unwinding frame drops what it holds,
///   running the input's destructor.
/// - Once a `TransportSetup` call has taken the binding it no longer refuses,
///   but it still calls
///   [`PlatformInit::runtime`](crate::platform::PlatformInit::runtime); a
///   panic there leaves the binding permanently placed, neither returned nor
///   destroyed.
pub struct SetupRefused<V, E = StartupError> {
    error: E,
    value: V,
}

impl<V, E> SetupRefused<V, E> {
    pub(crate) const fn new(error: E, value: V) -> Self {
        Self { error, value }
    }

    /// The refusal.
    #[must_use]
    pub fn error(&self) -> &E {
        &self.error
    }

    /// Returns the untouched input.
    #[must_use]
    pub fn into_value(self) -> V {
        self.value
    }

    /// Returns the refusal and the untouched input.
    #[must_use]
    pub fn into_parts(self) -> (E, V) {
        (self.error, self.value)
    }

    /// Returns the refusal and drops the input here. Dropping runs the input's
    /// own destructor: ordinary destruction of a caller value, with no bounded
    /// or no-panic promise from the SDK.
    #[must_use]
    pub fn into_error(self) -> E {
        self.error
    }

    /// What this attempt did: the input is returned, and nothing was prepared,
    /// seeded or left unusable. Startup memory reserved before the refusal
    /// stays consumed, as the type documentation says.
    #[must_use]
    pub fn disposition(&self) -> SetupDisposition {
        SetupDisposition::RETURNED
    }
}

impl<V, E: fmt::Debug> fmt::Debug for SetupRefused<V, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupRefused")
            .field("error", &self.error)
            .field("value", &core::any::type_name::<V>())
            .finish()
    }
}

impl<V, E: fmt::Display> fmt::Display for SetupRefused<V, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}; the {} was returned untouched",
            self.error,
            core::any::type_name::<V>()
        )
    }
}

/// A refused role `try_build`, with what the attempt took
/// ([`Self::disposition`], PAIR-05).
///
/// A refusal before the role's wire is placed returns the builder, wire
/// included, so no destructor runs: a whole-route requirement
/// ([`StartupError::RouteGuaranteeRefused`], before any caller code runs), a
/// deferred `also_wire` refusal, the wire's own description, a value-scope
/// refusal ([`StartupError::ValueGuaranteeRefused`],
/// [`StartupError::CleanupDeclarationInvalid`],
/// [`StartupError::NativeValueNeedsDrop`]) or no startup memory for the wire.
/// Returning it is not a rollback: the builder keeps what it already placed,
/// such as a receiving role's wire set and extra wires, and the wire's
/// `describe` has run.
///
/// Once the wire is placed it stays in startup memory for the rest of the
/// process and is never dropped; a later refusal returns no builder. Its
/// partial effects stay: consumed startup memory, route identifiers and, once
/// the binding's `prepare_route` has run, a binding-prepared route with no
/// rollback, after which the setup refuses further routes and `enter_runtime`
/// until it is discarded. A binding release the route cannot admit
/// ([`StartupError::BindingReleaseRefused`]) is such a late refusal. A panic
/// in a wire, binding or `RegionSource` callback is not a refusal: it
/// unwinds, and drops the builder and wire only if they were not yet placed.
pub struct BuildRefused<B> {
    error: StartupError,
    builder: Option<B>,
    disposition: SetupDisposition,
}

impl<B> BuildRefused<B> {
    pub(crate) const fn returned(error: StartupError, builder: B) -> Self {
        Self {
            error,
            builder: Some(builder),
            disposition: SetupDisposition::RETURNED,
        }
    }

    /// Whether the builder, wire included, comes back with this refusal.
    pub(crate) fn builder_returned(&self) -> bool {
        self.builder.is_some()
    }

    /// The same refusal with the attempt's observed disposition.
    pub(crate) fn with_disposition(mut self, disposition: SetupDisposition) -> Self {
        self.disposition = disposition;
        self
    }

    /// What this attempt did (PAIR-05): whether the wire came back with the
    /// builder or stays in startup memory, whether the binding was prepared,
    /// whether seeded values were destroyed, and whether the setup is usable.
    #[must_use]
    pub fn disposition(&self) -> SetupDisposition {
        self.disposition
    }

    /// The refusal.
    #[must_use]
    pub fn error(&self) -> &StartupError {
        &self.error
    }

    /// The returned builder, when the refusal came before the wire was placed.
    /// It keeps anything it had already placed; see the type documentation.
    #[must_use]
    pub fn into_builder(self) -> Option<B> {
        self.builder
    }

    /// The refusal and the builder, as [`Self::into_builder`].
    #[must_use]
    pub fn into_parts(self) -> (StartupError, Option<B>) {
        (self.error, self.builder)
    }

    /// Returns the refusal and drops a returned builder here, running its
    /// wire's destructor: ordinary destruction, with no bounded or no-panic
    /// promise from the SDK.
    #[must_use]
    pub fn into_error(self) -> StartupError {
        self.error
    }
}

/// The disposition a refusal after the wire was placed starts with, before
/// the role observes its setup: the wire is retained.
const RETAINED: SetupDisposition = SetupDisposition {
    input: InputDisposition::Retained,
    binding_prepared: false,
    values_destroyed: false,
    setup: SetupUsability::Usable,
};

impl<B> From<StartupError> for BuildRefused<B> {
    /// A refusal after the wire was placed: no builder comes back.
    fn from(error: StartupError) -> Self {
        Self {
            error,
            builder: None,
            disposition: RETAINED,
        }
    }
}

impl<B> From<crate::memory::StartupError> for BuildRefused<B> {
    fn from(error: crate::memory::StartupError) -> Self {
        Self {
            error: StartupError::Memory(error),
            builder: None,
            disposition: RETAINED,
        }
    }
}

impl<B> fmt::Debug for BuildRefused<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuildRefused")
            .field("error", &self.error)
            .field("builder_returned", &self.builder.is_some())
            .field("disposition", &self.disposition)
            .finish()
    }
}

impl<B> fmt::Display for BuildRefused<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.builder.is_some() {
            write!(
                f,
                "{}; the builder and its wire were returned untouched",
                self.error
            )
        } else {
            write!(f, "{}; the placed wire stays in startup memory", self.error)
        }
    }
}
