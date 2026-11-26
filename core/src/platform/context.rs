/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! Execution contexts: the boundary between native SDK work and everything the
//! SDK must not do inside it (R5-01, RES-1).
//!
//! A native operation runs caller code: a binding's methods, an in-place
//! initializer, a mixed route's wire, a frame destructor, a platform call. That
//! code can hold application handles and call public SDK operations before the
//! native operation returns. The native rule forbids the SDK, there, to run a
//! hook, end or decode an owned value, or do serialized route work
//! (`req~ssr-heap-slot-types~3`). Telling such a nested call apart from the same
//! call made by an independent thread needs one fact: whether the *calling*
//! execution context is inside native SDK work. This module keeps that fact.
//!
//! # What the SDK does with it
//!
//! Every native or native-shared SDK operation holds a scope on its own
//! context for its whole duration. Inside a scope, the operations that would do
//! forbidden work defer it or refuse by name: explicit delivery, `service`,
//! `pump` and `wait` do no pass, serialized and carrier operations return
//! `InsideNativeWork`, a cell's public wake records, its public clear runs no
//! hook, and a serialized owner dropped there leaves its cleanup due. Native
//! operations stay available and nest. A context that is not inside a scope is
//! unaffected, whatever other contexts are doing, so an independent thread keeps
//! its progress while a native operation elsewhere is suspended. No temporal
//! order with other contexts is implied.
//!
//! # Execution domain
//!
//! The state is per SDK instance: one linked copy of this crate. Two instances
//! in one process (two semver-incompatible versions, or separately linked
//! images such as plugins) keep separate state, and each enforces the boundary
//! for its own operations only. From one instance, another instance is another
//! library: its operations are not this instance's SDK work. This is a stated
//! composition limit, not a deployment restriction; a process that needs the
//! boundary across all of its native work links one instance, which is what
//! Cargo produces for one semver-compatible version.
//!
//! # Backends
//!
//! | Target | Backend | One execution context | Later threads |
//! | --- | --- | --- | --- |
//! | The SDK-owned Cortex-M7 AN500 and RV32 SiFive E images | built in: one image cell | the image's single application stack; its owned exception paths run no application code and no gated operation | n/a |
//! | 64-bit macOS and glibc Linux (every architecture, 32-bit included) | built in: one pthread key, installed by the first native route's setup | one OS thread | a key's value starts null on every thread: nothing to prime |
//! | any other target | installed by the integrator with [`install_execution_contexts`] (no maintained one is supplied yet) | as the backend states | as the backend states |
//!
//! On glibc the key must fall in the per-thread first block of keys, where a
//! thread's first `pthread_setspecific` never allocates; a process whose free
//! keys start beyond it is refused by name at the route's setup, with another
//! backend as the alternative. A thread that switches stacks (fibers, stackful
//! coroutines) shares its thread's context: such code is treated as nested,
//! conservatively. A runtime that moves a suspended stack to another thread is
//! outside the thread backends' scope. A backend for RTOS tasks belongs to an
//! RTOS port; the image premise does not transfer to tasks.
//!
//! # Authority and trust
//!
//! Only the SDK changes a context's state. [`ContextCell`] has no public
//! mutator, the built-in backends keep their storage private, and installation
//! never replaces a governing backend. A custom backend is a platform provider,
//! trusted for the resource boundary as a `Platform` is: a backend that lies,
//! calls `visit` other than once, or hands out another context's cell can make
//! the SDK defer or run work at the wrong time. No memory-safety premise rests
//! on any backend's answer: every transition the SDK takes on either answer,
//! unknown included, is memory-safe.

use core::fmt;

use super::atomic::{AtomicBool, Ordering};

/// One execution context's native-work state, lent to the SDK by a backend.
///
/// It has no public mutator: code holding a backend or a cell cannot end a
/// scope the SDK opened, and cannot open one.
pub struct ContextCell {
    // Not a safety invariant: true while this context is inside native SDK work
    // of this SDK instance. No memory-safety premise depends on its value.
    active: AtomicBool,
}

impl ContextCell {
    /// A cell outside native work.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
        }
    }

    /// Marks the context inside native work; returns whether it already was.
    /// Relaxed: a cell belongs to one context, whose accesses its own program
    /// order already orders; atomics only keep a wrongly shared cell race-free.
    fn enter(&self) -> bool {
        self.active.swap(true, Ordering::Relaxed)
    }

    fn restore(&self, previous: bool) {
        self.active.store(previous, Ordering::Relaxed);
    }

    fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }
}

impl Default for ContextCell {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ContextCell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContextCell").finish_non_exhaustive()
    }
}

/// What one execution context is, for a backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ContextScope {
    /// One operating-system thread. Stack switching inside a thread shares that
    /// thread's context; a suspended stack moved to another thread is outside it.
    OsThread,
    /// The single application stack of an SDK-owned single-core image, whose
    /// owned exception paths run no application code and no gated operation.
    ImageThreadMode,
    /// A provider-defined context, named by the provider.
    Provider(&'static str),
}

/// Identifies one execution-context backend. Two backends with equal
/// descriptors are the same backend for installation: installing it again is
/// a no-op.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct ContextBackend {
    /// A stable name, such as `"up-rust-core/pthread-key"`.
    pub name: &'static str,
    /// The backend's revision; a change of meaning raises it.
    pub revision: u32,
    /// What one of its execution contexts is.
    pub scope: ContextScope,
}

impl ContextBackend {
    /// A descriptor.
    #[must_use]
    pub const fn new(name: &'static str, revision: u32, scope: ContextScope) -> Self {
        Self {
            name,
            revision,
            scope,
        }
    }
}

/// A provider of per-execution-context cells: a platform-provider contract.
///
/// `with_current` calls `visit` once with the calling execution context's own
/// cell, or with `None` when that context has no cell available (for example
/// during its thread's teardown). Contexts that can run concurrently, or where
/// one can preempt another, must not share a cell, and a context must be given
/// the same cell for as long as a scope on it is open. Like a [`Platform`]
/// implementation, a backend must not allocate, free, block or panic, and
/// should be cheap: the SDK calls it on every gated or native operation.
///
/// The SDK relies on a backend for the resource boundary only, never for memory
/// safety: see the module documentation.
///
/// [`Platform`]: super::Platform
pub trait ExecutionContexts: Sync {
    /// This backend's identity.
    fn backend(&self) -> ContextBackend;

    /// Calls `visit` once with the calling execution context's cell.
    fn with_current(&self, visit: &mut dyn FnMut(Option<&ContextCell>));
}

/// A backend's installation record, kept in `'static` storage by the crate
/// that provides the backend.
pub struct ContextFacility {
    backend: &'static dyn ExecutionContexts,
}

impl ContextFacility {
    /// The record for one backend.
    #[must_use]
    pub const fn new(backend: &'static dyn ExecutionContexts) -> Self {
        Self { backend }
    }
}

impl fmt::Debug for ContextFacility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContextFacility").finish_non_exhaustive()
    }
}

/// Why an execution-context backend was not installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ContextInstallError {
    /// A different backend already governs this SDK instance. It was kept, and
    /// every transport keeps using it; nothing else changed.
    Conflict {
        /// The backend that governs.
        installed: ContextBackend,
    },
}

impl fmt::Display for ContextInstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { installed } => write!(
                f,
                "execution-context backend {} (revision {}) already governs this SDK instance",
                installed.name, installed.revision
            ),
        }
    }
}

impl core::error::Error for ContextInstallError {}

/// Installs the execution-context backend that governs this SDK instance.
///
/// At most one backend governs, and it is never replaced. Installing a backend
/// equal to the governing one (by [`ContextBackend`]) succeeds and changes
/// nothing, so maintained setup helpers may install unconditionally. A
/// different backend is refused with [`ContextInstallError::Conflict`], and the
/// governing one stays in use for every transport. On the SDK-owned MCU images
/// the image backend always governs. Install before declaring a native or mixed
/// route; on macOS and glibc Linux a built-in backend is installed there
/// otherwise. No allocation, callback beyond the backend's own `backend`, or
/// wait.
///
/// # Errors
/// [`ContextInstallError::Conflict`] when another backend governs.
pub fn install_execution_contexts(
    facility: &'static ContextFacility,
) -> Result<(), ContextInstallError> {
    imp::install(facility)
}

/// The execution-context backend that governs this SDK instance, if any.
#[must_use]
pub fn installed_execution_contexts() -> Option<ContextBackend> {
    imp::installed()
}

/// Makes sure a backend governs this SDK instance before a native or mixed
/// route is admitted, installing the built-in one where the target has it.
/// Setup only: the caller refuses the route by name on an error
/// (`req~ssr-mode-init-failure~4`).
///
/// # Errors
/// The reason no backend can govern.
pub(crate) fn admit_native_route() -> Result<(), &'static str> {
    imp::admit()
}

/// Whether the calling execution context is inside native SDK work, or its
/// state is unknown (treated the same way: the gated operation defers or
/// refuses). False where no backend governs, since a native route is admitted
/// only once one does, so no native scope can then be open. Allocates nothing,
/// waits for nothing and runs no SDK callback; a custom backend's
/// `with_current` runs.
pub(crate) fn inside_native_work() -> bool {
    imp::inside()
}

/// The calling context's scope of native SDK work, held by one native or
/// native-shared operation for its whole duration, unwinding included.
///
/// It saves the context's previous state and restores exactly that on drop, so
/// nested scopes need no counter that could wrap or underflow, and an inner
/// scope ending never ends an outer one. It never leaves the crate: safe callers
/// cannot forget it or reach its fields.
pub(crate) struct NativeScope {
    saved: imp::Saved,
}

impl NativeScope {
    /// Opens a scope on the calling context.
    pub(crate) fn enter() -> Self {
        Self {
            saved: imp::enter(),
        }
    }

    /// Opens a scope when `native`, for an operation whose route class decides.
    pub(crate) fn enter_if(native: bool) -> Option<Self> {
        native.then(Self::enter)
    }
}

impl Drop for NativeScope {
    fn drop(&mut self) {
        imp::restore(self.saved);
    }
}

// ---------------------------------------------------------------- the images

#[cfg(any(
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
mod imp {
    use super::{ContextBackend, ContextCell, ContextFacility, ContextInstallError, ContextScope};

    const IMAGE: ContextBackend =
        ContextBackend::new("up-rust-core/owned-image", 1, ContextScope::ImageThreadMode);

    /// The image's one application context: its thread-mode stack. The image
    /// owns every exception entry (`platform::exclusion`), and its owned paths
    /// open no scope and call no gated operation, so one cell is per-context.
    static CELL: ContextCell = ContextCell::new();

    #[derive(Clone, Copy)]
    pub(super) struct Saved(bool);

    /// The image backend always governs: an equal descriptor is the same
    /// backend (a no-op), any other is refused and changes nothing.
    pub(super) fn install(facility: &'static ContextFacility) -> Result<(), ContextInstallError> {
        if facility.backend.backend() == IMAGE {
            Ok(())
        } else {
            Err(ContextInstallError::Conflict { installed: IMAGE })
        }
    }

    pub(super) fn installed() -> Option<ContextBackend> {
        Some(IMAGE)
    }

    pub(super) fn admit() -> Result<(), &'static str> {
        Ok(())
    }

    pub(super) fn inside() -> bool {
        CELL.is_active()
    }

    pub(super) fn enter() -> Saved {
        Saved(CELL.enter())
    }

    pub(super) fn restore(saved: Saved) {
        CELL.restore(saved.0);
    }
}

// ---------------------------------------------------------------- hosted

#[cfg(not(any(
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
)))]
mod imp {
    use super::{
        ContextBackend, ContextCell, ContextFacility, ContextInstallError, ExecutionContexts,
    };
    use crate::platform::atomic::{AtomicPtr, Ordering};

    // Safety invariant: null, or a pointer derived from a `&'static
    // ContextFacility` (an installed backend's record, or the built-in record
    // in `keys`). Once it is non-null it never changes. Records have no
    // interior mutability, so the pointee is never mutated.
    static FACILITY: AtomicPtr<ContextFacility> = AtomicPtr::new(core::ptr::null_mut());

    /// Stores `record` if no backend governs yet; returns whether it now governs.
    fn publish(record: &'static ContextFacility) -> bool {
        // Maintains FACILITY's safety invariant: the only store is this
        // exchange from null to a pointer derived from a `&'static` record.
        FACILITY
            .compare_exchange(
                core::ptr::null_mut(),
                core::ptr::from_ref(record).cast_mut(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// The governing record, if one is installed.
    /// # Safety-usable invariant
    /// Returns a shared `'static` record that stays the governing one for the
    /// rest of the process.
    fn governing() -> Option<&'static ContextFacility> {
        let pointer = FACILITY.load(Ordering::Acquire);
        // SAFETY: `as_ref` needs a pointer that is null or valid for a shared
        // reference for the chosen lifetime. By FACILITY's safety invariant it
        // is null or derived from a `&'static ContextFacility`: aligned,
        // initialized (a static or a `'static` borrow, complete before any
        // execution reaches here), never mutated and alive for the program.
        unsafe { pointer.as_ref() }
    }

    fn is_builtin(facility: &'static ContextFacility) -> bool {
        core::ptr::eq(facility, &keys::BUILTIN)
    }

    pub(super) fn install(facility: &'static ContextFacility) -> Result<(), ContextInstallError> {
        let wanted = facility.backend.backend();
        if publish(facility) {
            return Ok(());
        }
        match installed() {
            Some(installed) if installed == wanted => Ok(()),
            Some(installed) => Err(ContextInstallError::Conflict { installed }),
            None => Err(ContextInstallError::Conflict { installed: wanted }),
        }
    }

    pub(super) fn installed() -> Option<ContextBackend> {
        let facility = governing()?;
        if is_builtin(facility) {
            return Some(keys::BACKEND);
        }
        Some(facility.backend.backend())
    }

    pub(super) fn admit() -> Result<(), &'static str> {
        if governing().is_some() {
            return Ok(());
        }
        keys::create()?;
        // Another backend may have been installed meanwhile; either governs.
        let _ = publish(&keys::BUILTIN);
        Ok(())
    }

    enum Resolved {
        /// No backend governs: no native scope can be open anywhere.
        Missing,
        Keys(keys::Key),
        Custom(&'static dyn ExecutionContexts),
        /// The built-in record governs but its key cannot be read.
        Unknown,
    }

    fn resolve() -> Resolved {
        let Some(facility) = governing() else {
            return Resolved::Missing;
        };
        if is_builtin(facility) {
            return keys::key().map_or(Resolved::Unknown, Resolved::Keys);
        }
        Resolved::Custom(facility.backend)
    }

    pub(super) fn inside() -> bool {
        match resolve() {
            Resolved::Missing => false,
            Resolved::Keys(key) => keys::is_active(key),
            Resolved::Unknown => true,
            Resolved::Custom(backend) => {
                let mut answer = None;
                backend.with_current(&mut |cell| {
                    if answer.is_none() {
                        answer = Some(cell.is_none_or(ContextCell::is_active));
                    }
                });
                answer.unwrap_or(true)
            }
        }
    }

    #[derive(Clone, Copy)]
    pub(super) enum Saved {
        /// Nothing was marked: no backend governs, or the context's state was
        /// unavailable when the scope began.
        Nothing,
        Keys {
            key: keys::Key,
            previous: bool,
        },
        Custom {
            backend: &'static dyn ExecutionContexts,
            previous: bool,
        },
    }

    pub(super) fn enter() -> Saved {
        match resolve() {
            Resolved::Missing | Resolved::Unknown => Saved::Nothing,
            Resolved::Keys(key) => {
                keys::enter(key).map_or(Saved::Nothing, |previous| Saved::Keys { key, previous })
            }
            Resolved::Custom(backend) => {
                let mut previous = None;
                let mut visited = false;
                backend.with_current(&mut |cell| {
                    if !visited {
                        visited = true;
                        previous = cell.map(ContextCell::enter);
                    }
                });
                previous.map_or(Saved::Nothing, |previous| Saved::Custom {
                    backend,
                    previous,
                })
            }
        }
    }

    pub(super) fn restore(saved: Saved) {
        match saved {
            Saved::Nothing => {}
            Saved::Keys { key, previous } => keys::restore(key, previous),
            Saved::Custom { backend, previous } => {
                let mut visited = false;
                backend.with_current(&mut |cell| {
                    if !visited {
                        visited = true;
                        if let Some(cell) = cell {
                            cell.restore(previous);
                        }
                    }
                });
            }
        }
    }

    /// The built-in record: dispatched by identity, never through the trait.
    struct Builtin;

    impl ExecutionContexts for Builtin {
        fn backend(&self) -> ContextBackend {
            keys::BACKEND
        }

        fn with_current(&self, visit: &mut dyn FnMut(Option<&ContextCell>)) {
            visit(None);
        }
    }

    // ------------------------------------------------------------ pthread keys

    /// The built-in backend of 64-bit macOS and of glibc Linux: one pthread
    /// key whose per-thread value is null outside native work and a non-null
    /// sentinel (never dereferenced) inside it.
    ///
    /// Dependency lemmas, to be pinned beside the deadline worker's exact
    /// sources (FFI-INPUT-PINS): POSIX `pthread_key_create`,
    /// `pthread_getspecific`, `pthread_setspecific`, `pthread_key_delete`; a new
    /// key's value is null in every thread, existing and future. Apple
    /// libpthread keeps a key's value in the thread's fixed TSD array. glibc
    /// 2.40 (`nptl/descr.h`, `nptl/pthread_setspecific.c`) keeps keys below
    /// `PTHREAD_KEY_2NDLEVEL_SIZE` (32) in the thread descriptor's first block
    /// and allocates a second-level block only for larger keys.
    #[cfg(any(
        all(target_os = "macos", target_pointer_width = "64"),
        all(target_os = "linux", target_env = "gnu")
    ))]
    mod keys {
        use core::ffi::{c_int, c_void};

        use super::super::{ContextBackend, ContextFacility, ContextScope};
        use crate::platform::atomic::{AtomicBool, AtomicUsize, Ordering};

        #[cfg(target_os = "macos")]
        pub(super) type Key = core::ffi::c_ulong; // Apple SDK __darwin_pthread_key_t.
        #[cfg(target_os = "linux")]
        pub(super) type Key = core::ffi::c_uint; // glibc pthread_key_t.

        #[cfg_attr(target_os = "linux", link(name = "pthread"))]
        unsafe extern "C" {
            fn pthread_key_create(
                key: *mut Key,
                destructor: Option<unsafe extern "C" fn(*mut c_void)>,
            ) -> c_int;
            fn pthread_key_delete(key: Key) -> c_int;
            fn pthread_getspecific(key: Key) -> *mut c_void;
            fn pthread_setspecific(key: Key, value: *const c_void) -> c_int;
        }

        pub(in super::super) const BACKEND: ContextBackend =
            ContextBackend::new("up-rust-core/pthread-key", 1, ContextScope::OsThread);

        pub(in super::super) static BUILTIN: ContextFacility =
            ContextFacility::new(&super::Builtin);

        const NO_KEY: usize = usize::MAX;
        /// glibc's first block of per-thread keys (`PTHREAD_KEY_2NDLEVEL_SIZE`).
        #[cfg(target_os = "linux")]
        const FIRST_BLOCK_KEYS: Key = 32;

        // Not a safety invariant: NO_KEY, or a key that pthread_key_create
        // returned and nothing deletes, published before the built-in record.
        // A wrong value could make the boundary wrong, never memory unsafe:
        // key values are only compared with null.
        static KEY: AtomicUsize = AtomicUsize::new(NO_KEY);
        // Set if a thread's value could not be written; every context is then
        // treated as inside native work, which only defers and refuses.
        static DEGRADED: AtomicBool = AtomicBool::new(false);

        pub(super) fn key() -> Option<Key> {
            let raw = KEY.load(Ordering::Acquire);
            if raw == NO_KEY {
                return None;
            }
            Key::try_from(raw).ok()
        }

        /// The value inside native work. Never dereferenced: pthread stores it
        /// and the SDK only compares it with null.
        fn active() -> *const c_void {
            core::ptr::without_provenance(1)
        }

        /// Creates the key unless one exists. Setup only.
        pub(super) fn create() -> Result<(), &'static str> {
            if key().is_some() {
                return Ok(());
            }
            let mut created: Key = 0;
            // SAFETY: pthread_key_create writes one key through its pointer
            // argument, here a live, aligned, initialized local that nothing
            // else accesses, and keeps no pointer to it. A null destructor is
            // permitted and registers none. A C function: it does not unwind.
            let status = unsafe { pthread_key_create(&raw mut created, None) };
            if status != 0 {
                return Err(
                    "pthread_key_create failed, so no execution-context backend can govern",
                );
            }
            #[cfg(target_os = "linux")]
            if created >= FIRST_BLOCK_KEYS {
                // SAFETY: `created` is the key just created, never published,
                // so no thread uses it; deleting a live key is permitted.
                let _ = unsafe { pthread_key_delete(created) };
                return Err("this process's free pthread keys start beyond glibc's first block, where a \
                            thread's first use could allocate: install another execution-context backend \
                            (install_execution_contexts) before declaring a native or mixed route");
            }
            let raw = usize::try_from(created).map_err(|_| "pthread key out of range")?;
            if raw == NO_KEY {
                return Err("pthread key out of range");
            }
            if KEY
                .compare_exchange(NO_KEY, raw, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                // Another setup published its key first: that one is used.
                // SAFETY: as above; this key was never published.
                let _ = unsafe { pthread_key_delete(created) };
            }
            Ok(())
        }

        pub(super) fn is_active(key: Key) -> bool {
            if DEGRADED.load(Ordering::Relaxed) {
                return true;
            }
            // SAFETY: `key` came from KEY: a key that pthread_key_create
            // returned and nothing deletes. getspecific reads the calling
            // thread's value; it does not unwind. The result is only compared.
            !unsafe { pthread_getspecific(key) }.is_null()
        }

        /// Marks the calling thread; returns its previous state, or None (and
        /// degrades every context) if the value could not be written.
        pub(super) fn enter(key: Key) -> Option<bool> {
            // SAFETY: as in `is_active`.
            let previous = !unsafe { pthread_getspecific(key) }.is_null();
            // SAFETY: a live key, as in `is_active`; the value is a sentinel
            // that pthread stores opaquely and nothing dereferences. A key below
            // glibc's first block, or any Darwin key, needs no allocation. A C
            // function: it does not unwind.
            if unsafe { pthread_setspecific(key, active()) } != 0 {
                DEGRADED.store(true, Ordering::Relaxed);
                return None;
            }
            Some(previous)
        }

        pub(super) fn restore(key: Key, previous: bool) {
            let value = if previous {
                active()
            } else {
                core::ptr::null()
            };
            // SAFETY: as in `enter`.
            if unsafe { pthread_setspecific(key, value) } != 0 {
                DEGRADED.store(true, Ordering::Relaxed);
            }
        }
    }

    /// No built-in backend on this target: an installed one must govern.
    #[cfg(not(any(
        all(target_os = "macos", target_pointer_width = "64"),
        all(target_os = "linux", target_env = "gnu")
    )))]
    mod keys {
        use super::super::{ContextBackend, ContextFacility, ContextScope};

        #[derive(Clone, Copy)]
        pub(in super::super) enum Key {}

        pub(in super::super) const BACKEND: ContextBackend =
            ContextBackend::new("up-rust-core/none", 0, ContextScope::OsThread);

        pub(in super::super) static BUILTIN: ContextFacility =
            ContextFacility::new(&super::Builtin);

        pub(super) fn key() -> Option<Key> {
            None
        }

        pub(super) fn create() -> Result<(), &'static str> {
            Err("no execution-context backend governs this SDK instance on this target: install one \
                 (install_execution_contexts) before declaring a native or mixed route")
        }

        pub(super) fn is_active(key: Key) -> bool {
            match key {}
        }

        pub(super) fn enter(key: Key) -> Option<bool> {
            match key {}
        }

        pub(super) fn restore(key: Key, _previous: bool) {
            match key {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    extern crate std;

    use super::{
        admit_native_route, inside_native_work, install_execution_contexts,
        installed_execution_contexts, ContextBackend, ContextCell, ContextFacility,
        ContextInstallError, ContextScope, ExecutionContexts, NativeScope,
    };

    fn admitted() {
        admit_native_route().expect("a backend governs this test target");
    }

    #[test]
    fn a_scope_nests_and_restores_exactly_on_return_and_on_unwind() {
        admitted();
        assert!(!inside_native_work());
        let outer = NativeScope::enter();
        assert!(inside_native_work());
        {
            let _inner = NativeScope::enter();
            assert!(inside_native_work());
        }
        assert!(
            inside_native_work(),
            "an inner scope's end never ends the outer one"
        );
        let unwound = std::panic::catch_unwind(|| {
            let _nested = NativeScope::enter();
            panic!("caller code unwinds inside a nested scope");
        });
        assert!(unwound.is_err());
        assert!(
            inside_native_work(),
            "the nested scope restored its own previous state"
        );
        drop(outer);
        assert!(!inside_native_work());
        assert!(NativeScope::enter_if(false).is_none());
        assert!(!inside_native_work());
        let unwound = std::panic::catch_unwind(|| {
            let _outermost = NativeScope::enter();
            panic!("caller code unwinds inside the outermost scope");
        });
        assert!(unwound.is_err());
        assert!(
            !inside_native_work(),
            "the outermost scope restored the outside state"
        );
    }

    // The image backends have one application context by premise.
    #[cfg(not(any(
        up_rust_native32_model = "cortex-m7-an500",
        up_rust_native32_model = "riscv32-sifive-e"
    )))]
    #[test]
    fn another_thread_is_outside_while_a_scope_is_open_here() {
        admitted();
        let scope = NativeScope::enter();
        assert!(inside_native_work());
        let elsewhere = std::thread::spawn(|| {
            let before = inside_native_work();
            let during = {
                let _own = NativeScope::enter();
                inside_native_work()
            };
            (before, during, inside_native_work())
        })
        .join()
        .expect("the other thread");
        assert_eq!(elsewhere, (false, true, false));
        assert!(
            inside_native_work(),
            "the other thread's scope did not touch this one"
        );
        drop(scope);
        assert!(!inside_native_work());
    }

    struct Other;

    impl ExecutionContexts for Other {
        fn backend(&self) -> ContextBackend {
            ContextBackend::new("test/other", 1, ContextScope::Provider("test"))
        }
        fn with_current(&self, visit: &mut dyn FnMut(Option<&ContextCell>)) {
            visit(None);
        }
    }

    static OTHER: ContextFacility = ContextFacility::new(&Other);

    /// Describes itself as whichever backend governs: the same backend.
    struct Governing;

    impl ExecutionContexts for Governing {
        fn backend(&self) -> ContextBackend {
            installed_execution_contexts().expect("a backend governs")
        }
        fn with_current(&self, visit: &mut dyn FnMut(Option<&ContextCell>)) {
            visit(None);
        }
    }

    static GOVERNING: ContextFacility = ContextFacility::new(&Governing);

    #[test]
    fn the_governing_backend_stays_and_a_different_one_is_refused() {
        admitted();
        let governing = installed_execution_contexts().expect("a backend governs");
        assert_eq!(admit_native_route(), Ok(()), "admission is idempotent");
        assert_eq!(
            install_execution_contexts(&OTHER),
            Err(ContextInstallError::Conflict {
                installed: governing
            })
        );
        assert_eq!(
            install_execution_contexts(&GOVERNING),
            Ok(()),
            "an equal descriptor is the same backend"
        );
        assert_eq!(
            installed_execution_contexts(),
            Some(governing),
            "nothing was replaced"
        );
    }
}
