// SPDX-License-Identifier: Apache-2.0
//! `#![forbid(unsafe_code)]` end-to-end tests for the cross-crate walking skeleton.
#![forbid(unsafe_code)]

use std::error::Error;

use up_rust_diag_walking_skeleton::{
    run_multi_payload_workload, run_walking_skeleton, verify_raii_drop_wakes_parked_receiver,
};

#[test]
fn walking_skeleton_end_to_end_zero_copy_pubsub_rpc_and_zeroize() -> Result<(), Box<dyn Error>> {
    let report = run_walking_skeleton()?;
    assert_eq!(report.tx_base_addr, report.rx_base_addr);
    assert!(report.slot_wiped_on_drop);
    assert_eq!(report.publish_deliveries, 1);
    assert!(report.rpc_round_trip_ok);
    assert!(report.utransport_trait_round_trip_ok);
    assert!(report.raii_drop_closed_listener);
    assert!(report.secrets_zeroized);
    assert!(report.early_error_zeroized);
    Ok(())
}

#[test]
fn walking_skeleton_realistic_multi_payload_tiers() -> Result<(), Box<dyn Error>> {
    for payload_len in [64, 256, 512, 1_024] {
        let report = run_multi_payload_workload(payload_len)?;
        assert_eq!(report.payload_len, payload_len);
        assert_eq!(report.verified_publishes, 4);
        assert!(report.zero_copy_and_wiped);
        assert!(report.rpc_verified);
        assert!(report.utransport_verified);
    }
    Ok(())
}

#[test]
fn walking_skeleton_raii_guard_drop_wakes_parked_receiver() -> Result<(), Box<dyn Error>> {
    verify_raii_drop_wakes_parked_receiver()
}
