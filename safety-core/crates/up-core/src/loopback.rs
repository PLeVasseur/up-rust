// SPDX-License-Identifier: Apache-2.0
//! Bounded, allocation-free in-process loopback transport implementing
//! [`Tx`] and [`Rx`].
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Transport.ZeroCopy`,
//!   `UPProtocol.Spec.Transport.Routes`
//! - **Bare-metal ELF probes:** `elf:audit_tx_rx_and_umessage`,
//!   `elf:audit_ecu_rpc_and_profiles`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, `.bss`-placeable
//!   via [`Loopback::EMPTY`], slot wipe on grant/release/abort, immediate
//!   `SendOnly` reclaim.
//!
//! Each `Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>` owns `SLOTS` 64-byte-aligned
//! payload buffers of `MTU` bytes, `SLOTS` metadata entries with explicit
//! `(TOKEN_CAP, TRACE_CAP)` bounds, and up to `SLOTS` open routes.
//!
//! ```
//! use up_core::frame::{AdmissionPath, TransportOrigin};
//! use up_core::profiles::CompactBus;
//! use up_core::{
//!     EncodingId, FrameMetaRef, RouteDirection, RouteSetup, RouteSpec, Rx, TopicAddress, Tx,
//!     UAttributesRef, UStatusCode, UUri, WireFormatId, UUID,
//! };
//!
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "/10AB/1/1/8001".parse()?;
//! let header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?
//!     .with_encoding(EncodingId(1));
//! let meta = FrameMetaRef::for_len(&header, Some(8), WireFormatId(1))?;
//!
//! let mut bus = CompactBus::<4, 32>::new(TransportOrigin(1));
//! let setup = RouteSetup::new(
//!     AdmissionPath::DirectTrustedSealed,
//!     RouteDirection::Bidirectional,
//!     64,
//!     32,
//! )?;
//! let route = bus.prepare_tx(RouteSpec::new(&topic, None, WireFormatId(1)), setup)?;
//!
//! let tx = bus.reserve(route, &meta, None)?;
//! let slot = bus.slot_mut(&tx)?;
//! assert_eq!(slot, [0; 8]);
//! slot[..4].copy_from_slice(b"dma!");
//! bus.commit(tx, Some(4))?;
//!
//! let mark = bus.drain_mark();
//! if let Some(lease) = bus.poll(route, mark)? {
//!     assert_eq!(bus.payload(&lease)?, Some(&b"dma!"[..]));
//!     let _ = bus.release(lease)?;
//! }
//! assert_eq!(bus.free_slots(), 4);
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::attributes::UAttributes;
use crate::frame::{
    AdmissionPath, DrainMark, DrainProfile, FrameMeta, FrameMetaRef, LeaseEvidence,
    LoanAccessClass, PayloadSizing, RouteDirection, RouteHandle, RouteSetup, RouteSpec,
    TransportOrigin, WireFormatId,
};
use crate::lease::{LeaseError, LeaseState, LeaseTable, ReleaseOutcome, RxLease, TxReservation};
use crate::status::UStatusCode;
use crate::transport::{copy_into, zero_tail, Rx, Tx};
use crate::uri::UUri;

/// Alignment of every loopback payload slot in bytes.
pub const LOOPBACK_ALIGN: u32 = 64;

/// Maximum inline byte capacity for raw encoded metadata stored per loopback slot.
pub const LOOPBACK_META_CAP: usize = 256;

/// Final route generation: never issued so closing always has a successor.
const LAST_GENERATION: u32 = 0xFFFF_FFFF;

/// Aligned payload storage for one loopback slot.
#[repr(C, align(64))]
struct Slot<const MTU: usize> {
    bytes: [u8; MTU],
}

impl<const MTU: usize> Slot<MTU> {
    const EMPTY: Self = Self { bytes: [0; MTU] };
}

/// Bounded inline raw encoded metadata storage for one loopback slot.
struct EncodedMetaSlot {
    bytes: [u8; LOOPBACK_META_CAP],
    len: u32,
    present: bool,
}

impl EncodedMetaSlot {
    const EMPTY: Self = Self {
        bytes: [0; LOOPBACK_META_CAP],
        len: 0,
        present: false,
    };

    fn clear(&mut self) {
        self.bytes.fill(0);
        self.len = 0;
        self.present = false;
    }
}

fn valid_endpoints(source: &UUri, sink: Option<&UUri>) -> bool {
    if !source.is_valid() || !source.is_concrete() {
        return false;
    }
    match sink {
        Some(target) => target.is_valid(),
        None => true,
    }
}

fn address_ref(address: &Option<UUri>) -> Option<&UUri> {
    match address {
        Some(value) => Some(value),
        None => None,
    }
}

const fn payload_len_or_zero(len: Option<u32>) -> u32 {
    match len {
        Some(value) => value,
        None => 0,
    }
}

/// Check that every byte in `bytes[start..]` is zero without `RangeFrom` slicing.
fn slice_all_zero(bytes: &[u8], start: usize) -> bool {
    let mut diff: u8 = 0;
    let mut idx = start;
    while idx < bytes.len() {
        match bytes.get(idx) {
            Some(&byte) => {
                diff |= byte;
            }
            None => return false,
        }
        // `idx < bytes.len() <= usize::MAX`, so the increment never wraps.
        idx = idx.wrapping_add(1);
    }
    diff == 0
}

/// Flat route table entry whose [`Self::EMPTY`] state is all-zero (`.bss`).
#[cfg_attr(not(charon), derive(Debug))]
struct RouteEntry {
    generation: u32,
    active: bool,
    path: AdmissionPath,
    direction: RouteDirection,
    max_payload_len: u32,
    max_metadata_len: Option<u32>,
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
        max_metadata_len: None,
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

    fn accepts_frame_ref(&self, metadata: &FrameMetaRef<'_>) -> bool {
        self.format == metadata.wire_format()
            && crate::attributes::same_uuri(address_ref(&self.source), metadata.attributes().source)
            && crate::attributes::same_uuri(address_ref(&self.sink), metadata.attributes().sink)
    }
}

/// Bounded in-process loopback transport of `SLOTS` slots of `MTU` bytes.
///
/// Neither `Copy` nor `Clone`. `Debug` prints slot sizes rather than payload
/// bytes and redacts credentials and raw encoded metadata bytes.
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
    encoded_metas: [EncodedMetaSlot; SLOTS],
    slot_access: [LoanAccessClass; SLOTS],
    routes: [RouteEntry; SLOTS],
    next_commit_ack_loss: i32,
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    /// Construct an empty loopback whose handles and tokens carry `origin`.
    ///
    /// Prefer `static` `.bss` placement via [`Self::EMPTY`] followed by
    /// [`Self::bind_origin`] on constrained bare-metal stacks.
    #[must_use = "a new loopback transport"]
    pub fn new(origin: TransportOrigin) -> Self {
        Loopback {
            lanes: LeaseTable::new(origin),
            slots: core::array::from_fn(|_| Slot::<MTU>::EMPTY),
            metas: core::array::from_fn(|_| FrameMeta::<TOKEN_CAP, TRACE_CAP>::EMPTY),
            meta_present: [false; SLOTS],
            encoded_metas: core::array::from_fn(|_| EncodedMetaSlot::EMPTY),
            slot_access: [LoanAccessClass::Held; SLOTS],
            routes: core::array::from_fn(|_| RouteEntry::EMPTY),
            next_commit_ack_loss: 0,
        }
    }

    /// Transport origin stamped on every route handle and lease token.
    #[must_use = "the transport origin"]
    pub const fn origin(&self) -> TransportOrigin {
        self.lanes.origin()
    }

    /// Arm a one-shot post-exposure commit acknowledgement loss on the next
    /// successful [`Tx::commit`].
    ///
    /// The next commit that exposes a frame leaves the frame queued on
    /// receiving routes, clears the armed flag, and returns
    /// [`LeaseError::uncertain`] with `code` (normalizing
    /// [`UStatusCode::OK`] fail-closed to [`UStatusCode::INTERNAL`]).
    pub fn arm_commit_ack_loss(&mut self, code: UStatusCode) {
        let normalized = if code.is_ok() {
            UStatusCode::INTERNAL
        } else {
            code
        };
        self.next_commit_ack_loss = normalized.raw_code();
    }

    /// Whether this loopback is still in its virgin `.bss` state (`TransportOrigin(0)`,
    /// no route ever opened, no armed ack-loss fault, and no slot ever reserved).
    #[must_use]
    pub fn is_pristine(&self) -> bool {
        if !self.lanes.is_pristine() || self.next_commit_ack_loss != 0 {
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
            index = index.wrapping_add(1);
        }
        true
    }

    /// Assign a transport origin once at boot on a virgin `.bss` loopback.
    ///
    /// # Errors
    ///
    /// [`UStatusCode::FAILED_PRECONDITION`] if an origin was already bound or any
    /// route or slot was used.
    #[must_use = "handle a loopback that is no longer pristine"]
    pub fn bind_origin(&mut self, origin: TransportOrigin) -> Result<(), UStatusCode> {
        if !self.is_pristine() {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        self.lanes.bind_origin_pristine(origin)
    }

    /// Number of currently free payload slots.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        self.lanes.free_slots()
    }

    /// Verify that every [`LeaseState::Free`] slot has all-zero payload bytes
    /// and cleared metadata.
    #[must_use]
    pub fn verify_free_slots_wiped(&self) -> bool {
        let mut clean = true;
        let mut index: usize = 0;
        while index < SLOTS {
            if !self.free_slot_is_wiped(index) {
                clean = false;
            }
            index = index.wrapping_add(1);
        }
        clean
    }

    /// Verify that every byte past the committed payload length of `loan`
    /// (`written..MTU`) is zeroed.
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

    /// Wipe every slot payload and inline metadata entry, close every open route,
    /// clear any armed commit ack-loss fault, and recycle every lane back to
    /// [`LeaseState::Free`] at its next generation.
    pub fn clear_all(&mut self) {
        self.lanes.clear_all();
        self.next_commit_ack_loss = 0;
        let mut index: usize = 0;
        while index < SLOTS {
            self.wipe(index);
            if let Some(entry) = self.routes.get_mut(index) {
                let next_gen = if entry.active {
                    entry.generation.saturating_add(1)
                } else {
                    entry.generation
                };
                *entry = RouteEntry::closed(next_gen);
            }
            index = index.wrapping_add(1);
        }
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
        let encoded_entry = match self.encoded_metas.get(index) {
            Some(entry) => entry,
            None => return false,
        };
        let encoded_absent = !encoded_entry.present;
        let encoded_len_zero = encoded_entry.len == 0;
        let encoded_bytes_clean = slice_all_zero(&encoded_entry.bytes, 0);
        let access = match self.slot_access.get(index) {
            Some(&access) => access,
            None => return false,
        };
        match access {
            LoanAccessClass::Held => {}
            LoanAccessClass::SourceAccess => return false,
        }
        let frame_meta = match self.metas.get(index) {
            Some(entry) => entry,
            None => return false,
        };
        let attrs = frame_meta.attributes();
        payload_clean
            && flag_clean
            && encoded_absent
            && encoded_len_zero
            && encoded_bytes_clean
            && frame_meta.payload_len().is_none()
            && frame_meta.wire_format().0 == 0
            && attrs.kind().is_none()
            && attrs.id().is_none()
            && attrs.source().is_none()
            && attrs.sink().is_none()
            && attrs.priority() == 0
            && attrs.ttl() == 0
            && attrs.permission_level().is_none()
            && attrs.token().is_none()
            && attrs.request_id().is_none()
            && attrs.commstatus().is_none()
            && attrs.traceparent().is_none()
            && attrs.encoding().is_none()
    }

    fn wipe_bytes(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bytes.fill(0);
        }
    }

    fn set_meta_ref(&mut self, index: usize, meta: &FrameMetaRef<'_>) {
        if let (Some(dst), Some(present)) =
            (self.metas.get_mut(index), self.meta_present.get_mut(index))
        {
            FrameMeta::write_slot_ref(meta, dst, present);
        }
    }

    fn set_encoded_meta(&mut self, index: usize, encoded_meta: Option<&[u8]>) {
        if let Some(dst) = self.encoded_metas.get_mut(index) {
            dst.clear();
            if let Some(raw) = encoded_meta {
                if let Some(raw_len) = crate::platform::usize_to_u32(raw.len()) {
                    if copy_into(&mut dst.bytes, 0, raw) {
                        dst.len = raw_len;
                        dst.present = true;
                    }
                }
            }
        }
    }

    fn set_slot_access(&mut self, index: usize, access: LoanAccessClass) {
        if let Some(dst) = self.slot_access.get_mut(index) {
            *dst = access;
        }
    }

    fn wipe(&mut self, index: usize) {
        self.wipe_bytes(index);
        if let Some(meta) = self.metas.get_mut(index) {
            meta.clear();
        }
        if let Some(present) = self.meta_present.get_mut(index) {
            *present = false;
        }
        if let Some(encoded) = self.encoded_metas.get_mut(index) {
            encoded.clear();
        }
        if let Some(access) = self.slot_access.get_mut(index) {
            *access = LoanAccessClass::Held;
        }
    }

    fn route(&self, route: RouteHandle) -> Result<&RouteEntry, UStatusCode> {
        if route.origin() != self.lanes.origin() {
            return Err(UStatusCode::NOT_FOUND);
        }
        match self.routes.get(route.index() as usize) {
            Some(entry) if entry.active && entry.generation == route.generation() => Ok(entry),
            _ => Err(UStatusCode::NOT_FOUND),
        }
    }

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
            index = index.wrapping_add(1);
        }
        None
    }

    fn admit_route(
        &mut self,
        spec: RouteSpec<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        if !valid_endpoints(spec.source, spec.sink) {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        if setup.align() > LOOPBACK_ALIGN {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        if setup.max_payload_len() as usize > MTU {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        }
        if let Some(max_meta) = setup.max_metadata_len() {
            if max_meta as usize > LOOPBACK_META_CAP {
                return Err(UStatusCode::RESOURCE_EXHAUSTED);
            }
        }
        let Some(index) = self.first_closed_route() else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        let index_u32 = match crate::platform::usize_to_u32(index) {
            Some(idx) => idx,
            None => return Err(UStatusCode::OUT_OF_RANGE),
        };
        let generation = match self.routes.get(index) {
            Some(entry) => entry.generation,
            None => return Err(UStatusCode::RESOURCE_EXHAUSTED),
        };
        if let Some(target) = self.routes.get_mut(index) {
            *target = RouteEntry {
                generation,
                active: true,
                path: setup.path(),
                direction: setup.direction(),
                max_payload_len: setup.max_payload_len(),
                max_metadata_len: setup.max_metadata_len(),
                sizing: setup.sizing(),
                format: spec.format,
                source: crate::attributes::copy_uuri(Some(spec.source)),
                sink: crate::attributes::copy_uuri(spec.sink),
            };
        }
        Ok(RouteHandle::new(self.lanes.origin(), index_u32, generation))
    }

    fn check_send_route(
        &self,
        route: RouteHandle,
        meta: &FrameMetaRef<'_>,
        encoded_meta: Option<&[u8]>,
    ) -> Result<(u32, LoanAccessClass), UStatusCode> {
        let entry = match self.route(route) {
            Ok(entry) => entry,
            Err(status) => return Err(status),
        };
        if !entry.direction.allows_send() {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        match meta.validate_for_send() {
            Ok(()) => {}
            Err(status) => return Err(status),
        }
        if !entry.accepts_frame_ref(meta) {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let max_payload_len = entry.max_payload_len;
        let cap = payload_len_or_zero(meta.payload_len());
        if cap > max_payload_len || cap as usize > MTU {
            return Err(UStatusCode::OUT_OF_RANGE);
        }
        match UAttributes::<TOKEN_CAP, TRACE_CAP>::fits_ref(meta.attributes()) {
            Ok(()) => {}
            Err(_) => return Err(UStatusCode::RESOURCE_EXHAUSTED),
        }
        if let Some(raw) = encoded_meta {
            if raw.is_empty() {
                return Err(UStatusCode::INVALID_ARGUMENT);
            }
            let Some(raw_len) = crate::platform::usize_to_u32(raw.len()) else {
                return Err(UStatusCode::OUT_OF_RANGE);
            };
            if let Some(max_meta) = entry.max_metadata_len {
                if raw_len > max_meta {
                    return Err(UStatusCode::OUT_OF_RANGE);
                }
            }
            if raw.len() > LOOPBACK_META_CAP {
                return Err(UStatusCode::RESOURCE_EXHAUSTED);
            }
        }
        Ok((cap, entry.path.loan_access_class()))
    }

    fn retire_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        if route.origin() != self.lanes.origin() {
            return Err(UStatusCode::NOT_FOUND);
        }
        let index = route.index() as usize;
        let entry = match self.routes.get(index) {
            Some(entry) => entry,
            None => return Err(UStatusCode::NOT_FOUND),
        };
        if route.generation() < entry.generation {
            return Ok(());
        }
        if route.generation() > entry.generation || !entry.active {
            return Err(UStatusCode::NOT_FOUND);
        }
        let Some(next_gen) = entry.generation.checked_add(1) else {
            return Err(UStatusCode::INTERNAL);
        };
        if let Some(target) = self.routes.get_mut(index) {
            *target = RouteEntry::closed(next_gen);
        }
        let mut slot_idx: usize = 0;
        while slot_idx < SLOTS {
            if let Some(slot_u32) = crate::platform::usize_to_u32(slot_idx) {
                if self.lanes.discard(slot_u32, route) {
                    self.wipe(slot_idx);
                }
            }
            slot_idx = slot_idx.wrapping_add(1);
        }
        Ok(())
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize> Tx
    for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn prepare_tx(
        &mut self,
        spec: RouteSpec<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        if !setup.direction().allows_send() {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        self.admit_route(spec, setup)
    }

    fn retire_tx(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        self.retire_route(route)
    }

    fn reserve(
        &mut self,
        route: RouteHandle,
        meta: &FrameMetaRef<'_>,
        encoded_meta: Option<&[u8]>,
    ) -> Result<TxReservation, UStatusCode> {
        let (cap, access_class) = match self.check_send_route(route, meta, encoded_meta) {
            Ok(info) => info,
            Err(status) => return Err(status),
        };
        let reservation = match self.lanes.reserve(route, cap) {
            Ok(token) => token,
            Err(status) => return Err(status),
        };
        let slot_idx = reservation.slot() as usize;
        self.wipe_bytes(slot_idx);
        self.set_meta_ref(slot_idx, meta);
        self.set_encoded_meta(slot_idx, encoded_meta);
        self.set_slot_access(slot_idx, access_class);
        Ok(reservation)
    }

    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        let (_, cap) = match self.lanes.reserved(reservation) {
            Ok(info) => info,
            Err(status) => return Err(status),
        };
        match self.slots.get_mut(reservation.slot() as usize) {
            Some(slot) => match slot.bytes.get_mut(..cap as usize) {
                Some(room) => Ok(room),
                None => Err(UStatusCode::INTERNAL),
            },
            None => Err(UStatusCode::INTERNAL),
        }
    }

    fn commit(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), LeaseError<TxReservation>> {
        let (route, _cap) = match self.lanes.reserved(&reservation) {
            Ok(info) => info,
            Err(_) => return Err(LeaseError::rejected_tx(self.origin(), reservation)),
        };
        let slot_u32 = reservation.slot();
        let slot_idx = slot_u32 as usize;
        let (sizing, allows_receive) = match self.route(route) {
            Ok(entry) => (entry.sizing, entry.direction.allows_receive()),
            Err(status) => {
                let _ = self.lanes.abort(reservation);
                self.wipe(slot_idx);
                return Err(LeaseError::consumed(status));
            }
        };
        let updated = match self.metas.get_mut(slot_idx) {
            Some(meta) => meta.record_written(sizing, written),
            None => Err(UStatusCode::INTERNAL),
        };
        match updated {
            Ok(()) => {}
            Err(status) => {
                let _ = self.lanes.abort(reservation);
                self.wipe(slot_idx);
                return Err(LeaseError::consumed(status));
            }
        }
        let commit_bytes = match written {
            Some(len) => len,
            None => 0,
        };
        if let Some(slot) = self.slots.get_mut(slot_idx) {
            zero_tail(slot.bytes.as_mut_slice(), commit_bytes as usize);
        }
        match self.lanes.commit(reservation, commit_bytes) {
            Ok(()) => {
                let ack_loss = self.next_commit_ack_loss;
                if ack_loss != 0 {
                    self.next_commit_ack_loss = 0;
                    if !allows_receive {
                        let _ = self.lanes.discard(slot_u32, route);
                        self.wipe(slot_idx);
                    }
                    return Err(LeaseError::uncertain(UStatusCode::from_raw(ack_loss)));
                }
                if !allows_receive {
                    let _ = self.lanes.discard(slot_u32, route);
                    self.wipe(slot_idx);
                }
                Ok(())
            }
            Err(error) => {
                if error.token().is_none() {
                    self.wipe(slot_idx);
                }
                Err(error)
            }
        }
    }

    fn abort(&mut self, reservation: TxReservation) -> Result<(), LeaseError<TxReservation>> {
        let slot_idx = reservation.slot() as usize;
        match self.lanes.abort(reservation) {
            Ok(()) => {
                self.wipe(slot_idx);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize> Rx
    for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    fn prepare_rx(
        &mut self,
        spec: RouteSpec<'_>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        if !setup.direction().allows_receive() {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        self.admit_route(spec, setup)
    }

    fn retire_rx(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        self.retire_route(route)
    }

    fn drain_profile(&self, route: RouteHandle) -> Result<DrainProfile, UStatusCode> {
        let entry = match self.route(route) {
            Ok(entry) => entry,
            Err(status) => return Err(status),
        };
        if !entry.direction.allows_receive() {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        Ok(DrainProfile::CommitOrdered)
    }

    fn drain_mark(&self) -> DrainMark {
        self.lanes.drain_mark()
    }

    fn poll(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<Option<RxLease>, UStatusCode> {
        let entry = match self.route(route) {
            Ok(entry) => entry,
            Err(status) => return Err(status),
        };
        if !entry.direction.allows_receive() {
            return Err(UStatusCode::FAILED_PRECONDITION);
        }
        Ok(self.lanes.take_ready(route, mark))
    }

    fn meta(&self, loan: &RxLease) -> Result<FrameMetaRef<'_>, UStatusCode> {
        match self.lanes.ready_len(loan) {
            Ok(_) => {}
            Err(status) => return Err(status),
        }
        let slot_idx = loan.slot() as usize;
        match (self.meta_present.get(slot_idx), self.metas.get(slot_idx)) {
            (Some(true), Some(meta)) => Ok(meta.as_frame_ref()),
            _ => Err(UStatusCode::INTERNAL),
        }
    }

    fn metadata_bytes(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        match self.lanes.ready_len(loan) {
            Ok(_) => {}
            Err(status) => return Err(status),
        }
        let slot_idx = loan.slot() as usize;
        match self.encoded_metas.get(slot_idx) {
            Some(entry) => {
                if !entry.present {
                    return Ok(None);
                }
                match entry.bytes.get(..entry.len as usize) {
                    Some(slice) => Ok(Some(slice)),
                    None => Err(UStatusCode::INTERNAL),
                }
            }
            None => Err(UStatusCode::INTERNAL),
        }
    }

    fn lease_evidence(&self, loan: &RxLease) -> Result<LeaseEvidence, UStatusCode> {
        let (_route, extent, initialized_len) = match self.lanes.loaned(loan) {
            Ok(info) => info,
            Err(status) => return Err(status),
        };
        let slot_idx = loan.slot() as usize;
        let access_class = match self.slot_access.get(slot_idx) {
            Some(&access) => access,
            None => return Err(UStatusCode::INTERNAL),
        };
        Ok(LeaseEvidence {
            payload_align: LOOPBACK_ALIGN,
            extent,
            initialized_len,
            generation: loan.generation(),
            access_class,
        })
    }

    fn payload(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        match self.lanes.ready_len(loan) {
            Ok(_) => {}
            Err(status) => return Err(status),
        }
        let slot_idx = loan.slot() as usize;
        match self.slot_access.get(slot_idx) {
            Some(LoanAccessClass::Held) => {}
            Some(LoanAccessClass::SourceAccess) => return Err(UStatusCode::FAILED_PRECONDITION),
            None => return Err(UStatusCode::INTERNAL),
        }
        let len = match (self.meta_present.get(slot_idx), self.metas.get(slot_idx)) {
            (Some(true), Some(meta)) => meta.payload_len(),
            _ => return Err(UStatusCode::INTERNAL),
        };
        match len {
            None => Ok(None),
            Some(bytes_len) => match self.slots.get(slot_idx) {
                Some(slot) => match slot.bytes.get(..bytes_len as usize) {
                    Some(slice) => Ok(Some(slice)),
                    None => Err(UStatusCode::INTERNAL),
                },
                None => Err(UStatusCode::INTERNAL),
            },
        }
    }

    fn copy_payload_into(
        &self,
        loan: &RxLease,
        dst: &mut [u8],
    ) -> Result<Option<usize>, UStatusCode> {
        match self.lanes.ready_len(loan) {
            Ok(_) => {}
            Err(status) => return Err(status),
        }
        let slot_idx = loan.slot() as usize;
        let len = match (self.meta_present.get(slot_idx), self.metas.get(slot_idx)) {
            (Some(true), Some(meta)) => meta.payload_len(),
            _ => return Err(UStatusCode::INTERNAL),
        };
        match len {
            None => Ok(None),
            Some(bytes_len) => match self.slots.get(slot_idx) {
                Some(slot) => match slot.bytes.get(..bytes_len as usize) {
                    Some(slice) => {
                        if copy_into(dst, 0, slice) {
                            Ok(Some(slice.len()))
                        } else {
                            Err(UStatusCode::RESOURCE_EXHAUSTED)
                        }
                    }
                    None => Err(UStatusCode::INTERNAL),
                },
                None => Err(UStatusCode::INTERNAL),
            },
        }
    }

    fn release(&mut self, loan: RxLease) -> Result<ReleaseOutcome, LeaseError<RxLease>> {
        let slot_idx = loan.slot() as usize;
        match self.lanes.release(loan) {
            Ok(()) => {
                self.wipe(slot_idx);
                Ok(ReleaseOutcome::ExclusiveScrubbed)
            }
            Err(error) => Err(error),
        }
    }
}

macro_rules! repeat_const {
    ($item:expr; 1) => {
        [$item]
    };
    ($item:expr; 2) => {
        [$item, $item]
    };
    ($item:expr; 4) => {
        [$item, $item, $item, $item]
    };
    ($item:expr; 8) => {
        [$item, $item, $item, $item, $item, $item, $item, $item]
    };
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
                    encoded_metas: repeat_const!(EncodedMetaSlot::EMPTY; $slots),
                    slot_access: [LoanAccessClass::Held; $slots],
                    routes: repeat_const!(RouteEntry::EMPTY; $slots),
                    next_commit_ack_loss: 0,
                };
            }
        )+
    };
}

impl_loopback_empty!(1, 2, 4, 8);

/// Prints the size of the slot instead of its payload bytes.
#[cfg(not(charon))]
impl<const MTU: usize> core::fmt::Debug for Slot<MTU> {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "<{MTU} bytes>")
    }
}

/// Redacts raw encoded metadata bytes (and length) so credentials cannot leak in `Debug`.
#[cfg(not(charon))]
impl core::fmt::Debug for EncodedMetaSlot {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("<redacted>")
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
