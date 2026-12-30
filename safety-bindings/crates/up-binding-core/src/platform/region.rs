// SPDX-License-Identifier: Apache-2.0
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_has_atomic = "32")]
use crate::platform::REFUSAL_FAILED_PRECONDITION;
use crate::platform::REFUSAL_INVALID_ARGUMENT as INVALID;
#[cfg(not(target_has_atomic = "32"))]
use crate::platform::REFUSAL_UNIMPLEMENTED;
use core::cell::{Cell, UnsafeCell};
use core::fmt;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU32;
use core::ptr::NonNull;
#[cfg(target_has_atomic = "32")]
use core::sync::atomic::{AtomicU32, Ordering};
use up_core::platform::PowerOfTwoAlign;
use up_core::RefusalCode;

/// Named geometry parameters for constructing a [`RegionDescriptor`] without cache-line
/// metadata (`with_line` attaches the optional physical granule separately).
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RegionSpec {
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
}

/// Immutable physical slot-arena geometry attested at setup (`UPProtocol.Platform.Region`).
///
/// Stores the optional cache-line granule privately as `Option<NonZeroU32>` (`4 B`, zero enum
/// padding) while exposing [`Self::line`] and [`Self::with_line`] over [`PowerOfTwoAlign`].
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
    /// Build a descriptor from named [`RegionSpec`] geometry with `line = None`.
    pub const fn from_spec(spec: RegionSpec) -> Self {
        Self {
            backing: spec.backing,
            mapping: spec.mapping,
            generation: spec.generation,
            offset: spec.offset,
            slots: spec.slots,
            slot_len: spec.slot_len,
            stride: spec.stride,
            align: spec.align,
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
        let desc = Self::from_spec(RegionSpec {
            backing: 1,
            mapping: 1,
            generation: 1,
            offset: 0,
            slots,
            slot_len,
            stride,
            align,
        });
        match desc.validate_geometry() {
            Ok(()) => Ok(desc),
            Err(err) => Err(err),
        }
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
}

/// Exclusive writable TX slot grant. NEVER implemented for read-only RX segments.
///
/// # Safety
/// Implementers MUST uphold:
/// 1. `descriptor().is_geometry_valid()` holds and `slot() < descriptor().slots`.
/// 2. `begin_write` checks write-once live TX state, guarantees exclusive CPU access (no
///    peer writer, reader, or DMA engine accesses this slot), and lends exactly `slot_len`
///    writable bytes aligned to `descriptor().align` at the slot's true backing address.
/// 3. `mark_initialized(written)` is callable ONLY by `UninitWriteCursor::initialize` after
///    the full reserved `slot_len` bytes are initialized (`0..written` payload + zeroed tail).
/// 4. `abort` records cleanup/scrub debt until exclusive erasure and any required cache
///    clean complete before slot reuse. No method may unwind while changing custody.
///    A panicking writer leaves the grant unpublished and still requiring abort.
pub unsafe trait TxSlotRegion {
    /// Attested arena descriptor.
    fn descriptor(&self) -> &RegionDescriptor;
    /// Owned slot index (`< descriptor().slots`).
    fn slot(&self) -> u32;
    /// Begin exclusive write into the reserved payload extent.
    ///
    /// # Safety
    /// Caller MUST be `UninitWriteCursor::initialize`; no overlapping mutable alias may exist.
    ///
    /// # Errors
    /// [`RefusalCode`] if the grant is stale, already written, or revoked.
    unsafe fn begin_write(&mut self) -> Result<&mut [MaybeUninit<u8>], RefusalCode>;
    /// Transition the slot to initialized after full `[0..slot_len)` initialization completes.
    ///
    /// # Safety
    /// Caller MUST have initialized every byte of the slice returned by `begin_write`, with
    /// logical payload length `written <= slot_len` and `written..slot_len` zero-filled.
    unsafe fn mark_initialized(&mut self, written: usize);
    /// Abort an uncommitted TX grant without publishing.
    ///
    /// # Errors
    /// [`RefusalCode`] if abort cannot be recorded (retains quarantine debt).
    fn abort(&mut self) -> Result<(), RefusalCode>;
}

/// Immutable RX loan. Return only updates the separate writable ledger.
///
/// ```compile_fail,E0599
/// fn write<R: up_binding_core::platform::RxSlotRegion>(r: &mut R) {
///     r.slot_mut();
/// }
/// ```
///
/// # Safety
/// Implementers MUST uphold:
/// 1. `descriptor().is_geometry_valid()` holds and `slot() < descriptor().slots`.
/// 2. If `payload()` returns `Some(slice)`, the bytes reside in stable, non-moving backing
///    (valid across moves of `self`), are fully initialized, aligned to `descriptor().align`,
///    and immutable with all CPU and DMA writers excluded. The pointer derived from the
///    slice must remain readable on any thread, including after the borrow ends and the
///    handle moves, until exclusive return or destruction. No handle-relative storage or
///    retagging that invalidates cached pointers is permitted.
/// 3. `Drop` / physical return writes ONLY to a separate writable return ledger (never to RX
///    slot memory) and is safe on the permitted finalization thread.
pub unsafe trait RxSlotRegion: Send {
    /// Attested arena descriptor.
    fn descriptor(&self) -> &RegionDescriptor;
    /// Loaned slot index.
    fn slot(&self) -> u32;
    /// Immutable view of the loaned payload (`None` for absent payload, `Some(&[])` for empty).
    /// Even an empty view must satisfy the slot alignment. Use a zero-length prefix of the slot.
    fn payload(&self) -> Option<&[u8]>;
}

/// Audited `Sync` pin over a `Send + !Sync` immutable RX loan handle (e.g., `iceoryx2::Sample`,
/// LoLa `SamplePtr`).
///
/// Prevalidates the slice once at `try_new` and caches its pointer+provenance+length. Never
/// invokes methods on `H` after construction. Only `into_loan` returns the handle, by value.
#[must_use]
pub struct SharedRxPin<H: RxSlotRegion> {
    loan: H,
    descriptor: RegionDescriptor,
    /// `None` => absent payload; `Some((ptr, len))` => frozen view from `H::payload()`.
    cached: Option<(NonNull<u8>, usize)>,
}

// SAFETY: `H` is `Send` and the cached pointer into stable immutable backing remains valid across moves.
unsafe impl<H: RxSlotRegion> Send for SharedRxPin<H> {}
// SAFETY: Shared methods read only frozen metadata and immutable external bytes, and extraction consumes the pin.
unsafe impl<H: RxSlotRegion> Sync for SharedRxPin<H> {}

impl<H: RxSlotRegion> SharedRxPin<H> {
    /// Validate descriptor geometry and freeze the immutable payload view once.
    ///
    /// # Errors
    /// Returns `(RefusalCode, loan)` if descriptor geometry is invalid, `loan.slot() >= slots`,
    /// or `payload` exceeds `slot_len` / `isize::MAX` or fails `descriptor.align`.
    pub fn try_new(loan: H) -> Result<Self, (RefusalCode, H)> {
        let descriptor = *loan.descriptor();
        if !descriptor.is_geometry_valid() || loan.slot() >= descriptor.slots {
            return Err((INVALID, loan));
        }
        let cached = if let Some(bytes) = loan.payload() {
            if bytes.len() > descriptor.slot_len
                || bytes.len() > isize::MAX as usize
                || !aligned(bytes.as_ptr(), descriptor.align)
            {
                return Err((INVALID, loan));
            }
            Some((NonNull::from(bytes).cast::<u8>(), bytes.len()))
        } else {
            None
        };
        Ok(Self {
            loan,
            descriptor,
            cached,
        })
    }

    /// The frozen immutable payload view (`None` absent, `Some(&[])` empty).
    #[must_use]
    pub fn payload(&self) -> Option<&[u8]> {
        self.cached.map(|(ptr, len)| {
            // SAFETY: The cached, length-checked slice retains its original provenance and the live loan excludes all writers.
            unsafe { core::slice::from_raw_parts(ptr.as_ptr(), len) }
        })
    }

    /// Consume the unique pin and return the underlying loan handle for physical release.
    #[must_use]
    pub fn into_loan(self) -> H {
        self.loan
    }
}

impl<H: RxSlotRegion> fmt::Debug for SharedRxPin<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedRxPin")
            .field("descriptor", &self.descriptor)
            .field("length", &self.cached.map(|(_, n)| n))
            .finish_non_exhaustive()
    }
}

fn aligned(ptr: *const u8, align: PowerOfTwoAlign) -> bool {
    ptr.addr() & (align.bytes() as usize).wrapping_sub(1) == 0
}

/// Capability issued by a mapping owner. The owner is responsible for keeping the
/// allocation alive and immutable. A descriptor by itself cannot grant access.
#[must_use]
pub struct ForeignReadGrant {
    descriptor: RegionDescriptor,
    base: NonNull<u8>,
    mapping_len: usize,
    _not_sync: PhantomData<Cell<()>>,
}

impl ForeignReadGrant {
    /// Construct an attested read-only mapping grant.
    ///
    /// # Safety
    /// On success the caller must keep a live read-only mapping `[base, base + mapping_len)` of a single
    /// allocated object (`mapping_len <= isize::MAX`), aligned to `descriptor.align`, whose
    /// `slots * stride <= mapping_len`, with full initialization and writer/DMA exclusion for
    /// the lifetime of this grant and all derived views. Keep the allocation alive even if the
    /// grant is moved or forgotten. The pointer `base` itself must carry valid read provenance
    /// for the entire mapping through the grant and every derived view, including across moves.
    /// Equal addresses do not transfer Rust pointer provenance. Never reconstruct `base` from a bus integer.
    ///
    /// # Errors
    /// [`RefusalCode`] if `descriptor` geometry is invalid, `mapping_len` is too small or
    /// exceeds `isize::MAX`, or `base` fails `descriptor.align`.
    pub unsafe fn new_attested(
        descriptor: RegionDescriptor,
        base: NonNull<u8>,
        mapping_len: usize,
    ) -> Result<Self, RefusalCode> {
        if !descriptor.is_geometry_valid() || mapping_len > isize::MAX as usize {
            return Err(INVALID);
        }
        if base.as_ptr().addr().checked_add(mapping_len).is_none() {
            return Err(INVALID);
        }
        let total = match descriptor.stride.checked_mul(descriptor.slots as usize) {
            Some(n) => n,
            None => return Err(INVALID),
        };
        if total > mapping_len || !aligned(base.as_ptr(), descriptor.align) {
            return Err(INVALID);
        }
        Ok(Self {
            descriptor,
            base,
            mapping_len,
            _not_sync: PhantomData,
        })
    }

    /// The attested region descriptor.
    #[must_use = "use the attested mapping geometry"]
    pub const fn descriptor(&self) -> &RegionDescriptor {
        &self.descriptor
    }
}

/// Retains mapping owner `O` alongside its attested [`ForeignReadGrant`], tying every borrowed
/// grant and [`VerifiedRawSpan`] lifetime directly to mapping ownership without `'static` leaks.
///
/// Field declaration order places `grant` before `_owner`, ensuring the grant drops before `O`.
#[must_use]
pub struct OwnedReadMapping<O> {
    grant: ForeignReadGrant,
    _owner: O,
}

impl<O> OwnedReadMapping<O> {
    /// Pair mapping owner `owner` with an attested read-only grant over `[base, base + mapping_len)`.
    ///
    /// # Safety
    /// In addition to all safety requirements of [`ForeignReadGrant::new_attested`], `owner` MUST
    /// keep the mapped allocation at a stable address and MUST NOT retag or invalidate `base`'s
    /// read provenance when `OwnedReadMapping<O>` is moved (use a raw OS/FFI mapping guard or
    /// `Arc<T>`, not a `noalias` unique pointer like `Box<T>`) until `owner` is dropped.
    ///
    /// # Errors
    /// Returns `(RefusalCode, owner)` if geometry, extent, or alignment validation fails.
    pub unsafe fn new_attested(
        owner: O,
        descriptor: RegionDescriptor,
        base: NonNull<u8>,
        mapping_len: usize,
    ) -> Result<Self, (RefusalCode, O)> {
        // SAFETY: Caller upholds stable mapping provenance and exclusion for the lifetime of `owner`; `new_attested` validates geometry, length, and alignment.
        match unsafe { ForeignReadGrant::new_attested(descriptor, base, mapping_len) } {
            Ok(grant) => Ok(Self {
                grant,
                _owner: owner,
            }),
            Err(code) => Err((code, owner)),
        }
    }

    /// Borrow the attested read-only grant tied to this mapping's lifetime.
    #[must_use = "borrow the mapping grant to verify spans"]
    pub const fn grant(&self) -> &ForeignReadGrant {
        &self.grant
    }

    /// The attested region descriptor.
    #[must_use = "use the attested mapping geometry"]
    pub const fn descriptor(&self) -> &RegionDescriptor {
        self.grant.descriptor()
    }

    /// Release the grant and return the underlying mapping owner `O` once all borrows have ended.
    #[must_use]
    pub fn into_owner(self) -> O {
        self._owner
    }
}

/// Checked immutable slice tied to a live [`ForeignReadGrant`].
#[must_use]
#[derive(Copy, Clone)]
pub struct VerifiedRawSpan<'a> {
    bytes: &'a [u8],
    _grant: PhantomData<(&'a ForeignReadGrant, Cell<()>)>,
}

impl<'a> VerifiedRawSpan<'a> {
    /// Validate a raw foreign read-only `(ptr, len)` pair against `owner`, `slot`, `within`,
    /// and explicit `required_align`.
    ///
    /// Computes the expected slot address `owner.base + slot * stride + within`, validates bounds
    /// and `required_align`, and accepts `(null, 0)` (rejecting `null` when `len > 0` or `within`
    /// is misaligned) by returning an empty slice at `expected` with `owner`'s provenance and
    /// `required_align` alignment. Rejects `len > isize::MAX`, `slot >= slots`,
    /// `within + len > slot_len`, address mismatch against `expected`, or alignment failure
    /// against `required_align`. Pointer equality checks only the address; the returned slice
    /// always uses `owner`'s original provenance and satisfies `required_align`.
    ///
    /// # Safety
    /// For accepted nonempty spans the caller must attest that `ptr` carries valid read provenance
    /// for the exact mapped allocation owned by `owner` at `slot * stride + within`, and that all
    /// `len` bytes are initialized with no concurrent writes for `'a`. Never call over racing bytes!
    ///
    /// # Errors
    /// [`RefusalCode`] on any null-nonzero, bounds, overflow, alignment, or offset mismatch.
    pub unsafe fn from_foreign_ro(
        owner: &'a ForeignReadGrant,
        ptr: *const u8,
        len: usize,
        slot: u32,
        within: usize,
        required_align: PowerOfTwoAlign,
    ) -> Result<Self, RefusalCode> {
        let d = owner.descriptor();
        if slot >= d.slots || len > isize::MAX as usize {
            return Err(INVALID);
        }
        match within.checked_add(len) {
            Some(end) if end <= d.slot_len => {}
            _ => return Err(INVALID),
        }
        let slot_offset = match (slot as usize).checked_mul(d.stride) {
            Some(n) => n,
            None => return Err(INVALID),
        };
        let start = match slot_offset.checked_add(within) {
            Some(n) => n,
            None => return Err(INVALID),
        };
        match start.checked_add(len) {
            Some(end) if end <= owner.mapping_len => {}
            _ => return Err(INVALID),
        }
        let expected = owner.base.as_ptr().cast_const().wrapping_add(start);
        if !aligned(expected, required_align) {
            return Err(INVALID);
        }
        if ptr.is_null() {
            if len != 0 {
                return Err(INVALID);
            }
        } else if ptr != expected {
            return Err(INVALID);
        }
        // SAFETY: `owner.base` carries valid read provenance preserved by `wrapping_add`, and checked bounds keep the aligned range within one initialized immutable allocation of at most `isize::MAX` bytes.
        let bytes = unsafe { core::slice::from_raw_parts(expected, len) };
        Ok(Self {
            bytes,
            _grant: PhantomData,
        })
    }

    /// The verified immutable bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }
}

/// Irreversible one-shot static storage for all-zero `const`-initializable backing pools (such as
/// [`AlignedSlots`](crate::AlignedSlots)), placed cleanly in `.bss` (`0 B .data`).
///
/// Fails closed on any second take or on targets lacking 32-bit atomic CAS.
#[must_use]
pub struct StaticOnce<T> {
    #[cfg(target_has_atomic = "32")]
    claimed: AtomicU32,
    #[cfg_attr(
        not(target_has_atomic = "32"),
        allow(dead_code, reason = "32-bit atomics are required for one-shot claim")
    )]
    value: UnsafeCell<T>,
}

// SAFETY: At most one caller wins the 0 -> 1 atomic CAS and receives `&'static mut T`; transferring ownership across threads requires only `T: Send`.
unsafe impl<T: Send> Sync for StaticOnce<T> {}

impl<T> StaticOnce<T> {
    /// Construct unclaimed static storage containing `value` (all-zero values reside in `.bss`).
    pub const fn new(value: T) -> Self {
        Self {
            #[cfg(target_has_atomic = "32")]
            claimed: AtomicU32::new(0),
            value: UnsafeCell::new(value),
        }
    }

    /// Permanently claim exclusive `&'static mut T` at most once.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if already claimed; `Unimplemented` without 32-bit
    /// atomic CAS).
    #[allow(
        clippy::mut_from_ref,
        reason = "irreversible atomic 0 -> 1 CAS yields exclusive &'static mut T at most once"
    )]
    pub fn try_take(&'static self) -> Result<&'static mut T, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if self
                .claimed
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            // SAFETY: Unique one-shot claim won the 0 -> 1 CAS; no other reference to `self.value` can ever be created.
            Ok(unsafe { &mut *self.value.get() })
        }
    }
}

impl fmt::Debug for ForeignReadGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForeignReadGrant")
            .field("descriptor", &self.descriptor)
            .field("mapping_len", &self.mapping_len)
            .finish_non_exhaustive()
    }
}

impl<O> fmt::Debug for OwnedReadMapping<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnedReadMapping")
            .field("descriptor", self.grant.descriptor())
            .field("mapping_len", &self.grant.mapping_len)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for VerifiedRawSpan<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedRawSpan")
            .field("length", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl<T> fmt::Debug for StaticOnce<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticOnce").finish_non_exhaustive()
    }
}

#[cfg(any(test, kani))]
mod checks {
    use super::*;
    use crate::platform::UninitWriteCursor;

    const ALIGN: PowerOfTwoAlign = PowerOfTwoAlign::new(4).unwrap();
    const REGION: RegionDescriptor = RegionDescriptor::from_spec(RegionSpec {
        backing: 1,
        mapping: 3,
        generation: 2,
        offset: 0,
        slots: 2,
        slot_len: 8,
        stride: 8,
        align: ALIGN,
    })
    .with_line(Some(ALIGN));

    #[repr(C, align(8))]
    struct ReadOnly([u8; 16]);
    static RO: ReadOnly = ReadOnly(*b"abcdefghABCDEFGH");

    fn grant(
        desc: RegionDescriptor,
        offset: usize,
        len: usize,
    ) -> Result<ForeignReadGrant, RefusalCode> {
        let backing = RO.0.get(offset..).ok_or(INVALID)?;
        let base = NonNull::from(backing).cast::<u8>();
        if len > backing.len() && len <= isize::MAX as usize && aligned(base.as_ptr(), desc.align) {
            return Err(INVALID);
        }
        // SAFETY: Only validated extents inside immutable aligned static `RO` may succeed.
        unsafe { ForeignReadGrant::new_attested(desc, base, len) }
    }

    fn span(
        grant: &ForeignReadGrant,
        offset: Option<usize>,
        len: usize,
        slot: u32,
        within: usize,
        required_align: PowerOfTwoAlign,
    ) -> Result<&[u8], RefusalCode> {
        let ptr = match offset {
            Some(n) if n <= grant.mapping_len => grant.base.as_ptr().cast_const().wrapping_add(n),
            Some(_) => return Err(INVALID),
            None => core::ptr::null(),
        };
        // SAFETY: Every non-null candidate derives from the attested base; successful spans lie inside the initialized immutable grant.
        let view = unsafe {
            VerifiedRawSpan::from_foreign_ro(grant, ptr, len, slot, within, required_align)
        }?;
        Ok(view.as_bytes())
    }

    #[repr(C, align(4))]
    struct Tx {
        data: [MaybeUninit<u8>; 8],
        started: bool,
        committed: bool,
        written: usize,
    }
    impl Tx {
        fn new() -> Self {
            let mut data = [MaybeUninit::uninit(); 8];
            for cell in &mut data {
                cell.write(0xee);
            }
            Self {
                data,
                started: false,
                committed: false,
                written: 0,
            }
        }
        #[cfg(kani)]
        fn new_uninit() -> Self {
            Self {
                data: [MaybeUninit::uninit(); 8],
                started: false,
                committed: false,
                written: 0,
            }
        }
        fn committed_len(&self) -> Option<usize> {
            if self.committed {
                Some(self.written)
            } else {
                None
            }
        }
        fn inspect(&self) -> [u8; 8] {
            let mut out = [0u8; 8];
            for (dst, cell) in out.iter_mut().zip(&self.data) {
                // SAFETY: Every byte starts initialized with sentinel `0xee` and the cursor writes only initialized bytes.
                *dst = unsafe { cell.assume_init() };
            }
            out
        }
    }
    // SAFETY: Exclusive aligned 8-byte local array opened at most once per grant.
    unsafe impl TxSlotRegion for Tx {
        fn descriptor(&self) -> &RegionDescriptor {
            &REGION
        }
        fn slot(&self) -> u32 {
            1
        }
        unsafe fn begin_write(&mut self) -> Result<&mut [MaybeUninit<u8>], RefusalCode> {
            if self.started {
                return Err(INVALID);
            }
            self.started = true;
            Ok(&mut self.data)
        }
        unsafe fn mark_initialized(&mut self, n: usize) {
            self.committed = true;
            self.written = n;
        }
        fn abort(&mut self) -> Result<(), RefusalCode> {
            if self.committed {
                return Err(INVALID);
            }
            self.started = true;
            self.data.fill(MaybeUninit::new(0));
            Ok(())
        }
    }

    #[test]
    fn mapping_rejects_bad_geometry_and_wrong_addresses() -> Result<(), RefusalCode> {
        let other = [1u8; 16];
        let align1 = PowerOfTwoAlign::new(1).ok_or(INVALID)?;
        let align8 = PowerOfTwoAlign::new(8).ok_or(INVALID)?;
        for d in [
            RegionDescriptor {
                generation: 0,
                ..REGION
            },
            RegionDescriptor { slots: 0, ..REGION },
            RegionDescriptor {
                stride: 4,
                ..REGION
            },
            RegionDescriptor {
                stride: 10,
                ..REGION
            },
            RegionDescriptor {
                offset: 1,
                ..REGION
            },
            RegionDescriptor {
                offset: u64::MAX - 3,
                ..REGION
            },
            RegionDescriptor {
                stride: usize::MAX - 3,
                ..REGION
            },
            RegionDescriptor {
                stride: (isize::MAX as usize).wrapping_add(1),
                slots: 1,
                ..REGION
            },
            RegionDescriptor {
                stride: 12,
                ..REGION
            }
            .with_line(Some(align8)),
        ] {
            assert!(!d.is_geometry_valid());
            assert!(grant(d, 0, 16).is_err());
        }
        assert!(grant(REGION, 0, 15).is_err());
        assert!(grant(REGION, 0, usize::MAX).is_err());
        assert!(grant(REGION, 1, 16).is_err());
        let g = grant(REGION, 0, 16)?;
        assert_eq!(g.descriptor(), &REGION);
        assert_eq!(g.descriptor().line(), Some(ALIGN));
        let null_empty = span(&g, None, 0, 1, 8, ALIGN)?;
        assert_eq!(null_empty, b"");
        assert_eq!(null_empty.as_ptr().addr() % 4, 0);
        assert_eq!(
            null_empty.as_ptr(),
            g.base.as_ptr().cast_const().wrapping_add(16)
        );
        let null_empty_slot0 = span(&g, None, 0, 0, 4, ALIGN)?;
        assert_eq!(null_empty_slot0, b"");
        assert_eq!(null_empty_slot0.as_ptr().addr() % 4, 0);
        assert_eq!(
            null_empty_slot0.as_ptr(),
            g.base.as_ptr().cast_const().wrapping_add(4)
        );
        let null_empty_align1 = span(&g, None, 0, 0, 1, align1)?;
        assert_eq!(null_empty_align1, b"");
        assert_eq!(
            null_empty_align1.as_ptr(),
            g.base.as_ptr().cast_const().wrapping_add(1)
        );
        assert_eq!(span(&g, Some(12), 4, 1, 4, ALIGN)?, b"EFGH");
        let end_empty = span(&g, Some(16), 0, 1, 8, ALIGN)?;
        assert_eq!(end_empty, b"");
        assert_eq!(end_empty.as_ptr().addr() % 4, 0);
        // Sub-aligned header view at offset 1 succeeds with required_align=1 and fails with required_align=4.
        assert_eq!(span(&g, Some(1), 3, 0, 1, align1)?, b"bcd");
        assert_eq!(span(&g, Some(1), 3, 0, 1, ALIGN), Err(INVALID));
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
            assert_eq!(span(&g, offset, n, slot, within, ALIGN), Err(INVALID));
        }
        // SAFETY: `other` and `RO` are disjoint live allocations, so address verification rejects before slicing.
        let mismatch =
            unsafe { VerifiedRawSpan::from_foreign_ro(&g, other.as_ptr(), 4, 0, 0, ALIGN) };
        assert_eq!(mismatch.err(), Some(INVALID));
        Ok(())
    }

    #[test]
    fn owned_read_mapping_ties_grant_to_owner_lifetime() -> Result<(), RefusalCode> {
        let backing = std::sync::Arc::new(ReadOnly(*b"0123456789ABCDEF"));
        let base = NonNull::from(&backing.0).cast::<u8>();
        // SAFETY: `Arc` keeps the immutable 16-byte `ReadOnly` allocation at a stable address with shared read provenance across moves.
        let mapping = unsafe { OwnedReadMapping::new_attested(backing, REGION, base, 16) }
            .map_err(|(e, _)| e)?;
        // Move the mapping to confirm Stacked Borrows and Tree Borrows preserve read provenance.
        let moved = mapping;
        assert_eq!(moved.descriptor(), &REGION);
        let view = span(moved.grant(), Some(8), 4, 1, 0, ALIGN)?;
        assert_eq!(view, b"89AB");
        let owner = moved.into_owner();
        assert_eq!(&owner.0, b"0123456789ABCDEF");
        Ok(())
    }

    #[cfg(target_has_atomic = "32")]
    #[test]
    fn static_once_fails_closed() -> Result<(), RefusalCode> {
        static POOL: StaticOnce<[u8; 8]> = StaticOnce::new([0u8; 8]);
        let first = POOL.try_take()?;
        assert_eq!(first, &[0u8; 8]);
        first[0] = 0x42;
        assert_eq!(POOL.try_take(), Err(REFUSAL_FAILED_PRECONDITION));
        Ok(())
    }

    #[test]
    fn fill_commit_zeroes_tail_and_refuses_reuse() -> Result<(), RefusalCode> {
        let mut tx = Tx::new();
        let n = UninitWriteCursor::initialize(&mut tx, |c| {
            assert_eq!(c.remaining(), 8);
            assert_eq!(c.put_slice(&[2, 3]), Ok(()));
            assert_eq!(c.put_zeros(2), Ok(()));
            assert_eq!(c.put_u8(9), Ok(()));
            assert_eq!((c.filled_len(), c.remaining(), c.overrun()), (5, 3, None));
            true
        })?;
        assert_eq!((n, tx.committed_len()), (5, Some(5)));
        assert_eq!(tx.inspect(), [2, 3, 0, 0, 9, 0, 0, 0]);
        assert_eq!(
            UninitWriteCursor::initialize(&mut tx, |_| true),
            Err(INVALID)
        );
        assert_eq!(tx.abort(), Err(INVALID));
        let mut empty = Tx::new();
        assert_eq!(UninitWriteCursor::initialize(&mut empty, |_| true)?, 0);
        assert_eq!(empty.inspect(), [0; 8]);
        Ok(())
    }

    #[test]
    fn abort_wipes_only_written_prefix_even_when_overrun_is_ignored() {
        for n in [0, 7, usize::MAX] {
            let mut tx = Tx::new();
            let result = UninitWriteCursor::initialize(&mut tx, |c| {
                assert_eq!(c.put_slice(&[1, 2]), Ok(()));
                if n == 0 {
                    return false;
                }
                assert_eq!(c.put_zeros(n), Err(INVALID));
                assert_eq!(c.put_u8(5), Err(INVALID));
                assert_eq!(c.put_slice(&[]), Err(INVALID));
                assert_eq!(c.overrun(), Some(n.saturating_add(2)));
                assert_eq!(c.filled_len(), 2);
                true
            });
            assert_eq!(result, Err(INVALID));
            assert_eq!(tx.committed_len(), None);
            assert_eq!(tx.inspect(), [0, 0, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee]);
            assert_eq!(tx.abort(), Ok(()));
            assert_eq!(tx.inspect(), [0; 8]);
        }
    }

    #[cfg(test)]
    #[test]
    fn panicking_writer_scrubs_before_return() {
        let mut tx = Tx::new();
        let r = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
            UninitWriteCursor::initialize(&mut tx, |c| {
                assert_eq!(c.put_u8(17), Ok(()));
                std::panic::resume_unwind(std::boxed::Box::new(()))
            })
        }));
        assert!(r.is_err());
        assert_eq!(tx.committed_len(), None);
        assert_eq!(tx.inspect(), [0, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee]);
        assert_eq!(tx.abort(), Ok(()));
    }

    #[cfg(test)]
    mod rx {
        use super::*;
        use core::cell::Cell;
        use core::sync::atomic::{AtomicU32, Ordering};

        struct AuditRxLoan<'a> {
            bytes: &'a [u8; 8],
            returns: &'a mut u32,
        }

        // SAFETY: The shared array borrow keeps its backing stable, readable, and immutable across threads; Drop writes only the disjoint counter.
        unsafe impl RxSlotRegion for AuditRxLoan<'_> {
            fn descriptor(&self) -> &RegionDescriptor {
                const SLOT: RegionDescriptor = RegionDescriptor::from_spec(RegionSpec {
                    backing: 1,
                    mapping: 1,
                    generation: 1,
                    offset: 0,
                    slots: 1,
                    slot_len: 8,
                    stride: 8,
                    align: PowerOfTwoAlign::new(1).unwrap(),
                });
                &SLOT
            }

            fn slot(&self) -> u32 {
                0
            }

            fn payload(&self) -> Option<&[u8]> {
                Some(self.bytes)
            }
        }

        impl Drop for AuditRxLoan<'_> {
            fn drop(&mut self) {
                *self.returns = self.returns.wrapping_add(1);
            }
        }

        fn check_return(bytes: &[u8; 8]) -> Result<(), RefusalCode> {
            let mut returns = 0;
            let loan = AuditRxLoan {
                bytes,
                returns: &mut returns,
            };
            let pin = SharedRxPin::try_new(loan).map_err(|(e, _)| e)?;
            assert_eq!(pin.payload(), Some(&b"readOnly"[..]));
            drop(pin);
            assert_eq!(returns, 1);
            Ok(())
        }

        #[test]
        fn audit_loan_returns_once() -> Result<(), RefusalCode> {
            check_return(b"readOnly")
        }

        struct Rx<'a> {
            bytes: Option<&'static [u8]>,
            reads: Cell<usize>,
            returns: &'a AtomicU32,
        }
        // SAFETY: Moving the handle preserves the immutable static backing, and its separate return counter is the only drop target.
        unsafe impl RxSlotRegion for Rx<'_> {
            fn descriptor(&self) -> &RegionDescriptor {
                &REGION
            }
            fn slot(&self) -> u32 {
                0
            }
            fn payload(&self) -> Option<&[u8]> {
                self.reads.set(self.reads.get().wrapping_add(1));
                self.bytes
            }
        }
        impl Drop for Rx<'_> {
            fn drop(&mut self) {
                self.returns.fetch_add(1, Ordering::Relaxed);
            }
        }

        #[test]
        fn read_only_loan_moves_without_reborrowing_handle() -> Result<(), RefusalCode> {
            let returns = AtomicU32::new(0);
            let rx = |bytes| Rx {
                bytes,
                reads: Cell::new(0),
                returns: &returns,
            };
            for bytes in [None, RO.0.get(..0), RO.0.get(..8)] {
                let pin = SharedRxPin::try_new(rx(bytes)).map_err(|(e, _)| e)?;
                std::thread::scope(|s| {
                    s.spawn(|| assert_eq!(pin.payload(), bytes));
                    s.spawn(|| assert_eq!(pin.payload(), bytes));
                    let mut tx = Tx::new();
                    assert_eq!(
                        UninitWriteCursor::initialize(&mut tx, |c| c
                            .put_slice(b"12345678")
                            .is_ok()),
                        Ok(8)
                    );
                    assert_eq!(tx.inspect(), *b"12345678");
                    assert!(!std::format!("{pin:?}").contains("97, 98"));
                });
                let loan = pin.into_loan();
                assert_eq!(loan.reads.get(), 1);
                drop(loan);
            }
            assert_eq!(returns.load(Ordering::Relaxed), 3);
            let pin = SharedRxPin::try_new(rx(RO.0.get(..8))).map_err(|(e, _)| e)?;
            std::thread::scope(|s| {
                s.spawn(move || drop(pin));
            });
            assert_eq!(returns.load(Ordering::Relaxed), 4);
            // The returned handle is still owned by the caller on refusal.
            let result = SharedRxPin::try_new(rx(Some(&RO.0)));
            assert_eq!(result.as_ref().err().map(|(e, _)| *e), Some(INVALID));
            assert_eq!(returns.load(Ordering::Relaxed), 4);
            drop(result);
            assert_eq!(returns.load(Ordering::Relaxed), 5);
            assert_eq!(&RO.0, b"abcdefghABCDEFGH");
            Ok(())
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    fn kani_region_geometry_no_overflow() {
        let Some(align) = PowerOfTwoAlign::new(kani::any()) else {
            return;
        };
        let d = RegionDescriptor {
            slots: kani::any(),
            stride: kani::any(),
            align,
            offset: kani::any(),
            slot_len: kani::any(),
            ..REGION
        }
        .with_line(PowerOfTwoAlign::new(kani::any()));
        let valid = d.is_geometry_valid();
        assert_eq!(d.validate_geometry().is_ok(), valid);
        if valid {
            // Match the operand order of checked_mul, but compute the exact product
            // in a wider type. A power of two divides x iff its low bits are clear.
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
    fn kani_uninit_cursor_bounds_and_wipe() {
        let mut tx = Tx::new();
        let n: usize = kani::any();
        let accept: bool = kani::any();
        let r = UninitWriteCursor::initialize(&mut tx, |c| {
            assert!(c.put_u8(9).is_ok());
            assert_eq!(c.put_zeros(n).is_ok(), n <= 7);
            assert!(c.filled_len() <= 8);
            if n > 7 {
                assert!(c.put_u8(1).is_err());
            }
            accept
        });
        let ok = match r {
            Ok(len) => {
                assert!(tx.committed);
                assert_eq!(tx.written, len);
                true
            }
            Err(_) => {
                assert!(!tx.committed);
                false
            }
        };
        assert_eq!(ok, accept && n <= 7);
        let bytes = tx.inspect();
        for (i, b) in bytes.iter().enumerate() {
            let expected = if ok {
                if i == 0 {
                    9
                } else {
                    0
                }
            } else if i == 0 || (n <= 7 && i <= n) {
                0
            } else {
                0xee
            };
            assert_eq!(*b, expected);
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(12)]
    fn kani_verified_raw_span_bounds() {
        let Some(align8) = PowerOfTwoAlign::new(8) else {
            return;
        };
        let Some(align1) = PowerOfTwoAlign::new(1) else {
            return;
        };
        match kani::any::<u8>() {
            0 => {
                // 2-slot aligned grant: bounds, null-empty, and required_align (4 or 8 + typed u64 read).
                let Ok(g) = grant(REGION, 0, 16) else {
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
                let valid = slot < 2
                    && within <= 8
                    && len <= 8 - within
                    && within % align_bytes == 0
                    && (if null {
                        len == 0
                    } else {
                        off == (slot as usize) * 8 + within
                    });
                let accepted = match span(&g, offset, len, slot, within, req) {
                    Ok(bytes) => {
                        assert_eq!(bytes.as_ptr().addr() % align_bytes, 0);
                        if req8 && len == 8 {
                            // SAFETY: `span` proved 8 initialized readable bytes aligned to 8 bytes.
                            let _word = unsafe { core::ptr::read(bytes.as_ptr().cast::<u64>()) };
                        }
                        true
                    }
                    Err(_) => false,
                };
                assert_eq!(accepted, valid);
            }
            _ => {
                // Odd 71-byte single-slot extent: all offsets/lengths up to 80.
                let backing = [0u8; 71];
                let Ok(desc) = RegionDescriptor::try_local_aligned(1, 71, align1) else {
                    assert!(false);
                    return;
                };
                let base = NonNull::from(&backing).cast::<u8>();
                // SAFETY: `backing` is a live initialized 71-byte array matching `desc`.
                let Ok(g) = (unsafe { ForeignReadGrant::new_attested(desc, base, 71) }) else {
                    assert!(false);
                    return;
                };
                let within: usize = kani::any();
                let len: usize = kani::any();
                kani::assume(within <= 80);
                kani::assume(len <= 80);
                let ptr = if within <= 71 {
                    base.as_ptr().cast_const().wrapping_add(within)
                } else {
                    base.as_ptr().cast_const()
                };
                // SAFETY: Candidate pointer derives from `base`; `from_foreign_ro` rejects out-of-bounds spans.
                let res =
                    unsafe { VerifiedRawSpan::from_foreign_ro(&g, ptr, len, 0, within, align1) };
                let valid = within <= 71 && len <= 71 - within;
                let ok = match res {
                    Ok(view) => {
                        assert_eq!(view.as_bytes().len(), len);
                        true
                    }
                    Err(_) => false,
                };
                assert_eq!(ok, valid);
            }
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(12)]
    fn guard_ub3_uninit_cursor_initializes_full_slot() {
        let mut tx = Tx::new_uninit();
        let n: usize = kani::any();
        kani::assume(n <= 8);
        let res = UninitWriteCursor::initialize(&mut tx, |c| {
            let ok = c.put_zeros(n).is_ok();
            assert!(ok);
            true
        });
        match res {
            Ok(len) => {
                assert_eq!(len, n);
                assert!(tx.committed);
                assert_eq!(tx.written, n);
            }
            Err(_) => assert!(false),
        }
        // Under `-Z uninit-checks`, reading every byte proves all 8 bytes were initialized.
        for cell in &tx.data {
            // SAFETY: `UninitWriteCursor::initialize` initialized `0..n` and zero-filled `n..8`.
            let byte = unsafe { cell.assume_init() };
            assert_eq!(byte, 0);
        }
    }
}
