// SPDX-License-Identifier: Apache-2.0
//! Pure value-level target geometry, checked width/endian helpers, native ABI
//! agreement and capacity profiles (`UPProtocol.Spec.Platform.Arch`).
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Platform.Arch`, `UPProtocol.Spec.Platform.Capacity`
//! - **Proof bridge:** `UpCorePlatform.Arch`, `UpCorePlatform.Capacity`, `UpCorePlatform.Abi`
//! - **Bare-metal ELF probes:** `elf:audit_platform`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, 100% Sans-I/O,
//!   zero division/modulo, explicit endianness and alignment checks.
//!
//! This module is 100% Sans-I/O: it performs no clock reads, entropy draws,
//! atomic synchronization, pointer dereferences or memory allocation.

#[cfg(not(any(target_pointer_width = "32", target_pointer_width = "64")))]
compile_error!("up-core supports only 32-bit and 64-bit pointer widths");

use crate::wire::UpNativeLayout;

/// Exclusive upper bound of a 48-bit unsigned integer (`2^48`).
const U48_LIMIT: u64 = 0x0001_0000_0000_0000;

/// Pointer width of a deployment target (`UPProtocol.Platform.WordWidth`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub enum WordWidth {
    /// 32-bit target (`usize` is 32 bits).
    Bits32,
    /// 64-bit target (`usize` is 64 bits).
    Bits64,
}

impl WordWidth {
    /// Pointer width in bits (`32` or `64`).
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            WordWidth::Bits32 => 32,
            WordWidth::Bits64 => 64,
        }
    }

    /// Inclusive maximum address (`2^W - 1`).
    #[must_use]
    pub const fn address_max(self) -> u64 {
        match self {
            WordWidth::Bits32 => 0xFFFF_FFFF,
            WordWidth::Bits64 => 0xFFFF_FFFF_FFFF_FFFF,
        }
    }

    /// Inclusive maximum Rust single-object byte extent (`2^(W - 1) - 1`, signed `isize::MAX`).
    #[must_use]
    pub const fn object_max(self) -> u64 {
        match self {
            WordWidth::Bits32 => 0x7FFF_FFFF,
            WordWidth::Bits64 => 0x7FFF_FFFF_FFFF_FFFF,
        }
    }

    /// Maximum representable power-of-two alignment (`2^(W - 1)`).
    #[must_use]
    pub const fn alignment_max(self) -> u64 {
        match self {
            WordWidth::Bits32 => 0x8000_0000,
            WordWidth::Bits64 => 0x8000_0000_0000_0000,
        }
    }

    const fn same(self, other: Self) -> bool {
        matches!(
            (self, other),
            (WordWidth::Bits32, WordWidth::Bits32) | (WordWidth::Bits64, WordWidth::Bits64)
        )
    }
}

/// Byte order of a target or wire representation (`UPProtocol.Platform.Endian`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub enum Endian {
    /// Least-significant byte first.
    Little,
    /// Most-significant byte first.
    Big,
}

impl Endian {
    /// Convert a boolean little-endian indicator (such as `UpNativeLayout::LITTLE_ENDIAN`).
    #[must_use = "use the declared byte order"]
    pub const fn from_little_endian(little_endian: bool) -> Self {
        if little_endian {
            Endian::Little
        } else {
            Endian::Big
        }
    }

    /// True iff little-endian.
    #[must_use]
    pub const fn is_little(self) -> bool {
        matches!(self, Endian::Little)
    }

    const fn same(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Endian::Little, Endian::Little) | (Endian::Big, Endian::Big)
        )
    }
}

#[cfg(target_pointer_width = "32")]
const HOST_WIDTH: WordWidth = WordWidth::Bits32;
#[cfg(target_pointer_width = "64")]
const HOST_WIDTH: WordWidth = WordWidth::Bits64;

#[cfg(target_endian = "little")]
const HOST_ENDIAN: Endian = Endian::Little;
#[cfg(target_endian = "big")]
const HOST_ENDIAN: Endian = Endian::Big;

/// Pure compilation/deployment target ABI profile (`width` + `endian`).
/// Supplies no fabricated page size, cache-line stride, or atomic capability.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct TargetProfile {
    /// Target pointer width.
    pub width: WordWidth,
    /// Target native byte order.
    pub endian: Endian,
}

impl TargetProfile {
    /// Compilation target profile (including cross-compilation). Pass explicitly at boundaries.
    pub const HOST: Self = Self {
        width: HOST_WIDTH,
        endian: HOST_ENDIAN,
    };
}

/// Validated nonzero power-of-two byte alignment (`1, 2, 4, ..., 2^31`).
/// Zero and non-power-of-two alignments (e.g. `3`) are unrepresentable.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct PowerOfTwoAlign(u32);

impl PowerOfTwoAlign {
    /// Byte alignment of `1` (no alignment restriction; default for serialized formats).
    pub const ONE: Self = Self(1);

    /// Accept `n` iff `n != 0` and `(n & (n - 1)) == 0`.
    #[must_use]
    pub const fn new(n: u32) -> Option<Self> {
        if n != 0 && (n & n.wrapping_sub(1)) == 0 {
            Some(Self(n))
        } else {
            None
        }
    }

    /// The validated alignment in bytes.
    #[must_use]
    pub const fn bytes(self) -> u32 {
        self.0
    }

    /// True iff `(base + off) % self.bytes() == 0` in mathematical integers,
    /// computed via low-bit residues without division or 128-bit overflow
    /// (since `mask <= 2^31 - 1`, `(base & mask) + (off & mask) <= 2^32 - 2`).
    /// Check address-space extent separately with [`extent_fits`].
    #[must_use]
    pub const fn sum_is_aligned_u64(self, base: u64, off: u64) -> bool {
        let mask = (self.0 as u64).wrapping_sub(1);
        ((base & mask).wrapping_add(off & mask) & mask) == 0
    }

    /// Checked round-up of `n` to the next multiple of `self.bytes()`, or `None` on overflow.
    #[must_use]
    pub const fn round_up_u64(self, n: u64) -> Option<u64> {
        let mask = (self.0 as u64).wrapping_sub(1);
        match n.checked_add(mask) {
            Some(stop) => Some(stop.wrapping_sub(stop & mask)),
            None => None,
        }
    }

    /// Checked round-up of `n` (`usize`) to the next multiple of `self.bytes()`, or `None` on overflow.
    #[must_use]
    pub const fn round_up_usize(self, n: usize) -> Option<usize> {
        let mask = u32_to_usize(self.0.wrapping_sub(1));
        match n.checked_add(mask) {
            Some(stop) => Some(stop.wrapping_sub(stop & mask)),
            None => None,
        }
    }
}

/// Checked narrowing `u64 -> usize`; returns `None` before truncation on 32-bit targets.
#[must_use]
pub const fn u64_to_usize(n: u64) -> Option<usize> {
    if (n as usize) as u64 == n {
        Some(n as usize)
    } else {
        None
    }
}

/// Checked narrowing `usize -> u32`; returns `None` before truncation on 64-bit targets.
#[must_use]
pub const fn usize_to_u32(n: usize) -> Option<u32> {
    if n <= 0xFFFF_FFFF {
        Some(n as u32)
    } else {
        None
    }
}

/// Exact widening `u32 -> usize` on admitted 32-bit and 64-bit targets.
#[must_use]
pub const fn u32_to_usize(n: u32) -> usize {
    n as usize
}

/// Exact widening `usize -> u64` on admitted 32-bit and 64-bit targets.
#[must_use]
pub const fn usize_to_u64(n: usize) -> u64 {
    n as u64
}

/// Pure address-space and Rust single-object extent check (`UPProtocol.Spec.Basics.Startup.TargetLayout`).
///
/// Checks `0 < base <= address_max`, `bytes <= object_max`, and for nonempty extents
/// (`bytes > 0`), `bytes - 1 <= address_max - base` (allowing exclusive
/// mathematical end `base + bytes == 2^W`; stricter consumers such as iceoryx2 enforce
/// `base + last <= address_max` separately). Confers no mapping or provenance.
#[must_use]
pub const fn extent_fits(w: WordWidth, base: u64, bytes: u64) -> bool {
    let addr_max = w.address_max();
    let obj_max = w.object_max();
    if base == 0 || base > addr_max || bytes > obj_max {
        return false;
    }
    if bytes == 0 {
        return true;
    }
    bytes.wrapping_sub(1) <= addr_max.wrapping_sub(base)
}

/// Read an explicit-endian `u16` at byte offset `offset`, or `None` if out of bounds.
#[must_use]
pub fn read_u16(order: Endian, src: &[u8], offset: usize) -> Option<u16> {
    let Some(stop) = offset.checked_add(2) else {
        return None;
    };
    if stop > src.len() {
        return None;
    }
    let (Some(&b0), Some(&b1)) = (src.get(offset), src.get(offset.wrapping_add(1))) else {
        return None;
    };
    match order {
        Endian::Little => Some(u16::from_le_bytes([b0, b1])),
        Endian::Big => Some(u16::from_be_bytes([b0, b1])),
    }
}

/// Read an explicit-endian `u32` at byte offset `offset`, or `None` if out of bounds.
#[must_use]
pub fn read_u32(order: Endian, src: &[u8], offset: usize) -> Option<u32> {
    let Some(stop) = offset.checked_add(4) else {
        return None;
    };
    if stop > src.len() {
        return None;
    }
    let (Some(&b0), Some(&b1), Some(&b2), Some(&b3)) = (
        src.get(offset),
        src.get(offset.wrapping_add(1)),
        src.get(offset.wrapping_add(2)),
        src.get(offset.wrapping_add(3)),
    ) else {
        return None;
    };
    match order {
        Endian::Little => Some(u32::from_le_bytes([b0, b1, b2, b3])),
        Endian::Big => Some(u32::from_be_bytes([b0, b1, b2, b3])),
    }
}

/// Read an explicit-endian 48-bit unsigned integer into the low 48 bits of `u64`.
#[must_use]
pub fn read_u48(order: Endian, src: &[u8], offset: usize) -> Option<u64> {
    let Some(stop) = offset.checked_add(6) else {
        return None;
    };
    if stop > src.len() {
        return None;
    }
    let Some(&b0) = src.get(offset) else {
        return None;
    };
    let Some(&b1) = src.get(offset.wrapping_add(1)) else {
        return None;
    };
    let Some(&b2) = src.get(offset.wrapping_add(2)) else {
        return None;
    };
    let Some(&b3) = src.get(offset.wrapping_add(3)) else {
        return None;
    };
    let Some(&b4) = src.get(offset.wrapping_add(4)) else {
        return None;
    };
    let Some(&b5) = src.get(offset.wrapping_add(5)) else {
        return None;
    };
    match order {
        Endian::Little => Some(u64::from_le_bytes([b0, b1, b2, b3, b4, b5, 0, 0])),
        Endian::Big => Some(u64::from_be_bytes([0, 0, b0, b1, b2, b3, b4, b5])),
    }
}

/// Read an explicit-endian `u64` at byte offset `offset`, or `None` if out of bounds.
#[must_use]
pub fn read_u64(order: Endian, src: &[u8], offset: usize) -> Option<u64> {
    let Some(stop) = offset.checked_add(8) else {
        return None;
    };
    if stop > src.len() {
        return None;
    }
    let Some(&b0) = src.get(offset) else {
        return None;
    };
    let Some(&b1) = src.get(offset.wrapping_add(1)) else {
        return None;
    };
    let Some(&b2) = src.get(offset.wrapping_add(2)) else {
        return None;
    };
    let Some(&b3) = src.get(offset.wrapping_add(3)) else {
        return None;
    };
    let Some(&b4) = src.get(offset.wrapping_add(4)) else {
        return None;
    };
    let Some(&b5) = src.get(offset.wrapping_add(5)) else {
        return None;
    };
    let Some(&b6) = src.get(offset.wrapping_add(6)) else {
        return None;
    };
    let Some(&b7) = src.get(offset.wrapping_add(7)) else {
        return None;
    };
    match order {
        Endian::Little => Some(u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7])),
        Endian::Big => Some(u64::from_be_bytes([b0, b1, b2, b3, b4, b5, b6, b7])),
    }
}

/// Write an explicit-endian `u16` at `offset`; returns `false` leaving `dst` untouched if out of bounds.
#[must_use]
pub fn write_u16(order: Endian, dst: &mut [u8], offset: usize, n: u16) -> bool {
    let bytes = match order {
        Endian::Little => n.to_le_bytes(),
        Endian::Big => n.to_be_bytes(),
    };
    crate::transport::copy_into(dst, offset, &bytes)
}

/// Write an explicit-endian `u32` at `offset`; returns `false` leaving `dst` untouched if out of bounds.
#[must_use]
pub fn write_u32(order: Endian, dst: &mut [u8], offset: usize, n: u32) -> bool {
    let bytes = match order {
        Endian::Little => n.to_le_bytes(),
        Endian::Big => n.to_be_bytes(),
    };
    crate::transport::copy_into(dst, offset, &bytes)
}

/// Write an explicit-endian 48-bit unsigned integer at `offset`.
/// Rejects `n >= 2^48` or out-of-bounds offset with `false`, leaving `dst` untouched.
#[must_use]
pub fn write_u48(order: Endian, dst: &mut [u8], offset: usize, n: u64) -> bool {
    if n >= U48_LIMIT {
        return false;
    }
    let raw = match order {
        Endian::Little => n.to_le_bytes(),
        Endian::Big => n.to_be_bytes(),
    };
    let bytes = match order {
        Endian::Little => [raw[0], raw[1], raw[2], raw[3], raw[4], raw[5]],
        Endian::Big => [raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]],
    };
    crate::transport::copy_into(dst, offset, &bytes)
}

/// Write an explicit-endian `u64` at `offset`; returns `false` leaving `dst` untouched if out of bounds.
#[must_use]
pub fn write_u64(order: Endian, dst: &mut [u8], offset: usize, n: u64) -> bool {
    let bytes = match order {
        Endian::Little => n.to_le_bytes(),
        Endian::Big => n.to_be_bytes(),
    };
    crate::transport::copy_into(dst, offset, &bytes)
}

const fn same_opt_u64(left: Option<u64>, right: Option<u64>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Neutral native ABI descriptor closing the unchecked `UpNativeLayout::LITTLE_ENDIAN`
/// gap in `wire::layout_admits`.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct NativeAbiDescriptor {
    /// Registered layout identifier (must be nonzero).
    pub layout_id: u32,
    /// Layout generation (must be nonzero).
    pub generation: u32,
    /// Total layout size in bytes (a multiple of `align`; `0` permitted for ZSTs).
    pub size_bytes: u32,
    /// Initialized byte extent (must equal `size_bytes` for admission).
    pub initialized_bytes: u32,
    /// Power-of-two layout alignment.
    pub align: PowerOfTwoAlign,
    /// Byte order declared by the layout (checked against target at `admits_on`).
    pub endian: Endian,
    /// Pointer width of the build producing this descriptor.
    pub width: WordWidth,
    /// Optional deployment ABI fingerprint (`Some(0)` is refused).
    pub native_abi: Option<u64>,
}

impl NativeAbiDescriptor {
    /// Construct and validate from [`UpNativeLayout`] constants, deriving `endian` from
    /// `L::LITTLE_ENDIAN` (never silently copying `target.endian`) and `width` from `target.width`.
    ///
    /// Returns `None` on zero ID/generation, `u32` overflow on `SIZE`/`INITIALIZED`/`ALIGN`,
    /// partial initialization (`INITIALIZED != SIZE`), non-power-of-two alignment, unaligned size,
    /// or `Some(0)` ABI tag. Zero-sized types (`SIZE == 0` and `INITIALIZED == 0`) are admitted.
    #[must_use]
    pub const fn from_layout<L: UpNativeLayout>(
        target: TargetProfile,
        native_abi: Option<u64>,
    ) -> Option<Self> {
        if L::LAYOUT_ID == 0 || L::GENERATION == 0 {
            return None;
        }
        let Some(size_bytes) = usize_to_u32(L::SIZE) else {
            return None;
        };
        let Some(initialized_bytes) = usize_to_u32(L::INITIALIZED) else {
            return None;
        };
        if initialized_bytes != size_bytes {
            return None;
        }
        let Some(align_u32) = usize_to_u32(L::ALIGN) else {
            return None;
        };
        let Some(align) = PowerOfTwoAlign::new(align_u32) else {
            return None;
        };
        let align_mask = align.bytes().wrapping_sub(1);
        if (size_bytes & align_mask) != 0 {
            return None;
        }
        if same_opt_u64(native_abi, Some(0)) {
            return None;
        }
        Some(Self {
            layout_id: L::LAYOUT_ID,
            generation: L::GENERATION,
            size_bytes,
            initialized_bytes,
            align,
            endian: Endian::from_little_endian(L::LITTLE_ENDIAN),
            width: target.width,
            native_abi,
        })
    }

    /// Full pure admission predicate on `target`: nonzero ID/generation, full initialization
    /// (`initialized_bytes == size_bytes`, admitting `0` for ZSTs), `size_bytes % align == 0`,
    /// fits `slot_len` and `target.width.object_max()`, exact width and endian match, alignment
    /// within target/slot/route caps, and no `Some(0)` ABI tag.
    #[must_use]
    pub const fn admits_on(
        &self,
        target: TargetProfile,
        slot_len: u64,
        slot_align: PowerOfTwoAlign,
        route_cap: PowerOfTwoAlign,
    ) -> bool {
        if self.layout_id == 0 || self.generation == 0 {
            return false;
        }
        if self.initialized_bytes != self.size_bytes {
            return false;
        }
        let align_mask = self.align.bytes().wrapping_sub(1);
        if (self.size_bytes & align_mask) != 0 {
            return false;
        }
        let size_u64 = self.size_bytes as u64;
        if size_u64 > slot_len || size_u64 > target.width.object_max() {
            return false;
        }
        if !self.width.same(target.width) || !self.endian.same(target.endian) {
            return false;
        }
        let align_u64 = self.align.bytes() as u64;
        if align_u64 > target.width.alignment_max()
            || self.align.bytes() > slot_align.bytes()
            || self.align.bytes() > route_cap.bytes()
        {
            return false;
        }
        !same_opt_u64(self.native_abi, Some(0))
    }

    /// Exact field-for-field agreement against an independently obtained peer descriptor.
    #[must_use]
    pub const fn agrees(&self, peer: &Self) -> bool {
        self.layout_id == peer.layout_id
            && self.generation == peer.generation
            && self.size_bytes == peer.size_bytes
            && self.initialized_bytes == peer.initialized_bytes
            && self.align.bytes() == peer.align.bytes()
            && self.endian.same(peer.endian)
            && self.width.same(peer.width)
            && same_opt_u64(self.native_abi, peer.native_abi)
    }
}

/// Explicit deployment capacity profile recording actual const dimensions.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct CapacityProfile {
    /// Owned token buffer capacity (`0` disables inline tokens).
    pub token: u32,
    /// Owned traceparent buffer capacity.
    pub trace: u32,
    /// Number of physical slots (`0` iff `slot_bytes == 0`).
    pub slots: u32,
    /// Per-slot byte extent (`0` iff `slots == 0`).
    pub slot_bytes: u32,
    /// Maximum registered listeners.
    pub listeners: u32,
    /// Maximum waiter slab entries.
    pub waiters: u32,
    /// Declared worst-case stack budget in bytes (must be positive).
    pub stack_bytes: u32,
}

impl CapacityProfile {
    /// Pure arithmetic feasibility check on `target`: positive stack, paired slot dimensions,
    /// checked products and sums within `target.width.object_max()`.
    /// Separate linked-image ELF probes verify concrete monomorphized stacks.
    #[must_use]
    pub const fn fits_on(&self, target: TargetProfile) -> bool {
        if self.stack_bytes == 0 || (self.slots == 0) != (self.slot_bytes == 0) {
            return false;
        }
        let obj_max = target.width.object_max();
        let token = self.token as u64;
        let trace = self.trace as u64;
        let slots = self.slots as u64;
        let slot_bytes = self.slot_bytes as u64;
        let stack = self.stack_bytes as u64;
        let listeners = self.listeners as u64;
        let waiters = self.waiters as u64;
        if token > obj_max
            || trace > obj_max
            || slots > obj_max
            || slot_bytes > obj_max
            || stack > obj_max
            || listeners > obj_max
            || waiters > obj_max
        {
            return false;
        }
        let Some(text_sum) = token.checked_add(trace) else {
            return false;
        };
        if text_sum > obj_max {
            return false;
        }
        let Some(arena_bytes) = slots.checked_mul(slot_bytes) else {
            return false;
        };
        arena_bytes <= obj_max
    }
}
