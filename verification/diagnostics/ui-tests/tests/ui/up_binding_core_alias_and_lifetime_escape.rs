// SPDX-License-Identifier: Apache-2.0
use up_binding_core::platform::SpscSlotPool;

fn slice_escapes_release() {
    let pool = SpscSlotPool::<2, 64>::new();
    let (mut tx, mut rx) = pool.try_split().unwrap();
    let mut slot = tx.try_claim().unwrap();
    let _ = slot.write_bytes(b"hi");
    let _ = slot.commit(2);
    if let Some(read) = rx.try_receive() {
        let view: &[u8] = read.as_bytes();
        read.release();
        let _ = view.len();
    }
}

fn alias_two_slot_writes() {
    let pool = SpscSlotPool::<2, 64>::new();
    let (mut tx, _rx) = pool.try_split().unwrap();
    let w1 = tx.try_claim().unwrap();
    let w2 = tx.try_claim().unwrap();
    let _ = (w1.slot_index(), w2.slot_index());
}

fn endpoint_outlives_pool() {
    let escaped_tx = {
        let pool = SpscSlotPool::<2, 64>::new();
        let (tx, _rx) = pool.try_split().unwrap();
        tx
    };
    let _ = escaped_tx.capacity();
}

fn main() {
    slice_escapes_release();
    alias_two_slot_writes();
    endpoint_outlives_pool();
}
