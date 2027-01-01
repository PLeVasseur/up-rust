// SPDX-License-Identifier: Apache-2.0
use up_core::frame::TransportOrigin;
use up_core::lease::LeaseTable;
use up_core::RouteHandle;

fn reuse_tx_after_commit() {
    let origin = TransportOrigin(1);
    let route = RouteHandle::new(origin, 1, 0);
    let mut table = LeaseTable::<2>::new(origin);
    let tx = table.reserve(route, 16).unwrap();
    let _ = table.commit(tx, 8);
    let _ = table.commit(tx, 4);
}

fn reuse_rx_after_release() {
    let origin = TransportOrigin(1);
    let route = RouteHandle::new(origin, 1, 0);
    let mut table = LeaseTable::<2>::new(origin);
    let tx = table.reserve(route, 16).unwrap();
    let _ = table.commit(tx, 8);
    let mark = table.drain_mark();
    if let Some(rx) = table.take_ready(route, mark) {
        let _ = table.release(rx);
        let _ = table.ready_len(&rx);
    }
}

fn main() {
    reuse_tx_after_commit();
    reuse_rx_after_release();
}
