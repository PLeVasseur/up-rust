// SPDX-License-Identifier: Apache-2.0
//! Audited slot-arena geometry descriptors, provenance-separated read-only and atomic mapped
//! arenas, and one-shot `.bss` statics.
#![deny(unsafe_op_in_unsafe_fn)]

use crate::custody::CustodyRefused;
use crate::platform::REFUSAL_FAILED_PRECONDITION;
use crate::platform::REFUSAL_INVALID_ARGUMENT as INVALID;
#[cfg(target_has_atomic = "32")]
use crate::sync::{AtomicU32, Ordering, SyncCell};
#[cfg(target_has_atomic = "8")]
use core::cell::UnsafeCell;
use core::fmt;
#[cfg(target_has_atomic = "32")]
use core::mem::MaybeUninit;
use core::num::NonZeroU32;
use core::ptr::NonNull;
#[cfg(target_has_atomic = "8")]
use core::sync::atomic::{AtomicU8, Ordering as AtomicOrdering};
use up_core::platform::PowerOfTwoAlign;
use up_core::RefusalCode;

fn aligned(ptr: *const u8, align: PowerOfTwoAlign) -> bool {
    ptr.addr() & (align.bytes() as usize).wrapping_sub(1) == 0
}

fn validate_arena_base(
    descriptor: &RegionDescriptor,
    base: *const u8,
    mapping_len: usize,
) -> Result<(), RefusalCode> {
    if !descriptor.is_geometry_valid() || mapping_len > isize::MAX as usize {
        return Err(INVALID);
    }
    if base.addr().checked_add(mapping_len).is_none() {
        return Err(INVALID);
    }
    let Some(total) = descriptor.stride.checked_mul(descriptor.slots as usize) else {
        return Err(INVALID);
    };
    if total > mapping_len || !aligned(base, descriptor.align) {
        return Err(INVALID);
    }
    if let Some(line) = descriptor.line() {
        if !aligned(base, line) {
            return Err(INVALID);
        }
    }
    Ok(())
}

fn checked_slot_offset(
    descriptor: &RegionDescriptor,
    range: MappedRange,
    slot: u32,
    within: usize,
    len: usize,
    required_align: PowerOfTwoAlign,
) -> Result<usize, RefusalCode> {
    if slot >= descriptor.slots || len > isize::MAX as usize {
        return Err(INVALID);
    }
    match within.checked_add(len) {
        Some(end) if end <= descriptor.slot_len => {}
        _ => return Err(INVALID),
    }
    let Some(slot_offset) = (slot as usize).checked_mul(descriptor.stride) else {
        return Err(INVALID);
    };
    let Some(start) = slot_offset.checked_add(within) else {
        return Err(INVALID);
    };
    match start.checked_add(len) {
        Some(end) if end <= range.len => {}
        _ => return Err(INVALID),
    }
    let expected = range.base.as_ptr().cast_const().wrapping_add(start);
    if !aligned(expected, required_align) {
        return Err(INVALID);
    }
    Ok(start)
}

/// Immutable physical slot-arena geometry attested at setup (`UPProtocol.Platform.Region`).
///
/// Stores the optional cache-line granule privately as `Option<NonZeroU32>` (`4 B`, zero enum
/// padding) while exposing [`Self::line`] and [`Self::with_line`] over [`PowerOfTwoAlign`].
///
/// ```
/// use up_binding_core::platform::RegionDescriptor;
/// use up_core::platform::PowerOfTwoAlign;
///
/// let align = PowerOfTwoAlign::new(32).expect("power of two");
/// let desc = RegionDescriptor::try_local_aligned(2, 40, align)?
///     .with_line(Some(align));
/// assert_eq!(desc.stride, 64);
/// assert!(desc.is_geometry_valid());
/// # Ok::<(), up_core::RefusalCode>(())
/// ```
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RegionDescriptor {
    /// Canonical backing identity (distinct IDs attest disjoint physical cache lines).
    pub backing: u64,
    /// Virtual mapping identity.
    pub mapping: u64,
    /// Nonzero installation/mapping generation.
    pub generation: u64,
    /// Absolute byte offset from a cache-line-aligned backing origin.
    pub offset: u64,
    /// Number of slots in this region (must be nonzero).
    pub slots: u32,
    /// Logical payload extent per slot in bytes.
    pub slot_len: usize,
    /// Byte stride between adjacent slots: `stride >= slot_len`, multiple of `align` and `line`.
    pub stride: usize,
    /// Required ABI alignment for every slot base.
    pub align: PowerOfTwoAlign,
    line: Option<NonZeroU32>,
}

impl RegionDescriptor {
    /// Build a descriptor with local identity defaults (`backing = 1, mapping = 1,
    /// generation = 1, offset = 0, line = None`). Chain [`Self::with_identity`] and
    /// [`Self::with_line`] to customize foreign or DMA arena metadata.
    pub const fn new(slots: u32, slot_len: usize, stride: usize, align: PowerOfTwoAlign) -> Self {
        Self {
            backing: 1,
            mapping: 1,
            generation: 1,
            offset: 0,
            slots,
            slot_len,
            stride,
            align,
            line: None,
        }
    }

    /// Build a local single-backing descriptor with checked `align`-rounded stride.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slots == 0`, rounding up `slot_len` overflows
    /// `usize`, or [`Self::validate_geometry`] refuses.
    pub const fn try_local_aligned(
        slots: u32,
        slot_len: usize,
        align: PowerOfTwoAlign,
    ) -> Result<Self, RefusalCode> {
        if slots == 0 {
            return Err(INVALID);
        }
        let min_stride = if slot_len == 0 {
            align.bytes() as usize
        } else {
            slot_len
        };
        let Some(stride) = align.round_up_usize(min_stride) else {
            return Err(INVALID);
        };
        let desc = Self::new(slots, slot_len, stride, align);
        match desc.validate_geometry() {
            Ok(()) => Ok(desc),
            Err(err) => Err(err),
        }
    }

    /// Build a local single-backing DMA descriptor with checked stride rounded to
    /// `max(payload_align, cache_line)` and attached physical cache-line granule `cache_line`.
    ///
    /// Prevents the silent geometry failure where [`Self::try_local_aligned`] followed by
    /// `.with_line(Some(cache_line))` leaves `stride` unaligned to `cache_line` when
    /// `cache_line > payload_align`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `slots == 0`, rounding up `slot_len` overflows
    /// `usize`, or [`Self::validate_geometry`] refuses.
    pub const fn try_dma_aligned(
        slots: u32,
        slot_len: usize,
        payload_align: PowerOfTwoAlign,
        cache_line: PowerOfTwoAlign,
    ) -> Result<Self, RefusalCode> {
        if slots == 0 {
            return Err(INVALID);
        }
        let effective = if cache_line.bytes() > payload_align.bytes() {
            cache_line
        } else {
            payload_align
        };
        let min_stride = if slot_len == 0 {
            effective.bytes() as usize
        } else {
            slot_len
        };
        let Some(stride) = effective.round_up_usize(min_stride) else {
            return Err(INVALID);
        };
        let desc = Self::new(slots, slot_len, stride, payload_align).with_line(Some(cache_line));
        match desc.validate_geometry() {
            Ok(()) => Ok(desc),
            Err(err) => Err(err),
        }
    }

    /// Return a copy of this descriptor with explicit backing identity, mapping, generation,
    /// and backing-relative byte offset.
    #[must_use = "returns descriptor with updated identity"]
    pub const fn with_identity(
        mut self,
        backing: u64,
        mapping: u64,
        generation: u64,
        offset: u64,
    ) -> Self {
        self.backing = backing;
        self.mapping = mapping;
        self.generation = generation;
        self.offset = offset;
        self
    }

    /// Return a copy of this descriptor with physical cache-line granule `line`.
    #[must_use = "returns descriptor with updated cache-line granule"]
    pub const fn with_line(mut self, line: Option<PowerOfTwoAlign>) -> Self {
        self.line = match line {
            Some(granule) => NonZeroU32::new(granule.bytes()),
            None => None,
        };
        self
    }

    /// Optional physical cache-line granule (`None` forbids noncoherent DMA).
    #[must_use]
    pub const fn line(&self) -> Option<PowerOfTwoAlign> {
        match self.line {
            Some(nz) => PowerOfTwoAlign::new(nz.get()),
            None => None,
        }
    }

    /// Pure geometry validation.
    ///
    /// Requires nonzero `generation`, `slots`, and `stride`, `stride >= slot_len`, `stride`
    /// aligned to `align` (and `line` if present), `offset` aligned to `line` if present,
    /// `slots * stride <= isize::MAX`, and `offset + slots * stride <= u64::MAX`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) when any geometry precondition is violated.
    pub const fn validate_geometry(&self) -> Result<(), RefusalCode> {
        if self.generation == 0
            || self.slots == 0
            || self.stride == 0
            || self.stride < self.slot_len
            || !self.align.sum_is_aligned_u64(self.stride as u64, 0)
        {
            return Err(INVALID);
        }
        if let Some(nz) = self.line {
            let Some(line) = PowerOfTwoAlign::new(nz.get()) else {
                return Err(INVALID);
            };
            if !line.sum_is_aligned_u64(self.offset, 0)
                || !line.sum_is_aligned_u64(self.stride as u64, 0)
            {
                return Err(INVALID);
            }
        }
        let Some(total) = self.stride.checked_mul(self.slots as usize) else {
            return Err(INVALID);
        };
        if total > isize::MAX as usize || self.offset.checked_add(total as u64).is_none() {
            return Err(INVALID);
        }
        Ok(())
    }

    /// Convenience boolean wrapper around [`Self::validate_geometry`].
    #[must_use]
    pub const fn is_geometry_valid(&self) -> bool {
        self.validate_geometry().is_ok()
    }

    /// Whether `self` and `other` occupy strictly disjoint physical `line`-byte cache lines
    /// (`UPProtocol.Platform.lineDisjoint`).
    ///
    /// Returns `false` if either descriptor fails [`Self::validate_geometry`]. Distinct
    /// canonical `backing` identities attest disjoint physical lines; same-backing extents must
    /// not share any rounded `line`-byte granule (checked via bit shifts with zero division).
    #[must_use]
    pub const fn is_line_disjoint(&self, other: &Self, line: PowerOfTwoAlign) -> bool {
        if !self.is_geometry_valid() || !other.is_geometry_valid() {
            return false;
        }
        if self.backing != other.backing {
            return true;
        }
        let Some(a_bytes) = (self.slots as u64).checked_mul(self.stride as u64) else {
            return false;
        };
        let Some(b_bytes) = (other.slots as u64).checked_mul(other.stride as u64) else {
            return false;
        };
        if a_bytes == 0 || b_bytes == 0 {
            return true;
        }
        let Some(a_end) = self.offset.checked_add(a_bytes) else {
            return false;
        };
        let Some(b_end) = other.offset.checked_add(b_bytes) else {
            return false;
        };
        let a_last = a_end.saturating_sub(1);
        let b_last = b_end.saturating_sub(1);
        let shift = line.bytes().trailing_zeros();
        a_last.wrapping_shr(shift) < other.offset.wrapping_shr(shift)
            || b_last.wrapping_shr(shift) < self.offset.wrapping_shr(shift)
    }
}

/// Hardware or OS memory protection granted on a mapped backing (`UPProtocol.Platform.Permission`).
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MappingAccess {
    /// Hardware-enforced read-only view (`PROT_READ` / MPU RO).
    ReadOnly = 1,
    /// Exclusive writable view (`PROT_READ | PROT_WRITE` / MPU RW).
    ReadWrite = 2,
}

/// Setup-attested, non-moving immutable or exclusive physical/shared-memory backing
/// (`UPProtocol.Platform.Region`) for [`MappedArena`].
///
/// Strictly separated from interior-mutable atomic shared memory (`SharedAtomicMemory` /
/// `AtomicMappedArena`): `base_ptr()` carries read-only (`Freeze`) provenance for immutable
/// `&[u8]` views and MUST NEVER be cast to `*const AtomicU8` (`!Freeze`).
///
/// # Safety
/// Implementers MUST uphold:
/// 1. `base_ptr()` carries valid read provenance for `[base, base + mapping_len())` of one live
///    allocation (`mapping_len() <= isize::MAX`) that never relocates or retags when `self`
///    moves, remaining valid until `self` drops.
/// 2. `descriptor().is_geometry_valid()` holds, `slots * stride <= mapping_len()`, and
///    `base_ptr()` satisfies `descriptor().align` and `descriptor().line()` (when `Some`).
/// 3. `base_mut_ptr()` returns `Some(ptr)` ONLY when `access() == MappingAccess::ReadWrite`
///    and exclusive write custody is held.
/// 4. `is_truncation_immune() == true` ONLY when backing extent cannot shrink under the
///    mapping (physical SRAM, QNX sealed handle, or Linux `memfd` verified with shrink/grow
///    seals and backing blocks).
/// 5. When `access() == MappingAccess::ReadOnly && is_truncation_immune()`, all bytes in
///    `[0..mapping_len())` are initialized and immutable with writers excluded for the lifetime
///    of any derived [`MappedArena`].
#[allow(unsafe_code)]
pub unsafe trait MappedMemory: Sized {
    /// Attested slot-arena geometry.
    fn descriptor(&self) -> &RegionDescriptor;

    /// Hardware or OS access mode granted for this mapping.
    fn access(&self) -> MappingAccess;

    /// Total mapped byte extent (`>= slots * stride`, `<= isize::MAX`).
    fn mapping_len(&self) -> usize;

    /// Stable base pointer carrying valid read provenance for `[0..mapping_len())`.
    fn base_ptr(&self) -> NonNull<u8>;

    /// Optional writable base pointer; MUST return `None` for [`MappingAccess::ReadOnly`].
    fn base_mut_ptr(&mut self) -> Option<NonNull<u8>> {
        None
    }

    /// True iff peer truncation or sparse-hole `SIGBUS` is structurally impossible.
    fn is_truncation_immune(&self) -> bool;
}

/// Setup-attested, non-moving interior-mutable shared-memory backing for [`AtomicMappedArena`]
/// (`AdmissionPath::SnapshotUntrustedWriter`).
///
/// Requires `!Freeze` (`UnsafeCell` / `[AtomicU8]` / OS `MAP_SHARED`) provenance rather than
/// `SharedReadOnly` `&[u8]` provenance so atomic byte loads never violate Stacked Borrows or
/// Tree Borrows.
///
/// # Safety
/// Implementers MUST uphold:
/// 1. `atomic_base_ptr()` carries valid interior-mutable (`!Freeze`, e.g. `UnsafeCell` /
///    `[AtomicU8]` / OS `MAP_SHARED`) read provenance for `[base, base + mapping_len())` of one
///    live allocation (`mapping_len() <= isize::MAX`) that never relocates or retags when `self`
///    moves, remaining valid until `self` drops. Never derive it from `&[u8]` or any `Freeze`
///    shared reference.
/// 2. `descriptor().is_geometry_valid()` holds, `slots * stride <= mapping_len()`, and
///    `atomic_base_ptr()` satisfies `descriptor().align` and `descriptor().line()` (when `Some`).
/// 3. `is_truncation_immune() == true` ONLY when backing extent cannot shrink under the mapping
///    and every byte in `[0..mapping_len())` is initialized for concurrent atomic byte reads.
#[cfg(target_has_atomic = "8")]
#[allow(unsafe_code)]
pub unsafe trait SharedAtomicMemory: Sized {
    /// Attested slot-arena geometry.
    fn descriptor(&self) -> &RegionDescriptor;

    /// Total mapped byte extent (`>= slots * stride`, `<= isize::MAX`).
    fn mapping_len(&self) -> usize;

    /// Stable base pointer carrying `!Freeze` interior-mutable provenance for `[0..mapping_len())`.
    fn atomic_base_ptr(&self) -> NonNull<UnsafeCell<u8>>;

    /// True iff peer truncation or sparse-hole `SIGBUS` is structurally impossible.
    fn is_truncation_immune(&self) -> bool;
}

/// Validated virtual address span derived strictly from an attested mapping backing.
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MappedRange {
    base: NonNull<u8>,
    len: usize,
}

impl MappedRange {
    /// Capture the validated `[base, base + len)` span of an immutable [`MappedMemory`] backing.
    pub fn from_mapped<M: MappedMemory>(backing: &M) -> Self {
        Self {
            base: backing.base_ptr(),
            len: backing.mapping_len(),
        }
    }

    /// Capture the validated `[base, base + len)` span of a [`SharedAtomicMemory`] backing.
    #[cfg(target_has_atomic = "8")]
    pub fn from_shared_atomic<M: SharedAtomicMemory>(backing: &M) -> Self {
        Self {
            base: backing.atomic_base_ptr().cast::<u8>(),
            len: backing.mapping_len(),
        }
    }

    /// Base pointer of the attested span.
    #[must_use]
    pub const fn base(self) -> NonNull<u8> {
        self.base
    }

    /// Byte length of the attested span.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len
    }

    /// True iff `len == 0`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// Owns a read-only immutable mapped slot arena alongside its attested geometry and base pointer,
/// verifying bounded, aligned `&[u8]` slices without `'static` leaks.
///
/// * `Send` when `O: Send`, `Sync` when `O: Send + Sync` (usable inside `Arc`).
/// * [`Self::verify_slice`] validates foreign `(ptr, len)` pairs against `base + slot * stride + within`
///   and returns `&[u8]` derived strictly from the attested mapping's provenance (use ONLY when
///   concurrent writes to that specific slot are excluded, e.g., `WriterTrust::TrustedSealed`).
/// * For live untrusted concurrent writers (`AdmissionPath::SnapshotUntrustedWriter`), use
///   `AtomicMappedArena` over `SharedAtomicMemory` instead so `!Freeze` atomic provenance is
///   enforced by the type system.
#[must_use]
pub struct MappedArena<O> {
    descriptor: RegionDescriptor,
    base: NonNull<u8>,
    mapping_len: usize,
    owner: O,
}

#[allow(unsafe_code)]
// SAFETY: The attested read-only mapping `[base, base + mapping_len)` stays stable and immutable
// for the lifetime of `owner`; moving `MappedArena<O>` across threads requires only `O: Send`.
unsafe impl<O: Send> Send for MappedArena<O> {}
#[allow(unsafe_code)]
// SAFETY: Shared methods perform only read-only bounds checks and derive immutable slices from
// the attested mapping without mutating `owner`.
unsafe impl<O: Send + Sync> Sync for MappedArena<O> {}

impl<O> MappedArena<O> {
    /// Pair mapping owner `owner` with an attested read-only immutable arena over
    /// `[base, base + mapping_len)`.
    ///
    /// Validates descriptor geometry, extent fit, `descriptor.align`, and `descriptor.line()`
    /// (when present) before storing `base`.
    ///
    /// # Safety
    /// Whenever geometry, extent, and alignment pre-checks pass, caller MUST keep a live
    /// read-only immutable mapping `[base, base + mapping_len)` of one allocated object
    /// (`mapping_len <= isize::MAX`), aligned to `descriptor.align` and `descriptor.line()`, with
    /// `slots * stride <= mapping_len` and initialized backing pages until `owner` drops.
    /// * For [`Self::verify_slice`], all CPU/DMA writers to a verified slot MUST be excluded for
    ///   the duration of each returned `&[u8]` borrow.
    /// * `owner` MUST NOT relocate or retag `base`'s read provenance when `MappedArena<O>` moves
    ///   (use an OS/FFI mapping guard or `Arc<T>`, never a `noalias` unique pointer like `Box<T>`).
    ///   Never reconstruct `base` from a bus integer.
    ///
    /// # Errors
    /// Returns [`CustodyRefused`] carrying `owner` intact on invalid descriptor geometry,
    /// oversized or wrapping extent, insufficient `mapping_len`, or `base` misalignment against
    /// `descriptor.align` or `descriptor.line()`.
    #[allow(unsafe_code)]
    pub unsafe fn new_attested(
        owner: O,
        descriptor: RegionDescriptor,
        base: NonNull<u8>,
        mapping_len: usize,
    ) -> Result<Self, CustodyRefused<RefusalCode, O>> {
        if let Err(code) = validate_arena_base(&descriptor, base.as_ptr(), mapping_len) {
            return Err(CustodyRefused::from_refusal(code, owner));
        }
        Ok(Self {
            descriptor,
            base,
            mapping_len,
            owner,
        })
    }

    /// Safe zero-`unsafe` admission constructor enforcing `ReadOnly && is_truncation_immune()`.
    ///
    /// Refuses writable (`MappingAccess::ReadWrite`) or non-truncation-immune backings with
    /// `FailedPrecondition`, returning `backing` intact inside [`CustodyRefused`].
    ///
    /// # Errors
    /// Returns [`CustodyRefused`] carrying `backing` intact (`FailedPrecondition` if not
    /// `ReadOnly` or not truncation-immune; `InvalidArgument` on geometry/alignment failure).
    #[allow(unsafe_code)]
    pub fn from_mapped_memory(backing: O) -> Result<Self, CustodyRefused<RefusalCode, O>>
    where
        O: MappedMemory,
    {
        if backing.access() != MappingAccess::ReadOnly || !backing.is_truncation_immune() {
            return Err(CustodyRefused::from_refusal(
                REFUSAL_FAILED_PRECONDITION,
                backing,
            ));
        }
        let descriptor = *backing.descriptor();
        let base = backing.base_ptr();
        let mapping_len = backing.mapping_len();
        // SAFETY: `O: MappedMemory` attests non-moving immutable read provenance, initialization,
        // and writer exclusion for `ReadOnly && is_truncation_immune()` mappings; `new_attested`
        // re-validates descriptor geometry, extent bounds, `align`, and `line`.
        unsafe { Self::new_attested(backing, descriptor, base, mapping_len) }
    }

    /// Attested arena geometry descriptor.
    #[must_use = "use the attested mapping geometry"]
    pub const fn descriptor(&self) -> &RegionDescriptor {
        &self.descriptor
    }

    /// Attested byte length of the read-only mapping.
    #[must_use]
    pub const fn mapping_len(&self) -> usize {
        self.mapping_len
    }

    /// Validated virtual address span of this arena.
    pub const fn mapped_range(&self) -> MappedRange {
        MappedRange {
            base: self.base,
            len: self.mapping_len,
        }
    }

    /// Validate a foreign read-only `(ptr, len)` pair against `(slot, within, required_align)`
    /// and return a checked immutable slice derived strictly from this arena's provenance.
    ///
    /// Accepts `(null, 0)` (returning an empty aligned slice at `expected` with arena provenance)
    /// while rejecting `null` when `len > 0` or `within` is misaligned, `len > isize::MAX`,
    /// `slot >= slots`, `within + len > slot_len`, address mismatch against
    /// `base + slot * stride + within`, or alignment failure against `required_align`.
    ///
    /// # Safety
    /// Whenever bounds, alignment, and pointer checks succeed for a nonempty span, the caller
    /// must attest that `ptr` refers to the exact mapped allocation owned by `self` at
    /// `slot * stride + within`, and that all `len` bytes are initialized with no concurrent
    /// writes for the returned borrow.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) on any null-nonzero, bounds, overflow, alignment,
    /// or address mismatch.
    #[allow(unsafe_code)]
    pub unsafe fn verify_slice(
        &self,
        ptr: *const u8,
        len: usize,
        slot: u32,
        within: usize,
        required_align: PowerOfTwoAlign,
    ) -> Result<&[u8], RefusalCode> {
        let start = checked_slot_offset(
            &self.descriptor,
            self.mapped_range(),
            slot,
            within,
            len,
            required_align,
        )?;
        let expected = self.base.as_ptr().cast_const().wrapping_add(start);
        if ptr.is_null() {
            if len != 0 {
                return Err(INVALID);
            }
        } else if ptr != expected {
            return Err(INVALID);
        }
        // SAFETY: `expected` is non-null, aligned for `u8` (align 1) and `required_align`,
        // retains original read provenance from `self.base` via `wrapping_add` within one live
        // allocation, `start + len <= self.mapping_len <= isize::MAX`, and the attested mapping
        // guarantees all `len` bytes are initialized and immutable for the returned borrow.
        Ok(unsafe { core::slice::from_raw_parts(expected, len) })
    }

    /// Release the arena grant and recover the underlying mapping owner `O`.
    #[must_use]
    pub fn into_owner(self) -> O {
        self.owner
    }
}

impl<O> fmt::Debug for MappedArena<O> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MappedArena")
            .field("descriptor", &self.descriptor)
            .field("mapping_len", &self.mapping_len)
            .finish_non_exhaustive()
    }
}

/// Owns an interior-mutable (`!Freeze`) mapped shared-memory slot arena alongside its attested
/// geometry and `UnsafeCell` base pointer for racing atomic byte snapshots
/// (`AdmissionPath::SnapshotUntrustedWriter`).
///
/// Never materializes `&[u8]` over concurrently mutating memory and never accepts `SharedReadOnly`
/// `&[u8]` provenance, ensuring Stacked Borrows and Tree Borrows soundness under Miri.
#[cfg(target_has_atomic = "8")]
#[must_use]
pub struct AtomicMappedArena<O> {
    descriptor: RegionDescriptor,
    base: NonNull<UnsafeCell<u8>>,
    mapping_len: usize,
    owner: O,
}

#[cfg(target_has_atomic = "8")]
#[allow(unsafe_code)]
// SAFETY: The attested shared-memory mapping `[base, base + mapping_len)` stays stable for the
// lifetime of `owner`; moving `AtomicMappedArena<O>` across threads requires only `O: Send`.
unsafe impl<O: Send> Send for AtomicMappedArena<O> {}

#[cfg(target_has_atomic = "8")]
#[allow(unsafe_code)]
// SAFETY: Shared methods perform only bounds checks and atomic byte loads through interior-mutable
// `!Freeze` provenance without mutating `owner`.
unsafe impl<O: Send + Sync> Sync for AtomicMappedArena<O> {}

#[cfg(target_has_atomic = "8")]
impl<O> AtomicMappedArena<O> {
    /// Pair mapping owner `owner` with an attested interior-mutable atomic arena over
    /// `[base, base + mapping_len)`.
    ///
    /// Validates descriptor geometry, extent fit, `descriptor.align`, and `descriptor.line()`
    /// (when present) before storing `base`.
    ///
    /// # Safety
    /// Whenever geometry, extent, and alignment pre-checks pass, caller MUST keep a live mapping
    /// `[base, base + mapping_len)` of one allocated object (`mapping_len <= isize::MAX`),
    /// aligned to `descriptor.align` and `descriptor.line()`, with `slots * stride <= mapping_len`,
    /// initialized backing pages, and valid `!Freeze` (`UnsafeCell` / `[AtomicU8]` / OS
    /// `MAP_SHARED`) provenance until `owner` drops.
    /// * Never pass a pointer derived from `&[u8]` or any `Freeze` shared reference.
    /// * `owner` MUST NOT relocate or retag `base`'s provenance when `AtomicMappedArena<O>` moves
    ///   (use an OS/FFI mapping guard or `Arc<T>`, never a `noalias` unique pointer like `Box<T>`).
    ///
    /// # Errors
    /// Returns [`CustodyRefused`] carrying `owner` intact on invalid descriptor geometry,
    /// oversized or wrapping extent, insufficient `mapping_len`, or `base` misalignment against
    /// `descriptor.align` or `descriptor.line()`.
    #[allow(unsafe_code)]
    pub unsafe fn new_attested(
        owner: O,
        descriptor: RegionDescriptor,
        base: NonNull<UnsafeCell<u8>>,
        mapping_len: usize,
    ) -> Result<Self, CustodyRefused<RefusalCode, O>> {
        if let Err(code) = validate_arena_base(&descriptor, base.as_ptr().cast::<u8>(), mapping_len)
        {
            return Err(CustodyRefused::from_refusal(code, owner));
        }
        Ok(Self {
            descriptor,
            base,
            mapping_len,
            owner,
        })
    }

    /// Safe zero-`unsafe` admission constructor enforcing `backing.is_truncation_immune()`.
    ///
    /// # Errors
    /// Returns [`CustodyRefused`] carrying `backing` intact (`FailedPrecondition` if not
    /// truncation-immune; `InvalidArgument` on geometry or alignment failure).
    #[allow(unsafe_code)]
    pub fn from_shared_atomic(backing: O) -> Result<Self, CustodyRefused<RefusalCode, O>>
    where
        O: SharedAtomicMemory,
    {
        if !backing.is_truncation_immune() {
            return Err(CustodyRefused::from_refusal(
                REFUSAL_FAILED_PRECONDITION,
                backing,
            ));
        }
        let descriptor = *backing.descriptor();
        let base = backing.atomic_base_ptr();
        let mapping_len = backing.mapping_len();
        // SAFETY: `O: SharedAtomicMemory` attests non-moving `!Freeze` interior-mutable
        // provenance and initialized truncation-immune pages; `new_attested` re-validates
        // descriptor geometry, extent bounds, `align`, and `line`.
        unsafe { Self::new_attested(backing, descriptor, base, mapping_len) }
    }

    /// Attested arena geometry descriptor.
    #[must_use = "use the attested mapping geometry"]
    pub const fn descriptor(&self) -> &RegionDescriptor {
        &self.descriptor
    }

    /// Attested byte length of the shared atomic mapping.
    #[must_use]
    pub const fn mapping_len(&self) -> usize {
        self.mapping_len
    }

    /// Validated virtual address span of this arena.
    pub const fn mapped_range(&self) -> MappedRange {
        MappedRange {
            base: self.base.cast::<u8>(),
            len: self.mapping_len,
        }
    }

    /// Validate `(slot, within, len, required_align)` against this arena's attested geometry and
    /// return an aligned `*const AtomicU8` pointer preserving `!Freeze` interior-mutable
    /// provenance for `len` contiguous atomic bytes.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) when `slot >= slots`, `len > isize::MAX`,
    /// `within + len > slot_len`, `slot * stride + within + len > mapping_len`, or the computed
    /// address is not aligned to `required_align`.
    pub fn slot_atomic_ptr(
        &self,
        slot: u32,
        within: usize,
        len: usize,
        required_align: PowerOfTwoAlign,
    ) -> Result<*const AtomicU8, RefusalCode> {
        let start = checked_slot_offset(
            &self.descriptor,
            self.mapped_range(),
            slot,
            within,
            len,
            required_align,
        )?;
        Ok(self.base.as_ptr().wrapping_add(start).cast::<AtomicU8>())
    }

    /// Copy `dst.len()` bytes from `(slot, within)` into private scratch `dst` using relaxed
    /// `AtomicU8::load` without ever materializing an `&[u8]` slice over live shared memory.
    ///
    /// Callers using this for untrusted peers MUST verify framing/generation coherence (e.g. via
    /// seqlock or integrity tag) on the copied private buffer before parsing.
    ///
    /// # Errors
    /// As for [`Self::slot_atomic_ptr`].
    #[allow(unsafe_code)]
    pub fn copy_slot_atomic(
        &self,
        slot: u32,
        within: usize,
        dst: &mut [u8],
        required_align: PowerOfTwoAlign,
    ) -> Result<(), RefusalCode> {
        let ptr = self.slot_atomic_ptr(slot, within, dst.len(), required_align)?;
        for (i, byte) in dst.iter_mut().enumerate() {
            // SAFETY: `slot_atomic_ptr` proved `i < dst.len()` stays within the live attested
            // `!Freeze` allocation starting at `ptr`.
            let cell = unsafe { ptr.add(i) };
            // SAFETY: `cell` points to one live initialized byte with interior-mutable `!Freeze`
            // provenance and alignment 1 matching `AtomicU8`.
            *byte = unsafe { &*cell }.load(AtomicOrdering::Relaxed);
        }
        Ok(())
    }

    /// Release the arena grant and recover the underlying mapping owner `O`.
    #[must_use]
    pub fn into_owner(self) -> O {
        self.owner
    }
}

#[cfg(target_has_atomic = "8")]
impl<O> fmt::Debug for AtomicMappedArena<O> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AtomicMappedArena")
            .field("descriptor", &self.descriptor)
            .field("mapping_len", &self.mapping_len)
            .finish_non_exhaustive()
    }
}

/// Irreversible one-shot static storage for all-zero `const`-initializable backing pools (such as
/// `SpscSlotPool` or `SeqLockCopy`), placed cleanly in `.bss` (`0 B .data`).
///
/// Fails closed on any second take.
#[cfg(target_has_atomic = "32")]
#[must_use]
pub struct StaticOnce<T> {
    claimed: AtomicU32,
    value: SyncCell<T>,
}

#[cfg(target_has_atomic = "32")]
#[allow(unsafe_code)]
// SAFETY: At most one caller wins the 0 -> 1 atomic CAS and receives `&'static mut T`; transferring
// ownership across threads requires only `T: Send`.
unsafe impl<T: Send> Sync for StaticOnce<T> {}

#[cfg(target_has_atomic = "32")]
impl<T> StaticOnce<T> {
    maybe_const! {
        /// Construct unclaimed static storage containing `value` (all-zero values reside in `.bss`).
        pub fn new(value: T) -> Self {
            Self {
                claimed: AtomicU32::new(0),
                value: SyncCell::new(value),
            }
        }
    }

    fn claim_once(&self) -> Result<(), RefusalCode> {
        if self
            .claimed
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(REFUSAL_FAILED_PRECONDITION);
        }
        Ok(())
    }

    /// Permanently claim exclusive `&'static mut T` at most once.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if already claimed).
    #[allow(unsafe_code)]
    #[allow(
        clippy::mut_from_ref,
        reason = "irreversible atomic 0 -> 1 CAS yields exclusive &'static mut T at most once"
    )]
    pub fn try_take(&'static self) -> Result<&'static mut T, RefusalCode> {
        self.claim_once()?;
        self.value.with_mut(|ptr| {
            // SAFETY: Unique one-shot claim won the 0 -> 1 CAS; no other reference to `self.value`
            // can ever be created.
            Ok(unsafe { &mut *ptr })
        })
    }
}

#[cfg(target_has_atomic = "32")]
impl<T> StaticOnce<MaybeUninit<T>> {
    maybe_const! {
        /// Construct unclaimed, uninitialized static storage guaranteed to reside in `.bss`
        /// (`0 B .data`, `0 B` boot stack) even for non-`const` or non-zero-niche types `T`.
        ///
        /// Initialize once via [`Self::try_init`], [`Self::try_init_with`], or claim the raw
        /// `&'static mut MaybeUninit<T>` directly via [`StaticOnce::try_take`] for field-by-field
        /// in-place initialization.
        pub fn uninit() -> Self {
            Self::new(MaybeUninit::uninit())
        }
    }

    /// Permanently claim and initialize static storage with `value` at most once.
    ///
    /// # Errors
    /// [`CustodyRefused`] carrying back `value` (`FailedPrecondition` if already claimed).
    #[inline]
    pub fn try_init(
        &'static self,
        value: T,
    ) -> Result<&'static mut T, CustodyRefused<RefusalCode, T>> {
        match self.try_take() {
            Ok(slot) => Ok(slot.write(value)),
            Err(code) => Err(CustodyRefused::from_refusal(code, value)),
        }
    }

    /// Permanently claim and initialize static storage via `init` at most once.
    ///
    /// `init` is invoked only if this caller wins the one-shot atomic claim, placing the result
    /// directly into the `.bss` slot (`0 B .data`). If `init` unwinds on a hosted target, the
    /// slot remains permanently claimed so no later caller can observe uninitialized memory.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if already claimed).
    #[inline]
    pub fn try_init_with<F>(&'static self, init: F) -> Result<&'static mut T, RefusalCode>
    where
        F: FnOnce() -> T,
    {
        let slot = self.try_take()?;
        Ok(slot.write(init()))
    }
}

#[cfg(target_has_atomic = "32")]
impl<T> fmt::Debug for StaticOnce<T> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticOnce").finish_non_exhaustive()
    }
}

#[cfg(any(test, kani))]
mod checks {
    use super::*;

    const ALIGN: PowerOfTwoAlign = PowerOfTwoAlign::new(4).unwrap();
    const REGION: RegionDescriptor = RegionDescriptor::new(2, 8, 8, ALIGN)
        .with_identity(1, 3, 2, 0)
        .with_line(Some(ALIGN));

    #[repr(C, align(8))]
    struct ReadOnly([u8; 16]);
    static RO: ReadOnly = ReadOnly(*b"abcdefghABCDEFGH");

    #[allow(unsafe_code)]
    fn arena(
        desc: RegionDescriptor,
        offset: usize,
        len: usize,
    ) -> Result<MappedArena<()>, RefusalCode> {
        let backing = RO.0.get(offset..).ok_or(INVALID)?;
        let base = NonNull::from(backing).cast::<u8>();
        if len > backing.len() && len <= isize::MAX as usize && aligned(base.as_ptr(), desc.align) {
            return Err(INVALID);
        }
        // SAFETY: Only validated extents inside immutable aligned static `RO` may succeed.
        unsafe { MappedArena::new_attested((), desc, base, len) }.map_err(CustodyRefused::abandon)
    }

    #[allow(unsafe_code)]
    fn slice(
        mapped: &MappedArena<()>,
        offset: Option<usize>,
        len: usize,
        slot: u32,
        within: usize,
        required_align: PowerOfTwoAlign,
    ) -> Result<&[u8], RefusalCode> {
        let ptr = match offset {
            Some(n) if n <= mapped.mapping_len() => {
                mapped.base.as_ptr().cast_const().wrapping_add(n)
            }
            Some(_) => return Err(INVALID),
            None => core::ptr::null(),
        };
        // SAFETY: Every non-null candidate derives from the attested base; successful spans lie
        // inside the initialized immutable mapping.
        unsafe { mapped.verify_slice(ptr, len, slot, within, required_align) }
    }

    #[test]
    #[allow(unsafe_code)]
    fn mapped_arena_rejects_bad_geometry_line_misalignment_and_verifies_slices(
    ) -> Result<(), RefusalCode> {
        let other = [1u8; 16];
        let align1 = PowerOfTwoAlign::new(1).ok_or(INVALID)?;
        let align8 = PowerOfTwoAlign::new(8).ok_or(INVALID)?;
        let align64 = PowerOfTwoAlign::new(64).ok_or(INVALID)?;
        let mutate = |f: fn(&mut RegionDescriptor)| {
            let mut d = REGION;
            f(&mut d);
            d
        };
        for d in [
            mutate(|d| d.generation = 0),
            mutate(|d| d.slots = 0),
            mutate(|d| d.stride = 4),
            mutate(|d| d.stride = 10),
            mutate(|d| d.offset = 1),
            mutate(|d| d.offset = u64::MAX - 3),
            mutate(|d| d.stride = usize::MAX - 3),
            mutate(|d| {
                d.stride = (isize::MAX as usize).wrapping_add(1);
                d.slots = 1;
            }),
            mutate(|d| d.stride = 12).with_line(Some(align8)),
        ] {
            assert!(!d.is_geometry_valid());
            assert!(arena(d, 0, 16).is_err());
        }
        assert!(arena(REGION, 0, 15).is_err());
        assert!(arena(REGION, 0, usize::MAX).is_err());
        assert!(arena(REGION, 1, 16).is_err());

        // Base aligned to `descriptor.align` (8) but NOT `descriptor.line()` (64) must fail.
        #[repr(C, align(64))]
        struct WideRo([u8; 192]);
        let wide = WideRo([0x22; 192]);
        let dma_desc = RegionDescriptor::try_dma_aligned(2, 32, align8, align64)?;
        let misaligned_line = NonNull::from(&wide.0[8]).cast::<u8>();
        let misaligned_res =
            // SAFETY: Alignment pre-check rejects base misaligned to `line()` before storing.
            unsafe { MappedArena::new_attested((), dma_desc, misaligned_line, 128) };
        assert_eq!(
            misaligned_res.err().map(CustodyRefused::abandon),
            Some(INVALID)
        );
        let aligned_line = NonNull::from(&wide.0[0]).cast::<u8>();
        // SAFETY: `wide.0` is 64-byte aligned immutable live storage of 192 bytes.
        let dma_ok = unsafe { MappedArena::new_attested((), dma_desc, aligned_line, 128) }
            .map_err(CustodyRefused::abandon)?;
        assert_eq!(dma_ok.descriptor().line(), Some(align64));

        let m = arena(REGION, 0, 16)?;
        assert_eq!(m.descriptor(), &REGION);
        assert_eq!(m.descriptor().line(), Some(ALIGN));
        let null_empty = slice(&m, None, 0, 1, 8, ALIGN)?;
        assert_eq!(null_empty, b"");
        assert_eq!(null_empty.as_ptr().addr() % 4, 0);
        assert_eq!(slice(&m, Some(12), 4, 1, 4, ALIGN)?, b"EFGH");
        assert_eq!(slice(&m, Some(1), 3, 0, 1, align1)?, b"bcd");
        assert_eq!(slice(&m, Some(1), 3, 0, 1, ALIGN), Err(INVALID));
        for (offset, n, slot, within) in [
            (None, 1, 0, 0),
            (None, 0, 0, 1),
            (None, 0, 1, 3),
            (None, 0, 2, 0),
            (None, 0, 0, 9),
            (Some(0), 1, 1, 0),
            (Some(0), 9, 0, 0),
            (Some(0), 1, 0, usize::MAX),
            (Some(1), 1, 0, 1),
            (Some(0), usize::MAX, 0, 0),
            (Some(17), 0, 1, 8),
        ] {
            assert_eq!(slice(&m, offset, n, slot, within, ALIGN), Err(INVALID));
        }
        // SAFETY: `other` and `RO` are disjoint live allocations; verification rejects before slicing.
        let mismatch = unsafe { m.verify_slice(other.as_ptr(), 4, 0, 0, ALIGN) };
        assert_eq!(mismatch, Err(INVALID));

        let backing = std::sync::Arc::new(ReadOnly(*b"0123456789ABCDEF"));
        let base = NonNull::from(&backing.0).cast::<u8>();
        // SAFETY: `Arc` keeps immutable 16-byte `ReadOnly` at a stable address with shared read provenance.
        let owned = unsafe { MappedArena::new_attested(backing, REGION, base, 16) }
            .map_err(CustodyRefused::abandon)?;
        let moved = owned;
        std::thread::scope(|s| {
            let arena_ref = &moved;
            s.spawn(move || {
                let p = arena_ref.base.as_ptr().cast_const().wrapping_add(8);
                // SAFETY: `p` derives from `arena_ref.base` inside the live `Arc`-owned mapping.
                let view = unsafe { arena_ref.verify_slice(p, 4, 1, 0, ALIGN) };
                assert_eq!(view, Ok(&b"89AB"[..]));
            });
        });
        let owner = moved.into_owner();
        assert_eq!(&owner.0, b"0123456789ABCDEF");
        Ok(())
    }

    #[cfg(test)]
    #[test]
    #[allow(unsafe_code)]
    fn mapped_arena_from_mapped_memory_enforces_ro_and_truncation_immunity() {
        struct MockBacking {
            desc: RegionDescriptor,
            access: MappingAccess,
            truncation_immune: bool,
        }
        // SAFETY: `RO` is a static immutable aligned 16-byte array valid for the entire program.
        unsafe impl MappedMemory for MockBacking {
            fn descriptor(&self) -> &RegionDescriptor {
                &self.desc
            }
            fn access(&self) -> MappingAccess {
                self.access
            }
            fn mapping_len(&self) -> usize {
                RO.0.len()
            }
            fn base_ptr(&self) -> NonNull<u8> {
                NonNull::from(&RO.0).cast::<u8>()
            }
            fn is_truncation_immune(&self) -> bool {
                self.truncation_immune
            }
        }

        let ro_backing = MockBacking {
            desc: REGION,
            access: MappingAccess::ReadOnly,
            truncation_immune: true,
        };
        let pre_range = MappedRange::from_mapped(&ro_backing);
        assert_eq!(pre_range.len(), 16);
        assert!(!pre_range.is_empty());

        let arena = MappedArena::from_mapped_memory(ro_backing).expect("RO + sealed admitted");
        let range = arena.mapped_range();
        assert_eq!(range, pre_range);
        let ptr = range.base().as_ptr().cast_const().wrapping_add(8);
        // SAFETY: `ptr` derives from static immutable `RO` at slot 1 offset 0.
        let view = unsafe { arena.verify_slice(ptr, 8, 1, 0, ALIGN) };
        assert_eq!(view, Ok(&b"ABCDEFGH"[..]));
        let _recovered = arena.into_owner();

        let rw_err = MappedArena::from_mapped_memory(MockBacking {
            desc: REGION,
            access: MappingAccess::ReadWrite,
            truncation_immune: true,
        });
        assert_eq!(
            rw_err.err().map(CustodyRefused::abandon),
            Some(REFUSAL_FAILED_PRECONDITION)
        );

        let trunc_err = MappedArena::from_mapped_memory(MockBacking {
            desc: REGION,
            access: MappingAccess::ReadOnly,
            truncation_immune: false,
        });
        assert_eq!(
            trunc_err.err().map(CustodyRefused::abandon),
            Some(REFUSAL_FAILED_PRECONDITION)
        );
    }

    #[cfg(all(test, target_has_atomic = "8"))]
    #[test]
    #[allow(unsafe_code)]
    fn atomic_mapped_arena_sound_provenance_line_alignment_and_racing_reads(
    ) -> Result<(), RefusalCode> {
        #[repr(C, align(64))]
        struct AtomicArena([AtomicU8; 192]);

        struct SharedAtomicBacking {
            desc: RegionDescriptor,
            shared: std::sync::Arc<AtomicArena>,
            base_offset: usize,
            len: usize,
            truncation_immune: bool,
        }

        // SAFETY: `shared` is an `Arc<AtomicArena>` containing `[AtomicU8; 192]` (`!Freeze`
        // interior-mutable provenance) at a stable non-moving address.
        unsafe impl SharedAtomicMemory for SharedAtomicBacking {
            fn descriptor(&self) -> &RegionDescriptor {
                &self.desc
            }
            fn mapping_len(&self) -> usize {
                self.len
            }
            fn atomic_base_ptr(&self) -> NonNull<UnsafeCell<u8>> {
                let ptr = self
                    .shared
                    .0
                    .as_ptr()
                    .wrapping_add(self.base_offset)
                    .cast::<UnsafeCell<u8>>()
                    .cast_mut();
                NonNull::new(ptr).expect("non-null Arc slice")
            }
            fn is_truncation_immune(&self) -> bool {
                self.truncation_immune
            }
        }

        let shared = std::sync::Arc::new(AtomicArena(core::array::from_fn(|i| {
            AtomicU8::new(u8::try_from(i & 0xFF).unwrap_or(0))
        })));
        let align64 = PowerOfTwoAlign::new(64).ok_or(INVALID)?;
        let align8 = PowerOfTwoAlign::new(8).ok_or(INVALID)?;
        let dma_desc = RegionDescriptor::try_dma_aligned(2, 64, align8, align64)?;

        // Rejects non-truncation-immune backing.
        let unsealed = AtomicMappedArena::from_shared_atomic(SharedAtomicBacking {
            desc: dma_desc,
            shared: std::sync::Arc::clone(&shared),
            base_offset: 0,
            len: 128,
            truncation_immune: false,
        });
        assert_eq!(
            unsealed.err().map(CustodyRefused::abandon),
            Some(REFUSAL_FAILED_PRECONDITION)
        );

        // Rejects base aligned to `align` (8) but not `line()` (64).
        let bad_line = AtomicMappedArena::from_shared_atomic(SharedAtomicBacking {
            desc: dma_desc,
            shared: std::sync::Arc::clone(&shared),
            base_offset: 8,
            len: 128,
            truncation_immune: true,
        });
        assert_eq!(bad_line.err().map(CustodyRefused::abandon), Some(INVALID));

        let backing = SharedAtomicBacking {
            desc: dma_desc,
            shared: std::sync::Arc::clone(&shared),
            base_offset: 0,
            len: 128,
            truncation_immune: true,
        };
        let pre_range = MappedRange::from_shared_atomic(&backing);
        let arena =
            AtomicMappedArena::from_shared_atomic(backing).map_err(CustodyRefused::abandon)?;
        assert_eq!(arena.mapped_range(), pre_range);
        assert_eq!(arena.mapping_len(), 128);
        assert_eq!(arena.descriptor(), &dma_desc);

        assert_eq!(arena.slot_atomic_ptr(2, 0, 8, align8), Err(INVALID));
        assert_eq!(arena.slot_atomic_ptr(0, 60, 8, align8), Err(INVALID));
        assert_eq!(arena.slot_atomic_ptr(0, 4, 8, align8), Err(INVALID));
        assert_eq!(
            arena.slot_atomic_ptr(0, usize::MAX, 1, align8),
            Err(INVALID)
        );
        assert_eq!(
            arena.slot_atomic_ptr(0, 0, (isize::MAX as usize).wrapping_add(1), align8),
            Err(INVALID)
        );
        assert!(arena.slot_atomic_ptr(1, 64, 0, align64).is_ok());

        let mut slot0_copy = [0xEEu8; 64];
        let mut slot1_copy = [0xEEu8; 24];
        std::thread::scope(|s| {
            let writer = std::sync::Arc::clone(&shared);
            s.spawn(move || {
                for cell in &writer.0[..16] {
                    cell.store(0xA5, AtomicOrdering::Relaxed);
                }
            });
            arena.copy_slot_atomic(0, 0, &mut slot0_copy, align64)?;
            arena.copy_slot_atomic(1, 8, &mut slot1_copy, align8)?;
            Ok::<(), RefusalCode>(())
        })?;

        for (i, &b) in slot0_copy[16..].iter().enumerate() {
            assert_eq!(b, u8::try_from(16usize.wrapping_add(i) & 0xFF).unwrap_or(0));
        }
        for (i, &b) in slot1_copy.iter().enumerate() {
            assert_eq!(b, u8::try_from(72usize.wrapping_add(i) & 0xFF).unwrap_or(0));
        }
        let _owner = arena.into_owner();

        // Also verify `UnsafeCell<[u8; 128]>` backing directly under Miri SB + TB.
        #[repr(C, align(64))]
        struct CellArena(UnsafeCell<[u8; 128]>);
        // SAFETY: Test synchronizes all accesses via `AtomicU8` operations only.
        unsafe impl Sync for CellArena {}
        let cell_shared =
            std::sync::Arc::new(CellArena(UnsafeCell::new(core::array::from_fn(|i| {
                u8::try_from(i & 0xFF).unwrap_or(0)
            }))));
        let cell_base =
            NonNull::new(cell_shared.0.get().cast::<UnsafeCell<u8>>()).ok_or(INVALID)?;
        // SAFETY: `Arc<CellArena>` holds 128 64-byte-aligned initialized bytes inside `UnsafeCell`.
        let cell_arena = unsafe {
            AtomicMappedArena::new_attested(
                std::sync::Arc::clone(&cell_shared),
                dma_desc,
                cell_base,
                128,
            )
        }
        .map_err(CustodyRefused::abandon)?;
        let mut cell_copy = [0u8; 16];
        cell_arena.copy_slot_atomic(0, 0, &mut cell_copy, align64)?;
        assert_eq!(
            cell_copy,
            core::array::from_fn(|i| u8::try_from(i).unwrap_or(0))
        );
        Ok(())
    }

    #[cfg(all(test, target_has_atomic = "32"))]
    #[test]
    fn static_once_uninit_init_with_and_contention() -> Result<(), RefusalCode> {
        #[derive(Debug, PartialEq, Eq)]
        #[repr(u8)]
        enum NonZeroMode {
            Active = 1,
            Standby = 2,
        }

        struct State {
            mode: NonZeroMode,
            tag: u32,
        }

        static UNINIT_WITH: StaticOnce<MaybeUninit<State>> = StaticOnce::uninit();
        let calls = AtomicU32::new(0);
        let state = UNINIT_WITH.try_init_with(|| {
            calls.fetch_add(1, Ordering::Relaxed);
            State {
                mode: NonZeroMode::Active,
                tag: 0xABCD,
            }
        })?;
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.mode, NonZeroMode::Active);
        assert_eq!(state.tag, 0xABCD);
        state.mode = NonZeroMode::Standby;

        assert_eq!(
            UNINIT_WITH
                .try_init_with(|| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    State {
                        mode: NonZeroMode::Active,
                        tag: 0,
                    }
                })
                .err(),
            Some(REFUSAL_FAILED_PRECONDITION)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        struct Counted {
            id: u32,
            drops: &'static AtomicU32,
        }
        impl Drop for Counted {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::AcqRel);
            }
        }
        static INIT_DROPS: AtomicU32 = AtomicU32::new(0);
        static UNINIT_VAL: StaticOnce<MaybeUninit<Counted>> = StaticOnce::uninit();
        let slot = UNINIT_VAL
            .try_init(Counted {
                id: 17,
                drops: &INIT_DROPS,
            })
            .map_err(CustodyRefused::abandon)?;
        assert_eq!(slot.id, 17);
        let refused = UNINIT_VAL
            .try_init(Counted {
                id: 99,
                drops: &INIT_DROPS,
            })
            .err()
            .ok_or(INVALID)?;
        assert_eq!(refused.error(), REFUSAL_FAILED_PRECONDITION);
        assert_eq!(refused.inner().id, 99);
        assert_eq!(INIT_DROPS.load(Ordering::Acquire), 0);
        drop(refused.into_inner());
        assert_eq!(INIT_DROPS.load(Ordering::Acquire), 1);

        static RACE_SLOT: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
        static RACE_CALLS: AtomicU32 = AtomicU32::new(0);
        let wins = AtomicU32::new(0);
        std::thread::scope(|s| {
            for tid in 1..=4u32 {
                let wins_ref = &wins;
                s.spawn(move || {
                    if let Ok(slot) = RACE_SLOT.try_init_with(|| {
                        RACE_CALLS.fetch_add(1, Ordering::AcqRel);
                        tid
                    }) {
                        assert_eq!(*slot, tid);
                        wins_ref.fetch_add(1, Ordering::AcqRel);
                    }
                });
            }
        });
        assert_eq!(wins.load(Ordering::Acquire), 1);
        assert_eq!(RACE_CALLS.load(Ordering::Acquire), 1);

        static PANIC_SLOT: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
        let unwound = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
            let _ = PANIC_SLOT.try_init_with(|| {
                std::panic::resume_unwind(std::boxed::Box::new(()));
            });
        }));
        assert!(unwound.is_err());
        assert_eq!(
            PANIC_SLOT.try_init_with(|| 5).err(),
            Some(REFUSAL_FAILED_PRECONDITION)
        );
        Ok(())
    }

    #[cfg(all(test, target_has_atomic = "32"))]
    #[test]
    fn static_once_concurrent_try_take_and_panic_poisoning() -> Result<(), RefusalCode> {
        use std::sync::Barrier;

        static TAKE_SLOT: StaticOnce<u64> = StaticOnce::new(0x1111_2222_3333_4444);
        let start = Barrier::new(4);
        let wins = AtomicU32::new(0);
        let refusals = AtomicU32::new(0);
        std::thread::scope(|s| {
            for tid in 1..=4u64 {
                let b = &start;
                let w = &wins;
                let r = &refusals;
                s.spawn(move || {
                    b.wait();
                    match TAKE_SLOT.try_take() {
                        Ok(slot) => {
                            assert_eq!(*slot, 0x1111_2222_3333_4444);
                            *slot = tid;
                            assert_eq!(*slot, tid);
                            w.fetch_add(1, Ordering::AcqRel);
                        }
                        Err(code) => {
                            assert_eq!(code, REFUSAL_FAILED_PRECONDITION);
                            r.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                });
            }
        });
        assert_eq!(wins.load(Ordering::Acquire), 1);
        assert_eq!(refusals.load(Ordering::Acquire), 3);

        static POISON_RACE: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
        let start_p = Barrier::new(4);
        let panics = AtomicU32::new(0);
        let refused_p = AtomicU32::new(0);
        std::thread::scope(|s| {
            for tid in 1..=4u32 {
                let b = &start_p;
                let p = &panics;
                let r = &refused_p;
                s.spawn(move || {
                    b.wait();
                    let res = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                        POISON_RACE.try_init_with(|| {
                            std::panic::resume_unwind(std::boxed::Box::new(tid));
                        })
                    }));
                    match res {
                        Err(_) => {
                            p.fetch_add(1, Ordering::AcqRel);
                        }
                        Ok(Err(code)) => {
                            assert_eq!(code, REFUSAL_FAILED_PRECONDITION);
                            r.fetch_add(1, Ordering::AcqRel);
                        }
                        Ok(Ok(_)) => panic!("panicking initializer must not succeed"),
                    }
                });
            }
        });
        assert_eq!(panics.load(Ordering::Acquire), 1);
        assert_eq!(refused_p.load(Ordering::Acquire), 3);
        let kept = POISON_RACE.try_init(0xBEEF).err().ok_or(INVALID)?;
        assert_eq!(kept.error(), REFUSAL_FAILED_PRECONDITION);
        assert_eq!(kept.into_inner(), 0xBEEF);
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    fn kani_region_geometry_no_overflow() {
        let Some(align) = PowerOfTwoAlign::new(kani::any()) else {
            return;
        };
        let d = RegionDescriptor::new(kani::any(), kani::any(), kani::any(), align)
            .with_identity(1, 3, kani::any(), kani::any())
            .with_line(PowerOfTwoAlign::new(kani::any()));
        let valid = d.is_geometry_valid();
        assert_eq!(d.validate_geometry().is_ok(), valid);
        if valid {
            let total = (d.stride as u128) * (d.slots as u128);
            assert!(total > 0);
            assert!(total <= isize::MAX as u128);
            assert!(total + d.offset as u128 <= u64::MAX as u128);
            let alignment = align.bytes() as usize;
            assert!(alignment.is_power_of_two());
            assert!(d.stride >= d.slot_len);
            assert_eq!(d.stride & (alignment - 1), 0);
            if let Some(line) = d.line() {
                let width = u64::from(line.bytes());
                assert!(width.is_power_of_two());
                assert_eq!(d.offset & (width - 1), 0);
                assert_eq!((d.stride as u64) & (width - 1), 0);
            }
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(12)]
    #[allow(unsafe_code)]
    fn kani_mapped_arena_verify_slice_bounds() {
        let Some(align8) = PowerOfTwoAlign::new(8) else {
            return;
        };
        let Ok(m) = arena(REGION, 0, 16) else {
            assert!(false);
            return;
        };
        let slot: u32 = kani::any();
        let within: usize = kani::any();
        let len: usize = kani::any();
        let null: bool = kani::any();
        let off: usize = kani::any();
        let req8: bool = kani::any();
        kani::assume(off <= 16);
        let req = if req8 { align8 } else { ALIGN };
        let align_bytes = req.bytes() as usize;
        let offset = if null { None } else { Some(off) };
        let valid_geometry =
            slot < 2 && within <= 8 && len <= 8 - within && within % align_bytes == 0;
        let valid_slice = valid_geometry
            && (if null {
                len == 0
            } else {
                off == (slot as usize) * 8 + within
            });
        let accepted = match slice(&m, offset, len, slot, within, req) {
            Ok(bytes) => {
                assert_eq!(bytes.as_ptr().addr() % align_bytes, 0);
                if req8 && len == 8 {
                    // SAFETY: `slice` proved 8 initialized readable bytes aligned to 8 bytes.
                    let _word = unsafe { core::ptr::read(bytes.as_ptr().cast::<u64>()) };
                }
                true
            }
            Err(_) => false,
        };
        assert_eq!(accepted, valid_slice);
    }

    #[cfg(kani)]
    #[kani::proof]
    #[allow(unsafe_code)]
    fn kani_mapped_arena_odd_byte_extent() {
        static BYTES: [u8; 71] = [0x5A; 71];
        let align = PowerOfTwoAlign::ONE;
        let desc = kani_ok!(RegionDescriptor::try_local_aligned(1, BYTES.len(), align));
        let base = NonNull::from(&BYTES).cast::<u8>();
        // SAFETY: The entire mapping is one initialized, immutable static byte array.
        let mapped = kani_ok!(unsafe { MappedArena::new_attested((), desc, base, BYTES.len()) });
        let within: usize = kani::any();
        let len: usize = kani::any();
        kani::assume(within <= 80 || within == usize::MAX);
        kani::assume(len <= 80 || len == usize::MAX);
        let ptr = base.as_ptr().cast_const().wrapping_add(within);
        // SAFETY: Every accepted span derives from the same immutable mapping.
        let result = unsafe { mapped.verify_slice(ptr, len, 0, within, align) };
        let fits = within <= BYTES.len() && len <= BYTES.len() - within;
        assert_eq!(result.is_ok(), fits);
        if let Ok(view) = result {
            assert_eq!(view.len(), len);
            assert_eq!(view.as_ptr(), ptr);
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    #[allow(unsafe_code)]
    fn kani_mapped_arena_padded_stride_and_offset() {
        #[repr(C, align(16))]
        struct PaddedBacking([u8; 48]);
        static PADDED: PaddedBacking = PaddedBacking([0x3Cu8; 48]);
        static OTHER: PaddedBacking = PaddedBacking([0x7Au8; 48]);

        let Some(align1) = PowerOfTwoAlign::new(1) else {
            return;
        };
        let Some(align8) = PowerOfTwoAlign::new(8) else {
            return;
        };

        let wide_slot: bool = kani::any();
        let slot_len: usize = if wide_slot { 8 } else { 4 };
        let stride_sel: u8 = kani::any();
        kani::assume(stride_sel < 3);
        let stride: usize = match stride_sel {
            0 => 8,
            1 => 12,
            _ => 16,
        };
        let desc_align = if stride == 12 { ALIGN } else { align8 };
        let region_off_sel: u8 = kani::any();
        kani::assume(region_off_sel < 3);
        let region_offset: u64 = match region_off_sel {
            0 => 4,
            1 => 8,
            _ => 16,
        };
        let base_off: usize = if kani::any() { 8 } else { 0 };
        let slots: u32 = if kani::any() { 2 } else { 1 };
        let desc = RegionDescriptor::new(slots, slot_len, stride, desc_align)
            .with_identity(1, 3, 2, region_offset)
            .with_line(Some(ALIGN));
        let required_len = (slots as usize).wrapping_mul(stride);
        let mapping_len = required_len.wrapping_add(if kani::any() { 4 } else { 0 });
        let Some(slice_buf) = PADDED.0.get(base_off..base_off.wrapping_add(mapping_len)) else {
            return;
        };
        let base = NonNull::from(slice_buf).cast::<u8>();
        // SAFETY: `slice_buf` is an aligned immutable subslice of static `PADDED` of exact `mapping_len`.
        let Ok(m) = (unsafe { MappedArena::new_attested((), desc, base, mapping_len) }) else {
            assert!(false);
            return;
        };

        let slot: u32 = kani::any();
        let within: usize = kani::any();
        let len: usize = kani::any();
        let cross_alloc: bool = kani::any();
        let use_exact_ptr: bool = kani::any();
        let req_sel: u8 = kani::any();
        kani::assume(req_sel < 3);
        let req = match req_sel {
            0 => align1,
            1 => ALIGN,
            _ => align8,
        };
        let req_bytes = req.bytes() as usize;
        kani::assume(slot <= 2 && within <= 16 && len <= 16);

        let expected_off = (slot as usize).wrapping_mul(stride).wrapping_add(within);
        let cand_ptr = if cross_alloc {
            OTHER.0.as_ptr()
        } else if use_exact_ptr && expected_off <= mapping_len {
            base.as_ptr().cast_const().wrapping_add(expected_off)
        } else {
            base.as_ptr().cast_const()
        };

        let geom_ok = slot < slots
            && within <= slot_len
            && len <= slot_len.wrapping_sub(within)
            && expected_off.wrapping_add(len) <= mapping_len
            && base.as_ptr().addr().wrapping_add(expected_off) & req_bytes.wrapping_sub(1) == 0;
        let ptr_matches = !cross_alloc && (use_exact_ptr || expected_off == 0);

        // SAFETY: `cand_ptr` is either derived from `base` or disjoint static `OTHER`; `verify_slice`
        // rejects any mismatch or out-of-bounds span before slicing.
        let res = unsafe { m.verify_slice(cand_ptr, len, slot, within, req) };
        assert_eq!(res.is_ok(), geom_ok && ptr_matches);
        if let Ok(view) = res {
            assert_eq!(view.len(), len);
            assert_eq!(view.as_ptr().addr() & req_bytes.wrapping_sub(1), 0);
            if let Some(&first) = view.first() {
                assert_eq!(first, 0x3C);
            }
        }
    }

    #[cfg(all(kani, target_has_atomic = "32"))]
    #[kani::proof]
    #[kani::unwind(4)]
    fn kani_static_once_one_shot_and_init() {
        use core::num::NonZeroU32;

        static ONCE_VAL: StaticOnce<u32> = StaticOnce::new(0);
        static ONCE_UNINIT: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
        static ONCE_WITH: StaticOnce<MaybeUninit<NonZeroU32>> = StaticOnce::uninit();

        let v1: u32 = kani::any();
        let v2: u32 = kani::any();
        let nz_raw: u32 = kani::any();
        kani::assume(nz_raw != 0);

        let Ok(slot) = ONCE_VAL.try_take() else {
            assert!(false);
            return;
        };
        assert_eq!(*slot, 0);
        *slot = v1;
        assert_eq!(*slot, v1);
        assert_eq!(ONCE_VAL.try_take().err(), Some(REFUSAL_FAILED_PRECONDITION));

        let Ok(init_slot) = ONCE_UNINIT.try_init(v1) else {
            assert!(false);
            return;
        };
        assert_eq!(*init_slot, v1);
        let Err(refused) = ONCE_UNINIT.try_init(v2) else {
            assert!(false);
            return;
        };
        assert_eq!(refused.error(), REFUSAL_FAILED_PRECONDITION);
        assert_eq!(refused.into_inner(), v2);

        let mut called = 0u32;
        let Ok(nz_slot) = ONCE_WITH.try_init_with(|| {
            called = called.wrapping_add(1);
            NonZeroU32::new(nz_raw).unwrap_or(NonZeroU32::MIN)
        }) else {
            assert!(false);
            return;
        };
        assert_eq!(called, 1);
        assert_eq!(nz_slot.get(), nz_raw);
        let second = ONCE_WITH.try_init_with(|| {
            called = called.wrapping_add(1);
            NonZeroU32::MIN
        });
        assert_eq!(second.err(), Some(REFUSAL_FAILED_PRECONDITION));
        assert_eq!(called, 1);
    }
}
