// SPDX-License-Identifier: Apache-2.0
use up_rust::{FilledLoan, ListenerGuard, ReadLoan, WriteLoan};

fn assert_clone<T: Clone>() {}

fn custody_invariants(loan: WriteLoan<'_>) {
    let _ = loan.commit();
    assert_clone::<ListenerGuard>();
    assert_clone::<WriteLoan<'_>>();
    assert_clone::<FilledLoan<'_>>();
    assert_clone::<ReadLoan<'_>>();
}

fn main() {
    let _ = custody_invariants;
}
