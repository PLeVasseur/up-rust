// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::{RevokeFence, PinnedForeignOwner}`.

use crate::{ABORTED, FAILED_PRECONDITION, explore};
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering::*};
use loom::thread;
use std::pin::Pin;
use up_binding_core::platform::{PinnedForeignOwner, RevokeFence, TeardownBarriers};

struct TrackedHandle {
    value: u32,
    drops: Arc<AtomicU32>,
}

type Owner = Pin<Arc<PinnedForeignOwner<TrackedHandle>>>;
type InstallJoin = thread::JoinHandle<
    Result<(), up_binding_core::CustodyRefused<up_core::RefusalCode, TrackedHandle>>,
>;

fn spawn_install(value: u32) -> (Owner, Arc<AtomicU32>, InstallJoin) {
    let drops = Arc::new(AtomicU32::new(0));
    let owner = Arc::pin(PinnedForeignOwner::<TrackedHandle>::new_uninitialized());
    let (peer, pd) = (owner.clone(), drops.clone());
    let h = thread::spawn(move || {
        peer.as_ref()
            .try_install(TrackedHandle { value, drops: pd })
    });
    (owner, drops, h)
}

fn tracked_owner(value: u32) -> (Owner, Arc<AtomicU32>) {
    let drops = Arc::new(AtomicU32::new(0));
    let h = TrackedHandle {
        value,
        drops: drops.clone(),
    };
    (Arc::pin(PinnedForeignOwner::new_unregistered(h)), drops)
}

impl Drop for TrackedHandle {
    fn drop(&mut self) {
        self.drops.fetch_add(1, AcqRel);
    }
}

#[test]
fn admission_vs_revoke_and_last_leave() {
    explore(
        "teardown_revoke",
        &[
            "blocked_idle",
            "blocked_woke",
            "entered_woke",
            "entered_idle",
        ],
        || {
            let f = Arc::new(RevokeFence::new());
            let first = RevokeFence::loom_try_enter(&f).expect("initial active guard");
            let peer = f.clone();
            let entering = thread::spawn(move || {
                if let Ok(active) = peer.try_enter() {
                    assert!(!peer.is_quiescent());
                    drop(active);
                    true
                } else {
                    false
                }
            });
            let leaving = thread::spawn(move || drop(first));
            f.revoke();
            let peer_entered = entering.join().unwrap();
            leaving.join().unwrap();
            assert!(f.is_quiescent());
            assert_eq!(f.try_enter().err(), Some(FAILED_PRECONDITION));
            let wake = f.take_wake_debt();
            f.revoke();
            assert!(!f.take_wake_debt());
            match (peer_entered, wake) {
                (false, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
                (true, false) => 3,
            }
        },
    );
}

#[test]
fn supervisor_consumes_the_single_debt_even_if_quiet_precedes_wake() {
    explore(
        "teardown_poll",
        &["busy", "quiet before wake observed", "wake observed"],
        || {
            let f = Arc::new(RevokeFence::new());
            let active = RevokeFence::loom_try_enter(&f).expect("open before revoke");
            f.revoke();
            let task = thread::spawn(move || drop(active));
            let early = f.take_wake_debt();
            let quiet = f.is_quiescent();
            assert!(!early || quiet);
            task.join().unwrap();
            assert!(f.is_quiescent());
            assert_ne!(early, f.take_wake_debt());
            assert!(!f.take_wake_debt());
            usize::from(quiet) + usize::from(early)
        },
    );
}

#[test]
fn destroy_linearizes_only_after_last_leave() {
    explore("teardown_destroy", &["retry", "drained"], || {
        let (owner, drops) = tracked_owner(42);
        let active = PinnedForeignOwner::loom_enter(&owner).expect("enter before revoke");
        owner.as_ref().revoke();
        owner.as_ref().confirm(TeardownBarriers::ALL);
        assert_eq!(owner.as_ref().try_destroy(), Err(FAILED_PRECONDITION));

        let data = Arc::new(AtomicU32::new(0));
        let peer = data.clone();
        let task = thread::spawn(move || {
            assert_eq!(active.with(|h| h.value), 42);
            peer.store(42, Relaxed);
            drop(active);
        });
        let claimed = owner.as_ref().try_destroy().is_ok();
        if claimed {
            assert_eq!(data.load(Relaxed), 42);
            assert_eq!(drops.load(Acquire), 1);
        }
        task.join().unwrap();
        assert_ne!(claimed, owner.as_ref().try_destroy().is_ok());
        assert_eq!(owner.as_ref().try_destroy(), Err(FAILED_PRECONDITION));
        assert!(owner.as_ref().is_destroyed());
        assert_eq!(drops.load(Acquire), 1);
        assert_eq!(owner.as_ref().enter().err(), Some(FAILED_PRECONDITION));
        usize::from(claimed)
    });
}

#[test]
fn last_confirmation_vs_supervisor_claim() {
    explore("teardown_confirm", &["missing", "confirmed"], || {
        let (owner, drops) = tracked_owner(7);
        owner.as_ref().confirm(TeardownBarriers::DEVICE_COMPLETED);
        owner.as_ref().revoke();
        owner.as_ref().confirm(
            TeardownBarriers::FOREIGN_DISABLED
                | TeardownBarriers::CALLBACKS_JOINED
                | TeardownBarriers::SAMPLES_RETURNED,
        );
        assert_eq!(owner.as_ref().try_destroy(), Err(FAILED_PRECONDITION));
        let peer = owner.clone();
        let task = thread::spawn(move || peer.as_ref().confirm(TeardownBarriers::DEVICE_COMPLETED));
        let claimed = owner.as_ref().try_destroy().is_ok();
        task.join().unwrap();
        assert_ne!(claimed, owner.as_ref().try_destroy().is_ok());
        owner.as_ref().confirm(TeardownBarriers::DEVICE_COMPLETED);
        assert_eq!(owner.as_ref().try_destroy(), Err(FAILED_PRECONDITION));
        assert_eq!(drops.load(Acquire), 1);
        usize::from(claimed)
    });
}

#[test]
fn exactly_one_poller_takes_a_published_debt() {
    explore("teardown_take", &["supervisor", "peer"], || {
        let f = Arc::new(RevokeFence::new());
        let first = f.try_enter().expect("first");
        let last = f.try_enter().expect("last");
        f.revoke();
        drop(first);
        assert!(!f.take_wake_debt());
        drop(last);
        let peer = f.clone();
        let poll = thread::spawn(move || peer.take_wake_debt());
        let supervisor = f.take_wake_debt();
        let other = poll.join().unwrap();
        assert_ne!(supervisor, other);
        assert!(!f.take_wake_debt());
        assert!(f.is_quiescent());
        usize::from(other)
    });
}

#[test]
fn concurrent_confirm_vs_revoke() {
    explore(
        "new_teardown_confirm_vs_revoke",
        &["confirm_before_revoke_ignored", "confirm_after_revoke_kept"],
        || {
            let (owner, drops) = tracked_owner(9);
            let peer = owner.clone();
            let confirmer =
                thread::spawn(move || peer.as_ref().confirm(TeardownBarriers::DEVICE_COMPLETED));
            owner.as_ref().revoke();
            confirmer.join().unwrap();

            owner.as_ref().confirm(
                TeardownBarriers::FOREIGN_DISABLED
                    | TeardownBarriers::CALLBACKS_JOINED
                    | TeardownBarriers::SAMPLES_RETURNED,
            );
            let first = owner.as_ref().try_destroy().is_ok();
            if first {
                assert_eq!(owner.as_ref().try_destroy(), Err(FAILED_PRECONDITION));
                assert_eq!(drops.load(Acquire), 1);
                1
            } else {
                assert_eq!(drops.load(Acquire), 0);
                assert_eq!(
                    owner
                        .as_ref()
                        .confirm_and_destroy(TeardownBarriers::DEVICE_COMPLETED),
                    Ok(())
                );
                assert_eq!(owner.as_ref().try_destroy(), Err(FAILED_PRECONDITION));
                assert_eq!(drops.load(Acquire), 1);
                0
            }
        },
    );
}

#[test]
fn concurrent_try_install_vs_revoke_and_destroy() {
    explore(
        "teardown_install_vs_revoke",
        &["refused", "destroyed", "quiesced"],
        || {
            let (owner, drops, installer) = spawn_install(55);
            let o = owner.as_ref();
            o.revoke();
            let quiet = o.is_quiescent();
            let early = o.confirm_and_destroy(TeardownBarriers::ALL);
            let outcome = match installer.join().unwrap() {
                Ok(()) => {
                    assert_eq!(o.enter().err(), Some(FAILED_PRECONDITION));
                    assert!(!quiet || early.is_ok(), "false quiescence during install");
                    if early.is_ok() {
                        assert!(o.is_destroyed());
                        assert!(!o.is_installed());
                        1
                    } else {
                        assert!(o.is_installed());
                        assert!(o.is_quiescent());
                        assert!(o.take_wake_debt());
                        assert_eq!(o.try_destroy(), Ok(()));
                        2
                    }
                }
                Err(refused) => {
                    assert_eq!(refused.error(), FAILED_PRECONDITION);
                    assert!(early.is_err());
                    assert!(!o.is_installed());
                    assert_eq!(drops.load(Acquire), 0);
                    drop(refused.into_inner());
                    0
                }
            };
            assert_eq!(o.try_destroy(), Err(FAILED_PRECONDITION));
            assert_eq!(drops.load(Acquire), 1);
            outcome
        },
    );
}

fn try_read(owner: &Owner, want: u32, yield_inside: bool) -> bool {
    match owner.as_ref().enter() {
        Ok(active) => {
            active.with(|h| {
                assert_eq!(h.value, want);
                if yield_inside {
                    thread::yield_now();
                    assert_eq!(h.value, want);
                }
            });
            true
        }
        Err(c) if c == FAILED_PRECONDITION || c == ABORTED => false,
        Err(bad) => panic!("unexpected enter refusal: {bad:?}"),
    }
}

#[test]
fn concurrent_try_install_vs_enter() {
    explore("install_enter", &["refused", "entered"], || {
        let (owner, drops, installer) = spawn_install(73);
        let entered = try_read(&owner, 73, false);
        assert!(installer.join().unwrap().is_ok());
        let o = owner.as_ref();
        o.revoke();
        assert_eq!(o.confirm_and_destroy(TeardownBarriers::ALL), Ok(()));
        assert_eq!(drops.load(Acquire), 1);
        usize::from(entered)
    });
}

#[test]
fn concurrent_enter_vs_revoke_and_destroy() {
    explore("enter_revoke", &["refused", "drained", "blocked"], || {
        let (owner, drops) = tracked_owner(88);
        let peer = owner.clone();
        let reader = thread::spawn(move || try_read(&peer, 88, true));
        let o = owner.as_ref();
        o.revoke();
        let early = o.confirm_and_destroy(TeardownBarriers::ALL);
        let entered = reader.join().unwrap();
        assert!(entered || early.is_ok());
        assert_eq!(early.or_else(|_| o.try_destroy()), Ok(()));
        assert_eq!(o.try_destroy(), Err(FAILED_PRECONDITION));
        assert_eq!(drops.load(Acquire), 1);
        usize::from(entered) + usize::from(early.is_err())
    });
}

#[test]
fn concurrent_dual_try_destroy_drops_exactly_once() {
    explore("teardown_dual_destroy", &["main_won", "peer_won"], || {
        let (owner, drops) = tracked_owner(99);
        let o = owner.as_ref();
        o.revoke();
        o.confirm(TeardownBarriers::ALL);
        let peer = owner.clone();
        let other = thread::spawn(move || peer.as_ref().try_destroy());
        let (a, b) = (o.try_destroy(), other.join().unwrap());
        assert_ne!(a.is_ok(), b.is_ok());
        assert!(o.is_destroyed());
        assert_eq!(drops.load(Acquire), 1);
        usize::from(b.is_ok())
    });
}
