// SPDX-License-Identifier: Apache-2.0
//! Verifies `up_rust::rt::block_on` under the opt-in `test-util` feature.

use std::future::poll_fn;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Poll, Waker};
use std::thread;

use up_rust::rt;

#[test]
fn block_on_drives_ready_and_self_waking_futures() {
    assert_eq!(rt::block_on(async { 42usize }), 42);
    let mut left = 3usize;
    let out = rt::block_on(poll_fn(|cx| {
        if let Some(next) = left.checked_sub(1) {
            left = next;
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready("done")
        }
    }));
    assert_eq!(out, "done");
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "verifies rt::block_on wakes when signaled from another OS thread"
)]
fn block_on_wakes_from_another_thread() {
    let ready = Arc::new(AtomicBool::new(false));
    let slot: Arc<std::sync::Mutex<Option<Waker>>> = Arc::default();
    let ready_bg = Arc::clone(&ready);
    let slot_bg = Arc::clone(&slot);
    let handle = thread::spawn(move || {
        loop {
            let maybe = slot_bg.lock().expect("test mutex not poisoned").take();
            if let Some(waker) = maybe {
                ready_bg.store(true, Ordering::SeqCst);
                waker.wake();
                break;
            }
            thread::yield_now();
        }
    });
    let outcome = rt::block_on(poll_fn(|cx| {
        if ready.load(Ordering::SeqCst) {
            Poll::Ready(7u32)
        } else {
            *slot.lock().expect("test mutex not poisoned") = Some(cx.waker().clone());
            if ready.load(Ordering::SeqCst) {
                Poll::Ready(7u32)
            } else {
                Poll::Pending
            }
        }
    }));
    assert_eq!(outcome, 7);
    assert!(handle.join().is_ok());
}
