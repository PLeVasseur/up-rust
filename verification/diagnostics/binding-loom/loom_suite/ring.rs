// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::SpscRing`.

use crate::{EXHAUSTED, explore};
use loom::thread;
use up_binding_core::platform::{SpscRing, StaticOnce};

#[test]
fn visibility_and_fifo_across_wrap() {
    explore("ring_wrap", &["empty", "one", "both"], || {
        loom::lazy_static! {
            static ref RING: StaticOnce<SpscRing<2>> = StaticOnce::new(SpscRing::new());
        }
        let (mut tx, mut rx) = RING.try_take().unwrap().split();
        assert!(tx.is_empty());
        assert!(rx.is_empty());
        let reader = thread::spawn(move || ([rx.try_pop(), rx.try_pop()], rx));
        assert!(tx.try_push(11).is_ok());
        assert!(tx.try_push(22).is_ok());
        let (popped, mut rx) = reader.join().unwrap();

        let mut received: Vec<_> = popped.into_iter().flatten().collect();
        let concurrent = received.len();
        let remaining = 2 - concurrent;
        assert_eq!(tx.len(), remaining);
        assert_eq!(rx.len(), remaining);
        for _ in 0..remaining {
            received.push(rx.try_pop().unwrap());
        }
        assert_eq!(received, [11, 22]);
        assert_eq!(rx.try_pop(), None);
        assert!(tx.is_empty());
        assert!(rx.is_empty());
        concurrent
    });
}

#[test]
fn full_cell_cannot_be_reused_before_consumer_release() {
    explore("ring_reuse", &["full", "reused"], || {
        loom::lazy_static! {
            static ref RING: StaticOnce<SpscRing<1>> = StaticOnce::new(SpscRing::new());
        }
        let (mut tx, mut rx) = RING.try_take().unwrap().split();
        assert!(tx.try_push(33).is_ok());
        let writer = thread::spawn(move || tx.try_push(44));
        assert_eq!(rx.try_pop(), Some(33));
        let result = writer.join().unwrap();
        let ok = result.is_ok();
        if let Err(refused) = result {
            assert_eq!(refused.error(), EXHAUSTED);
            assert_eq!(refused.into_inner(), 44);
        } else {
            assert_eq!(rx.try_pop(), Some(44));
        }
        assert_eq!(rx.try_pop(), None);
        usize::from(ok)
    });
}

#[test]
fn n2_wrap_full_drain_refill() {
    explore(
        "new_ring_n2_wrap_full_drain_refill",
        &["third_push_blocked_full", "third_push_reused_after_wrap"],
        || {
            loom::lazy_static! {
                static ref RING: StaticOnce<SpscRing<2>> = StaticOnce::new(SpscRing::new());
            }
            let (mut tx, mut rx) = RING.try_take().unwrap().split();
            assert!(tx.try_push(10).is_ok());
            assert!(tx.try_push(20).is_ok());
            assert!(tx.is_full());
            assert_eq!(tx.len(), 2);

            let producer = thread::spawn(move || (tx.try_push(30), tx));

            let p1 = rx.try_pop();
            let p2 = rx.try_pop();
            let (third, mut tx) = producer.join().unwrap();
            let ok = third.is_ok();

            let mut received: Vec<u32> = [p1, p2].into_iter().flatten().collect();
            if let Err(refused) = third {
                assert_eq!(refused.error(), EXHAUSTED);
                assert_eq!(refused.into_inner(), 30);
                assert!(tx.try_push(30).is_ok());
            }
            while let Some(v) = rx.try_pop() {
                received.push(v);
            }
            assert_eq!(received, [10, 20, 30]);
            assert_eq!(rx.try_pop(), None);
            assert!(tx.is_empty());
            assert!(rx.is_empty());
            usize::from(ok)
        },
    );
}
