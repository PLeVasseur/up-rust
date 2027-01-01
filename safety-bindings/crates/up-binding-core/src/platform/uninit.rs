// SPDX-License-Identifier: Apache-2.0
//! Audited word-wide volatile erasure and write-once uninitialized slot cursor ([`SlotWriter`]).
#![deny(unsafe_op_in_unsafe_fn)]

use crate::platform::{REFUSAL_INTERNAL, REFUSAL_OUT_OF_RANGE};
use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroUsize;
use core::sync::atomic::{compiler_fence, Ordering};
use up_core::status::NonZeroStatusCode;
use up_core::{RefusalCode, UStatusCode};

const WORD_BYTES: usize = core::mem::size_of::<usize>();
const WORD_ALIGN: usize = core::mem::align_of::<usize>();
const WORD_SHIFT: u32 = WORD_BYTES.trailing_zeros();

const _: () = {
    assert!(WORD_BYTES.is_power_of_two());
    assert!(WORD_BYTES == WORD_ALIGN);
    assert!((1usize << WORD_SHIFT) == WORD_BYTES);
};

/// Overwrite `len` bytes starting at `ptr` with zero using aligned `usize`-wide volatile stores
/// (handling unaligned head/tail bytes safely with strict provenance), followed by a sequentially
/// consistent compiler fence so dead-store elimination cannot elide erasure even under fat LTO.
///
/// # Safety
/// `ptr` must be valid for writes of `len` contiguous bytes within one allocated object and
/// uniquely accessible for the duration of this call.
#[inline(never)]
#[allow(unsafe_code)]
unsafe fn volatile_zero_raw(ptr: *mut u8, len: usize) {
    if len == 0 {
        compiler_fence(Ordering::SeqCst);
        return;
    }

    let prefix = ptr.align_offset(WORD_ALIGN).min(len);

    let mut i = 0usize;
    while i < prefix {
        // SAFETY: `i < prefix <= len`, so `ptr.add(i)` stays within the caller-valid range.
        let byte_ptr = unsafe { ptr.add(i) };
        // SAFETY: `byte_ptr` is uniquely valid for a 1-byte volatile store.
        unsafe { core::ptr::write_volatile(byte_ptr, 0u8) };
        i = i.wrapping_add(1);
    }

    let remaining = len.wrapping_sub(prefix);
    let word_count = remaining.wrapping_shr(WORD_SHIFT);
    if word_count > 0 {
        // SAFETY: `prefix < len` (since `word_count > 0`), so `ptr.add(prefix)` stays within the
        // allocated object and is aligned to `WORD_ALIGN` with original pointer provenance intact.
        let word_base = unsafe { ptr.add(prefix) }.cast::<usize>();
        let mut w = 0usize;
        while w < word_count {
            // SAFETY: `prefix + (w + 1) * WORD_BYTES <= len`, so `word_base.add(w)` is in bounds.
            let word_ptr = unsafe { word_base.add(w) };
            // SAFETY: `word_ptr` is `WORD_ALIGN`-aligned and uniquely valid for a `usize` store.
            unsafe { core::ptr::write_volatile(word_ptr, 0usize) };
            w = w.wrapping_add(1);
        }
    }

    let tail_start = prefix.wrapping_add(word_count.wrapping_shl(WORD_SHIFT));
    let mut t = tail_start;
    while t < len {
        // SAFETY: `t < len`, so `ptr.add(t)` stays within the caller-valid range.
        let byte_ptr = unsafe { ptr.add(t) };
        // SAFETY: `byte_ptr` is uniquely valid for a 1-byte volatile store.
        unsafe { core::ptr::write_volatile(byte_ptr, 0u8) };
        t = t.wrapping_add(1);
    }

    compiler_fence(Ordering::SeqCst);
}

/// Overwrite every byte in `bytes` with zero using aligned word-wide `usize` volatile stores
/// (handling unaligned head and tail edges safely) followed by `compiler_fence(Ordering::SeqCst)`
/// so dead-store elimination cannot elide buffer erasure.
#[allow(unsafe_code)]
pub fn volatile_zero(bytes: &mut [u8]) {
    // SAFETY: `bytes` is uniquely borrowed and valid for `bytes.len()` contiguous byte writes.
    unsafe { volatile_zero_raw(bytes.as_mut_ptr(), bytes.len()) };
}

/// Overwrite every byte in `bytes` with zero using aligned word-wide `usize` volatile stores
/// followed by `compiler_fence(Ordering::SeqCst)`.
#[allow(unsafe_code)]
pub fn volatile_zero_uninit(bytes: &mut [MaybeUninit<u8>]) {
    // SAFETY: `bytes` is uniquely borrowed and `MaybeUninit<u8>` has identical layout to `u8`,
    // so `bytes.as_mut_ptr().cast::<u8>()` is valid for `bytes.len()` contiguous byte writes.
    unsafe { volatile_zero_raw(bytes.as_mut_ptr().cast::<u8>(), bytes.len()) };
}

/// Overwrite every byte in `bytes` with zero using word-wide volatile stores and return the
/// now-initialized mutable byte slice.
///
/// Eliminates caller-side `unsafe { slice::from_raw_parts_mut(...) }` when zero-initializing
/// transmit payload extents. Use [`volatile_zero_uninit`] when only scrubbing in place.
#[must_use = "returns the initialized zeroed slice; use `volatile_zero_uninit` when only scrubbing"]
#[allow(unsafe_code)]
pub fn zero_init_uninit(bytes: &mut [MaybeUninit<u8>]) -> &mut [u8] {
    volatile_zero_uninit(bytes);
    let len = bytes.len();
    // SAFETY: `bytes` is non-null, aligned for `u8` (align 1), uniquely borrowed within one live
    // allocation with `len <= isize::MAX`, and every byte in `0..len` was initialized to `0u8` by
    // `volatile_zero_uninit`.
    unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<u8>(), len) }
}

/// Sealed marker for drop-free `up-core` types whose all-zero byte pattern is verified at compile
/// time via CTFE `MaybeUninit::<Self>::zeroed().assume_init()` to be a valid initialized value.
///
/// # Safety
/// All-zero bytes of length `size_of::<Self>()` MUST satisfy Rust's validity invariant for `Self`,
/// and `!core::mem::needs_drop::<Self>()` MUST hold.
#[allow(unsafe_code)]
pub(crate) unsafe trait ZeroScrubValid: Sized {
    /// Compile-time CTFE check verifying drop-freedom, all-zero Rust validity, and empty scalar
    /// invariants on the active compiler and target (`0 B` runtime stack and `0 B .rodata`).
    const VERIFY_ZERO_VALID: ();
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `TokenBuf<N>` is drop-free and that
// all-zero bytes satisfy Rust validity and produce an empty token buffer.
unsafe impl<const N: usize> ZeroScrubValid for up_core::attributes::TokenBuf<N> {
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field validity invariant of `TokenBuf<N>`.
        let zero = unsafe { raw.assume_init() };
        assert!(zero.is_empty());
    };
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `TraceParent<N>` is drop-free and that
// all-zero bytes satisfy Rust validity and produce an empty traceparent buffer.
unsafe impl<const N: usize> ZeroScrubValid for up_core::attributes::TraceParent<N> {
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field validity invariant of `TraceParent<N>`.
        let zero = unsafe { raw.assume_init() };
        assert!(zero.is_empty());
    };
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `SafetySeed74` is drop-free and that
// all-zero bytes satisfy Rust validity and zero both seed parts.
unsafe impl ZeroScrubValid for up_core::uuid::SafetySeed74 {
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field validity invariant of `SafetySeed74`.
        let zero = unsafe { raw.assume_init() };
        assert!(zero.high_bits() == 0 && zero.low_bits() == 0);
    };
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `SafetyIdIssuer` is drop-free and that
// all-zero bytes satisfy Rust validity; callers immediately call `SafetyIdIssuer::clear()` to
// latch `exhausted = true`.
unsafe impl ZeroScrubValid for up_core::uuid::SafetyIdIssuer {
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field validity invariant of `SafetyIdIssuer`.
        let zero = unsafe { raw.assume_init() };
        assert!(
            zero.route() == 0
                && zero.last_good_time().as_millis() == 0
                && zero.sequence() == 0
                && zero.refusals() == 0
                && !zero.is_exhausted()
        );
    };
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `UAttributes<TOKEN_CAP, TRACE_CAP>` is
// drop-free and that all-zero bytes satisfy Rust validity and empty scalar invariants.
unsafe impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> ZeroScrubValid
    for up_core::UAttributes<TOKEN_CAP, TRACE_CAP>
{
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field, enum discriminant, or niche validity invariant of `UAttributes`.
        let zero = unsafe { raw.assume_init() };
        assert!(
            zero.kind().is_none()
                && zero.id().is_none()
                && zero.source().is_none()
                && zero.sink().is_none()
                && zero.priority() == 0
                && zero.ttl() == 0
                && zero.permission_level().is_none()
                && zero.request_id().is_none()
                && zero.commstatus().is_none()
                && zero.encoding().is_none()
        );
    };
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `FrameMeta<TOKEN_CAP, TRACE_CAP>` is
// drop-free and that all-zero bytes satisfy Rust validity and empty scalar invariants.
unsafe impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> ZeroScrubValid
    for up_core::FrameMeta<TOKEN_CAP, TRACE_CAP>
{
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field, enum discriminant, or niche validity invariant of `FrameMeta`.
        let zero = unsafe { raw.assume_init() };
        assert!(zero.payload_len().is_none() && zero.wire_format().0 == 0);
    };
}

#[allow(unsafe_code)]
// SAFETY: `VERIFY_ZERO_VALID` proves at compile time that `Loopback` is drop-free and that
// all-zero bytes satisfy Rust validity and match the pristine `.bss` `TransportOrigin(0)` state.
unsafe impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize>
    ZeroScrubValid for up_core::loopback::Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    const VERIFY_ZERO_VALID: () = {
        assert!(!core::mem::needs_drop::<Self>());
        let raw = MaybeUninit::<Self>::zeroed();
        // SAFETY: Evaluated at compile time by rustc CTFE; fails compilation if all-zero bytes
        // violate any field, enum discriminant, or niche validity invariant of `Loopback`.
        let zero = unsafe { raw.assume_init() };
        assert!(zero.origin().0 == 0);
    };
}

/// Overwrite every raw byte of `*dst` (`0..size_of::<T>()`, including struct/enum padding and
/// inactive `Option::None` payloads) with `0u8` using aligned word-wide volatile stores and
/// `compiler_fence(Ordering::SeqCst)`, with `0 B` stack copy of `T`.
#[inline(never)]
#[allow(unsafe_code)]
pub(crate) fn volatile_zero_typed<T: ZeroScrubValid>(dst: &mut T) {
    let () = T::VERIFY_ZERO_VALID;
    let ptr = core::ptr::from_mut(dst).cast::<u8>();
    // SAFETY: `dst` is uniquely borrowed for `size_of::<T>()` contiguous bytes within one live
    // allocation, and `T::VERIFY_ZERO_VALID` guarantees at compile time that `!needs_drop::<T>()`
    // and that all-zero bytes satisfy Rust's validity invariant for `T`.
    unsafe { volatile_zero_raw(ptr, core::mem::size_of::<T>()) };
}

/// Error returned by typed [`SlotWriter`] initialization or prefix-backfill closures.
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum WriteError<E = RefusalCode> {
    /// Capacity overrun (`OutOfRange`), prefix bounds refusal, or internal cursor refusal.
    Refusal(RefusalCode),
    /// Typed error returned by the caller's writer or backfill closure.
    Closure(E),
}

impl<E> WriteError<E> {
    /// Return the cursor refusal code when this error is [`Self::Refusal`].
    #[must_use]
    pub const fn refusal(&self) -> Option<RefusalCode> {
        match *self {
            Self::Refusal(code) => Some(code),
            Self::Closure(_) => None,
        }
    }

    /// Extract the closure's typed error when this error is [`Self::Closure`].
    #[must_use]
    pub fn into_closure_error(self) -> Option<E> {
        match self {
            Self::Refusal(_) => None,
            Self::Closure(err) => Some(err),
        }
    }
}

impl WriteError<RefusalCode> {
    /// Collapse either variant to its underlying [`RefusalCode`].
    pub const fn into_refusal(self) -> RefusalCode {
        match self {
            Self::Refusal(code) | Self::Closure(code) => code,
        }
    }
}

impl From<WriteError<RefusalCode>> for RefusalCode {
    #[inline]
    fn from(err: WriteError<RefusalCode>) -> Self {
        err.into_refusal()
    }
}

impl From<WriteError<RefusalCode>> for NonZeroStatusCode {
    #[inline]
    fn from(err: WriteError<RefusalCode>) -> Self {
        err.into_refusal().to_nonzero()
    }
}

impl From<WriteError<RefusalCode>> for UStatusCode {
    #[inline]
    fn from(err: WriteError<RefusalCode>) -> Self {
        err.into_refusal().to_status_code()
    }
}

impl<E: fmt::Display> fmt::Display for WriteError<E> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refusal(code) => fmt::Display::fmt(code, f),
            Self::Closure(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for WriteError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Refusal(_) => None,
            Self::Closure(err) => Some(err),
        }
    }
}

/// `#![no_std]` write-once initializer over an exclusive `&mut [MaybeUninit<u8>]` slot extent.
///
/// * Tracks `written` privately; latches any capacity overrun stickily as
///   [`UCode::OutOfRange`](up_core::UCode::OutOfRange).
/// * `Send + !Sync`: may move to a writer context but cannot be shared concurrently.
/// * Supports single-pass zero-copy outer header sealing via [`Self::backfill_prefix`] and
///   [`Self::backfill_prefix_with`].
/// * On success in [`Self::initialize_slice`] or [`Self::write_into_uninit`]: zeroes tail
///   `written..slot.len()`.
/// * On refusal, overrun, or unwind (when unwinding is enabled), `Drop` executes word-wide
///   [`volatile_zero_uninit`] on `0..self.written` (bounded WCET, zero dead-store elimination).
///   With `panic = "abort"` destructors need not run and recovery must quarantine that generation.
///
/// ```
/// use core::mem::MaybeUninit;
/// use up_binding_core::SlotWriter;
///
/// let mut raw = [MaybeUninit::uninit(); 12];
/// let written = SlotWriter::initialize_slice(&mut raw, |w| {
///     w.put_zeros(4)?;
///     w.put_slice(b"data")?;
///     w.backfill_prefix(4, |hdr, body| {
///         hdr.copy_from_slice(&(body.len() as u32).to_le_bytes());
///         Ok(())
///     })
/// })?;
/// assert_eq!(written, 8);
/// # Ok::<(), up_core::RefusalCode>(())
/// ```
#[must_use]
pub struct SlotWriter<'a> {
    slot: &'a mut [MaybeUninit<u8>],
    written: usize,
    overrun: Option<NonZeroUsize>,
    complete: bool,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'a> SlotWriter<'a> {
    /// Construct an incomplete writer over `slot` for crate-internal custody wrappers
    /// (such as [`crate::TxEnvelope`]).
    pub(crate) fn new(slot: &'a mut [MaybeUninit<u8>]) -> Self {
        Self {
            slot,
            written: 0,
            overrun: None,
            complete: false,
            _not_sync: PhantomData,
        }
    }

    /// Zero any remaining unwritten tail `self.written..self.slot.len()` and suppress drop wipe.
    pub(crate) fn finish(mut self) -> Result<usize, RefusalCode> {
        if self.overrun.is_some() {
            return Err(REFUSAL_OUT_OF_RANGE);
        }
        let len = self.written;
        let Some(tail) = self.slot.get_mut(len..) else {
            return Err(REFUSAL_INTERNAL);
        };
        tail.fill(MaybeUninit::new(0));
        self.complete = true;
        Ok(len)
    }

    /// Exclusively initialize `slot` through a scoped `SlotWriter`.
    ///
    /// On `Ok(())` without overrun, zeroes any remaining tail `written..slot.len()` and returns
    /// `Ok(written)`. On closure error, overrun, or unwind, volatile-zeroes `0..written` before
    /// returning.
    ///
    /// # Errors
    /// [`RefusalCode`] (`OutOfRange` if an overrun was latched, or `fill`'s refusal).
    pub fn initialize_slice<F>(slot: &mut [MaybeUninit<u8>], fill: F) -> Result<usize, RefusalCode>
    where
        F: for<'s> FnOnce(&mut SlotWriter<'s>) -> Result<(), RefusalCode>,
    {
        let mut writer = SlotWriter::new(slot);
        let result = fill(&mut writer);
        if writer.overrun.is_some() {
            return Err(REFUSAL_OUT_OF_RANGE);
        }
        result?;
        writer.finish()
    }

    /// Initialize an exclusive uninitialized byte slice `raw_slot` through a typed `Result<R, E>`
    /// closure, zeroing the unused tail `written..raw_slot.len()` on success and volatile-scrubbing
    /// `0..written` on refusal, overrun, or unwind.
    ///
    /// # Errors
    /// [`WriteError::Refusal`] on sticky overrun (`OutOfRange`) or internal bounds failure;
    /// [`WriteError::Closure`] if `fill` returns `Err(e)`.
    pub fn write_into_uninit<R, E, F>(
        raw_slot: &mut [MaybeUninit<u8>],
        fill: F,
    ) -> Result<(usize, R), WriteError<E>>
    where
        F: for<'s> FnOnce(&mut SlotWriter<'s>) -> Result<R, E>,
    {
        let mut writer = SlotWriter::new(raw_slot);
        let value = match fill(&mut writer) {
            Ok(val) => val,
            Err(err) => return Err(WriteError::Closure(err)),
        };
        let written = writer.finish().map_err(WriteError::Refusal)?;
        Ok((written, value))
    }

    /// Runtime base address of the underlying slice.
    #[must_use]
    pub fn base_addr(&self) -> usize {
        self.slot.as_ptr().addr()
    }

    /// Total capacity of the underlying slice in bytes.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.slot.len()
    }

    /// Number of bytes initialized so far.
    #[must_use]
    pub const fn filled_len(&self) -> usize {
        self.written
    }

    /// Remaining writable byte capacity.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.slot.len().saturating_sub(self.written)
    }

    /// First overrun target length, saturated at `usize::MAX` on arithmetic overflow.
    #[must_use]
    pub const fn overrun(&self) -> Option<usize> {
        match self.overrun {
            Some(n) => Some(n.get()),
            None => None,
        }
    }

    /// Append one byte.
    ///
    /// # Errors
    /// [`RefusalCode`] (`OutOfRange`) on capacity overflow or prior sticky overrun.
    pub fn put_u8(&mut self, byte: u8) -> Result<(), RefusalCode> {
        self.put_slice(&[byte])
    }

    /// Append `bytes` in order. Checked addition; failure latches `overrun` without partial update.
    ///
    /// # Errors
    /// [`RefusalCode`] (`OutOfRange`) on capacity overflow or prior sticky overrun.
    pub fn put_slice(&mut self, bytes: &[u8]) -> Result<(), RefusalCode> {
        for (cell, byte) in self.reserve(bytes.len())?.iter_mut().zip(bytes) {
            cell.write(*byte);
        }
        Ok(())
    }

    /// Append `n` initialized zero bytes (including explicit alignment padding or reserved header
    /// bytes later sealed via [`Self::backfill_prefix`]).
    ///
    /// # Errors
    /// [`RefusalCode`] (`OutOfRange`) on capacity overflow or prior sticky overrun.
    pub fn put_zeros(&mut self, n: usize) -> Result<(), RefusalCode> {
        self.reserve(n)?.fill(MaybeUninit::new(0));
        Ok(())
    }

    /// Mutably borrow the already-initialized prefix `[0..prefix_len)` alongside an immutable
    /// view of the already-initialized remainder `[prefix_len..self.filled_len())`, returning
    /// a typed `Result<R, E>`.
    ///
    /// Enables single-pass zero-copy outer header sealing (e.g., CRC-64/XZ over
    /// `[prefix_len..written]` written straight into `[0..prefix_len)`) with zero staging copies
    /// and zero pre-zeroing.
    ///
    /// # Errors
    /// [`WriteError::Refusal`] (`OutOfRange`) if an overrun was latched or
    /// `prefix_len > self.filled_len()`; [`WriteError::Closure`] if `seal` returns `Err(e)`.
    #[allow(unsafe_code)]
    pub fn backfill_prefix_with<R, E, F>(
        &mut self,
        prefix_len: usize,
        seal: F,
    ) -> Result<R, WriteError<E>>
    where
        F: FnOnce(&mut [u8], &[u8]) -> Result<R, E>,
    {
        if self.overrun.is_some() || prefix_len > self.written {
            return Err(WriteError::Refusal(REFUSAL_OUT_OF_RANGE));
        }
        let Some(init) = self.slot.get_mut(..self.written) else {
            return Err(WriteError::Refusal(REFUSAL_INTERNAL));
        };
        let Some((head, tail)) = init.split_at_mut_checked(prefix_len) else {
            return Err(WriteError::Refusal(REFUSAL_OUT_OF_RANGE));
        };
        // SAFETY: Every byte in `0..self.written` was initialized by `SlotWriter`, and
        // `split_at_mut_checked` guarantees `head` is uniquely borrowed and disjoint from `tail`.
        let hdr =
            unsafe { core::slice::from_raw_parts_mut(head.as_mut_ptr().cast::<u8>(), head.len()) };
        // SAFETY: Every byte in `prefix_len..self.written` was initialized by `SlotWriter`, and
        // `tail` is disjoint from `head`.
        let rest = unsafe { core::slice::from_raw_parts(tail.as_ptr().cast::<u8>(), tail.len()) };
        seal(hdr, rest).map_err(WriteError::Closure)
    }

    /// Convenience wrapper over [`Self::backfill_prefix_with`] returning `Result<(), RefusalCode>`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`OutOfRange`) if an overrun was latched or
    /// `prefix_len > self.filled_len()`, or `seal`'s refusal.
    pub fn backfill_prefix<F>(&mut self, prefix_len: usize, seal: F) -> Result<(), RefusalCode>
    where
        F: FnOnce(&mut [u8], &[u8]) -> Result<(), RefusalCode>,
    {
        self.backfill_prefix_with(prefix_len, seal)
            .map_err(WriteError::into_refusal)
    }

    fn reserve(&mut self, n: usize) -> Result<&mut [MaybeUninit<u8>], RefusalCode> {
        if self.overrun.is_some() {
            return Err(REFUSAL_OUT_OF_RANGE);
        }
        let Some(end) = self.written.checked_add(n) else {
            self.overrun = Some(NonZeroUsize::MAX);
            return Err(REFUSAL_OUT_OF_RANGE);
        };
        let Some(dest) = self.slot.get_mut(self.written..end) else {
            self.overrun = Some(NonZeroUsize::new(end).unwrap_or(NonZeroUsize::MIN));
            return Err(REFUSAL_OUT_OF_RANGE);
        };
        self.written = end;
        Ok(dest)
    }
}

impl Drop for SlotWriter<'_> {
    fn drop(&mut self) {
        if !self.complete {
            if let Some(dirty) = self.slot.get_mut(..self.written) {
                volatile_zero_uninit(dirty);
            }
        }
    }
}

impl fmt::Debug for SlotWriter<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotWriter")
            .field("capacity", &self.slot.len())
            .field("written", &self.written)
            .field("overrun", &self.overrun())
            .field("complete", &self.complete)
            .finish()
    }
}

#[cfg(any(test, kani))]
mod checks {
    use super::*;
    use crate::platform::REFUSAL_INVALID_ARGUMENT;

    #[allow(unsafe_code)]
    fn inspect<const N: usize>(buf: &[MaybeUninit<u8>; N]) -> [u8; N] {
        let mut out = [0u8; N];
        for (dst, cell) in out.iter_mut().zip(buf) {
            // SAFETY: Test buffers start initialized with sentinel `0xee` and `SlotWriter` writes
            // only initialized bytes.
            *dst = unsafe { cell.assume_init() };
        }
        out
    }

    #[cfg(test)]
    fn verify_window(offset: usize, len: usize) {
        const SENTINEL: u8 = 0xA5;
        #[repr(C, align(16))]
        struct Backing([u8; 96]);

        let mut buf = Backing([SENTINEL; 96]);
        let end = offset.wrapping_add(len);
        if let Some(target) = buf.0.get_mut(offset..end) {
            volatile_zero(target);
        }
        if let Some(head) = buf.0.get(..offset) {
            assert!(head.iter().all(|b| *b == SENTINEL));
        }
        if let Some(wiped) = buf.0.get(offset..end) {
            assert!(wiped.iter().all(|b| *b == 0));
        }
        if let Some(tail) = buf.0.get(end..) {
            assert!(tail.iter().all(|b| *b == SENTINEL));
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn word_wide_volatile_zero_all_alignments_and_lengths_0_to_67() {
        const MIRI_OFFSETS: &[usize] = &[0, 1, 3, 7, 8, 15];
        const MIRI_LENS: &[usize] = &[0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 67];
        const ALL_OFFSETS: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        const ALL_LENS: [usize; 68] = {
            let mut lens = [0usize; 68];
            let mut i = 0usize;
            while i < 68 {
                lens[i] = i;
                i = i.wrapping_add(1);
            }
            lens
        };
        let offsets: &[usize] = if cfg!(miri) {
            MIRI_OFFSETS
        } else {
            &ALL_OFFSETS
        };
        let lens: &[usize] = if cfg!(miri) { MIRI_LENS } else { &ALL_LENS };

        for &offset in offsets {
            for &len in lens {
                verify_window(offset, len);
            }
        }

        #[repr(C, align(16))]
        struct UninitBacking([MaybeUninit<u8>; 96]);
        for &offset in offsets {
            for &len in lens {
                let mut buf = UninitBacking([MaybeUninit::new(0x5Au8); 96]);
                let end = offset.wrapping_add(len);
                if let Some(target) = buf.0.get_mut(offset..end) {
                    volatile_zero_uninit(target);
                }
                for (idx, cell) in buf.0.iter().enumerate() {
                    // SAFETY: Every cell was initialized to `0x5A` or zeroed by `volatile_zero_uninit`.
                    let byte = unsafe { cell.assume_init() };
                    if idx >= offset && idx < end {
                        assert_eq!(byte, 0);
                    } else {
                        assert_eq!(byte, 0x5A);
                    }
                }
            }
        }

        let mut raw = [MaybeUninit::new(0x5A); 8];
        let zeroed = zero_init_uninit(&mut raw);
        assert_eq!(zeroed, &[0u8; 8]);
        zeroed[0] = 0x42;
        volatile_zero(zeroed);
        assert_eq!(zeroed, &[0u8; 8]);
    }

    #[test]
    fn writer_backfill_typed_error_and_tail_zeroing() -> Result<(), RefusalCode> {
        let mut raw = [MaybeUninit::new(0xee); 12];
        let base = raw.as_ptr().addr();
        let written = SlotWriter::initialize_slice(&mut raw, |w| {
            assert_eq!(w.base_addr(), base);
            assert_eq!(w.capacity(), 12);
            assert_eq!(w.remaining(), 12);
            w.put_zeros(4)?;
            w.put_slice(b"hello")?;
            assert_eq!(w.filled_len(), 9);
            assert_eq!(w.remaining(), 3);
            w.backfill_prefix(4, |hdr, body| {
                assert_eq!(body, b"hello");
                hdr.copy_from_slice(&[
                    0xAA,
                    0xBB,
                    0xCC,
                    u8::try_from(body.len()).unwrap_or(u8::MAX),
                ]);
                Ok(())
            })
        })?;
        assert_eq!(written, 9);
        assert_eq!(
            inspect(&raw),
            [0xAA, 0xBB, 0xCC, 5, b'h', b'e', b'l', b'l', b'o', 0, 0, 0]
        );

        let mut raw2 = [MaybeUninit::new(0xee); 8];
        let (n, sum) = SlotWriter::write_into_uninit(&mut raw2, |w| -> Result<u8, u16> {
            w.put_zeros(2).map_err(|_| 1u16)?;
            w.put_slice(b"ABCD").map_err(|_| 2u16)?;
            w.backfill_prefix_with(2, |hdr, body| -> Result<u8, u16> {
                let s = body.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
                hdr[0] = s;
                hdr[1] = u8::try_from(body.len()).unwrap_or(u8::MAX);
                Ok(s)
            })
            .map_err(|e| e.into_closure_error().unwrap_or(99))
        })
        .map_err(|e| e.refusal().unwrap_or(REFUSAL_INTERNAL))?;
        assert_eq!(n, 6);
        assert_eq!(inspect(&raw2), [sum, 4, b'A', b'B', b'C', b'D', 0, 0]);

        let mut raw_err = [MaybeUninit::new(0xee); 8];
        let err = SlotWriter::write_into_uninit(&mut raw_err, |w| -> Result<(), u16> {
            w.put_slice(b"sec").map_err(|_| 1u16)?;
            Err(0xBEEF)
        });
        assert_eq!(err, Err(WriteError::Closure(0xBEEF)));
        assert_eq!(
            err.err().and_then(WriteError::into_closure_error),
            Some(0xBEEF)
        );
        assert_eq!(inspect(&raw_err), [0, 0, 0, 0xee, 0xee, 0xee, 0xee, 0xee]);

        let ref_err: WriteError<RefusalCode> = WriteError::Refusal(REFUSAL_OUT_OF_RANGE);
        assert_eq!(RefusalCode::from(ref_err), REFUSAL_OUT_OF_RANGE);
        assert!(!std::format!("{ref_err}").is_empty());
        Ok(())
    }

    #[test]
    fn writer_overrun_uses_out_of_range_and_scrubs_on_error_and_panic() {
        for n in [0usize, 7, usize::MAX] {
            let mut raw = [MaybeUninit::new(0xee); 8];
            let result = SlotWriter::initialize_slice(&mut raw, |w| {
                assert_eq!(w.put_slice(&[1, 2]), Ok(()));
                if n == 0 {
                    return Err(REFUSAL_INVALID_ARGUMENT);
                }
                assert_eq!(w.put_zeros(n), Err(REFUSAL_OUT_OF_RANGE));
                assert_eq!(w.put_u8(5), Err(REFUSAL_OUT_OF_RANGE));
                assert_eq!(w.put_slice(&[]), Err(REFUSAL_OUT_OF_RANGE));
                assert_eq!(
                    w.backfill_prefix(1, |_, _| Ok(())),
                    Err(REFUSAL_OUT_OF_RANGE)
                );
                assert_eq!(w.overrun(), Some(n.saturating_add(2)));
                assert_eq!(w.filled_len(), 2);
                Ok(())
            });
            let expected_err = if n == 0 {
                REFUSAL_INVALID_ARGUMENT
            } else {
                REFUSAL_OUT_OF_RANGE
            };
            assert_eq!(result, Err(expected_err));
            assert_eq!(inspect(&raw), [0, 0, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee]);
        }

        let mut raw_panic = [MaybeUninit::new(0xee); 8];
        let unwound = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
            SlotWriter::initialize_slice(&mut raw_panic, |w| {
                let _ = w.put_slice(b"SECRET");
                w.backfill_prefix(2, |hdr, _| {
                    hdr.copy_from_slice(b"!!");
                    std::panic::resume_unwind(std::boxed::Box::new(()))
                })
            })
        }));
        assert!(unwound.is_err());
        assert_eq!(inspect(&raw_panic), [0, 0, 0, 0, 0, 0, 0xee, 0xee]);
    }

    #[test]
    fn write_error_refusal_converts_to_status_codes() {
        use core::error::Error;
        let refusal_err: WriteError<RefusalCode> = WriteError::Refusal(REFUSAL_OUT_OF_RANGE);
        let closure_err: WriteError<RefusalCode> = WriteError::Closure(REFUSAL_INTERNAL);

        assert_eq!(RefusalCode::from(refusal_err), REFUSAL_OUT_OF_RANGE);
        assert_eq!(
            NonZeroStatusCode::from(refusal_err),
            NonZeroStatusCode::OUT_OF_RANGE
        );
        assert_eq!(UStatusCode::from(refusal_err), UStatusCode::OUT_OF_RANGE);
        assert!(refusal_err.source().is_none());

        assert_eq!(RefusalCode::from(closure_err), REFUSAL_INTERNAL);
        assert_eq!(
            NonZeroStatusCode::from(closure_err),
            NonZeroStatusCode::INTERNAL
        );
        assert_eq!(UStatusCode::from(closure_err), UStatusCode::INTERNAL);
        assert!(closure_err.source().is_some());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(34)]
    fn kani_volatile_zero_word_wide() {
        const SENTINEL: u8 = 0xA5;
        #[repr(C, align(16))]
        struct SmallBacking([u8; 32]);

        let offset: usize = kani::any();
        let len: usize = kani::any();
        kani::assume(offset < 8);
        kani::assume(len <= 20);
        let mut buf = SmallBacking([SENTINEL; 32]);
        let end = offset.wrapping_add(len);
        if let Some(target) = buf.0.get_mut(offset..end) {
            volatile_zero(target);
        }
        let mut idx = 0usize;
        while idx < 32 {
            let expected = if idx >= offset && idx < end {
                0
            } else {
                SENTINEL
            };
            assert_eq!(buf.0[idx], expected);
            idx = idx.wrapping_add(1);
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_slot_writer_bounds_backfill_and_wipe() {
        check_backfill_and_wipe::<4>();
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(12)]
    fn kani_slot_writer_eight_byte_backfill_and_wipe() {
        check_backfill_and_wipe::<8>();
    }

    #[cfg(kani)]
    fn check_backfill_and_wipe<const N: usize>() {
        let mut raw = [MaybeUninit::uninit(); N];
        for cell in &mut raw {
            cell.write(0xee);
        }
        let n: usize = kani::any();
        let accept: bool = kani::any();
        let res = SlotWriter::initialize_slice(&mut raw, |w| {
            assert!(w.put_u8(9).is_ok());
            assert_eq!(w.put_zeros(n).is_ok(), n < N);
            assert!(w.filled_len() <= N);
            if n < N {
                assert!(w
                    .backfill_prefix(1, |hdr, _| {
                        hdr[0] = 7;
                        Ok(())
                    })
                    .is_ok());
            } else {
                assert_eq!(w.put_u8(1), Err(REFUSAL_OUT_OF_RANGE));
            }
            if accept {
                Ok(())
            } else {
                Err(REFUSAL_INVALID_ARGUMENT)
            }
        });
        let ok = res.is_ok();
        assert_eq!(ok, accept && n < N);
        let bytes = inspect(&raw);
        for (i, b) in bytes.iter().enumerate() {
            let expected = if ok {
                if i == 0 {
                    7
                } else {
                    0
                }
            } else if i == 0 || (n < N && i <= n) {
                0
            } else {
                0xee
            };
            assert_eq!(*b, expected);
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_slot_writer_full_init() {
        check_full_init::<4>();
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(12)]
    fn kani_slot_writer_eight_byte_full_init() {
        check_full_init::<8>();
    }

    #[cfg(test)]
    #[allow(unsafe_code)]
    fn assert_all_raw_bytes_zero<T>(value: &T) {
        let len = core::mem::size_of::<T>();
        let ptr = core::ptr::from_ref(value).cast::<u8>();
        // SAFETY: Test inspects all `size_of::<T>()` bytes immediately after `volatile_zero_typed`
        // initialized every byte (including struct/enum padding and inactive payloads) to `0u8`.
        let raw = unsafe { core::slice::from_raw_parts(ptr, len) };
        assert!(
            raw.iter().all(|&b| b == 0),
            "expected all {len} raw bytes to be 0x00 after volatile_zero_typed"
        );
    }

    #[test]
    #[allow(unsafe_code)]
    fn volatile_zero_typed_wipes_all_bytes_including_padding_and_inactive_options() {
        use crate::Clearable;
        use up_core::attributes::{TokenBuf, TraceParent};
        use up_core::frame::{AdmissionPath, TransportOrigin};
        use up_core::loopback::Loopback;
        use up_core::profiles::{EcuAttributes, EcuFrame, LargeTokenAttributes, LargeTokenFrame};
        use up_core::time::{EpochMs, TtlMs};
        use up_core::uuid::{SafetyIdIssuer, SafetySeed74};
        use up_core::{
            EncodingId, MethodAddress, ReplyAddress, RouteDirection, RouteSetup, RouteSpec, Tx,
            UAttributesRef, UMessage, UStatusCode, UUri, WireFormatId, UUID,
        };

        let mut token = TokenBuf::<32>::from_bytes(b"token-padding-test").expect("token");
        token.clear_scrub();
        assert_all_raw_bytes_zero(&token);

        let trace_bytes = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let mut trace = TraceParent::<64>::from_bytes(trace_bytes).expect("trace");
        trace.clear_scrub();
        assert_all_raw_bytes_zero(&trace);

        let mut seed = SafetySeed74::from_be_bytes([0xFF; 10]);
        seed.clear_scrub();
        assert_all_raw_bytes_zero(&seed);

        let mut issuer = SafetyIdIssuer::seed(
            0x1234_5678,
            SafetySeed74::from_be_bytes([0xAA; 10]),
            EpochMs::from_millis(999),
        )
        .expect("issuer");
        let _ = issuer.next_id(Some(EpochMs::from_millis(1000)));
        volatile_zero_typed(&mut issuer);
        assert_all_raw_bytes_zero(&issuer);
        issuer.clear_scrub();
        assert!(issuer.is_exhausted());

        let caller: UUri = "//veh-a/00AA/1/1/0".parse().expect("caller");
        let method: UUri = "//veh-b/00BB/1/1/7".parse().expect("method");
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let req = UAttributesRef::request(
            id,
            ReplyAddress::new(&caller).expect("reply"),
            MethodAddress::new(&method).expect("method"),
            TtlMs::SEC_5.as_millis(),
        )
        .expect("req")
        .with_token(b"credential-bytes-in-option-filled-header")
        .with_traceparent(trace_bytes)
        .with_encoding(EncodingId(7));

        let mut raw_full = req.clone();
        raw_full.commstatus = Some(UStatusCode::DEADLINE_EXCEEDED);
        raw_full.request_id = Some(id);
        raw_full.permission_level = Some(42);

        let mut ecu_attrs = EcuAttributes::from_ref(&raw_full).expect("ecu attrs");
        ecu_attrs.clear_scrub();
        assert_all_raw_bytes_zero(&ecu_attrs);
        assert_eq!(ecu_attrs, EcuAttributes::EMPTY);

        let mut large_attrs = std::boxed::Box::new(LargeTokenAttributes::EMPTY);
        large_attrs
            .copy_from_raw_ref(&raw_full)
            .expect("large attrs");
        large_attrs.clear_scrub();
        assert_all_raw_bytes_zero(&*large_attrs);
        assert_eq!(*large_attrs, LargeTokenAttributes::EMPTY);

        let mut ecu_frame =
            EcuFrame::for_len(&raw_full, Some(16), WireFormatId(9)).expect("ecu frame");
        ecu_frame.clear_scrub();
        assert_all_raw_bytes_zero(&ecu_frame);
        assert_eq!(ecu_frame, EcuFrame::EMPTY);

        let mut large_frame = std::boxed::Box::new(LargeTokenFrame::EMPTY);
        large_frame
            .init_validated(&req, Some(16), WireFormatId(9))
            .expect("large frame");
        large_frame.clear_scrub();
        assert_all_raw_bytes_zero(&*large_frame);
        assert_eq!(*large_frame, LargeTokenFrame::EMPTY);

        let mut bus = std::boxed::Box::new(Loopback::<2, 32, 64, 64>::new(TransportOrigin(5)));
        let setup = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            8,
            32,
        )
        .expect("setup");
        let route = bus
            .prepare_tx(
                RouteSpec::new(&caller, Some(&method), WireFormatId(1)),
                setup,
            )
            .expect("route");
        let msg = UMessage::request(
            id,
            ReplyAddress::new(&caller).expect("reply"),
            MethodAddress::new(&method).expect("method"),
            TtlMs::SEC_5,
        )
        .expect("msg")
        .with_token(b"bus-token")
        .with_traceparent(trace_bytes)
        .with_payload(EncodingId(1), b"bus-secret-body");
        bus.send(route, &msg, WireFormatId(1)).expect("send");
        bus.clear_scrub();
        assert_all_raw_bytes_zero(&*bus);
        assert!(bus.is_pristine());
        assert_eq!(bus.free_slots(), 2);
    }

    #[cfg(kani)]
    #[allow(unsafe_code)]
    fn check_full_init<const N: usize>() {
        let mut raw = [MaybeUninit::uninit(); N];
        let n: usize = kani::any();
        kani::assume(n <= N);
        let res = SlotWriter::initialize_slice(&mut raw, |w| w.put_zeros(n));
        assert_eq!(res, Ok(n));
        for cell in &raw {
            // SAFETY: `SlotWriter::initialize_slice` initialized `0..n` and zero-filled `n..N`.
            let byte = unsafe { cell.assume_init() };
            assert_eq!(byte, 0);
        }
    }
}
