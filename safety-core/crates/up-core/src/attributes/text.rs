// SPDX-License-Identifier: Apache-2.0
//! Fixed-capacity byte strings and byte-wise equality.

use super::UAttributesError;

/// Largest text length representable by the `u32` length field (`2^32 - 1`).
pub(super) const MAX_TEXT_LEN: usize = 4_294_967_295;

/// Full-scan byte equality over two slices with no data-dependent early exit
/// across `right.len()` iterations.
///
/// Accumulates length mismatch (`left.len() ^ right.len()`) and every XORed
/// byte across `0..right.len()` without short-circuiting on length difference
/// or the first differing byte.
///
/// Because `up-core` is `#![forbid(unsafe_code)]`, this function provides a
/// best-effort branchless Rust algorithm and does not emit inline assembly or
/// guarantee constant-time machine code across all LLVM optimization passes.
#[inline(never)]
#[must_use]
pub fn ct_eq_bytes(left: &[u8], right: &[u8]) -> bool {
    let mut diff: usize = left.len() ^ right.len();
    let mut byte_diff: u8 = 0;
    let mut index: usize = 0;
    while index < right.len() {
        let a = crate::uri::byte_or(left, index, 0);
        let b = crate::uri::byte_or(right, index, 0);
        byte_diff |= a ^ b;
        // `index < right.len() <= usize::MAX`, so this never wraps.
        index = index.wrapping_add(1);
    }
    diff |= usize::from(byte_diff);
    diff == 0
}

/// At most `N` bytes (capped at `u32::MAX`). Text that does not fit is refused, never shortened.
#[must_use]
#[derive(Clone)]
pub(crate) struct BoundedText<const N: usize> {
    length: u32,
    bytes: [u8; N],
}

impl<const N: usize> BoundedText<N> {
    /// All-zero empty text storage.
    pub(super) const ZERO: Self = Self {
        length: 0,
        bytes: [0u8; N],
    };

    /// Copy `text`, or `None` if it is longer than `N` bytes or `MAX_TEXT_LEN`.
    #[must_use]
    pub(crate) fn from_bytes(text: &[u8]) -> Option<BoundedText<N>> {
        if text.len() > N {
            return None;
        }
        let length = match crate::platform::usize_to_u32(text.len()) {
            Some(len) => len,
            None => return None,
        };
        let mut bytes = [0u8; N];
        let mut index: usize = 0;
        while index < text.len() {
            match (text.get(index), bytes.get_mut(index)) {
                (Some(byte), Some(slot)) => *slot = *byte,
                _ => return None,
            }
            // `index < text.len() <= MAX_TEXT_LEN <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
        Some(BoundedText { length, bytes })
    }

    /// Logically zero every stored byte and reset length to zero.
    ///
    /// Because `up-core` is `#![forbid(unsafe_code)]`, this performs safe
    /// logical clearing only; for volatile erasure guaranteed against
    /// dead-store elimination use `up_binding_core::scrub` (`ZeroizeOnDrop` /
    /// `ScrubRef`).
    pub(super) fn clear(&mut self) {
        self.bytes.as_mut_slice().fill(0);
        self.length = 0;
    }

    /// Overwrite storage in place with `text` and logically zero every trailing byte.
    /// No-op if `text` exceeds `N` or `MAX_TEXT_LEN` (callers preflight first).
    pub(super) fn copy_from_bytes(&mut self, text: &[u8]) {
        if text.len() > N {
            return;
        }
        let length = match crate::platform::usize_to_u32(text.len()) {
            Some(len) => len,
            None => return,
        };
        let storage = self.bytes.as_mut_slice();
        storage.fill(0);
        let _ = crate::transport::copy_into(storage, 0, text);
        self.length = length;
    }

    /// The stored bytes.
    #[must_use]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self.bytes.as_slice().get(..self.length as usize) {
            Some(bytes) => bytes,
            // Unreachable: `from_bytes` and `copy_from_bytes` keep `length` within `N`.
            None => &[],
        }
    }

    #[must_use]
    pub(crate) const fn len(&self) -> usize {
        self.length as usize
    }
}

/// An owned token of at most `N` bytes, the storage of
/// [`UAttributes<N, _>`](super::UAttributes). Only presence is validated; the
/// bytes are opaque credentials.
///
/// # Stack Budget
///
/// Inline size is `N + 4` bytes (rounded up to 4-byte alignment). Choose `N`
/// explicitly or via [`crate::profiles`] (`0` for `compact`, `256` for
/// `narrow`, `512` for `ecu`, `2048` for `standard`, `4096` for `large_token`).
///
/// `Debug` shows neither the bytes nor their number. The owner is move-only,
/// so a credential is transferred by move and read through a borrow:
///
/// ```
/// use core::fmt::Write as _;
/// use up_core::attributes::{TokenBuf, UAttributesError};
///
/// # struct StackBuf { bytes: [u8; 64], len: usize }
/// # impl core::fmt::Write for StackBuf {
/// #     fn write_str(&mut self, s: &str) -> core::fmt::Result {
/// #         let end = self.len + s.len();
/// #         let dst = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
/// #         dst.copy_from_slice(s.as_bytes());
/// #         self.len = end;
/// #         Ok(())
/// #     }
/// # }
/// let token = TokenBuf::<8>::from_bytes(b"abc")?;
/// assert_eq!(token.expose_secret(), b"abc");
/// let mut buf = StackBuf { bytes: [0; 64], len: 0 };
/// let _ = write!(&mut buf, "{token:?}");
/// assert_eq!(
///     core::str::from_utf8(&buf.bytes[..buf.len]),
///     Ok("TokenBuf { capacity: 8, bytes: <redacted> }")
/// );
/// assert_eq!(TokenBuf::<2>::from_bytes(b"abc").err(), Some(UAttributesError::TokenTooLong));
/// # Ok::<(), UAttributesError>(())
/// ```
///
/// ```compile_fail,E0382
/// let token = up_core::attributes::TokenBuf::<8>::from_bytes(b"abc")?;
/// let moved = token;
/// assert_eq!(token.len(), moved.len());
/// # Ok::<(), up_core::attributes::UAttributesError>(())
/// ```
#[must_use]
pub struct TokenBuf<const N: usize> {
    text: BoundedText<N>,
}

impl<const N: usize> TokenBuf<N> {
    /// All-zero empty token buffer (`0` active bytes), suitable for `.bss` static placement.
    pub const EMPTY: Self = Self {
        text: BoundedText::ZERO,
    };

    /// Copy `text`.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] above `N` bytes. Nothing is shortened.
    #[must_use = "handle text that does not fit"]
    pub fn from_bytes(text: &[u8]) -> Result<TokenBuf<N>, UAttributesError> {
        match BoundedText::from_bytes(text) {
            Some(copy) => Ok(TokenBuf { text: copy }),
            None => Err(UAttributesError::TokenTooLong),
        }
    }

    /// Logically zero every stored credential byte and reset the active length
    /// to zero in place.
    ///
    /// Because `up-core` is `#![forbid(unsafe_code)]`, this performs safe
    /// logical clearing without `core::ptr::write_volatile`; for hardware/
    /// compiler-barrier volatile erasure across all bytes and padding, guard
    /// storage with `up_binding_core::ZeroizeOnDrop`, `ScrubRef`, or `Scrubbing`.
    #[inline(never)]
    pub fn clear(&mut self) {
        self.text.clear();
    }

    /// Overwrite this token buffer in place from `text` and zero unused tail
    /// bytes. Leaves `self` unchanged on refusal.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] above `N` bytes.
    #[must_use = "handle text that does not fit"]
    pub fn copy_from_bytes(&mut self, text: &[u8]) -> Result<(), UAttributesError> {
        if text.len() > N || text.len() > MAX_TEXT_LEN {
            return Err(UAttributesError::TokenTooLong);
        }
        self.text.copy_from_bytes(text);
        Ok(())
    }

    /// Explicitly expose the stored credential bytes, for auditable auth and
    /// wire boundaries and never for logging.
    #[must_use]
    pub fn expose_secret(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// The stored bytes, for explicit use and never for logging.
    ///
    /// Prefer [`Self::expose_secret`] at credential boundaries so secret reads
    /// stay grep-auditable.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.expose_secret()
    }

    /// Full-scan equality against another [`TokenBuf<N>`] without early exit.
    ///
    /// Compares both the stored length and all `N` backing bytes in a single
    /// pass (best-effort branchless Rust in `#![forbid(unsafe_code)]`; does not
    /// emit inline assembly timing barriers).
    #[inline(never)]
    #[must_use]
    pub fn ct_eq(&self, other: &Self) -> bool {
        let mut diff: u32 = self.text.length ^ other.text.length;
        let mut byte_diff: u8 = 0;
        let mut index: usize = 0;
        while index < N {
            match (self.text.bytes.get(index), other.text.bytes.get(index)) {
                (Some(a), Some(b)) => {
                    byte_diff |= *a ^ *b;
                }
                // Unreachable: `index < N`.
                _ => return false,
            }
            // `index < N <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
        diff |= u32::from(byte_diff);
        diff == 0
    }

    /// Full-scan equality of the active token bytes against `expected` via [`ct_eq_bytes`].
    #[must_use]
    pub fn ct_eq_bytes(&self, expected: &[u8]) -> bool {
        ct_eq_bytes(self.expose_secret(), expected)
    }

    /// The number of stored bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.text.len()
    }

    /// Whether no byte is stored.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.text.len() == 0
    }

    /// The most bytes this type can store, `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }
}

/// Inline optional token storage inside [`super::UAttributes`].
///
/// Uses an explicit `present: bool` (`false = 0x00`) alongside `BoundedText<N>` so
/// [`Self::EMPTY`] is all-zero (`.bss`) and first-install [`Self::put_into`] overwrites in
/// place without constructing a zeroed `Option<TokenBuf<N>>` temporary or double-zeroing `N`
/// bytes.
#[must_use]
pub(super) struct TokenSlot<const N: usize> {
    present: bool,
    text: BoundedText<N>,
}

impl<const N: usize> TokenSlot<N> {
    /// All-zero absent token slot (`0 B .data`).
    pub(super) const EMPTY: Self = Self {
        present: false,
        text: BoundedText::ZERO,
    };

    /// Copy `text` into a present token slot.
    pub(super) fn from_bytes(text: &[u8]) -> Result<Self, UAttributesError> {
        match BoundedText::from_bytes(text) {
            Some(copy) => Ok(Self {
                present: true,
                text: copy,
            }),
            None => Err(UAttributesError::TokenTooLong),
        }
    }

    /// Overwrite the slot in place, zeroing cleared storage and unused tails once.
    /// Callers must preflight `bytes` length against `N` and `MAX_TEXT_LEN`.
    pub(super) fn put_into(&mut self, bytes: Option<&[u8]>) {
        match bytes {
            None => {
                if self.present {
                    self.present = false;
                    self.text.clear();
                }
            }
            Some(text) => {
                self.present = true;
                self.text.copy_from_bytes(text);
            }
        }
    }

    /// Borrow stored bytes when present.
    #[must_use]
    pub(super) fn as_bytes(&self) -> Option<&[u8]> {
        if self.present {
            Some(self.text.as_bytes())
        } else {
            None
        }
    }

    /// Full-scan equality of the stored token bytes against `expected` via
    /// [`ct_eq_bytes`], scanning `expected` even when absent.
    #[must_use]
    pub(super) fn ct_eq_bytes(&self, expected: &[u8]) -> bool {
        let matched = ct_eq_bytes(self.text.as_bytes(), expected);
        self.present & matched
    }
}

/// Equal stored bytes. Not constant-time, so do not use it to check a
/// credential.
impl<const N: usize> PartialEq for TokenBuf<N> {
    fn eq(&self, other: &Self) -> bool {
        crate::status::bytes_eq(self.as_bytes(), other.as_bytes())
    }
}

impl<const N: usize> Eq for TokenBuf<N> {}

#[cfg(test)]
mod tests {
    use super::{TokenBuf, TokenSlot};

    #[test]
    fn clear_and_shrink_zero_every_unused_credential_byte() {
        let mut slot: TokenSlot<64> = TokenSlot::EMPTY;
        slot.put_into(Some(b"super-secret-bearer-token-value"));
        assert_eq!(slot.as_bytes().map(<[u8]>::len), Some(31));
        assert!(slot
            .text
            .bytes
            .get(31..)
            .is_some_and(|tail| tail.iter().all(|&b| b == 0)));

        // Overwriting with a shorter token zeroes every stale tail byte.
        slot.put_into(Some(b"tiny"));
        assert_eq!(slot.as_bytes(), Some(&b"tiny"[..]));
        assert!(slot
            .text
            .bytes
            .get(4..)
            .is_some_and(|tail| tail.iter().all(|&b| b == 0)));

        // Clearing the slot zeroes every backing byte.
        slot.put_into(None);
        assert_eq!(slot.as_bytes(), None);
        assert!(slot.text.bytes.iter().all(|&b| b == 0));

        // Direct TokenBuf copy_from_bytes and clear zero trailing and full bytes.
        let mut tok = TokenBuf::<64>::EMPTY;
        assert_eq!(tok.copy_from_bytes(b"another-secret-token"), Ok(()));
        assert_eq!(tok.expose_secret(), b"another-secret-token");
        assert_eq!(tok.copy_from_bytes(b"ok"), Ok(()));
        assert_eq!(tok.expose_secret(), b"ok");
        assert!(tok
            .text
            .bytes
            .get(2..)
            .is_some_and(|tail| tail.iter().all(|&b| b == 0)));
        tok.clear();
        assert_eq!(tok.len(), 0);
        assert!(tok.text.bytes.iter().all(|&b| b == 0));
    }
}
