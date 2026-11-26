//! Synchronous stack wait registrations. No public guard or borrowed callback.
use super::{device, Exclusion, Monotonic, Native, Platform, WaitResult};
use crate::platform::atomic::{AtomicPtr, AtomicU32, Ordering};
use core::cell::UnsafeCell;

struct Frame {
    next: *mut Frame,
    word: *const AtomicU32,
    deadline: u64,
    notified: bool,
}
// Safety invariant: every nonnull link points into a live initialized Frame in
// a synchronous wait's UnsafeCell. That function never moves its frame after
// publication and unlinks before returning. All link/field accesses are under
// the one SDK interrupt mask, with no callback or escaping frame reference.
static HEAD: AtomicPtr<Frame> = AtomicPtr::new(core::ptr::null_mut());

/// # Safety
/// p is a currently linked, live frame owned by this synchronous wait. The SDK
/// global mask is held, and no reference to any frame is live. Removes p from
/// the list; no future list operation retains an access path to p.
unsafe fn unlink(p: *mut Frame) {
    let mut at = HEAD.load(Ordering::Relaxed);
    let mut prior: *mut Frame = core::ptr::null_mut();
    while !at.is_null() {
        // SAFETY: HEAD invariant and held mask establish live initialized
        // aligned frame storage; raw copied link does not create an alias.
        let next = unsafe { (*at).next };
        if at == p {
            if prior.is_null() {
                HEAD.store(next, Ordering::Relaxed);
            } else {
                // SAFETY: prior is a live linked frame observed in this masked
                // traversal; no other accessor or exclusive reference exists.
                unsafe { (*prior).next = next };
            }
            return;
        }
        prior = at;
        at = next;
    }
}

pub(super) fn wait(word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
    if !super::ready() {
        return WaitResult::Returned;
    }
    let frame = UnsafeCell::new(Frame {
        next: core::ptr::null_mut(),
        word: core::ptr::from_ref(word),
        deadline: deadline.map_or(u64::MAX, |d| d.0),
        notified: false,
    });
    let p = frame.get();
    // frame stays at this stack address until explicit unlink. No public guard
    // can be forgotten and no callback can unwind this function while linked.
    {
        let gate = Exclusion::new();
        let _guard = gate.enter();
        // SAFETY: p derives from this initialized live UnsafeCell, exclusive
        // before publication. No frame borrow or pointer escapes except HEAD.
        unsafe { (*p).next = HEAD.load(Ordering::Relaxed) };
        HEAD.store(p, Ordering::Relaxed);
    }
    loop {
        let gate = Exclusion::new();
        let guard = gate.enter();
        // SAFETY: frame remains live in this wait; HEAD invariant and mask
        // exclude every other accessor; the field is copied, no borrow escapes.
        let notified = unsafe { (*p).notified };
        let changed = word.load(Ordering::Acquire) != expected;
        let expired = deadline.is_some_and(|d| Native.now().0 >= d.0);
        if notified || changed || expired {
            // SAFETY: p was linked above, never unlinked, frame not moved, mask
            // held; all temporary raw field reads ended before removing it.
            unsafe { unlink(p) };
            super::rearm();
            drop(guard);
            return if notified || changed {
                WaitResult::Returned
            } else {
                WaitResult::TimedOut
            };
        }
        super::rearm();
        // No Rust reference into frame/list exists while hardware wakes us.
        // The global mask stays held across compare -> WFI. Individually enabled
        // timer/software sources can wake WFI with global delivery masked; after
        // exact mask restoration their owned handlers may service/notify.
        // The deadline can pass between the first check and rearm's clock
        // sample; an elapsed waiter is excluded from alarm selection. Recheck
        // here so that exclusion cannot turn a finite wait into an infinite one.
        if deadline.is_some_and(|d| Native.now().0 >= d.0) {
            drop(guard);
            continue;
        }
        device::sleep();
        drop(guard);
    }
}

pub(super) fn wake(word: &AtomicU32, all: bool) {
    let gate = Exclusion::new();
    let _guard = gate.enter();
    let mut at = HEAD.load(Ordering::Relaxed);
    while !at.is_null() {
        // SAFETY: HEAD invariant plus global mask gives initialized live
        // aligned frame; no reference escapes this callback-free traversal.
        let f = unsafe { &mut *at };
        if core::ptr::eq(f.word, word) && !f.notified {
            f.notified = true;
            device::pend();
            if !all {
                break;
            }
        }
        at = f.next;
    }
}

pub(super) fn next(now: u64) -> u64 {
    let gate = Exclusion::new();
    let _guard = gate.enter();
    let mut at = HEAD.load(Ordering::Relaxed);
    let mut due = u64::MAX;
    while !at.is_null() {
        // SAFETY: same masked list invariant as wake; no callback/borrow escapes.
        let f = unsafe { &*at };
        // Elapsed waiters already have a pending/entered timer or are presently
        // executing their synchronous recheck. Do not perpetually retrigger the
        // interrupt and starve the context that needs to unlink them.
        if !f.notified && f.deadline > now {
            due = due.min(f.deadline);
        }
        at = f.next;
    }
    due
}
