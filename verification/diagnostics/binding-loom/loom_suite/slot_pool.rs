// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::SpscSlotPool`.

use crate::{EXHAUSTED, explore};
use loom::sync::Arc;
use loom::sync::atomic::Ordering::{Relaxed, SeqCst};
use loom::sync::atomic::{AtomicBool, AtomicU32};
use loom::thread;
use up_binding_core::platform::{Align64, SpscSlotPool};

fn tx_send<const SLOTS: usize, const SLOT_LEN: usize>(
    pool: &SpscSlotPool<SLOTS, SLOT_LEN, Align64>,
    data: &[u8],
) {
    pool.loom_with_tx(|tx| {
        let mut w = tx.try_claim().expect("slot available");
        w.with_mut_slice(|buf| assert!(buf.iter().all(|&b| b == 0)));
        assert_eq!(w.write_bytes(data), Ok(data.len()));
        assert_eq!(w.commit(data.len()), Ok(()));
    });
}

fn rx_take_copy<const SLOTS: usize, const SLOT_LEN: usize>(
    pool: &SpscSlotPool<SLOTS, SLOT_LEN, Align64>,
) -> Option<Vec<u8>> {
    pool.loom_with_rx(|rx| {
        rx.try_receive().map(|read| {
            let payload = read.with_bytes(|bytes| bytes.to_vec());
            read.release();
            payload
        })
    })
}

#[test]
fn slot_pool_exclusive_handover_and_consumer_wipe_across_wrap() {
    explore(
        "slot_pool_handover_wrap",
        &["third_claim_blocked", "third_claim_recycled_wiped"],
        || {
            let pool = Arc::new(SpscSlotPool::<2, 16, Align64>::new());
            pool.loom_with_tx(|tx| {
                let mut w0 = tx.try_claim().expect("slot 0 available");
                w0.with_mut_slice(|buf| assert_eq!(buf, &[0u8; 16]));
                assert_eq!(w0.write_bytes(b"FRAME-01"), Ok(8));
                assert_eq!(w0.commit_notify(8), Ok(true));

                let mut w1 = tx.try_claim().expect("slot 1 available");
                w1.with_mut_slice(|buf| assert_eq!(buf, &[0u8; 16]));
                assert_eq!(w1.write_bytes(b"FRAME-02"), Ok(8));
                assert_eq!(w1.commit_notify(8), Ok(false));
            });

            let access = Arc::new(AtomicU32::new(0));
            let tx_access = access.clone();
            let tx_pool = pool.clone();
            let producer = thread::spawn(move || {
                let _ = tx_access.load(Relaxed);
                tx_pool.loom_with_tx(|tx| match tx.try_claim() {
                    Ok(mut w) => {
                        w.with_mut_slice(|buf| {
                            tx_access.store(2, Relaxed);
                            assert_eq!(buf, &[0u8; 16], "slot not zeroed");
                        });
                        assert_eq!(w.write_bytes(b"FRAME-03"), Ok(8));
                        assert!(w.commit(8).is_ok());
                        true
                    }
                    Err(code) => {
                        assert_eq!(code, EXHAUSTED);
                        false
                    }
                })
            });

            let mut received = Vec::new();
            pool.loom_with_rx(|rx| {
                let first = rx.try_receive().expect("first frame ready");
                received.push(first.with_bytes(|bytes| {
                    access.store(1, Relaxed);
                    bytes.to_vec()
                }));
                first.release();
            });
            let _ = access.load(Relaxed);
            if let Some(frame) = rx_take_copy(&pool) {
                received.push(frame);
            }
            let recycled = producer.join().unwrap();
            assert_eq!(access.load(Relaxed) == 2, recycled);
            if !recycled {
                tx_send(&pool, b"FRAME-03");
            }
            received.extend(std::iter::from_fn(|| rx_take_copy(&pool)));
            assert_eq!(
                received,
                vec![
                    b"FRAME-01".to_vec(),
                    b"FRAME-02".to_vec(),
                    b"FRAME-03".to_vec()
                ]
            );
            usize::from(recycled)
        },
    );
}

#[test]
fn slot_pool_abort_stash_preserves_spsc_exclusivity() {
    explore(
        "slot_pool_abort_stash",
        &["rx_empty_before_commit", "rx_saw_committed"],
        || {
            let pool = Arc::new(SpscSlotPool::<2, 16, Align64>::new());
            let rx_pool = pool.clone();
            let consumer = thread::spawn(move || rx_take_copy(&rx_pool));

            pool.loom_with_tx(|tx| {
                let mut aborted = tx.try_claim().expect("slot 0 available");
                let aborted_idx = aborted.slot_index();
                assert_eq!(aborted.write_bytes(b"SECRET99"), Ok(8));
                aborted.abort();

                let mut reclaimed = tx.try_claim().expect("stashed slot reclaimed");
                assert_eq!(reclaimed.slot_index(), aborted_idx);
                reclaimed
                    .with_mut_slice(|buf| assert_eq!(buf, &[0u8; 16], "aborted slot not zeroed"));
                assert_eq!(reclaimed.write_bytes(b"PUBLIC77"), Ok(8));
                assert!(reclaimed.commit(8).is_ok());
            });

            let first = consumer.join().unwrap();
            if let Some(frame) = first {
                assert_eq!(frame, b"PUBLIC77");
                assert_eq!(rx_take_copy(&pool), None);
                1
            } else {
                assert_eq!(rx_take_copy(&pool), Some(b"PUBLIC77".to_vec()));
                0
            }
        },
    );
}

type WakePool = SpscSlotPool<2, 1>;
const WAKE_OUTCOMES: &[&str] = &["recheck", "wake_hint_true", "wake_hint_false"];

/// Drain one signaled item while the peer publishes another. The channel holds a pending
/// doorbell across the gap between the recheck and sleep.
fn check_wake(
    pool: WakePool,
    publish: fn(&WakePool) -> bool,
    take: fn(&WakePool) -> Option<usize>,
) -> usize {
    let pool = Arc::new(pool);
    let latch = Arc::new(AtomicBool::new(true));
    let peer = pool.clone();
    let signal = latch.clone();
    let (ring, doorbell) = loom::sync::mpsc::channel();
    let sender = thread::spawn(move || {
        let was_empty = publish(&peer);
        signal.swap(true, SeqCst);
        ring.send(()).unwrap();
        was_empty
    });

    assert_eq!(take(&pool), Some(0));
    assert!(latch.swap(false, SeqCst));
    let recheck = take(&pool);
    let value = recheck.or_else(|| {
        doorbell.recv().unwrap();
        assert!(latch.swap(false, SeqCst));
        take(&pool)
    });
    assert_eq!(value, Some(1));
    match (recheck, sender.join().unwrap()) {
        (Some(_), _) => 0,
        (None, true) => 1,
        (None, false) => 2,
    }
}

#[test]
fn ready_ring_wakes_receiver_after_commit() {
    explore("slot_pool_ready_wake", WAKE_OUTCOMES, || {
        let pool = WakePool::new();
        tx_send(&pool, &[]);
        check_wake(
            pool,
            |p| p.loom_with_tx(|tx| tx.try_claim().unwrap().commit_notify(1).unwrap()),
            |p| p.loom_with_rx(|rx| rx.try_receive().map(|r| r.len())),
        )
    });
}

#[test]
fn free_ring_wakes_producer_after_release() {
    explore("slot_pool_free_wake", WAKE_OUTCOMES, || {
        let pool = WakePool::new();
        tx_send(&pool, &[0]);
        tx_send(&pool, &[1]);
        assert_eq!(rx_take_copy(&pool), Some(vec![0]));
        check_wake(
            pool,
            |p| p.loom_with_rx(|rx| rx.try_receive().unwrap().release_notify()),
            |p| {
                p.loom_with_tx(|tx| {
                    let w = tx.try_claim().ok()?;
                    let index = w.slot_index();
                    w.commit(0).unwrap();
                    Some(index as usize)
                })
            },
        )
    });
}
