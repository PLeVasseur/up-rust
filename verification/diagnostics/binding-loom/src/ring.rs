// SPDX-License-Identifier: Apache-2.0
//! Mirrors SpscRing::split with 2 baseline models + NEW Missing Race #4 (`n2_wrap_full_drain_refill`).
use crate::explore;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering::*};
use loom::thread;

struct Ring<const N: usize> {
    head: AtomicU32,
    tail: AtomicU32,
    cells: [AtomicU32; N],
}

impl<const N: usize> Ring<N> {
    fn empty_at_wrap() -> Self {
        assert!(N.is_power_of_two() && N < 1 << 31);
        Self {
            head: AtomicU32::new(u32::MAX),
            tail: AtomicU32::new(u32::MAX),
            cells: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    fn push(&self, key: u32) -> Result<(), u32> {
        let tail = self.tail.load(Relaxed);
        let head = self.head.load(Acquire);
        if tail.wrapping_sub(head) as usize >= N {
            return Err(key);
        }
        self.cells[tail as usize & (N - 1)].store(key, Relaxed);
        self.tail.store(tail.wrapping_add(1), Release);
        Ok(())
    }

    fn pop(&self) -> Option<u32> {
        let head = self.head.load(Relaxed);
        if head == self.tail.load(Acquire) {
            return None;
        }
        let key = self.cells[head as usize & (N - 1)].load(Relaxed);
        self.head.store(head.wrapping_add(1), Release);
        Some(key)
    }
}

#[test]
fn visibility_and_fifo_across_wrap() {
    explore("ring_wrap", &["empty", "one", "both"], || {
        let ring = Arc::new(Ring::<2>::empty_at_wrap());
        let rx = ring.clone();
        let reader = thread::spawn(move || [rx.pop(), rx.pop()]);
        assert_eq!(ring.push(11), Ok(()));
        assert_eq!(ring.push(22), Ok(()));
        let mut received: Vec<_> = reader.join().unwrap().into_iter().flatten().collect();
        let concurrent = received.len();
        assert_eq!(ring.tail.load(Relaxed), 1);
        let remaining = 1u32.wrapping_sub(ring.head.load(Relaxed)) as usize;
        assert_eq!(remaining, 2 - concurrent);
        for _ in 0..remaining {
            received.push(ring.pop().unwrap());
        }
        assert_eq!(received, [11, 22]);
        assert_eq!(ring.pop(), None);
        assert_eq!(ring.head.load(Relaxed), 1);
        concurrent
    });
}

#[test]
fn full_cell_cannot_be_reused_before_consumer_release() {
    explore("ring_reuse", &["full", "reused"], || {
        let ring = Arc::new(Ring::<1>::empty_at_wrap());
        assert_eq!(ring.push(33), Ok(()));
        let tx = ring.clone();
        let writer = thread::spawn(move || tx.push(44));
        assert_eq!(ring.pop(), Some(33));
        let result = writer.join().unwrap();
        if result.is_ok() {
            assert_eq!(ring.pop(), Some(44));
        } else {
            assert_eq!(result, Err(44));
        }
        assert_eq!(ring.pop(), None);
        usize::from(result.is_ok())
    });
}

/// `SpscRing<2>` full -> drain -> refill straddling `u32::MAX -> 0 -> 1 -> 2`.
#[test]
fn n2_wrap_full_drain_refill() {
    explore(
        "new_ring_n2_wrap_full_drain_refill",
        &["third_push_blocked_full", "third_push_reused_after_wrap"],
        || {
            let ring = Arc::new(Ring::<2>::empty_at_wrap());
            // Fill both slots across u32::MAX -> 0 -> 1 before racing consumer drain + producer refill!
            assert_eq!(ring.push(10), Ok(()));
            assert_eq!(ring.push(20), Ok(()));
            assert_eq!(ring.tail.load(Relaxed), 1);

            let tx = ring.clone();
            // Spawn producer attempting 3rd push (index 1 & 1 == 1 -> tail == 2) while main consumer drains.
            let producer = thread::spawn(move || tx.push(30));

            let p1 = ring.pop();
            let p2 = ring.pop();
            let third = producer.join().unwrap();

            let mut received: Vec<u32> = [p1, p2].into_iter().flatten().collect();
            if third.is_err() {
                assert_eq!(third, Err(30));
                assert_eq!(ring.push(30), Ok(()));
            }
            while let Some(v) = ring.pop() {
                received.push(v);
            }
            assert_eq!(received, [10, 20, 30]);
            assert_eq!(ring.pop(), None);
            assert_eq!(ring.head.load(Relaxed), 2);
            assert_eq!(ring.tail.load(Relaxed), 2);
            usize::from(third.is_ok())
        },
    );
}
