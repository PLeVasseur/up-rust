// SPDX-License-Identifier: Apache-2.0
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(not(target_has_atomic = "32"))]
use crate::platform::REFUSAL_UNIMPLEMENTED;
#[cfg(target_has_atomic = "32")]
use crate::platform::{REFUSAL_ABORTED, REFUSAL_FAILED_PRECONDITION, REFUSAL_RESOURCE_EXHAUSTED};
use core::fmt;
use core::marker::PhantomPinned;
use core::mem::ManuallyDrop;
use core::pin::Pin;
#[cfg(target_has_atomic = "32")]
use core::sync::atomic::{AtomicU32, Ordering};
use up_core::RefusalCode;

#[cfg(target_has_atomic = "32")]
const REVOKED_BIT: u32 = 1u32 << 31;
#[cfg(target_has_atomic = "32")]
const COUNT_MASK: u32 = REVOKED_BIT - 1; // max 2^31 - 1 concurrent entries

/// Non-blocking lock-free `AtomicU32` revocation and quiescence fence (`UPProtocol.Platform.RevokeFence`).
/// Revocation never waits for active callbacks. A supervisor drains them separately.
#[must_use]
pub struct RevokeFence {
    #[cfg(target_has_atomic = "32")]
    state: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    wake_debt: AtomicU32,
}

/// Non-`Clone`, move-only RAII guard attesting one active entry into a [`RevokeFence`].
/// Leaving decrements the in-flight counter (`Release`) and latches `wake_debt` when the last
/// active holder leaves a revoked fence.
#[must_use]
pub struct Active<'a> {
    fence: &'a RevokeFence,
}

impl RevokeFence {
    /// Construct an open, idle fence (`state == 0`, `wake_debt == 0`).
    pub const fn new() -> Self {
        Self {
            #[cfg(target_has_atomic = "32")]
            state: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            wake_debt: AtomicU32::new(0),
        }
    }

    /// Atomically acquire an active guard iff not revoked and count `< COUNT_MASK` (bounded CAS).
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if revoked, `ResourceExhausted` at saturation,
    /// `Aborted` on failed CAS, `Unimplemented` without 32-bit atomics).
    pub fn try_enter(&self) -> Result<Active<'_>, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let state = self.state.load(Ordering::Relaxed);
            if state & REVOKED_BIT != 0 {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            if state == COUNT_MASK {
                return Err(REFUSAL_RESOURCE_EXHAUSTED);
            }
            self.state
                .compare_exchange(
                    state,
                    state.wrapping_add(1),
                    Ordering::Acquire,
                    Ordering::Relaxed,
                )
                .map_err(|_| REFUSAL_ABORTED)?;
            Ok(Active { fence: self })
        }
    }

    /// Permanently close admission (`AcqRel` `fetch_or(REVOKED_BIT)`). Idempotent and non-blocking.
    pub fn revoke(&self) {
        #[cfg(target_has_atomic = "32")]
        self.state.fetch_or(REVOKED_BIT, Ordering::AcqRel);
    }

    /// True iff `REVOKED_BIT` is set AND active count is `0` (`Acquire` load).
    #[must_use]
    /// When waking a waiter, poll [`Self::take_wake_debt`] before this check.
    /// The last guard decrements the count before it publishes the wake.
    pub fn is_quiescent(&self) -> bool {
        #[cfg(target_has_atomic = "32")]
        {
            self.state.load(Ordering::Acquire) == REVOKED_BIT
        }
        #[cfg(not(target_has_atomic = "32"))]
        {
            false
        }
    }

    /// Consume latched wake debt (`AcqRel` swap `0`), reporting whether a last-leave wake is pending.
    #[must_use]
    pub fn take_wake_debt(&self) -> bool {
        #[cfg(target_has_atomic = "32")]
        {
            self.wake_debt.swap(0, Ordering::AcqRel) != 0
        }
        #[cfg(not(target_has_atomic = "32"))]
        {
            false
        }
    }
}

impl Default for RevokeFence {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        #[cfg(target_has_atomic = "32")]
        if self.fence.state.fetch_sub(1, Ordering::Release) == (REVOKED_BIT | 1) {
            self.fence.wake_debt.store(1, Ordering::Release);
        }
    }
}

#[cfg(target_has_atomic = "32")]
const FLAG_FOREIGN_DISABLED: u32 = 1 << 0;
#[cfg(target_has_atomic = "32")]
const FLAG_CALLBACKS_JOINED: u32 = 1 << 1;
#[cfg(target_has_atomic = "32")]
const FLAG_SAMPLES_RETURNED: u32 = 1 << 2;
#[cfg(target_has_atomic = "32")]
const FLAG_DEVICE_COMPLETED: u32 = 1 << 3;
#[cfg(target_has_atomic = "32")]
const ALL_L03_CONFIRMED: u32 =
    FLAG_FOREIGN_DISABLED | FLAG_CALLBACKS_JOINED | FLAG_SAMPLES_RETURNED | FLAG_DEVICE_COMPLETED;
#[cfg(target_has_atomic = "32")]
const FLAG_DESTROYED: u32 = 1 << 4;

/// Pinned, single-generation owner for foreign resources. Only the supervisor should hold
/// this owner. Give callbacks admission guards, never authority to confirm completion.
/// Confirmations are observations supplied by that supervisor after revocation.
/// Confirmations made before revocation are ignored. Do not confirm a condition until
/// it is permanent for this generation, including effects of remaining active entries.
///
/// * Holds `T` inside `ManuallyDrop<T>` from construction; must be pinned before registration.
/// * `try_destroy` destroys `T` **exactly once** ONLY after `RevokeFence::is_quiescent()` AND
///   all four L03 completion barriers (foreign sources disabled, callbacks joined through
///   destruction, all loaned samples returned, device/physical completion observed).
/// * `Drop` NEVER blocks and NEVER destroys an unconfirmed `T`: it invokes `fence.revoke()`
///   and suppresses the destructor. This can leak owned resources. The enclosing storage
///   itself still expires on drop. Keep pinned storage alive externally while any foreign
///   pointer or callback could refer to it. Do not register on targets without 32-bit CAS.
///
/// ```compile_fail,E0502
/// use up_binding_core::platform::PinnedForeignOwner;
/// let mut owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(()));
/// let active = owner.as_ref().try_enter();
/// let _ = owner.as_mut().try_destroy();
/// drop(active);
/// ```
#[must_use]
pub struct PinnedForeignOwner<T> {
    #[cfg_attr(
        not(target_has_atomic = "32"),
        allow(dead_code, reason = "32-bit atomics are required to claim destruction")
    )]
    storage: ManuallyDrop<T>,
    fence: RevokeFence,
    #[cfg(target_has_atomic = "32")]
    flags: AtomicU32,
    _pin: PhantomPinned,
}

impl<T> PinnedForeignOwner<T> {
    /// Construct inert pinned storage before foreign registration.
    pub const fn new_unregistered(value: T) -> Self {
        Self {
            storage: ManuallyDrop::new(value),
            fence: RevokeFence::new(),
            #[cfg(target_has_atomic = "32")]
            flags: AtomicU32::new(0),
            _pin: PhantomPinned,
        }
    }

    /// Acquire a non-`Clone` active guard against this owner's [`RevokeFence`].
    ///
    /// # Errors
    /// As for [`RevokeFence::try_enter`].
    pub fn try_enter(self: Pin<&Self>) -> Result<Active<'_>, RefusalCode> {
        self.get_ref().fence.try_enter()
    }

    /// Non-blocking revocation from any thread or callback (never blocks or awaits!).
    pub fn revoke(self: Pin<&Self>) {
        self.get_ref().fence.revoke();
    }

    #[cfg(target_has_atomic = "32")]
    fn confirm(&self, flag: u32) {
        if self.fence.state.load(Ordering::Acquire) & REVOKED_BIT != 0 {
            self.flags.fetch_or(flag, Ordering::Release);
        }
    }

    /// After revocation, confirm all foreign event sources are disabled.
    pub fn mark_foreign_disabled(self: Pin<&Self>) {
        #[cfg(target_has_atomic = "32")]
        self.get_ref().confirm(FLAG_FOREIGN_DISABLED);
    }

    /// After revocation, confirm all callbacks have completed, including destruction.
    pub fn mark_callbacks_joined(self: Pin<&Self>) {
        #[cfg(target_has_atomic = "32")]
        self.get_ref().confirm(FLAG_CALLBACKS_JOINED);
    }

    /// After revocation, confirm all loaned samples have been returned.
    pub fn mark_samples_returned(self: Pin<&Self>) {
        #[cfg(target_has_atomic = "32")]
        self.get_ref().confirm(FLAG_SAMPLES_RETURNED);
    }

    /// After revocation, confirm physical device completion.
    pub fn mark_device_completed(self: Pin<&Self>) {
        #[cfg(target_has_atomic = "32")]
        self.get_ref().confirm(FLAG_DEVICE_COMPLETED);
    }

    /// Destroy `T` in place on the authorized thread iff quiescent, all L03 barriers confirmed,
    /// and not previously destroyed.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if not quiescent, missing L03 confirmation, or already destroyed,
    /// `Unimplemented` without 32-bit CAS).
    pub fn try_destroy(self: Pin<&mut Self>) -> Result<(), RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if !self.as_ref().get_ref().fence.is_quiescent() {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            if self
                .as_ref()
                .get_ref()
                .flags
                .compare_exchange(
                    ALL_L03_CONFIRMED,
                    ALL_L03_CONFIRMED | FLAG_DESTROYED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            // SAFETY: Admission is closed and drained, all four barriers were observed, and the destruction claim is unique.
            let this = unsafe { self.get_unchecked_mut() };
            // SAFETY: The unique destruction claim precedes drop, even on unwind, and no path reads or moves storage afterwards.
            unsafe { ManuallyDrop::drop(&mut this.storage) };
            Ok(())
        }
    }
}

impl fmt::Debug for RevokeFence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("RevokeFence");
        #[cfg(target_has_atomic = "32")]
        d.field("state", &self.state)
            .field("wake_debt", &self.wake_debt);
        d.finish()
    }
}
impl fmt::Debug for Active<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Active")
            .field("fence", &self.fence)
            .finish()
    }
}
impl<T> fmt::Debug for PinnedForeignOwner<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("PinnedForeignOwner");
        d.field("fence", &self.fence);
        #[cfg(target_has_atomic = "32")]
        d.field("flags", &self.flags);
        d.finish_non_exhaustive()
    }
}

impl<T> Drop for PinnedForeignOwner<T> {
    fn drop(&mut self) {
        // Non-blocking fence only; never blocks and never drops an unconfirmed foreign handle!
        self.fence.revoke();
    }
}

#[cfg(all(target_has_atomic = "32", any(test, kani)))]
mod checks {
    use super::*;
    use core::cell::Cell;

    fn assert_enter_refused(fence: &RevokeFence, expected: RefusalCode) {
        let entered = match fence.try_enter() {
            Ok(active) => {
                drop(active);
                true
            }
            Err(code) => {
                assert_eq!(code, expected);
                false
            }
        };
        assert!(!entered);
    }

    fn fence_transitions() -> Result<(), RefusalCode> {
        let f = RevokeFence::new();
        assert!(!f.is_quiescent());
        f.state.store(COUNT_MASK, Ordering::Relaxed);
        assert_enter_refused(&f, REFUSAL_RESOURCE_EXHAUSTED);
        f.state.store(0, Ordering::Relaxed);
        let a = f.try_enter()?;
        let b = f.try_enter()?;
        f.revoke();
        drop(a);
        assert!(!f.is_quiescent());
        assert!(!f.take_wake_debt());
        assert_enter_refused(&f, REFUSAL_FAILED_PRECONDITION);
        drop(b);
        assert!(f.is_quiescent());
        assert!(f.take_wake_debt());
        f.revoke();
        assert!(!f.take_wake_debt());
        assert!(f.is_quiescent());
        Ok(())
    }

    #[test]
    fn saturation_revoke_and_last_leave() -> Result<(), RefusalCode> {
        fence_transitions()
    }

    #[cfg(kani)]
    #[kani::proof]
    fn kani_revoke_fence_saturation_and_quiescence() {
        assert!(fence_transitions().is_ok());
        let f = RevokeFence::new();
        let state: u32 = kani::any();
        f.state.store(state, Ordering::Relaxed);
        assert_eq!(f.is_quiescent(), state == REVOKED_BIT);
        f.revoke();
        assert_eq!(f.is_quiescent(), state & COUNT_MASK == 0);
        assert_enter_refused(&f, REFUSAL_FAILED_PRECONDITION);
    }

    struct Tracked<'a>(&'a Cell<u32>);
    impl Drop for Tracked<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get().wrapping_add(1));
        }
    }
    fn confirmed(mask: u32) {
        let count = Cell::new(0);
        {
            let mut owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Tracked(&count)));
            owner.as_ref().mark_samples_returned();
            assert!(owner.as_mut().try_destroy().is_err());
            let active = match owner.as_ref().try_enter() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            owner.as_ref().revoke();
            if mask & 1 != 0 {
                owner.as_ref().mark_foreign_disabled();
            }
            if mask & 2 != 0 {
                owner.as_ref().mark_callbacks_joined();
            }
            if mask & 4 != 0 {
                owner.as_ref().mark_samples_returned();
            }
            if mask & 8 != 0 {
                owner.as_ref().mark_device_completed();
            }
            assert!(!owner.as_ref().get_ref().fence.is_quiescent());
            drop(active);
            assert!(owner.as_ref().get_ref().fence.is_quiescent());
            assert_eq!(owner.as_mut().try_destroy().is_ok(), mask == 15);
            assert!(owner.as_mut().try_destroy().is_err());
            let entered = match owner.as_ref().try_enter() {
                Ok(active) => {
                    drop(active);
                    true
                }
                Err(_) => false,
            };
            assert!(!entered);
        }
        assert_eq!(count.get(), u32::from(mask == 15));
    }
    #[test]
    fn all_completion_subsets_and_exact_once() {
        for mask in 0..16 {
            confirmed(mask);
        }
    }
    #[cfg(kani)]
    #[kani::proof]
    fn kani_pinned_owner_exact_once_destroy() {
        confirmed(kani::any::<u32>() & 15);
    }
}
