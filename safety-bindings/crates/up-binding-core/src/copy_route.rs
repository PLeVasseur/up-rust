// SPDX-License-Identifier: Apache-2.0
//! The one private copy that a reader takes when it does not trust the writer.
#![forbid(unsafe_code)]

use core::fmt;
use up_core::{UCode, UStatusCode};

/// A private copy of one payload of up to `CAP` bytes.
///
/// A route with [`AdmissionPath::SnapshotUntrustedWriter`](up_core::frame::AdmissionPath) copies the payload
/// out of the slot once, while it holds the loan, and then parses only the copy. A reader that is
/// handed the slice cannot tell whether the memory behind it changes, so the loan has to exclude the
/// writer: see [`WriterTrust`](crate::WriterTrust).
///
/// In v0.1, [`Snapshot::capture`] copies a borrowed payload slice only. It does **not** implement a
/// racing-writer coherent header-plus-payload seqlock snapshot.
///
/// It is neither `Copy` nor `Clone`, because that would be another copy of the payload. `Debug` prints
/// the length only.
///
/// ```
/// use up_binding_core::Snapshot;
///
/// let mut copy = Snapshot::<8>::new();
/// copy.capture(Some(b"speed"))?;
/// assert_eq!(copy.payload(), Some(&b"speed"[..]));
/// copy.capture(None)?;
/// assert_eq!(copy.payload(), None);
/// # Ok::<(), up_core::UStatusCode>(())
/// ```
///
/// ```compile_fail,E0599
/// use up_binding_core::Snapshot;
///
/// let copy = Snapshot::<8>::new();
/// let _dup = copy.clone();
/// ```
#[must_use]
pub struct Snapshot<const CAP: usize> {
    bytes: [u8; CAP],
    len: Option<usize>,
}

impl<const CAP: usize> Snapshot<CAP> {
    /// An empty buffer, which holds an absent payload.
    pub const fn new() -> Self {
        Snapshot {
            bytes: [0; CAP],
            len: None,
        }
    }

    /// Replaces the content by one private copy of the borrowed `payload` slice. Nothing of the
    /// earlier content is left.
    ///
    /// This copies the borrowed payload slice only; it does not attest to a racing-writer coherent
    /// header-plus-payload snapshot.
    ///
    /// # Errors
    ///
    /// [`UCode::ResourceExhausted`] when the payload is longer than `CAP`. The content is unchanged.
    pub fn capture(&mut self, payload: Option<&[u8]>) -> Result<(), UStatusCode> {
        let bytes = payload.unwrap_or_default();
        let (front, rest) = self
            .bytes
            .split_at_mut_checked(bytes.len())
            .ok_or(UCode::ResourceExhausted)?;
        front.copy_from_slice(bytes);
        crate::uninit::volatile_zero(rest);
        self.len = payload.map(<[u8]>::len);
        Ok(())
    }

    /// The copy. `None` is an absent payload and `Some(&[])` an empty one.
    #[must_use]
    pub fn payload(&self) -> Option<&[u8]> {
        self.len.and_then(|len| self.bytes.get(..len))
    }
}

impl<const CAP: usize> Default for Snapshot<CAP> {
    fn default() -> Self {
        Snapshot::new()
    }
}

impl<const CAP: usize> fmt::Debug for Snapshot<CAP> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("payload_len", &self.len)
            .field("capacity", &CAP)
            .finish()
    }
}
