// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Exhaustive Loom 0.7.3 test suite linked directly against real `up-binding-core` (`--cfg loom`).

mod counter;
mod ring;
mod slot_pool;
mod snapshot;
mod static_once;
mod teardown;

use up_core::{RefusalCode, UCode};

pub(crate) const ABORTED: RefusalCode = RefusalCode::from_code(UCode::Aborted).unwrap();
pub(crate) const EXHAUSTED: RefusalCode = RefusalCode::from_code(UCode::ResourceExhausted).unwrap();
pub(crate) const FAILED_PRECONDITION: RefusalCode =
    RefusalCode::from_code(UCode::FailedPrecondition).unwrap();

pub(crate) fn explore(
    name: &str,
    required: &[&str],
    run: impl Fn() -> usize + Send + Sync + 'static,
) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    let mut model = loom::model::Builder::new();
    model.max_duration = None;
    model.max_permutations = None;
    model.preemption_bound = None;
    model.checkpoint_file = None;
    model.max_branches = 1_000;
    let counts: Arc<[_]> = required.iter().map(|_| AtomicUsize::new(0)).collect();
    let observed = Arc::clone(&counts);
    model.check(move || {
        let outcome = run();
        observed[outcome].fetch_add(1, Relaxed);
    });
    let total: usize = counts.iter().map(|n| n.load(Relaxed)).sum();
    println!("\nLOOM_METRIC name={name} permutations={total}");
    for (label, count) in required.iter().zip(counts.iter()) {
        let n = count.load(Relaxed);
        println!("  {label}={n}");
        assert_ne!(n, 0, "{name} never exercised {label}");
    }
}
