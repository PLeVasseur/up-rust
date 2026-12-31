// SPDX-License-Identifier: Apache-2.0
//! Tests for `ResultCustodyExt::abandon_err()`, zero-turbofish
//! `profiles::<p>::McuEndpoint<T>`, and `UStatus::Debug` redaction parity.

use up_core::lease::{RxLease, TxReservation};
use up_core::prelude::*;
use up_core::profiles::{compact, ecu, large_token, narrow, standard, traced};

fn make_tx() -> TxReservation {
    TxReservation::issue(TransportOrigin(1), 0, 0, 8)
}

fn make_rx() -> RxLease {
    RxLease::issue(TransportOrigin(1), 0, 0)
}

#[test]
fn abandon_err_covers_all_live_custody_carriers_and_preserves_ok() {
    let ok_val: Result<u32, CommitRefused> = Ok(42);
    assert_eq!(ok_val.abandon_err(), Ok(42));

    let commit_err: Result<(), CommitRefused> =
        Err(CommitRefused::not_exposed(UStatusCode::UNAVAILABLE));
    assert_eq!(commit_err.abandon_err(), Err(UStatusCode::UNAVAILABLE));

    let commit_ok_closed: Result<(), CommitRefused> =
        Err(CommitRefused::not_exposed(UStatusCode::OK));
    assert_eq!(commit_ok_closed.abandon_err(), Err(UStatusCode::INTERNAL));

    let handoff_err: Result<(), HandoffRefused> = Err(HandoffRefused::not_exposed(
        UStatusCode::ABORTED,
        Some(make_tx()),
    ));
    assert_eq!(handoff_err.abandon_err(), Err(UStatusCode::ABORTED));

    let return_err: Result<(), ReturnRefused> =
        Err(ReturnRefused::rejected(TransportOrigin(2), make_rx()));
    assert_eq!(
        return_err.abandon_err(),
        Err(UStatusCode::FAILED_PRECONDITION)
    );

    let delivery_err: Result<RxCopy, DeliveryError> = Err(DeliveryError::Retained(
        UStatusCode::RESOURCE_EXHAUSTED,
        make_rx(),
    ));
    assert_eq!(
        delivery_err.abandon_err(),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );

    let publish_err: Result<(), PublishFailure> =
        Err(PublishFailure::Reserve(UStatusCode::DATA_LOSS));
    assert_eq!(publish_err.abandon_err(), Err(UStatusCode::DATA_LOSS));

    let recv_err: Result<ReceiveOutcome, ReceiveFailure> = receive_failure_fixture();
    assert_eq!(recv_err.abandon_err(), Err(UStatusCode::INTERNAL));

    let msg_err: Result<(), MessagingError> =
        Err(MessagingError::Frame(UStatusCode::INVALID_ARGUMENT));
    assert_eq!(msg_err.abandon_err(), Err(UStatusCode::INVALID_ARGUMENT));

    let rpc_err: Result<(), RpcServeError> = Err(RpcServeError::Send(MessagingError::Frame(
        UStatusCode::DEADLINE_EXCEEDED,
    )));
    assert_eq!(rpc_err.abandon_err(), Err(UStatusCode::DEADLINE_EXCEEDED));
}

fn receive_failure_fixture() -> Result<ReceiveOutcome, ReceiveFailure> {
    struct FailReturnTransport;
    impl UZeroCopyTransportCore<0, 0> for FailReturnTransport {
        fn admission(&self, _: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
            Ok(AdmissionPath::DirectTrustedSealed)
        }
        fn prepare_loan_route(
            &mut self,
            _: &compact::FrameMeta,
            _: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            Err(UStatusCode::UNIMPLEMENTED)
        }
        fn reserve_loan(
            &mut self,
            _: RouteHandle,
            _: &compact::FrameMeta,
        ) -> Result<TxReservation, UStatusCode> {
            Err(UStatusCode::UNIMPLEMENTED)
        }
        fn slot_mut(&mut self, _: &TxReservation) -> Result<&mut [u8], UStatusCode> {
            Err(UStatusCode::UNIMPLEMENTED)
        }
        fn commit_loan(&mut self, _: TxReservation, _: Option<u32>) -> Result<(), CommitRefused> {
            Err(CommitRefused::not_exposed(UStatusCode::UNIMPLEMENTED))
        }
        fn abort_loan(&mut self, _: TxReservation) -> Result<(), CommitRefused> {
            Err(CommitRefused::not_exposed(UStatusCode::UNIMPLEMENTED))
        }
        fn loan_drain_mark(&self) -> DrainMark {
            DrainMark(0)
        }
        fn try_receive_loan(
            &mut self,
            _: RouteHandle,
            _: DrainMark,
        ) -> Result<RxPoll, UStatusCode> {
            Ok(RxPoll::Frame(make_rx()))
        }
        fn lease_meta(&self, _: &RxLease) -> Result<&compact::FrameMeta, UStatusCode> {
            Err(UStatusCode::UNAVAILABLE)
        }
        fn view(&self, _: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
            Ok(None)
        }
        fn return_loan(&mut self, _: RxLease) -> Result<(), ReturnRefused> {
            Err(ReturnRefused::consumed(UStatusCode::INTERNAL))
        }
        fn close_route(&mut self, _: RouteHandle) -> Result<(), UStatusCode> {
            Ok(())
        }
        fn service(&mut self, _: u32) -> Result<ServiceReport, UStatusCode> {
            Ok(ServiceReport {
                completed: 0,
                faulted: 0,
                more_work: false,
            })
        }
    }

    struct NoopReader;
    impl LoanReader for NoopReader {
        fn read(&mut self, _: &FrameMetaRef<'_>, _: Option<&[u8]>) -> Result<(), UStatusCode> {
            Ok(())
        }
    }

    let mut port = FailReturnTransport;
    let mut reader = NoopReader;
    let route = RouteHandle::new(TransportOrigin(1), 0, 0);
    receive_with(&mut port, route, DrainMark(0), &mut reader)
}

#[test]
fn transform_failure_abandon_err_works() {
    let mut rx_port = compact::Loopback::<1, 16>::new(TransportOrigin(1));
    let mut tx_port = compact::Loopback::<1, 16>::new(TransportOrigin(2));
    struct NoopTransform;
    impl LoanTransform for NoopTransform {
        fn apply(
            &mut self,
            _: &FrameMetaRef<'_>,
            _: Option<&[u8]>,
            _: &mut [u8],
        ) -> Result<u32, UStatusCode> {
            Ok(0)
        }
    }
    let mut op = NoopTransform;
    let res = bridge_with(
        &mut rx_port,
        make_rx(),
        &mut tx_port,
        make_tx(),
        true,
        &mut op,
    );
    assert_eq!(res.abandon_err(), Err(UStatusCode::FAILED_PRECONDITION));
}

#[test]
fn all_six_profile_mcu_endpoint_aliases_compile_without_turbofish() {
    let c: compact::McuEndpoint<compact::Loopback<1, 16>> = compact::McuEndpoint {
        transport: compact::Loopback::new(TransportOrigin(1)),
        issuer: UuidIssuer::EMPTY,
    };
    let t: traced::McuEndpoint<traced::Loopback<1, 16>> = traced::McuEndpoint {
        transport: traced::Loopback::new(TransportOrigin(1)),
        issuer: UuidIssuer::EMPTY,
    };
    let n: narrow::McuEndpoint<narrow::Loopback<1, 16>> = narrow::McuEndpoint {
        transport: narrow::Loopback::new(TransportOrigin(1)),
        issuer: UuidIssuer::EMPTY,
    };
    let e: ecu::McuEndpoint<ecu::Loopback<1, 16>> = ecu::McuEndpoint {
        transport: ecu::Loopback::new(TransportOrigin(1)),
        issuer: UuidIssuer::EMPTY,
    };
    let s: standard::McuEndpoint<standard::Loopback<1, 16>> = standard::McuEndpoint {
        transport: standard::Loopback::new(TransportOrigin(1)),
        issuer: UuidIssuer::EMPTY,
    };
    let l: large_token::McuEndpoint<large_token::Loopback<1, 16>> = large_token::McuEndpoint {
        transport: large_token::Loopback::new(TransportOrigin(1)),
        issuer: UuidIssuer::EMPTY,
    };
    assert_eq!(
        (
            c.transport().free_slots(),
            t.transport().free_slots(),
            n.transport().free_slots(),
            e.transport().free_slots(),
            s.transport().free_slots(),
            l.transport().free_slots(),
        ),
        (1, 1, 1, 1, 1, 1)
    );
}
