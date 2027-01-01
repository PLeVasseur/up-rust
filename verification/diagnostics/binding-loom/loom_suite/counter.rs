// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::PortableCounter64`.

use crate::{ABORTED, EXHAUSTED, explore};
use loom::sync::Arc;
use loom::thread;
use up_binding_core::platform::PortableCounter64;

#[test]
fn carry_or_contention_never_a_torn_pair_and_reader_never_blocks_issuer() {
    explore(
        "counter_lockfree_load_carry",
        &["before", "after", "reader_saw_active_writer"],
        || {
            let start = u64::from(u32::MAX);
            let c = Arc::new(PortableCounter64::new(start));
            let reader = c.clone();
            let reading = thread::spawn(move || reader.try_load());
            let issued = c.try_issue_nonzero();
            let snapshot = reading.join().unwrap();
            assert_eq!(issued, Ok(start));
            assert_eq!(c.try_load(), Ok(start + 1));
            match snapshot {
                Ok(r) if r == start => 0,
                Ok(r) if r == start + 1 => 1,
                Err(code) if code == ABORTED => 2,
                bad => panic!("torn read or unexpected history {bad:?}"),
            }
        },
    );
}

#[test]
fn concurrent_readers_never_contend_or_abort() {
    explore(
        "counter_lockfree_concurrent_readers",
        &["both_succeeded"],
        || {
            let start = 0x1234_5678_9ABC_DEF0;
            let c = Arc::new(PortableCounter64::new(start));
            let peer = c.clone();
            let other = thread::spawn(move || peer.try_load());
            let a = c.try_load();
            let b = other.join().unwrap();
            assert_eq!(a, Ok(start));
            assert_eq!(b, Ok(start));
            0
        },
    );
}

#[test]
fn concurrent_issuers_cannot_reissue_max() {
    explore("counter_saturation", &["busy", "sticky"], || {
        let c = Arc::new(PortableCounter64::new(u64::MAX));
        let peer = c.clone();
        let other = thread::spawn(move || peer.try_issue_nonzero());
        let a = c.try_issue_nonzero();
        let b = other.join().unwrap();
        assert_eq!(c.try_issue_nonzero(), Err(EXHAUSTED));
        assert_eq!(c.try_load(), Ok(u64::MAX));
        match (a, b) {
            (Ok(u64::MAX), Err(e)) | (Err(e), Ok(u64::MAX)) if e == ABORTED => 0,
            (Ok(u64::MAX), Err(e)) | (Err(e), Ok(u64::MAX)) if e == EXHAUSTED => 1,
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
            let c = Arc::new(PortableCounter64::new(start));
            let other = c.clone();
            let task = thread::spawn(move || other.try_issue_nonzero());
            let a = c.try_issue_nonzero();
            let b = task.join().unwrap();
            let count = u64::from(a.is_ok()) + u64::from(b.is_ok());
            assert_eq!(c.try_load(), Ok(start + count));
            match (a, b) {
                (Err(e), Ok(v)) if e == ABORTED && v == start => 0,
                (Ok(v), Err(e)) if e == ABORTED && v == start => 1,
                (Ok(v), Ok(w)) if v.min(w) == start && v.max(w) == start + 1 => 2,
                bad => panic!("invalid carry history {bad:?}"),
            }
        },
    );
}

#[test]
fn gate_wrap_across_carry_never_tears() {
    explore(
        "counter_gate_aba",
        &["before", "mid", "after", "aborted"],
        || {
            let start = u64::from(u32::MAX);
            let c = Arc::new(PortableCounter64::new(start));
            let reader = c.clone();
            let task = thread::spawn(move || reader.try_load());
            assert_eq!(c.try_issue_nonzero(), Ok(start));
            assert_eq!(c.try_issue_nonzero(), Ok(start + 1));
            let snapshot = task.join().unwrap();
            assert_eq!(c.try_load(), Ok(start + 2));
            match snapshot {
                Ok(v) if v == start => 0,
                Ok(v) if v == start + 1 => 1,
                Ok(v) if v == start + 2 => 2,
                Err(code) if code == ABORTED => 3,
                bad => panic!("torn read across gate wrap: {bad:?}"),
            }
        },
    );
}
