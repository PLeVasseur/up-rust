// SPDX-License-Identifier: Apache-2.0
//! An in-process transport without a heap that implements all three transport
//! cores: `SLOTS` slots of `MTU` bytes and up to `SLOTS` open routes.
//!
//! It is the reference implementation that the proofs and the shell's adapters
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
//! use up_core::{
//!     AdmissionPath, CompactBus, CompactFrame, EncodingId, RouteDirection, RouteSetup, RxPoll,
//!     TopicAddress, TransportOrigin, UAttributesRef, UUri, UZeroCopyTransportCore, WireFormatId,
//!     UUID,
//! };
//!
//! # fn main() -> Result<(), Box<dyn core::error::Error>> {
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
//! # Ok(())
//! # }
//! ```

use crate::frame::{
    AdmissionPath, DrainMark, FrameMeta, RouteHandle, RouteSetup, TransportOrigin, WireFormatId,
};
use crate::lease::{LeaseTable, RxLease, TxReservation};
use crate::loan::{wipe_slice, LoanTransform, UZeroCopyTransformCore};
use crate::status::{UCode, UStatusCode};
use crate::transport::{
    copy_frame, copy_into, publish_copy, CommitRefused, HandoffRefused, ReturnRefused, RxCopy,
    RxPoll, ServiceReport, SettledCommitError, UOwnedTransportCore, UTransportCore,
    UZeroCopyTransportCore,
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

/// The route admitted by any capability.
#[cfg_attr(not(charon), derive(Debug))]
struct Route {
    setup: RouteSetup,
    format: WireFormatId,
    source: Option<UUri>,
    sink: Option<UUri>,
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

fn address_ref(address: &Option<UUri>) -> Option<&UUri> {
    match address {
        Some(value) => Some(value),
        None => None,
    }
}

impl Route {
    /// A prepared route binds addresses and wire format, never the message ID.
    fn matches<const T: usize, const U: usize>(&self, m: &FrameMeta<T, U>) -> bool {
        self.format == m.wire_format()
            && crate::attributes::same_uuri(address_ref(&self.source), m.attributes().source())
            && crate::attributes::same_uuri(address_ref(&self.sink), m.attributes().sink())
    }
}

/// One route index. `generation` is that of the open route, or of the next one.
/// The largest generation is never issued, so closing always has a next one.
#[cfg_attr(not(charon), derive(Debug))]
struct RouteEntry {
    generation: u32,
    admitted: Option<Route>,
}

/// The generation at which a route index is used up.
const LAST_GENERATION: u32 = 0xFFFF_FFFF;

/// An in-process transport of `SLOTS` slots of `MTU` bytes.
///
/// It is neither `Copy` nor `Clone`. `Debug` prints slot states and sizes, and
/// neither payload bytes nor tokens.
///
/// ```compile_fail,E0599
/// let bus = up_core::CompactBus::<2, 8>::new(up_core::TransportOrigin(1));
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
    metas: [Option<FrameMeta<TOKEN_CAP, TRACE_CAP>>; SLOTS],
    // Meaningful only for a live reservation without stored metadata.
    owned_present: [bool; SLOTS],
    routes: [RouteEntry; SLOTS],
}

fn status(code: UCode) -> UStatusCode {
    UStatusCode::from_code(code)
}

fn zero_slice_tail(bytes: &mut [u8], start: usize) {
    let mut index = start;
    while index < bytes.len() {
        if let Some(byte) = bytes.get_mut(index) {
            *byte = 0;
        }
        // `index < bytes.len() <= usize::MAX`, so this never wraps.
        index = index.wrapping_add(1);
    }
}

fn apply_rx_lt_tx<const MTU: usize, const T: usize, const P: usize, X: LoanTransform<T, P>>(
    slots: &mut [Slot<MTU>],
    rx_idx: usize,
    rx_meta: &FrameMeta<T, P>,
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
                zero_slice_tail(output, written as usize);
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

fn apply_tx_lt_rx<const MTU: usize, const T: usize, const P: usize, X: LoanTransform<T, P>>(
    slots: &mut [Slot<MTU>],
    rx_idx: usize,
    rx_meta: &FrameMeta<T, P>,
    tx_idx: usize,
    tx_cap: u32,
    op: &mut X,
) -> Result<u32, UStatusCode> {
    let (lo, hi) = slots.split_at_mut(rx_idx);
    let tx_slot = match lo.get_mut(tx_idx) {
        Some(slot) => slot,
        None => return Err(status(UCode::Internal)),
    };
    #[allow(clippy::get_first)]
    let rx_slot = match hi.get(0) {
        Some(slot) => slot,
        None => return Err(status(UCode::Internal)),
    };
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
                zero_slice_tail(output, written as usize);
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

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    /// An empty loopback whose handles and tokens carry `origin`. Give each
    /// transport its own origin. Construction returns the entire inline pool
    /// by value. Budget stack for the chosen capacities and measure the target
    /// build before placing a pool on a constrained stack.
    #[must_use = "a new loopback"]
    pub fn new(origin: TransportOrigin) -> Self {
        Loopback {
            lanes: LeaseTable::new(origin),
            slots: core::array::from_fn(|_| Slot::<MTU>::EMPTY),
            metas: core::array::from_fn(|_| None),
            owned_present: [false; SLOTS],
            routes: core::array::from_fn(|_| RouteEntry {
                generation: 0,
                admitted: None,
            }),
        }
    }

    /// The number of free slots.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        self.lanes.free_slots()
    }

    /// The open route that `route` names.
    fn route(&self, route: RouteHandle) -> Result<&Route, UStatusCode> {
        if route.origin() != self.lanes.origin() {
            return Err(status(UCode::NotFound));
        }
        match self.routes.get(route.index() as usize) {
            Some(entry) => match &entry.admitted {
                Some(found) => {
                    if entry.generation == route.generation() {
                        Ok(found)
                    } else {
                        Err(status(UCode::NotFound))
                    }
                }
                None => Err(status(UCode::NotFound)),
            },
            None => Err(status(UCode::NotFound)),
        }
    }

    /// Require a concrete source and a valid optional sink, including filters.
    /// The alignment must be at most 64 bytes and the
    /// largest payload at most `MTU` bytes. Metadata is never encoded, so any
    /// metadata limit is met.
    fn admit_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        if !valid_endpoints(metadata.attributes().source(), metadata.attributes().sink()) {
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
                admitted: Some(Route {
                    setup,
                    format: metadata.wire_format(),
                    source: crate::attributes::copy_uuri(metadata.attributes().source()),
                    sink: crate::attributes::copy_uuri(metadata.attributes().sink()),
                }),
            },
        );
        Ok(RouteHandle::new(
            self.lanes.origin(),
            index as u32,
            generation,
        ))
    }

    /// The first route index that is closed and not used up.
    fn first_closed_route(&self) -> Option<usize> {
        let mut index: usize = 0;
        while index < SLOTS {
            match self.routes.get(index) {
                Some(entry) => {
                    if entry.admitted.is_none() && entry.generation != LAST_GENERATION {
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
        if route.generation() > entry.generation || entry.admitted.is_none() {
            return Err(status(UCode::NotFound));
        }
        let next = match entry.generation.checked_add(1) {
            Some(next) => next,
            // Unreachable: the last generation is never opened.
            None => return Err(status(UCode::Internal)),
        };
        self.set_route(
            index,
            RouteEntry {
                generation: next,
                admitted: None,
            },
        );
        self.discard_queued(route);
        Ok(())
    }

    /// Drop every frame that is queued on `route`, and wipe its slot.
    fn discard_queued(&mut self, route: RouteHandle) {
        let mut index: usize = 0;
        while index < SLOTS {
            if index <= 0xFFFF_FFFF && self.lanes.discard(index as u32, route) {
                self.wipe(index);
            }
            // `index < SLOTS <= usize::MAX`, so the increment never wraps.
            index = index.wrapping_add(1);
        }
    }

    /// Zero a slot's bytes (no effect past the last slot).
    fn wipe_bytes(&mut self, slot: usize) {
        if let Some(target) = self.slots.get_mut(slot) {
            target.bytes.as_mut_slice().fill(0);
            core::hint::black_box(&mut target.bytes);
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Store a slot's metadata (no effect past the last slot).
    #[inline(never)]
    fn set_meta(&mut self, slot: usize, entry: Option<&FrameMeta<TOKEN_CAP, TRACE_CAP>>) {
        if let Some(target) = self.metas.get_mut(slot) {
            match entry {
                Some(metadata) => metadata.write_slot(target),
                None => {
                    if let Some(existing) = target {
                        existing.clear();
                    }
                    *target = None;
                }
            }
        }
    }

    /// Zero a slot and drop its metadata.
    fn wipe(&mut self, slot: usize) {
        self.wipe_bytes(slot);
        self.set_meta(slot, None);
    }

    /// Claim a zeroed slot of `len` bytes on an open route that sends.
    fn claim(
        &mut self,
        route: RouteHandle,
        setup: RouteSetup,
        len: usize,
    ) -> Result<TxReservation, UStatusCode> {
        if len > setup.max_payload_len() as usize {
            return Err(status(UCode::InvalidArgument));
        }
        match self.lanes.reserve(route, len as u32) {
            Ok(reservation) => {
                self.wipe(reservation.slot() as usize);
                Ok(reservation)
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// The open route that `route` names, if it sends.
    fn sending(&self, route: RouteHandle) -> Result<&Route, UStatusCode> {
        match self.route(route) {
            Ok(entry) => {
                if entry.setup.direction().allows_send() {
                    Ok(entry)
                } else {
                    Err(status(UCode::FailedPrecondition))
                }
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
        if !entry.matches(metadata) {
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
        if len > entry.setup.max_payload_len() as usize {
            return Err(status(UCode::InvalidArgument));
        }
        let setup = entry.setup;
        match self.claim(route, setup, len) {
            Ok(reservation) => {
                self.set_meta(reservation.slot() as usize, Some(metadata));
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
    /// changed, when the length is not admitted or no metadata was reserved.
    fn seal(
        &mut self,
        slot: usize,
        sizing: crate::PayloadSizing,
        matches: bool,
        written: Option<u32>,
    ) -> bool {
        match self.metas.get_mut(slot) {
            Some(Some(metadata)) if matches => match metadata.validate_for_send() {
                Ok(()) => metadata.record_written(sizing, written).is_ok(),
                Err(_) => false,
            },
            _ => false,
        }
    }

    /// Recheck the stored header before sealing.
    fn matches_slot(&self, entry: &Route, slot: usize) -> bool {
        match self.metas.get(slot) {
            Some(Some(metadata)) => entry.matches(metadata),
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
        let (sizing, matches, receives) = match self.route(route) {
            Ok(entry) => {
                let matches = self.matches_slot(entry, slot);
                let receives = entry.setup.direction().allows_receive();
                (entry.setup.sizing(), matches, receives)
            }
            Err(refusal) => {
                let _aborted = self.give_up(reservation);
                return Err(CommitRefused::not_exposed(refusal));
            }
        };
        if !self.seal(slot, sizing, matches, written) {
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
                if entry.setup.direction().allows_receive() {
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
        match self.metas.get(loan.slot() as usize) {
            Some(Some(metadata)) => Ok(metadata),
            _ => Err(status(UCode::Internal)),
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
        let setup = entry.setup;
        match self.claim(route, setup, capacity) {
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
        match self.metas.get(slot) {
            Some(None) => {}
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
            Some(len) => entry.setup.sizing().admits(Some(capacity), Some(len)),
            None => true,
        };
        if fits && entry.matches(metadata) && metadata.describes(payload) {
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
        self.set_meta(reservation.slot() as usize, Some(metadata));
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
            Ok(entry) => Ok(entry.setup.path()),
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
    UZeroCopyTransformCore<TOKEN_CAP, TRACE_CAP> for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn transform_into<X: LoanTransform<TOKEN_CAP, TRACE_CAP>>(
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
        let rx_meta = match self.metas.get(rx_idx) {
            Some(Some(meta)) => meta,
            _ => return Err(status(UCode::Internal)),
        };
        if rx_idx < tx_idx {
            apply_rx_lt_tx(
                self.slots.as_mut_slice(),
                rx_idx,
                rx_meta,
                tx_idx,
                tx_cap,
                op,
            )
        } else {
            apply_tx_lt_rx(
                self.slots.as_mut_slice(),
                rx_idx,
                rx_meta,
                tx_idx,
                tx_cap,
                op,
            )
        }
    }
}

/// Prints the size of the slot instead of its bytes.
#[cfg(not(charon))]
impl<const MTU: usize> core::fmt::Debug for Slot<MTU> {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "<{MTU} bytes>")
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
