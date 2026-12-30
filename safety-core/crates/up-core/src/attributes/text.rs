// SPDX-License-Identifier: Apache-2.0
//! Fixed-capacity byte strings and byte-wise equality.

use super::UAttributesError;

/// Largest text length representable by the `u32` length field (`2^32 - 1`).
pub(super) const MAX_TEXT_LEN: usize = 4_294_967_295;

/// Equal lengths and equal bytes.
pub(crate) fn bytes_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut index: usize = 0;
    while index < left.len() {
        match (left.get(index), right.get(index)) {
            (Some(a), Some(b)) => {
                if *a != *b {
                    return false;
                }
            }
            _ => return false,
        }
        match index.checked_add(1) {
            Some(next) => index = next,
            None => return false,
        }
    }
    true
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
        if text.len() > N || text.len() > MAX_TEXT_LEN {
            return None;
        }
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
        Some(BoundedText {
            length: text.len() as u32,
            bytes,
        })
    }

    /// Zero every stored byte and reset length to zero.
    pub(super) fn clear(&mut self) {
        self.bytes.as_mut_slice().fill(0);
        self.length = 0;
        core::hint::black_box(&mut self.bytes);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }

    /// Overwrite storage in place with `text` and zero every trailing byte.
    /// No-op if `text` exceeds `N` or `MAX_TEXT_LEN` (callers preflight first).
    pub(super) fn copy_from_bytes(&mut self, text: &[u8]) {
        if text.len() > N || text.len() > MAX_TEXT_LEN {
            return;
        }
        let mut index: usize = 0;
        while index < text.len() {
            match (text.get(index), self.bytes.get_mut(index)) {
                (Some(value), Some(slot)) => *slot = *value,
                _ => return,
            }
            // `index < text.len() <= MAX_TEXT_LEN <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
        while index < N {
            if let Some(slot) = self.bytes.get_mut(index) {
                *slot = 0;
            }
            // `index < N <= usize::MAX`, so this never wraps.
            index = index.wrapping_add(1);
        }
        self.length = text.len() as u32;
        core::hint::black_box(&mut self.bytes);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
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
/// `Debug` shows neither the bytes nor their number. The owner is move-only,
/// so a credential is transferred by move and read through a borrow:
///
/// ```
/// use up_core::{TokenBuf, UAttributesError};
///
/// let token = TokenBuf::<8>::from_bytes(b"abc")?;
/// assert_eq!(token.as_bytes(), b"abc");
/// assert_eq!(format!("{token:?}"), "TokenBuf { capacity: 8, .. }");
/// assert_eq!(TokenBuf::<2>::from_bytes(b"abc").err(), Some(UAttributesError::TokenTooLong));
/// # Ok::<(), UAttributesError>(())
/// ```
///
/// ```compile_fail,E0382
/// let token = up_core::TokenBuf::<8>::from_bytes(b"abc")?;
/// let moved = token;
/// assert_eq!(token.len(), moved.len());
/// # Ok::<(), up_core::UAttributesError>(())
/// ```
#[must_use]
pub struct TokenBuf<const N: usize> {
    text: BoundedText<N>,
}

impl<const N: usize> TokenBuf<N> {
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

    /// Overwrite an optional token slot in place, zeroing cleared storage and unused tails.
    /// Callers must preflight `bytes` length against `N` and `MAX_TEXT_LEN`.
    pub(super) fn put_into(dst: &mut Option<Self>, bytes: Option<&[u8]>) {
        match bytes {
            None => {
                if let Some(stored) = dst {
                    stored.text.clear();
                }
                *dst = None;
            }
            Some(text) => {
                if dst.is_none() {
                    *dst = Some(Self {
                        text: BoundedText::ZERO,
                    });
                }
                if let Some(stored) = dst {
                    stored.text.copy_from_bytes(text);
                }
            }
        }
    }

    /// The stored bytes, for explicit use and never for logging.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.text.as_bytes()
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

/// Equal stored bytes. Not constant-time, so do not use it to check a
/// credential.
impl<const N: usize> PartialEq for TokenBuf<N> {
    fn eq(&self, other: &Self) -> bool {
        bytes_equal(self.as_bytes(), other.as_bytes())
    }
}

impl<const N: usize> Eq for TokenBuf<N> {}
