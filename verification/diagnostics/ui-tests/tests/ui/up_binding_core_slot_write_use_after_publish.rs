// SPDX-License-Identifier: Apache-2.0
use up_binding_core::platform::SpscSlotPool;
use up_core::route_setup;

fn reuse_slot_write_after_commit() {
    let pool = SpscSlotPool::<2, 64>::new();
    let (mut tx, _rx) = pool.try_split().unwrap();
    let mut slot = tx.try_claim().unwrap();
    let _ = slot.write_bytes(b"hi");
    let _ = slot.commit(2);
    let _ = slot.write_bytes(b"again");
}

fn reuse_tx_envelope_after_commit() {
    let pool = SpscSlotPool::<2, 64>::new();
    let (mut tx, _rx) = pool.try_split().unwrap();
    let setup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 64);
    let mut env = tx.try_claim().unwrap().envelope(&setup, 0, Some(2)).unwrap();
    let _ = env.fill_payload_writer(|w| w.put_slice(b"hi"));
    let _ = env.commit_no_prefix();
    let _ = env.commit_no_prefix();
}

fn main() {
    reuse_slot_write_after_commit();
    reuse_tx_envelope_after_commit();
}
