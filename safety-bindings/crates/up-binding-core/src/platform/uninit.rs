// SPDX-License-Identifier: Apache-2.0
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use crate::platform::region::TxSlotRegion;
use crate::platform::{REFUSAL_INTERNAL, REFUSAL_INVALID_ARGUMENT};
use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroUsize;
use core::sync::atomic::{compiler_fence, Ordering};
use up_core::RefusalCode;

/// `#![no_std]` write-once initializer over an exclusive `TxSlotRegion` payload extent.
///
/// * Tracks `written` privately; latches any overrun stickily (`overrun: Option<NonZeroUsize>`).
/// * `Send + !Sync`: may move to a writer context but cannot be shared concurrently.
/// * On success: zeroes tail `written..slot.len()`, sets `complete = true`, drops the
///   mutable borrow, then calls `grant.mark_initialized(len)`.
/// * On refusal, overrun, or unwind (when unwinding is enabled), `Drop` executes volatile stores on exactly
///   `0..self.written` followed by `compiler_fence(Ordering::SeqCst)` (bounded WCET, zero
///   dead-store elimination). Caller still holds `grant` and must call `grant.abort()`
///   and complete all required full-slot and cache maintenance before reuse. With
///   `panic = "abort"` destructors need not run. Recovery must quarantine that generation.
#[must_use]
pub struct UninitWriteCursor<'a> {
    slot: &'a mut [MaybeUninit<u8>],
    written: usize,
    overrun: Option<NonZeroUsize>,
    complete: bool,
    _not_sync: PhantomData<Cell<()>>,
}

impl UninitWriteCursor<'_> {
    /// Exclusively initialize `grant`'s reserved payload through a non-replaceable cursor borrow.
    ///
    /// # Errors
    /// [`RefusalCode`] if `grant.begin_write()` refuses, `fill` returns `false`, or an overrun occurred.
    pub fn initialize<R: TxSlotRegion, F>(grant: &mut R, fill: F) -> Result<usize, RefusalCode>
    where
        F: for<'a> FnOnce(&mut UninitWriteCursor<'a>) -> bool,
    {
        // SAFETY: Only `initialize` calls `begin_write` and it holds the unique grant borrow until the cursor ends.
        let raw_slot = unsafe { grant.begin_write() }?;
        let written = {
            let mut cursor = UninitWriteCursor {
                slot: raw_slot,
                written: 0,
                overrun: None,
                complete: false,
                _not_sync: PhantomData,
            };
            if !fill(&mut cursor) || cursor.overrun.is_some() {
                // `cursor` drops here with `complete == false` -> volatile-wipes `0..written`!
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            let len = cursor.written;
            let Some(tail) = cursor.slot.get_mut(len..) else {
                return Err(REFUSAL_INTERNAL);
            };
            tail.fill(MaybeUninit::new(0));
            cursor.complete = true;
            len
        };
        // SAFETY: The cursor filled the prefix and zeroed the entire tail without an overrun before closing.
        unsafe { grant.mark_initialized(written) };
        Ok(written)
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
    /// [`RefusalCode`] (`InvalidArgument`) on capacity overflow or prior sticky overrun.
    pub fn put_u8(&mut self, byte: u8) -> Result<(), RefusalCode> {
        self.put_slice(&[byte])
    }

    /// Append `bytes` in order. Checked addition; failure latches `overrun` without partial update.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) on capacity overflow or prior sticky overrun.
    pub fn put_slice(&mut self, bytes: &[u8]) -> Result<(), RefusalCode> {
        for (cell, byte) in self.reserve(bytes.len())?.iter_mut().zip(bytes) {
            cell.write(*byte);
        }
        Ok(())
    }

    /// Append `n` initialized zero bytes (including explicit alignment padding).
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) on capacity overflow or prior sticky overrun.
    pub fn put_zeros(&mut self, n: usize) -> Result<(), RefusalCode> {
        self.reserve(n)?.fill(MaybeUninit::new(0));
        Ok(())
    }

    // No user code runs between reserving bytes and initializing them.
    fn reserve(&mut self, n: usize) -> Result<&mut [MaybeUninit<u8>], RefusalCode> {
        if self.overrun.is_some() {
            return Err(REFUSAL_INVALID_ARGUMENT);
        }
        let Some(end) = self.written.checked_add(n) else {
            self.overrun = Some(NonZeroUsize::MAX);
            return Err(REFUSAL_INVALID_ARGUMENT);
        };
        let Some(dest) = self.slot.get_mut(self.written..end) else {
            self.overrun = Some(NonZeroUsize::new(end).unwrap_or(NonZeroUsize::MIN));
            return Err(REFUSAL_INVALID_ARGUMENT);
        };
        self.written = end;
        Ok(dest)
    }
}

/// Overwrite every byte in `bytes` with zero using volatile stores followed by a sequentially
/// consistent compiler fence so dead-store elimination cannot elide buffer erasure.
pub(crate) fn volatile_zero(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is uniquely borrowed from the live mutable slice `bytes` and the volatile
        // store precedes the compiler fence below.
        unsafe { core::ptr::write_volatile(byte, 0u8) };
    }
    compiler_fence(Ordering::SeqCst);
}

impl Drop for UninitWriteCursor<'_> {
    fn drop(&mut self) {
        if !self.complete {
            if let Some(dirty) = self.slot.get_mut(..self.written) {
                for cell in dirty.iter_mut() {
                    // SAFETY: Each cell is uniquely borrowed from the live TX grant and the volatile store precedes the compiler fence.
                    unsafe { core::ptr::write_volatile(cell.as_mut_ptr(), 0u8) };
                }
                compiler_fence(Ordering::SeqCst);
            }
        }
    }
}

impl fmt::Debug for UninitWriteCursor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UninitWriteCursor")
            .field("capacity", &self.slot.len())
            .field("written", &self.written)
            .field("overrun", &self.overrun())
            .field("complete", &self.complete)
            .finish()
    }
}
