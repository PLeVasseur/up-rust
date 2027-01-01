// SPDX-License-Identifier: Apache-2.0
//! `#![forbid(unsafe_code)]` end-to-end tests for the cross-crate walking skeleton.
#![forbid(unsafe_code)]

use std::error::Error;

use up_rust_diag_walking_skeleton::{run_walking_skeleton, verify_raii_drop_wakes_parked_receiver};

#[test]
fn walking_skeleton_end_to_end_zero_copy_pubsub_rpc_and_zeroize() -> Result<(), Box<dyn Error>> {
    let report = run_walking_skeleton()?;
    assert_eq!(report.tx_base_addr, report.rx_base_addr);
    assert!(report.slot_wiped_on_drop);
    assert_eq!(report.publish_deliveries, 1);
    assert!(report.rpc_round_trip_ok);
    assert!(report.raii_drop_closed_listener);
    assert!(report.secrets_zeroized);
    assert!(report.early_error_zeroized);
    Ok(())
}

#[test]
fn walking_skeleton_raii_guard_drop_wakes_parked_receiver() -> Result<(), Box<dyn Error>> {
    verify_raii_drop_wakes_parked_receiver()
}
