// SPDX-License-Identifier: Apache-2.0
//! Audited immutable receive loans ([`RxBacking`], [`RxPin`]).
#![deny(unsafe_op_in_unsafe_fn)]

use crate::custody::CustodyRefused;
use crate::platform::region::RegionDescriptor;
use crate::platform::REFUSAL_INVALID_ARGUMENT as INVALID;
use core::fmt;
use core::ptr::NonNull;
use up_core::platform::PowerOfTwoAlign;
use up_core::RefusalCode;

fn aligned(ptr: *const u8, align: PowerOfTwoAlign) -> bool {
    ptr.addr() & (align.bytes() as usize).wrapping_sub(1) == 0
}

/// Unified immutable receive loan backing (`iceoryx2::Sample`, `LoLa` `SamplePtr`, or DMA slot).
///
/// Views stay immutable through the last borrow, including every view held by [`RxPin`].
///
/// ```compile_fail,E0599
/// fn write<R: up_binding_core::RxBacking>(r: &mut R) {
///     r.slot_mut();
/// }
/// ```
///
/// # Safety
/// Implementers MUST uphold:
/// 1. Every slice returned by [`Self::metadata`] and [`Self::payload`] resides in stable,
///    non-moving backing (valid across moves of `self`; never a `noalias` unique `Box` field
///    retagged on move), is fully initialized, and is immutable with all CPU and DMA writers
///    excluded throughout the loan until exclusive finalization after the last borrow ends.
/// 2. If [`Self::payload`] returns `Some(slice)`, its pointer is aligned to
///    [`Self::payload_align`] (even for empty `Some(&[])`).
/// 3. If [`Self::region_slot`] returns `Some((descriptor, slot))`, `descriptor.is_geometry_valid()`
///    holds, `slot < descriptor.slots`, and any present payload fits `descriptor.slot_len` and
///    satisfies `descriptor.align`.
/// 4. Finalization must be safe on the permitted thread. For immutable or foreign-shared
///    memory, `Drop` and physical return MUST write only to a separate writable ledger and
///    MUST NEVER write RX slot bytes. An exclusively owned writable local pool slot may be
///    volatile-zeroed under `&mut self` (including `Drop`) only after all borrowed views end
///    and before the slot becomes available to any producer.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `RxBacking`",
    note = "implement `unsafe trait RxBacking` on a `Send` immutable receive loan handle (such as `SlotRead` or an SHM/DMA sample) to pin it with `RxPin::try_new`"
)]
#[allow(unsafe_code)]
pub unsafe trait RxBacking: Send {
    /// Required byte alignment of [`Self::payload`].
    fn payload_align(&self) -> PowerOfTwoAlign;

    /// Immutable encoded metadata bytes beside the payload (empty when unused or out-of-band).
    fn metadata(&self) -> &[u8] {
        &[]
    }

    /// Immutable view of the loaned payload (`None` absent, `Some(&[])` empty).
    fn payload(&self) -> Option<&[u8]>;

    /// Optional DMA arena descriptor and slot index for arena-backed loans.
    fn region_slot(&self) -> Option<(&RegionDescriptor, u32)> {
        None
    }
}

/// Audited `Send + Sync` pin over a `Send + !Sync` immutable receive loan handle (such as
/// `iceoryx2::Sample`, `LoLa` `SamplePtr`, or a DMA slot handle).
///
/// Validates metadata and payload slices once at [`Self::try_new`] and caches their frozen
/// `(NonNull<u8>, usize)` views. Never calls methods on `H` after construction; only
/// [`Self::into_loan`] returns the underlying handle by value.
#[must_use = "inspect or drop the pinned read view"]
pub struct RxPin<H: RxBacking> {
    loan: H,
    payload_align: PowerOfTwoAlign,
    descriptor: Option<RegionDescriptor>,
    metadata: (NonNull<u8>, usize),
    payload: Option<(NonNull<u8>, usize)>,
}

#[allow(unsafe_code)]
// SAFETY: `H` is `Send` and the cached pointers into stable immutable backing remain valid across moves.
unsafe impl<H: RxBacking> Send for RxPin<H> {}
#[allow(unsafe_code)]
// SAFETY: Shared methods read only frozen metadata/payload pointers into immutable external backing,
// never touch `H`, and handle extraction consumes `self` by value.
unsafe impl<H: RxBacking> Sync for RxPin<H> {}

impl<H: RxBacking> RxPin<H> {
    /// Validate `loan`'s optional arena geometry, metadata span, and payload alignment once,
    /// freezing immutable views for lock-free shared reading across threads.
    ///
    /// # Errors
    /// Returns [`CustodyRefused`] carrying `loan` intact on invalid descriptor geometry,
    /// out-of-range slot, oversized span, address wrap, or alignment mismatch.
    pub fn try_new(loan: H) -> Result<Self, CustodyRefused<RefusalCode, H>> {
        let payload_align = loan.payload_align();
        let descriptor = match loan.region_slot() {
            Some((desc, slot)) => {
                if !desc.is_geometry_valid() || slot >= desc.slots {
                    return Err(CustodyRefused::from_refusal(INVALID, loan));
                }
                Some(*desc)
            }
            None => None,
        };
        let meta = loan.metadata();
        if meta.len() > isize::MAX as usize
            || meta.as_ptr().addr().checked_add(meta.len()).is_none()
        {
            return Err(CustodyRefused::from_refusal(INVALID, loan));
        }
        let metadata = (NonNull::from(meta).cast::<u8>(), meta.len());
        let payload = if let Some(bytes) = loan.payload() {
            if bytes.len() > isize::MAX as usize
                || bytes.as_ptr().addr().checked_add(bytes.len()).is_none()
                || !aligned(bytes.as_ptr(), payload_align)
            {
                return Err(CustodyRefused::from_refusal(INVALID, loan));
            }
            if let Some(desc) = descriptor {
                if bytes.len() > desc.slot_len || !aligned(bytes.as_ptr(), desc.align) {
                    return Err(CustodyRefused::from_refusal(INVALID, loan));
                }
            }
            Some((NonNull::from(bytes).cast::<u8>(), bytes.len()))
        } else {
            None
        };
        Ok(Self {
            loan,
            payload_align,
            descriptor,
            metadata,
            payload,
        })
    }

    /// Validated payload alignment of this pinned loan.
    pub const fn payload_align(&self) -> PowerOfTwoAlign {
        self.payload_align
    }

    /// Optional attested arena descriptor when `H` reported one via [`RxBacking::region_slot`].
    #[must_use]
    pub const fn descriptor(&self) -> Option<&RegionDescriptor> {
        self.descriptor.as_ref()
    }

    /// Frozen immutable metadata bytes.
    #[must_use]
    #[allow(unsafe_code)]
    pub fn metadata(&self) -> &[u8] {
        let (ptr, len) = self.metadata;
        // SAFETY: `ptr` is non-null, aligned for `u8` (align 1), retains original read provenance
        // within one live allocation, `len <= isize::MAX` was verified in `try_new`, and the live
        // `RxBacking` loan keeps all `len` bytes initialized and immutable for the returned borrow.
        unsafe { core::slice::from_raw_parts(ptr.as_ptr(), len) }
    }

    /// Frozen immutable payload bytes (`None` absent, `Some(&[])` empty).
    #[must_use]
    #[allow(unsafe_code)]
    pub fn payload(&self) -> Option<&[u8]> {
        self.payload.map(|(ptr, len)| {
            // SAFETY: `ptr` is non-null, aligned for `u8` (and verified aligned to `payload_align`
            // in `try_new`), retains original read provenance within one live allocation,
            // `len <= isize::MAX`, and the live `RxBacking` loan keeps all `len` bytes initialized
            // and immutable for the returned borrow.
            unsafe { core::slice::from_raw_parts(ptr.as_ptr(), len) }
        })
    }

    /// Consume the pin and return the underlying loan handle for physical release.
    #[must_use]
    pub fn into_loan(self) -> H {
        self.loan
    }
}

impl<H: RxBacking> fmt::Debug for RxPin<H> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RxPin")
            .field("payload_align", &self.payload_align)
            .field("descriptor", &self.descriptor)
            .field("metadata_len", &self.metadata.1)
            .field("payload_len", &self.payload.map(|(_, n)| n))
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custody::ResultCustodyExt;
    use core::cell::Cell;
    use core::sync::atomic::{AtomicU32, Ordering};
    use up_core::RefusalCode;

    const ALIGN: PowerOfTwoAlign = PowerOfTwoAlign::new(4).unwrap();
    const REGION: RegionDescriptor = RegionDescriptor::new(2, 8, 8, ALIGN)
        .with_identity(1, 3, 2, 0)
        .with_line(Some(ALIGN));

    #[repr(C, align(8))]
    struct ReadOnly([u8; 16]);
    static RO: ReadOnly = ReadOnly(*b"abcdefghABCDEFGH");

    struct Rx<'a> {
        meta: &'static [u8],
        bytes: Option<&'static [u8]>,
        slot: u32,
        reads: Cell<usize>,
        returns: &'a AtomicU32,
    }

    #[allow(unsafe_code)]
    // SAFETY: Moving the handle preserves immutable static backing; Drop writes only `returns`.
    unsafe impl RxBacking for Rx<'_> {
        fn payload_align(&self) -> PowerOfTwoAlign {
            ALIGN
        }
        fn metadata(&self) -> &[u8] {
            self.meta
        }
        fn payload(&self) -> Option<&[u8]> {
            self.reads.set(self.reads.get().wrapping_add(1));
            self.bytes
        }
        fn region_slot(&self) -> Option<(&RegionDescriptor, u32)> {
            Some((&REGION, self.slot))
        }
    }

    impl Drop for Rx<'_> {
        fn drop(&mut self) {
            self.returns.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn rx_pin_shares_metadata_and_payload_without_reborrowing_handle() -> Result<(), RefusalCode> {
        let returns = AtomicU32::new(0);
        let rx = |bytes, slot| Rx {
            meta: b"hdr",
            bytes,
            slot,
            reads: Cell::new(0),
            returns: &returns,
        };
        for bytes in [None, RO.0.get(..0), RO.0.get(..8)] {
            let pin = RxPin::try_new(rx(bytes, 0)).abandon_err()?;
            assert_eq!(pin.payload_align(), ALIGN);
            assert_eq!(pin.descriptor(), Some(&REGION));
            std::thread::scope(|s| {
                s.spawn(|| {
                    assert_eq!(pin.metadata(), b"hdr");
                    assert_eq!(pin.payload(), bytes);
                });
                s.spawn(|| {
                    assert_eq!(pin.metadata(), b"hdr");
                    assert_eq!(pin.payload(), bytes);
                });
                assert!(!std::format!("{pin:?}").contains("97, 98"));
            });
            let loan = pin.into_loan();
            assert_eq!(loan.reads.get(), 1);
            drop(loan);
        }
        assert_eq!(returns.load(Ordering::Relaxed), 3);

        let pin = RxPin::try_new(rx(RO.0.get(..8), 1)).abandon_err()?;
        std::thread::scope(|s| {
            s.spawn(move || drop(pin));
        });
        assert_eq!(returns.load(Ordering::Relaxed), 4);
        assert_eq!(&RO.0, b"abcdefghABCDEFGH");

        for bad in [
            rx(Some(&RO.0), 0),
            rx(RO.0.get(1..5), 0),
            rx(RO.0.get(..4), 2),
        ] {
            let err = RxPin::try_new(bad).expect_err("invalid loan refused");
            assert_eq!(err.error(), INVALID);
            let before = returns.load(Ordering::Relaxed);
            let recovered = err.into_inner();
            assert_eq!(returns.load(Ordering::Relaxed), before);
            drop(recovered);
            assert_eq!(returns.load(Ordering::Relaxed), before.wrapping_add(1));
        }
        Ok(())
    }
}

#[cfg(kani)]
mod kani_checks {
    use super::*;

    const ALIGN: PowerOfTwoAlign = PowerOfTwoAlign::new(4).unwrap();
    const REGION: RegionDescriptor = RegionDescriptor::new(2, 8, 8, ALIGN)
        .with_identity(1, 3, 2, 0)
        .with_line(Some(ALIGN));

    #[repr(C, align(8))]
    struct KaniRo([u8; 16]);
    static KANI_RO: KaniRo = KaniRo([
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26,
        0x27,
    ]);

    struct KaniRx<'a> {
        token: u32,
        align: PowerOfTwoAlign,
        meta: &'static [u8],
        payload: Option<&'static [u8]>,
        region: Option<(&'a RegionDescriptor, u32)>,
    }

    #[allow(unsafe_code)]
    // SAFETY: Slices point into immutable `'static` `KANI_RO` backing; moving `KaniRx` preserves
    // address and provenance, and `Drop` touches no slot memory.
    unsafe impl RxBacking for KaniRx<'_> {
        fn payload_align(&self) -> PowerOfTwoAlign {
            self.align
        }
        fn metadata(&self) -> &[u8] {
            self.meta
        }
        fn payload(&self) -> Option<&[u8]> {
            self.payload
        }
        fn region_slot(&self) -> Option<(&RegionDescriptor, u32)> {
            self.region
        }
    }

    #[kani::proof]
    #[kani::unwind(14)]
    fn kani_rx_pin_validates_bounds_alignment_and_custody() {
        let Some(align1) = PowerOfTwoAlign::new(1) else {
            return;
        };
        let Some(align4) = PowerOfTwoAlign::new(4) else {
            return;
        };
        let Some(align8) = PowerOfTwoAlign::new(8) else {
            return;
        };
        let region_desc = REGION;
        let geom_sel: u8 = kani::any();
        kani::assume(geom_sel <= 3);
        let mut descriptor = region_desc;
        match geom_sel {
            0 => {}
            1 => descriptor.generation = 0,
            2 => descriptor.stride = 4,
            _ => descriptor.offset = 1,
        }

        let token: u32 = kani::any();
        let meta_len: usize = kani::any();
        let has_payload: bool = kani::any();
        let payload_off: usize = kani::any();
        let payload_len: usize = kani::any();
        let has_region: bool = kani::any();
        let slot: u32 = kani::any();
        let align_sel: u8 = kani::any();
        kani::assume(meta_len <= 4);
        kani::assume(payload_off <= 8 && payload_len <= 10);
        kani::assume(payload_off.wrapping_add(payload_len) <= 16);
        kani::assume(slot <= 2 && align_sel < 3);

        let req_align = match align_sel {
            0 => align1,
            1 => align4,
            _ => align8,
        };
        let meta = match KANI_RO.0.get(..meta_len) {
            Some(s) => s,
            None => return,
        };
        let payload = if has_payload {
            KANI_RO
                .0
                .get(payload_off..payload_off.wrapping_add(payload_len))
        } else {
            None
        };
        let region = if has_region {
            Some((&descriptor, slot))
        } else {
            None
        };

        let region_ok = !has_region || (geom_sel == 0 && slot < 2);
        let payload_ok = match payload {
            None => true,
            Some(bytes) => {
                let align_ok =
                    bytes.as_ptr().addr() & (req_align.bytes() as usize).wrapping_sub(1) == 0;
                let desc_ok = !has_region
                    || (bytes.len() <= 8
                        && bytes.as_ptr().addr() & (align4.bytes() as usize).wrapping_sub(1) == 0);
                align_ok && desc_ok
            }
        };
        let expected_ok = region_ok && payload_ok;

        let loan = KaniRx {
            token,
            align: req_align,
            meta,
            payload,
            region,
        };
        match RxPin::try_new(loan) {
            Ok(pin) => {
                assert!(expected_ok);
                assert_eq!(pin.payload_align(), req_align);
                assert_eq!(pin.metadata(), meta);
                assert_eq!(pin.payload(), payload);
                if let Some(p) = pin.payload() {
                    assert_eq!(
                        p.as_ptr().addr() & (req_align.bytes() as usize).wrapping_sub(1),
                        0
                    );
                }
                assert_eq!(pin.into_loan().token, token);
            }
            Err(refused) => {
                assert!(!expected_ok);
                assert_eq!(refused.error(), INVALID);
                assert_eq!(refused.into_inner().token, token);
            }
        }
    }
}
