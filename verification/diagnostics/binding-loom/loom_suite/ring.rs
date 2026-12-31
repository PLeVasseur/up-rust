// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::SpscRing`.

use crate::{EXHAUSTED, explore};
use loom::sync::Arc;
use loom::thread;
use up_binding_core::platform::SpscRing;

fn empty_at_wrap<const N: usize>() -> Arc<SpscRing<N>> {
    let ring = SpscRing::<N>::new();
    ring.seed_cursor_for_wrap_check(u32::MAX);
    Arc::new(ring)
}

#[test]
fn visibility_and_fifo_across_wrap() {
    explore("ring_wrap", &["empty", "one", "both"], || {
        let ring = empty_at_wrap::<2>();
        let rx = ring.clone();
        let reader = thread::spawn(move || [rx.loom_try_pop(), rx.loom_try_pop()]);
        assert!(ring.loom_try_push(11).is_ok());
        assert!(ring.loom_try_push(22).is_ok());
        let mut received: Vec<_> = reader.join().unwrap().into_iter().flatten().collect();
        let concurrent = received.len();
        let (head, tail) = ring.loom_cursors();
        assert_eq!(tail, 1);
        let remaining = 1u32.wrapping_sub(head) as usize;
        assert_eq!(remaining, 2 - concurrent);
        for _ in 0..remaining {
            received.push(ring.loom_try_pop().unwrap());
        }
        assert_eq!(received, [11, 22]);
        assert_eq!(ring.loom_try_pop(), None);
        assert_eq!(ring.loom_cursors(), (1, 1));
        concurrent
    });
}

#[test]
fn full_cell_cannot_be_reused_before_consumer_release() {
    explore("ring_reuse", &["full", "reused"], || {
        let ring = empty_at_wrap::<1>();
        assert!(ring.loom_try_push(33).is_ok());
        let tx = ring.clone();
        let writer = thread::spawn(move || tx.loom_try_push(44));
        assert_eq!(ring.loom_try_pop(), Some(33));
        let result = writer.join().unwrap();
        let ok = result.is_ok();
        if let Err(refused) = result {
            assert_eq!(refused.error(), EXHAUSTED);
            assert_eq!(refused.into_inner(), 44);
        } else {
            assert_eq!(ring.loom_try_pop(), Some(44));
        }
        assert_eq!(ring.loom_try_pop(), None);
        usize::from(ok)
    });
}

#[test]
fn n2_wrap_full_drain_refill() {
    explore(
        "new_ring_n2_wrap_full_drain_refill",
        &["third_push_blocked_full", "third_push_reused_after_wrap"],
        || {
            let ring = empty_at_wrap::<2>();
            assert!(ring.loom_try_push(10).is_ok());
            assert!(ring.loom_try_push(20).is_ok());
            assert_eq!(ring.loom_cursors().1, 1);

            let tx = ring.clone();
            let producer = thread::spawn(move || tx.loom_try_push(30));

            let p1 = ring.loom_try_pop();
            let p2 = ring.loom_try_pop();
            let third = producer.join().unwrap();
            let ok = third.is_ok();

            let mut received: Vec<u32> = [p1, p2].into_iter().flatten().collect();
            if let Err(refused) = third {
                assert_eq!(refused.error(), EXHAUSTED);
                assert_eq!(refused.into_inner(), 30);
                assert!(ring.loom_try_push(30).is_ok());
            }
            while let Some(v) = ring.loom_try_pop() {
                received.push(v);
            }
            assert_eq!(received, [10, 20, 30]);
            assert_eq!(ring.loom_try_pop(), None);
            assert_eq!(ring.loom_cursors(), (2, 2));
            usize::from(ok)
        },
    );
}
