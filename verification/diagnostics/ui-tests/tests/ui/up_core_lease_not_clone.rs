// SPDX-License-Identifier: Apache-2.0
use up_core::lease::{LeaseTable, RxLease, TxReservation};

fn assert_clone<T: Clone>() {}

fn main() {
    assert_clone::<TxReservation>();
    assert_clone::<RxLease>();
    assert_clone::<LeaseTable<2>>();
}
