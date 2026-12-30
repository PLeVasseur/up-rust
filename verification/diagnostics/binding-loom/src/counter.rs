// SPDX-License-Identifier: Apache-2.0
//! PortableCounter64::access uses a single CAS, even for a read (baseline 3 models).
use crate::explore;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering::*};
use loom::thread;

#[derive(Debug, PartialEq)]
enum Refusal {
    Aborted,
    Exhausted,
}
use Refusal::*;

struct Counter {
    gate: AtomicU32,
    low: AtomicU32,
    high: AtomicU32,
}

impl Counter {
    fn new(next: u64) -> Self {
        Self {
            gate: AtomicU32::new(0),
            low: AtomicU32::new(next as u32),
            high: AtomicU32::new((next >> 32) as u32),
        }
    }

    fn access(&self, issue: bool) -> Result<u64, Refusal> {
        match self.gate.compare_exchange(0, 1, Acquire, Relaxed) {
            Ok(_) => (),
            Err(2) if !issue => return Ok(u64::MAX),
            Err(2) => return Err(Exhausted),
            Err(1) => return Err(Aborted),
            Err(_) => unreachable!(),
        }
        let value = u64::from(self.high.load(Relaxed)) << 32 | u64::from(self.low.load(Relaxed));
        if !issue {
            self.gate.store(0, Release);
            return Ok(value);
        }
        let next = value.max(1);
        if let Some(successor) = next.checked_add(1) {
            self.low.store(successor as u32, Relaxed);
            self.high.store((successor >> 32) as u32, Relaxed);
            self.gate.store(0, Release);
        } else {
            self.gate.store(2, Release);
        }
        Ok(next)
    }
}

#[test]
fn carry_or_contention_never_a_torn_pair() {
    explore(
        "counter_carry",
        &["before", "after", "reader busy", "issuer busy"],
        || {
            let start = u64::from(u32::MAX);
            let c = Arc::new(Counter::new(start));
            let peer = c.clone();
            let issuing = thread::spawn(move || peer.access(true));
            let snapshot = c.access(false);
            let issued = issuing.join().unwrap();
            assert_eq!(c.access(false), Ok(start + u64::from(issued.is_ok())));
            match (issued, snapshot) {
                (Ok(v), Ok(r)) if v == start && r == start => 0,
                (Ok(v), Ok(r)) if v == start && r == start + 1 => 1,
                (Ok(v), Err(Aborted)) if v == start => 2,
                (Err(Aborted), Ok(r)) if r == start => 3,
                bad => panic!("invalid history {bad:?}"),
            }
        },
    );
}

#[test]
fn concurrent_issuers_cannot_reissue_max() {
    explore("counter_saturation", &["busy", "sticky"], || {
        let c = Arc::new(Counter::new(u64::MAX));
        let peer = c.clone();
        let other = thread::spawn(move || peer.access(true));
        let a = c.access(true);
        let b = other.join().unwrap();
        assert_eq!(c.access(true), Err(Exhausted));
        assert_eq!(c.access(false), Ok(u64::MAX));
        match (a, b) {
            (Ok(u64::MAX), Err(Aborted)) | (Err(Aborted), Ok(u64::MAX)) => 0,
            (Ok(u64::MAX), Err(Exhausted)) | (Err(Exhausted), Ok(u64::MAX)) => 1,
            bad => panic!("invalid last issue {bad:?}"),
        }
    });
}

#[test]
fn racing_issuers_straddle_the_low_word_boundary() {
    explore(
        "counter_issuers",
        &["first busy", "second busy", "both issued"],
        || {
            let start = u64::from(u32::MAX);
            let c = Arc::new(Counter::new(start));
            let other = c.clone();
            let task = thread::spawn(move || other.access(true));
            let a = c.access(true);
            let b = task.join().unwrap();
            let count = u64::from(a.is_ok()) + u64::from(b.is_ok());
            assert_eq!(c.access(false), Ok(start + count));
            match (a, b) {
                (Err(Aborted), Ok(v)) if v == start => 0,
                (Ok(v), Err(Aborted)) if v == start => 1,
                (Ok(v), Ok(w)) if v.min(w) == start && v.max(w) == start + 1 => 2,
                bad => panic!("invalid carry history {bad:?}"),
            }
        },
    );
}
