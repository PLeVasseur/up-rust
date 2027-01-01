// SPDX-License-Identifier: Apache-2.0
//! Uniform move-only custody refusal carriers, publication exposure, and settled commit errors
//! for `#![no_std]` bindings.
#![forbid(unsafe_code)]

use crate::tx_envelope::PublishError;
use core::fmt;
use up_core::status::NonZeroStatusCode;
use up_core::{LeaseError, RefusalCode, UStatusCode};

pub use up_core::lease::{CommitExposure as Exposure, SettledCommitError};

/// Move-only custody refusal returning an unconsumed resource `T` alongside a settled error `E`.
///
/// Intentionally `!Copy`, `!Clone`, and `!core::error::Error`, so bare `?` cannot silently drop
/// a retained handle, mapping owner, storage pool, or ledger key. Recover `T` via
/// [`Self::into_inner`] or [`Self::into_parts`], or explicitly relinquish it via
/// [`Self::abandon`] or [`ResultCustodyExt::abandon_err`].
///
/// `Debug` and `Display` format only `error` and never expose bytes held inside `T`.
///
/// ```
/// use up_binding_core::CustodyRefused;
/// use up_core::{RefusalCode, UCode, UStatusCode};
///
/// let code = RefusalCode::from_code(UCode::InvalidArgument).expect("nonzero");
/// let refused = CustodyRefused::from_refusal(code, 42_u32);
/// assert_eq!(refused.error(), code);
/// assert_eq!(refused.error_ref(), &code);
/// assert_eq!(refused.status(), UStatusCode::from_code(UCode::InvalidArgument));
/// assert_eq!(*refused.inner(), 42);
/// assert_eq!(refused.into_inner(), 42);
/// ```
///
/// ```compile_fail,E0277
/// fn is_error<E: core::error::Error>() {}
/// is_error::<up_binding_core::CustodyRefused<up_core::RefusalCode, u32>>();
/// ```
#[must_use = "inspect the refusal and recover or explicitly abandon the retained resource"]
#[derive(PartialEq, Eq)]
pub struct CustodyRefused<E, T> {
    error: E,
    value: T,
}

impl<E, T> CustodyRefused<E, T> {
    /// Pair any typed application error (including borrowing error types without `'static`)
    /// with the retained resource.
    ///
    /// Use [`Self::from_status`] when pairing a raw [`UStatusCode`] so `OK` is normalized
    /// fail-closed to [`UStatusCode::INTERNAL`], or [`Self::from_refusal`] for [`RefusalCode`].
    pub const fn from_error(error: E, value: T) -> Self {
        Self { error, value }
    }

    /// Borrow the settled error without releasing custody of the resource.
    #[must_use]
    pub const fn error_ref(&self) -> &E {
        &self.error
    }

    /// Borrow the retained resource without releasing custody.
    #[must_use]
    pub const fn inner(&self) -> &T {
        &self.value
    }

    /// Recover the retained resource, discarding the error value.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }

    /// Decompose into `(error, value)` so the caller handles both explicitly.
    #[must_use]
    pub fn into_parts(self) -> (E, T) {
        (self.error, self.value)
    }

    /// Explicitly drop the retained resource and return the settled error.
    #[must_use]
    pub fn abandon(self) -> E {
        let Self { error, value } = self;
        drop(value);
        error
    }
}

impl<E: Copy, T> CustodyRefused<E, T> {
    /// Copy the settled error while retaining custody of the resource.
    #[must_use]
    pub const fn error(&self) -> E {
        self.error
    }
}

impl<T> CustodyRefused<RefusalCode, T> {
    /// Pair a statically nonzero refusal code with its retained resource.
    pub const fn from_refusal(error: RefusalCode, value: T) -> Self {
        Self { error, value }
    }

    /// Convert the refusal code to [`UStatusCode`] while retaining custody of the resource.
    pub const fn status(&self) -> UStatusCode {
        UStatusCode::from_code(self.error.code())
    }
}

impl<T> CustodyRefused<UStatusCode, T> {
    /// Pair a [`UStatusCode`] with its retained resource, normalizing raw [`UStatusCode::OK`]
    /// fail-closed to [`UStatusCode::INTERNAL`].
    pub const fn from_status(status: UStatusCode, value: T) -> Self {
        Self::from_error(
            NonZeroStatusCode::from_status_or_internal(status).as_status_code(),
            value,
        )
    }

    /// Return the nonzero [`UStatusCode`] while retaining custody of the resource.
    pub const fn status(&self) -> UStatusCode {
        self.error
    }
}

impl<E: fmt::Debug, T> fmt::Debug for CustodyRefused<E, T> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustodyRefused")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl<E: fmt::Display, T> fmt::Display for CustodyRefused<E, T> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

/// Explicit opt-in extension for relinquishing retained custody on `Err` so callers can propagate
/// the settled error with `?` while preserving publication [`Exposure`] (including non-retryable
/// [`Exposure::Uncertain`]).
///
/// Never runs implicitly on bare `?`: [`CustodyRefused`] and [`PublishError`] remain
/// `!core::error::Error`.
///
/// ```
/// use up_binding_core::{CustodyRefused, ResultCustodyExt};
/// use up_core::{RefusalCode, UCode};
///
/// fn step() -> Result<u32, RefusalCode> {
///     let res: Result<u32, CustodyRefused<RefusalCode, u8>> = Err(CustodyRefused::from_refusal(
///         RefusalCode::from_code(UCode::Unavailable).expect("refusal"),
///         7,
///     ));
///     res.abandon_err()?;
///     Ok(1)
/// }
///
/// assert_eq!(step(), Err(RefusalCode::UNAVAILABLE));
/// ```
///
/// Bare `?` without explicit `.abandon_err()` still fails to compile:
///
/// ```compile_fail,E0277
/// use up_binding_core::CustodyRefused;
/// use up_core::RefusalCode;
///
/// fn bare_try() -> Result<u32, RefusalCode> {
///     let res: Result<u32, CustodyRefused<RefusalCode, u8>> =
///         Err(CustodyRefused::from_refusal(RefusalCode::UNAVAILABLE, 7));
///     res?;
///     Ok(1)
/// }
/// ```
pub trait ResultCustodyExt<Ok, Settled> {
    /// Explicitly drop any retained resource on `Err` and return the settled error.
    ///
    /// For [`PublishError`] and [`LeaseError`], returns [`SettledCommitError`]
    /// preserving [`Exposure::Uncertain`] so post-exposure uncertainty is never
    /// collapsed into a retryable pre-exposure status.
    ///
    /// # Errors
    ///
    /// Returns the settled error `Settled` after dropping any retained custody resource.
    #[must_use = "handle the settled error after abandoning retained custody"]
    fn abandon_err(self) -> Result<Ok, Settled>;
}

impl<Ok, E, T> ResultCustodyExt<Ok, E> for Result<Ok, CustodyRefused<E, T>> {
    #[inline]
    fn abandon_err(self) -> Result<Ok, E> {
        match self {
            Ok(value) => Ok(value),
            Err(refused) => Err(refused.abandon()),
        }
    }
}

impl<Ok, H> ResultCustodyExt<Ok, SettledCommitError> for Result<Ok, PublishError<H>> {
    #[inline]
    fn abandon_err(self) -> Result<Ok, SettledCommitError> {
        match self {
            Ok(value) => Ok(value),
            Err(PublishError::NotExposed { code, backing }) => {
                drop(backing);
                Err(SettledCommitError::from_nonzero(
                    code.to_nonzero(),
                    Exposure::NotExposed,
                ))
            }
            Err(PublishError::ExposedOrConsumed { code, exposure }) => Err(
                SettledCommitError::from_nonzero(code.to_nonzero(), exposure),
            ),
        }
    }
}

impl<Ok, T> ResultCustodyExt<Ok, SettledCommitError> for Result<Ok, LeaseError<T>> {
    #[inline]
    fn abandon_err(self) -> Result<Ok, SettledCommitError> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => Err(error.into_settled()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::REFUSAL_FAILED_PRECONDITION;
    use up_core::status::FaultClass;
    use up_core::UCode;

    #[test]
    fn status_refusals_normalize_only_success_before_propagation() {
        for raw in [0, i32::MIN, -42, 1, 99, i32::MAX] {
            let status = UStatusCode::from_raw(raw);
            let expected = if raw == 0 {
                UStatusCode::INTERNAL
            } else {
                status
            };
            let refused = CustodyRefused::from_status(status, 7u32);
            assert_eq!(refused.status(), expected);
            assert_eq!(refused.error(), expected);
            assert!(!refused.status().is_ok());
            assert_eq!(refused.into_inner(), 7);
            let result = Err::<(), _>(CustodyRefused::from_status(status, 7u32));
            assert_eq!(result.abandon_err(), Err(expected));
        }
    }

    #[test]
    fn application_errors_and_borrowed_errors_and_resources_are_preserved() {
        #[derive(Debug, PartialEq)]
        struct ApplicationError(i32);

        let borrowed = ApplicationError(4);
        assert_eq!(
            CustodyRefused::from_error(&borrowed, 7).abandon(),
            &borrowed
        );
        let mut resource = 7;
        let refused = CustodyRefused::from_error(ApplicationError(0), &mut resource);
        *refused.into_inner() = 9;
        assert_eq!(resource, 9);
        let result = Err::<(), _>(CustodyRefused::from_error(ApplicationError(0), 7));
        assert_eq!(result.abandon_err(), Err(ApplicationError(0)));
    }

    #[test]
    fn publish_error_and_lease_error_abandon_preserve_exposure_and_status() {
        let uncertain_err: PublishError<u32> = PublishError::ExposedOrConsumed {
            code: RefusalCode::UNAVAILABLE,
            exposure: Exposure::Uncertain,
        };
        assert_eq!(uncertain_err.code(), RefusalCode::UNKNOWN);
        assert!(!uncertain_err.code().is_retryable());
        let uncertain: Result<(), PublishError<u32>> = Err(uncertain_err);
        let settled = uncertain.abandon_err().expect_err("settled");
        assert_eq!(settled.status(), UStatusCode::UNKNOWN);
        assert!(!settled.status().is_retryable());
        assert_eq!(settled.nonzero_status(), NonZeroStatusCode::UNKNOWN);
        assert_eq!(
            settled.raw_status_for_diagnostics(),
            NonZeroStatusCode::UNAVAILABLE
        );
        assert_eq!(settled.exposure(), Exposure::Uncertain);
        assert!(!settled.is_safe_to_retry());
        assert_eq!(settled.fault_class(), FaultClass::Integrity);

        let pre: Result<(), PublishError<u32>> = Err(PublishError::NotExposed {
            code: RefusalCode::UNAVAILABLE,
            backing: 12u32,
        });
        let settled_pre = pre.abandon_err().expect_err("settled pre");
        assert_eq!(settled_pre.status(), UStatusCode::UNAVAILABLE);
        assert_eq!(
            settled_pre.raw_status_for_diagnostics(),
            NonZeroStatusCode::UNAVAILABLE
        );
        assert_eq!(settled_pre.exposure(), Exposure::NotExposed);
        assert!(settled_pre.is_safe_to_retry());
        assert_eq!(settled_pre.fault_class(), FaultClass::Transient);

        let lease_err: Result<(), LeaseError<u32>> =
            Err(LeaseError::returned(UStatusCode::FAILED_PRECONDITION, 55));
        assert_eq!(
            lease_err.abandon_err(),
            Err(SettledCommitError::not_exposed(
                UStatusCode::FAILED_PRECONDITION
            ))
        );

        let lease_uncertain: Result<(), LeaseError<u32>> =
            Err(LeaseError::uncertain(UStatusCode::UNAVAILABLE));
        let settled_lease = lease_uncertain.abandon_err().expect_err("uncertain lease");
        assert_eq!(settled_lease.status(), UStatusCode::UNKNOWN);
        assert!(!settled_lease.status().is_retryable());
        assert_eq!(settled_lease.nonzero_status(), NonZeroStatusCode::UNKNOWN);
        assert_eq!(
            settled_lease.raw_status_for_diagnostics(),
            NonZeroStatusCode::UNAVAILABLE
        );
        assert_eq!(settled_lease.exposure(), Exposure::Uncertain);
        assert!(!settled_lease.is_safe_to_retry());
        assert_eq!(settled_lease.fault_class(), FaultClass::Integrity);
        assert_eq!(UStatusCode::from(settled_lease), UStatusCode::UNKNOWN);

        assert_eq!(
            SettledCommitError::new(UStatusCode::OK, Exposure::NotExposed),
            None
        );
        assert_eq!(
            SettledCommitError::not_exposed(UStatusCode::OK).status(),
            UStatusCode::INTERNAL
        );
        let unc_ok = SettledCommitError::uncertain(UStatusCode::OK);
        assert_eq!(unc_ok.status(), UStatusCode::UNKNOWN);
        assert_eq!(
            unc_ok.raw_status_for_diagnostics(),
            NonZeroStatusCode::INTERNAL
        );
        assert_eq!(unc_ok.exposure(), Exposure::Uncertain);
        let pre_aborted = SettledCommitError::not_exposed(RefusalCode::ABORTED.to_status_code());
        assert_eq!(pre_aborted.status(), UStatusCode::ABORTED);
        assert_eq!(
            pre_aborted.raw_status_for_diagnostics(),
            NonZeroStatusCode::ABORTED
        );
        assert_eq!(pre_aborted.exposure(), Exposure::NotExposed);
    }

    #[test]
    fn custody_refused_accessors_redaction_and_display() {
        let refused =
            CustodyRefused::from_refusal(REFUSAL_FAILED_PRECONDITION, "secret-token-bytes");
        assert_eq!(refused.error(), REFUSAL_FAILED_PRECONDITION);
        assert_eq!(refused.error_ref(), &REFUSAL_FAILED_PRECONDITION);
        assert_eq!(
            refused.status(),
            UStatusCode::from_code(UCode::FailedPrecondition)
        );
        assert_eq!(*refused.inner(), "secret-token-bytes");

        let dbg = std::format!("{refused:?}");
        let disp = std::format!("{refused}");
        assert!(!dbg.contains("secret-token-bytes"));
        assert!(!disp.contains("secret-token-bytes"));
        assert!(!disp.is_empty());

        assert_eq!(
            refused.into_parts(),
            (REFUSAL_FAILED_PRECONDITION, "secret-token-bytes")
        );

        let status_refused =
            CustodyRefused::from_status(UStatusCode::from_code(UCode::Internal), 42u32);
        assert_eq!(
            status_refused.status(),
            UStatusCode::from_code(UCode::Internal)
        );
        assert_eq!(status_refused.into_inner(), 42);

        let abandoned = CustodyRefused::from_refusal(REFUSAL_FAILED_PRECONDITION, 99u32);
        assert_eq!(abandoned.abandon(), REFUSAL_FAILED_PRECONDITION);

        let err_res: Result<u32, CustodyRefused<RefusalCode, u32>> = Err(
            CustodyRefused::from_refusal(REFUSAL_FAILED_PRECONDITION, 123u32),
        );
        assert_eq!(err_res.abandon_err(), Err(REFUSAL_FAILED_PRECONDITION));
        let ok_res: Result<u32, CustodyRefused<RefusalCode, u32>> = Ok(7);
        assert_eq!(ok_res.abandon_err(), Ok(7));
    }
}
