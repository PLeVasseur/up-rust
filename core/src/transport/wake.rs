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

//! Storage for one async waker, reserved by core and filled by `up-rust-tokio`.
//!
//! Core stays free of `core::task` and `core::future` (R34). A waker is two
//! machine words of opaque storage plus a state word, and `up-rust-tokio`
//! registers a hook that knows what those words mean. One [`RouteWake`] per call
//! slot and per receive route, so a call does not share a waker with another
//! (design 2.1). The async layer clears its registration when the `Call` or
//! `Recv` that registered a waker completes or drops ([`RouteWake::clear`]), so
//! a late completion does not wake a stale task; on a serialized route the SDK
//! also clears it when the owner ends (its crate-private `clear_route`).

use crate::platform::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;

/// What the async layer's hook is being asked to do.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeEvent {
    /// A frame or completion arrived: wake the stored waker, if any.
    Wake,
    /// The owner is finished with this cell: drop any stored waker without waking it.
    Clear,
}

/// A hook installed by the async layer. Called with the cell and the event.
#[doc(hidden)]
pub type WakeHook = fn(&RouteWake, WakeEvent);

/// Process-lifetime storage for one executor registration, reused only after clear.
/// The owning adapter registers before waiting and polls again after registration
/// and every wake: wakes are hints, never evidence that a value is ready. The
/// adapter clears on Call/Recv drop. Completion threads may wake concurrently;
/// the adapter owns one atomic arbitration protocol for all storage accesses,
/// and the unsafe [`Self::state`] contract binds it. Core itself never
/// allocates, frees, blocks, or interprets the stored words.
///
/// A hook is caller code: it may panic, wait, allocate, free, or reenter the
/// SDK, and core relies on none of its behavior for memory safety or for any
/// guarantee. Where it runs is therefore the SDK's boundary (R4-01, R5-01), not
/// a duty of the hook. The SDK runs a hook in exactly these places:
///
/// - `TransportRuntime::deliver_deferred_wakes`, an operation of its own that
///   runs recorded requests and nothing else, in its caller's context; and the
///   end of `service`, `wait` or `pump` on a transport with no native route,
///   after the pass has returned. Both deliver every recorded request, native
///   and serialized cells alike.
/// - A serialized route's own operations, through [`Self::wake_route`] and
///   [`Self::clear_route`]: its own polls and an owner's drop, in the context
///   of whoever called that operation.
///
/// Everywhere else the request is recorded ([`Self::defer`]) and runs no
/// caller code: in every pass that serves more than one route, in the owned
/// MCU interrupt cycle, in every binding report (`RuntimePort`), from whichever
/// transport and permitted context it comes, and on every cell of a native or mixed
/// route, whose own paths are native work ([`Self::mark_native`]). The public
/// [`Self::wake`] and [`Self::clear`] run the hook in their caller's context;
/// the SDK's own paths use the class-aware forms.
///
/// A caller's context can itself be caller code that the SDK is running inside
/// native work, holding an application handle (RES-1). There the public
/// [`Self::wake`] records instead of running the hook, and [`Self::clear`] drops
/// the request and runs no hook: the hook is caller code, which the native rule
/// keeps out of native work. Whether a call is inside native work is the
/// calling execution context's state (`platform::context`).
///
/// Never replace a hook with an incompatible protocol while storage is occupied.
// [impl->req~ssr-async-seam~1]
#[doc(hidden)]
pub struct RouteWake {
    hook: AtomicPtr<()>,
    /// Arbitration word for `storage`, owned by the async layer.
    state: AtomicUsize,
    /// A stored waker's bytes, owned by the async layer. Never interpreted by core.
    storage: UnsafeCell<[MaybeUninit<usize>; 2]>,
    /// SDK-owned sticky request recorded instead of invoking the hook; consumed
    /// by `run_deferred` in an operation that does no route work.
    pending: AtomicBool,
    /// SDK-owned route class, set once during setup and never cleared: true on
    /// the cells of a route that carries native payloads, wholly or mixed. Such a
    /// cell's SDK-side wake only records and its SDK-side release runs no hook.
    /// No safe caller can set or clear it.
    native: AtomicBool,
}

impl core::fmt::Debug for RouteWake {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RouteWake").finish_non_exhaustive()
    }
}

// SAFETY: `storage` is accessed only by the async layer through its `state`
// arbitration; core never touches it, and every other field is atomic.
unsafe impl Sync for RouteWake {}
// SAFETY: as above.
unsafe impl Send for RouteWake {}

impl RouteWake {
    /// A cell with no hook.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            hook: AtomicPtr::new(core::ptr::null_mut()),
            state: AtomicUsize::new(0),
            storage: UnsafeCell::new([MaybeUninit::uninit(), MaybeUninit::uninit()]),
            pending: AtomicBool::new(false),
            native: AtomicBool::new(false),
        }
    }

    /// Marks this cell as belonging to a route that carries native payloads,
    /// wholly or mixed. Called during setup only, before the route can be
    /// reached at runtime; the mark is permanent.
    pub(crate) fn mark_native(&self) {
        self.native.store(true, Ordering::Release);
    }

    /// Whether this cell belongs to a native or mixed route. A load only.
    pub(crate) fn is_native(&self) -> bool {
        self.native.load(Ordering::Acquire)
    }

    /// The arbitration word for [`Self::storage_ptr`], for the async layer.
    ///
    /// # Safety
    /// Only the async layer's waker protocol may touch this word: a stored waker's
    /// validity is decided by it, so a stray write makes the hook read garbage as a
    /// waker. The caller must uphold the one protocol in effect on this cell.
    #[must_use]
    pub unsafe fn state(&self) -> &AtomicUsize {
        &self.state
    }

    /// Where the async layer keeps a waker. Writing through the pointer, or
    /// reading a value from it, is up to the async layer's protocol over
    /// [`Self::state`]. Taking the pointer is harmless, like `UnsafeCell::get`.
    #[must_use]
    pub fn storage_ptr(&self) -> *mut [MaybeUninit<usize>; 2] {
        self.storage.get()
    }

    /// Installs the hook the async layer wants called on completion.
    pub fn install_hook(&self, hook: WakeHook) {
        self.hook.store(hook as *mut (), Ordering::Release);
    }

    /// Forgets a registered waker: drops any recorded request, then runs the
    /// installed hook with [`WakeEvent::Clear`] in the caller's context. For the
    /// async layer's own use, from its own future's drop or completion; the SDK's
    /// own releases use [`Self::clear_route`]. A request recorded concurrently
    /// with this call can still arrive later as a spurious hint, which the
    /// registration contract above allows.
    ///
    /// Called inside native SDK work (RES-1), it drops the request and runs no
    /// hook: the registration stays until the cell's next registration replaces
    /// it or a later `clear` outside native work clears it, as on a native cell,
    /// and a late delivery can wake it only spuriously.
    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
        if crate::platform::context::inside_native_work() {
            return;
        }
        self.notify(WakeEvent::Clear);
    }

    /// Drops a recorded request without running a hook. For an owner that ends
    /// with its cleanup left due: the request must not reach the cell's next
    /// owner, and the due cleanup's [`Self::clear_route`] runs the hook later.
    pub(crate) fn drop_request(&self) {
        self.pending.store(false, Ordering::Release);
    }

    /// The SDK's release of this cell when its owning call slot or route owner
    /// ends. A wake request recorded for the finished owner is dropped first, so
    /// a later delivery does not carry it to the cell's next owner. On a
    /// serialized route's cell it then runs the hook with [`WakeEvent::Clear`]
    /// inline, on that route's own path. On a native or mixed route's cell it
    /// runs no hook: that path is native work, so the async layer clears its
    /// own registration from its own context (with [`Self::clear`]) before it
    /// ends the owner. A registration it leaves behind is never read by core;
    /// it is replaced or cleared by the cell's next registration, and a late
    /// delivery can wake it only spuriously.
    pub(crate) fn clear_route(&self) {
        self.pending.store(false, Ordering::Release);
        if !self.is_native() {
            self.notify(WakeEvent::Clear);
        }
    }

    /// Runs the installed hook with [`WakeEvent::Wake`], if any, in the
    /// caller's context. For the async layer's or application's own use. The
    /// SDK's own paths use [`Self::wake_route`] or [`Self::defer`].
    ///
    /// Called inside native SDK work (RES-1), it records the request instead,
    /// for `TransportRuntime::deliver_deferred_wakes` to run outside it.
    pub fn wake(&self) {
        if crate::platform::context::inside_native_work() {
            self.defer();
            return;
        }
        self.notify(WakeEvent::Wake);
    }

    /// The SDK's wake of this cell on a route's own path (CALLBACK-002): the
    /// route's own polls and an owner's drop. On a serialized route's cell it
    /// runs the hook inline. On a native or mixed route's cell it records the
    /// request instead ([`Self::defer`]): every own path of a native route is
    /// native work, and a hook is caller code. The caller notifies the SDK-owned
    /// signal afterwards, as for any recorded request.
    pub(crate) fn wake_route(&self) {
        if self.is_native() {
            self.defer();
        } else {
            self.notify(WakeEvent::Wake);
        }
    }

    /// Records a sticky wake request in SDK-owned state and invokes no hook or
    /// other caller-provided code. Release orders the request before the
    /// caller's following SDK-owned signal notification. Requests coalesce.
    pub(crate) fn defer(&self) {
        self.pending.store(true, Ordering::Release);
    }

    /// Delivers one recorded wake request, at most once, in the caller's
    /// context: runs the installed hook, if any, and says whether a request was
    /// consumed. Requests coalesce like wake hints. The flag is consumed before
    /// the hook runs, so a hook that panics, reenters or never returns cannot
    /// make this request run twice. Outside tests the SDK calls it only from
    /// `TransportRuntime::deliver_deferred_wakes`, for every route class.
    pub(crate) fn run_deferred(&self) -> bool {
        if self.pending.swap(false, Ordering::AcqRel) {
            self.notify(WakeEvent::Wake);
            true
        } else {
            false
        }
    }

    /// Whether a deferred request is recorded. A load only: invokes no hook.
    pub(crate) fn deferred_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    fn notify(&self, event: WakeEvent) {
        let hook = self.hook.load(Ordering::Acquire);
        if hook.is_null() {
            return;
        }
        // SAFETY: only `install_hook` writes this pointer, from a `WakeHook`
        // function pointer, which is valid for the whole program.
        let hook: WakeHook = unsafe { core::mem::transmute(hook) };
        hook(self, event);
    }
}

impl Default for RouteWake {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = assert!(!core::mem::needs_drop::<RouteWake>());
