// SPDX-License-Identifier: Apache-2.0
//! RevokeFence & PinnedForeignOwner Loom models (6 concurrency schedules).
use crate::explore;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering::*};
use loom::thread;

const REVOKED: u32 = 1 << 31;
const ALL: u32 = 15;
const DESTROYED: u32 = 16;

struct Fence {
    state: AtomicU32,
    wake: AtomicU32,
    ordered_poll: bool,
}

struct Active(Arc<Fence>);

impl Fence {
    fn open() -> Arc<Self> {
        Arc::new(Self {
            state: AtomicU32::new(0),
            wake: AtomicU32::new(0),
            ordered_poll: false,
        })
    }

    fn enter(this: &Arc<Self>) -> Option<Active> {
        let old = this.state.load(Relaxed);
        if old & REVOKED != 0 || old == REVOKED - 1 {
            return None;
        }
        this.state
            .compare_exchange(old, old + 1, Acquire, Relaxed)
            .ok()?;
        Some(Active(this.clone()))
    }

    fn revoke(&self) -> u32 {
        self.state.fetch_or(REVOKED, AcqRel)
    }

    fn quiet(&self) -> bool {
        self.state.load(Acquire) == REVOKED
    }

    fn take_wake(&self) -> bool {
        self.wake.swap(0, AcqRel) != 0
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        if self.0.state.fetch_sub(1, Release) == REVOKED | 1 {
            if self.0.ordered_poll {
                assert_eq!(self.0.wake.swap(1, Release), 0);
            } else {
                self.0.wake.store(1, Release);
            }
        }
    }
}

#[test]
fn admission_vs_revoke_and_last_leave() {
    explore(
        "teardown_revoke",
        &["idle", "one active", "two active"],
        || {
            let f = Fence::open();
            let first = Fence::enter(&f).unwrap();
            let peer = f.clone();
            let entering = thread::spawn(move || {
                if let Some(active) = Fence::enter(&peer) {
                    assert!(!peer.quiet());
                    drop(active);
                }
            });
            let leaving = thread::spawn(move || drop(first));
            let at_revoke = f.revoke();
            entering.join().unwrap();
            leaving.join().unwrap();
            assert!(f.quiet());
            assert!(Fence::enter(&f).is_none());
            assert_eq!(f.take_wake(), at_revoke != 0);
            assert_eq!(f.revoke(), REVOKED);
            assert!(!f.take_wake());
            at_revoke as usize
        },
    );
}

#[test]
fn supervisor_consumes_the_single_debt_even_if_quiet_precedes_wake() {
    explore(
        "teardown_poll",
        &["busy", "quiet before wake observed", "wake observed"],
        || {
            let mut f = Fence::open();
            Arc::get_mut(&mut f).unwrap().ordered_poll = true;
            let active = Fence::enter(&f).unwrap();
            assert_eq!(f.revoke(), 1);
            let task = thread::spawn(move || drop(active));
            let early = f.take_wake();
            let quiet = f.quiet();
            assert!(!early || quiet);
            task.join().unwrap();
            assert!(f.quiet());
            assert_ne!(early, f.take_wake());
            assert!(!f.take_wake());
            usize::from(quiet) + usize::from(early)
        },
    );
}

struct Owner {
    fence: Arc<Fence>,
    flags: AtomicU32,
}

impl Owner {
    fn new() -> Self {
        Self {
            fence: Fence::open(),
            flags: AtomicU32::new(0),
        }
    }

    fn confirm(&self, flag: u32) {
        if self.fence.state.load(Acquire) & REVOKED != 0 {
            self.flags.fetch_or(flag, Release);
        }
    }

    fn destroy(&self) -> bool {
        self.fence.quiet()
            && self
                .flags
                .compare_exchange(ALL, ALL | DESTROYED, AcqRel, Acquire)
                .is_ok()
    }
}

#[test]
fn destroy_linearizes_only_after_last_leave() {
    explore("teardown_destroy", &["retry", "drained"], || {
        let owner = Owner::new();
        let active = Fence::enter(&owner.fence).unwrap();
        owner.fence.revoke();
        for flag in [1, 2, 4, 8] {
            owner.confirm(flag);
        }
        assert!(!owner.destroy());
        let data = Arc::new(AtomicU32::new(0));
        let peer = data.clone();
        let task = thread::spawn(move || {
            peer.store(42, Relaxed);
            drop(active);
        });
        let claimed = owner.destroy();
        if claimed {
            assert_eq!(data.load(Relaxed), 42);
        }
        task.join().unwrap();
        assert_ne!(claimed, owner.destroy());
        assert!(!owner.destroy());
        assert_eq!(owner.flags.load(Relaxed), ALL | DESTROYED);
        assert!(Fence::enter(&owner.fence).is_none());
        usize::from(claimed)
    });
}

#[test]
fn last_confirmation_vs_supervisor_claim() {
    explore("teardown_confirm", &["missing", "confirmed"], || {
        let owner = Arc::new(Owner::new());
        owner.confirm(8);
        owner.fence.revoke();
        for flag in [1, 2, 4] {
            owner.confirm(flag);
        }
        assert!(!owner.destroy());
        let peer = owner.clone();
        let task = thread::spawn(move || peer.confirm(8));
        let claimed = owner.destroy();
        task.join().unwrap();
        assert_ne!(claimed, owner.destroy());
        owner.confirm(8);
        assert!(!owner.destroy());
        usize::from(claimed)
    });
}

#[test]
fn exactly_one_poller_takes_a_published_debt() {
    explore("teardown_take", &["supervisor", "peer"], || {
        let f = Fence::open();
        let first = Fence::enter(&f).unwrap();
        let last = Fence::enter(&f).unwrap();
        assert_eq!(f.revoke(), 2);
        drop(first);
        assert!(!f.take_wake());
        drop(last);
        let peer = f.clone();
        let poll = thread::spawn(move || peer.take_wake());
        let supervisor = f.take_wake();
        let other = poll.join().unwrap();
        assert_ne!(supervisor, other);
        assert!(!f.take_wake());
        assert!(f.quiet());
        usize::from(other)
    });
}

/// `confirm()` racing `revoke()` on `PinnedForeignOwner`.
#[test]
fn concurrent_confirm_vs_revoke() {
    explore(
        "new_teardown_confirm_vs_revoke",
        &["confirm_before_revoke_ignored", "confirm_after_revoke_kept"],
        || {
            let owner = Arc::new(Owner::new());
            let peer = owner.clone();
            let confirmer = thread::spawn(move || peer.confirm(8));
            let _ = owner.fence.revoke();
            confirmer.join().unwrap();

            for flag in [1, 2, 4] {
                owner.confirm(flag);
            }
            let first = owner.destroy();
            if first {
                // Concurrent confirm landed after revoke; second destroy MUST fail!
                assert!(!owner.destroy());
                assert_eq!(owner.flags.load(Relaxed), ALL | DESTROYED);
                1
            } else {
                // Pre-revoke confirm was ignored; flags must NOT have bit 8 set.
                assert_eq!(owner.flags.load(Relaxed), 1 | 2 | 4);
                owner.confirm(8);
                assert!(owner.destroy());
                assert!(!owner.destroy());
                assert_eq!(owner.flags.load(Relaxed), ALL | DESTROYED);
                0
            }
        },
    );
}
