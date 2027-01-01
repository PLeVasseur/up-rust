// SPDX-License-Identifier: Apache-2.0
//! Zero-sized power-of-two hardware alignment markers, [`PowerOfTwoAlign`] constants, and
//! [`CacheAligned`] padding wrappers for bare-metal MPU/DMA/cache-line placement.
#![forbid(unsafe_code)]

use core::fmt;
use core::ops::{Deref, DerefMut};
use up_core::platform::PowerOfTwoAlign;

/// Validated 1-byte [`PowerOfTwoAlign`] constant (byte alignment without realignment padding).
pub const ALIGN_1: PowerOfTwoAlign = PowerOfTwoAlign::ONE;
/// Validated 4-byte [`PowerOfTwoAlign`] constant (32-bit word alignment).
pub const ALIGN_4: PowerOfTwoAlign = PowerOfTwoAlign::new(4).unwrap();
/// Validated 8-byte [`PowerOfTwoAlign`] constant (64-bit / doubleword payload alignment).
pub const ALIGN_8: PowerOfTwoAlign = PowerOfTwoAlign::new(8).unwrap();
/// Validated 16-byte [`PowerOfTwoAlign`] constant (128-bit bus / SIMD / LoLa base alignment).
pub const ALIGN_16: PowerOfTwoAlign = PowerOfTwoAlign::new(16).unwrap();
/// Validated 32-byte [`PowerOfTwoAlign`] constant (Cortex-M7 D-cache / ARMv8-M & PMSAv8 MPU granule).
pub const ALIGN_32: PowerOfTwoAlign = PowerOfTwoAlign::new(32).unwrap();
/// Validated 64-byte [`PowerOfTwoAlign`] constant (Cortex-R52 / Cortex-A55 / x86_64 cache line).
pub const ALIGN_64: PowerOfTwoAlign = PowerOfTwoAlign::new(64).unwrap();
/// Validated 128-byte [`PowerOfTwoAlign`] constant (AArch64 / big-cluster cache line & DMA granule).
pub const ALIGN_128: PowerOfTwoAlign = PowerOfTwoAlign::new(128).unwrap();

mod sealed {
    pub trait Sealed {}
}

/// Sealed trait for validated power-of-two hardware/cache-line alignment markers.
///
/// Implemented only for [`Align1`], [`Align4`], [`Align8`], [`Align16`], [`Align32`], [`Align64`],
/// and [`Align128`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a valid `Alignment` marker",
    note = "use one of the sealed power-of-two markers: `Align1`, `Align4`, `Align8`, `Align16`, `Align32`, `Align64`, or `Align128`"
)]
pub trait Alignment: sealed::Sealed + Copy + Default + fmt::Debug + Send + Sync + 'static {
    /// Alignment in bytes (`1`, `4`, `8`, `16`, `32`, `64`, or `128`).
    const BYTES: usize;

    /// Validated [`PowerOfTwoAlign`] matching [`Self::BYTES`].
    const POWER_OF_TWO: PowerOfTwoAlign;

    /// Zero-sized marker value usable in `const` constructors without a zero-length array field.
    const MARKER: Self;
}

macro_rules! define_align_markers {
    ($($(#[$meta:meta])* $name:ident => $bytes:literal, $const_align:ident, $sample:ty;)+) => {
        $(
            $(#[$meta])*
            #[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
            #[repr(C, align($bytes))]
            pub struct $name;

            impl sealed::Sealed for $name {}
            impl Alignment for $name {
                const BYTES: usize = $bytes;
                const POWER_OF_TWO: PowerOfTwoAlign = $const_align;
                const MARKER: Self = $name;
            }

            const _: () = {
                assert!(core::mem::size_of::<$name>() == 0);
                assert!(core::mem::align_of::<$name>() == $bytes);
                assert!(core::mem::offset_of!(CacheAligned<$sample, $name>, value) == 0);
                assert!(core::mem::align_of::<CacheAligned<$sample, $name>>() == $bytes);
                assert!(core::mem::size_of::<CacheAligned<$sample, $name>>() == $bytes);
                assert!($const_align.bytes() == $bytes);
            };
        )+
    };
}

define_align_markers! {
    /// Zero-sized 1-byte alignment marker (unpadded stack placement without realignment overhead).
    Align1 => 1, ALIGN_1, u8;
    /// Zero-sized 4-byte alignment marker (minimal 32-bit word alignment without cache-line padding).
    Align4 => 4, ALIGN_4, u32;
    /// Zero-sized 8-byte alignment marker (64-bit / doubleword payload alignment).
    Align8 => 8, ALIGN_8, u64;
    /// Zero-sized 16-byte alignment marker (128-bit bus / SIMD / LoLa base alignment).
    Align16 => 16, ALIGN_16, u32;
    /// Zero-sized 32-byte alignment marker (Cortex-M7 D-cache line / ARMv8-M & PMSAv8 MPU granule).
    Align32 => 32, ALIGN_32, u32;
    /// Zero-sized 64-byte alignment marker (Cortex-R52 / Cortex-A55 / x86_64 cache line).
    Align64 => 64, ALIGN_64, u32;
    /// Zero-sized 128-byte alignment marker (AArch64 / big-cluster cache line & DMA burst granule).
    Align128 => 128, ALIGN_128, u32;
}

/// `#[repr(C)]` wrapper guaranteeing at least `A::BYTES` alignment with `value` at byte offset `0`.
///
/// The zero-sized `[A; 0]` prefix enforces `align_of::<Self>() >= A::BYTES` and pads
/// `size_of::<Self>()` to a multiple of `align_of::<Self>()`, preventing false sharing between
/// adjacent fields or static channels on multicore SoCs while keeping all-zero values in `.bss`.
#[must_use]
#[repr(C)]
pub struct CacheAligned<T, A: Alignment = Align64> {
    _align: [A; 0],
    value: T,
}

impl<T, A: Alignment> CacheAligned<T, A> {
    /// Wrap `value` with at least `A::BYTES` alignment.
    pub const fn new(value: T) -> Self {
        Self { _align: [], value }
    }

    /// Borrow the aligned inner value in `const` contexts (non-`const` callers may also use `Deref`).
    #[must_use]
    pub const fn as_inner(&self) -> &T {
        &self.value
    }

    /// Mutably borrow the aligned inner value in `const` contexts (non-`const` callers may also use `DerefMut`).
    #[must_use]
    pub const fn as_inner_mut(&mut self) -> &mut T {
        &mut self.value
    }

    /// Unwrap the aligned inner value.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }

    /// Guaranteed alignment in bytes conferred by marker `A`.
    #[must_use]
    pub const fn align_bytes() -> usize {
        A::BYTES
    }
}

impl<T: Default, A: Alignment> Default for CacheAligned<T, A> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Copy, A: Alignment> Copy for CacheAligned<T, A> {}

impl<T: Clone, A: Alignment> Clone for CacheAligned<T, A> {
    fn clone(&self) -> Self {
        Self::new(self.value.clone())
    }
}

impl<T: PartialEq, A: Alignment> PartialEq for CacheAligned<T, A> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T: Eq, A: Alignment> Eq for CacheAligned<T, A> {}

impl<T, A: Alignment> Deref for CacheAligned<T, A> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T, A: Alignment> DerefMut for CacheAligned<T, A> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T, A: Alignment> AsRef<T> for CacheAligned<T, A> {
    fn as_ref(&self) -> &T {
        &self.value
    }
}

impl<T, A: Alignment> AsMut<T> for CacheAligned<T, A> {
    fn as_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: fmt::Debug, A: Alignment> fmt::Debug for CacheAligned<T, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CacheAligned")
            .field("align", &A::BYTES)
            .field("value", &self.value)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::SeqLockCopy;

    #[test]
    fn cache_aligned_enforces_marker_alignment_and_zero_offset() {
        use core::mem::{align_of, offset_of, size_of};
        assert_eq!(size_of::<Align1>(), 0);
        assert_eq!(align_of::<Align1>(), 1);
        assert_eq!(size_of::<Align4>(), 0);
        assert_eq!(align_of::<Align4>(), 4);
        assert_eq!(size_of::<Align8>(), 0);
        assert_eq!(align_of::<Align8>(), 8);
        assert_eq!(size_of::<Align16>(), 0);
        assert_eq!(align_of::<Align16>(), 16);
        assert_eq!(size_of::<Align32>(), 0);
        assert_eq!(align_of::<Align32>(), 32);
        assert_eq!(size_of::<Align64>(), 0);
        assert_eq!(align_of::<Align64>(), 64);
        assert_eq!(size_of::<Align128>(), 0);
        assert_eq!(align_of::<Align128>(), 128);

        assert_eq!(align_of::<CacheAligned<[u8; 7], Align1>>(), 1);
        assert_eq!(size_of::<CacheAligned<[u8; 7], Align1>>(), 7);
        assert_eq!(align_of::<CacheAligned<SeqLockCopy<16>, Align32>>(), 32);
        assert_eq!(align_of::<CacheAligned<SeqLockCopy<16>, Align64>>(), 64);
        assert_eq!(align_of::<CacheAligned<SeqLockCopy<16>, Align128>>(), 128);
        assert_eq!(offset_of!(CacheAligned<SeqLockCopy<16>, Align64>, value), 0);

        let mut cell: CacheAligned<u32, Align64> = CacheAligned::new(7);
        assert_eq!(CacheAligned::<u32, Align64>::align_bytes(), 64);
        assert_eq!(*cell, 7);
        *cell = 11;
        assert_eq!(*cell.as_inner(), 11);
        *cell.as_inner_mut() = 13;
        assert_eq!(cell.into_inner(), 13);
    }
}
