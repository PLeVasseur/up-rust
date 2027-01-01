// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::SpscSlotPool`.

use crate::{EXHAUSTED, FAILED_PRECONDITION, explore};
use loom::sync::Arc;
use loom::sync::atomic::Ordering::{Relaxed, SeqCst};
use loom::sync::atomic::{AtomicBool, AtomicU32};
use loom::thread;
use up_binding_core::platform::{Align64, SlotRx, SlotTx, SpscSlotPool, StaticOnce};

fn tx_send<const SLOTS: usize, const SLOT_LEN: usize>(
    tx: &mut SlotTx<'_, SLOTS, SLOT_LEN, Align64>,
    data: &[u8],
) {
    let mut w = tx.try_claim().expect("slot available");
    assert!(w.as_mut_slice().iter().all(|&b| b == 0));
    assert_eq!(w.write_bytes(data), Ok(data.len()));
    assert_eq!(w.commit(data.len()), Ok(()));
}

fn rx_take_copy<const SLOTS: usize, const SLOT_LEN: usize>(
    rx: &mut SlotRx<'_, SLOTS, SLOT_LEN, Align64>,
) -> Option<Vec<u8>> {
    rx.try_receive().map(|read| {
        let payload = read.as_bytes().to_vec();
        read.release();
        payload
    })
}

#[test]
fn slot_pool_exclusive_handover_and_consumer_wipe_across_wrap() {
    explore(
        "slot_pool_handover_wrap",
        &["third_claim_blocked", "third_claim_recycled_wiped"],
        || {
            loom::lazy_static! {
                static ref POOL: StaticOnce<SpscSlotPool<2, 16, Align64>> =
                    StaticOnce::new(SpscSlotPool::new());
            }
            let (mut tx, mut rx) = POOL.try_take().expect("unclaimed pool").split();

            let mut w0 = tx.try_claim().expect("slot 0 available");
            assert_eq!(w0.as_mut_slice(), &[0u8; 16]);
            assert_eq!(w0.write_bytes(b"FRAME-01"), Ok(8));
            assert_eq!(w0.commit_notify(8), Ok(true));

            let mut w1 = tx.try_claim().expect("slot 1 available");
            assert_eq!(w1.as_mut_slice(), &[0u8; 16]);
            assert_eq!(w1.write_bytes(b"FRAME-02"), Ok(8));
            assert_eq!(w1.commit_notify(8), Ok(false));

            let access = Arc::new(AtomicU32::new(0));
            let tx_access = access.clone();
            let producer = thread::spawn(move || {
                let _ = tx_access.load(Relaxed);
                let recycled = match tx.try_claim() {
                    Ok(mut w) => {
                        assert_eq!(w.as_mut_slice(), &[0u8; 16], "slot not zeroed");
                        let (written, ()) = w
                            .write_with(|sw| {
                                tx_access.store(2, Relaxed);
                                sw.put_slice(b"FRAME-03")
                            })
                            .expect("slot write fits");
                        assert_eq!(written, 8);
                        assert!(w.commit(written).is_ok());
                        true
                    }
                    Err(code) => {
                        assert_eq!(code, EXHAUSTED);
                        false
                    }
                };
                (recycled, tx)
            });

            let mut received = Vec::new();
            let first = rx.try_receive().expect("first frame ready");
            let snap = first.as_bytes().to_vec();
            access.store(1, Relaxed);
            assert_eq!(&*first, snap.as_slice());
            received.push(snap);
            first.release();

            let _ = access.load(Relaxed);
            if let Some(frame) = rx_take_copy(&mut rx) {
                received.push(frame);
            }
            let (recycled, mut tx) = producer.join().unwrap();
            assert_eq!(access.load(Relaxed) == 2, recycled);
            if !recycled {
                tx_send(&mut tx, b"FRAME-03");
            }
            received.extend(std::iter::from_fn(|| rx_take_copy(&mut rx)));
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
            loom::lazy_static! {
                static ref POOL: StaticOnce<SpscSlotPool<2, 16, Align64>> =
                    StaticOnce::new(SpscSlotPool::new());
            }
            let (mut tx, mut rx) = POOL.try_take().expect("unclaimed pool").split();
            let consumer = thread::spawn(move || (rx_take_copy(&mut rx), rx));

            let mut aborted = tx.try_claim().expect("slot 0 available");
            let aborted_idx = aborted.slot_index();
            assert_eq!(aborted.write_bytes(b"SECRET99"), Ok(8));
            aborted.abort();

            let mut reclaimed = tx.try_claim().expect("stashed slot reclaimed");
            assert_eq!(reclaimed.slot_index(), aborted_idx);
            assert_eq!(
                reclaimed.as_mut_slice(),
                &[0u8; 16],
                "aborted slot not zeroed"
            );
            assert_eq!(reclaimed.write_and_commit(b"PUBLIC77"), Ok(()));

            let (first, mut rx) = consumer.join().unwrap();
            if let Some(frame) = first {
                assert_eq!(frame, b"PUBLIC77");
                assert_eq!(rx_take_copy(&mut rx), None);
                1
            } else {
                assert_eq!(rx_take_copy(&mut rx), Some(b"PUBLIC77".to_vec()));
                0
            }
        },
    );
}

type WakePool = SpscSlotPool<2, 1>;
const WAKE_OUTCOMES: &[&str] = &["recheck", "wake_hint_true", "wake_hint_false"];

/// Drain one signaled item while the peer publishes another. The channel holds a pending
/// doorbell across the gap between the recheck and sleep.
fn check_wake<P: Send + 'static, C>(
    mut peer: P,
    mut local: C,
    publish: fn(&mut P) -> bool,
    take: fn(&mut C) -> Option<usize>,
) -> usize {
    let latch = Arc::new(AtomicBool::new(true));
    let signal = latch.clone();
    let (ring, doorbell) = loom::sync::mpsc::channel();
    let sender = thread::spawn(move || {
        let was_empty = publish(&mut peer);
        signal.swap(true, SeqCst);
        ring.send(()).unwrap();
        was_empty
    });

    assert_eq!(take(&mut local), Some(0));
    assert!(latch.swap(false, SeqCst));
    let recheck = take(&mut local);
    let value = recheck.or_else(|| {
        doorbell.recv().unwrap();
        assert!(latch.swap(false, SeqCst));
        take(&mut local)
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
        loom::lazy_static! {
            static ref POOL: StaticOnce<WakePool> = StaticOnce::new(WakePool::new());
        }
        let (mut tx, rx) = POOL.try_take().unwrap().split();
        tx_send(&mut tx, &[]);
        check_wake(
            tx,
            rx,
            |tx| tx.try_claim().unwrap().commit_notify(1).unwrap(),
            |rx| rx.try_receive().map(|r| r.len()),
        )
    });
}

#[test]
fn free_ring_wakes_producer_after_release() {
    explore("slot_pool_free_wake", WAKE_OUTCOMES, || {
        loom::lazy_static! {
            static ref POOL: StaticOnce<WakePool> = StaticOnce::new(WakePool::new());
        }
        let (mut tx, mut rx) = POOL.try_take().unwrap().split();
        tx_send(&mut tx, &[0]);
        tx_send(&mut tx, &[1]);
        assert_eq!(rx_take_copy(&mut rx), Some(vec![0]));
        check_wake(
            rx,
            tx,
            |rx| rx.try_receive().unwrap().release_notify(),
            |tx| {
                let w = tx.try_claim().ok()?;
                let index = w.slot_index();
                w.commit(0).unwrap();
                Some(index as usize)
            },
        )
    });
}

#[test]
fn try_split_shared_pool_excludes_overlap_and_synchronizes_reclaim() {
    explore(
        "slot_pool_try_split_reclaim",
        &[
            "refused_until_peer_drops",
            "reclaimed_immediately_after_peer_drop",
        ],
        || {
            loom::lazy_static! {
                static ref POOL: SpscSlotPool<2, 16, Align64> = SpscSlotPool::new();
            }
            let pool: &'static SpscSlotPool<2, 16, Align64> = &*POOL;
            let (mut tx, mut rx) = pool.try_split().expect("initial shared split");
            assert_eq!(pool.try_split().unwrap_err(), FAILED_PRECONDITION);

            tx_send(&mut tx, b"FIRST");
            let producer = thread::spawn(move || {
                tx_send(&mut tx, b"SECOND");
                drop(tx);
            });

            assert_eq!(rx_take_copy(&mut rx), Some(b"FIRST".to_vec()));
            drop(rx);

            let immediate = pool.try_split();
            let outcome = match immediate {
                Ok((mut tx2, mut rx2)) => {
                    assert_eq!(pool.try_split().unwrap_err(), FAILED_PRECONDITION);
                    assert_eq!(rx_take_copy(&mut rx2), Some(b"SECOND".to_vec()));
                    tx_send(&mut tx2, b"THIRD");
                    assert_eq!(rx_take_copy(&mut rx2), Some(b"THIRD".to_vec()));
                    drop((tx2, rx2));
                    producer.join().unwrap();
                    1
                }
                Err(code) => {
                    assert_eq!(code, FAILED_PRECONDITION);
                    producer.join().unwrap();
                    let (mut tx2, mut rx2) = pool.try_split().expect("reclaim after join");
                    assert_eq!(rx_take_copy(&mut rx2), Some(b"SECOND".to_vec()));
                    tx_send(&mut tx2, b"THIRD");
                    assert_eq!(rx_take_copy(&mut rx2), Some(b"THIRD".to_vec()));
                    drop((tx2, rx2));
                    0
                }
            };

            let (tx3, rx3) = pool.try_split().expect("reclaim after full cycle");
            drop((tx3, rx3));
            outcome
        },
    );
}
