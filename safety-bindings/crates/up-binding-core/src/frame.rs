// SPDX-License-Identifier: Apache-2.0
//! Physical frame geometry, base-relative payload alignment, and checked slot slicers.
//!
//! ```text
//! base_addr + 0              .. prefix_len                : in-band transport prefix (0 B for iceoryx2/DMA)
//! base_addr + prefix_len     .. prefix_len + metadata_len : encoded uProtocol metadata (UAttributes)
//! base_addr + meta_end       .. payload_offset            : runtime alignment gap
//! base_addr + payload_offset .. payload_offset + payload  : payload aligned to route align at base_addr
//! base_addr + payload_end    .. slot_len                  : unused or shortened tail
//! ```
#![forbid(unsafe_code)]

use crate::platform::REFUSAL_INVALID_ARGUMENT as INVALID;
use core::fmt;
use core::mem::MaybeUninit;
use core::num::NonZeroUsize;
use up_core::platform::PowerOfTwoAlign;
use up_core::{RefusalCode, RouteSetup};

/// Untrusted slot byte extents decoded from a received shared-memory sample (for example, an
/// out-of-band `iceoryx2` user header or an in-band `LoLa` prefix) for validation by
/// [`FrameLayout::verify_received`].
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameExtents {
    /// Leading in-band transport prefix length (`0` when the transport header is out-of-band).
    pub prefix_len: usize,
    /// Encoded uProtocol metadata length in bytes.
    pub metadata_len: usize,
    /// Claimed payload offset relative to the slot base.
    pub payload_offset: usize,
    /// Claimed payload length (`None` absent, `Some(0)` empty, `Some(n)` present).
    pub payload_len: Option<usize>,
}

/// Checked non-overlapping mutable uninitialized views of one physical transmit slot.
///
/// `Debug` prints lengths only and never reads uninitialized bytes.
#[must_use]
pub struct FrameSlicesUninit<'a> {
    /// In-band transport prefix `[0..prefix_len)`.
    pub prefix: &'a mut [MaybeUninit<u8>],
    /// Encoded metadata extent `[prefix_len..prefix_len + metadata_len)`.
    pub meta: &'a mut [MaybeUninit<u8>],
    /// Runtime alignment padding `[meta_end..payload_offset)`.
    pub pad: &'a mut [MaybeUninit<u8>],
    /// Reserved payload extent (`None` for an absent payload).
    pub payload: Option<&'a mut [MaybeUninit<u8>]>,
    /// Unused tail bytes `[payload_end..slot_len)`.
    pub tail: &'a mut [MaybeUninit<u8>],
}

impl fmt::Debug for FrameSlicesUninit<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameSlicesUninit")
            .field("prefix_len", &self.prefix.len())
            .field("meta_len", &self.meta.len())
            .field("pad_len", &self.pad.len())
            .field("payload_len", &self.payload.as_ref().map(|p| p.len()))
            .field("tail_len", &self.tail.len())
            .finish()
    }
}

/// Checked non-overlapping immutable views of one received physical slot.
///
/// `Debug` prints lengths only and never leaks payload or credential bytes.
#[must_use]
pub struct FrameSlices<'a> {
    /// In-band transport prefix `[0..prefix_len)`.
    pub prefix: &'a [u8],
    /// Encoded metadata extent `[prefix_len..prefix_len + metadata_len)`.
    pub meta: &'a [u8],
    /// Payload bytes (`None` absent, `Some(&[])` empty).
    pub payload: Option<&'a [u8]>,
}

impl fmt::Debug for FrameSlices<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameSlices")
            .field("prefix_len", &self.prefix.len())
            .field("meta_len", &self.meta.len())
            .field("payload_len", &self.payload.map(<[u8]>::len))
            .finish()
    }
}

/// Validated byte layout of one frame inside a physical slot, supporting both pre-aligned
/// local/DMA slots and arbitrary runtime base addresses (`iceoryx2` unaligned slices, `LoLa`
/// 16 B slots with up to 4,096 B payload alignment).
///
/// Enforces non-null `base_addr`, non-wrapping address-space ceilings for both
/// `base_addr + slot_len` and `base_addr + payload_offset` (including `Some(0)` empty payloads),
/// and out-of-band header disjointness via [`Self::check_disjoint_header`].
///
/// ```
/// use up_binding_core::{FrameExtents, FrameLayout};
/// use up_core::frame::AdmissionPath;
/// use up_core::{RouteDirection, RouteSetup};
///
/// let setup = RouteSetup::new(
///     AdmissionPath::DirectTrustedSealed,
///     RouteDirection::Bidirectional,
///     64,
///     128,
/// )
/// .expect("valid route setup");
/// // Unaligned slice base (addr % 64 == 16): payload_offset rounds to 48 so (base + 48) % 64 == 0.
/// let layout = FrameLayout::open(&setup, 0x1010, 256, 0, 20, Some(64))?;
/// assert_eq!(layout.payload_offset(), 48);
/// assert_eq!((0x1010 + layout.payload_offset()) % 64, 0);
///
/// let extents: FrameExtents = layout.extents();
/// let verified = FrameLayout::verify_received(&setup, 0x1010, 256, extents)?;
/// assert_eq!(verified, layout);
/// # Ok::<(), up_core::RefusalCode>(())
/// ```
#[must_use]
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct FrameLayout {
    prefix_len: usize,
    metadata_len: usize,
    payload_offset: usize,
    /// Niche-encoded payload length (`Some(n)` -> `Some(NonZeroUsize(n + 1))`, `None` -> `None`),
    /// keeping `FrameLayout` compact (`5 * usize`, saving a full machine word on bare-metal stacks).
    payload_len_plus_one: Option<NonZeroUsize>,
    slot_len: usize,
}

impl fmt::Debug for FrameLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameLayout")
            .field("prefix_len", &self.prefix_len)
            .field("metadata_len", &self.metadata_len)
            .field("payload_offset", &self.payload_offset)
            .field("payload_len", &self.payload_len())
            .field("slot_len", &self.slot_len)
            .finish()
    }
}

const fn encode_payload_len(len: Option<usize>) -> Result<Option<NonZeroUsize>, RefusalCode> {
    match len {
        None => Ok(None),
        Some(n) => match n.checked_add(1) {
            Some(plus_one) => Ok(NonZeroUsize::new(plus_one)),
            None => Err(INVALID),
        },
    }
}

const fn decode_payload_len(encoded: Option<NonZeroUsize>) -> Option<usize> {
    match encoded {
        None => None,
        Some(nz) => Some(nz.get().saturating_sub(1)),
    }
}

const fn within_u32(len: usize, limit: u32) -> bool {
    len <= limit as usize
}

impl FrameLayout {
    /// Compute a base-relative frame layout for a physical transmit slot at runtime address
    /// `base_addr` with capacity `slot_len` bytes.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) when `base_addr == 0`, `slot_len > isize::MAX`,
    /// `base_addr + slot_len` overflows the address space, metadata or payload exceeds `setup`,
    /// or the aligned payload extent does not fit within `slot_len` and the address ceiling
    /// (including `Some(0)` empty payloads).
    #[must_use = "handle a frame that does not fit the slot or route"]
    pub const fn open(
        setup: &RouteSetup,
        base_addr: usize,
        slot_len: usize,
        prefix_len: usize,
        metadata_len: usize,
        payload_len: Option<usize>,
    ) -> Result<Self, RefusalCode> {
        if base_addr == 0 || slot_len > isize::MAX as usize {
            return Err(INVALID);
        }
        if base_addr.checked_add(slot_len).is_none() {
            return Err(INVALID);
        }
        let header_fits = match setup.max_metadata_len() {
            Some(limit) => within_u32(metadata_len, limit),
            None => true,
        };
        let payload_bytes = match payload_len {
            Some(n) => n,
            None => 0,
        };
        if !header_fits || !within_u32(payload_bytes, setup.max_payload_len()) {
            return Err(INVALID);
        }
        let Some(align) = PowerOfTwoAlign::new(setup.align()) else {
            return Err(INVALID);
        };
        let Some(meta_end) = prefix_len.checked_add(metadata_len) else {
            return Err(INVALID);
        };
        let Some(abs_meta_end) = base_addr.checked_add(meta_end) else {
            return Err(INVALID);
        };
        let Some(abs_payload) = align.round_up_usize(abs_meta_end) else {
            return Err(INVALID);
        };
        let Some(payload_offset) = abs_payload.checked_sub(base_addr) else {
            return Err(INVALID);
        };
        let Some(payload_end) = payload_offset.checked_add(payload_bytes) else {
            return Err(INVALID);
        };
        if payload_end > slot_len || base_addr.checked_add(payload_end).is_none() {
            return Err(INVALID);
        }
        let Ok(payload_len_plus_one) = encode_payload_len(payload_len) else {
            return Err(INVALID);
        };
        Ok(Self {
            prefix_len,
            metadata_len,
            payload_offset,
            payload_len_plus_one,
            slot_len,
        })
    }

    /// Validate untrusted received slot extents `extents` against `setup`, runtime `base_addr`,
    /// and physical `slot_len`.
    ///
    /// Enforces non-null `base_addr`, non-wrapping `base_addr + slot_len`, non-wrapping
    /// `base_addr + payload_offset` (even for `Some(0)` empty payloads), exact base-relative
    /// alignment `(base_addr + payload_offset) % setup.align() == 0`, and full extent fit.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) when any bound, ceiling, alignment, or route rule fails.
    #[must_use = "reject a malformed received frame layout"]
    pub const fn verify_received(
        setup: &RouteSetup,
        base_addr: usize,
        slot_len: usize,
        extents: FrameExtents,
    ) -> Result<Self, RefusalCode> {
        if base_addr == 0 || slot_len > isize::MAX as usize {
            return Err(INVALID);
        }
        if base_addr.checked_add(slot_len).is_none() {
            return Err(INVALID);
        }
        let header_fits = match setup.max_metadata_len() {
            Some(limit) => within_u32(extents.metadata_len, limit),
            None => true,
        };
        let payload_bytes = match extents.payload_len {
            Some(n) => n,
            None => 0,
        };
        if !header_fits || !within_u32(payload_bytes, setup.max_payload_len()) {
            return Err(INVALID);
        }
        let Some(align) = PowerOfTwoAlign::new(setup.align()) else {
            return Err(INVALID);
        };
        let Some(meta_end) = extents.prefix_len.checked_add(extents.metadata_len) else {
            return Err(INVALID);
        };
        if extents.payload_offset < meta_end {
            return Err(INVALID);
        }
        let Some(abs_payload) = base_addr.checked_add(extents.payload_offset) else {
            return Err(INVALID);
        };
        let mask = (align.bytes() as usize).wrapping_sub(1);
        if (abs_payload & mask) != 0 {
            return Err(INVALID);
        }
        let Some(payload_end) = extents.payload_offset.checked_add(payload_bytes) else {
            return Err(INVALID);
        };
        if payload_end > slot_len || base_addr.checked_add(payload_end).is_none() {
            return Err(INVALID);
        }
        let Ok(payload_len_plus_one) = encode_payload_len(extents.payload_len) else {
            return Err(INVALID);
        };
        Ok(Self {
            prefix_len: extents.prefix_len,
            metadata_len: extents.metadata_len,
            payload_offset: extents.payload_offset,
            payload_len_plus_one,
            slot_len,
        })
    }

    /// Compute a relative frame layout for a pre-aligned local/DMA slot (`prefix_len == 0`,
    /// slot base guaranteed aligned to `setup.align()`).
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) when metadata or payload exceeds `setup`, alignment
    /// rounds past `usize::MAX`, or the extent exceeds `slot_len`.
    #[must_use = "handle a frame that does not fit the aligned slot"]
    pub const fn for_aligned_slot(
        setup: &RouteSetup,
        metadata_len: usize,
        payload_len: Option<usize>,
        slot_len: usize,
    ) -> Result<Self, RefusalCode> {
        if slot_len > isize::MAX as usize {
            return Err(INVALID);
        }
        let header_fits = match setup.max_metadata_len() {
            Some(limit) => within_u32(metadata_len, limit),
            None => true,
        };
        let payload_bytes = match payload_len {
            Some(n) => n,
            None => 0,
        };
        if !header_fits || !within_u32(payload_bytes, setup.max_payload_len()) {
            return Err(INVALID);
        }
        let Some(align) = PowerOfTwoAlign::new(setup.align()) else {
            return Err(INVALID);
        };
        let Some(payload_offset) = align.round_up_usize(metadata_len) else {
            return Err(INVALID);
        };
        let Some(payload_end) = payload_offset.checked_add(payload_bytes) else {
            return Err(INVALID);
        };
        if payload_end > slot_len {
            return Err(INVALID);
        }
        let Ok(payload_len_plus_one) = encode_payload_len(payload_len) else {
            return Err(INVALID);
        };
        Ok(Self {
            prefix_len: 0,
            metadata_len,
            payload_offset,
            payload_len_plus_one,
            slot_len,
        })
    }

    /// True iff two non-null address intervals `[base_a, base_a + len_a)` and
    /// `[base_b, base_b + len_b)` fit in the address space without wrapping and do not overlap.
    #[must_use]
    pub const fn is_disjoint_from(
        base_a: usize,
        len_a: usize,
        base_b: usize,
        len_b: usize,
    ) -> bool {
        if base_a == 0 || base_b == 0 {
            return false;
        }
        let (Some(end_a), Some(end_b)) = (base_a.checked_add(len_a), base_b.checked_add(len_b))
        else {
            return false;
        };
        end_a <= base_b || end_b <= base_a
    }

    /// Verify that an out-of-band header mapping (such as an `iceoryx2` 40 B user header)
    /// is non-null, 8-byte aligned, non-empty, within single-object and address-space limits,
    /// and strictly disjoint from `[slot_addr, slot_addr + slot_len)`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) on null base, misalignment, zero header length,
    /// overflow, or range overlap.
    #[must_use = "reject an invalid or overlapping out-of-band header"]
    pub const fn check_disjoint_header(
        header_addr: usize,
        header_len: usize,
        slot_addr: usize,
        slot_len: usize,
    ) -> Result<(), RefusalCode> {
        if header_len == 0
            || header_addr == 0
            || slot_addr == 0
            || (header_addr & 7) != 0
            || header_len > isize::MAX as usize
            || slot_len > isize::MAX as usize
        {
            return Err(INVALID);
        }
        if Self::is_disjoint_from(header_addr, header_len, slot_addr, slot_len) {
            Ok(())
        } else {
            Err(INVALID)
        }
    }

    /// Leading in-band transport prefix length in bytes.
    #[must_use]
    pub const fn prefix_len(&self) -> usize {
        self.prefix_len
    }

    /// Encoded uProtocol metadata length in bytes.
    #[must_use]
    pub const fn metadata_len(&self) -> usize {
        self.metadata_len
    }

    /// Runtime alignment padding bytes between metadata and payload.
    #[must_use]
    pub const fn pad_len(&self) -> usize {
        self.payload_offset
            .saturating_sub(self.prefix_len.saturating_add(self.metadata_len))
    }

    /// Byte offset where the payload starts relative to the slot base.
    #[must_use]
    pub const fn payload_offset(&self) -> usize {
        self.payload_offset
    }

    /// Payload length in bytes, or `None` for an absent payload.
    #[must_use]
    pub const fn payload_len(&self) -> Option<usize> {
        decode_payload_len(self.payload_len_plus_one)
    }

    /// True iff a payload is present (`Some(_)`).
    #[must_use]
    pub const fn has_payload(&self) -> bool {
        self.payload_len_plus_one.is_some()
    }

    /// Total physical slot capacity validated for this layout.
    #[must_use]
    pub const fn slot_len(&self) -> usize {
        self.slot_len
    }

    /// Export the slot byte extents for header encoding or verification.
    pub const fn extents(&self) -> FrameExtents {
        FrameExtents {
            prefix_len: self.prefix_len,
            metadata_len: self.metadata_len,
            payload_offset: self.payload_offset,
            payload_len: self.payload_len(),
        }
    }

    /// Return a shortened copy of this layout when `len` preserves payload presence and does not
    /// exceed the reserved payload length.
    #[must_use]
    pub(crate) const fn shortened(self, len: Option<usize>) -> Option<Self> {
        match (self.payload_len(), len) {
            (None, None) => Some(self),
            (Some(most), Some(now)) if now <= most => match encode_payload_len(Some(now)) {
                Ok(payload_len_plus_one) => Some(Self {
                    payload_len_plus_one,
                    ..self
                }),
                Err(_) => None,
            },
            _ => None,
        }
    }

    /// Split a mutable uninitialized slot buffer into non-overlapping prefix, metadata, padding,
    /// payload, and tail regions.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slot.len() < self.slot_len()`.
    pub fn split_uninit_mut<'a>(
        &self,
        slot: &'a mut [MaybeUninit<u8>],
    ) -> Result<FrameSlicesUninit<'a>, RefusalCode> {
        let (active, _extra) = slot.split_at_mut_checked(self.slot_len).ok_or(INVALID)?;
        let (prefix, rest) = active
            .split_at_mut_checked(self.prefix_len)
            .ok_or(INVALID)?;
        let (meta, rest) = rest
            .split_at_mut_checked(self.metadata_len)
            .ok_or(INVALID)?;
        let (pad, rest) = rest.split_at_mut_checked(self.pad_len()).ok_or(INVALID)?;
        let (payload, tail) = match self.payload_len() {
            Some(len) => {
                let (p, t) = rest.split_at_mut_checked(len).ok_or(INVALID)?;
                (Some(p), t)
            }
            None => (None, rest),
        };
        Ok(FrameSlicesUninit {
            prefix,
            meta,
            pad,
            payload,
            tail,
        })
    }

    /// Split an immutable received slot buffer into prefix, metadata, and payload slices.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slot.len() < self.slot_len()`.
    pub fn split_ro<'a>(&self, slot: &'a [u8]) -> Result<FrameSlices<'a>, RefusalCode> {
        let active = slot.get(..self.slot_len).ok_or(INVALID)?;
        let prefix = active.get(..self.prefix_len).ok_or(INVALID)?;
        let meta_end = self
            .prefix_len
            .checked_add(self.metadata_len)
            .ok_or(INVALID)?;
        let meta = active.get(self.prefix_len..meta_end).ok_or(INVALID)?;
        let payload = match self.payload_len() {
            Some(len) => {
                let end = self.payload_offset.checked_add(len).ok_or(INVALID)?;
                Some(active.get(self.payload_offset..end).ok_or(INVALID)?)
            }
            None => None,
        };
        Ok(FrameSlices {
            prefix,
            meta,
            payload,
        })
    }

    /// Borrow the in-band transport prefix slice from `slot`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slot` is shorter than `self.slot_len()`.
    pub fn prefix_slice<'a>(&self, slot: &'a [u8]) -> Result<&'a [u8], RefusalCode> {
        Ok(self.split_ro(slot)?.prefix)
    }

    /// Borrow the encoded metadata slice from `slot`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slot` is shorter than `self.slot_len()`.
    pub fn meta_slice<'a>(&self, slot: &'a [u8]) -> Result<&'a [u8], RefusalCode> {
        Ok(self.split_ro(slot)?.meta)
    }

    /// Borrow the payload slice from `slot` (`None` when payload is absent).
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slot` is shorter than `self.slot_len()`.
    pub fn payload_slice<'a>(&self, slot: &'a [u8]) -> Result<Option<&'a [u8]>, RefusalCode> {
        Ok(self.split_ro(slot)?.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use up_core::frame::AdmissionPath;
    use up_core::RouteDirection;

    fn setup(align: u32, max_payload: u32) -> RouteSetup {
        RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            align,
            max_payload,
        )
        .expect("valid route setup")
    }

    #[test]
    fn base_relative_alignment_handles_ice_and_lola_geometries() -> Result<(), RefusalCode> {
        let s64 = setup(64, 128);
        let ice = FrameLayout::open(&s64, 0x1010, 256, 0, 20, Some(64))?;
        assert_eq!(ice.prefix_len(), 0);
        assert_eq!(ice.metadata_len(), 20);
        assert_eq!(ice.pad_len(), 28);
        assert_eq!(ice.payload_offset(), 48);
        assert_eq!((0x1010 + ice.payload_offset()) % 64, 0);
        assert_eq!(
            FrameLayout::verify_received(&s64, 0x1010, 256, ice.extents())?,
            ice
        );

        let s128 = setup(128, 512);
        let lol = FrameLayout::open(&s128, 0x2010, 512, 32, 19, Some(128))?;
        assert_eq!(lol.payload_offset(), 112);
        assert_eq!(lol.pad_len(), 61);
        assert_eq!((0x2010 + lol.payload_offset()) % 128, 0);
        assert_eq!(
            FrameLayout::verify_received(&s128, 0x2010, 512, lol.extents())?,
            lol
        );
        Ok(())
    }

    #[test]
    fn rejects_null_base_address_ceilings_and_overlapping_headers() {
        let s1 = setup(1, 64);
        let s8 = setup(8, 64);

        assert_eq!(FrameLayout::open(&s8, 0, 64, 0, 8, Some(8)), Err(INVALID));
        let extents = FrameExtents {
            prefix_len: 0,
            metadata_len: 8,
            payload_offset: 8,
            payload_len: Some(8),
        };
        assert_eq!(
            FrameLayout::verify_received(&s8, 0, 64, extents),
            Err(INVALID)
        );

        assert_eq!(
            FrameLayout::open(&s1, usize::MAX - 7, 8, 0, 8, Some(0)),
            Err(INVALID)
        );
        assert_eq!(
            FrameLayout::verify_received(
                &s1,
                usize::MAX - 7,
                8,
                FrameExtents {
                    prefix_len: 0,
                    metadata_len: 8,
                    payload_offset: 8,
                    payload_len: Some(0),
                },
            ),
            Err(INVALID)
        );
        let edge = FrameLayout::open(&s1, usize::MAX - 7, 7, 0, 7, Some(0));
        assert!(edge.is_ok());

        assert_eq!(
            FrameLayout::check_disjoint_header(0x1000, 40, 0x1040, 256),
            Ok(())
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(0x1000, 40, 0x1028, 256),
            Ok(())
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(0, 40, 0x1040, 256),
            Err(INVALID)
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(0x1000, 40, 0, 256),
            Err(INVALID)
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(0x1004, 40, 0x1040, 256),
            Err(INVALID)
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(0x1000, 0, 0x1040, 256),
            Err(INVALID)
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(0x1000, 40, 0x1027, 256),
            Err(INVALID)
        );
        assert_eq!(
            FrameLayout::check_disjoint_header(usize::MAX - 15, 40, 0x1000, 64),
            Err(INVALID)
        );
    }
}

#[cfg(kani)]
#[kani::proof]
fn kani_frame_layout_for_aligned_slot() {
    use up_core::frame::AdmissionPath;
    use up_core::RouteDirection;

    let shift: u32 = kani::any();
    kani::assume(shift <= 12);
    let align = 1u32 << shift;
    let setup = kani_ok!(RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        align,
        128,
    ));
    let meta: usize = kani::any();
    let payload: Option<usize> = kani::any();
    let slot: usize = kani::any();
    let bytes = payload.unwrap_or(0);
    let mask = u128::from(align) - 1;
    let offset = (meta as u128 + mask) & !mask;
    let fits =
        slot <= isize::MAX as usize && bytes <= 128 && offset + bytes as u128 <= slot as u128;
    match FrameLayout::for_aligned_slot(&setup, meta, payload, slot) {
        Ok(layout) => {
            assert!(fits);
            assert_eq!(layout.prefix_len(), 0);
            assert_eq!(layout.metadata_len(), meta);
            assert_eq!(layout.payload_offset() as u128, offset);
            assert_eq!(layout.payload_len(), payload);
            assert_eq!(layout.slot_len(), slot);
        }
        Err(code) => {
            assert_eq!(code, INVALID);
            assert!(!fits);
        }
    }
}

#[cfg(kani)]
#[kani::proof]
fn kani_frame_layout_round_up() {
    use up_core::frame::AdmissionPath;
    use up_core::RouteDirection;
    let align_shift: u32 = kani::any();
    kani::assume(align_shift <= 12);
    let align = 1u32.wrapping_shl(align_shift);
    let setup = kani_ok!(RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        align,
        128,
    ));
    let base: usize = kani::any();
    let prefix: usize = kani::any();
    let meta: usize = kani::any();
    let len: usize = kani::any();
    let slot: usize = kani::any();
    let has_payload: bool = kani::any();
    let payload_len = has_payload.then_some(len);
    let payload_bytes = payload_len.unwrap_or(0);
    let mask = u128::from(align) - 1;
    let header_end = base as u128 + prefix as u128 + meta as u128;
    let aligned = (header_end + mask) & !mask;
    let end = base as u128 + slot as u128;
    let fits = base != 0
        && slot <= isize::MAX as usize
        && payload_bytes <= 128
        && end <= usize::MAX as u128
        && aligned + payload_bytes as u128 <= end;

    match FrameLayout::open(&setup, base, slot, prefix, meta, payload_len) {
        Ok(layout) => {
            assert!(fits);
            assert_eq!(layout.payload_len(), payload_len);
            let offset = layout.payload_offset();
            let absolute = kani_some!(base.checked_add(offset));
            assert_eq!(absolute as u128, aligned);
            assert_eq!(absolute as u128 & mask, 0);
            assert!(absolute.checked_add(payload_bytes).is_some());
            assert!(kani_some!(offset.checked_add(payload_bytes)) <= slot);
            let extents = layout.extents();
            assert_eq!(
                FrameLayout::verify_received(&setup, base, slot, extents),
                Ok(layout)
            );
            assert_eq!(
                FrameLayout::verify_received(&setup, 0, slot, extents),
                Err(INVALID)
            );
            if let Some(previous) = offset.checked_sub(1) {
                let mut bad = extents;
                bad.payload_offset = previous;
                assert_eq!(
                    FrameLayout::verify_received(&setup, base, slot, bad),
                    Err(INVALID)
                );
            }
        }
        Err(err) => {
            assert_eq!(err, INVALID);
            assert!(!fits);
        }
    }
}
