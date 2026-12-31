// SPDX-License-Identifier: Apache-2.0
//! Who may write to a shared slot, and what follows for its readers.
#![forbid(unsafe_code)]

use up_core::frame::AdmissionPath;
use up_core::{UCode, UStatusCode};

/// What the integrator states about the writers of a route.
///
/// This is a declaration and not a measurement: shared memory excludes a writer by protocol and not by
/// memory protection. The admission path follows from it, so the two cannot contradict each other.
///
/// ```
/// use up_binding_core::WriterTrust;
/// use up_core::frame::AdmissionPath;
/// use up_core::UCode;
///
/// let sealed = WriterTrust::TrustedSealed.admission_path();
/// assert_eq!(sealed, Ok(AdmissionPath::DirectTrustedSealed));
/// let racing = WriterTrust::Unrestricted.admission_path();
/// assert_eq!(racing, Err(UCode::FailedPrecondition.into()));
/// ```
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum WriterTrust {
    /// A closed set of trusted writers that leave a sent slot alone.
    TrustedSealed,
    /// Writers that follow the loan protocol, but whose bytes no decision may read twice.
    LoanExclusive,
    /// A writer that may change a slot after sending it.
    Unrestricted,
}

impl WriterTrust {
    /// How readers have to access the payload: in place, or through one private copy
    /// ([`Snapshot`](crate::Snapshot)).
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] for [`WriterTrust::Unrestricted`]. A copy that is taken while a
    /// writer runs may be torn, so such a route is refused at setup.
    #[must_use = "refuse the route"]
    pub const fn admission_path(self) -> Result<AdmissionPath, UStatusCode> {
        match self {
            WriterTrust::TrustedSealed => Ok(AdmissionPath::DirectTrustedSealed),
            WriterTrust::LoanExclusive => Ok(AdmissionPath::SnapshotUntrustedWriter),
            WriterTrust::Unrestricted => Err(UStatusCode::from_code(UCode::FailedPrecondition)),
        }
    }
}
