// SPDX-License-Identifier: Apache-2.0
//! Compile-time role-checked RPC Request/Response over a `#![no_std]` loopback
//! using `McuEndpoint`, `RpcClient`/`RpcServer`, `60 B` `Copy` `RxHeader`,
//! validated `TtlMs`, and typed `(EpochMs, Entropy62)` issuance.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

use up_core::prelude::*;
use up_core::profiles::compact as profile;
use up_core::{local_method, local_reply, local_uuri};

const CLIENT_URI: UUri = local_uuri!(0x200, 1, 1, 0);
const METHOD_URI: UUri = local_uuri!(0x300, 1, 1, 7);
const CLIENT_ADDR: ReplyAddress<'static> = local_reply!(&CLIENT_URI);
const METHOD_ADDR: MethodAddress<'static> = local_method!(&METHOD_URI);

fn run_rpc() -> Result<(UUID, u8), UStatusCode> {
    let mut ecu: profile::McuEndpoint<profile::Loopback<2, 16>> = profile::McuEndpoint {
        transport: profile::Loopback::new(TransportOrigin(2)),
        issuer: UuidIssuer::EMPTY,
    };
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        16,
    )?;

    let server = ecu.open_rpc_server(
        METHOD_ADDR,
        CLIENT_ADDR,
        EncodingId(1),
        WireFormatId(1),
        setup,
    )?;
    let client = RpcClient::from_routes(
        (server.req_route(), server.resp_route()),
        CLIENT_ADDR,
        METHOD_ADDR,
        EncodingId(1),
        WireFormatId(1),
    )
    .with_ttl(TtlMs::MS_500)
    .with_priority(RpcPriority::CS5);

    // Send RPC request with typed `(EpochMs, Entropy62)`.
    let req_stamp = (
        EpochMs::from_millis(1_700_000_000_000),
        Entropy62::from_u64_masked(7),
    );
    let req_id = ecu.call_bytes(client, req_stamp, &[0x7Au8]).abandon_err()?;

    // Server polls request into a stack buffer + `60 B` `Copy` `RxHeader`, releasing the loan
    // before replying on the same `&mut ecu`.
    let mut rx_buf = [0u8; 4];
    let mark = ecu.drain_mark();
    let RxBytesOutcome::Frame(req_hdr) =
        ecu.poll_request(server, mark, &mut rx_buf).abandon_err()?
    else {
        return Err(UStatusCode::UNAVAILABLE);
    };

    let now = EpochMs::from_millis(1_700_000_000_100);
    let reply_stamp = (now, Entropy62::from_u64_masked(0x99));
    if req_hdr.is_expired_at(now) {
        ecu.reply_status(server, req_hdr, reply_stamp, UStatusCode::DEADLINE_EXCEEDED)
            .abandon_err()?;
        return Err(UStatusCode::DEADLINE_EXCEEDED);
    }
    let echoed = rx_buf.first().copied().unwrap_or(0);
    ecu.reply_ok(server, req_hdr, reply_stamp, &[echoed])
        .abandon_err()?;

    // Client polls correlated response.
    let mut resp_buf = [0u8; 4];
    let resp_mark = ecu.drain_mark();
    let RxBytesOutcome::Frame(resp_hdr) = ecu
        .poll_response(client, resp_mark, &mut resp_buf)
        .abandon_err()?
    else {
        return Err(UStatusCode::UNAVAILABLE);
    };
    let Some(correlated) = resp_hdr.request_id() else {
        return Err(UStatusCode::INTERNAL);
    };
    if correlated != req_id || resp_hdr.commstatus() != Some(UStatusCode::OK) {
        return Err(UStatusCode::INTERNAL);
    }
    Ok((correlated, resp_buf.first().copied().unwrap_or(0)))
}

#[cfg(not(target_os = "none"))]
fn main() -> Result<(), UStatusCode> {
    let (correlated, echoed) = run_rpc()?;
    if !correlated.is_uprotocol() || echoed != 0x7A {
        return Err(UStatusCode::INTERNAL);
    }
    Ok(())
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    let _ = core::hint::black_box(run_rpc());
    loop {
        core::hint::black_box(0u8);
    }
}
