// SPDX-License-Identifier: Apache-2.0
//! Uniform move-only custody refusal carrier for `#![no_std]` bindings.
#![forbid(unsafe_code)]

use core::any::Any;
use core::fmt;
use up_core::{RefusalCode, UStatusCode};

/// Move-only custody refusal returning an unconsumed resource `T` alongside a settled error `E`.
///
/// Intentionally `!Copy`, `!Clone`, and `!core::error::Error`, so bare `?` cannot silently drop
/// a retained handle, mapping owner, storage pool, or ledger key. Recover `T` via
/// [`Self::into_inner`] or [`Self::into_parts`], or explicitly relinquish it via
/// [`Self::abandon`].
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
    /// Pair an owned error with the retained resource. A [`UStatusCode::OK`] refusal
    /// becomes [`UStatusCode::INTERNAL`] before any accessor or propagation can observe it.
    /// All other codes and application errors pass through unchanged. Only the error
    /// type must be `'static` for the allocation-free type check. The resource may borrow.
    pub fn new(mut error: E, value: T) -> Self
    where
        E: 'static,
    {
        if let Some(status) = (&mut error as &mut dyn Any).downcast_mut::<UStatusCode>() {
            if status.is_ok() {
                *status = UStatusCode::INTERNAL;
            }
        }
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
    /// Return the [`UStatusCode`] while retaining custody of the resource.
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

/// Explicit opt-in extension for relinquishing a retained resource inside
/// [`CustodyRefused`] on `Err` so callers can propagate the settled error with `?`.
///
/// Never runs implicitly on bare `?`: [`CustodyRefused`] remains `!core::error::Error`.
///
/// ```
/// use up_binding_core::{CustodyRefused, ResultCustodyExt};
/// use up_core::{RefusalCode, UCode};
///
/// fn step() -> Result<u32, RefusalCode> {
///     let res: Result<u32, CustodyRefused<RefusalCode, u8>> =
///         Err(CustodyRefused::new(RefusalCode::from_code(UCode::Unavailable).expect("refusal"), 7));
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
///         Err(CustodyRefused::new(RefusalCode::UNAVAILABLE, 7));
///     res?;
///     Ok(1)
/// }
/// ```
pub trait ResultCustodyExt<Ok, Settled> {
    /// Explicitly drop any retained resource on `Err` and return the settled error.
    ///
    /// # Errors
    ///
    /// Returns the settled error `Settled` after dropping the retained custody resource.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::REFUSAL_FAILED_PRECONDITION;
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
            let refused = CustodyRefused::new(status, 7u32);
            assert_eq!(refused.status(), expected);
            assert_eq!(refused.error(), expected);
            assert!(!refused.status().is_ok());
            assert_eq!(refused.into_inner(), 7);
            let result = Err::<(), _>(CustodyRefused::new(status, 7u32));
            assert_eq!(result.abandon_err(), Err(expected));
        }
    }

    #[test]
    fn application_errors_and_borrowed_resources_are_preserved() {
        #[derive(Debug, PartialEq)]
        struct ApplicationError(i32);

        let mut resource = 7;
        let refused = CustodyRefused::new(ApplicationError(0), &mut resource);
        *refused.into_inner() = 9;
        assert_eq!(resource, 9);
        let result = Err::<(), _>(CustodyRefused::new(ApplicationError(0), 7));
        assert_eq!(result.abandon_err(), Err(ApplicationError(0)));
    }

    #[test]
    fn custody_refused_accessors_redaction_and_display() {
        let refused = CustodyRefused::new(REFUSAL_FAILED_PRECONDITION, "secret-token-bytes");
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

        let status_refused = CustodyRefused::new(UStatusCode::from_code(UCode::Internal), 42u32);
        assert_eq!(
            status_refused.status(),
            UStatusCode::from_code(UCode::Internal)
        );
        assert_eq!(status_refused.into_inner(), 42);

        let abandoned = CustodyRefused::new(REFUSAL_FAILED_PRECONDITION, 99u32);
        assert_eq!(abandoned.abandon(), REFUSAL_FAILED_PRECONDITION);

        let err_res: Result<u32, CustodyRefused<RefusalCode, u32>> =
            Err(CustodyRefused::new(REFUSAL_FAILED_PRECONDITION, 123u32));
        assert_eq!(err_res.abandon_err(), Err(REFUSAL_FAILED_PRECONDITION));
        let ok_res: Result<u32, CustodyRefused<RefusalCode, u32>> = Ok(7);
        assert_eq!(ok_res.abandon_err(), Ok(7));
    }
}
