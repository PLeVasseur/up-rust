// SPDX-License-Identifier: Apache-2.0
use up_binding_core::platform::SpscSlotPool;

fn main() {
    let pool = SpscSlotPool::<2, 64>::new();
    let (mut tx, mut rx) = pool.try_split().unwrap();
    let mut slot = tx.try_claim().unwrap();
    let _ = slot.write_bytes(b"hi");
    let _ = slot.commit(2);
    if let Some(read) = rx.try_receive() {
        read.release();
        let _ = read.as_bytes();
    }
}
