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

//! Receive dispatch: startup slots, fixed-size decode and retained frames.
//!
//! One [`TypedInbound`] per receive route. Slots are `depth + max_held + 1`.
//! A free list holds free slots and a ready queue holds queued ones, both private
//! to the crate; a slot held by an application lease is in neither, so it can
//! never be evicted.
//! Frames are decoded into permanently reserved `T` slots, or, for a native route,
//! the retained frame itself is kept and borrowed through a checked typed view.

use crate::platform::atomic::{AtomicU32, Ordering};
use crate::platform::context::{self, NativeScope};
use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::{self, MaybeUninit};
use core::ops::Deref;
use core::time::Duration;

use super::binding::{
    copy_frame, BindingRoute, InboundFrame, PayloadBytes, PeerLossOutcome, PeerRef, ReplyToken,
    StaticHeader,
};
use super::envelope::{AdmittedWire, Envelope, ParsedFrame};
use super::error::{ReceiveError, RouteName, StartupError};
use super::frame::RetainedFrame;
use super::mode::TransportShared;
use super::qos::{Overflow, Qos};
use super::report::{add, Counters, RouteId, RouteReport};
use super::slots::{ByteSlots, FreeIndices, ReadyOffer, ReadyQueue};
use super::wake::RouteWake;
use crate::frame::header::{HeaderLimits, RxHeader};
use crate::payload::loan::borrow_checked;
use crate::payload::stable::StablePayload;
use crate::platform::{ClockFailure, Monotonic};
use crate::uattributes::UMessageType;
use crate::uri::UUri;
use crate::wire::{Encoded, InPlace, RuntimeHeap, Wire, WireError, WireMode, WirePayloadIdentity};

/// A fixed table of the peers seen on one route.
#[doc(hidden)]
pub struct PeerTable {
    metadata: super::metadata::PeerMetadata,
}

impl fmt::Debug for PeerTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerTable").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[doc(hidden)]
pub enum PeerAdmission {
    /// The binding gave no identity.
    Unchecked,
    /// The peer is known at this incarnation, or is new.
    Current,
    /// The peer came back with a higher incarnation.
    Restarted,
}

impl PeerTable {
    /// Places the fixed full-identity table in startup memory.
    /// # Errors
    /// Refuses insufficient startup memory. The target image owns exclusion.
    pub fn new_in(
        memory: &crate::memory::StartupMemory,
        max_peers: usize,
    ) -> Result<Self, crate::memory::StartupError> {
        Ok(Self {
            metadata: super::metadata::PeerMetadata::new_in(memory, max_peers)?,
        })
    }
    /// Classifies a full peer incarnation before any payload slot is claimed.
    /// # Errors
    /// Returns StalePeer or genuine PeerTableFull, never observer saturation.
    pub fn admit(&self, peer: PeerRef) -> Result<PeerAdmission, ReceiveError> {
        self.metadata.admit(peer)
    }
    /// Compatibility notification: removes only this exact nonzero identity.
    /// Use `forget_exact` when the caller must observe whether anything was removed.
    /// Unknown identities are not wildcards.
    pub fn forget(&self, peer: PeerRef) {
        let _ = self.forget_exact(peer);
    }
    /// Removes only this exact nonzero identity in one metadata region.
    /// Returns whether that entry was removed. Unknown identities are not wildcards.
    #[must_use]
    pub fn forget_exact(&self, peer: PeerRef) -> bool {
        self.metadata.forget(peer)
    }
    /// Records an event and reports whether this operation advanced a known peer.
    pub fn admit_event(&self, peer: PeerRef) -> bool {
        matches!(self.admit(peer), Ok(PeerAdmission::Restarted))
    }
    /// Returns the full highest incarnation in one table scan.
    #[must_use]
    pub fn latest(&self) -> u64 {
        self.metadata.latest()
    }
    /// Copies the sole fully identified peer, or `PeerRef::UNKNOWN` when empty,
    /// ambiguous or not yet at a nonzero incarnation. No arbitrary peer is selected.
    /// The copy may immediately become stale; it confers no lifetime, actual
    /// delivery-destination, loss-notification or storage authority. RpcClient
    /// does not use this observation to bind a call to a send destination.
    #[must_use]
    pub fn single_peer(&self) -> PeerRef {
        self.metadata.single_peer()
    }
    /// Test hook for a first sighting at zero incarnation.
    #[doc(hidden)]
    #[cfg(up_rust_test_hooks)]
    pub fn __claim_first_entry(&self, peer: u64) {
        let _ = self.admit(PeerRef {
            peer,
            incarnation: 0,
        });
    }
}

// The monitor lives in separately allocated, exclusively armed startup storage.
use super::deadline_timing::DeadlineSlot;

/// A non-zero time-to-live in whole milliseconds, rounded up. A truncated
/// sub-millisecond TTL would reach the zero `UUID::is_expired_at` reads as
/// "never expires", and fail open (M1).
pub(crate) fn ttl_millis(ttl: Duration) -> u32 {
    u32::try_from(ttl.as_nanos().div_ceil(1_000_000)).unwrap_or(u32::MAX)
}

/// Which kind of SDK pass a delivery runs in (CALLBACK-002, R5-01).
///
/// `Own`: a route's own path, such as one call's poll of its own route or an
/// owner's drop, in the context of whoever made that call. Hooks of a serialized
/// route's cells run inline, and an owned value or binding frame may be
/// released there under the route's policy. A native or mixed route's cells
/// record instead of running a hook (`RouteWake::wake_route`); its cleanup runs
/// no caller code (native release, no drop glue, no hook) and stays inline.
/// `Shared`: a pass that serves more than one route (the transport-wide pump),
/// or a binding report (`RuntimePort`), from whatever context. It runs no caller
/// hook (requests are recorded for later delivery, a peer restart's failed calls
/// included) and leaves cleanup that would run caller code due for the route's
/// own next operation. Beside a native response route the pump serves native
/// response routes only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pass {
    Own,
    Shared,
}

/// Addressing and admission shared by every kind of inbound route.
pub(crate) struct RxCommon {
    pub(crate) name: &'static RouteName,
    pub(crate) id: RouteId,
    pub(crate) binding_route: BindingRoute,
    pub(crate) kind: Option<UMessageType>,
    pub(crate) source_filter: UUri,
    pub(crate) sink_filter: Option<UUri>,
    /// The deployment's clients, on a server's request route. Empty means every
    /// source is admitted. Checked before a frame can claim a peer entry (H1).
    pub(crate) clients: &'static [UUri],
    pub(crate) envelope: Envelope,
    pub(crate) admitted: &'static [AdmittedWire],
    pub(crate) limits: HeaderLimits,
    pub(crate) peers: PeerTable,
    pub(crate) counters: Counters,
    pub(crate) qos: Qos,
    pub(crate) heap: RuntimeHeap,
    pub(crate) deviations: &'static [&'static super::Deviation],
    pub(crate) shared: &'static TransportShared,
    pub(crate) monitor: DeadlineSlot,
    pub(crate) wake: RouteWake,
    /// The binding's per-route release and allocation declaration, from
    /// `prepare_route`; reported, never relied on.
    pub(crate) binding_resources: Option<&'static super::BindingResources>,
}

impl RxCommon {
    /// Builds the part shared by subscribers and RPC receive routes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        name: &'static RouteName,
        id: RouteId,
        binding_route: BindingRoute,
        kind: Option<UMessageType>,
        source_filter: UUri,
        sink_filter: Option<UUri>,
        clients: &'static [UUri],
        envelope: Envelope,
        admitted: &'static [AdmittedWire],
        limits: HeaderLimits,
        peers: PeerTable,
        qos: Qos,
        heap: RuntimeHeap,
        deviations: &'static [&'static super::Deviation],
        shared: &'static TransportShared,
    ) -> Self {
        let common = Self {
            name,
            id,
            binding_route,
            kind,
            source_filter,
            sink_filter,
            clients,
            envelope,
            admitted,
            limits,
            peers,
            counters: Counters::default(),
            qos,
            heap,
            deviations,
            shared,
            monitor: DeadlineSlot::new(),
            wake: RouteWake::new(),
            binding_resources: None,
        };
        // The route's class is fixed by its admitted wires, here at setup and
        // before the route can be reached at runtime (R5-01).
        if common.carries_native() {
            common.wake.mark_native();
        }
        common
    }

    /// Whether this route carries native payloads, wholly or as a mixed route:
    /// whether the native rule binds it (`req~ssr-heap-none~3`). A fixed setup
    /// fact read from the admitted wires; no declaration enters it.
    pub(crate) fn carries_native(&self) -> bool {
        self.admitted
            .iter()
            .any(|wire| wire.native_type_token.is_some())
    }

    /// This route state with the binding's declaration for the route.
    pub(crate) fn with_binding_resources(
        mut self,
        resources: Option<&'static super::BindingResources>,
    ) -> Self {
        self.binding_resources = resources;
        self
    }

    /// Filters a parsed frame by kind and address, then admits its peer.
    pub(crate) fn admit_addressing(
        &self,
        parsed: &ParsedFrame<'_>,
        peer: PeerRef,
    ) -> Result<PeerAdmission, ReceiveError> {
        let header = &parsed.header;
        let sink_matches = match (&self.sink_filter, &header.sink) {
            (None, None) => true,
            (Some(filter), Some(actual)) => filter.matches(actual),
            (None, Some(_)) | (Some(_), None) => false,
        };
        if self.kind.is_some_and(|kind| kind != header.kind)
            || !self.source_filter.matches(&header.source)
            || !sink_matches
        {
            add(&self.counters.refused);
            return Err(ReceiveError::WrongRoute);
        }
        // Before the peer table: a stranger must cost no entry (H1).
        if !self.clients.is_empty()
            && !self
                .clients
                .iter()
                .any(|known| known.matches(&header.source))
        {
            add(&self.counters.unknown_client);
            return Err(ReceiveError::UnknownClient);
        }
        self.peers.admit(peer).inspect_err(|refusal| {
            if matches!(refusal, ReceiveError::StalePeer) {
                add(&self.counters.stale_peer);
            } else {
                add(&self.counters.refused);
            }
        })
    }

    /// Selects the admitted wire that matches the frame's payload identity.
    pub(crate) fn wire_index(&self, parsed: &ParsedFrame<'_>) -> Result<usize, ReceiveError> {
        let header = &parsed.header;
        let unknown = |encoding: u32| {
            add(&self.counters.refused);
            ReceiveError::UnknownEncoding(encoding)
        };
        let matches = |wire: &AdmittedWire| {
            Some(wire.encoding) == header.payload_encoding
                && wire.native_type_token == header.native_type_token
        };
        match parsed.matched {
            Some(index) => match self.admitted.get(index) {
                Some(wire) if matches(wire) => Ok(index),
                _ => Err(unknown(header.payload_encoding.map_or(0, |e| e.id()))),
            },
            None => self
                .admitted
                .iter()
                .position(matches)
                .ok_or_else(|| unknown(header.payload_encoding.map_or(0, |e| e.id()))),
        }
    }

    /// Wakes every waiter on this route, on one of its own paths: the hook runs
    /// inline on a serialized route and is recorded on a native or mixed one
    /// (`RouteWake::wake_route`). The SDK-owned signal is notified either way.
    pub(crate) fn wake_waiters(&self) {
        self.wake.wake_route();
        self.shared.notify();
    }

    /// The owned-interrupt form of wake_waiters: the SDK-owned signal
    /// notification runs now, while the installed async hook is only recorded
    /// (RouteWake::defer) for later ordinary-context delivery. Invokes no
    /// caller-provided hook or binding code.
    pub(crate) fn defer_wake_waiters(&self) {
        self.wake.defer();
        self.shared.notify();
    }

    /// Ordinary-context delivery of a deferred hook wake for this route;
    /// whether one ran.
    pub(crate) fn run_deferred_wake(&self) -> bool {
        self.wake.run_deferred()
    }

    /// Wakes this route's waiters on a route-own path (inline hook), or in a
    /// shared pass records the hook request instead (CALLBACK-002). Either way
    /// the SDK-owned transport signal is notified.
    pub(crate) fn wake_waiters_in(&self, pass: Pass) {
        match pass {
            Pass::Own => self.wake_waiters(),
            Pass::Shared => self.defer_wake_waiters(),
        }
    }

    /// Whether this route records a deferred hook wake. Invokes no hook.
    pub(crate) fn deferred_wake_pending(&self) -> bool {
        self.wake.deferred_pending()
    }

    /// R56/D7 queue arrival, before SDK parse/TTL/admission or overflow refusal.
    /// A pull binding calls RuntimePort::arrived at its real queue boundary;
    /// taking a frame and a readability hint are not arrival evidence.
    // [impl->req~ssr-qos-deadline~3]
    pub(crate) fn queue_arrived(&self, sampled: Monotonic) {
        self.monitor
            .arrival(sampled.0, &self.counters.deadline_missed);
        // Unconditional after the wrapper: successful rearm may return false.
        // The full report is already committed; the legacy mirror and wake
        // remain separate visibility/J obligations. No second counter add.
        self.shared.notify_deadline_service();
        self.shared.notify();
    }

    pub(crate) fn queue_arrival_sample_missing(&self) {
        self.monitor.sample_missing();
        // Wake only after the protected record borrow has ended. Platform and
        // binding callbacks never execute inside the metadata exclusion interval.
        self.shared.notify_deadline_service();
        self.shared.notify();
    }

    /// A read of the clock for this route's deadline check failed or stepped
    /// back (`cause`): the deadline service's read for the route in a pass, or
    /// the receive path's read in `check_deadline`. So this route's deadline
    /// check is not made on an unknown time. Latches the route's sticky
    /// `missing_sample` health fact through its monitor, as a missing arrival
    /// sample does (a route without a monitor latches nothing). When this
    /// call is the one that sets that fact (it was not yet set), it notifies
    /// the transport's signal, so that the route's waiters recheck and can
    /// read it. A route without a monitor, or whose fact is already set, has
    /// nothing new to report and notifies nothing. As the fact is sticky,
    /// this sink notifies at most once for each route, however often the
    /// route's reads fail: a caller loop that receives and then waits gets at
    /// most that one notification per route from its own receives.
    ///
    /// It never notifies the deadline service's signal, inside a pass or
    /// outside one: inside a pass the deadline service is the code that is
    /// running, and it plans on the failure itself, so a notification would
    /// only make it run again, and a clock that keeps failing would keep it
    /// running.
    pub(crate) fn clock_failed(&self, cause: ClockFailure) {
        let set = self.monitor.sample_missing();
        // The cause ends here. The route's record holds the sticky health
        // fact only, not why the read failed; this is the one place where a
        // count or report of the failure can take it.
        let _ = cause;
        // After the record's borrow has ended, as for the sinks above.
        if set {
            self.shared.notify();
        }
    }

    pub(crate) fn check_deadline_at(&self, sampled: Monotonic) -> bool {
        self.monitor
            .check(sampled.0, &self.counters.deadline_missed)
    }

    /// The receive path's deadline check of this route: reads the clock
    /// through the transport's guard and checks the route's monitor with that
    /// reading, as `check_deadline_at` does; returns whether that check
    /// counted a miss. When the read fails or steps back, no check is made and
    /// the cause goes to `clock_failed`; this then returns `false`.
    pub(crate) fn check_deadline(&self) -> bool {
        match self.shared.clock_guard().read(self.shared.platform) {
            Ok(sampled) => self.check_deadline_at(sampled),
            Err(cause) => {
                self.clock_failed(cause);
                false
            }
        }
    }

    /// Whether the frame's time-to-live has passed. Refuses and counts when the
    /// clock cannot be read (fail closed: an unknown expiry is not processed).
    pub(crate) fn check_ttl(&self, header: &RxHeader<'_>) -> Result<(), ReceiveError> {
        let Some(ttl) = header.ttl else {
            return Ok(());
        };
        if ttl.is_zero() {
            return Ok(());
        }
        let Some(now) = self.shared.platform.unix_time_ms() else {
            add(&self.counters.clock_unavailable);
            return Err(ReceiveError::ClockUnavailable);
        };
        if header.id.is_expired_at(ttl_millis(ttl), u128::from(now)) {
            add(&self.counters.expired);
            return Err(ReceiveError::Expired);
        }
        Ok(())
    }

    /// Fixed report of this route.
    pub(crate) fn report(
        &self,
        slots: usize,
        slot_len: usize,
        allocation: super::report::RouteAllocation,
    ) -> RouteReport {
        RouteReport {
            allocation,
            route: self.name,
            id: self.id,
            send_mode: None,
            slots,
            slot_len,
            envelope: self.envelope,
            qos: self.qos,
            heap: self.heap,
            native_payload: self
                .admitted
                .iter()
                .any(|wire| wire.native_type_token.is_some()),
            deviations: self.deviations,
            lifetime_policy: self.shared.lifetime_policy(),
            deadline_timing: self.monitor.get().map_or_else(
                || {
                    super::deadline_timing::DeadlineTimingReport::pending(
                        self.qos.deadline.duration(),
                    )
                },
                |armed| armed.report,
            ),
            binding_resources: self.binding_resources,
        }
    }
}

/// Non-owning raw extent. It grants no access permission or lifetime extension.
/// Moving an inline owner can invalidate it; persistent views require final placement.
///
/// A retained frame's metadata and payload can live in separate allocations, so
/// no single base pointer can describe both.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ByteRange {
    pub(crate) start: *const u8,
    pub(crate) len: usize,
}

impl ByteRange {
    /// # Safety-usable invariant
    /// Records exactly bytes' pointer/length with original provenance. It remains
    /// dereferenceable only while that allocation/owner stays alive, unmoved and
    /// immutably borrowed; this raw value does not preserve that borrow itself.
    pub(crate) fn of(bytes: &[u8]) -> Self {
        Self {
            start: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
    /// # Safety
    /// Caller must prove start is nonnull/aligned even for len0, and len bytes
    /// form one live allocation of initialized u8, <=isize::MAX without wrap.
    /// For all of 'a, the owner must stay at its captured address and keep that
    /// range immutable/live; no move, release, destruction, mutable access or
    /// reuse may invalidate it. The result borrows only those exact bytes.
    pub(crate) unsafe fn as_slice<'a>(self) -> &'a [u8] {
        // SAFETY: the explicit caller contract supplies each from_raw_parts
        // obligation (including zero length) for exactly the chosen lifetime'a.
        unsafe { core::slice::from_raw_parts(self.start, self.len) }
    }
}

/// A frame's byte views, destined for its slot's metadata.
struct SlotViews {
    text: (Option<ByteRange>, Option<ByteRange>),
    payload: Option<ByteRange>,
}

/// What a slot remembers about the frame it holds. Copied here at delivery, so
/// `&self` accessors never touch the owner.
struct SlotMeta {
    header: StaticHeader,
    // Safety invariant: ranges belong to this RX-owner's final frame/fixed
    // region, with valid initialized immutable extents through every lease borrow.
    token: Option<ByteRange>,
    // Safety invariant: same RX-owner range contract as token.
    traceparent: Option<ByteRange>,
    // Safety invariant: same RX-owner range contract as token, or absent.
    payload: Option<ByteRange>,
    peer: PeerRef,
    reply: ReplyToken,
    // Safety invariant: while this meta is live, true pairs with exactly one
    // initialized RetainedFrame in the same RxSlot; false pairs with no live F.
    retained: bool,
    // Safety invariant: on an `RxKind::Encoded` route, from the moment this
    // meta is written until this tenure's take begins, `pending` is below
    // `NOT_PENDING` and names the admitted wire whose decode the tenure owes;
    // from the start of that take it is `NOT_PENDING`. On an `RxKind::InPlace`
    // route it is always `NOT_PENDING`. While it is not `NOT_PENDING`, this
    // tenure has neither initialized nor replaced the slot's value.
    pending: u16,
}

/// `SlotMeta::pending` when no decode is owed: an in-place frame, or an encoded
/// frame whose take has begun.
const NOT_PENDING: u16 = u16::MAX;

struct RxSlot {
    // Safety invariant: initialized only for a prepared/published payload owner;
    // ranges belong to that owner's fixed byte storage or final retained frame.
    meta: UnsafeCell<MaybeUninit<SlotMeta>>,
    // Safety invariant: initialized exactly when live meta.retained is true
    // (or during exclusive preparation before meta is written). Never moved or
    // accessed by owner callbacks after publication; destructor completes first.
    frame: UnsafeCell<MaybeUninit<RetainedFrame>>,
}

/// One admitted wire for a typed route.
pub(crate) struct TypedWire<T: 'static> {
    pub(crate) type_id: core::any::TypeId,
    pub(crate) wire: &'static dyn Wire<T>,
    pub(crate) info: crate::wire::WireInfo,
}

impl<T> Clone for TypedWire<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for TypedWire<T> {}

/// What a receive route does with frames.
#[derive(Clone, Copy)]
pub(crate) enum RxKind<T: 'static> {
    /// Decode into a startup slot through one of the admitted wires.
    Encoded { wires: &'static [TypedWire<T>] },
    /// Keep the retained frame and borrow it, checked.
    InPlace { identity: WirePayloadIdentity },
}

/// A receive route for messages of type `T`.
pub struct TypedInbound<T: 'static, M: WireMode = Encoded> {
    pub(crate) common: RxCommon,
    kind: RxKind<T>,
    // Safety invariant: encoded slots are valid/vacant as tracked by DecodedSlot;
    // only the current producer/releaser may mutate. Published Received leases
    // read an initialized value. InPlace has no decoded values/accessors.
    values: &'static [super::decoded::DecodedSlot<T>],
    // Safety invariant: RX-owner: free, ready and slots have equal capacity.
    // One raw pool obligation is held by producer, queue, or Received. Initialized
    // meta is published before transfer; retained=true means one live frame at
    // its final address. Meta's ranges remain immutable until all lease borrows
    // end, then frame destruction completes before the pool obligation returns.
    slots: &'static [RxSlot],
    /// Per-slot copy of the whole frame, on a handoff route.
    frames: Option<ByteSlots>,
    /// Per-slot copy of the token and traceparent, on a lending encoded route,
    /// whose frame goes back as soon as it is decoded.
    text: Option<ByteSlots>,
    free: FreeIndices,
    ready: ReadyQueue,
    /// Existing DropNewest/Wait receive/decode credits, including in-flight pulls.
    /// DropOldest membership/occupancy is authoritative only in ready.root.
    queued: AtomicU32,
    /// Leases currently held by the application, and leases whose release is
    /// due (R5-01): a due lease keeps its credit until it is released.
    held: AtomicU32,
    // A hint, not a safety premise: how many slots are release-due. Raised
    // before a slot is marked and lowered by whoever claims it, so a claimant
    // that saw the mark never lowers it below zero; a scan skipped on zero can
    // only defer a release to a later opportunity.
    due: AtomicU32,
    max_held: u32,
    depth: u32,
    overflow: Overflow,
    native: bool,
    // Setup's value admission for `T`, decided before any value was seeded:
    // every wire's decode class and own declaration, the value class and the
    // requested guarantees, for the route report.
    allocation: super::report::RouteAllocation,
    _mode: PhantomData<fn() -> M>,
}

/// Unpublished receive owner. Its seed cleanup cannot outlive installation or
/// coexist with a usable route handle: callers get reports until install consumes
/// the guard, and the route reference is returned only after seed ownership moves.
pub(crate) struct PreparedInbound<T: 'static, M: WireMode> {
    route: &'static TypedInbound<T, M>,
    seeds: Option<super::decoded::InitialValues<T>>,
}

impl<T: Send + Sync + 'static, M: WireMode> PreparedInbound<T, M> {
    pub(crate) fn report(&self) -> RouteReport {
        self.route.report()
    }

    /// # Safety-usable invariant
    /// On success adds the complete route and consumes seed cleanup before a
    /// usable route handle escapes. add_rx has no fallible step after installing
    /// the dispatch entry. On error the route was not installed and seeds remain
    /// solely owned by this wrapper; its Drop clears them before returning.
    pub(crate) fn install(
        self,
        setup: &super::mode::TransportSetup,
    ) -> Result<&'static TypedInbound<T, M>, StartupError> {
        setup.add_rx(self.route)?;
        if let Some(seeds) = self.seeds {
            seeds.commit();
            setup.note_seeds_committed();
        }
        Ok(self.route)
    }
}

impl<T: 'static, M: WireMode> fmt::Debug for TypedInbound<T, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedInbound")
            .field("route", self.common.name)
            .finish_non_exhaustive()
    }
}

// SAFETY: slots and values are reachable only through the index that a producer
// popped from `free` or a consumer popped from `ready`, so each is used by one
// owner at a time. DecodedSlot flags and values are mutated only under that
// unique slot obligation; free/ready transfer uses the existing Release/Acquire
// protocol. Setup seeds are hidden until their guard commits. `T: Send + Sync`
// covers moving and sharing values across threads. The retained frames are `Send` by the `Frame` contract and are never
// shared by reference.
unsafe impl<T: Send + Sync, M: WireMode> Send for TypedInbound<T, M> {}
// SAFETY: see `Send`.
unsafe impl<T: Send + Sync, M: WireMode> Sync for TypedInbound<T, M> {}

impl<T: Send + Sync + 'static, M: WireMode> TypedInbound<T, M> {
    /// Reserves everything a receive route needs. `wire_for_init` seeds each
    /// encoded value; its cleanup remains guarded until route installation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn place(
        memory: &crate::memory::StartupMemory,
        common: RxCommon,
        kind: RxKind<T>,
        depth: usize,
        max_held: usize,
        frame_len: usize,
        text_len: usize,
        native: bool,
        wire_for_init: Option<&'static dyn Wire<T>>,
        decision: super::decoded::ValueDecision<T>,
        seeded: &core::cell::Cell<bool>,
    ) -> Result<PreparedInbound<T, M>, StartupError> {
        // [impl->req~ssr-heap-slot-types~2] partial: value admission was
        // decided, and an unavailable requested guarantee refused by name,
        // before the role took its wire (`decide_values`, PAIR-05). Here only
        // the report's wire list is placed for that decision, before this
        // route's slot tables, decoded-value storage and frame buffers and
        // before any value is seeded.
        let encoded: &[TypedWire<T>] = match &kind {
            RxKind::Encoded { wires } => wires,
            RxKind::InPlace { .. } => &[],
        };
        let admitted = super::decoded::place_values::<T>(memory, encoded, decision)?;
        let count = depth.saturating_add(max_held).saturating_add(1);
        let slot_count = u32::try_from(count).map_err(|_| {
            StartupError::Memory(crate::memory::StartupError::MemoryExhausted {
                requested: count,
                remaining: 0,
            })
        })?;
        let free = FreeIndices::new_in(memory, count)?.with_policy(common.shared.lifetime_policy());
        let ready = ReadyQueue::new_in(memory, slot_count, depth as u32, max_held)?;
        let mut slots = memory.fixed_vec::<RxSlot>(count)?;
        for _ in 0..count {
            slots.push(RxSlot {
                meta: UnsafeCell::new(MaybeUninit::uninit()),
                frame: UnsafeCell::new(MaybeUninit::uninit()),
            })?;
        }
        let seeds = wire_for_init
            .map(|wire| super::decoded::initialize_noting(memory, wire, count, &admitted, seeded))
            .transpose()?;
        let values = seeds.as_ref().map_or(&[][..], |seeds| seeds.slots());
        let frames = if frame_len == 0 {
            None
        } else {
            Some(ByteSlots::new_in(memory, count, frame_len)?)
        };
        let text = if text_len == 0 {
            None
        } else {
            Some(ByteSlots::new_in(memory, count, text_len)?)
        };
        let overflow = common.qos.overflow;
        let route = memory.place(Self {
            common,
            kind,
            values,
            slots: slots.into_static_slice(),
            frames,
            text,
            free,
            ready,
            queued: AtomicU32::new(0),
            held: AtomicU32::new(0),
            due: AtomicU32::new(0),
            max_held: u32::try_from(max_held).unwrap_or(u32::MAX),
            depth: u32::try_from(depth).unwrap_or(u32::MAX),
            overflow,
            native,
            allocation: admitted.allocation(),
            _mode: PhantomData,
        })?;
        Ok(PreparedInbound {
            route: &*route,
            seeds,
        })
    }

    /// Acquires actual payload storage. Full is the existing pool's exact
    /// all-leased observation, distinct from unread-depth overflow. Preparation
    /// never destroys an unread owner merely to speculate on a new frame.
    /// # Safety-usable invariant
    /// Ok transfers FreeIndices.pop's unique index obligation for this route;
    /// RX-owner geometry makes it in range of slots/values/byte regions.
    fn claim_slot(&'static self) -> Result<u32, ReceiveError> {
        match self.free.pop() {
            Ok(index) => Ok(index),
            Err(super::PoolError::PoolRetired) => Err(ReceiveError::PoolRetired),
            Err(super::PoolError::Full) => {
                add(&self.common.counters.slots_exhausted);
                Err(ReceiveError::SlotsExhausted)
            }
        }
    }

    /// Reserves queue depth for `DropNewest` and `Wait`, counting a refusal: a
    /// dropped frame under `DropNewest`, and under `Wait` backpressure (`busy`),
    /// since the sender keeps the frame and retries.
    fn reserve_depth(&self) -> bool {
        if self.try_reserve_depth() {
            return true;
        }
        if matches!(self.overflow, Overflow::Wait { .. }) {
            add(&self.common.counters.busy);
        } else {
            add(&self.common.counters.dropped_newest);
        }
        false
    }

    /// Reserves queue depth, counting nothing. An admission with a compare-exchange,
    /// confirmed with a read-modify-write before refusing, so a stale read never
    /// refuses a frame there is room for.
    fn try_reserve_depth(&self) -> bool {
        loop {
            let queued = self.queued.load(Ordering::Acquire);
            if queued < self.depth {
                if self
                    .queued
                    .compare_exchange_weak(
                        queued,
                        queued.wrapping_add(1),
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    return true;
                }
                continue;
            }
            // Full by a plain read. Confirm against the newest value.
            if self.queued.fetch_add(0, Ordering::AcqRel) >= self.depth {
                return false;
            }
        }
    }

    /// Returns a slot to the pool, dropping any retained frame it held, and the
    /// decoded value only if this tenure decoded one.
    /// # Safety
    /// Caller owns RX-owner's initialized index exclusively with no live views.
    /// Drop completes the retained owner and any owned decoded value before
    /// consuming the one pool obligation; unwind keeps that index withheld.
    #[allow(
        clippy::unnecessary_operation,
        reason = "The redundant braces are inside unsafe code, which is not edited for a style lint"
    )]
    unsafe fn release_slot(&self, index: u32) {
        // SAFETY: RX-owner and the caller's unique initialized index prove meta's
        // assume_init_ref and retained frame's assume_init_drop. No callback can
        // obtain this index before free.push; if Drop unwinds the index is not
        // returned. DecodedSlot::clear receives the same unique index after every
        // value borrow ended; its flag excludes a second owned-value destructor.
        // A tenure whose decode is still owed never touched the value
        // (`SlotMeta::pending`'s safety invariant), so it is left for the slot's
        // next decode, as a seed is.
        // Completed cleanup and no live views discharge push's contract.
        unsafe {
            let mut decoded = true;
            if let Some(slot) = self.slots.get(index as usize) {
                // SAFETY: the caller owns `index` (popped from `ready` or a dropping
                // lease), and its meta was written before it was published. Both
                // fields are copied out; no meta borrow survives the frame drop.
                let (pending, retained) = {
                    let meta = (*slot.meta.get()).assume_init_ref();
                    (meta.pending, meta.retained)
                };
                decoded = pending == NOT_PENDING;
                if retained {
                    // SAFETY: as above; a retained slot holds an initialized frame,
                    // and this is the only drop of it. The index is released after.
                    {
                        (*slot.frame.get()).assume_init_drop()
                    };
                }
            }
            if decoded {
                if let Some(value) = self.values.get(index as usize) {
                    value.clear();
                }
            }
            self.free.push(index);
        }
    }

    /// Commits the incoming owner and any exact overflow victim together.
    /// No payload/meta access follows publication: another caller may already
    /// have consumed, returned and reused the incoming slot. Waiters are woken
    /// in a pass of the given kind: inline on an own path, recorded otherwise.
    /// # Safety
    /// Caller uniquely owns an initialized RX-owner slot with no surviving
    /// mutable borrow; reserved_depth names its own outstanding depth credit.
    /// This consumes the index on every normal return, by publication or cleanup.
    unsafe fn publish(
        &'static self,
        index: u32,
        reserved_depth: bool,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        // SAFETY: RX-owner gives index bounds, initialized meta and exclusive
        // producer ownership. slot_meta reads before transfer. ready.offer's
        // contract is satisfied; success ends incoming access and Replaced gives
        // exclusive victim ownership. Full preserves incoming ownership, allowing
        // release_slot. Each release completes cleanup before pool return.
        unsafe {
            match self
                .ready
                .offer(index, matches!(self.overflow, Overflow::DropOldest))
            {
                ReadyOffer::Inserted => {}
                ReadyOffer::Replaced(victim) => {
                    add(&self.common.counters.dropped_oldest);
                    self.release_slot(victim);
                }
                ReadyOffer::Full => {
                    self.unreserve(reserved_depth);
                    if matches!(self.overflow, Overflow::Wait { .. }) {
                        add(&self.common.counters.busy);
                    } else {
                        add(&self.common.counters.dropped_newest);
                    }
                    self.release_slot(index);
                    self.common.wake_waiters_in(pass);
                    return Err(ReceiveError::SlotsExhausted);
                }
            }
            add(&self.common.counters.carried);
            self.common.wake_waiters_in(pass);
            Ok(())
        }
    }

    fn parse_and_admit<'a>(
        &self,
        metadata: &'a [u8],
        payload: PayloadBytes<'a>,
        peer: PeerRef,
    ) -> Result<(ParsedFrame<'a>, usize), ReceiveError> {
        let parsed = self
            .common
            .envelope
            .parse(self.common.admitted, metadata, payload, &self.common.limits)
            .map_err(|error| {
                add(&self.common.counters.refused);
                ReceiveError::Header(error)
            })?;
        self.common.admit_addressing(&parsed, peer)?;
        let wire_index = self.common.wire_index(&parsed)?;
        Ok((parsed, wire_index))
    }

    fn refuse_wire(&self, error: WireError) -> ReceiveError {
        add(&self.common.counters.refused);
        ReceiveError::Wire(error)
    }

    /// Decodes, at the receiver's take, the encoded frame a slot still owes
    /// (R5-01). Delivery never runs a wire's decode, so no binding report runs
    /// wire code, whatever context it is made from; the decode runs here, in the
    /// receiving operation itself. A retained frame then goes back to its binding,
    /// its header text copied into the slot's own text region first.
    /// # Safety
    /// Caller exclusively owns this popped RX-owner index, meta initialized, with
    /// no live view of the slot, until it returns or releases the index.
    ///
    /// Postconditions, by route kind. On an `RxKind::Encoded` route, Ok means
    /// this call decoded the tenure's payload: the slot owes no decode and its
    /// value is a valid T produced by that decode. (By `SlotMeta::pending`'s
    /// safety invariant an Encoded tenure still owes its decode when its take
    /// begins, so the early `NOT_PENDING` return is not taken there.) On an
    /// `RxKind::InPlace` route, Ok is returned at once: no decode is owed, and
    /// nothing is established about a decoded value, which such a route does
    /// not have; its payload stays in the retained frame. On Err the slot owes no
    /// decode, its value is valid or vacant, and the caller releases the slot. If
    /// a wire callback unwinds, the guard releases the slot completely, and the
    /// caller (unwinding too) never uses the index again.
    unsafe fn take_decode(&'static self, index: u32) -> Result<(), ReceiveError> {
        let RxKind::Encoded { .. } = self.kind else {
            return Ok(());
        };
        let Some(slot) = self.slots.get(index as usize) else {
            return Err(ReceiveError::SlotsExhausted);
        };
        // SAFETY: the caller's exclusive popped index makes this slot's meta
        // initialized (written before publication) and accessed by no one else;
        // the temporary &mut ends inside this block, before any caller code runs.
        let (pending, encoding, payload, retained) = unsafe {
            let meta = (*slot.meta.get()).assume_init_mut();
            let taken = (
                meta.pending,
                meta.header.payload_encoding,
                meta.payload,
                meta.retained,
            );
            // From here this tenure owns the value's state, so any release
            // (refusal, unwind, lease drop) clears the value.
            meta.pending = NOT_PENDING;
            taken
        };
        if pending == NOT_PENDING {
            return Ok(());
        }
        let encoding =
            encoding.ok_or_else(|| self.refuse_wire(WireError::Malformed("no payload")))?;
        let Some(range) = payload else {
            return Err(self.refuse_wire(WireError::Malformed("no payload")));
        };
        {
            // SAFETY: the payload range was recorded at delivery (store_views)
            // from bytes this slot keeps for its whole tenure: its fixed byte
            // region, or its retained frame at its final address. Both stay
            // live, unmoved and immutable while the caller owns the index, and
            // this borrow ends at the end of this block, before the frame is
            // returned below. ByteRange::of recorded a real slice, so the pointer
            // is nonnull and aligned for u8 even when the length is zero.
            let body = unsafe { range.as_slice() };
            let guard = TakeGuard { route: self, index };
            // SAFETY: decode_into_slot needs exclusive ownership of this encoded
            // slot through initialization and decode, which the caller supplies;
            // no value borrow exists. The guard owns the index only during it.
            let decoded =
                unsafe { self.decode_into_slot(index, usize::from(pending), encoding, body) };
            guard.returned();
            decoded?;
        }
        if retained {
            // SAFETY: retained=true pairs with this slot's one live frame at its
            // final address; the caller owns the index and the decode's body
            // borrow has ended. No other view of the frame survives.
            unsafe { self.return_retained_after_take(index, slot) };
        }
        Ok(())
    }

    /// Gives a decoded slot's retained frame back to its binding at the take,
    /// copying the header's token and traceparent into the slot's text region
    /// first so the lease's header keeps them, as a lending encoded route always
    /// has. The payload view goes with the frame.
    /// # Safety
    /// Caller exclusively owns this index; slot is `slots[index]`, its meta is
    /// initialized with retained=true and one initialized frame at its final
    /// address, and no view of that frame survives except the meta's own ranges.
    unsafe fn return_retained_after_take(&self, index: u32, slot: &RxSlot) {
        // SAFETY: the caller contract gives exclusive initialized meta and the
        // one live frame. The token/traceparent ranges were recorded from that
        // frame's bytes at its final address, so they stay valid until it is
        // dropped; copy_text_bytes writes only this index's text region, a
        // different allocation. The meta is updated (retained=false, ranges into
        // the text region, no payload) before the frame's destructor runs, so if
        // that binding code unwinds nothing can drop the frame a second time;
        // the index is then withheld, never reused. assume_init_drop consumes the
        // frame exactly once.
        unsafe {
            let (token, traceparent) = {
                let meta = (*slot.meta.get()).assume_init_ref();
                (meta.token, meta.traceparent)
            };
            let (token, traceparent) = self.copy_text_bytes(
                index,
                token.map(|range| range.as_slice()),
                traceparent.map(|range| range.as_slice()),
            );
            {
                let meta = (*slot.meta.get()).assume_init_mut();
                meta.token = token;
                meta.traceparent = traceparent;
                meta.payload = None;
                meta.retained = false;
            }
            (*slot.frame.get()).assume_init_drop();
        }
    }

    /// Decodes `body` through the selected wire into this slot's value.
    // [impl->req~ssr-unsafe-wire-untrusted~1]
    /// # Safety
    /// Caller exclusively owns this encoded slot throughout initialization and
    /// decode, including arbitrary safe callback reentry. No value borrow overlaps
    /// that interval. A vacant value may be initialized here; success leaves valid
    /// T. Init unwind can leave vacant/leaked storage; decode error/unwind after
    /// successful initialization leaves valid T, without semantic success.
    unsafe fn decode_into_slot(
        &self,
        index: u32,
        wire_index: usize,
        encoding: crate::uattributes::PayloadEncoding,
        body: &[u8],
    ) -> Result<(), ReceiveError> {
        // SAFETY: checked values.get and the RX-owner obligation give exclusive
        // typed storage for the complete temporary borrow. get_or_init establishes
        // initialized T before decode sees &mut T. Safe decode may replace/panic,
        // but cannot invalidate T. Ordinary assignment through &mut T installs
        // its replacement even when the old value's Drop unwinds (Rust's
        // drop-and-replace cleanup), so logical decode success is not validity.
        // Initialization unwind is handled as vacant by TakeGuard; encoding
        // semantics and a no-panic promise are not memory-safety premises.
        {
            let RxKind::Encoded { wires } = self.kind else {
                return Err(ReceiveError::Unsupported("not an encoded route"));
            };
            let wire = wires
                .get(wire_index)
                .ok_or(ReceiveError::UnknownEncoding(encoding.id()))?;
            let value = self
                .values
                .get(index as usize)
                .ok_or(ReceiveError::SlotsExhausted)?;
            // SAFETY: caller holds this unpublished index through the complete
            // mutable decode borrow and every initializer/decode callback. No
            // value view or pool return can overlap; the borrow ends at return.
            let into =
                unsafe { value.get_or_init(wire.wire) }.map_err(|error| self.refuse_wire(error))?;
            wire.wire
                .decode(encoding, body, into)
                .map_err(|error| self.refuse_wire(error))
        }
    }

    /// Records the frame's views in the slot. Each `ByteRange` must stay valid
    /// until the slot is released: `store_views` takes them from bytes the slot
    /// keeps, and `copy_text` from the slot's own text region. `pending` names
    /// the admitted wire whose decode the frame still owes, or `NOT_PENDING`.
    /// # Safety
    /// Caller exclusively owns index; every views range must satisfy
    /// ByteRange::as_slice for every later lease borrow until complete slot
    /// release. Under retained=true a matching live final-address frame must
    /// exist; otherwise ranges belong to this index's fixed byte/text storage.
    /// A pending decode needs the payload view kept for it. Replaces no live
    /// owned metadata; success establishes RX-owner publication.
    #[allow(clippy::too_many_arguments)]
    unsafe fn store_meta(
        &self,
        index: u32,
        parsed: &ParsedFrame<'_>,
        views: SlotViews,
        peer: PeerRef,
        reply: ReplyToken,
        retained: bool,
        pending: u16,
    ) -> Result<(), ReceiveError> {
        // SAFETY: slots.get checks bounds; exclusive producer ownership permits
        // writing MaybeUninit<SlotMeta>. views/retained obligations are the caller
        // contract; writing valid scalar/header metadata initializes exactly one
        // slot and does not publish it yet. No arbitrary callback receives storage.
        {
            let SlotViews {
                text: (token, traceparent),
                payload,
            } = views;
            let slot = self
                .slots
                .get(index as usize)
                .ok_or(ReceiveError::SlotsExhausted)?;
            // SAFETY: this caller holds the slot's index exclusively until publish.
            unsafe {
                (*slot.meta.get()).write(SlotMeta {
                    header: parsed.header.clone().with_text(None, None),
                    token,
                    traceparent,
                    payload,
                    peer,
                    reply,
                    retained,
                    pending,
                });
            }
            Ok(())
        }
    }

    /// The header's text and payload views, for a frame the slot itself will keep.
    fn store_views(parsed: &ParsedFrame<'_>, body: Option<&[u8]>) -> SlotViews {
        SlotViews {
            text: (
                parsed
                    .header
                    .token()
                    .map(|text| ByteRange::of(text.as_bytes())),
                parsed
                    .header
                    .traceparent()
                    .map(|text| ByteRange::of(text.as_bytes())),
            ),
            payload: body.map(ByteRange::of),
        }
    }

    /// Copies the token and traceparent into the slot's text region, so `header`
    /// keeps working after the frame has gone back to the transport.
    /// # Safety
    /// Caller exclusively owns this index and has no existing views into its
    /// text region. Returned raw ranges belong to disjoint initialized subranges
    /// in permanent slot storage; keep the slot owned until their last use.
    unsafe fn copy_text_bytes(
        &self,
        index: u32,
        token: Option<&[u8]>,
        traceparent: Option<&[u8]>,
    ) -> (Option<ByteRange>, Option<ByteRange>) {
        // SAFETY: the caller's index ownership discharges ByteSlots.slot_mut.
        // Checked split_at_mut partitions disjoint pieces; copying initialized
        // bytes preserves initialization (and UTF-8 validity of a copied str's
        // bytes). ByteRange::of records each piece without dereferencing after
        // its mutable borrow ends; no later piece write overlaps an earlier
        // range. The sources lie outside this text region (a parsed header or a
        // retained frame). Missing/short storage returns None.
        {
            let Some(region) = &self.text else {
                return (None, None);
            };
            // SAFETY: this caller holds the slot's index exclusively.
            let mut rest: &mut [u8] = unsafe { region.slot_mut(index) };
            // Each copy takes its own split-off piece, so copying the second text
            // cannot invalidate the view of the first.
            let mut copy = |bytes: &[u8]| -> Option<ByteRange> {
                let (target, tail) =
                    core::mem::take(&mut rest).split_at_mut_checked(bytes.len())?;
                rest = tail;
                target.copy_from_slice(bytes);
                Some(ByteRange::of(target))
            };
            let token = token.and_then(&mut copy);
            let traceparent = traceparent.and_then(&mut copy);
            (token, traceparent)
        }
    }

    /// The most frames one call examines on this route, refused ones included:
    /// the route's depth plus one, as on a carrier, so a peer that keeps sending
    /// cannot hold a receive call.
    fn pull_bound(&self) -> usize {
        (self.depth as usize).saturating_add(1)
    }

    /// Pulls frames until one is ready for the application or the bound is reached.
    ///
    /// Each pull takes one frame, so a binding that holds frames itself, lending or
    /// handoff, keeps them in its own queue, where its overflow policy applies (R44).
    /// A push binding's frames arrive in the inbox, where this route's policy
    /// applies. [`TransportRuntime::pump`](super::TransportRuntime::pump) leaves
    /// this route alone, so a pull route has the one queue (R2-2).
    /// # Safety
    /// Caller exclusively owns an unreleased ready consumer reservation for
    /// this entire call. Some transfers a fully initialized RX-owner index;
    /// reservation remains held and its protections are cleared between pops.
    unsafe fn next_ready(&'static self, context: usize) -> Option<u32> {
        // SAFETY: the context contract passes unchanged to pop_ready, including
        // after pump callbacks. Reentrant receivers must acquire their own context.
        // Only successful pop returns payload ownership; no arbitrary binding can
        // forge a slot index through the safe InboundDispatch interface.
        unsafe {
            let budget = super::ReceiveBudget::new(self.pull_bound());
            loop {
                if let Some(index) = self.pop_ready(context) {
                    return Some(index);
                }
                if self.free.lifetime() == super::LifetimeState::Retired
                    || self
                        .common
                        .shared
                        .receive_fault(self.common.binding_route)
                        .is_some()
                {
                    return None;
                }
                if budget.remaining() == 0 {
                    // More may be waiting: make sure a parked caller looks again.
                    self.common.wake_waiters();
                    return None;
                }
                if self.common.shared.pump_route_bounded(
                    self.common.binding_route,
                    self,
                    1,
                    &budget,
                    Pass::Own,
                ) == 0
                {
                    return self.pop_ready(context);
                }
            }
        }
    }

    /// Takes the next received frame, if any, decoding an encoded frame here, in
    /// the receiving operation (R5-01).
    /// # Safety
    /// Caller holds this ready queue's exclusive consumer reservation throughout.
    /// Some transfers sole RX-owner index ownership, meta initialized and no
    /// decode owed; None transfers none. Every skipped expired or undecodable
    /// payload is completely released.
    unsafe fn pop_ready(&'static self, context: usize) -> Option<u32> {
        // SAFETY: ready.pop has the reserved context contract; Some gives sole
        // initialized payload ownership by RX-owner and queue publication. Checked
        // slot access and that ownership justify assume_init_ref. TTL inspection
        // uses this initialized header, whose borrow ends before any callback;
        // take_decode receives the same exclusive index. release_slot consumes
        // only an expired or refused index this call owns.
        unsafe {
            // Expired and undecodable frames are skipped inside the bound of the
            // slot count: each skip consumes one queued frame.
            let bound = self.slots.len().saturating_add(1);
            for _ in 0..bound {
                let index = self.ready.pop(context)?;
                if self.reserves_depth() {
                    self.queued.fetch_sub(1, Ordering::AcqRel);
                }
                let slot = self.slots.get(index as usize)?;
                // SAFETY: this caller popped `index` from `ready`, and its meta was
                // written before it was published.
                let header = { &(*slot.meta.get()).assume_init_ref().header };
                if self.common.check_ttl(header).is_err() {
                    self.release_slot(index);
                    continue;
                }
                // A refusal is counted by take_decode; the frame is released here.
                match self.take_decode(index) {
                    Ok(()) => return Some(index),
                    Err(_) => self.release_slot(index),
                }
            }
            None
        }
    }

    /// The route's waker storage, for the async layer.
    #[doc(hidden)]
    /// Returns process-lifetime wake storage for this live call/route, or None for an invalid
    /// slot. Only the owning adapter registers or clears it; completion threads may wake it. A
    /// static storage lifetime does not extend slot ownership: clear on Call/Recv drop, never
    /// use the registration after reuse. Register before waiting and poll again after
    /// registration and each wake. This accessor neither blocks nor uses the heap.
    // [impl->req~ssr-async-seam~1]
    pub fn __wake(&'static self) -> &'static RouteWake {
        &self.common.wake
    }

    /// `try_recv` for the L2 handle.
    ///
    /// # Errors
    /// `MaxHeldExceeded` when the application already holds every lease.
    pub(crate) fn try_receive(&'static self) -> Result<Option<Received<T, M>>, ReceiveError> {
        // A native or mixed route's take is native work: its scope covers the
        // binding's pull, the frames refused on the way and every callback in
        // between, so caller code there cannot reenter forbidden SDK work.
        let native = self.common.carries_native();
        let _scope = NativeScope::enter_if(native);
        if !native {
            // A serialized take would pull, decode and end owned values. Inside
            // native work it is refused before touching the queue (R5-01).
            if context::inside_native_work() {
                return Err(ReceiveError::InsideNativeWork);
            }
            // One of the route's own paths, outside native work.
            self.finish_due_releases();
        }
        let taken = self.take_lease();
        // Check after this attempt. The binding separately reports real queue
        // ingress, including refused frames; taking buffered data is not arrival.
        self.common.check_deadline();
        taken
    }

    /// Reserves a lease, then takes the next frame, so a lease exists for it before
    /// the frame is handed over and concurrent consumers cannot exceed `max_held`.
    fn take_lease(&'static self) -> Result<Option<Received<T, M>>, ReceiveError> {
        // SAFETY: the successful held CAS reserves one existing max_held credit.
        // reserve_consumer supplies a unique context; LeaseReservation owns it on
        // all exits. next_ready receives that exact context; Some gives RX-owner
        // slot ownership for Received, while reservation.taken ends context use.
        unsafe {
            let mut held = self.held.load(Ordering::Acquire);
            loop {
                if held >= self.max_held {
                    return Err(ReceiveError::MaxHeldExceeded);
                }
                match self.held.compare_exchange_weak(
                    held,
                    held.saturating_add(1),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(actual) => held = actual,
                }
            }
            // Given back unless a `Received` takes it over: also when a wire's `decode`
            // unwinds out of the pull below (R2-4).
            let context = self.ready.reserve_consumer();
            let reservation = LeaseReservation {
                route: self,
                context,
            };
            let Some(index) = self.next_ready(context) else {
                if self.free.lifetime() == super::LifetimeState::Retired {
                    return Err(ReceiveError::PoolRetired);
                }
                if let Some(fault) = self.common.shared.receive_fault(self.common.binding_route) {
                    return Err(fault);
                }
                return Ok(None);
            };
            reservation.taken();
            Ok(Some(Received {
                route: self,
                index,
                _mode: PhantomData,
            }))
        }
    }

    /// # Safety
    /// Caller holds an initialized RX-owner index for this self borrow and
    /// excludes mutation/drop/reuse of its meta. Returns that slot's metadata
    /// with only the self-borrow lifetime; this does not grant owner callbacks.
    unsafe fn slot_meta(&self, index: u32) -> &SlotMeta {
        // SAFETY: RX-owner plus caller contract gives in-range initialized meta
        // and no writer for this borrow. assume_init_ref thus reads one valid
        // SlotMeta; the missing-index branch is excluded by the explicit bound.
        {
            let slot = self.slots.get(index as usize);
            // SAFETY: a `Received` exists only for a published slot, and it owns the
            // index until dropped, so the meta is initialized and not being written.
            match slot {
                // SAFETY: as the comment above: this index was published, and the
                // lease holds it until dropped.
                Some(slot) => unsafe { (*slot.meta.get()).assume_init_ref() },
                None => {
                    // A `Received` is only ever created for an index popped from
                    // `ready`, which is below the slot count.
                    // SAFETY: unreachable by construction; see above.
                    unsafe { core::hint::unreachable_unchecked() }
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn __review_queue_snapshot(&self) -> (usize, u32, Option<u32>) {
        self.ready.review_snapshot()
    }

    #[cfg(test)]
    pub(crate) fn __queued_for_test(&self) -> u32 {
        if self.reserves_depth() {
            self.queued.load(Ordering::Acquire)
        } else {
            self.ready.unread_for_test()
        }
    }

    /// Leases charged to the application, due ones included (R5-01).
    #[cfg(test)]
    pub(crate) fn __held_for_test(&self) -> u32 {
        self.held.load(Ordering::Acquire)
    }

    /// The release-due hint (R5-01).
    #[cfg(test)]
    pub(crate) fn __due_for_test(&self) -> u32 {
        self.due.load(Ordering::Acquire)
    }

    /// Whether this route holds queue depth for each frame it queues: `DropNewest`
    /// and `Wait` refuse an arrival when full; `DropOldest` makes room instead.
    fn reserves_depth(&self) -> bool {
        !matches!(self.overflow, Overflow::DropOldest)
    }

    /// Gives back depth reserved for a frame that will not be queued.
    fn unreserve(&self, held: bool) {
        if held {
            self.queued.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Queues a retained frame. `pulled` says the frame was taken from a pull
    /// binding after [`InboundDispatch::begin_pull`] reserved its depth. Waiters
    /// are woken in a pass of the given kind. An encoded frame is kept, not
    /// decoded: its decode is owed to the receiver's take (R5-01).
    fn deliver_retained_inner(
        &'static self,
        frame: RetainedFrame,
        pulled: bool,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        // SAFETY: claim_slot's documented postcondition supplies the unique
        // in-range producer index. Before publish no other code receives it.
        // retain_in_slot moves frame to final storage before views, uses only
        // that exclusive slot and cleans the frame on Err. The local release
        // closure is called only for this index with no retained owner and an
        // untouched value. publish is called only after successful
        // initialization and consumes it. Stack-local frame views (metadata,
        // payload, parsed) are last used before the frame is moved or dropped.
        unsafe {
            let reserved = self.reserves_depth();
            // Depth this frame already holds, given back on any refusal below,
            // including closure racing an already admitted pull.
            let held = reserved && pulled;
            if self.free.lifetime() == super::LifetimeState::Retired {
                self.unreserve(held);
                return Err(ReceiveError::PoolRetired);
            }
            let peer = frame.peer();
            // Views taken from `frame` here are used only while it stays in this
            // frame of the stack: the owner may hold its bytes inline, and it has not
            // reached its final address yet.
            // SAFETY: the owner retains these bytes; `frame` is alive for this call.
            let metadata: &[u8] = { &*frame.metadata_ptr() };
            let parts = frame.payload_parts();
            // SAFETY: as above.
            let payload_bytes = parts.map(|(bytes, _)| &*bytes);
            let payload = payload_bytes.map_or(PayloadBytes::Absent, PayloadBytes::one);
            // Reject a malformed or foreign frame before it can evict anything.
            let (parsed, wire_index) = match self.parse_and_admit(metadata, payload, peer) {
                Ok(parsed) => parsed,
                Err(error) => {
                    self.unreserve(held);
                    drop(frame);
                    return Err(error);
                }
            };
            if let RxKind::InPlace { identity } = self.kind {
                if parsed.header.payload_encoding != Some(identity.encoding)
                    || parsed.header.native_type_token != identity.native_type_token
                {
                    add(&self.common.counters.refused);
                    self.unreserve(held);
                    drop(frame);
                    return Err(ReceiveError::UnknownEncoding(
                        parsed.header.payload_encoding.map_or(0, |e| e.id()),
                    ));
                }
            }
            // A pushed frame reserves depth here. `Wait` is bounded: the frame is
            // refused and the binding keeps it and waits.
            if reserved && !held && !self.reserve_depth() {
                drop(frame);
                return Err(ReceiveError::SlotsExhausted);
            }
            let release = |this: &Self, index: u32| {
                // Unique unpublished index with no retained owner. Delivery never
                // touched the slot's value (a decode is owed only to the take), so
                // the value, a setup seed or vacant storage, stays for the slot's
                // next decode: no owned value ends here.
                this.free.push(index);
                if reserved {
                    this.queued.fetch_sub(1, Ordering::AcqRel);
                }
            };
            let index = match self.claim_slot() {
                Ok(index) => index,
                Err(error) => {
                    if reserved {
                        self.queued.fetch_sub(1, Ordering::AcqRel);
                    }
                    drop(frame);
                    return Err(error);
                }
            };
            // Only the body's presence is checked here (no wire code runs); the
            // admitted wire is recorded for the decode the take owes.
            let has_body = parsed.payload.as_contiguous().is_some();
            let stored = match self.kind {
                RxKind::Encoded { .. } if !has_body => {
                    drop(frame);
                    Err(self.refuse_wire(WireError::Malformed("no payload")))
                }
                RxKind::Encoded { .. } => match u16::try_from(wire_index) {
                    Ok(pending) if pending != NOT_PENDING => {
                        self.retain_in_slot(index, frame, peer, pending)
                    }
                    _ => {
                        add(&self.common.counters.refused);
                        drop(frame);
                        Err(ReceiveError::Unsupported(
                            "more admitted wires than a slot can name",
                        ))
                    }
                },
                RxKind::InPlace { .. } => self.retain_in_slot(index, frame, peer, NOT_PENDING),
            };
            if let Err(error) = stored {
                release(self, index);
                return Err(error);
            }
            self.publish(index, reserved, pass)
        }
    }

    /// Moves the owner to the slot, its final address, and only then takes the
    /// views a lease (or the take's decode) will read. An owner may keep its
    /// bytes inline, so a view taken before this move could dangle. `pending`
    /// names the admitted wire whose decode the take owes, or `NOT_PENDING`.
    /// # Safety
    /// Caller exclusively owns an empty RX-owner index, with no outstanding views.
    /// Success initializes its retained frame/meta at final address; Err leaves
    /// no live frame and preserves the raw index for caller return. Unwind may
    /// leak the owned slot, but cannot publish or return a partially stored owner.
    #[allow(
        clippy::unnecessary_operation,
        reason = "The redundant braces are inside unsafe code, which is not edited for a style lint"
    )]
    unsafe fn retain_in_slot(
        &'static self,
        index: u32,
        frame: RetainedFrame,
        peer: PeerRef,
        pending: u16,
    ) -> Result<(), ReceiveError> {
        // SAFETY: checked slots.get and unique empty index permit frame.write.
        // RetainedFrame's raw-view postconditions apply while that final-address
        // owner is immutably borrowed. parse's returned references borrow those
        // bytes (or longer-lived safe data); no mutable owner callback occurs.
        // store_meta receives exactly these owner-bound ranges, retained=true,
        // including the payload range a pending decode reads at the take.
        // On Err the only frame destructor runs before caller may return the index.
        unsafe {
            let slot = self
                .slots
                .get(index as usize)
                .ok_or(ReceiveError::SlotsExhausted)?;
            // SAFETY: this caller holds the slot's index exclusively until publish.
            let owner: &RetainedFrame = { (*slot.frame.get()).write(frame) };
            // SAFETY: the owner is at its final address and stays alive until the
            // slot is released, which is after every view below is last used.
            let metadata: &[u8] = { &*owner.metadata_ptr() };
            let parts = owner.payload_parts();
            // SAFETY: as above.
            let bytes = parts.map(|(bytes, _)| &*bytes);
            let payload = bytes.map_or(PayloadBytes::Absent, PayloadBytes::one);
            let stored = self
                .common
                .envelope
                .parse(self.common.admitted, metadata, payload, &self.common.limits)
                .map_err(|error| {
                    add(&self.common.counters.refused);
                    ReceiveError::Header(error)
                })
                .and_then(|parsed| {
                    let views = Self::store_views(&parsed, parsed.payload.as_contiguous());
                    if pending != NOT_PENDING && views.payload.is_none() {
                        // A stateful parser may answer differently the second
                        // time; an owed decode needs its body.
                        return Err(self.refuse_wire(WireError::Malformed("no payload")));
                    }
                    self.store_meta(
                        index,
                        &parsed,
                        views,
                        peer,
                        ReplyToken::default(),
                        true,
                        pending,
                    )
                });
            if stored.is_err() {
                // SAFETY: the owner was written above and nothing else can reach
                // this slot; this is its only drop.
                {
                    (*slot.frame.get()).assume_init_drop()
                };
            }
            stored
        }
    }
}

/// Gives back a taken slot when a wire's initializer or `decode` unwinds at the
/// take (R2-4, R5-01): the frame costs that one frame, not the route. Only an
/// unwind reaches its drop: a decode that returns calls `returned`, and the
/// caller then keeps or releases the slot itself. The taken frame's queue depth
/// was already given back when it was popped; its lease credit is the caller's
/// `LeaseReservation`.
struct TakeGuard<'r, T: Send + Sync + 'static, M: WireMode> {
    route: &'r TypedInbound<T, M>,
    // Safety invariant: one popped RX-owner index with initialized meta that owes
    // no decode (so its value is valid or vacant and a release clears it), and at
    // most its own retained frame. Drop alone releases it, unless returned()
    // consumes the guard. Unwind never permits overlapping access.
    index: u32,
}

impl<T: Send + Sync + 'static, M: WireMode> TakeGuard<'_, T, M> {
    fn returned(self) {
        // Forgetting a guard only skips its release: no premise depends on Drop.
        core::mem::forget(self);
    }
}

impl<T: Send + Sync + 'static, M: WireMode> Drop for TakeGuard<'_, T, M> {
    fn drop(&mut self) {
        add(&self.route.common.counters.refused);
        // SAFETY: release_slot requires exclusive ownership of an initialized
        // RX-owner index with no live view. The guard's field invariant supplies
        // the index; every temporary initialization/decode borrow has unwound.
        // It drops the slot's one retained frame, if any, clears the value (the
        // meta owes no decode) and only then returns the index. If that cleanup
        // also unwinds, the index stays withheld; no callback can acquire it early.
        unsafe { self.route.release_slot(self.index) };
    }
}

/// A lease reserved in `held` for a frame not taken yet. Given back on drop, unless
/// a `Received` takes it over (`taken`), which gives it back when it is dropped.
struct LeaseReservation<'r, T: 'static, M: WireMode> {
    route: &'r TypedInbound<T, M>,
    // Safety invariant: one unreleased consumer reservation of route.ready and
    // one held credit; no pop survives Drop/taken. Forget leaks both, never reuses.
    context: usize,
}

impl<T: 'static, M: WireMode> LeaseReservation<'_, T, M> {
    fn taken(self) {
        // SAFETY: LeaseReservation.context holds this queue's unique reservation;
        // the pop call has ended and Drop/taken are mutually exclusive consumers.
        unsafe { self.route.ready.release_consumer(self.context) };
        // The existing held count transfers to Received; its Drop returns it.
        core::mem::forget(self);
    }
}

impl<T: 'static, M: WireMode> Drop for LeaseReservation<'_, T, M> {
    fn drop(&mut self) {
        // SAFETY: LeaseReservation.context holds this queue's unique reservation;
        // the pop call has ended and Drop/taken are mutually exclusive consumers.
        unsafe { self.route.ready.release_consumer(self.context) };
        self.route.held.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<T: Send + Sync + 'static, M: WireMode> TypedInbound<T, M> {
    /// Queues a copy of a borrowed frame. `pulled` says the frame came from a pull
    /// binding after [`InboundDispatch::begin_pull`] reserved its depth. Waiters
    /// are woken in a pass of the given kind. An encoded frame is copied, not
    /// decoded: its decode is owed to the receiver's take (R5-01).
    fn deliver_copied(
        &'static self,
        frame: InboundFrame<'_>,
        pulled: bool,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        // SAFETY: claim_slot grants the unique in-range index. frames.slot_mut
        // is borrowed only before publication; copy_frame's initialized-u8 API
        // cannot deinitialize it. Checked copied slices stay in the same fixed
        // slot and parse returns references to those or longer-lived safe data.
        // The local release consumes the same index only after normal failure,
        // with no retained owner and an untouched value. store_meta records views
        // of this fixed slot, the payload view kept for the decode the take owes;
        // publish consumes the fully initialized index.
        unsafe {
            let reserved = self.reserves_depth();
            // Depth this frame already holds, given back on any refusal below,
            // including closure racing an already admitted pull.
            let held = reserved && pulled;
            if self.free.lifetime() == super::LifetimeState::Retired {
                self.unreserve(held);
                return Err(ReceiveError::PoolRetired);
            }
            let Some(frames) = self.frames.as_ref() else {
                add(&self.common.counters.refused);
                self.unreserve(held);
                return Err(ReceiveError::Unsupported(
                    "route holds retained frames only",
                ));
            };
            // A frame that cannot possibly fit is refused before it can evict anything.
            let needed = frame.metadata.len().saturating_add(frame.payload.len());
            if needed > frames.slot_len() {
                add(&self.common.counters.refused);
                self.unreserve(held);
                return Err(ReceiveError::TooLarge);
            }
            // Reject a malformed or foreign frame before claiming a slot. Chunked
            // input is parsed by the envelope with its chunks intact; only the
            // payload is gathered contiguous when it is copied below.
            let contiguous = frame.payload.as_contiguous();
            let (parsed, wire_index) =
                match self.parse_and_admit(frame.metadata, frame.payload, frame.peer) {
                    Ok(admitted) => admitted,
                    Err(error) => {
                        self.unreserve(held);
                        return Err(error);
                    }
                };
            // A pushed frame reserves depth here. `Wait` is bounded: the frame is
            // refused and the binding keeps it and waits.
            if reserved && !held && !self.reserve_depth() {
                return Err(ReceiveError::SlotsExhausted);
            }
            let release = |this: &Self, index: u32| {
                // Unique unpublished index with no retained owner. Delivery never
                // touched the slot's value (a decode is owed only to the take), so
                // the value, a setup seed or vacant storage, stays for the slot's
                // next decode: no owned value ends here.
                this.free.push(index);
                if reserved {
                    this.queued.fetch_sub(1, Ordering::AcqRel);
                }
            };
            let index = self.claim_slot().inspect_err(|_| {
                if reserved {
                    self.queued.fetch_sub(1, Ordering::AcqRel);
                }
            })?;
            // SAFETY: this caller holds the slot's index exclusively until publish.
            let bytes = { frames.slot_mut(index) };
            let copied = copy_frame(&frame, bytes);
            let (metadata_len, payload_len) = match copied {
                Ok(lengths) => lengths,
                Err(error) => {
                    release(self, index);
                    add(&self.common.counters.refused);
                    return Err(error);
                }
            };
            // The copy is contiguous, so parse the copy (zero-length chunks are fine).
            let Some((head, tail)) = bytes.split_at_checked(metadata_len) else {
                release(self, index);
                add(&self.common.counters.refused);
                return Err(ReceiveError::TooLarge);
            };
            let tail = tail.get(..payload_len).unwrap_or_default();
            let payload = if frame.payload.is_present() {
                PayloadBytes::one(tail)
            } else {
                PayloadBytes::Absent
            };
            let copied_parse = self.common.envelope.parse(
                self.common.admitted,
                head,
                payload,
                &self.common.limits,
            );
            let copied_parsed = match copied_parse {
                Ok(parsed) => parsed,
                Err(error) => {
                    release(self, index);
                    add(&self.common.counters.refused);
                    return Err(ReceiveError::Header(error));
                }
            };
            let body = copied_parsed.payload.as_contiguous();
            // Only the body's presence is checked here (no wire code runs); the
            // admitted wire is recorded for the decode the take owes.
            let pending = match self.kind {
                RxKind::Encoded { .. } if body.is_none() => {
                    Err(self.refuse_wire(WireError::Malformed("no payload")))
                }
                RxKind::Encoded { .. } => match u16::try_from(wire_index) {
                    Ok(pending) if pending != NOT_PENDING => Ok(pending),
                    _ => {
                        add(&self.common.counters.refused);
                        Err(ReceiveError::Unsupported(
                            "more admitted wires than a slot can name",
                        ))
                    }
                },
                RxKind::InPlace { .. } => {
                    add(&self.common.counters.refused);
                    Err(ReceiveError::Unsupported(
                        "native routes need a lending transport",
                    ))
                }
            };
            let pending = match pending {
                Ok(pending) => pending,
                Err(error) => {
                    release(self, index);
                    return Err(error);
                }
            };
            let views = Self::store_views(&copied_parsed, body);
            let stored = self.store_meta(
                index,
                &copied_parsed,
                views,
                frame.peer,
                frame.reply,
                false,
                pending,
            );
            if let Err(error) = stored {
                release(self, index);
                return Err(error);
            }
            let _ = contiguous;
            let _ = parsed;
            self.publish(index, reserved, pass)
        }
    }
}

impl<T: Send + Sync + 'static, M: WireMode> InboundDispatch for TypedInbound<T, M> {
    fn deliver(&'static self, frame: InboundFrame<'_>) -> Result<(), ReceiveError> {
        self.deliver_copied(frame, false, Pass::Own)
    }

    fn deliver_retained(&'static self, frame: RetainedFrame) -> Result<(), ReceiveError> {
        self.deliver_retained_inner(frame, false, Pass::Own)
    }

    fn deliver_in(&'static self, frame: InboundFrame<'_>, pass: Pass) -> Result<(), ReceiveError> {
        self.deliver_copied(frame, false, pass)
    }

    fn deliver_retained_in(
        &'static self,
        frame: RetainedFrame,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        self.deliver_retained_inner(frame, false, pass)
    }

    fn begin_pull(&'static self) -> bool {
        self.free.lifetime() != super::LifetimeState::Retired
            && (!self.reserves_depth() || self.try_reserve_depth())
    }

    fn end_pull_unused(&'static self) {
        self.unreserve(self.reserves_depth());
    }

    fn deliver_pulled(&'static self, frame: InboundFrame<'_>) -> Result<(), ReceiveError> {
        // A typed route is pulled only by its own receive (R2-2): an own path.
        self.deliver_copied(frame, true, Pass::Own)
    }

    fn deliver_retained_pulled(&'static self, frame: RetainedFrame) -> Result<(), ReceiveError> {
        self.deliver_retained_inner(frame, true, Pass::Own)
    }

    fn readable(&'static self) {
        self.common.wake_waiters();
    }

    fn peer_lost(&'static self, peer: PeerRef, _pass: Pass) -> PeerLossOutcome {
        PeerLossOutcome::Applied {
            peer_removed: self.common.peers.forget_exact(peer),
            calls_failed: 0,
        }
    }

    fn common(&self) -> &RxCommon {
        &self.common
    }

    fn service(&'static self, now: Monotonic) -> usize {
        usize::from(self.common.check_deadline_at(now))
    }

    fn pull_limit(&self) -> usize {
        self.pull_bound()
    }

    fn binding_route(&self) -> BindingRoute {
        self.common.binding_route
    }

    fn startup_check(&self) -> Result<(), StartupError> {
        if self.native {
            return Ok(());
        }
        let native_payload = self
            .common
            .admitted
            .iter()
            .any(|wire| wire.native_type_token.is_some());
        if let RxKind::Encoded { wires } = self.kind {
            for wire in wires {
                if native_payload {
                    if let RuntimeHeap::Allocates(reason) = wire.info.decode_heap() {
                        return Err(StartupError::RouteNeedsHeapAtRuntime {
                            route: self.common.name.clone(),
                            wire: reason,
                        });
                    }
                }
                if matches!(wire.info.decode_heap(), RuntimeHeap::Middleware(_)) {
                    return Err(StartupError::InvalidConfig(
                        "a wire must not declare a middleware heap class",
                    ));
                }
            }
        }
        // Native/mixed routes admit only decoded types without drop glue: a
        // sufficient restriction, not a claim that drop glue uses heap.
        if native_payload && mem::needs_drop::<T>() {
            return Err(StartupError::NativeValueNeedsDrop {
                route: self.common.name.clone(),
                value_type: core::any::type_name::<T>(),
            });
        }
        Ok(())
    }

    /// Seeds control state only while the complete pool is exclusively in setup.
    /// # Safety
    /// Caller owns initialization rights for this pool and must exclude every
    /// acquisition, queue operation, observer and other reset for the call.
    /// No held/queued/retiring lease or payload reference may exist, including a
    /// forgotten lease or an outstanding raw-index return obligation. The pool
    /// has never entered runtime; reset is not a way to reclaim a live tenure.
    /// On success the selected FREE counter is initialized to `even`; ordinary
    /// acquisition may begin only after this call and setup publication complete.
    #[allow(unsafe_code)]
    #[cfg(any(test, up_rust_test_hooks))]
    unsafe fn seed_for_setup(
        &self,
        index: usize,
        even: u64,
    ) -> Result<(), super::pool::CapacityError> {
        // SAFETY: this function's caller supplies exclusive, never-runtime setup
        // rights for this same pool, excluding every live owner and observer.
        unsafe { self.free.seed_for_setup(index, even) }
    }
    fn pool_lifetime(&self) -> super::LifetimeState {
        self.free.lifetime()
    }

    fn report(&self) -> RouteReport {
        self.common.report(
            self.slots.len(),
            self.frames.as_ref().map_or(0, ByteSlots::slot_len),
            self.allocation,
        )
    }

    fn counters(&self) -> &Counters {
        &self.common.counters
    }

    fn id(&self) -> RouteId {
        self.common.id
    }
}

/// Erased inbound route, reached from `RuntimePort`.
pub(crate) trait InboundDispatch: Send + Sync {
    fn common(&self) -> &RxCommon;

    fn queue_arrived(&self, sampled: Monotonic) {
        self.common().queue_arrived(sampled);
    }

    fn deadline_schedule(
        &self,
        previous: u64,
        sampled: u64,
    ) -> Option<super::deadline_monitor::CountSchedule> {
        self.common().monitor.schedule(previous, sampled)
    }

    fn rpc_deadline(&self) -> Option<Monotonic> {
        None
    }
    fn rpc_capacity(&self) -> usize {
        0
    }

    /// Seeds control state only while the complete pool is exclusively in setup.
    /// # Safety
    /// Caller owns initialization rights for this pool and must exclude every
    /// acquisition, queue operation, observer and other reset for the call.
    /// No held/queued/retiring lease or payload reference may exist, including a
    /// forgotten lease or an outstanding raw-index return obligation. The pool
    /// has never entered runtime; reset is not a way to reclaim a live tenure.
    /// On success the selected FREE counter is initialized to `even`; ordinary
    /// acquisition may begin only after this call and setup publication complete.
    #[allow(unsafe_code)]
    #[cfg(any(test, up_rust_test_hooks))]
    unsafe fn seed_for_setup(
        &self,
        _index: usize,
        _even: u64,
    ) -> Result<(), super::pool::CapacityError> {
        Ok(())
    }

    fn pool_lifetime(&self) -> super::LifetimeState {
        super::LifetimeState::Healthy
    }
    fn deliver(&'static self, frame: InboundFrame<'_>) -> Result<(), ReceiveError>;

    fn deliver_retained(&'static self, frame: RetainedFrame) -> Result<(), ReceiveError> {
        drop(frame);
        Err(ReceiveError::Unsupported("route does not retain frames"))
    }

    /// Before a frame is taken from a pull binding: whether this route has room
    /// for it. A route that refuses an arrival when full (`DropNewest`, `Wait`)
    /// reserves the room here, so a frame is never taken only to be dropped: left
    /// in the binding it keeps its place, and a `Wait` sender keeps waiting. The
    /// reservation goes with the next [`Self::deliver_pulled`] or
    /// [`Self::deliver_retained_pulled`], or back through [`Self::end_pull_unused`].
    fn begin_pull(&'static self) -> bool {
        true
    }

    /// Gives back what [`Self::begin_pull`] reserved, when no frame came.
    fn end_pull_unused(&'static self) {}

    /// Delivers a frame pulled after [`Self::begin_pull`] said yes.
    fn deliver_pulled(&'static self, frame: InboundFrame<'_>) -> Result<(), ReceiveError> {
        self.deliver(frame)
    }

    /// Delivers a retained frame pulled after [`Self::begin_pull`] said yes.
    fn deliver_retained_pulled(&'static self, frame: RetainedFrame) -> Result<(), ReceiveError> {
        self.deliver_retained(frame)
    }

    /// Counts a frame the binding's own queue discarded under this route's policy,
    /// as the SDK counts a discard in its own queue: an evicted oldest frame was
    /// received, then dropped; an arriving newest one is only dropped.
    fn binding_dropped(&'static self, overflow: Overflow) {
        match overflow {
            Overflow::DropOldest => {
                add(&self.counters().carried);
                add(&self.counters().dropped_oldest);
            }
            Overflow::DropNewest => add(&self.counters().dropped_newest),
            // A full `Wait` queue refuses its sender; nothing was dropped.
            Overflow::Wait { .. } => {}
        }
    }

    /// Wakes this route's waiters on one of its own paths: a pull binding may
    /// hold something for it. Hooks follow `RxCommon::wake_waiters`.
    fn readable(&'static self) {}

    /// A newer incarnation of an identified peer, reported by the binding, in a
    /// pass of the given kind (a report always records).
    fn peer_restarted(&'static self, _peer: PeerRef, _pass: Pass) {}

    /// The exact peer incarnation lost, reported by the binding, in a pass of the
    /// given kind (a report always records).
    fn peer_lost(&'static self, _peer: PeerRef, _pass: Pass) -> PeerLossOutcome {
        PeerLossOutcome::Unsupported
    }

    /// Applies deadlines. Returns how many completed with an error.
    fn service(&'static self, _now: Monotonic) -> usize {
        0
    }

    /// Ends this route's pending calls `TIMED_OUT`, for a service pass whose
    /// read of the clock for this route failed. Returns how many it ended,
    /// which the pass counts as it counts [`Self::service`]'s. A route
    /// without calls ends none.
    fn expire_on_failed_clock(&'static self) -> usize {
        0
    }

    /// The only wake an SDK pass serving more than one route gives a route
    /// (CALLBACK-002): records the hook request and notifies the SDK-owned
    /// signal, running no caller code. A route's own paths wake inline through
    /// its `RxCommon`.
    fn wake_deferred(&'static self) {
        self.common().defer_wake_waiters();
    }

    /// The recorded form of [`Self::readable`], for a shared pass: every
    /// waiter `readable` would wake gets a recorded hook request instead.
    fn readable_deferred(&'static self) {
        self.wake_deferred();
    }

    /// Delivers, in an ordinary context, the hook wakes recorded for this
    /// route and its call slots, at most once each; returns how many requests
    /// it consumed.
    /// Runs caller hooks and nothing else.
    fn run_deferred_wakes(&'static self) -> usize {
        usize::from(self.common().run_deferred_wake())
    }

    /// Whether this route or a call slot records a deferred hook wake.
    /// Atomic loads only: invokes no hook.
    fn deferred_wakes_pending(&'static self) -> bool {
        self.common().deferred_wake_pending()
    }

    /// Whether this route carries native payloads, wholly or as a mixed route:
    /// whether the native rule binds it (`req~ssr-heap-none~3`). A fixed setup
    /// fact, read from the admitted wires; no declaration enters it. It decides
    /// which routes a shared pump pass serves beside a native response route
    /// (R4-02), and which cells only record a wake (R5-01): the route's own cell
    /// and every call slot of its table.
    fn carries_native(&self) -> bool {
        self.common().carries_native()
    }

    /// As [`Self::deliver_pulled`], in a pass of the given kind. Only a route
    /// the transport-wide pump serves distinguishes the kinds.
    fn deliver_pulled_in(
        &'static self,
        frame: InboundFrame<'_>,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        let _ = pass;
        self.deliver_pulled(frame)
    }

    /// As [`Self::deliver_retained_pulled`], in a pass of the given kind.
    fn deliver_retained_pulled_in(
        &'static self,
        frame: RetainedFrame,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        let _ = pass;
        self.deliver_retained_pulled(frame)
    }

    /// As [`Self::deliver`], in a pass of the given kind.
    fn deliver_in(&'static self, frame: InboundFrame<'_>, pass: Pass) -> Result<(), ReceiveError> {
        let _ = pass;
        self.deliver(frame)
    }

    /// As [`Self::deliver_retained`], in a pass of the given kind.
    fn deliver_retained_in(
        &'static self,
        frame: RetainedFrame,
        pass: Pass,
    ) -> Result<(), ReceiveError> {
        let _ = pass;
        self.deliver_retained(frame)
    }

    /// The most frames one call of
    /// [`TransportRuntime::pump`](super::TransportRuntime::pump), or of
    /// `TransportRuntime::receive` on a carrier, examines on this route.
    fn pull_limit(&self) -> usize;

    fn binding_route(&self) -> BindingRoute;

    /// Whether [`TransportRuntime::pump`](super::TransportRuntime::pump) serves
    /// this route. Only an RPC response route says yes.
    ///
    /// A typed route's queue is the binding's, read by `try_recv` with the route's
    /// QoS; moving frames into the inbox ahead of it would put two queues of the
    /// route's depth in series (R2-2). A carrier route takes frames under its
    /// forwarder's capacity check, by `TransportRuntime::receive`.
    fn pumped(&self) -> bool {
        false
    }

    fn startup_check(&self) -> Result<(), StartupError>;

    fn report(&self) -> RouteReport;

    fn counters(&self) -> &Counters;

    fn id(&self) -> RouteId;
}

/// A received value in its startup slot. Dropping it returns the slot.
///
/// The handle itself contains permanent route state and an index. Native/in-place
/// release retains the no-heap/free contract. Encoded serialized release may
/// destroy declared owned fields and free their allocations; a destructor unwind
/// withholds the index. Resource/panic qualification covers the full lifecycle.
pub struct Received<T: 'static, M: WireMode = Encoded> {
    // Safety invariant: this handle uniquely owns the current initialized slot
    // removed from route's queue, plus its held-credit reservation. take_lease
    // constructs it only after both transfers. No sibling can fabricate/duplicate
    // the tuple; Drop consumes it once, after every borrow from self ends.
    route: &'static TypedInbound<T, M>,
    index: u32,
    _mode: PhantomData<fn() -> M>,
}

impl<T: 'static, M: WireMode> fmt::Debug for Received<T, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Received")
            .field("index", &self.index)
            .finish()
    }
}

// SAFETY: a `Received` owns its slot index exclusively until dropped. Its only
// shared access goes through `Deref`/accessors that read data written before
// publish, which is safe from any thread when `T: Send + Sync`.
unsafe impl<T: Send + Sync, M: WireMode> Send for Received<T, M> {}
// SAFETY: as above.
unsafe impl<T: Send + Sync, M: WireMode> Sync for Received<T, M> {}

impl<T: Send + Sync + 'static> Deref for Received<T, Encoded> {
    type Target = T;

    fn deref(&self) -> &T {
        let value = self.route.values.get(self.index as usize);
        // SAFETY: a `Received` is created only for an index popped from the
        // ready queue, so the value slot exists and its value was decoded before
        // the slot was published. This lease owns the index until dropped.
        match value {
            // SAFETY: Received's publication invariant establishes initialized T
            // and its live lease excludes clear/reuse for this whole borrow.
            Some(value) => match unsafe { value.get() } {
                Some(value) => value,
                // SAFETY: success-only publication requires initialized=true;
                // no clearer can run while this Received lease remains live.
                None => unsafe { core::hint::unreachable_unchecked() },
            },
            None => {
                // SAFETY: unreachable by construction; see above.
                unsafe { core::hint::unreachable_unchecked() }
            }
        }
    }
}

impl<T: StablePayload + Send + Sync + 'static> Received<T, InPlace> {
    /// Borrows the typed payload from the retained native storage, checked.
    ///
    /// # Errors
    /// Reports a frame whose bytes are not a valid `T`, with a fixed-size reason.
    pub fn payload(&self) -> Result<&T, crate::payload::loan::BorrowError> {
        let bytes = self
            .body_bytes()
            .ok_or(crate::payload::loan::BorrowError::Length {
                expected: mem::size_of::<T>(),
                actual: 0,
            })?;
        borrow_checked::<T>(bytes)
    }
}

impl<T: Send + Sync + 'static, M: WireMode> Received<T, M> {
    /// # Safety-usable invariant
    /// Returns this lease's initialized metadata; RX-owner excludes mutation,
    /// owner movement and destruction while self is borrowed. Its ranges remain
    /// immutable and live for exactly such borrows, not for an arbitrary lifetime.
    fn meta(&self) -> &SlotMeta {
        // SAFETY: Received.index's unique initialized RX-owner obligation and
        // this self borrow exclude return/reuse, discharging slot_meta's contract.
        unsafe { self.route.slot_meta(self.index) }
    }

    fn body_bytes(&self) -> Option<&[u8]> {
        self.meta().payload.map(|range| {
            // SAFETY: meta's postcondition ties this range to this live lease.
            // RX-owner preserves its initialized extent/provenance/final address
            // for the returned self borrow, including nonnull empty ranges.
            unsafe { range.as_slice() }
        })
    }

    /// The validated metadata, with token and traceparent borrowed from the frame.
    #[must_use]
    pub fn header(&self) -> RxHeader<'_> {
        let meta = self.meta();
        let text = |range: Option<ByteRange>| {
            range.and_then(|range| {
                // SAFETY: token/traceparent come from self.meta; its postcondition
                // keeps the full initialized range immutable through this borrow.
                core::str::from_utf8(unsafe { range.as_slice() }).ok()
            })
        };
        meta.header
            .clone()
            .with_text(text(meta.token), text(meta.traceparent))
    }

    /// The payload bytes as received, when the slot kept them.
    ///
    /// `None` on a lending route that decoded the payload: its frame went back to
    /// the transport as soon as it was decoded, and the value is what remains.
    #[must_use]
    pub fn payload_bytes(&self) -> Option<&[u8]> {
        self.body_bytes()
    }

    /// Who sent this frame, as reported by the transport.
    #[must_use]
    pub fn peer(&self) -> PeerRef {
        self.meta().peer
    }

    pub(crate) fn reply(&self) -> ReplyToken {
        self.meta().reply
    }
}

impl<T: 'static, M: WireMode> Drop for Received<T, M> {
    fn drop(&mut self) {
        // A native or mixed lease's release is native work: its scope covers
        // the binding's frame destructor, so that code cannot reenter forbidden
        // SDK work either. Its value has no destructor (setup refuses one).
        if self.route.common.carries_native() {
            let _scope = NativeScope::enter();
            self.route.held.fetch_sub(1, Ordering::AcqRel);
            // SAFETY: Received.index owns the sole initialized RX-owner obligation;
            // &mut self at Drop excludes surviving safe borrows of this lease.
            unsafe { self.route.release_lease(self.index) };
            return;
        }
        // A serialized lease ending inside native work runs no destructor
        // there: its release is left due, still charged (R5-01).
        if context::inside_native_work() {
            // SAFETY: release_due needs the sole Received obligation for this
            // index with every derived borrow ended: Received.index's invariant
            // gives the obligation and &mut self at Drop ends every borrow. It is
            // consumed here; nothing uses the index afterwards.
            unsafe { self.route.release_due(self.index) };
            return;
        }
        self.route.held.fetch_sub(1, Ordering::AcqRel);
        // SAFETY: Received.index owns the sole initialized RX-owner obligation;
        // &mut self at Drop excludes surviving safe borrows of this lease.
        unsafe { self.route.release_lease(self.index) };
        // An owner's drop outside native work is one of the route's own paths.
        self.route.finish_due_releases();
    }
}

impl<T: 'static, M: WireMode> TypedInbound<T, M> {
    /// Leaves a serialized lease's release due, because the lease ended inside
    /// native work (R5-01). The slot keeps its frame, its decoded value and the
    /// lease's held credit, all still charged, until one claimant outside
    /// native work releases them ([`Self::finish_due_releases`]). Runs no
    /// destructor or callback, and allocates or waits for nothing.
    /// # Safety
    /// Caller owns the sole Received obligation for this initialized RX-owner
    /// index; all derived borrows have ended. Consumes the obligation.
    unsafe fn release_due(&self, index: u32) {
        let Some(value) = self.values.get(index as usize) else {
            // Unreachable: a serialized route is encoded, with one value slot
            // per index. Without a marker the obligation is withheld, never run
            // here: the slot leaks rather than clean up inside native work.
            return;
        };
        // Raise the hint first, so a claimant that sees the mark never lowers
        // it below zero.
        self.due.fetch_add(1, Ordering::AcqRel);
        // SAFETY: mark_release_due needs the sole live Received obligation for
        // this slot's index with every borrow ended, used no more, and an
        // unmarked slot. The caller supplies the first two and does not use the
        // index again. The slot is unmarked: a mark is cleared by its claim
        // before release_lease returns the index to the free pool, and only a
        // later take can create a lease for that index.
        unsafe { value.mark_release_due() };
    }

    /// Releases every slot left due by a lease that ended inside native work,
    /// as that lease's own drop would have: its frame, its decoded value, its
    /// index and its held credit. Run only by this route's own later
    /// operations (a take, or another lease's drop), outside native work only:
    /// the destruction runs on a path of its route, never in explicit delivery
    /// or another route's work. Bounded by the slot count; each due slot is
    /// claimed by one swap, so a reentrant or concurrent caller skips it. Holds
    /// no SDK lock across the destructors. Not a liveness proof: with no later
    /// operation of this route, a due slot stays owned and charged (R4-G05).
    fn finish_due_releases(&self) {
        if self.due.load(Ordering::Acquire) == 0 || context::inside_native_work() {
            return;
        }
        for (index, value) in self.values.iter().enumerate() {
            if !value.claim_release_due() {
                continue;
            }
            self.due.fetch_sub(1, Ordering::AcqRel);
            // In range: an index is below the slot count, itself below u32::MAX.
            let Ok(index) = u32::try_from(index) else {
                continue;
            };
            // SAFETY: release_lease needs the sole Received obligation for this
            // initialized RX-owner index with every derived borrow ended.
            // claim_release_due's safety-usable invariant just transferred that
            // obligation to this caller, once, after every access of the lease
            // that gave it up; that lease ended every borrow before marking.
            unsafe { self.release_lease(index) };
            self.held.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// # Safety
    /// Caller owns the sole Received obligation for this initialized RX-owner
    /// index; all derived borrows have ended. Consumes the slot after full drop.
    #[allow(
        clippy::unnecessary_operation,
        reason = "The redundant braces are inside unsafe code, which is not edited for a style lint"
    )]
    unsafe fn release_lease(&self, index: u32) {
        // SAFETY: RX-owner and caller contract prove initialized meta/frame and
        // exclusive destruction of frame and decoded value. DecodedSlot::clear
        // receives the unique index after all value borrows ended. FreeIndices.push
        // runs only after complete drop;
        // on unwind it does not run. No view may survive the consumed lease.
        unsafe {
            if let Some(slot) = self.slots.get(index as usize) {
                // SAFETY: a dropping lease owns `index`, whose meta was written before publish.
                let retained = { (*slot.meta.get()).assume_init_ref().retained };
                if retained {
                    // SAFETY: a retained slot holds an initialized frame, and this
                    // is the only drop of it; the index is released just after.
                    {
                        (*slot.frame.get()).assume_init_drop()
                    };
                }
            }
            if let Some(value) = self.values.get(index as usize) {
                value.clear();
            }
            self.free.push(index);
        }
    }
}

// The core gate's init-reach probe (see `init_reach_probe.rs`).
#[cfg(up_rust_init_reach_probe = "transport::inbound")]
#[path = "../init_reach_probe.rs"]
mod init_reach_probe;
