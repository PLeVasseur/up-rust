//! Synchronous stack wait registrations. No public guard or borrowed callback.
use super::{decision, device, Exclusion, Monotonic, Native, Platform, WaitResult};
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
    // Set when the deadline recheck before sleeping fails to read the clock:
    // the next pass then ends the wait as Returned without sleeping.
    let mut read_failed = false;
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
        // The backend's own read. A failed read, here or at the recheck
        // below, ends the wait as Returned: no sleep on an unknown time.
        let check = if read_failed {
            decision::Deadline::ReadFailed
        } else {
            decision::deadline(deadline, || Native.try_now())
        };
        if let Some(result) = decision::wait_end(notified, changed, check) {
            // SAFETY: unlink's precondition holds on every path that reaches
            // this one call, a failed read's included. The mask is held: guard
            // was entered at the top of this pass and is dropped only below.
            // p is linked and live: it was linked once before the loop, this
            // call, which returns at once, is the only unlink, and frame is
            // this function's local, never moved. No frame reference is
            // live: the copied read of notified above has ended, and neither
            // the clock read nor the decision touches the frame.
            unsafe { unlink(p) };
            super::rearm();
            drop(guard);
            return result;
        }
        super::rearm();
        // No Rust reference into frame/list exists while hardware wakes us.
        // The global mask stays held across compare -> WFI. Individually enabled
        // timer/software sources can wake WFI with global delivery masked; after
        // exact mask restoration their owned handlers may service/notify.
        // The deadline can pass between the first check and rearm's clock
        // sample; an elapsed waiter is excluded from alarm selection. Recheck
        // here so that exclusion cannot turn a finite wait into an infinite one.
        // A failed read here does not sleep either: the next pass ends the wait.
        match decision::deadline(deadline, || Native.try_now()) {
            decision::Deadline::Open => {}
            decision::Deadline::Passed => {
                drop(guard);
                continue;
            }
            decision::Deadline::ReadFailed => {
                read_failed = true;
                drop(guard);
                continue;
            }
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
