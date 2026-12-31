// SPDX-License-Identifier: Apache-2.0
//! Wire Author SPI: implementing both an in-place serialized codec
//! (`USerializedWireCore` + `USerializedWireOwned`) and a checked native SHM
//! layout (`UpNativeLayout` + `UNativeWire` + `NativeAbiDescriptor`).

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

use up_core::platform::{
    read_u32, write_u32, Endian, NativeAbiDescriptor, PowerOfTwoAlign, TargetProfile,
};
use up_core::prelude::*;
use up_core::profiles::compact as profile;
use up_core::wire::{
    decode_into_checked, encode_checked, inspect_checked, layout_admits, write_checked,
    UNativeWire, USerializedWireCore, USerializedWireOwned, UpNativeLayout,
};

// --- Part A: In-Place Serialized Codec (0 heap, 0 large stack return) ---

struct TinyHeaderCodec;

impl USerializedWireCore for TinyHeaderCodec {
    type Message = profile::Attributes;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x7001)
    }

    fn encode(&self, msg: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(id) = msg.id() else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Some(dst) = out.get_mut(..16) else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        dst.copy_from_slice(&id.to_be_bytes());
        Ok(16)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
        let Some(raw_id) = bytes.get(..16) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Ok(arr) = <[u8; 16]>::try_from(raw_id) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let id = UUID::from_be_bytes(arr);
        if !id.is_uprotocol() {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let mut view = UAttributesRef::empty();
        view.id = Some(id);
        out.copy_from_raw_ref(&view)?;
        Ok(())
    }
}

impl USerializedWireOwned for TinyHeaderCodec {
    fn decode(&self, bytes: &[u8]) -> Result<Self::Message, UStatusCode> {
        let mut out = profile::Attributes::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

// --- Part B: Checked Native SHM Layout (0 unsafe, explicit endian/ABI) ---

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct BrakeCommand {
    pressure_kpa: u32,
    seq: u32,
}

struct BrakeNativeCodec;

impl UpNativeLayout for BrakeNativeCodec {
    const LAYOUT_ID: u32 = 0xB001;
    const SIZE: usize = 8;
    const ALIGN: usize = 4;
    const LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
    const GENERATION: u32 = 1;
    const INITIALIZED: usize = 8;
}

impl UNativeWire for BrakeNativeCodec {
    type Native = BrakeCommand;

    fn layout_id(&self) -> u32 {
        Self::LAYOUT_ID
    }

    fn inspect(&self, bytes: &[u8]) -> Result<BrakeCommand, UStatusCode> {
        let order = Endian::from_little_endian(Self::LITTLE_ENDIAN);
        let (Some(pressure_kpa), Some(seq)) =
            (read_u32(order, bytes, 0), read_u32(order, bytes, 4))
        else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        Ok(BrakeCommand { pressure_kpa, seq })
    }

    fn write_into(&self, value: &BrakeCommand, out: &mut [u8]) -> Result<usize, UStatusCode> {
        if out.len() < Self::SIZE {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        }
        let order = Endian::from_little_endian(Self::LITTLE_ENDIAN);
        if !write_u32(order, out, 0, value.pressure_kpa) || !write_u32(order, out, 4, value.seq) {
            return Err(UStatusCode::INTERNAL);
        }
        Ok(Self::SIZE)
    }
}

fn run_codec_demo() -> Result<BrakeCommand, UStatusCode> {
    // Part A: Checked encode + in-place decode into caller-owned storage.
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let mut src_view = UAttributesRef::empty();
    src_view.id = Some(id);
    let mut header = profile::Attributes::empty_raw();
    header.copy_from_raw_ref(&src_view)?;

    let mut wire_buf = [0u8; 16];
    if encode_checked(&TinyHeaderCodec, &header, &mut wire_buf)? != 16 {
        return Err(UStatusCode::INTERNAL);
    }
    let mut decoded = profile::Attributes::empty_raw();
    decode_into_checked(
        &TinyHeaderCodec,
        TinyHeaderCodec.wire_format(),
        &wire_buf,
        &mut decoded,
    )?;
    if decoded.id() != Some(id) {
        return Err(UStatusCode::INTERNAL);
    }
    if TinyHeaderCodec.decode(&wire_buf)?.id() != Some(id) {
        return Err(UStatusCode::INTERNAL);
    }

    // Part B: Pure ABI admission check + checked native write/inspect.
    if !layout_admits::<BrakeNativeCodec>(64, 8) {
        return Err(UStatusCode::FAILED_PRECONDITION);
    }
    let Some(desc) =
        NativeAbiDescriptor::from_layout::<BrakeNativeCodec>(TargetProfile::HOST, None)
    else {
        return Err(UStatusCode::FAILED_PRECONDITION);
    };
    let Some(align8) = PowerOfTwoAlign::new(8) else {
        return Err(UStatusCode::INTERNAL);
    };
    if !desc.admits_on(TargetProfile::HOST, 64, align8, align8) {
        return Err(UStatusCode::FAILED_PRECONDITION);
    }

    let cmd = BrakeCommand {
        pressure_kpa: 8_500,
        seq: 42,
    };
    let mut slot = [0u8; 8];
    if write_checked(&BrakeNativeCodec, &cmd, &mut slot)? != 8 {
        return Err(UStatusCode::INTERNAL);
    }
    let observed = inspect_checked(&BrakeNativeCodec, BrakeNativeCodec::LAYOUT_ID, &slot)?;
    if observed != cmd {
        return Err(UStatusCode::INTERNAL);
    }
    Ok(observed)
}

#[cfg(not(target_os = "none"))]
fn main() -> Result<(), UStatusCode> {
    let _ = run_codec_demo()?;
    Ok(())
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    let _ = core::hint::black_box(run_codec_demo());
    loop {
        core::hint::black_box(0u8);
    }
}
