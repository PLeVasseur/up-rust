// SPDX-License-Identifier: Apache-2.0
//! A minimal one-future executor for tests and examples, behind the feature `test-util`.
//!
//! It runs one future on the calling thread and parks that thread while the future is pending. This is
//! not a production runtime: called from inside another executor, it blocks a worker, and a single
//! thread that waits for itself never wakes up. Applications use their own executor.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs `future` to completion on the current thread.
///
/// ```
/// assert_eq!(up_rust::rt::block_on(async { 6 * 7 }), 42);
/// ```
#[expect(
    clippy::disallowed_methods,
    reason = "test-util single-future executor explicitly parks the calling thread"
)]
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}
