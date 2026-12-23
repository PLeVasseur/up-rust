// SPDX-License-Identifier: Apache-2.0
//! Fixed-capacity byte strings and byte-wise equality.

use super::UAttributesError;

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

/// At most `N` bytes. Text that does not fit is refused, never shortened.
#[must_use]
#[derive(Clone)]
pub(crate) struct BoundedText<const N: usize> {
    length: usize,
    bytes: [u8; N],
}

impl<const N: usize> BoundedText<N> {
    /// Copy `text`, or `None` if it is longer than `N` bytes.
    #[must_use]
    pub(crate) fn from_bytes(text: &[u8]) -> Option<BoundedText<N>> {
        if text.len() > N {
            return None;
        }
        let mut bytes = [0u8; N];
        let mut index: usize = 0;
        while index < text.len() {
            match text.get(index) {
                Some(byte) => match bytes.get_mut(index) {
                    Some(slot) => *slot = *byte,
                    None => return None,
                },
                None => return None,
            }
            match index.checked_add(1) {
                Some(next) => index = next,
                None => return None,
            }
        }
        Some(BoundedText {
            length: text.len(),
            bytes,
        })
    }

    /// The stored bytes.
    #[must_use]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self.bytes.as_slice().get(..self.length) {
            Some(bytes) => bytes,
            // Unreachable: `from_bytes` keeps `length` within `N`.
            None => &[],
        }
    }

    #[must_use]
    pub(crate) const fn len(&self) -> usize {
        self.length
    }
}

/// An owned token of at most `N` bytes, the storage of
/// [`UAttributes<N>`](super::UAttributes). Only presence is validated; the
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

    /// Materialize a credential only at a same-capacity transport boundary.
    #[inline(always)]
    pub(super) fn snapshot(&self) -> Self {
        Self {
            text: self.text.clone(),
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
