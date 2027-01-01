// SPDX-License-Identifier: Apache-2.0
//! Zero-cost internal synchronization shim: compiles directly to `core::sync::atomic` and
//! `core::cell::UnsafeCell` in all normal/bare-metal/Miri/Kani builds, and swaps to
//! `loom::sync::atomic` + `loom::cell::UnsafeCell` strictly under `--cfg loom` diagnostic runs
//! with zero external dependencies in `safety-bindings/Cargo.toml` or `Cargo.lock`.
#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(loom)]
extern crate loom;

#[cfg(not(loom))]
pub(crate) use core::sync::atomic::{fence, AtomicU32, Ordering};
#[cfg(loom)]
pub(crate) use loom::sync::atomic::{fence, AtomicU32, Ordering};

/// Declare a function that is `const fn` outside `--cfg loom` and runtime `fn` under Loom.
macro_rules! maybe_const {
    ($(#[$meta:meta])* $vis:vis fn $name:ident($($arg:tt)*) -> $ret:ty $body:block) => {
        $(#[$meta])*
        #[cfg(not(loom))]
        $vis const fn $name($($arg)*) -> $ret $body
        $(#[$meta])*
        #[cfg(loom)]
        $vis fn $name($($arg)*) -> $ret $body
    };
}

/// Initialize a fixed-size array of atomic/sync cells as `const` normally or via `from_fn` under Loom.
#[cfg(not(loom))]
macro_rules! sync_array {
    ($init:expr; $n:expr) => {
        [const { $init }; $n]
    };
}

#[cfg(loom)]
macro_rules! sync_array {
    ($init:expr; $n:expr) => {
        core::array::from_fn(|_| $init)
    };
}

#[cfg(kani)]
macro_rules! kani_ok {
    ($expr:expr) => {
        match $expr {
            Ok(val) => val,
            Err(_) => {
                assert!(false);
                return;
            }
        }
    };
}

#[cfg(kani)]
macro_rules! kani_some {
    ($expr:expr) => {
        match $expr {
            Some(val) => val,
            None => {
                assert!(false);
                return;
            }
        }
    };
}

/// Interior-mutable cell transparent to `core::cell::UnsafeCell<T>` outside `--cfg loom` and
/// backed by `loom::cell::UnsafeCell<T>` under `--cfg loom` for causal data-race detection.
#[cfg(not(loom))]
#[repr(transparent)]
pub(crate) struct SyncCell<T>(core::cell::UnsafeCell<T>);

#[cfg(loom)]
pub(crate) struct SyncCell<T>(loom::cell::UnsafeCell<T>);

impl<T> SyncCell<T> {
    #[cfg(not(loom))]
    #[inline(always)]
    pub(crate) const fn new(value: T) -> Self {
        Self(core::cell::UnsafeCell::new(value))
    }

    #[cfg(loom)]
    #[inline(always)]
    pub(crate) fn new(value: T) -> Self {
        Self(loom::cell::UnsafeCell::new(value))
    }

    #[cfg(not(loom))]
    #[inline(always)]
    pub(crate) fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
        f(self.0.get().cast_const())
    }

    #[cfg(loom)]
    #[inline(always)]
    pub(crate) fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
        self.0.with(f)
    }

    #[cfg(not(loom))]
    #[inline(always)]
    pub(crate) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
        f(self.0.get())
    }

    #[cfg(loom)]
    #[inline(always)]
    pub(crate) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
        self.0.with_mut(f)
    }

    #[cfg(not(loom))]
    #[inline(always)]
    pub(crate) fn read_ptr(&self) -> SyncReadPtr<T> {
        SyncReadPtr(core::ptr::NonNull::from(&self.0).cast::<T>())
    }

    #[cfg(loom)]
    #[inline(always)]
    pub(crate) fn read_ptr(&self) -> SyncReadPtr<T> {
        SyncReadPtr(self.0.get())
    }
}

/// Checked immutable raw pointer into a [`SyncCell<T>`]: zero-cost `NonNull<T>` outside
/// `--cfg loom`, and a live `loom::cell::ConstPtr<T>` read guard under `--cfg loom`.
#[cfg(not(loom))]
#[repr(transparent)]
pub(crate) struct SyncReadPtr<T>(core::ptr::NonNull<T>);

#[cfg(loom)]
pub(crate) struct SyncReadPtr<T>(loom::cell::ConstPtr<T>);

impl<T> SyncReadPtr<T> {
    #[cfg(not(loom))]
    #[inline(always)]
    pub(crate) const fn as_ptr(&self) -> *const T {
        self.0.as_ptr().cast_const()
    }

    #[cfg(loom)]
    #[inline(always)]
    pub(crate) fn as_ptr(&self) -> *const T {
        self.0.with(|ptr| ptr)
    }
}
