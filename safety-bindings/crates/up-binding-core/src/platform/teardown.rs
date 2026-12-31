// SPDX-License-Identifier: Apache-2.0
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use crate::custody::CustodyRefused;
#[cfg(not(target_has_atomic = "32"))]
use crate::platform::REFUSAL_UNIMPLEMENTED;
#[cfg(target_has_atomic = "32")]
use crate::platform::{REFUSAL_ABORTED, REFUSAL_FAILED_PRECONDITION, REFUSAL_RESOURCE_EXHAUSTED};
use crate::sync::SyncCell;
#[cfg(target_has_atomic = "32")]
use crate::sync::{AtomicU32, Ordering};
use core::fmt;
use core::marker::{PhantomData, PhantomPinned};
use core::mem::MaybeUninit;
use core::ops::{BitOr, BitOrAssign};
use core::pin::Pin;
#[cfg(not(loom))]
use core::{ops::Deref, ptr::NonNull};
use up_core::RefusalCode;

#[cfg(target_has_atomic = "32")]
const REVOKED_BIT: u32 = 1u32 << 31;
#[cfg(target_has_atomic = "32")]
const COUNT_MASK: u32 = REVOKED_BIT - 1;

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
    #[cfg(not(loom))]
    pub const fn new() -> Self {
        Self {
            #[cfg(target_has_atomic = "32")]
            state: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            wake_debt: AtomicU32::new(0),
        }
    }

    /// Construct an open, idle fence under `--cfg loom` model checking.
    #[cfg(loom)]
    pub fn new() -> Self {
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
    ///
    /// When waking a waiter, poll [`Self::take_wake_debt`] before this check.
    /// The last guard decrements the count before it publishes the wake.
    #[must_use]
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

    #[cfg(target_has_atomic = "32")]
    fn leave(&self) {
        if self.state.fetch_sub(1, Ordering::Release) == (REVOKED_BIT | 1) {
            let _ = self.wake_debt.swap(1, Ordering::Release);
        }
    }

    /// Loom-only `'static` active guard backed by `loom::sync::Arc` that enters via
    /// [`Self::try_enter`] and leaves via the production `Release` decrement on drop.
    ///
    /// # Errors
    /// As for [`Self::try_enter`].
    #[cfg(loom)]
    pub fn loom_try_enter(this: &crate::sync::Arc<Self>) -> Result<LoomActive, RefusalCode> {
        let guard = this.try_enter()?;
        core::mem::forget(guard);
        Ok(LoomActive {
            fence: crate::sync::Arc::clone(this),
        })
    }
}

/// Loom-only `'static` RAII active guard returned by [`RevokeFence::loom_try_enter`].
#[cfg(loom)]
#[must_use]
pub struct LoomActive {
    fence: crate::sync::Arc<RevokeFence>,
}

#[cfg(loom)]
impl Drop for LoomActive {
    fn drop(&mut self) {
        #[cfg(target_has_atomic = "32")]
        self.fence.leave();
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
        self.fence.leave();
    }
}

const FLAG_FOREIGN_DISABLED: u32 = 1 << 0;
const FLAG_CALLBACKS_JOINED: u32 = 1 << 1;
const FLAG_SAMPLES_RETURNED: u32 = 1 << 2;
const FLAG_DEVICE_COMPLETED: u32 = 1 << 3;
const ALL_BARRIERS_CONFIRMED: u32 =
    FLAG_FOREIGN_DISABLED | FLAG_CALLBACKS_JOINED | FLAG_SAMPLES_RETURNED | FLAG_DEVICE_COMPLETED;
#[cfg(target_has_atomic = "32")]
const FLAG_DESTROYED: u32 = 1 << 4;
#[cfg(target_has_atomic = "32")]
const FLAG_INSTALLING: u32 = 1 << 5;
#[cfg(target_has_atomic = "32")]
const FLAG_INSTALLED: u32 = 1 << 6;

/// Bitmask of teardown completion barriers observed by the supervisor for [`PinnedForeignOwner`].
///
/// Combine barriers with `|`, `|=`, or [`TeardownBarriers::union`] and supply them to
/// [`PinnedForeignOwner::confirm`] or [`PinnedForeignOwner::confirm_and_destroy`].
#[must_use]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TeardownBarriers(u32);

impl TeardownBarriers {
    /// Empty barrier set.
    pub const EMPTY: Self = Self(0);
    /// All foreign event sources are disabled.
    pub const FOREIGN_DISABLED: Self = Self(FLAG_FOREIGN_DISABLED);
    /// All foreign callbacks have completed through destruction.
    pub const CALLBACKS_JOINED: Self = Self(FLAG_CALLBACKS_JOINED);
    /// All loaned samples have been returned.
    pub const SAMPLES_RETURNED: Self = Self(FLAG_SAMPLES_RETURNED);
    /// Physical device / DMA completion has been observed.
    pub const DEVICE_COMPLETED: Self = Self(FLAG_DEVICE_COMPLETED);
    /// All four teardown completion barriers.
    pub const ALL: Self = Self(ALL_BARRIERS_CONFIRMED);

    /// Union of two teardown barrier sets.
    pub const fn union(self, other: Self) -> Self {
        Self((self.0 | other.0) & ALL_BARRIERS_CONFIRMED)
    }

    /// True iff every barrier in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// True iff no teardown barrier bit is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True iff all four teardown completion barriers are set.
    #[must_use]
    pub const fn is_all(self) -> bool {
        self.contains(Self::ALL)
    }
}

impl BitOr for TeardownBarriers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for TeardownBarriers {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

/// Move-only RAII borrow guard returned by [`PinnedForeignOwner::enter`].
///
/// Dereferences to `&T` while holding an active [`RevokeFence`] guard so
/// [`PinnedForeignOwner::try_destroy`] cannot destroy `T` until every `ActiveRef` has dropped.
/// Uses raw `NonNull<T>` rather than `&'a T` internally so dropping the guard carries no `noalias`
/// protector across the `Release` decrement.
#[must_use]
pub struct ActiveRef<'a, T> {
    #[cfg(not(loom))]
    storage: NonNull<T>,
    #[cfg(loom)]
    storage: &'a SyncCell<MaybeUninit<T>>,
    _guard: Active<'a>,
    _marker: PhantomData<&'a T>,
}

// SAFETY: `ActiveRef<'a, T>` grants shared `&T` access and releases a `Sync` `RevokeFence` on drop;
// moving or sharing across threads requires `T: Sync`.
unsafe impl<T: Sync> Send for ActiveRef<'_, T> {}
// SAFETY: Sharing `&ActiveRef<'a, T>` yields `&T`, which is sound across threads iff `T: Sync`.
unsafe impl<T: Sync> Sync for ActiveRef<'_, T> {}

#[cfg(not(loom))]
impl<T> ActiveRef<'_, T> {
    /// Borrow the pinned foreign handle while this active guard prevents destruction.
    #[must_use]
    pub const fn get(&self) -> &T {
        // SAFETY: `_guard` holds a live `RevokeFence` entry acquired after `FLAG_INSTALLED`
        // (`Acquire`), so `storage` is initialized and cannot be destroyed or mutably borrowed
        // until `_guard` drops.
        unsafe { self.storage.as_ref() }
    }
}

#[cfg(loom)]
impl<T> ActiveRef<'_, T> {
    /// Borrow `T` inside `SyncCell::with` so Loom holds its read guard across `f`.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.storage.with(|raw| {
            // SAFETY: Live `_guard` acquired after `FLAG_INSTALLED` prevents drop until `self` drops.
            f(unsafe { &*raw.cast::<T>() })
        })
    }
}

#[cfg(not(loom))]
impl<T> Deref for ActiveRef<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.get()
    }
}

#[cfg(not(loom))]
impl<T> AsRef<T> for ActiveRef<'_, T> {
    fn as_ref(&self) -> &T {
        self.get()
    }
}

/// Pinned owner for foreign resources supporting zero-`Arc` `#![no_std]` `static` placement via
/// `Pin::static_ref(&STATIC_OWNER)` as well as hosted `Arc::pin(...)`. Only the supervisor should
/// hold authority to confirm [`TeardownBarriers`] or invoke [`Self::try_destroy`]. Give callbacks
/// admission guards ([`Self::enter`] / [`Self::try_enter`]), never confirmation authority.
///
/// Confirmations are observations supplied by that supervisor after revocation. Confirmations made
/// before revocation are ignored. Do not confirm a condition until it is permanent for this
/// generation, including effects of remaining active entries.
///
/// * [`Self::new_uninitialized`] constructs all-zero `.bss` storage (`0 B .data`, `0 B` boot
///   stack) populated once at runtime via [`Self::try_install`].
/// * [`Self::new_unregistered`] constructs already-installed storage before foreign registration.
/// * [`Self::try_destroy`] takes shared `Pin<&Self>` and destroys `T` **exactly once** ONLY after
///   `RevokeFence::is_quiescent()` AND all four [`TeardownBarriers`].
/// * [`Self::try_reinit`] takes exclusive `Pin<&mut Self>` after destruction to install a new
///   generation (for example after DMA bus-off or ECU sleep/wake recovery).
/// * `Drop` NEVER blocks and NEVER destroys an unconfirmed `T`: it invokes `fence.revoke()` and
///   suppresses the destructor. Keep pinned storage alive externally while any foreign pointer or
///   callback could refer to it. Do not register on targets without 32-bit CAS.
///
/// ```compile_fail,E0502
/// use up_binding_core::platform::PinnedForeignOwner;
/// let mut owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(1u32));
/// let active = owner.as_ref().enter();
/// let _ = owner.as_mut().try_reinit(2u32);
/// drop(active);
/// ```
#[must_use]
pub struct PinnedForeignOwner<T> {
    #[cfg_attr(
        not(target_has_atomic = "32"),
        allow(
            dead_code,
            reason = "32-bit atomics are required to install and destroy"
        )
    )]
    storage: SyncCell<MaybeUninit<T>>,
    fence: RevokeFence,
    #[cfg(target_has_atomic = "32")]
    flags: AtomicU32,
    _pin: PhantomPinned,
}

// SAFETY: `PinnedForeignOwner<T>` owns at most one `T` inside `storage` transferred on move.
unsafe impl<T: Send> Send for PinnedForeignOwner<T> {}
// SAFETY: Shared `Pin<&Self>` can install `T` via `try_install`, borrow `&T` concurrently via
// `enter`, and drop `T` via `try_destroy`; requiring `T: Send + Sync` makes all three sound.
unsafe impl<T: Send + Sync> Sync for PinnedForeignOwner<T> {}

impl<T> PinnedForeignOwner<T> {
    /// Construct uninitialized all-zero `.bss` pinned storage (`0 B .data`, `0 B` boot stack)
    /// for runtime HAL / driver installation via [`Self::try_install`].
    #[cfg(not(loom))]
    pub const fn new_uninitialized() -> Self {
        Self {
            storage: SyncCell::new(MaybeUninit::uninit()),
            fence: RevokeFence::new(),
            #[cfg(target_has_atomic = "32")]
            flags: AtomicU32::new(0),
            _pin: PhantomPinned,
        }
    }

    /// Construct uninitialized pinned storage under `--cfg loom` model checking.
    #[cfg(loom)]
    pub fn new_uninitialized() -> Self {
        Self {
            storage: SyncCell::new(MaybeUninit::uninit()),
            fence: RevokeFence::new(),
            #[cfg(target_has_atomic = "32")]
            flags: AtomicU32::new(0),
            _pin: PhantomPinned,
        }
    }

    /// Construct inert pinned storage already containing `value` before foreign registration.
    #[cfg(not(loom))]
    pub const fn new_unregistered(value: T) -> Self {
        Self {
            storage: SyncCell::new(MaybeUninit::new(value)),
            fence: RevokeFence::new(),
            #[cfg(target_has_atomic = "32")]
            flags: AtomicU32::new(FLAG_INSTALLED),
            _pin: PhantomPinned,
        }
    }

    /// Construct inert pinned storage under `--cfg loom` model checking.
    #[cfg(loom)]
    pub fn new_unregistered(value: T) -> Self {
        Self {
            storage: SyncCell::new(MaybeUninit::new(value)),
            fence: RevokeFence::new(),
            #[cfg(target_has_atomic = "32")]
            flags: AtomicU32::new(FLAG_INSTALLED),
            _pin: PhantomPinned,
        }
    }

    /// Atomically install `value` into an uninitialized, unrevoked pinned owner (`UNINIT -> LIVE`).
    ///
    /// Works directly through `Pin::static_ref(&STATIC_OWNER)` with zero heap and zero `Arc`.
    ///
    /// # Errors
    /// [`CustodyRefused`] returning `value` (`FailedPrecondition` if installed/installing/revoked/
    /// destroyed; `ResourceExhausted`/`Aborted` on fence; `Unimplemented` without 32-bit CAS).
    pub fn try_install(self: Pin<&Self>, value: T) -> Result<(), CustodyRefused<RefusalCode, T>> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(CustodyRefused::from_refusal(REFUSAL_UNIMPLEMENTED, value))
        }
        #[cfg(target_has_atomic = "32")]
        {
            let this = self.get_ref();
            let guard = match this.fence.try_enter() {
                Ok(guard) => guard,
                Err(c) => {
                    let rev = this.fence.state.load(Ordering::Acquire) & REVOKED_BIT != 0;
                    let e = if c == REFUSAL_ABORTED && rev {
                        REFUSAL_FAILED_PRECONDITION
                    } else {
                        c
                    };
                    return Err(CustodyRefused::from_refusal(e, value));
                }
            };
            if this
                .flags
                .compare_exchange(0, FLAG_INSTALLING, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err(CustodyRefused::from_refusal(
                    REFUSAL_FAILED_PRECONDITION,
                    value,
                ));
            }
            this.storage.with_mut(|raw| {
                let ptr = raw.cast::<T>();
                // SAFETY: Unique `FLAG_INSTALLING` claim and live `guard` prevent any concurrent
                // `enter`, `try_install`, or `try_destroy` from accessing `storage`; `storage`
                // stays pinned in place and is never moved.
                unsafe { core::ptr::write(ptr, value) };
            });
            this.flags
                .fetch_xor(FLAG_INSTALLING | FLAG_INSTALLED, Ordering::Release);
            drop(guard);
            Ok(())
        }
    }

    /// Reinitialize a destroyed owner with a fresh `value` for a new generation (for example after
    /// DMA bus-off or ECU sleep/wake recovery), requiring exclusive `Pin<&mut Self>`.
    ///
    /// # Errors
    /// [`CustodyRefused`] returning `value` untouched (`FailedPrecondition` unless the previous
    /// generation is quiescent and destroyed; `Unimplemented` without 32-bit CAS).
    pub fn try_reinit(
        self: Pin<&mut Self>,
        value: T,
    ) -> Result<(), CustodyRefused<RefusalCode, T>> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(CustodyRefused::from_refusal(REFUSAL_UNIMPLEMENTED, value))
        }
        #[cfg(target_has_atomic = "32")]
        {
            let this = self.as_ref().get_ref();
            if !this.fence.is_quiescent()
                || (this.flags.load(Ordering::Acquire) & FLAG_DESTROYED) == 0
            {
                return Err(CustodyRefused::from_refusal(
                    REFUSAL_FAILED_PRECONDITION,
                    value,
                ));
            }
            // SAFETY: Exclusive `Pin<&mut Self>` guarantees zero active borrows or concurrent
            // accesses; `this` and `this.storage` are never moved out of their pinned location,
            // only overwritten in place after prior `T` was destroyed (`FLAG_DESTROYED`).
            let this = unsafe { self.get_unchecked_mut() };
            this.storage.with_mut(|raw| {
                let ptr = raw.cast::<T>();
                // SAFETY: Prior `T` was destroyed (`FLAG_DESTROYED`) and `self` is uniquely borrowed.
                unsafe { core::ptr::write(ptr, value) };
            });
            this.fence.state.store(0, Ordering::Relaxed);
            this.fence.wake_debt.store(0, Ordering::Relaxed);
            this.flags.store(FLAG_INSTALLED, Ordering::Release);
            Ok(())
        }
    }

    /// Acquire a move-only [`ActiveRef`] guard borrowing the installed `T` while keeping this
    /// owner's [`RevokeFence`] active.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if uninitialized, installing, revoked, or destroyed;
    /// `ResourceExhausted` on fence saturation; `Aborted` on CAS contention; `Unimplemented`
    /// without 32-bit atomics).
    pub fn enter(self: Pin<&Self>) -> Result<ActiveRef<'_, T>, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let this = self.get_ref();
            if this.flags.load(Ordering::Acquire) & (FLAG_INSTALLED | FLAG_DESTROYED)
                != FLAG_INSTALLED
            {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            let guard = this.fence.try_enter()?;
            #[cfg(not(loom))]
            let Some(storage) = this
                .storage
                .with(|raw| NonNull::new(raw.cast_mut().cast::<T>()))
            else {
                return Err(REFUSAL_FAILED_PRECONDITION);
            };
            #[cfg(loom)]
            let storage = &this.storage;
            Ok(ActiveRef {
                storage,
                _guard: guard,
                _marker: PhantomData,
            })
        }
    }

    /// Acquire a non-`Clone` active guard against this owner's [`RevokeFence`].
    ///
    /// # Errors
    /// As for [`RevokeFence::try_enter`].
    pub fn try_enter(self: Pin<&Self>) -> Result<Active<'_>, RefusalCode> {
        self.get_ref().fence.try_enter()
    }

    /// Loom-only `'static` active borrow guard backed by `Pin<loom::sync::Arc<Self>>` that
    /// enters via [`Self::enter`] and leaves via the production `Release` decrement on drop.
    ///
    /// # Errors
    /// As for [`Self::enter`].
    #[cfg(loom)]
    pub fn loom_enter(this: &Pin<crate::sync::Arc<Self>>) -> Result<LoomActiveRef<T>, RefusalCode> {
        let guard = this.as_ref().enter()?;
        core::mem::forget(guard);
        Ok(LoomActiveRef {
            owner: this.clone(),
        })
    }

    /// Non-blocking revocation from any thread or callback (never blocks or awaits).
    pub fn revoke(self: Pin<&Self>) {
        self.get_ref().fence.revoke();
    }

    /// True iff `T` is currently installed and has not been destroyed.
    #[must_use]
    pub fn is_installed(self: Pin<&Self>) -> bool {
        #[cfg(target_has_atomic = "32")]
        {
            self.get_ref().flags.load(Ordering::Acquire) & (FLAG_INSTALLED | FLAG_DESTROYED)
                == FLAG_INSTALLED
        }
        #[cfg(not(target_has_atomic = "32"))]
        {
            false
        }
    }

    /// True iff the owner's [`RevokeFence`] is revoked and all active entries have drained.
    #[must_use]
    pub fn is_quiescent(self: Pin<&Self>) -> bool {
        self.get_ref().fence.is_quiescent()
    }

    /// True iff [`Self::try_destroy`] has claimed and begun (or completed) dropping `T`.
    #[must_use]
    pub fn is_destroyed(self: Pin<&Self>) -> bool {
        #[cfg(target_has_atomic = "32")]
        {
            (self.get_ref().flags.load(Ordering::Acquire) & FLAG_DESTROYED) != 0
        }
        #[cfg(not(target_has_atomic = "32"))]
        {
            false
        }
    }

    /// Consume latched last-leave wake debt from this owner's [`RevokeFence`].
    #[must_use]
    pub fn take_wake_debt(self: Pin<&Self>) -> bool {
        self.get_ref().fence.take_wake_debt()
    }

    #[cfg(target_has_atomic = "32")]
    fn confirm_bits(&self, bits: u32) {
        if self.fence.state.load(Ordering::Acquire) & REVOKED_BIT != 0 {
            self.flags
                .fetch_or(bits & ALL_BARRIERS_CONFIRMED, Ordering::Release);
        }
    }

    /// After revocation, confirm one or more [`TeardownBarriers`] completion conditions.
    pub fn confirm(self: Pin<&Self>, barriers: TeardownBarriers) {
        #[cfg(target_has_atomic = "32")]
        self.get_ref().confirm_bits(barriers.0);
        #[cfg(not(target_has_atomic = "32"))]
        let _ = barriers;
    }

    /// After revocation, confirm all foreign event sources are disabled.
    pub fn mark_foreign_disabled(self: Pin<&Self>) {
        self.confirm(TeardownBarriers::FOREIGN_DISABLED);
    }

    /// After revocation, confirm all callbacks have completed, including destruction.
    pub fn mark_callbacks_joined(self: Pin<&Self>) {
        self.confirm(TeardownBarriers::CALLBACKS_JOINED);
    }

    /// After revocation, confirm all loaned samples have been returned.
    pub fn mark_samples_returned(self: Pin<&Self>) {
        self.confirm(TeardownBarriers::SAMPLES_RETURNED);
    }

    /// After revocation, confirm physical device completion.
    pub fn mark_device_completed(self: Pin<&Self>) {
        self.confirm(TeardownBarriers::DEVICE_COMPLETED);
    }

    /// Confirm `barriers` (if revoked) and immediately attempt [`Self::try_destroy`].
    ///
    /// # Errors
    /// As for [`Self::try_destroy`].
    pub fn confirm_and_destroy(
        self: Pin<&Self>,
        barriers: TeardownBarriers,
    ) -> Result<(), RefusalCode> {
        self.confirm(barriers);
        self.try_destroy()
    }

    /// Destroy `T` in place through shared `Pin<&Self>` (including `Pin::static_ref(&STATIC_OWNER)`)
    /// iff installed, quiescent, all four [`TeardownBarriers`] confirmed, and not previously destroyed.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if uninitialized, installing, not quiescent, missing
    /// barrier confirmation, or already destroyed; `Unimplemented` without 32-bit CAS).
    pub fn try_destroy(self: Pin<&Self>) -> Result<(), RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let this = self.get_ref();
            if !this.fence.is_quiescent() {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            let expected = FLAG_INSTALLED | ALL_BARRIERS_CONFIRMED;
            if this
                .flags
                .compare_exchange(
                    expected,
                    expected | FLAG_DESTROYED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            this.storage.with_mut(|raw| {
                let ptr = raw.cast::<T>();
                // SAFETY: Admission is closed and drained (`fence.is_quiescent()` Acquire synchronizes
                // with every `Active::drop` Release), installation published (`Acquire`), all four
                // teardown barriers were confirmed, `FLAG_DESTROYED` was uniquely latched before drop,
                // and `Pin` non-movement is upheld because `storage` is only dropped in place.
                unsafe { core::ptr::drop_in_place(ptr) };
            });
            Ok(())
        }
    }
}

impl<T> fmt::Debug for ActiveRef<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveRef").finish_non_exhaustive()
    }
}

/// Loom-only `'static` RAII borrow guard returned by [`PinnedForeignOwner::loom_enter`].
#[cfg(loom)]
#[must_use]
pub struct LoomActiveRef<T> {
    owner: Pin<crate::sync::Arc<PinnedForeignOwner<T>>>,
}

#[cfg(loom)]
impl<T> LoomActiveRef<T> {
    /// Borrow the installed `T` through `loom::cell::UnsafeCell` while this active guard prevents
    /// destruction.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.owner.as_ref().get_ref().storage.with(|raw| {
            // SAFETY: This guard holds a live `RevokeFence` entry acquired after `FLAG_INSTALLED`
            // (`Acquire`), so `storage` is initialized and cannot be destroyed until `self` drops.
            let val = unsafe { &*raw.cast::<T>() };
            f(val)
        })
    }
}

#[cfg(loom)]
impl<T> Drop for LoomActiveRef<T> {
    fn drop(&mut self) {
        #[cfg(target_has_atomic = "32")]
        self.owner.as_ref().get_ref().fence.leave();
    }
}

#[cfg(loom)]
impl fmt::Debug for LoomActive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoomActive").finish_non_exhaustive()
    }
}

#[cfg(loom)]
impl<T> fmt::Debug for LoomActiveRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoomActiveRef").finish_non_exhaustive()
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

    fn barriers_from_mask(mask: u32) -> TeardownBarriers {
        let mut b = TeardownBarriers::default();
        assert!(b.is_empty());
        if mask & 1 != 0 {
            b |= TeardownBarriers::FOREIGN_DISABLED;
        }
        if mask & 2 != 0 {
            b |= TeardownBarriers::CALLBACKS_JOINED;
        }
        if mask & 4 != 0 {
            b |= TeardownBarriers::SAMPLES_RETURNED;
        }
        if mask & 8 != 0 {
            b |= TeardownBarriers::DEVICE_COMPLETED;
        }
        assert_eq!(b.is_empty(), mask == 0);
        assert_eq!(b.is_all(), mask == 15);
        b
    }

    fn confirmed(mask: u32) {
        let count = Cell::new(0);
        {
            let owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Tracked(&count)));
            owner.as_ref().confirm(TeardownBarriers::SAMPLES_RETURNED);
            assert!(owner.as_ref().try_destroy().is_err());
            #[cfg(kani)]
            let active = kani_ok!(owner.as_ref().enter());
            #[cfg(not(kani))]
            let result = owner.as_ref().enter();
            #[cfg(not(kani))]
            assert!(result.is_ok());
            #[cfg(not(kani))]
            let Ok(active) = result
            else {
                return;
            };
            assert_eq!(active.get().0.get(), 0);
            owner.as_ref().revoke();
            let barriers = barriers_from_mask(mask);
            assert!(owner.as_ref().confirm_and_destroy(barriers).is_err());
            assert!(!owner.as_ref().is_quiescent());
            drop(active);
            assert!(owner.as_ref().is_quiescent());
            assert_eq!(owner.as_ref().try_destroy().is_ok(), mask == 15);
            assert!(owner.as_ref().try_destroy().is_err());
            let entered = match owner.as_ref().enter() {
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

    #[test]
    fn static_uninitialized_owner_install_enter_concurrent_destroy() -> Result<(), RefusalCode> {
        struct Channel {
            id: u32,
            drops: &'static AtomicU32,
        }
        impl Drop for Channel {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::AcqRel);
            }
        }

        static DROPS: AtomicU32 = AtomicU32::new(0);
        static STATIC_OWNER: PinnedForeignOwner<Channel> = PinnedForeignOwner::new_uninitialized();
        let owner = Pin::static_ref(&STATIC_OWNER);

        assert!(!owner.is_installed());
        assert!(!owner.is_destroyed());
        assert_eq!(owner.enter().err(), Some(REFUSAL_FAILED_PRECONDITION));
        assert_eq!(owner.try_destroy(), Err(REFUSAL_FAILED_PRECONDITION));

        owner
            .try_install(Channel {
                id: 0x52,
                drops: &DROPS,
            })
            .map_err(CustodyRefused::abandon)?;
        assert!(owner.is_installed());

        static EXTRA_DROPS: AtomicU32 = AtomicU32::new(0);
        let refused = owner
            .try_install(Channel {
                id: 0x99,
                drops: &EXTRA_DROPS,
            })
            .err()
            .ok_or(REFUSAL_FAILED_PRECONDITION)?;
        assert_eq!(refused.error(), REFUSAL_FAILED_PRECONDITION);
        assert_eq!(refused.inner().id, 0x99);
        assert_eq!(EXTRA_DROPS.load(Ordering::Acquire), 0);
        drop(refused.into_inner());
        assert_eq!(EXTRA_DROPS.load(Ordering::Acquire), 1);

        let held = owner.enter()?;
        assert_eq!(held.get().id, 0x52);
        std::thread::scope(|s| {
            let reader = s.spawn(move || {
                assert_eq!(held.id, 0x52);
                std::thread::yield_now();
                drop(held);
            });
            let destroyer = s.spawn(move || {
                owner.revoke();
                owner.confirm(
                    TeardownBarriers::FOREIGN_DISABLED | TeardownBarriers::CALLBACKS_JOINED,
                );
                owner.confirm(
                    TeardownBarriers::SAMPLES_RETURNED | TeardownBarriers::DEVICE_COMPLETED,
                );
                while owner.try_destroy().is_err() {
                    if owner.is_destroyed() {
                        break;
                    }
                    std::thread::yield_now();
                }
            });
            let _ = reader.join();
            let _ = destroyer.join();
        });

        assert!(owner.is_quiescent());
        assert!(owner.is_destroyed());
        assert!(!owner.is_installed());
        assert_eq!(DROPS.load(Ordering::Acquire), 1);
        assert_eq!(owner.enter().err(), Some(REFUSAL_FAILED_PRECONDITION));
        assert_eq!(owner.try_destroy(), Err(REFUSAL_FAILED_PRECONDITION));
        Ok(())
    }

    #[test]
    fn reinit_after_destroy_recovers_cleanly_with_zero_leaks() -> Result<(), RefusalCode> {
        let drops = Cell::new(0u32);
        let mut owner = core::pin::pin!(PinnedForeignOwner::new_uninitialized());

        let refused_uninit = owner
            .as_mut()
            .try_reinit(std::boxed::Box::new((1u32, Tracked(&drops))))
            .err()
            .ok_or(REFUSAL_FAILED_PRECONDITION)?;
        assert_eq!(refused_uninit.error(), REFUSAL_FAILED_PRECONDITION);
        drop(refused_uninit.into_inner());
        assert_eq!(drops.get(), 1);

        owner
            .as_ref()
            .try_install(std::boxed::Box::new((10u32, Tracked(&drops))))
            .map_err(CustodyRefused::abandon)?;
        {
            let guard = owner.as_ref().enter()?;
            assert_eq!(guard.0, 10);
        }
        let refused_live = owner
            .as_mut()
            .try_reinit(std::boxed::Box::new((20u32, Tracked(&drops))))
            .err()
            .ok_or(REFUSAL_FAILED_PRECONDITION)?;
        assert_eq!(refused_live.error(), REFUSAL_FAILED_PRECONDITION);
        drop(refused_live.into_inner());
        assert_eq!(drops.get(), 2);

        owner.as_ref().revoke();
        owner.as_ref().confirm_and_destroy(TeardownBarriers::ALL)?;
        assert_eq!(drops.get(), 3);
        assert!(owner.as_ref().is_destroyed());

        owner
            .as_mut()
            .try_reinit(std::boxed::Box::new((42u32, Tracked(&drops))))
            .map_err(CustodyRefused::abandon)?;
        assert!(owner.as_ref().is_installed());
        assert!(!owner.as_ref().is_destroyed());
        assert!(!owner.as_ref().is_quiescent());
        {
            let guard = owner.as_ref().enter()?;
            assert_eq!(guard.0, 42);
        }
        owner.as_ref().revoke();
        owner.as_ref().confirm_and_destroy(TeardownBarriers::ALL)?;
        assert_eq!(drops.get(), 4);
        assert!(owner.as_ref().is_destroyed());
        Ok(())
    }

    #[test]
    fn install_after_revoke_refuses_and_preserves_value() -> Result<(), RefusalCode> {
        let drops = Cell::new(0u32);
        let owner = core::pin::pin!(PinnedForeignOwner::new_uninitialized());
        owner.as_ref().revoke();
        let refused = owner
            .as_ref()
            .try_install(std::boxed::Box::new(Tracked(&drops)))
            .err()
            .ok_or(REFUSAL_FAILED_PRECONDITION)?;
        assert_eq!(refused.error(), REFUSAL_FAILED_PRECONDITION);
        assert_eq!(drops.get(), 0);
        drop(refused.into_inner());
        assert_eq!(drops.get(), 1);
        assert_eq!(
            owner.as_ref().try_destroy(),
            Err(REFUSAL_FAILED_PRECONDITION)
        );
        Ok(())
    }

    #[test]
    fn concurrent_install_vs_revoke_never_races_or_leaks() {
        for _ in 0..4 {
            let drops = AtomicU32::new(0);
            struct SyncTracked<'a>(&'a AtomicU32);
            impl Drop for SyncTracked<'_> {
                fn drop(&mut self) {
                    self.0.fetch_add(1, Ordering::AcqRel);
                }
            }
            let owner = core::pin::pin!(PinnedForeignOwner::<SyncTracked<'_>>::new_uninitialized());
            let pinned = owner.as_ref();
            let installed_ok = AtomicU32::new(0);
            std::thread::scope(|s| {
                let drops_ref = &drops;
                let ok_ref = &installed_ok;
                s.spawn(move || match pinned.try_install(SyncTracked(drops_ref)) {
                    Ok(()) => {
                        ok_ref.store(1, Ordering::Release);
                    }
                    Err(refused) => {
                        drop(refused.into_inner());
                    }
                });
                s.spawn(move || {
                    pinned.revoke();
                    pinned.confirm(TeardownBarriers::ALL);
                });
            });
            if installed_ok.load(Ordering::Acquire) == 1 {
                assert_eq!(pinned.confirm_and_destroy(TeardownBarriers::ALL), Ok(()));
                assert!(pinned.is_destroyed());
            } else {
                assert_eq!(pinned.try_destroy(), Err(REFUSAL_FAILED_PRECONDITION));
            }
            assert_eq!(drops.load(Ordering::Acquire), 1);
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    fn kani_pinned_owner_exact_once_destroy() {
        confirmed(kani::any::<u32>() & 15);
    }
}
