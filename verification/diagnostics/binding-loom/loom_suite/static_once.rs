// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::StaticOnce`.

use crate::{FAILED_PRECONDITION, explore};
use core::mem::MaybeUninit;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering::*};
use loom::thread;
use up_binding_core::platform::StaticOnce;

#[test]
fn static_once_concurrent_try_take_exclusivity() {
    explore(
        "static_once_try_take_race",
        &["main_won", "spawned_won"],
        || {
            loom::lazy_static! {
                static ref ONCE: StaticOnce<u32> = StaticOnce::new(0x1122_3344u32);
            }
            let once: &'static StaticOnce<u32> = &*ONCE;
            let task = thread::spawn(move || {
                once.try_take().map(|slot| {
                    assert_eq!(*slot, 0x1122_3344);
                    *slot = 2;
                    *slot
                })
            });
            let main_res = once.try_take().map(|slot| {
                assert_eq!(*slot, 0x1122_3344);
                *slot = 1;
                *slot
            });
            let peer_res = task.join().unwrap();
            assert_eq!(once.try_take(), Err(FAILED_PRECONDITION));
            match (main_res, peer_res) {
                (Ok(1), Err(e)) if e == FAILED_PRECONDITION => 0,
                (Err(e), Ok(2)) if e == FAILED_PRECONDITION => 1,
                bad => panic!("unexpected StaticOnce::try_take race outcome: {bad:?}"),
            }
        },
    );
}

#[test]
fn static_once_concurrent_init_with_runs_initializer_once() {
    explore(
        "static_once_init_with_race",
        &["main_initialized", "spawned_initialized"],
        || {
            loom::lazy_static! {
                static ref ONCE: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
            }
            let once: &'static StaticOnce<MaybeUninit<u32>> = &*ONCE;
            let calls = Arc::new(AtomicU32::new(0));
            let peer_calls = calls.clone();
            let task = thread::spawn(move || {
                once.try_init_with(|| {
                    peer_calls.fetch_add(1, AcqRel);
                    20
                })
                .map(|val| *val)
            });
            let main_res = once
                .try_init_with(|| {
                    calls.fetch_add(1, AcqRel);
                    10
                })
                .map(|val| *val);
            let peer_res = task.join().unwrap();
            assert_eq!(calls.load(Acquire), 1);
            assert_eq!(once.try_init_with(|| 99), Err(FAILED_PRECONDITION));
            match (main_res, peer_res) {
                (Ok(10), Err(e)) if e == FAILED_PRECONDITION => 0,
                (Err(e), Ok(20)) if e == FAILED_PRECONDITION => 1,
                bad => panic!("unexpected StaticOnce::try_init_with race outcome: {bad:?}"),
            }
        },
    );
}

#[test]
fn static_once_panic_poison_prevents_peer_observing_uninit() {
    explore(
        "static_once_panic_poison_race",
        &[
            "peer_won_main_refused",
            "main_panicked_peer_refused_kept_value",
        ],
        || {
            loom::lazy_static! {
                static ref ONCE: StaticOnce<MaybeUninit<u32>> = StaticOnce::uninit();
            }
            let once: &'static StaticOnce<MaybeUninit<u32>> = &*ONCE;
            let task = thread::spawn(move || once.try_init(99).map(|v| *v));
            let main_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                once.try_init_with(|| -> u32 { std::panic::resume_unwind(Box::new(())) })
                    .map(|v| *v)
            }));
            let peer_res = task.join().unwrap();
            let post = once.try_init(77).unwrap_err();
            assert_eq!(post.error(), FAILED_PRECONDITION);
            assert_eq!(post.into_inner(), 77);
            match (main_res, peer_res) {
                (Ok(Err(e)), Ok(99)) if e == FAILED_PRECONDITION => 0,
                (Err(_), Err(refused)) if refused.error() == FAILED_PRECONDITION => {
                    assert_eq!(refused.into_inner(), 99);
                    1
                }
                bad => panic!("unexpected StaticOnce panic-poison outcome: {bad:?}"),
            }
        },
    );
}
