// SPDX-License-Identifier: Apache-2.0
//! An in-process transport without a heap that implements all three transport
//! cores: `SLOTS` slots of `MTU` bytes and up to `SLOTS` open routes.
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Transport.Core`
//! - **Proof bridge:** `UpCoreTransport.Loopback`, `UpCoreTransport.LoopbackCores`,
//!   `UpCoreTransport.LoopbackSlots`, `UpCoreTransport.Refine`
//! - **Bare-metal ELF probes:** `elf:audit_transports`, `elf:audit_bus_snapshot`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, `.bss`-placeable
//!   via [`Loopback::EMPTY`], slot wipe on grant/release, immediate `SendOnly` reclaim.
//!
//! It is the reference implementation that the proofs and hosted `qm/` adapters
//! use, and it works as a loopback inside one ECU. There is one trusted writer,
//! so it admits both admission paths.
//!
//! Slots are wiped when they are granted and again when they are given back, so
//! no byte of an earlier frame is ever visible. In this backend, `slot_mut`
//! can inspect either kind of live writer. Only Owned handoff can supply
//! metadata for a writer that reserved room without a header. Nothing is deferred:
//! `return_loan` frees the slot, a successfully published `SendOnly` slot (no
//! local receiver) is immediately reclaimed and wiped, and `service` has nothing
//! to do.
//!
//! ```
//! use up_core::frame::{AdmissionPath, TransportOrigin};
//! use up_core::profiles::{CompactBus, CompactFrame};
//! use up_core::transport::RxPoll;
//! use up_core::{
//!     EncodingId, RouteDirection, RouteSetup, TopicAddress, UAttributesRef, UStatusCode, UUri,
//!     UZeroCopyTransportCore, WireFormatId, UUID,
//! };
//!
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "/10AB/1/1/8001".parse()?;
//! let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
//! header.encoding = Some(EncodingId(1));
//! let frame = CompactFrame::for_len(&header, Some(8), WireFormatId(1))?;
//!
//! let mut bus = CompactBus::<4, 32>::new(TransportOrigin(1));
//! let (path, both) = (AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional);
//! let setup = RouteSetup::new(path, both, 64, 32)?;
//! let route = bus.prepare_loan_route(&frame, setup)?;
//!
//! let tx = bus.reserve_loan(route, &frame)?;
//! let slot = bus.slot_mut(&tx)?;
//! assert_eq!(slot, [0; 8]);
//! slot[..4].copy_from_slice(b"dma!");
//! assert_eq!(bus.commit_loan(tx, Some(4)), Ok(()));
//!
//! let mark = bus.loan_drain_mark();
//! if let Ok(RxPoll::Frame(loan)) = bus.try_receive_loan(route, mark) {
//!     assert_eq!(bus.view(&loan), Ok(Some(&b"dma!"[..])));
//!     assert_eq!(bus.return_loan(loan), Ok(()));
//! }
//! assert_eq!(bus.free_slots(), 4);
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::frame::{
    AdmissionPath, DrainMark, FrameMeta, FrameMetaRef, PayloadSizing, RouteDirection, RouteHandle,
    RouteSetup, RxRoute, TransportOrigin, TxRoute, WireFormatId,
};
use crate::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use crate::loan::{
    wipe_slice, zero_tail, LoanTransform, UZeroCopyDisjointSlots, UZeroCopyTransformCore,
};
use crate::status::{UCode, UStatusCode};
use crate::transport::{
    copy_frame, copy_into, publish_copy, CommitRefused, HandoffRefused, ReturnRefused, RxCopy,
    RxPoll, ServiceReport, SettledCommitError, UOwnedTransportCore, UTransportCore,
    UZeroCopyRefSubmit, UZeroCopyRx, UZeroCopyTransportCore, UZeroCopyTx,
};
use crate::UUri;

/// The alignment of every loopback slot in bytes.
pub const LOOPBACK_ALIGN: u32 = 64;

/// The storage of one slot, aligned for DMA and cache lines.
#[repr(C, align(64))]
struct Slot<const MTU: usize> {
    bytes: [u8; MTU],
}

impl<const MTU: usize> Slot<MTU> {
    const EMPTY: Self = Self { bytes: [0; MTU] };
}

// Preparation checks addresses only. A receive template needs no message ID.
fn valid_endpoints(source: Option<&UUri>, sink: Option<&UUri>) -> bool {
    let source = match source {
        Some(source) => source,
        None => return false,
    };
    if !source.is_valid() || !source.is_concrete() {
        return false;
    }
    match sink {
        Some(sink) => sink.is_valid(),
        None => true,
    }
}

fn payload_bytes(len: Option<u32>) -> usize {
    match len {
        Some(len) => len as usize,
        None => 0,
    }
}

fn address_ref(address: &Option<UUri>) -> Option<&UUri> {
    match address {
        Some(value) => Some(value),
        None => None,
    }
}

/// One route index. `generation` is that of the open route, or of the next one.
/// The largest generation is never issued, so closing always has a next one.
///
/// Stored flat without `Option<Route>` so [`Self::EMPTY`] is all-zero and static
/// [`Loopback`] instances land in `.bss` (`0 B .data`).
#[cfg_attr(not(charon), derive(Debug))]
struct RouteEntry {
    generation: u32,
    active: bool,
    path: AdmissionPath,
    direction: RouteDirection,
    max_payload_len: u32,
    sizing: PayloadSizing,
    format: WireFormatId,
    source: Option<UUri>,
    sink: Option<UUri>,
}

impl RouteEntry {
    const EMPTY: Self = Self {
        generation: 0,
        active: false,
        path: AdmissionPath::DirectTrustedSealed,
        direction: RouteDirection::SendOnly,
        max_payload_len: 0,
        sizing: PayloadSizing::Bounded,
        format: WireFormatId(0),
        source: None,
        sink: None,
    };

    const fn closed(generation: u32) -> Self {
        Self {
            generation,
            ..Self::EMPTY
        }
    }

    /// A prepared route binds addresses and wire format, never the message ID.
    fn accepts_frame_ref(&self, metadata: &FrameMetaRef<'_>) -> bool {
        self.format == metadata.wire_format()
            && crate::attributes::same_uuri(address_ref(&self.source), metadata.attributes().source)
            && crate::attributes::same_uuri(address_ref(&self.sink), metadata.attributes().sink)
    }

    /// A prepared route binds addresses and wire format, never the message ID.
    fn accepts_frame<const T: usize, const U: usize>(&self, m: &FrameMeta<T, U>) -> bool {
        self.format == m.wire_format()
            && crate::attributes::same_uuri(address_ref(&self.source), m.attributes().source())
            && crate::attributes::same_uuri(address_ref(&self.sink), m.attributes().sink())
    }
}

/// Point-in-time occupancy, high-water mark, and refusal snapshot of a
/// [`Loopback`] pool (`24 B`, `Copy`, all-zero `.bss`, zero secrets).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct LoopbackSnapshot {
    /// Total physical slot capacity (`SLOTS`, clamped to `u16::MAX`).
    pub slots_total: u16,
    /// Instantaneous `Free` slot count.
    pub slots_free: u16,
    /// Instantaneous `Reserved` slot count.
    pub slots_reserved: u16,
    /// Instantaneous `Ready` (queued) slot count.
    pub slots_ready: u16,
    /// Instantaneous `Loaned` slot count.
    pub slots_loaned: u16,
    /// High-water mark of simultaneously non-free slots.
    pub peak_in_use: u16,
    /// Instantaneous number of open routes.
    pub open_routes: u16,
    /// High-water mark of simultaneously open routes.
    pub peak_routes: u16,
    /// Saturating count of reservations refused with [`UCode::ResourceExhausted`].
    pub reserve_exhausted: u32,
    /// Saturating count of queued frames discarded on route retirement.
    pub frames_discarded: u32,
}

const fn clamp_u16(n: usize) -> u16 {
    if n > 65_535 {
        65_535
    } else {
        n as u16
    }
}

const fn clamp_u8(n: u16) -> u8 {
    if n > 255 {
        255
    } else {
        n as u8
    }
}

impl LoopbackSnapshot {
    /// All-zero snapshot for `.bss` static placement (`0 B` `.data`).
    pub const EMPTY: Self = Self {
        slots_total: 0,
        slots_free: 0,
        slots_reserved: 0,
        slots_ready: 0,
        slots_loaned: 0,
        peak_in_use: 0,
        open_routes: 0,
        peak_routes: 0,
        reserve_exhausted: 0,
        frames_discarded: 0,
    };

    /// Encode all 24 bytes in canonical little-endian wire order.
    #[must_use]
    pub const fn to_le_bytes(self) -> [u8; 24] {
        let [a0, a1] = self.slots_total.to_le_bytes();
        let [b0, b1] = self.slots_free.to_le_bytes();
        let [c0, c1] = self.slots_reserved.to_le_bytes();
        let [d0, d1] = self.slots_ready.to_le_bytes();
        let [e0, e1] = self.slots_loaned.to_le_bytes();
        let [f0, f1] = self.peak_in_use.to_le_bytes();
        let [g0, g1] = self.open_routes.to_le_bytes();
        let [h0, h1] = self.peak_routes.to_le_bytes();
        let [r0, r1, r2, r3] = self.reserve_exhausted.to_le_bytes();
        let [x0, x1, x2, x3] = self.frames_discarded.to_le_bytes();
        [
            a0, a1, b0, b1, c0, c1, d0, d1, e0, e1, f0, f1, g0, g1, h0, h1, r0, r1, r2, r3, x0, x1,
            x2, x3,
        ]
    }

    /// Decode a 24-byte little-endian snapshot produced by [`Self::to_le_bytes`].
    #[must_use = "the decoded loopback snapshot"]
    pub const fn from_le_bytes(bytes: [u8; 24]) -> Self {
        let [a0, a1, b0, b1, c0, c1, d0, d1, e0, e1, f0, f1, g0, g1, h0, h1, r0, r1, r2, r3, x0, x1, x2, x3] =
            bytes;
        Self {
            slots_total: u16::from_le_bytes([a0, a1]),
            slots_free: u16::from_le_bytes([b0, b1]),
            slots_reserved: u16::from_le_bytes([c0, c1]),
            slots_ready: u16::from_le_bytes([d0, d1]),
            slots_loaned: u16::from_le_bytes([e0, e1]),
            peak_in_use: u16::from_le_bytes([f0, f1]),
            open_routes: u16::from_le_bytes([g0, g1]),
            peak_routes: u16::from_le_bytes([h0, h1]),
            reserve_exhausted: u32::from_le_bytes([r0, r1, r2, r3]),
            frames_discarded: u32::from_le_bytes([x0, x1, x2, x3]),
        }
    }

    /// Compact 8-byte summary for 64-byte CAN-FD periodic health heartbeats
    /// (`[8 B MonoMs | 48 B FaultCounters | 8 B compact_8b] == 64 B`).
    #[must_use]
    pub const fn compact_8b(self) -> [u8; 8] {
        let exhausted_clamped = if self.reserve_exhausted > 65_535 {
            65_535u16
        } else {
            self.reserve_exhausted as u16
        };
        let [e0, e1] = exhausted_clamped.to_le_bytes();
        [
            clamp_u8(self.slots_free),
            clamp_u8(self.slots_reserved),
            clamp_u8(self.slots_ready),
            clamp_u8(self.slots_loaned),
            clamp_u8(self.peak_in_use),
            clamp_u8(self.peak_routes),
            e0,
            e1,
        ]
    }
}

/// The generation at which a route index is used up.
const LAST_GENERATION: u32 = 0xFFFF_FFFF;

/// An in-process transport of `SLOTS` slots of `MTU` bytes.
///
/// # Stack Budget
///
/// Inline size is approximately `SLOTS * (MTU + size_of::<FrameMeta<TOKEN_CAP, TRACE_CAP>>() + 112)`
/// bytes. Always place multi-slot ECU/Standard/LargeToken buses in `static` `.bss`
/// storage via [`Self::EMPTY`] followed by [`Self::bind_origin`] rather than
/// constructing them on a `<= 4 KiB` bare-metal stack.
///
/// It is neither `Copy` nor `Clone`. `Debug` prints slot states and sizes, and
/// neither payload bytes nor tokens.
///
/// ```compile_fail,E0599
/// let bus = up_core::profiles::CompactBus::<2, 8>::new(up_core::frame::TransportOrigin(1));
/// let fork = bus.clone();
/// ```
#[must_use]
#[cfg_attr(not(charon), derive(Debug))]
pub struct Loopback<
    const SLOTS: usize,
    const MTU: usize,
    const TOKEN_CAP: usize,
    const TRACE_CAP: usize,
> {
    lanes: LeaseTable<SLOTS>,
    slots: [Slot<MTU>; SLOTS],
    metas: [FrameMeta<TOKEN_CAP, TRACE_CAP>; SLOTS],
    meta_present: [bool; SLOTS],
    // Meaningful only for a live reservation without stored metadata.
    owned_present: [bool; SLOTS],
    routes: [RouteEntry; SLOTS],
    peak_in_use: u16,
    peak_routes: u16,
    reserve_exhausted: u32,
    frames_discarded: u32,
}

fn status(code: UCode) -> UStatusCode {
    UStatusCode::from_code(code)
}

fn apply_disjoint_slots<const MTU: usize, X: LoanTransform>(
    rx_slot: &Slot<MTU>,
    rx_meta: &FrameMetaRef<'_>,
    tx_slot: &mut Slot<MTU>,
    tx_cap: u32,
    op: &mut X,
) -> Result<u32, UStatusCode> {
    let input = match rx_meta.payload_len() {
        Some(len) => match rx_slot.bytes.get(..len as usize) {
            Some(bytes) => Some(bytes),
            None => return Err(status(UCode::Internal)),
        },
        None => None,
    };
    let output = match tx_slot.bytes.get_mut(..tx_cap as usize) {
        Some(bytes) => bytes,
        None => return Err(status(UCode::Internal)),
    };
    match op.apply(rx_meta, input, output) {
        Ok(written) => {
            if written <= tx_cap {
                zero_tail(output, written as usize);
                Ok(written)
            } else {
                wipe_slice(output);
                Err(status(UCode::OutOfRange))
            }
        }
        Err(refusal) => {
            wipe_slice(output);
            Err(CommitRefused::not_exposed(refusal).status())
        }
    }
}

fn apply_rx_lt_tx<const MTU: usize, X: LoanTransform>(
    slots: &mut [Slot<MTU>],
    rx_idx: usize,
    rx_meta: &FrameMetaRef<'_>,
    tx_idx: usize,
    tx_cap: u32,
    op: &mut X,
) -> Result<u32, UStatusCode> {
    let (lo, hi) = slots.split_at_mut(tx_idx);
    let rx_slot = match lo.get(rx_idx) {
        Some(slot) => slot,
        None => return Err(status(UCode::Internal)),
    };
    let tx_slot = match hi.get_mut(0) {
        Some(slot) => slot,
        None => return Err(status(UCode::Internal)),
    };
    apply_disjoint_slots(rx_slot, rx_meta, tx_slot, tx_cap, op)
}

fn apply_tx_lt_rx<const MTU: usize, X: LoanTransform>(
    slots: &mut [Slot<MTU>],
    rx_idx: usize,
    rx_meta: &FrameMetaRef<'_>,
    tx_idx: usize,
    tx_cap: u32,
    op: &mut X,
) -> Result<u32, UStatusCode> {
    let (lo, hi) = slots.split_at_mut(rx_idx);
    let tx_slot = match lo.get_mut(tx_idx) {
        Some(slot) => slot,
        None => return Err(status(UCode::Internal)),
    };
    let rx_slot = match hi.get(0) {
        Some(slot) => slot,
        None => return Err(status(UCode::Internal)),
    };
    apply_disjoint_slots(rx_slot, rx_meta, tx_slot, tx_cap, op)
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    /// An empty loopback whose handles and tokens carry `origin`. Give each
    /// transport its own origin. Prefer `static` placement with [`Self::EMPTY`]
    /// and [`Self::bind_origin`] on constrained bare-metal stacks.
    #[must_use = "a new loopback"]
    pub fn new(origin: TransportOrigin) -> Self {
        Loopback {
            lanes: LeaseTable::new(origin),
            slots: core::array::from_fn(|_| Slot::<MTU>::EMPTY),
            metas: core::array::from_fn(|_| FrameMeta::<TOKEN_CAP, TRACE_CAP>::EMPTY),
            meta_present: [false; SLOTS],
            owned_present: [false; SLOTS],
            routes: core::array::from_fn(|_| RouteEntry::EMPTY),
            peak_in_use: 0,
            peak_routes: 0,
            reserve_exhausted: 0,
            frames_discarded: 0,
        }
    }

    /// The origin of the handles and tokens this loopback issues.
    #[must_use = "the transport origin"]
    pub const fn origin(&self) -> TransportOrigin {
        self.lanes.origin()
    }

    /// Whether this loopback is still at its virgin `.bss` state (`TransportOrigin(0)`, no route
    /// ever opened, and no slot ever reserved).
    #[must_use]
    pub fn is_pristine(&self) -> bool {
        if !self.lanes.is_pristine() {
            return false;
        }
        let mut index: usize = 0;
        while index < SLOTS {
            match self.routes.get(index) {
                Some(entry) => {
                    if entry.active || entry.generation != 0 {
                        return false;
                    }
                }
                None => return false,
            }
            // `index < SLOTS <= usize::MAX`, so the increment never wraps.
            index = index.wrapping_add(1);
        }
        true
    }

    /// Assign a transport origin once at boot on a virgin `.bss` loopback (`0` routes or slots
    /// ever used).
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] if an origin was already bound or any route or slot was used.
    #[must_use = "handle a loopback that is no longer pristine"]
    pub fn bind_origin(&mut self, origin: TransportOrigin) -> Result<(), UStatusCode> {
        if !self.is_pristine() {
            return Err(status(UCode::FailedPrecondition));
        }
        self.lanes.bind_origin_pristine(origin)
    }

    /// The number of free slots.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        self.lanes.free_slots()
    }

    fn free_slot_is_wiped(&self, index: usize) -> bool {
        match self.lanes.state(index) {
            Some(LeaseState::Free) => {}
            _ => return true,
        }
        let payload_clean = match self.slots.get(index) {
            Some(slot) => slice_all_zero(&slot.bytes, 0),
            None => return false,
        };
        let flag_clean = match self.meta_present.get(index) {
            Some(present) => !*present,
            None => return false,
        };
        let frame_meta = match self.metas.get(index) {
            Some(entry) => entry,
            None => return false,
        };
        let attrs = frame_meta.attributes();
        let p_len = frame_meta.payload_len().is_none();
        let fmt = frame_meta.wire_format().0 == 0;
        let kind = attrs.kind().is_none();
        let id = attrs.id().is_none();
        let src = attrs.source().is_none();
        let snk = attrs.sink().is_none();
        let prio = attrs.priority() == 0;
        let ttl = attrs.ttl() == 0;
        let perm = attrs.permission_level().is_none();
        let tok = attrs.token().is_none();
        let req = attrs.request_id().is_none();
        let comm = attrs.commstatus().is_none();
        let trace = attrs.traceparent().is_none();
        let enc = attrs.encoding().is_none();
        payload_clean
            && flag_clean
            && p_len
            && fmt
            && kind
            && id
            && src
            && snk
            && prio
            && ttl
            && perm
            && tok
            && req
            && comm
            && trace
            && enc
    }

    /// Checks that every slot currently in [`LeaseState::Free`] has all-zero payload bytes
    /// and cleared metadata, without claiming, mutating, or exposing slot bytes.
    #[must_use]
    pub fn verify_free_slots_wiped(&self) -> bool {
        let mut clean = true;
        let mut index: usize = 0;
        while index < SLOTS {
            if !self.free_slot_is_wiped(index) {
                clean = false;
            }
            // `index < SLOTS <= usize::MAX`, so the increment never wraps.
            index = index.wrapping_add(1);
        }
        clean
    }

    /// Checks that every byte past the published payload length of `loan` (`written..MTU`)
    /// is zeroed, without claiming, mutating, or exposing slot bytes.
    #[must_use]
    pub fn verify_loan_tail_wiped(&self, loan: &RxLease) -> bool {
        let written = match self.lanes.ready_len(loan) {
            Ok(len) => len as usize,
            Err(_) => return false,
        };
        if written > MTU {
            return false;
        }
        match self.slots.get(loan.slot() as usize) {
            Some(slot) => slice_all_zero(&slot.bytes, written),
            None => false,
        }
    }

    /// Whether route slot `index` currently holds an admitted route.
    fn route_is_open(&self, index: usize) -> bool {
        match self.routes.get(index) {
            Some(entry) => entry.active,
            None => false,
        }
    }

    /// Count currently open routes.
    fn open_route_count(&self) -> u16 {
        let mut count: u16 = 0;
        let mut index: usize = 0;
        while index < SLOTS {
            if self.route_is_open(index) {
                count = count.saturating_add(1);
            }
            index = index.wrapping_add(1);
        }
        count
    }

    /// Pull a `24 B` `Copy` telemetry snapshot of slot occupancy, route counts,
    /// high-water marks, and exhaustion/discard totals (`#[inline(never)]` keeps
    /// hot callers' stack untouched).
    #[inline(never)]
    pub fn snapshot(&self) -> LoopbackSnapshot {
        let mut free: u16 = 0;
        let mut reserved: u16 = 0;
        let mut ready: u16 = 0;
        let mut loaned: u16 = 0;
        let mut index: usize = 0;
        while index < SLOTS {
            if let Some(state) = self.lanes.state(index) {
                match state {
                    LeaseState::Free => free = free.saturating_add(1),
                    LeaseState::Reserved => reserved = reserved.saturating_add(1),
                    LeaseState::Ready => ready = ready.saturating_add(1),
                    LeaseState::Loaned => loaned = loaned.saturating_add(1),
                }
            }
            index = index.wrapping_add(1);
        }
        LoopbackSnapshot {
            slots_total: clamp_u16(SLOTS),
            slots_free: free,
            slots_reserved: reserved,
            slots_ready: ready,
            slots_loaned: loaned,
            peak_in_use: self.peak_in_use,
            open_routes: self.open_route_count(),
            peak_routes: self.peak_routes,
            reserve_exhausted: self.reserve_exhausted,
            frames_discarded: self.frames_discarded,
        }
    }

    /// Reset high-water marks to current instantaneous slot and route occupancy.
    pub fn reset_peaks(&mut self) {
        self.peak_in_use = clamp_u16(SLOTS.saturating_sub(self.lanes.free_slots()));
        self.peak_routes = self.open_route_count();
    }

    /// The open route that `route` names.
    fn route(&self, route: RouteHandle) -> Result<&RouteEntry, UStatusCode> {
        if route.origin() != self.lanes.origin() {
            return Err(status(UCode::NotFound));
        }
        match self.routes.get(route.index() as usize) {
            Some(entry) => {
                if entry.active && entry.generation == route.generation() {
                    Ok(entry)
                } else {
                    Err(status(UCode::NotFound))
                }
            }
            None => Err(status(UCode::NotFound)),
        }
    }

    /// Require a concrete source and a valid optional sink, including filters.
    /// The alignment must be at most 64 bytes and the
    /// largest payload at most `MTU` bytes. Metadata is never encoded, so any
    /// metadata limit is met.
    fn admit_route_parts(
        &mut self,
        source: Option<&UUri>,
        sink: Option<&UUri>,
        format: WireFormatId,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        if !valid_endpoints(source, sink) {
            return Err(status(UCode::InvalidArgument));
        }
        if setup.align() > LOOPBACK_ALIGN {
            return Err(status(UCode::FailedPrecondition));
        }
        if setup.max_payload_len() as usize > MTU {
            return Err(status(UCode::ResourceExhausted));
        }
        let index = match self.first_closed_route() {
            Some(index) => index,
            None => return Err(status(UCode::ResourceExhausted)),
        };
        if index > 0xFFFF_FFFF {
            return Err(status(UCode::OutOfRange));
        }
        let generation = match self.routes.get(index) {
            Some(entry) => entry.generation,
            None => return Err(status(UCode::ResourceExhausted)),
        };
        self.set_route(
            index,
            RouteEntry {
                generation,
                active: true,
                path: setup.path(),
                direction: setup.direction(),
                max_payload_len: setup.max_payload_len(),
                sizing: setup.sizing(),
                format,
                source: crate::attributes::copy_uuri(source),
                sink: crate::attributes::copy_uuri(sink),
            },
        );
        let open_count = self.open_route_count();
        if open_count > self.peak_routes {
            self.peak_routes = open_count;
        }
        Ok(RouteHandle::new(
            self.lanes.origin(),
            index as u32,
            generation,
        ))
    }

    /// Admit a route described by a borrowed [`FrameMetaRef`].
    fn admit_route_ref(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        let header = metadata.attributes();
        self.admit_route_parts(header.source, header.sink, metadata.wire_format(), setup)
    }

    /// Admit a route described by an owned [`FrameMeta`].
    fn admit_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        let header = metadata.attributes();
        self.admit_route_parts(
            header.source(),
            header.sink(),
            metadata.wire_format(),
            setup,
        )
    }

    /// The first route index that is closed and not used up.
    fn first_closed_route(&self) -> Option<usize> {
        let mut index: usize = 0;
        while index < SLOTS {
            match self.routes.get(index) {
                Some(entry) => {
                    if !entry.active && entry.generation != LAST_GENERATION {
                        return Some(index);
                    }
                }
                None => return None,
            }
            index = match index.checked_add(1) {
                Some(next) => next,
                None => return None,
            };
        }
        None
    }

    /// Store a route entry (no effect past the last index).
    fn set_route(&mut self, index: usize, entry: RouteEntry) {
        if let Some(target) = self.routes.get_mut(index) {
            *target = entry;
        }
    }

    /// Close an open route and drop its queued frames. A route that this
    /// loopback closed before stays closed.
    fn retire_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        if route.origin() != self.lanes.origin() {
            return Err(status(UCode::NotFound));
        }
        let index = route.index() as usize;
        let entry = match self.routes.get(index) {
            Some(entry) => entry,
            None => return Err(status(UCode::NotFound)),
        };
        if route.generation() < entry.generation {
            return Ok(());
        }
        if route.generation() > entry.generation || !entry.active {
            return Err(status(UCode::NotFound));
        }
        let next = match entry.generation.checked_add(1) {
            Some(next) => next,
            // Unreachable: the last generation is never opened.
            None => return Err(status(UCode::Internal)),
        };
        self.set_route(index, RouteEntry::closed(next));
        self.discard_queued(route);
        Ok(())
    }

    /// Drop every frame that is queued on `route`, and wipe its slot.
    fn discard_queued(&mut self, route: RouteHandle) {
        let mut index: usize = 0;
        while index < SLOTS {
            if index <= 0xFFFF_FFFF && self.lanes.discard(index as u32, route) {
                self.frames_discarded = self.frames_discarded.saturating_add(1);
                self.wipe(index);
            }
            // `index < SLOTS <= usize::MAX`, so the increment never wraps.
            index = index.wrapping_add(1);
        }
    }

    /// Wipe every slot payload and inline metadata entry, close every open route,
    /// and reset every lane back to [`LeaseState::Free`]
    /// at its next generation.
    ///
    /// Call this on ECU mode reset or before dropping a [`Loopback`] so no
    /// residual payloads or credentials remain in RAM. All previously issued
    /// [`RouteHandle`], [`TxReservation`], and [`RxLease`] tokens are invalidated.
    #[inline(never)]
    pub fn clear_all(&mut self) {
        self.lanes.clear_all();
        let mut index: usize = 0;
        while index < SLOTS {
            self.wipe(index);
            if let Some(present) = self.owned_present.get_mut(index) {
                *present = false;
            }
            if let Some(entry) = self.routes.get_mut(index) {
                if entry.active {
                    let next = match entry.generation.checked_add(1) {
                        Some(next) => next,
                        None => entry.generation,
                    };
                    *entry = RouteEntry::closed(next);
                }
            }
            // `index < SLOTS <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
        self.peak_in_use = 0;
        self.peak_routes = 0;
        self.reserve_exhausted = 0;
        self.frames_discarded = 0;
    }

    /// Zero a slot's bytes (no effect past the last slot).
    fn wipe_bytes(&mut self, slot: usize) {
        if let Some(target) = self.slots.get_mut(slot) {
            wipe_slice(target.bytes.as_mut_slice());
        }
    }

    /// Store a slot's metadata in place from a preflighted [`FrameMetaRef`].
    #[inline(never)]
    fn set_meta_ref(&mut self, slot: usize, metadata: &FrameMetaRef<'_>) {
        if let (Some(target), Some(present)) =
            (self.metas.get_mut(slot), self.meta_present.get_mut(slot))
        {
            FrameMeta::write_slot_ref(metadata, target, present);
        }
    }

    /// Store a slot's metadata in place (no effect past the last slot).
    #[inline(never)]
    fn set_meta(&mut self, slot: usize, metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>) {
        if let (Some(target), Some(present)) =
            (self.metas.get_mut(slot), self.meta_present.get_mut(slot))
        {
            metadata.write_slot(target, present);
        }
    }

    /// Clear a slot's metadata in place (no effect past the last slot).
    #[inline(never)]
    fn clear_meta(&mut self, slot: usize) {
        if let (Some(target), Some(present)) =
            (self.metas.get_mut(slot), self.meta_present.get_mut(slot))
        {
            if *present {
                *present = false;
                target.clear();
            }
        }
    }

    /// Zero a slot and drop its metadata.
    fn wipe(&mut self, slot: usize) {
        self.wipe_bytes(slot);
        self.clear_meta(slot);
    }

    /// Claim a zeroed slot of `len` bytes on an open route that sends.
    fn claim(
        &mut self,
        route: RouteHandle,
        max_payload_len: u32,
        len: usize,
    ) -> Result<TxReservation, UStatusCode> {
        if len > max_payload_len as usize {
            return Err(status(UCode::InvalidArgument));
        }
        match self.lanes.reserve(route, len as u32) {
            Ok(reservation) => {
                let in_use = clamp_u16(SLOTS.saturating_sub(self.lanes.free_slots()));
                if in_use > self.peak_in_use {
                    self.peak_in_use = in_use;
                }
                self.wipe(reservation.slot() as usize);
                Ok(reservation)
            }
            Err(refusal) => {
                if refusal == UStatusCode::RESOURCE_EXHAUSTED {
                    self.reserve_exhausted = self.reserve_exhausted.saturating_add(1);
                }
                Err(refusal)
            }
        }
    }

    /// The open route that `route` names, if it sends.
    fn sending(&self, route: RouteHandle) -> Result<&RouteEntry, UStatusCode> {
        match self.route(route) {
            Ok(entry) => {
                if entry.direction.allows_send() {
                    Ok(entry)
                } else {
                    Err(status(UCode::FailedPrecondition))
                }
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Claim a slot for the frame described by `metadata` without an owned [`FrameMeta`].
    fn reserve_frame_ref(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<TxReservation, UStatusCode> {
        let entry = match self.sending(route) {
            Ok(entry) => entry,
            Err(refusal) => return Err(refusal),
        };
        if !entry.accepts_frame_ref(metadata) {
            return Err(status(UCode::InvalidArgument));
        }
        match metadata.validate_for_send() {
            Ok(()) => {}
            Err(refusal) => return Err(refusal),
        }
        let len = payload_bytes(metadata.payload_len());
        let max_payload_len = entry.max_payload_len;
        if len > max_payload_len as usize {
            return Err(status(UCode::InvalidArgument));
        }
        if crate::attributes::text_too_long(metadata.attributes().token, TOKEN_CAP) {
            return Err(status(UCode::ResourceExhausted));
        }
        if crate::attributes::text_too_long(metadata.attributes().traceparent, TRACE_CAP) {
            return Err(status(UCode::ResourceExhausted));
        }
        match self.claim(route, max_payload_len, len) {
            Ok(reservation) => {
                self.set_meta_ref(reservation.slot() as usize, metadata);
                Ok(reservation)
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Claim a slot for the frame that `metadata` describes and store the
    /// metadata with it.
    fn reserve_frame(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<TxReservation, UStatusCode> {
        let entry = match self.sending(route) {
            Ok(entry) => entry,
            Err(refusal) => return Err(refusal),
        };
        if !entry.accepts_frame(metadata) {
            return Err(status(UCode::InvalidArgument));
        }
        match metadata.validate_for_send() {
            Ok(()) => {}
            Err(refusal) => return Err(refusal),
        }
        let len = match metadata.payload_len() {
            Some(len) => len as usize,
            None => 0,
        };
        let max_payload_len = entry.max_payload_len;
        if len > max_payload_len as usize {
            return Err(status(UCode::InvalidArgument));
        }
        match self.claim(route, max_payload_len, len) {
            Ok(reservation) => {
                self.set_meta(reservation.slot() as usize, metadata);
                Ok(reservation)
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// The reserved bytes of a slot.
    fn writable(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        let len = match self.lanes.reserved(reservation) {
            Ok(found) => found.1 as usize,
            Err(refusal) => return Err(refusal),
        };
        match self.slots.get_mut(reservation.slot() as usize) {
            Some(slot) => match slot.bytes.get_mut(..len) {
                Some(bytes) => Ok(bytes),
                None => Err(status(UCode::Internal)),
            },
            None => Err(status(UCode::Internal)),
        }
    }

    /// Give up a reservation and wipe its slot.
    fn give_up(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        let slot = reservation.slot() as usize;
        match self.lanes.abort(reservation) {
            Ok(()) => {
                self.wipe(slot);
                Ok(())
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Record the written length in the slot's metadata. False, with nothing
    /// changed, when the length is not admitted, the route no longer matches,
    /// or no metadata was reserved.
    ///
    /// Stored metadata was already validated on slot admission (`reserve_frame`
    /// or `accepts`), and `record_written` preserves payload presence, so
    /// re-running `validate_for_send` here is unnecessary.
    fn seal(
        &mut self,
        slot: usize,
        sizing: PayloadSizing,
        route_ok: bool,
        written: Option<u32>,
    ) -> bool {
        match self.meta_present.get(slot) {
            Some(true) => {}
            _ => return false,
        }
        if !route_ok {
            return false;
        }
        match self.metas.get_mut(slot) {
            Some(metadata) => metadata.record_written(sizing, written).is_ok(),
            None => false,
        }
    }

    /// Recheck the stored header before sealing.
    fn matches_slot(&self, entry: &RouteEntry, slot: usize) -> bool {
        match (self.meta_present.get(slot), self.metas.get(slot)) {
            (Some(true), Some(metadata)) => entry.accepts_frame(metadata),
            _ => false,
        }
    }

    /// Publish a reserved slot. A live reservation is consumed whatever the
    /// outcome, and a refused slot is wiped. On a `SendOnly` route (no local
    /// receiver), a successfully published slot is immediately reclaimed and
    /// wiped.
    fn publish(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        let route = match self.lanes.reserved(&reservation) {
            Ok(found) => found.0,
            Err(_) => return Err(CommitRefused::rejected(self.lanes.origin(), reservation)),
        };
        let slot_id = reservation.slot();
        let slot = slot_id as usize;
        let (sizing, route_ok, receives) = match self.route(route) {
            Ok(entry) => {
                let route_ok = self.matches_slot(entry, slot);
                let receives = entry.direction.allows_receive();
                (entry.sizing, route_ok, receives)
            }
            Err(refusal) => {
                let _aborted = self.give_up(reservation);
                return Err(CommitRefused::not_exposed(refusal));
            }
        };
        if !self.seal(slot, sizing, route_ok, written) {
            let _aborted = self.give_up(reservation);
            return Err(CommitRefused::not_exposed(status(UCode::InvalidArgument)));
        }
        let len = match written {
            Some(len) => len,
            None => 0,
        };
        match self.lanes.commit(reservation, len) {
            Ok(()) => {
                if !receives {
                    let _ = self.lanes.discard(slot_id, route);
                    self.wipe(slot);
                }
                Ok(())
            }
            Err(refusal) => {
                self.wipe(slot);
                Err(refusal)
            }
        }
    }

    /// Loan the oldest frame of an open route that receives.
    fn take(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<Option<RxLease>, UStatusCode> {
        match self.route(route) {
            Ok(entry) => {
                if entry.direction.allows_receive() {
                    Ok(self.lanes.take_ready(route, mark))
                } else {
                    Err(status(UCode::FailedPrecondition))
                }
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// The loaned frame's metadata.
    fn described(&self, loan: &RxLease) -> Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode> {
        match self.lanes.ready_len(loan) {
            Ok(_) => {}
            Err(refusal) => return Err(refusal),
        }
        let slot = loan.slot() as usize;
        match (self.meta_present.get(slot), self.metas.get(slot)) {
            (Some(true), Some(metadata)) => Ok(metadata),
            _ => Err(status(UCode::Internal)),
        }
    }

    /// The loaned frame's metadata as a capacity-erased borrowed view.
    fn described_ref(&self, loan: &RxLease) -> Result<FrameMetaRef<'_>, UStatusCode> {
        match self.described(loan) {
            Ok(metadata) => Ok(metadata.as_frame_ref()),
            Err(refusal) => Err(refusal),
        }
    }

    /// The loaned payload, or `None` when it is absent.
    fn readable(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        let len = match self.described(loan) {
            Ok(metadata) => match metadata.payload_len() {
                Some(len) => len as usize,
                None => return Ok(None),
            },
            Err(refusal) => return Err(refusal),
        };
        match self.slots.get(loan.slot() as usize) {
            Some(slot) => match slot.bytes.get(..len) {
                Some(bytes) => Ok(Some(bytes)),
                None => Err(status(UCode::Internal)),
            },
            None => Err(status(UCode::Internal)),
        }
    }

    /// Return a loan and wipe its slot.
    fn give_back(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        let slot = loan.slot() as usize;
        match self.lanes.release(loan) {
            Ok(()) => {
                self.wipe(slot);
                Ok(())
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Copy the oldest frame of `route` below `mark` out. A frame that does not
    /// fit `payload_out` stays queued at its place.
    fn receive_copy(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload_out: &mut [u8],
    ) -> Result<RxCopy, UStatusCode> {
        let loan = match self.take(route, mark) {
            Ok(Some(loan)) => loan,
            Ok(None) => return Ok(RxCopy::Empty),
            Err(refusal) => return Err(refusal),
        };
        let copied = copy_frame(
            self.readable(&loan),
            self.described(&loan),
            metadata_out,
            payload_out,
        );
        match copied {
            Ok(frame) => match self.give_back(loan) {
                Ok(()) => Ok(frame),
                Err(refusal) => Err(refusal.status()),
            },
            Err(refusal) => {
                let _kept = self.lanes.unloan(loan);
                Err(refusal)
            }
        }
    }

    /// Reserve `len` bytes for an owned handoff, which brings the metadata.
    fn reserve_room(
        &mut self,
        route: RouteHandle,
        len: Option<usize>,
    ) -> Result<TxReservation, UStatusCode> {
        let entry = match self.sending(route) {
            Ok(entry) => entry,
            Err(refusal) => return Err(refusal),
        };
        let capacity = match len {
            Some(n) => n,
            None => 0,
        };
        let max_payload_len = entry.max_payload_len;
        match self.claim(route, max_payload_len, capacity) {
            Ok(tx) => {
                if let Some(present) = self.owned_present.get_mut(tx.slot() as usize) {
                    *present = len.is_some();
                }
                Ok(tx)
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Only an Owned reservation leaves metadata unset. Check the original
    /// payload presence independently of the numeric capacity.
    fn check_owned(&self, slot: usize, present: bool) -> Result<(), UStatusCode> {
        match self.meta_present.get(slot) {
            Some(false) => {}
            _ => return Err(status(UCode::FailedPrecondition)),
        }
        match self.owned_present.get(slot) {
            Some(expected) => {
                if *expected == present {
                    Ok(())
                } else {
                    Err(status(UCode::InvalidArgument))
                }
            }
            None => Err(status(UCode::Internal)),
        }
    }

    /// Whether `metadata` and `payload` belong together and fit a reservation of
    /// `capacity` bytes on `route`.
    fn accepts(
        &self,
        route: RouteHandle,
        capacity: u32,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        let entry = match self.route(route) {
            Ok(entry) => entry,
            Err(refusal) => return Err(refusal),
        };
        let fits = match metadata.payload_len() {
            Some(len) => entry.sizing.admits(Some(capacity), Some(len)),
            None => true,
        };
        if fits && entry.accepts_frame(metadata) && metadata.describes(payload) {
            metadata.validate_for_send()
        } else {
            Err(status(UCode::InvalidArgument))
        }
    }

    /// Copy `payload` to the front of a reserved slot.
    fn fill(&mut self, reservation: &TxReservation, payload: Option<&[u8]>) -> bool {
        match payload {
            Some(bytes) => match self.writable(reservation) {
                Ok(slot) => copy_into(slot, 0, bytes),
                Err(_) => false,
            },
            None => true,
        }
    }

    /// Hand a frame off into a reservation.
    fn hand_off(
        &mut self,
        reservation: TxReservation,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload: Option<&[u8]>,
    ) -> Result<(), HandoffRefused> {
        let found = match self.lanes.reserved(&reservation) {
            Ok(found) => found,
            Err(refusal) => return Err(kept(refusal, reservation)),
        };
        match self.check_owned(reservation.slot() as usize, payload.is_some()) {
            Ok(()) => {}
            Err(refusal) => return Err(kept(refusal, reservation)),
        }
        match self.accepts(found.0, found.1, metadata, payload) {
            Ok(()) => {}
            Err(refusal) => return Err(kept(refusal, reservation)),
        }
        if !self.fill(&reservation, payload) {
            return Err(kept(status(UCode::Internal), reservation));
        }
        self.set_meta(reservation.slot() as usize, metadata);
        match self.publish(reservation, metadata.payload_len()) {
            Ok(()) => Ok(()),
            Err(refusal) => Err(HandoffRefused::not_exposed(refusal.status(), None)),
        }
    }
}

/// A refusal that leaves the caller's reservation as it was.
fn kept(status: UStatusCode, reservation: TxReservation) -> HandoffRefused {
    HandoffRefused::not_exposed(status, Some(reservation))
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn prepare_loan_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.admit_route(metadata, setup)
    }

    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        self.retire_route(route)
    }

    fn admission(&self, route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        match self.route(route) {
            Ok(entry) => Ok(entry.path),
            Err(refusal) => Err(refusal),
        }
    }

    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<TxReservation, UStatusCode> {
        self.reserve_frame(route, metadata)
    }

    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        self.writable(reservation)
    }

    fn commit_loan(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        self.publish(reservation, written)
    }

    fn abort_loan(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        self.give_up(reservation)
    }

    fn loan_drain_mark(&self) -> DrainMark {
        self.lanes.drain_mark()
    }

    fn try_receive_loan(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode> {
        match self.take(route, mark) {
            Ok(Some(loan)) => Ok(RxPoll::Frame(loan)),
            Ok(None) => Ok(RxPoll::Empty),
            Err(refusal) => Err(refusal),
        }
    }

    fn view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        self.readable(loan)
    }

    fn lease_meta(&self, loan: &RxLease) -> Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode> {
        self.described(loan)
    }

    fn return_loan(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        self.give_back(loan)
    }

    fn service(&mut self, _work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        Ok(ServiceReport {
            completed: 0,
            faulted: 0,
            more_work: false,
        })
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UTransportCore<TOKEN_CAP, TRACE_CAP> for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn prepare_classic_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.admit_route(metadata, setup)
    }

    fn send(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload: Option<&[u8]>,
    ) -> Result<(), SettledCommitError> {
        match publish_copy(self, route, metadata, payload) {
            Ok(()) => Ok(()),
            Err(refusal) => match refusal.into_settled() {
                Ok(settled) => Err(settled),
                Err(debt) => Err(SettledCommitError::not_exposed(debt.status())),
            },
        }
    }

    fn classic_drain_mark(&self) -> DrainMark {
        self.lanes.drain_mark()
    }

    fn try_receive_classic(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload_out: &mut [u8],
    ) -> Result<RxCopy, UStatusCode> {
        self.receive_copy(route, mark, metadata_out, payload_out)
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UOwnedTransportCore<TOKEN_CAP, TRACE_CAP> for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn prepare_owned_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.admit_route(metadata, setup)
    }

    fn reserve_owned(
        &mut self,
        route: RouteHandle,
        len: Option<usize>,
    ) -> Result<TxReservation, UStatusCode> {
        self.reserve_room(route, len)
    }

    fn handoff(
        &mut self,
        reservation: TxReservation,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload: Option<&[u8]>,
    ) -> Result<(), HandoffRefused> {
        self.hand_off(reservation, metadata, payload)
    }

    fn abort_owned(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        self.give_up(reservation)
    }

    fn owned_drain_mark(&self) -> DrainMark {
        self.lanes.drain_mark()
    }

    fn try_receive_owned(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        metadata_out: &mut FrameMeta<TOKEN_CAP, TRACE_CAP>,
        payload_out: &mut [u8],
    ) -> Result<RxCopy, UStatusCode> {
        self.receive_copy(route, mark, metadata_out, payload_out)
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UZeroCopyRefSubmit for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn prepare_loan_route_ref(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.admit_route_ref(metadata, setup)
    }

    fn reserve_loan_ref(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<TxReservation, UStatusCode> {
        self.reserve_frame_ref(route, metadata)
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UZeroCopyTx for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn reserve_tx_ref(
        &mut self,
        route: TxRoute,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<TxReservation, UStatusCode> {
        self.reserve_frame_ref(route.handle(), metadata)
    }

    fn tx_slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        self.writable(reservation)
    }

    fn commit_tx(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        self.publish(reservation, written)
    }

    fn abort_tx(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        self.give_up(reservation)
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UZeroCopyRx for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn rx_drain_mark(&self) -> DrainMark {
        self.lanes.drain_mark()
    }

    fn try_receive_rx(&mut self, route: RxRoute, mark: DrainMark) -> Result<RxPoll, UStatusCode> {
        match self.take(route.handle(), mark) {
            Ok(Some(loan)) => Ok(RxPoll::Frame(loan)),
            Ok(None) => Ok(RxPoll::Empty),
            Err(refusal) => Err(refusal),
        }
    }

    fn rx_view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        self.readable(loan)
    }

    fn rx_meta_ref(&self, loan: &RxLease) -> Result<FrameMetaRef<'_>, UStatusCode> {
        self.described_ref(loan)
    }

    fn return_rx(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        self.give_back(loan)
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UZeroCopyTransformCore<TOKEN_CAP, TRACE_CAP> for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    #[inline(never)]
    fn transform_into<X: LoanTransform>(
        &mut self,
        rx: &RxLease,
        tx: &TxReservation,
        op: &mut X,
    ) -> Result<u32, UStatusCode> {
        match self.lanes.ready_len(rx) {
            Ok(_) => {}
            Err(refusal) => return Err(refusal),
        }
        let tx_cap = match self.lanes.reserved(tx) {
            Ok(found) => found.1,
            Err(refusal) => return Err(refusal),
        };
        let rx_idx = rx.slot() as usize;
        let tx_idx = tx.slot() as usize;
        if rx_idx == tx_idx {
            return Err(status(UCode::FailedPrecondition));
        }
        if rx_idx >= SLOTS || tx_idx >= SLOTS {
            return Err(status(UCode::Internal));
        }
        let rx_meta = match (self.meta_present.get(rx_idx), self.metas.get(rx_idx)) {
            (Some(true), Some(metadata)) => metadata,
            _ => return Err(status(UCode::Internal)),
        };
        let rx_meta_ref = rx_meta.as_frame_ref();
        if rx_idx < tx_idx {
            apply_rx_lt_tx(
                self.slots.as_mut_slice(),
                rx_idx,
                &rx_meta_ref,
                tx_idx,
                tx_cap,
                op,
            )
        } else {
            apply_tx_lt_rx(
                self.slots.as_mut_slice(),
                rx_idx,
                &rx_meta_ref,
                tx_idx,
                tx_cap,
                op,
            )
        }
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    UZeroCopyDisjointSlots for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    #[inline(never)]
    fn disjoint_slots_mut(
        &mut self,
        rx: &RxLease,
        tx: &TxReservation,
    ) -> Result<(&mut [u8], &[u8], bool), UStatusCode> {
        match self.lanes.ready_len(rx) {
            Ok(_) => {}
            Err(refusal) => return Err(refusal),
        }
        let tx_cap = match self.lanes.reserved(tx) {
            Ok(found) => found.1 as usize,
            Err(refusal) => return Err(refusal),
        };
        let rx_idx = rx.slot() as usize;
        let tx_idx = tx.slot() as usize;
        if rx_idx == tx_idx {
            return Err(status(UCode::FailedPrecondition));
        }
        if rx_idx >= SLOTS || tx_idx >= SLOTS {
            return Err(status(UCode::Internal));
        }
        let rx_len = match (self.meta_present.get(rx_idx), self.metas.get(rx_idx)) {
            (Some(true), Some(metadata)) => metadata.payload_len(),
            _ => return Err(status(UCode::Internal)),
        };
        let (rx_slice_len, rx_has_payload) = match rx_len {
            Some(len) => (len as usize, true),
            None => (0, false),
        };
        let slots = self.slots.as_mut_slice();
        if rx_idx < tx_idx {
            let (left, right) = slots.split_at_mut(tx_idx);
            let rx_slot = match left.get(rx_idx) {
                Some(slot) => slot,
                None => return Err(status(UCode::Internal)),
            };
            let tx_slot = match right.get_mut(0) {
                Some(slot) => slot,
                None => return Err(status(UCode::Internal)),
            };
            let rx_bytes = match rx_slot.bytes.get(..rx_slice_len) {
                Some(bytes) => bytes,
                None => return Err(status(UCode::Internal)),
            };
            let output = match tx_slot.bytes.get_mut(..tx_cap) {
                Some(bytes) => bytes,
                None => return Err(status(UCode::Internal)),
            };
            Ok((output, rx_bytes, rx_has_payload))
        } else {
            let (left, right) = slots.split_at_mut(rx_idx);
            let tx_slot = match left.get_mut(tx_idx) {
                Some(slot) => slot,
                None => return Err(status(UCode::Internal)),
            };
            let rx_slot = match right.get(0) {
                Some(slot) => slot,
                None => return Err(status(UCode::Internal)),
            };
            let rx_bytes = match rx_slot.bytes.get(..rx_slice_len) {
                Some(bytes) => bytes,
                None => return Err(status(UCode::Internal)),
            };
            let output = match tx_slot.bytes.get_mut(..tx_cap) {
                Some(bytes) => bytes,
                None => return Err(status(UCode::Internal)),
            };
            Ok((output, rx_bytes, rx_has_payload))
        }
    }
}

macro_rules! repeat_const {
    ($val:expr; 1) => {
        [$val]
    };
    ($val:expr; 2) => {
        [$val, $val]
    };
    ($val:expr; 4) => {
        [$val, $val, $val, $val]
    };
    ($val:expr; 8) => {
        [$val, $val, $val, $val, $val, $val, $val, $val]
    };
}

fn slice_all_zero(bytes: &[u8], start: usize) -> bool {
    let mut diff: u8 = 0;
    let mut idx = start;
    while idx < bytes.len() {
        match bytes.get(idx) {
            Some(byte) => {
                diff |= *byte;
            }
            None => return false,
        }
        // `idx < bytes.len() <= usize::MAX`, so the increment never wraps.
        idx = idx.wrapping_add(1);
    }
    diff == 0
}

macro_rules! impl_loopback_empty {
    ($($slots:tt),+ $(,)?) => {
        $(
            impl<const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
                Loopback<$slots, MTU, TOKEN_CAP, TRACE_CAP>
            {
                /// All-zero loopback at [`TransportOrigin(0)`](TransportOrigin) for `.bss` static
                /// placement (`0 B .data`, `0 B` boot stack). Call [`Self::bind_origin`] once at
                /// boot before opening any route when a distinct origin is required.
                pub const EMPTY: Self = Loopback {
                    lanes: LeaseTable::EMPTY,
                    slots: repeat_const!(Slot::EMPTY; $slots),
                    metas: repeat_const!(FrameMeta::EMPTY; $slots),
                    meta_present: [false; $slots],
                    owned_present: [false; $slots],
                    routes: repeat_const!(RouteEntry::EMPTY; $slots),
                    peak_in_use: 0,
                    peak_routes: 0,
                    reserve_exhausted: 0,
                    frames_discarded: 0,
                };
            }
        )+
    };
}

impl_loopback_empty!(1, 2, 4, 8);

/// Prints the size of the slot instead of its bytes.
#[cfg(not(charon))]
impl<const MTU: usize> core::fmt::Debug for Slot<MTU> {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "<{MTU} bytes>")
    }
}

#[cfg(not(charon))]
impl Default for LoopbackSnapshot {
    #[inline]
    fn default() -> Self {
        Self::EMPTY
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameMeta, Loopback, Slot};

    macro_rules! nonduplicable {
        ($bound:path) => {
            const _: () = {
                trait Ambiguous<Tag> {
                    fn check() {}
                }
                struct Implemented;
                impl<T: ?Sized> Ambiguous<()> for T {}
                impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
                let _ = <FrameMeta<512, 128> as Ambiguous<_>>::check;
                let _ = <Loopback<2, 32, 512, 128> as Ambiguous<_>>::check;
                let _ = <Slot<1500> as Ambiguous<_>>::check;
            };
        };
    }

    #[test]
    fn private_slot_bytes_not_copy_and_zero_initialized() {
        let slots: [Slot<1500>; 2] = [Slot::<1500>::EMPTY; 2];
        assert_eq!(slots[0].bytes, [0; 1500]);
        assert_eq!(slots[1].bytes, [0; 1500]);
    }

    nonduplicable!(Copy);
    nonduplicable!(Clone);
    const _: () = assert!(core::mem::size_of::<Slot<1500>>() == 1536);
}
