// SPDX-License-Identifier: Apache-2.0
//! Slots of shared memory, and the pairing of each ledger step with its physical step.
#![forbid(unsafe_code)]

use core::fmt;
use up_core::frame::{DrainMark, PayloadSizing, TransportOrigin};
use up_core::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::transport::{CommitRefused, ReturnRefused};
use up_core::wire::{encode_checked, USerializedWireCore, USerializedWireOwned};
use up_core::{FrameMeta, RouteHandle, RouteSetup, UAttributes, UCode, UStatusCode, WireFormatId};

use crate::metadata::{read_header, read_header_into, SlotLayout};
pub use crate::platform::region::StaticOnce;

/// Translate a pre-publication error without allowing a malformed success status through.
pub fn not_exposed(code: UStatusCode) -> CommitRefused {
    CommitRefused::not_exposed(code)
}

/// The memory behind the slots of one transport.
///
/// Use only with writable local RAM such as [`AlignedSlots`]. [`SlotCustody`] recycles
/// slots by wiping them. Never pass foreign or read-only (`PROT_READ`) RX memory here.
/// For transport mappings use [`crate::platform::TxSlotRegion`] for exclusive writes and
/// [`crate::platform::RxSlotRegion`] for read-only loans with a separate return ledger.
///
/// # What an implementer has to establish
///
/// [`SlotCustody`] decides who may use a slot; the implementer answers for the memory. An
/// implementation with unsafe code states and proves, in one audited module:
///
/// * the slices are initialized, and valid for as long as the borrow of `self`;
/// * different indexes never overlap, and the same index always names the same bytes;
/// * every slot starts at a multiple of [`align`](Self::align) and is
///   [`slot_len`](Self::slot_len) bytes long;
/// * nobody else writes to a slot while it is borrowed. For another process this is the integrator's
///   declaration: see [`WriterTrust`](crate::WriterTrust).
///
/// The trait is safe to implement, so unsafe code must never rely on it.
pub trait SlotStorage {
    /// The length of each slot in bytes.
    fn slot_len(&self) -> usize;

    /// The alignment of each slot in bytes.
    fn align(&self) -> usize;

    /// The bytes of slot `index`, or `None` past the last one.
    fn slot(&self, index: u32) -> Option<&[u8]>;

    /// As [`SlotStorage::slot`], for writing.
    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]>;
}

impl<S: SlotStorage + ?Sized> SlotStorage for &mut S {
    fn slot_len(&self) -> usize {
        (**self).slot_len()
    }

    fn align(&self) -> usize {
        (**self).align()
    }

    fn slot(&self, index: u32) -> Option<&[u8]> {
        (**self).slot(index)
    }

    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
        (**self).slot_mut(index)
    }
}

/// Exclusive [`SlotStorage`] that can lend one immutable RX slot and one mutable TX slot at the
/// same time when `rx != tx`.
///
/// Returning `None` rejects aliased indices (`rx == tx`), out-of-range indices, or storage whose
/// backing cannot prove disjointness across mappings.
pub trait DisjointSlotStorage: SlotStorage {
    /// Borrow slot `rx` immutably and slot `tx` mutably simultaneously iff `rx != tx` and both
    /// indices are in bounds.
    fn disjoint_slots(&mut self, rx: u32, tx: u32) -> Option<(&[u8], &mut [u8])>;
}

impl<S: DisjointSlotStorage + ?Sized> DisjointSlotStorage for &mut S {
    fn disjoint_slots(&mut self, rx: u32, tx: u32) -> Option<(&[u8], &mut [u8])> {
        (**self).disjoint_slots(rx, tx)
    }
}

/// One slot on its own cache lines. Non-`Copy` and non-`Clone` so large slot lines cannot be
/// duplicated accidentally by value.
#[repr(C, align(64))]
struct Line<const SLOT_LEN: usize>([u8; SLOT_LEN]);

/// `SLOTS` slots of `SLOT_LEN` bytes, each aligned to 64 bytes. It needs no heap, so it can be a
/// `static` (including inside [`StaticOnce`] for `0 B .data`) or part of a larger struct. `Debug`
/// never prints the content.
///
/// ```
/// use up_binding_core::{AlignedSlots, SlotStorage};
///
/// let slots = AlignedSlots::<2, 64>::new();
/// assert_eq!((slots.slot_len(), slots.align()), (64, 64));
/// ```
///
/// ```compile_fail,E0599
/// use up_binding_core::AlignedSlots;
///
/// let slots = AlignedSlots::<2, 64>::new();
/// let _dup = slots.clone();
/// ```
#[must_use]
pub struct AlignedSlots<const SLOTS: usize, const SLOT_LEN: usize> {
    lines: [Line<SLOT_LEN>; SLOTS],
}

impl<const SLOTS: usize, const SLOT_LEN: usize> AlignedSlots<SLOTS, SLOT_LEN> {
    /// Slots that are all zero.
    pub const fn new() -> Self {
        AlignedSlots {
            lines: [const { Line([0; SLOT_LEN]) }; SLOTS],
        }
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize> Default for AlignedSlots<SLOTS, SLOT_LEN> {
    fn default() -> Self {
        AlignedSlots::new()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize> fmt::Debug for AlignedSlots<SLOTS, SLOT_LEN> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlignedSlots")
            .field("slots", &SLOTS)
            .field("slot_len", &SLOT_LEN)
            .finish()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize> SlotStorage for AlignedSlots<SLOTS, SLOT_LEN> {
    fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    fn align(&self) -> usize {
        align_of::<Line<SLOT_LEN>>()
    }

    fn slot(&self, index: u32) -> Option<&[u8]> {
        let line = self.lines.get(usize::try_from(index).ok()?)?;
        Some(&line.0)
    }

    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
        let line = self.lines.get_mut(usize::try_from(index).ok()?)?;
        Some(&mut line.0)
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize> DisjointSlotStorage
    for AlignedSlots<SLOTS, SLOT_LEN>
{
    fn disjoint_slots(&mut self, rx: u32, tx: u32) -> Option<(&[u8], &mut [u8])> {
        let rx_idx = usize::try_from(rx).ok()?;
        let tx_idx = usize::try_from(tx).ok()?;
        if rx_idx == tx_idx || rx_idx >= SLOTS || tx_idx >= SLOTS {
            return None;
        }
        if rx_idx < tx_idx {
            let (left, right) = self.lines.split_at_mut_checked(tx_idx)?;
            let rx_line = left.get(rx_idx)?;
            let tx_line = right.first_mut()?;
            Some((&rx_line.0, &mut tx_line.0))
        } else {
            let (left, right) = self.lines.split_at_mut_checked(rx_idx)?;
            let tx_line = left.get_mut(tx_idx)?;
            let rx_line = right.first()?;
            Some((&rx_line.0, &mut tx_line.0))
        }
    }
}

/// Why [`SlotCustody::check_admits`] refused a [`RouteSetup`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum AdmissionError {
    /// `SLOTS == 0`, so no slot can be granted.
    ZeroSlots,
    /// The route's `max_payload_len` exceeds `storage.slot_len()`.
    PayloadTooLarge {
        /// Route maximum payload length in bytes.
        max_payload_len: u32,
        /// Physical slot length in bytes.
        slot_len: usize,
    },
    /// The storage's advertised alignment is below `setup.align()`.
    InsufficientAlignment {
        /// Route required alignment in bytes.
        required: u32,
        /// Storage advertised alignment in bytes.
        advertised: usize,
    },
    /// Slot `slot` is missing or has a length other than `storage.slot_len()`.
    SlotSpanMismatch {
        /// Slot index.
        slot: u32,
        /// Declared `storage.slot_len()`.
        expected: usize,
        /// Observed length of `storage.slot(slot)`, or `None` when missing.
        actual: Option<usize>,
    },
    /// Slot `slot`'s actual base address is not aligned to `setup.align()`.
    MisalignedSlotBase {
        /// Slot index.
        slot: u32,
        /// Route required alignment in bytes.
        required: u32,
    },
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            AdmissionError::ZeroSlots => f.write_str("slot custody has zero slots"),
            AdmissionError::PayloadTooLarge {
                max_payload_len,
                slot_len,
            } => write!(
                f,
                "route max payload ({max_payload_len}) exceeds slot length ({slot_len})"
            ),
            AdmissionError::InsufficientAlignment {
                required,
                advertised,
            } => write!(
                f,
                "route alignment ({required}) exceeds advertised storage alignment ({advertised})"
            ),
            AdmissionError::SlotSpanMismatch {
                slot,
                expected,
                actual,
            } => write!(
                f,
                "slot {slot} span mismatch: expected {expected} bytes, observed {actual:?}"
            ),
            AdmissionError::MisalignedSlotBase { slot, required } => write!(
                f,
                "slot {slot} base address is not aligned to {required} bytes"
            ),
        }
    }
}

impl core::error::Error for AdmissionError {}

impl From<AdmissionError> for UStatusCode {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::SlotSpanMismatch { .. } => UStatusCode::from_code(UCode::Internal),
            AdmissionError::ZeroSlots
            | AdmissionError::PayloadTooLarge { .. }
            | AdmissionError::InsufficientAlignment { .. }
            | AdmissionError::MisalignedSlotBase { .. } => {
                UStatusCode::from_code(UCode::InvalidArgument)
            }
        }
    }
}

/// Route contract pinned at `grant` so `publish` cannot downgrade sizing or swap routes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct SlotBinding {
    wire_format: WireFormatId,
    route: RouteHandle,
    sizing: PayloadSizing,
    layout: SlotLayout,
}

/// Volatile-zeroes a caller scratch slice on every exit path, including unwind.
struct WipeSlice<'a>(&'a mut [u8]);

impl Drop for WipeSlice<'_> {
    fn drop(&mut self) {
        crate::uninit::volatile_zero(self.0);
    }
}

/// Custody of writable local RAM only. Recycling overwrites the entire slot.
/// Foreign and read-only slots require [`crate::platform::RxSlotRegion`].
///
/// Slot custody for a transport: the proved ledger of `up-core` ([`LeaseTable`]) decides, and each of
/// its steps is paired with what has to happen to the bytes.
///
/// | Step | Ledger | Bytes |
/// |---|---|---|
/// | [`grant`](Self::grant) | free to reserved | codec encodes into private scratch first; only header bytes enter the slot and the rest is zeroed |
/// | [`publish`](Self::publish) | reserved to ready | pinned grant sizing enforced; payload bytes beyond the published length are cleared |
/// | [`take`](Self::take) | ready to loaned | |
/// | [`abort`](Self::abort), [`give_back`](Self::give_back), a refusal | to free | the whole slot is wiped |
///
/// So no byte of an earlier frame is ever visible, neither to a writer nor to a reader. A transport
/// implements [`UZeroCopyTransportCore`](up_core::UZeroCopyTransportCore) on top, and adds its routes,
/// its wake-ups and its own faults.
///
/// Operational byte access goes exclusively through reservation- and loan-checked methods; raw storage
/// is not exposed while custody is active.
///
/// It is neither `Copy` nor `Clone`, because a copy would fork custody:
///
/// ```compile_fail,E0599
/// use up_binding_core::{AlignedSlots, SlotCustody};
///
/// let slots = SlotCustody::<_, 2>::new(up_core::frame::TransportOrigin(1), AlignedSlots::<2, 64>::new());
/// let fork = slots.clone();
/// ```
///
/// ```compile_fail,E0599
/// use up_binding_core::{AlignedSlots, SlotCustody};
///
/// let slots = SlotCustody::<_, 2>::new(up_core::frame::TransportOrigin(1), AlignedSlots::<2, 64>::new());
/// let _raw = slots.storage();
/// ```
/// Dropping a `SlotCustody` volatile-wipes every managed slot (`0..SLOTS`) unless storage was
/// reclaimed cleanly via [`Self::into_storage`] after quiescence.
#[must_use]
pub struct SlotCustody<S: SlotStorage, const SLOTS: usize> {
    ledger: LeaseTable<SLOTS>,
    storage: Option<S>,
    /// Route contract and byte layout pinned for each active slot. `None` for a free slot.
    bindings: [Option<SlotBinding>; SLOTS],
}

fn stale() -> UStatusCode {
    UStatusCode::from_code(UCode::FailedPrecondition)
}

fn invalid() -> UStatusCode {
    UStatusCode::from_code(UCode::InvalidArgument)
}

/// The storage or the ledger broke its contract.
fn broken() -> UStatusCode {
    UStatusCode::from_code(UCode::Internal)
}

impl<S: SlotStorage, const SLOTS: usize> SlotCustody<S, SLOTS> {
    /// Custody of the first `SLOTS` slots of `storage`. Give each instance its own `origin`: two with
    /// the same one accept each other's tokens.
    pub fn new(origin: TransportOrigin, mut storage: S) -> Self {
        for index in (0_u32..).take(SLOTS) {
            wipe(&mut storage, index);
        }
        SlotCustody {
            ledger: LeaseTable::new(origin),
            storage: Some(storage),
            bindings: [None; SLOTS],
        }
    }

    /// Checks whether every slot `0..SLOTS` can satisfy `setup`: nonzero slot count, slot length,
    /// advertised storage alignment, exact per-slot span, and actual base-pointer alignment.
    ///
    /// # Errors
    ///
    /// Returns the first [`AdmissionError`] violated.
    pub fn check_admits(&self, setup: &RouteSetup) -> Result<(), AdmissionError> {
        if SLOTS == 0 {
            return Err(AdmissionError::ZeroSlots);
        }
        let Some(storage) = self.storage.as_ref() else {
            return Err(AdmissionError::SlotSpanMismatch {
                slot: 0,
                expected: 0,
                actual: None,
            });
        };
        let slot_len = storage.slot_len();
        if !usize::try_from(setup.max_payload_len()).is_ok_and(|max_len| max_len <= slot_len) {
            return Err(AdmissionError::PayloadTooLarge {
                max_payload_len: setup.max_payload_len(),
                slot_len,
            });
        }
        let advertised = storage.align();
        let Some(align) = usize::try_from(setup.align()).ok() else {
            return Err(AdmissionError::InsufficientAlignment {
                required: setup.align(),
                advertised,
            });
        };
        if !align.is_power_of_two() || align > advertised {
            return Err(AdmissionError::InsufficientAlignment {
                required: setup.align(),
                advertised,
            });
        }
        let mask = align.wrapping_sub(1);
        for slot in (0_u32..).take(SLOTS) {
            let Some(bytes) = storage.slot(slot) else {
                return Err(AdmissionError::SlotSpanMismatch {
                    slot,
                    expected: slot_len,
                    actual: None,
                });
            };
            if bytes.len() != slot_len {
                return Err(AdmissionError::SlotSpanMismatch {
                    slot,
                    expected: slot_len,
                    actual: Some(bytes.len()),
                });
            }
            if bytes.as_ptr().addr() & mask != 0 {
                return Err(AdmissionError::MisalignedSlotBase {
                    slot,
                    required: setup.align(),
                });
            }
        }
        Ok(())
    }

    /// Convenience boolean wrapper around [`Self::check_admits`].
    #[must_use]
    pub fn admits(&self, setup: &RouteSetup) -> bool {
        self.check_admits(setup).is_ok()
    }

    /// Reserves a slot on `route`, encodes the header privately in `header_scratch`, copies only the
    /// encoded header bytes into the reserved slot, zeroes all remaining slot bytes (padding, payload,
    /// and unused tail), and pins the route contract (`route`, `sizing`, `layout`) for [`Self::publish`].
    ///
    /// `header_scratch` is wiped on every return path, including codec error or unwind, and neither
    /// the ledger nor shared slot memory is modified unless admission, validation, encoding, and
    /// layout computation all succeed first.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] when storage does not admit `setup`, `frame` fails
    /// [`FrameMeta::validate_for_send`], its wire format mismatches `codec`, or header/payload do not
    /// fit `setup`/slot; [`UCode::ResourceExhausted`] when no slot is free or `header_scratch` is too
    /// small for the codec; [`UCode::Internal`] on storage span mismatch; or the codec's refusal.
    /// Nothing is reserved on error.
    #[must_use = "hand the reservation to the sender"]
    pub fn grant<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        route: RouteHandle,
        setup: &RouteSetup,
        codec: &C,
        frame: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        header_scratch: &mut [u8],
    ) -> Result<TxReservation, UStatusCode>
    where
        C: USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let scratch = WipeSlice(header_scratch);
        if SLOTS == 0 {
            return Err(UStatusCode::from_code(UCode::ResourceExhausted));
        }
        self.check_admits(setup).map_err(UStatusCode::from)?;
        if frame.wire_format() != codec.wire_format() {
            return Err(invalid());
        }
        frame.validate_for_send()?;
        let len = frame.payload_len().unwrap_or(0);
        if len > setup.max_payload_len() {
            return Err(invalid());
        }
        let payload_len = match frame.payload_len() {
            Some(n) => Some(usize::try_from(n).map_err(|_| invalid())?),
            None => None,
        };
        let header_len = encode_checked(codec, frame.attributes(), scratch.0)?;
        let slot_len = self.storage.as_ref().ok_or_else(broken)?.slot_len();
        let layout = SlotLayout::new(setup, header_len, payload_len, slot_len)?;
        let header_bytes = scratch.0.get(..header_len).ok_or_else(broken)?;

        let reservation = self.ledger.reserve(route, len)?;
        let copied = match self
            .storage
            .as_mut()
            .and_then(|storage| storage.slot_mut(reservation.slot()))
        {
            Some(slot) => match slot.split_at_mut_checked(header_len) {
                Some((head, rest)) => {
                    head.copy_from_slice(header_bytes);
                    crate::uninit::volatile_zero(rest);
                    true
                }
                None => false,
            },
            None => false,
        };
        if !copied {
            // Fresh local grant from this ledger. No foreign writer is possible.
            self.abort(reservation).map_err(|fault| fault.status())?;
            return Err(broken());
        }
        let Some(entry) = self.binding_mut(reservation.slot()) else {
            // Fresh local grant from this ledger. No foreign writer is possible.
            self.abort(reservation).map_err(|fault| fault.status())?;
            return Err(broken());
        };
        *entry = Some(SlotBinding {
            wire_format: frame.wire_format(),
            route,
            sizing: setup.sizing(),
            layout,
        });
        Ok(reservation)
    }

    /// The route that a live reservation is for.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign, or capacity-mismatched reservation.
    #[must_use = "look the route up"]
    pub fn route(&self, reservation: &TxReservation) -> Result<RouteHandle, UStatusCode> {
        let (route, _) = self.checked_reserved(reservation)?;
        Ok(route)
    }

    /// The reserved payload, in place: exactly the reserved length and all zero until it is written.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign, or capacity-mismatched reservation.
    pub fn payload_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        let _route_and_len = self.checked_reserved(reservation)?;
        let binding = self.binding(reservation.slot())?;
        let slot = self
            .storage
            .as_mut()
            .and_then(|storage| storage.slot_mut(reservation.slot()));
        slot.and_then(|slot| binding.layout.payload_mut(slot))
            .ok_or_else(broken)
    }

    /// Queues the slot for the receivers of its route using the route contract (`route` and
    /// [`PayloadSizing`]) pinned when the slot was granted. Foreign reservations return to the caller,
    /// and any live-to-free refusal wipes the slot and clears its binding.
    ///
    /// # Errors
    ///
    /// Always not exposed. [`UCode::FailedPrecondition`] for a stale, foreign, or capacity-mismatched
    /// reservation (leaving live cells untouched); [`UCode::InvalidArgument`] for a length not
    /// admitted by the pinned sizing rule; [`UCode::ResourceExhausted`] if the ledger commit sequence
    /// is exhausted (slot wiped and freed).
    pub fn publish(
        &mut self,
        reservation: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        let index = reservation.slot();
        let Ok((ledger_route, reserved)) = self.checked_reserved(&reservation) else {
            return Err(CommitRefused::rejected(self.ledger.origin(), reservation));
        };
        let Ok(binding) = self.binding(index) else {
            self.abort(reservation)?;
            return Err(not_exposed(broken()));
        };
        if binding.route != ledger_route {
            self.abort(reservation)?;
            return Err(not_exposed(broken()));
        }
        let present = binding.layout.payload_len().map(|_| reserved);
        let len = written.and_then(|len| usize::try_from(len).ok());
        let shortened = binding.layout.shortened(len);
        let admitted = binding.sizing.admits(present, written);
        let (true, Some(layout)) = (admitted, shortened) else {
            self.abort(reservation)?;
            return Err(not_exposed(invalid()));
        };
        // Another process may read the whole slot, so what is not sent is cleared.
        let Ok(payload) = self.payload_mut(&reservation) else {
            self.abort(reservation)?;
            return Err(not_exposed(broken()));
        };
        if let Some(unsent) = payload.get_mut(len.unwrap_or(0)..) {
            crate::uninit::volatile_zero(unsent);
        }
        let outcome = self.ledger.commit(reservation, written.unwrap_or(0));
        self.finish_commit(index, outcome, layout)
    }

    /// Completes the physical side of `ledger.commit`: updates the pinned layout on success, or wipes
    /// and clears the binding on any non-stale refusal (such as sequence exhaustion).
    fn finish_commit(
        &mut self,
        index: u32,
        outcome: Result<(), CommitRefused>,
        layout: SlotLayout,
    ) -> Result<(), CommitRefused> {
        if let Err(code) = outcome {
            if code.status() != stale() {
                self.recycle(index);
            }
            return Err(code);
        }
        if let Some(Some(entry)) = self.binding_mut(index) {
            entry.layout = layout;
        }
        Ok(())
    }

    /// Gives up a reserved slot and wipes it.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale, foreign, or capacity-mismatched reservation.
    pub fn abort(&mut self, reservation: TxReservation) -> Result<(), CommitRefused> {
        let index = reservation.slot();
        self.ledger.abort(reservation)?;
        self.recycle(index);
        Ok(())
    }

    /// The mark for a drain that starts now. It leaves out every later [`publish`](Self::publish).
    #[must_use = "pass the mark to the drain"]
    pub const fn drain_mark(&self) -> DrainMark {
        self.ledger.drain_mark()
    }

    /// Loans the oldest frame of `route` below `mark`.
    #[must_use = "give the loan back"]
    pub fn take(&mut self, route: RouteHandle, mark: DrainMark) -> Option<RxLease> {
        self.ledger.take_ready(route, mark)
    }

    /// Decodes and validates the loaned frame's header (`ingress_decode`). Its payload length is the
    /// published one.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan. A mismatched decoder
    /// returns [`UCode::InvalidArgument`] before decoding. Retry with the granted format
    /// on the same loan. Other errors follow [`read_header`].
    #[must_use = "handle a malformed header"]
    pub fn header<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &self,
        loan: &RxLease,
        codec: &C,
    ) -> Result<FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>
    where
        C: USerializedWireOwned<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let (slot, binding) = self.loaned(loan)?;
        if codec.wire_format() != binding.wire_format {
            return Err(invalid());
        }
        let header = binding.layout.header(slot).ok_or_else(broken)?;
        let mut frame = read_header(codec, header, binding.layout.payload_len())?;
        // A stateful decoder must not change its declaration during decode.
        if frame.wire_format() != binding.wire_format {
            frame.clear();
            return Err(invalid());
        }
        Ok(frame)
    }

    /// Decodes and validates the loaned frame's header directly into caller-owned `out` without a
    /// stack temporary (`USerializedWireCore`).
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan. A mismatched decoder returns
    /// [`UCode::InvalidArgument`] before touching `out`. Other errors follow [`read_header_into`].
    #[must_use = "handle a malformed header"]
    pub fn header_into<C, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &self,
        loan: &RxLease,
        codec: &C,
        out: &mut UAttributes<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<(), UStatusCode>
    where
        C: USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let (slot, binding) = self.loaned(loan)?;
        if codec.wire_format() != binding.wire_format {
            return Err(invalid());
        }
        let header = binding.layout.header(slot).ok_or_else(broken)?;
        read_header_into(codec, header, binding.layout.payload_len(), out)?;
        if codec.wire_format() != binding.wire_format {
            out.clear();
            return Err(invalid());
        }
        Ok(())
    }

    /// The loaned payload, in place. `None` is an absent payload and `Some(&[])` an empty one.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    pub fn payload(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        let (slot, binding) = self.loaned(loan)?;
        let layout = binding.layout;
        match layout.payload_len() {
            Some(_) => Ok(Some(layout.payload(slot).ok_or_else(broken)?)),
            None => Ok(None),
        }
    }

    /// Takes a loaned slot back and wipes it.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for a stale or foreign loan.
    pub fn give_back(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        let index = loan.slot();
        self.ledger.release(loan)?;
        self.recycle(index);
        Ok(())
    }

    /// The number of free slots.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        self.ledger.free_slots()
    }

    /// Checks that every slot currently in [`LeaseState::Free`] is completely zeroed without exposing
    /// reserved, ready, or loaned byte slices.
    #[must_use]
    pub fn verify_free_slots_wiped(&self) -> bool {
        let Some(storage) = self.storage.as_ref() else {
            return false;
        };
        for (slot_idx, index) in (0_usize..SLOTS).zip(0_u32..) {
            if self.ledger.state(slot_idx) == Some(LeaseState::Free) {
                let Some(bytes) = storage.slot(index) else {
                    return false;
                };
                if !bytes.iter().all(|byte| *byte == 0) {
                    return false;
                }
            }
        }
        true
    }

    /// Releases the underlying storage back to the caller once custody is completely quiescent (all
    /// slots free).
    ///
    /// # Errors
    ///
    /// Returns `(FailedPrecondition, self)` when any slot is reserved, ready, or loaned.
    pub fn into_storage(mut self) -> Result<S, (UStatusCode, Self)> {
        if self.ledger.free_slots() == SLOTS {
            match self.storage.take() {
                Some(storage) => Ok(storage),
                None => Err((broken(), self)),
            }
        } else {
            Err((stale(), self))
        }
    }

    /// Validates origin, slot, generation, state, and exact reserved capacity against the ledger.
    fn checked_reserved(
        &self,
        reservation: &TxReservation,
    ) -> Result<(RouteHandle, u32), UStatusCode> {
        let (route, capacity) = self.ledger.reserved(reservation)?;
        if reservation.capacity() != capacity {
            return Err(stale());
        }
        Ok((route, capacity))
    }

    fn loaned(&self, loan: &RxLease) -> Result<(&[u8], SlotBinding), UStatusCode> {
        self.ledger.ready_len(loan)?;
        let slot = self
            .storage
            .as_ref()
            .and_then(|storage| storage.slot(loan.slot()))
            .ok_or_else(broken)?;
        Ok((slot, self.binding(loan.slot())?))
    }

    fn binding_mut(&mut self, index: u32) -> Option<&mut Option<SlotBinding>> {
        self.bindings.get_mut(usize::try_from(index).ok()?)
    }

    fn binding(&self, index: u32) -> Result<SlotBinding, UStatusCode> {
        let index = usize::try_from(index).map_err(|_| stale())?;
        self.bindings
            .get(index)
            .copied()
            .flatten()
            .ok_or_else(broken)
    }

    // Local RAM only. Foreign RX release updates a separate ledger.
    fn recycle(&mut self, index: u32) {
        if let Some(storage) = self.storage.as_mut() {
            wipe(storage, index);
        }
        if let Some(entry) = self.binding_mut(index) {
            *entry = None;
        }
    }
}

impl<S: SlotStorage, const SLOTS: usize> Drop for SlotCustody<S, SLOTS> {
    fn drop(&mut self) {
        if let Some(storage) = self.storage.as_mut() {
            for index in (0_u32..).take(SLOTS) {
                wipe(storage, index);
            }
        }
    }
}

impl<S: DisjointSlotStorage, const SLOTS: usize> SlotCustody<S, SLOTS> {
    /// Transform payload bytes directly from a live RX loan into a disjoint live TX reservation
    /// without an intermediate copy. Neither token is settled; on callback error or overclaim the
    /// TX payload extent is wiped to zero.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for stale, foreign, or aliased tokens; [`UCode::Internal`] on
    /// storage span failure or overclaim; or `apply`'s refusal.
    pub fn transform_payload<F>(
        &mut self,
        loan: &RxLease,
        reservation: &TxReservation,
        apply: F,
    ) -> Result<u32, UStatusCode>
    where
        F: FnOnce(Option<&[u8]>, &mut [u8]) -> Result<u32, UStatusCode>,
    {
        self.ledger.ready_len(loan)?;
        let _ = self.checked_reserved(reservation)?;
        let rx_slot = loan.slot();
        let tx_slot = reservation.slot();
        if rx_slot == tx_slot {
            return Err(stale());
        }
        let rx_binding = self.binding(rx_slot)?;
        let tx_binding = self.binding(tx_slot)?;
        let Some((rx_raw, tx_raw)) = self
            .storage
            .as_mut()
            .and_then(|storage| storage.disjoint_slots(rx_slot, tx_slot))
        else {
            return Err(broken());
        };
        let input = match rx_binding.layout.payload_len() {
            Some(_) => Some(rx_binding.layout.payload(rx_raw).ok_or_else(broken)?),
            None => None,
        };
        let output = tx_binding.layout.payload_mut(tx_raw).ok_or_else(broken)?;
        match apply(input, output) {
            Ok(written) => match usize::try_from(written) {
                Ok(n) if n <= output.len() => Ok(written),
                _ => {
                    crate::uninit::volatile_zero(output);
                    Err(broken())
                }
            },
            Err(code) => {
                crate::uninit::volatile_zero(output);
                Err(CommitRefused::not_exposed(code).status())
            }
        }
    }
}

// Never wipe foreign or PROT_READ RX mappings.
fn wipe<S: SlotStorage>(storage: &mut S, index: u32) {
    if let Some(slot) = storage.slot_mut(index) {
        crate::uninit::volatile_zero(slot);
    }
}

/// Prints the ledger and bindings, never the content of a slot.
impl<S: SlotStorage, const SLOTS: usize> fmt::Debug for SlotCustody<S, SLOTS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotCustody")
            .field("ledger", &self.ledger)
            .field(
                "slot_len",
                &self.storage.as_ref().map_or(0, SlotStorage::slot_len),
            )
            .field("bindings", &self.bindings)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use up_core::frame::AdmissionPath;
    use up_core::profiles::{CompactAttributes, CompactFrame};
    use up_core::{
        EncodingId, RouteDirection, TopicAddress, UAttributesRef, UUri, WireFormatId, UUID,
    };

    macro_rules! assert_not_impl {
        ($($ty:ty),+ $(,)? => $bound:path) => {
            $(const _: () = {
                trait Ambiguous<Tag> {
                    fn check() {}
                }
                struct Implemented;
                impl<T: ?Sized> Ambiguous<()> for T {}
                impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
                let _ = <$ty as Ambiguous<_>>::check;
            };)+
        };
    }

    // The private Line<SLOT_LEN> is neither Copy nor Clone.
    assert_not_impl!(Line<512>, Line<65>, Line<0> => Copy);
    assert_not_impl!(Line<512>, Line<65>, Line<0> => Clone);

    struct OneByteCodec {
        topic: UUri,
        id: UUID,
    }
    impl USerializedWireCore for OneByteCodec {
        type Message = CompactAttributes;
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(1)
        }
        fn encode(&self, _: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
            let Some(first) = out.first_mut() else {
                return Err(UStatusCode::from_code(UCode::ResourceExhausted));
            };
            *first = 0x5A;
            Ok(1)
        }
        fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
            if bytes != [0x5A] {
                return Err(invalid());
            }
            let addr = TopicAddress::new(&self.topic).map_err(|_| invalid())?;
            let mut view = UAttributesRef::publish(self.id, addr).map_err(|_| invalid())?;
            view.encoding = Some(EncodingId(1));
            out.copy_from_raw_ref(&view)
                .map_err(|_| UStatusCode::from_code(UCode::ResourceExhausted))
        }
    }
    impl USerializedWireOwned for OneByteCodec {
        fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode> {
            let mut out = CompactAttributes::empty_raw();
            self.decode_into(bytes, &mut out)?;
            Ok(out)
        }
    }

    struct TestFixture {
        origin: TransportOrigin,
        route: RouteHandle,
        id: UUID,
        codec: OneByteCodec,
        frame: CompactFrame,
        setup: RouteSetup,
    }

    fn test_fixture(origin_id: u32) -> Result<TestFixture, UStatusCode> {
        let origin = TransportOrigin(origin_id);
        let route = RouteHandle::new(origin, 0, 0);
        let topic: UUri = "/10AB/1/1/8001".parse().map_err(|_| invalid())?;
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let codec = OneByteCodec {
            topic: topic.clone(),
            id,
        };
        let addr = TopicAddress::new(&topic).map_err(|_| invalid())?;
        let mut view = UAttributesRef::publish(id, addr).map_err(|_| invalid())?;
        view.encoding = Some(EncodingId(1));
        let frame = CompactFrame::for_len(&view, Some(4), WireFormatId(1))?;
        let setup = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            8,
            16,
        )?;
        Ok(TestFixture {
            origin,
            route,
            id,
            codec,
            frame,
            setup,
        })
    }

    #[test]
    fn finish_commit_wipes_on_sequence_exhaustion_and_preserves_live_slot_on_stale(
    ) -> Result<(), UStatusCode> {
        let fx = test_fixture(9)?;
        let mut custody = SlotCustody::<_, 1>::new(fx.origin, AlignedSlots::<1, 64>::new());
        let mut scratch = [0u8; 64];
        let tx = custody.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
        custody.payload_mut(&tx)?.copy_from_slice(b"data");
        let binding = custody.binding(tx.slot())?;

        // Stale refusal leaves the live slot and binding completely intact.
        let stale_err = custody.finish_commit(tx.slot(), Err(not_exposed(stale())), binding.layout);
        assert_eq!(stale_err, Err(not_exposed(stale())));
        assert!(custody.bindings[0].is_some());
        assert_eq!(
            custody
                .storage
                .as_ref()
                .and_then(|storage| storage.slot(0))
                .and_then(|s| s.get(8..12)),
            Some(&b"data"[..])
        );

        // Non-stale late refusal (e.g. ledger sequence exhaustion ResourceExhausted) wipes slot & clears binding.
        let exhausted = UStatusCode::from_code(UCode::ResourceExhausted);
        let exhausted_err =
            custody.finish_commit(tx.slot(), Err(not_exposed(exhausted)), binding.layout);
        assert_eq!(exhausted_err, Err(not_exposed(exhausted)));
        assert!(custody.bindings[0].is_none());
        assert_eq!(
            custody.storage.as_ref().and_then(|storage| storage.slot(0)),
            Some(&[0u8; 64][..])
        );
        assert_eq!(custody.ledger.abort(tx), Ok(()));
        Ok(())
    }

    #[test]
    fn header_into_and_disjoint_transform_work_without_heap() -> Result<(), UStatusCode> {
        let fx = test_fixture(17)?;
        let mut custody = SlotCustody::<_, 2>::new(fx.origin, AlignedSlots::<2, 64>::new());
        let mut scratch = [0u8; 16];

        // Disjoint transform from RX slot to TX slot (both rx < tx and tx < rx) plus in-place header decode.
        let tx1 = custody.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
        custody.payload_mut(&tx1)?.copy_from_slice(b"abcd");
        custody.publish(tx1, Some(4)).map_err(|e| e.status())?;
        let rx1 = custody
            .take(fx.route, custody.drain_mark())
            .ok_or_else(broken)?;
        let mut decoded = CompactAttributes::empty_raw();
        custody.header_into(&rx1, &fx.codec, &mut decoded)?;
        assert_eq!(decoded.id(), Some(fx.id));
        let tx2 = custody.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
        let copied = custody.transform_payload(&rx1, &tx2, |input, out| {
            let src = input.ok_or_else(invalid)?;
            for (d, s) in out.iter_mut().zip(src) {
                *d = s.to_ascii_uppercase();
            }
            Ok(4)
        })?;
        assert_eq!(copied, 4);
        custody.give_back(rx1).map_err(|e| e.status())?;
        custody.publish(tx2, Some(4)).map_err(|e| e.status())?;
        let rx2 = custody
            .take(fx.route, custody.drain_mark())
            .ok_or_else(broken)?;
        assert_eq!(custody.payload(&rx2)?, Some(&b"ABCD"[..]));
        // Second transform exercises tx < rx order (rx2 is slot 1, tx3 is slot 0).
        let tx3 = custody.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
        let _ = custody.transform_payload(&rx2, &tx3, |input, out| {
            let src = input.ok_or_else(invalid)?;
            out.copy_from_slice(src);
            Ok(4)
        })?;
        custody.give_back(rx2).map_err(|e| e.status())?;
        custody.abort(tx3).map_err(|e| e.status())?;
        assert_eq!(custody.free_slots(), 2);
        assert!(custody.verify_free_slots_wiped());
        Ok(())
    }

    #[test]
    fn aligned_slots_disjoint_slots_are_disjoint_and_refuse_aliasing() {
        let mut backing = AlignedSlots::<4, 64>::new();
        for i in 0..4u32 {
            for j in 0..4u32 {
                if i == j {
                    assert!(backing.disjoint_slots(i, j).is_none());
                    continue;
                }
                let Some((rx, tx)) = backing.disjoint_slots(i, j) else {
                    panic!("disjoint slots ({i}, {j}) must succeed");
                };
                assert_eq!((rx.len(), tx.len()), (64, 64));
                let (ar, at) = (rx.as_ptr().addr(), tx.as_ptr().addr());
                assert!(ar.wrapping_add(64) <= at || at.wrapping_add(64) <= ar);
            }
        }
        assert!(backing.disjoint_slots(0, 4).is_none());
    }

    #[test]
    fn drop_wipes_unread_published_slots_in_borrowed_storage() -> Result<(), UStatusCode> {
        let fx = test_fixture(31)?;
        let mut mem = AlignedSlots::<1, 64>::new();
        let mut scratch = [0u8; 16];
        {
            let mut slots = SlotCustody::<_, 1>::new(fx.origin, &mut mem);
            let tx = slots.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
            slots.payload_mut(&tx)?.copy_from_slice(b"sec!");
            slots.publish(tx, Some(4)).map_err(|e| e.status())?;
            assert_eq!(slots.free_slots(), 0);
        }
        assert_eq!(scratch, [0u8; 16]);
        assert_eq!(mem.slot(0), Some(&[0u8; 64][..]));
        Ok(())
    }
}
