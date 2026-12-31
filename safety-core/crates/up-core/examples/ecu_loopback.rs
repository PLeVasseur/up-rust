// SPDX-License-Identifier: Apache-2.0
//! Zero-copy ECU telemetry publish/receive using `SlotCursor`, in-place
//! `FrameMeta` initialization, 0-const `LoanReader`, and explicit custody settlement.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

use up_core::platform::{read_u16, read_u32, Endian};
use up_core::prelude::*;
use up_core::profiles::compact as profile;
use up_core::transport::SettledCommitError;

/// Compact 6-byte wheel-speed telemetry sample written directly into a loan slot.
struct WheelSpeed {
    rpm: u32,
    temp_c_x10: u16,
}

impl LoanWriter for WheelSpeed {
    fn write(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        let mut cursor = SlotCursor::new();
        cursor.put_u32(Endian::Little, slot, self.rpm)?;
        cursor.put_u16(Endian::Little, slot, self.temp_c_x10)?;
        cursor.finish()
    }
}

struct WheelSpeedSink {
    last: Option<(u32, u16)>,
}

impl LoanReader for WheelSpeedSink {
    fn read(
        &mut self,
        _metadata: &FrameMetaRef<'_>,
        bytes: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        let Some(raw) = bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let (Some(rpm), Some(temp)) = (
            read_u32(Endian::Little, raw, 0),
            read_u16(Endian::Little, raw, 4),
        ) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        self.last = Some((rpm, temp));
        Ok(())
    }
}

fn run_ecu_loop() -> Result<(u32, u16), UStatusCode> {
    let topic = UUri::local(0x10AB, 1, 1, 0x8001)?;
    let mut ids = UuidIssuer::EMPTY;
    let msg_id = ids.issue_next(
        EpochMs::from_millis(1_700_000_000_000),
        Entropy62::from_u64_masked(0x1234),
    )?;

    let header = PublishHeader::new(msg_id, TopicAddress::local(&topic)?)?
        .with_ttl(TtlMs::MS_500)
        .with_encoding(EncodingId(1))
        .into_attributes_ref();

    // In-place FrameMeta init avoids by-value stack temporaries on larger profiles.
    let mut meta = profile::FrameMeta::empty_raw();
    meta.copy_from_raw_ref(&header, Some(6), WireFormatId(1))?;

    let mut bus = profile::Loopback::<2, 64>::new(TransportOrigin(1));
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        64,
    )?;
    let route = bus.prepare_loan_route(&meta, setup)?;

    let mut sample = WheelSpeed {
        rpm: 2_450,
        temp_c_x10: 685,
    };
    if let Err(failure) = publish_with(&mut bus, route, &meta, &mut sample) {
        // Move-only PublishFailure: settle explicitly (or recover retained reservation).
        return Err(failure
            .into_settled()
            .map_or_else(|held| held.status(), SettledCommitError::status));
    }

    let mut sink = WheelSpeedSink { last: None };
    let mark = bus.loan_drain_mark();
    match receive_with(&mut bus, route, mark, &mut sink) {
        Ok(ReceiveOutcome::Frame) => sink.last.ok_or(UStatusCode::INTERNAL),
        Ok(_) => Err(UStatusCode::UNAVAILABLE),
        Err(failure) => Err(failure.return_refused().status()),
    }
}

#[cfg(not(target_os = "none"))]
fn main() -> Result<(), UStatusCode> {
    if run_ecu_loop()? != (2_450, 685) {
        return Err(UStatusCode::INTERNAL);
    }
    Ok(())
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    let _ = core::hint::black_box(run_ecu_loop());
    loop {
        core::hint::black_box(0u8);
    }
}
