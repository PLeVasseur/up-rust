// SPDX-License-Identifier: Apache-2.0
//! Writable local-RAM slot storage, alignment-parameterized backing, and custody ledger.
#![forbid(unsafe_code)]

use crate::custody::CustodyRefused;
use crate::frame::FrameLayout;
use crate::local::header::{read_header, read_header_into};
use crate::platform::{Align64, Alignment, REFUSAL_INTERNAL, REFUSAL_INVALID_ARGUMENT};
use crate::scrub::ScrubRef;
use core::fmt;
use core::num::NonZeroUsize;
use up_core::frame::{DrainMark, PayloadSizing, TransportOrigin};
use up_core::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::transport::{CommitRefused, ReturnRefused};
use up_core::wire::{encode_checked, USerializedWireCore, USerializedWireOwned};
use up_core::{
    FrameMeta, RefusalCode, RouteHandle, RouteSetup, UAttributes, UCode, UStatusCode, WireFormatId,
};

/// Writable local RAM backing the slots of a [`SlotCustody`] instance.
///
/// Use only with writable local RAM such as [`AlignedSlots`]. [`SlotCustody`] recycles slots
/// by wiping them. Never pass foreign or read-only (`PROT_READ`) RX memory here; use
/// [`crate::TxEnvelope`] and [`crate::RxPin`] for shared-memory transports.
///
/// Optionally overrides [`Self::disjoint_slots`] to support in-place
/// [`SlotCustody::transform_payload`] across distinct slot indices.
pub trait SlotStorage {
    /// The length of each slot in bytes.
    fn slot_len(&self) -> usize;

    /// The alignment of each slot in bytes.
    fn align(&self) -> usize;

    /// The bytes of slot `index`, or `None` past the last one.
    fn slot(&self, index: u32) -> Option<&[u8]>;

    /// As [`SlotStorage::slot`], for writing.
    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]>;

    /// Simultaneously borrow slot `rx` immutably and slot `tx` mutably iff `rx != tx` and both
    /// indices are in bounds. Default returns `None`.
    fn disjoint_slots(&mut self, _rx: u32, _tx: u32) -> Option<(&[u8], &mut [u8])> {
        None
    }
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

    fn disjoint_slots(&mut self, rx: u32, tx: u32) -> Option<(&[u8], &mut [u8])> {
        (**self).disjoint_slots(rx, tx)
    }
}

/// One slot on its own aligned lines. Non-`Copy` and non-`Clone` so large slot lines cannot be
/// duplicated accidentally by value.
#[repr(C)]
struct Line<const SLOT_LEN: usize, A: Alignment> {
    _align: [A; 0],
    bytes: [u8; SLOT_LEN],
}

/// `SLOTS` local writable slots of `SLOT_LEN` bytes, each aligned to `A::BYTES` bytes (defaulting
/// to [`Align64`]). Use [`Align32`](crate::platform::Align32) on 32-byte cache-line MCUs,
/// [`Align64`] on 64-byte cores, or [`Align128`](crate::platform::Align128) on 128-byte DMA
/// routes.
///
/// Needs no heap, so it can live in a `static` (including inside [`StaticOnce`](crate::StaticOnce)
/// for `0 B .data`). `Debug` never prints slot contents.
///
/// ```
/// use up_binding_core::local::{AlignedSlots, SlotStorage};
/// use up_binding_core::platform::{Align128, Align32};
///
/// let slots: AlignedSlots<2, 64> = AlignedSlots::new();
/// assert_eq!(slots.slot_len(), 64);
/// assert_eq!(slots.align(), 64);
///
/// let m7: AlignedSlots<2, 32, Align32> = AlignedSlots::new();
/// assert_eq!(m7.slot_len(), 32);
/// assert_eq!(m7.align(), 32);
///
/// let dma128: AlignedSlots<2, 128, Align128> = AlignedSlots::new();
/// assert_eq!(dma128.slot_len(), 128);
/// assert_eq!(dma128.align(), 128);
/// ```
///
/// ```compile_fail,E0599
/// use up_binding_core::local::AlignedSlots;
///
/// let slots: AlignedSlots<2, 64> = AlignedSlots::new();
/// let _dup = slots.clone();
/// ```
#[must_use]
pub struct AlignedSlots<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment = Align64> {
    lines: [Line<SLOT_LEN, A>; SLOTS],
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> AlignedSlots<SLOTS, SLOT_LEN, A> {
    /// Slots that are all zero (placed in `.bss` with `0 B .data` when `static`).
    pub const fn new() -> Self {
        AlignedSlots {
            lines: [const {
                Line {
                    _align: [],
                    bytes: [0; SLOT_LEN],
                }
            }; SLOTS],
        }
    }

    /// Guaranteed per-slot byte alignment conferred by `A`.
    #[must_use]
    pub const fn align_bytes() -> usize {
        A::BYTES
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Default
    for AlignedSlots<SLOTS, SLOT_LEN, A>
{
    fn default() -> Self {
        AlignedSlots::new()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> fmt::Debug
    for AlignedSlots<SLOTS, SLOT_LEN, A>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlignedSlots")
            .field("slots", &SLOTS)
            .field("slot_len", &SLOT_LEN)
            .field("align", &A::BYTES)
            .finish()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> SlotStorage
    for AlignedSlots<SLOTS, SLOT_LEN, A>
{
    fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    fn align(&self) -> usize {
        align_of::<Line<SLOT_LEN, A>>()
    }

    fn slot(&self, index: u32) -> Option<&[u8]> {
        let line = self.lines.get(usize::try_from(index).ok()?)?;
        Some(&line.bytes)
    }

    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
        let line = self.lines.get_mut(usize::try_from(index).ok()?)?;
        Some(&mut line.bytes)
    }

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
            Some((&rx_line.bytes, &mut tx_line.bytes))
        } else {
            let (left, right) = self.lines.split_at_mut_checked(rx_idx)?;
            let tx_line = left.get_mut(tx_idx)?;
            let rx_line = right.first()?;
            Some((&rx_line.bytes, &mut tx_line.bytes))
        }
    }
}

/// Why [`SlotCustody::check_admits`] refused a [`RouteSetup`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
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
    #[inline]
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
            } => match actual {
                Some(observed) => write!(
                    f,
                    "slot {slot} span mismatch: expected {expected} bytes, observed {observed} bytes"
                ),
                None => write!(
                    f,
                    "slot {slot} span mismatch: expected {expected} bytes, slot missing"
                ),
            },
            AdmissionError::MisalignedSlotBase { slot, required } => write!(
                f,
                "slot {slot} base address is not aligned to {required} bytes"
            ),
        }
    }
}

impl core::error::Error for AdmissionError {}

impl From<AdmissionError> for RefusalCode {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::SlotSpanMismatch { .. } => REFUSAL_INTERNAL,
            AdmissionError::ZeroSlots
            | AdmissionError::PayloadTooLarge { .. }
            | AdmissionError::InsufficientAlignment { .. }
            | AdmissionError::MisalignedSlotBase { .. } => REFUSAL_INVALID_ARGUMENT,
        }
    }
}

impl From<AdmissionError> for UStatusCode {
    fn from(error: AdmissionError) -> Self {
        UStatusCode::from_code(RefusalCode::from(error).code())
    }
}

/// Compact local slot layout pinned at `grant` (prefix is always 0, using niche-encoded
/// `Option<NonZeroUsize>` to keep `SlotCustody` within bare-metal stack budgets).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct LocalLayout {
    header_len: usize,
    payload_offset: usize,
    payload_len_plus_one: Option<NonZeroUsize>,
}

impl LocalLayout {
    const fn from_frame(layout: FrameLayout) -> Self {
        let payload_len_plus_one = match layout.payload_len() {
            None => None,
            Some(n) => match n.checked_add(1) {
                Some(plus_one) => NonZeroUsize::new(plus_one),
                None => None,
            },
        };
        Self {
            header_len: layout.metadata_len(),
            payload_offset: layout.payload_offset(),
            payload_len_plus_one,
        }
    }

    const fn payload_len(self) -> Option<usize> {
        match self.payload_len_plus_one {
            None => None,
            Some(nz) => Some(nz.get().saturating_sub(1)),
        }
    }

    const fn shortened(self, len: Option<usize>) -> Option<Self> {
        match (self.payload_len(), len) {
            (None, None) => Some(self),
            (Some(most), Some(now)) if now <= most => match now.checked_add(1) {
                Some(plus_one) => Some(Self {
                    payload_len_plus_one: NonZeroUsize::new(plus_one),
                    ..self
                }),
                None => None,
            },
            _ => None,
        }
    }

    fn header<'s>(&self, slot: &'s [u8]) -> Option<&'s [u8]> {
        slot.get(..self.header_len)
    }

    fn payload<'s>(&self, slot: &'s [u8]) -> Option<&'s [u8]> {
        slot.get(self.payload_offset..)?
            .get(..self.payload_len().unwrap_or(0))
    }

    fn payload_mut<'s>(&self, slot: &'s mut [u8]) -> Option<&'s mut [u8]> {
        slot.get_mut(self.payload_offset..)?
            .get_mut(..self.payload_len().unwrap_or(0))
    }
}

/// Route contract pinned at `grant` so `publish` cannot downgrade sizing or swap routes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct SlotBinding {
    wire_format: WireFormatId,
    route: RouteHandle,
    sizing: PayloadSizing,
    layout: LocalLayout,
}

/// Unwind-safe RAII abort guard used by [`SlotCustody::write_slot`].
struct AbortGuard<'a, S: SlotStorage, const SLOTS: usize> {
    custody: &'a mut SlotCustody<S, SLOTS>,
    reservation: Option<TxReservation>,
}

impl<S: SlotStorage, const SLOTS: usize> Drop for AbortGuard<'_, S, SLOTS> {
    fn drop(&mut self) {
        if let Some(tx) = self.reservation.take() {
            let _ = self.custody.abort(tx);
        }
    }
}

/// Unwind-safe RAII return guard used by [`SlotCustody::read_next`].
struct ReturnGuard<'a, S: SlotStorage, const SLOTS: usize> {
    custody: &'a mut SlotCustody<S, SLOTS>,
    loan: Option<RxLease>,
}

impl<S: SlotStorage, const SLOTS: usize> Drop for ReturnGuard<'_, S, SLOTS> {
    fn drop(&mut self) {
        if let Some(loan) = self.loan.take() {
            let _ = self.custody.give_back(loan);
        }
    }
}

/// Custody of writable local RAM only. Recycling overwrites the entire slot.
/// Foreign and read-only slots require [`crate::RxPin`] / [`crate::MappedArena`].
///
/// Prefer the scoped [`Self::write_slot`] and [`Self::read_next`] helpers so reservations and
/// loans are never dropped silently on `?` or unwind:
///
/// ```
/// use up_binding_core::local::{AlignedSlots, SlotCustody};
/// use up_binding_core::WriterTrust;
/// # use up_core::profiles::{CompactAttributes, CompactFrame};
/// # use up_core::wire::{USerializedWireCore, USerializedWireOwned};
/// # use up_core::{UAttributesRef, UStatusCode, UUri};
/// use up_core::frame::TransportOrigin;
/// use up_core::{EncodingId, RouteDirection, RouteHandle, RouteSetup, TopicAddress};
/// use up_core::{WireFormatId, UUID};
///
/// # struct Codec { id: UUID, topic: UUri, encoding: Option<EncodingId> }
/// # impl USerializedWireCore for Codec {
/// #     type Message = CompactAttributes;
/// #     fn wire_format(&self) -> WireFormatId { WireFormatId(9) }
/// #     fn encode(&self, _: &CompactAttributes, out: &mut [u8]) -> Result<usize, UStatusCode> {
/// #         *out.first_mut().ok_or(up_core::UCode::ResourceExhausted)? = 1;
/// #         Ok(1)
/// #     }
/// #     fn decode_into(&self, _: &[u8], out: &mut CompactAttributes) -> Result<(), UStatusCode> {
/// #         let topic = TopicAddress::new(&self.topic).map_err(|_| up_core::UCode::InvalidArgument)?;
/// #         let mut header = UAttributesRef::publish(self.id, topic)
/// #             .map_err(|_| up_core::UCode::InvalidArgument)?;
/// #         header.encoding = self.encoding;
/// #         out.copy_from_raw_ref(&header)
/// #             .map_err(|_| UStatusCode::from(up_core::UCode::ResourceExhausted))
/// #     }
/// # }
/// # impl USerializedWireOwned for Codec {
/// #     fn decode(&self, bytes: &[u8]) -> Result<CompactAttributes, UStatusCode> {
/// #         let mut out = CompactAttributes::empty_raw();
/// #         self.decode_into(bytes, &mut out)?;
/// #         Ok(out)
/// #     }
/// # }
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let topic: UUri = "/10AB/1/1/8001".parse()?;
/// let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
/// let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
/// header.encoding = Some(EncodingId(1));
/// let frame = CompactFrame::for_len(&header, Some(5), WireFormatId(9))?;
/// # let codec = Codec { id, topic, encoding: Some(EncodingId(1)) };
///
/// let path = WriterTrust::TrustedSealed.admission_path()?;
/// let setup = RouteSetup::new(path, RouteDirection::Bidirectional, 64, 128)?;
/// let origin = TransportOrigin(1);
/// let route = RouteHandle::new(origin, 0, 0);
/// let mut slots: SlotCustody<AlignedSlots<2, 256>, 2> =
///     SlotCustody::new(origin, AlignedSlots::new());
/// let mut scratch = [0u8; 64];
///
/// // Scoped write & read guarantee zero silent custody drops on error or unwind.
/// slots.write_slot((route, &setup), &codec, &frame, &mut scratch, |buf| {
///     buf.copy_from_slice(b"hello");
///     Ok(Some(5))
/// })?;
///
/// let mark = slots.drain_mark();
/// let received = slots.read_next(route, mark, &codec, |meta, payload| {
///     assert_eq!(meta, &frame);
///     assert_eq!(payload, Some(&b"hello"[..]));
///     Ok(true)
/// })?;
/// assert_eq!(received, Some(true));
/// assert_eq!(slots.free_slots(), 2);
/// assert!(slots.verify_free_slots_wiped());
/// # Ok(())
/// # }
/// ```
///
/// ```compile_fail,E0599
/// use up_binding_core::local::{AlignedSlots, SlotCustody};
///
/// let slots: SlotCustody<AlignedSlots<2, 64>, 2> =
///     SlotCustody::new(up_core::frame::TransportOrigin(1), AlignedSlots::new());
/// let _fork = slots.clone();
/// ```
///
/// ```compile_fail,E0599
/// use up_binding_core::local::{AlignedSlots, SlotCustody};
///
/// let slots: SlotCustody<AlignedSlots<2, 64>, 2> =
///     SlotCustody::new(up_core::frame::TransportOrigin(1), AlignedSlots::new());
/// let _raw = slots.storage();
/// ```
#[must_use]
pub struct SlotCustody<S: SlotStorage, const SLOTS: usize> {
    ledger: LeaseTable<SLOTS>,
    storage: Option<S>,
    bindings: [Option<SlotBinding>; SLOTS],
}

const fn stale() -> UStatusCode {
    UStatusCode::from_code(UCode::FailedPrecondition)
}

const fn invalid() -> UStatusCode {
    UStatusCode::from_code(UCode::InvalidArgument)
}

const fn broken() -> UStatusCode {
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

    /// Scoped reserve -> fill -> publish helper that guarantees automatic abort and volatile
    /// wipe on any closure refusal or panic unwind.
    ///
    /// # Errors
    /// Returns [`UStatusCode`] if grant, `fill`, or publish refuses.
    pub fn write_slot<C, F, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        target: (RouteHandle, &RouteSetup),
        codec: &C,
        frame: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        header_scratch: &mut [u8],
        fill: F,
    ) -> Result<(), UStatusCode>
    where
        C: USerializedWireCore<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
        F: FnOnce(&mut [u8]) -> Result<Option<u32>, UStatusCode>,
    {
        let (route, setup) = target;
        let reservation = self.grant(route, setup, codec, frame, header_scratch)?;
        let mut guard = AbortGuard {
            custody: self,
            reservation: Some(reservation),
        };
        let written = {
            let Some(ref tx) = guard.reservation else {
                return Err(broken());
            };
            let payload = guard.custody.payload_mut(tx)?;
            match fill(payload) {
                Ok(n) => n,
                Err(code) => return Err(CommitRefused::not_exposed(code).status()),
            }
        };
        let Some(tx) = guard.reservation.take() else {
            return Err(broken());
        };
        match guard.custody.publish(tx, written) {
            Ok(()) => Ok(()),
            Err(refused) => match refused.into_settled() {
                Ok(settled) => Err(settled.status()),
                Err(held) => Err(held.status()),
            },
        }
    }

    /// Scoped take -> decode -> visit -> return helper that unconditionally returns and wipes
    /// the slot on every exit path (including decode failure, visitor error, or panic unwind).
    ///
    /// Returns `Ok(None)` when no frame is queued below `mark`.
    ///
    /// # Errors
    /// Returns [`UStatusCode`] if header decoding fails or `visit` returns an error.
    pub fn read_next<C, F, R, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        codec: &C,
        visit: F,
    ) -> Result<Option<R>, UStatusCode>
    where
        C: USerializedWireOwned<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
        F: FnOnce(&FrameMeta<TOKEN_CAP, TRACE_CAP>, Option<&[u8]>) -> Result<R, UStatusCode>,
    {
        let Some(loan) = self.take(route, mark) else {
            return Ok(None);
        };
        let mut guard = ReturnGuard {
            custody: self,
            loan: Some(loan),
        };
        let output = {
            let Some(ref rx) = guard.loan else {
                return Err(broken());
            };
            let mut meta = guard.custody.header(rx, codec)?;
            let meta_guard = ScrubRef::new(&mut meta);
            let payload = guard.custody.payload(rx)?;
            match visit(&meta_guard, payload) {
                Ok(value) => value,
                Err(code) => return Err(CommitRefused::not_exposed(code).status()),
            }
        };
        let Some(rx) = guard.loan.take() else {
            return Err(broken());
        };
        match guard.custody.give_back(rx) {
            Ok(()) => Ok(Some(output)),
            Err(refused) => match refused.into_settled() {
                Ok(status) => Err(status),
                Err(held) => Err(held.status()),
            },
        }
    }

    /// Reserves a slot on `route`, encodes the header privately in `header_scratch`, copies only
    /// the encoded header bytes into the reserved slot, zeroes all remaining slot bytes, and pins
    /// the route contract for [`Self::publish`].
    ///
    /// Performs `O(1)` route geometry checks plus `O(1)` span and base-address alignment checks
    /// on the granted slot itself (call [`Self::check_admits`] once at route setup to audit all
    /// `0..SLOTS` upfront). `header_scratch` is guarded by [`ScrubRef`] and wiped on every return
    /// path, including codec error or unwind.
    ///
    /// # Errors
    /// [`UCode::InvalidArgument`], [`UCode::ResourceExhausted`], [`UCode::Internal`], or the
    /// codec's refusal. Nothing is reserved on error.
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
        let mut scratch = ScrubRef::new(header_scratch);
        if SLOTS == 0 {
            return Err(UStatusCode::from_code(UCode::ResourceExhausted));
        }
        let (slot_len, align_mask) = self.check_setup_geometry(setup)?;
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
        let header_len = encode_checked(codec, frame.attributes(), &mut scratch)?;
        let frame_layout = FrameLayout::for_aligned_slot(setup, header_len, payload_len, slot_len)?;
        let layout = LocalLayout::from_frame(frame_layout);
        let header_bytes = scratch.get(..header_len).ok_or(broken())?;

        let reservation = self.ledger.reserve(route, len)?;
        let write_outcome = match self
            .storage
            .as_mut()
            .and_then(|storage| storage.slot_mut(reservation.slot()))
        {
            Some(slot) => {
                if slot.len() != slot_len {
                    Err(broken())
                } else if slot.as_ptr().addr() & align_mask != 0 {
                    Err(invalid())
                } else if let Some((head, rest)) = slot.split_at_mut_checked(header_len) {
                    head.copy_from_slice(header_bytes);
                    crate::uninit::volatile_zero(rest);
                    Ok(())
                } else {
                    Err(broken())
                }
            }
            None => Err(broken()),
        };
        if let Err(code) = write_outcome {
            let _ = self.abort(reservation);
            return Err(code);
        }
        let Some(entry) = self.binding_mut(reservation.slot()) else {
            let _ = self.abort(reservation);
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

    /// `O(1)` storage-level route geometry check without scanning all `0..SLOTS`.
    fn check_setup_geometry(&self, setup: &RouteSetup) -> Result<(usize, usize), UStatusCode> {
        let storage = self.storage.as_ref().ok_or(broken())?;
        let slot_len = storage.slot_len();
        if !usize::try_from(setup.max_payload_len()).is_ok_and(|max_len| max_len <= slot_len) {
            return Err(invalid());
        }
        let advertised = storage.align();
        let Some(align) = usize::try_from(setup.align()).ok() else {
            return Err(invalid());
        };
        if !align.is_power_of_two() || align > advertised {
            return Err(invalid());
        }
        Ok((slot_len, align.wrapping_sub(1)))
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
            return Err(CommitRefused::not_exposed(broken()));
        };
        if binding.route != ledger_route {
            self.abort(reservation)?;
            return Err(CommitRefused::not_exposed(broken()));
        }
        let present = binding.layout.payload_len().map(|_| reserved);
        let len = written.and_then(|len| usize::try_from(len).ok());
        let shortened = binding.layout.shortened(len);
        let admitted = binding.sizing.admits(present, written);
        let (true, Some(layout)) = (admitted, shortened) else {
            self.abort(reservation)?;
            return Err(CommitRefused::not_exposed(invalid()));
        };
        let Ok(payload) = self.payload_mut(&reservation) else {
            self.abort(reservation)?;
            return Err(CommitRefused::not_exposed(broken()));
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
        layout: LocalLayout,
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

    /// Releases the underlying storage back to the caller once all slots are free.
    ///
    /// # Errors
    /// Returns [`CustodyRefused`] carrying `self` intact (`FailedPrecondition`) when any slot is
    /// still reserved, ready, or loaned.
    pub fn into_storage(mut self) -> Result<S, CustodyRefused<UStatusCode, Self>> {
        if self.ledger.free_slots() == SLOTS {
            match self.storage.take() {
                Some(storage) => Ok(storage),
                None => Err(CustodyRefused::new(broken(), self)),
            }
        } else {
            Err(CustodyRefused::new(stale(), self))
        }
    }

    /// Transform payload bytes directly from a live RX loan into a disjoint live TX reservation
    /// when `S::disjoint_slots` supports disjoint borrows.
    ///
    /// # Errors
    /// [`UCode::FailedPrecondition`] for stale/foreign/aliased tokens; [`UCode::Internal`] when
    /// storage does not support disjoint borrows or on overclaim; or `apply`'s refusal.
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
            Some(_) => Some(rx_binding.layout.payload(rx_raw).ok_or(broken())?),
            None => None,
        };
        let output = tx_binding.layout.payload_mut(tx_raw).ok_or(broken())?;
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
    use crate::platform::{Align128, Align32};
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

    assert_not_impl!(
        Line<512, Align64>, Line<65, Align64>, Line<0, Align64>,
        Line<32, Align32>, Line<128, Align128>
        => Copy
    );
    assert_not_impl!(
        Line<512, Align64>, Line<65, Align64>, Line<0, Align64>,
        Line<32, Align32>, Line<128, Align128>
        => Clone
    );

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
    fn scoped_write_slot_and_read_next_auto_wipe_on_error_and_panic() -> Result<(), UStatusCode> {
        let fx = test_fixture(41)?;
        let mut custody =
            SlotCustody::<AlignedSlots<1, 64>, 1>::new(fx.origin, AlignedSlots::new());
        let mut scratch = [0u8; 16];

        let err = custody.write_slot(
            (fx.route, &fx.setup),
            &fx.codec,
            &fx.frame,
            &mut scratch,
            |buf| {
                buf.copy_from_slice(b"leak");
                Err(UCode::Cancelled.into())
            },
        );
        assert_eq!(err, Err(UCode::Cancelled.into()));
        assert_eq!(custody.free_slots(), 1);
        assert!(custody.verify_free_slots_wiped());

        let unwound = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
            let _ = custody.write_slot(
                (fx.route, &fx.setup),
                &fx.codec,
                &fx.frame,
                &mut scratch,
                |buf| {
                    buf.copy_from_slice(b"boom");
                    std::panic::resume_unwind(std::boxed::Box::new(()))
                },
            );
        }));
        assert!(unwound.is_err());
        assert_eq!(custody.free_slots(), 1);
        assert!(custody.verify_free_slots_wiped());

        custody.write_slot(
            (fx.route, &fx.setup),
            &fx.codec,
            &fx.frame,
            &mut scratch,
            |buf| {
                buf.copy_from_slice(b"good");
                Ok(Some(4))
            },
        )?;
        let mark = custody.drain_mark();
        let read_err = custody.read_next(fx.route, mark, &fx.codec, |_, payload| {
            assert_eq!(payload, Some(&b"good"[..]));
            Err::<(), _>(UCode::Aborted.into())
        });
        assert_eq!(read_err, Err(UCode::Aborted.into()));
        assert_eq!(custody.free_slots(), 1);
        assert!(custody.verify_free_slots_wiped());

        custody.write_slot(
            (fx.route, &fx.setup),
            &fx.codec,
            &fx.frame,
            &mut scratch,
            |buf| {
                buf.copy_from_slice(b"data");
                Ok(Some(4))
            },
        )?;
        let mark2 = custody.drain_mark();
        let read_unwound = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
            let _ = custody.read_next(fx.route, mark2, &fx.codec, |_, _| -> Result<(), _> {
                std::panic::resume_unwind(std::boxed::Box::new(()))
            });
        }));
        assert!(read_unwound.is_err());
        assert_eq!(custody.free_slots(), 1);
        assert!(custody.verify_free_slots_wiped());
        Ok(())
    }

    #[test]
    fn finish_commit_wipes_on_sequence_exhaustion_and_preserves_live_slot_on_stale(
    ) -> Result<(), UStatusCode> {
        let fx = test_fixture(9)?;
        let mut custody =
            SlotCustody::<AlignedSlots<1, 64>, 1>::new(fx.origin, AlignedSlots::new());
        let mut scratch = [0u8; 64];
        let tx = custody.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
        custody.payload_mut(&tx)?.copy_from_slice(b"data");
        let binding = custody.binding(tx.slot())?;

        let stale_err = custody.finish_commit(
            tx.slot(),
            Err(CommitRefused::not_exposed(stale())),
            binding.layout,
        );
        assert_eq!(stale_err, Err(CommitRefused::not_exposed(stale())));
        assert!(custody.bindings[0].is_some());
        assert_eq!(
            custody
                .storage
                .as_ref()
                .and_then(|storage| storage.slot(0))
                .and_then(|s| s.get(8..12)),
            Some(&b"data"[..])
        );

        let exhausted = UStatusCode::from_code(UCode::ResourceExhausted);
        let exhausted_err = custody.finish_commit(
            tx.slot(),
            Err(CommitRefused::not_exposed(exhausted)),
            binding.layout,
        );
        assert_eq!(exhausted_err, Err(CommitRefused::not_exposed(exhausted)));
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
        let mut custody =
            SlotCustody::<AlignedSlots<2, 64>, 2>::new(fx.origin, AlignedSlots::new());
        let mut scratch = [0u8; 16];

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
        let mut backing: AlignedSlots<4, 64> = AlignedSlots::new();
        assert_eq!(AlignedSlots::<4, 64>::align_bytes(), 64);
        assert_eq!(AlignedSlots::<2, 32, Align32>::align_bytes(), 32);
        assert_eq!(AlignedSlots::<2, 128, Align128>::align_bytes(), 128);
        for i in 0..4u32 {
            for j in 0..4u32 {
                if i == j {
                    assert!(backing.disjoint_slots(i, j).is_none());
                    continue;
                }
                let Some((rx, tx)) = backing.disjoint_slots(i, j) else {
                    panic!("disjoint slots ({i}, {j}) must succeed");
                };
                assert_eq!(rx.len(), 64);
                assert_eq!(tx.len(), 64);
                let (ar, at) = (rx.as_ptr().addr(), tx.as_ptr().addr());
                assert!(ar.wrapping_add(64) <= at || at.wrapping_add(64) <= ar);
            }
        }
        assert!(backing.disjoint_slots(0, 4).is_none());
    }

    #[test]
    fn drop_wipes_unread_published_slots_in_borrowed_storage() -> Result<(), UStatusCode> {
        let fx = test_fixture(31)?;
        let mut mem: AlignedSlots<1, 64> = AlignedSlots::new();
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

    #[test]
    fn grant_performs_o1_slot_admission_without_full_pool_scan() -> Result<(), UStatusCode> {
        use core::cell::Cell;

        struct CountingSlots<const N: usize> {
            inner: AlignedSlots<N, 64>,
            slot_reads: Cell<usize>,
            slot_writes: Cell<usize>,
        }
        impl<const N: usize> SlotStorage for CountingSlots<N> {
            fn slot_len(&self) -> usize {
                self.inner.slot_len()
            }
            fn align(&self) -> usize {
                self.inner.align()
            }
            fn slot(&self, index: u32) -> Option<&[u8]> {
                self.slot_reads.set(self.slot_reads.get().wrapping_add(1));
                self.inner.slot(index)
            }
            fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
                self.slot_writes.set(self.slot_writes.get().wrapping_add(1));
                self.inner.slot_mut(index)
            }
        }

        let fx = test_fixture(41)?;
        let storage = CountingSlots::<16> {
            inner: AlignedSlots::new(),
            slot_reads: Cell::new(0),
            slot_writes: Cell::new(0),
        };
        let mut custody = SlotCustody::<_, 16>::new(fx.origin, storage);
        custody.check_admits(&fx.setup).map_err(UStatusCode::from)?;
        if let Some(backing) = custody.storage.as_ref() {
            assert_eq!(backing.slot_reads.get(), 16);
            backing.slot_reads.set(0);
            backing.slot_writes.set(0);
        }

        let mut scratch = [0u8; 16];
        let tx = custody.grant(fx.route, &fx.setup, &fx.codec, &fx.frame, &mut scratch)?;
        if let Some(backing) = custody.storage.as_ref() {
            assert_eq!(backing.slot_reads.get(), 0);
            assert_eq!(backing.slot_writes.get(), 1);
        }
        custody.abort(tx).map_err(|e| e.status())?;
        Ok(())
    }
}
