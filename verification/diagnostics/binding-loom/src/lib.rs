// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Standalone diagnostic Loom 0.7.3 concurrency models for `up-binding-core`.
//!
//! Covers 14 exhaustive Loom schedules (`counter` × 3, `ring` × 3, `snapshot` × 2, `teardown` × 6).

#[cfg(test)]
mod counter;
#[cfg(test)]
mod ring;
#[cfg(test)]
mod snapshot;
#[cfg(test)]
mod teardown;

#[cfg(test)]
fn explore(name: &str, required: &[&str], run: impl Fn() -> usize + Send + Sync + 'static) {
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
    println!("LOOM_METRIC name={name} permutations={total}");
    for (label, count) in required.iter().zip(counts.iter()) {
        let n = count.load(Relaxed);
        println!("  {label}={n}");
        assert_ne!(n, 0, "{name} never exercised {label}");
    }
}
