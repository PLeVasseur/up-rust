//! Permanent MCU worker registrations. No runtime allocation or list removal.
use super::{decision, device, Exclusion, Masked, NativeInit, Platform};
use crate::platform::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use crate::platform::prepared::WorkerObservation;
use crate::platform::PlatformInit;
use crate::transport::deadline_service;
use crate::transport::error::StartupError;
use crate::transport::mode::RuntimeCore;
use crate::transport::{DeadlineServiceEntry, TimingGap};

const PARKED: u32 = 0;
const ACTIVE: u32 = 1;
const INACTIVE: u32 = 2;

struct Cursor {
    previous: Option<u64>,
    next: u64,
}
struct Node {
    // Safety invariant: null or a fully initialized permanent shared Node;
    // fixed before HEAD publication, never changed afterwards.
    next: *const Node,
    // Safety invariant: null or an initialized permanently shared RuntimeCore,
    // installed at most once by Release publication; never replaced/reclaimed.
    core: AtomicPtr<RuntimeCore>,
    command: AtomicU32,
    requested: AtomicBool,
    cursor: Masked<Cursor>,
    word: &'static AtomicU32,
    platform: &'static dyn Platform,
}
// SAFETY: next names only immutable permanent Nodes; all mutable fields are
// atomics or Masked. word/platform are shared Sync references. No node, core,
// or next link is reclaimed, replaced, or exposed through a mutable alias.
unsafe impl Sync for Node {}

// Safety invariant: null or a fully initialized permanently shared Node.
// The finite acyclic chain contains only older permanent registrations.
static HEAD: AtomicPtr<Node> = AtomicPtr::new(core::ptr::null_mut());

impl Node {
    /// # Safety-usable invariant
    /// Some is the initialized permanent shared core published to this node;
    /// no mutable reference is produced and the lifetime is never shortened.
    fn core(&self) -> Option<&'static RuntimeCore> {
        let ptr = self.core.load(Ordering::Acquire);
        if ptr.is_null() {
            return None;
        }
        // SAFETY: core field invariant supplies aligned initialized static
        // backing; Acquire observes activation's Release. No reset/free exists.
        Some(unsafe { &*ptr })
    }
}

/// # Safety
/// ptr is null or one published permanent node. It must not point into setup
/// storage still being exclusively initialized. Returns only a shared alias.
unsafe fn node(ptr: *const Node) -> Option<&'static Node> {
    if ptr.is_null() {
        None
    } else {
        // SAFETY: caller supplies a published initialized aligned permanent
        // Node with shared-only aliases; no mutation of its ordinary fields.
        Some(unsafe { &*ptr })
    }
}

pub(crate) struct Worker {
    node: &'static Node,
    activated: bool,
    committed: bool,
}
impl Worker {
    pub(crate) fn platform(&self) -> &'static dyn Platform {
        self.node.platform
    }
    pub(crate) fn observation(&self) -> WorkerObservation {
        WorkerObservation::Mcu {
            board: device::BOARD,
            clock_hz: device::CLOCK_HZ,
            stack_bytes: super::stack_bytes(),
        }
    }
    pub(crate) fn activate(&mut self, entry: DeadlineServiceEntry) -> Result<(), TimingGap> {
        if self.activated || self.node.command.load(Ordering::Acquire) != PARKED {
            return Err(TimingGap::WorkerActivationFailed);
        }
        let core = entry.core();
        // Only initialized permanent shared input is installed. No callback or
        // reentry occurs between cursor initialization and ACTIVE publication.
        // SAFETY: private copied cursor fields, no callback or escaping borrow.
        unsafe {
            self.node.cursor.with(|c| {
                c.previous = core.activation_sample_ns;
            })
        };
        self.node
            .core
            .compare_exchange(
                core::ptr::null_mut(),
                core::ptr::from_ref(core).cast_mut(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .map_err(|_| TimingGap::WorkerActivationFailed)?;
        self.activated = true;
        self.node.command.store(ACTIVE, Ordering::Release);
        self.node.requested.store(true, Ordering::Release);
        device::pend();
        Ok(())
    }
    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }
    pub(crate) fn cancel(&mut self) -> Result<(), TimingGap> {
        if !self.committed {
            if let Some(core) = self.node.core() {
                core.shared.cancel_deadline_service();
            }
            self.node.command.store(INACTIVE, Ordering::Release);
            device::pend();
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}

pub(crate) fn prepare(
    memory: &crate::memory::StartupMemory,
    native: &'static NativeInit,
    signal: &'static crate::signal::Signal,
) -> Result<Worker, StartupError> {
    if !super::ready() {
        return Err(StartupError::InvalidConfig(
            "MCU Native needs the SDK-owned boot entry",
        ));
    }
    let placed = memory.place(Node {
        next: core::ptr::null(),
        core: AtomicPtr::new(core::ptr::null_mut()),
        command: AtomicU32::new(PARKED),
        requested: AtomicBool::new(false),
        cursor: Masked::new(Cursor {
            previous: None,
            next: u64::MAX,
        }),
        word: signal.service_word(),
        platform: native.runtime(),
    })?;
    let gate = Exclusion::new();
    let _guard = gate.enter();
    placed.next = HEAD.load(Ordering::Acquire);
    // Consume the exclusive startup reference before publishing any pointer.
    let shared: &'static Node = placed;
    HEAD.store(core::ptr::from_ref(shared).cast_mut(), Ordering::Release);
    Ok(Worker {
        node: shared,
        activated: false,
        committed: false,
    })
}

pub(super) fn wake(word: &AtomicU32) {
    let mut ptr = HEAD.load(Ordering::Acquire).cast_const();
    // SAFETY: HEAD and each immutable next satisfy node's published static
    // chain precondition. Capturing HEAD bounds this traversal to that chain.
    while let Some(n) = unsafe { node(ptr) } {
        if core::ptr::eq(n.word, word) && n.command.load(Ordering::Acquire) == ACTIVE {
            n.requested.store(true, Ordering::Release);
            device::pend();
        }
        ptr = n.next;
    }
}

/// # Safety
/// Called only by the SDK-owned nonnested timer/software interrupt wrappers
/// after boot. No other dispatcher may execute until this call returns. This
/// guarantees one writer of the service cursor across callbacks; callbacks may
/// still insert/cancel nodes, wake, or invoke manual service on the core.
pub(super) unsafe fn dispatch() {
    let mut ptr = HEAD.load(Ordering::Acquire).cast_const();
    // SAFETY: published static finite chain as above; no reference is exclusive.
    while let Some(n) = unsafe { node(ptr) } {
        if n.command.load(Ordering::Acquire) == ACTIVE {
            n.requested.swap(false, Ordering::AcqRel);
            if let Some(core) = n.core() {
                // SAFETY: copy only, no callback/borrow escapes the mask.
                let previous = unsafe { n.cursor.with(|c| c.previous) };
                // No node-state reference remains across the cycle. Owned
                // interrupt context: SDK-owned notification only; route and
                // call hook requests are recorded, never run here or on the
                // interrupted thread's stack (R4-01).
                if let Some(done) = deadline_service::cycle_in::<true>(core, previous) {
                    // Safe code, decided by `decision::dispatched`. Only a
                    // `ServiceNow` plan stores the sticky request; `Until`
                    // and `ClockFailed` (a failing cycle's plan) store none,
                    // and `ClockFailed` is due at its retry time or never.
                    // The other stores of the request are `wake` (a
                    // notification of this node's word) and
                    // `Worker::activate`; neither runs in a cycle.
                    // So a clock that keeps failing re-pends no dispatch
                    // from its own cycles: while it fails, a dispatch comes
                    // at most once per retry, per external notification and
                    // per thread-mode wait (see `rearm`).
                    let decided = decision::dispatched(done.next);
                    if decided.request {
                        n.requested.store(true, Ordering::Release);
                    }
                    let due = decided.next;
                    // SAFETY: only callback-free copied assignments. Dispatcher
                    // nonnesting guarantees no competing cursor update was lost.
                    unsafe {
                        n.cursor.with(|c| {
                            c.previous = done.oldest_sample_ns;
                            c.next = due;
                        })
                    };
                } else {
                    n.command.store(INACTIVE, Ordering::Release);
                }
            }
        }
        ptr = n.next;
    }
    super::rearm();
}

/// Owned dispatch-epilogue decision for thread-mode hook delivery
/// (CALLBACK-001, withdrawn by R4-01).
///
/// # Safety-usable invariant
/// Always returns false and changes nothing: the owned epilogue never receives
/// the delivery token, so it returns to the interrupted context normally and
/// the thread-mode trampoline is never entered. Invokes no hook, binding or
/// application code.
///
/// A hook run by the trampoline would run on the interrupted thread's stack,
/// inside whatever that thread was doing, native work included, and the
/// trampoline would repeat while requests remained. Its existence establishes
/// neither isolation from that work, nor a stack bound, nor progress for the
/// interrupted thread, so no hook is delivered from it. Requests recorded by
/// owned dispatch stay recorded: `TransportRuntime::deliver_deferred_wakes`
/// delivers a serialized route's request in thread mode, as an operation of its
/// own, and the SDK-owned signal notification already woke blocked waiters.
pub(super) fn begin_delivery() -> bool {
    false
}

/// Owned return-gate decision. Unreachable while [`begin_delivery`] grants no
/// token; if reached, it ends the delivery.
///
/// # Safety-usable invariant
/// Always returns false, so the caller restores the interrupted context.
/// Invokes no hook.
pub(super) fn continue_delivery() -> bool {
    false
}

/// Next service time and sticky work request. No callbacks or cursor mutations.
pub(super) fn next() -> (u64, bool) {
    let mut due = u64::MAX;
    let mut requested = false;
    let mut ptr = HEAD.load(Ordering::Acquire).cast_const();
    // SAFETY: published static finite chain; only shared aliases are created.
    while let Some(n) = unsafe { node(ptr) } {
        if n.command.load(Ordering::Acquire) == ACTIVE {
            requested |= n.requested.load(Ordering::Acquire);
            // SAFETY: copies one field, no callback or alias escapes.
            due = due.min(unsafe { n.cursor.with(|c| c.next) });
        }
        ptr = n.next;
    }
    (due, requested)
}

// The core gate's init-reach probe (see `init_reach_probe.rs`).
#[cfg(up_rust_init_reach_probe = "platform::mcu::service")]
#[path = "../../init_reach_probe.rs"]
mod init_reach_probe;
