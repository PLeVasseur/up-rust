// SPDX-License-Identifier: Apache-2.0
//! Shared integration-test fixtures, compile-time trait assertions, and wire codecs for
//! `up-binding-core`.
#![forbid(unsafe_code)]
#![allow(dead_code)]

use core::error::Error;
use up_binding_core::WriterTrust;
use up_core::wire::{WireCodec, WireEnvelope};
use up_core::{RouteDirection, RouteSetup, UCode, UStatusCode, UUri, WireFormatId};

const TOPIC_STR: &str = "//vehicle-1/10AB/1/1/8001";

#[allow(unused_macros)]
macro_rules! assert_impl {
    ($($ty:ty),+ $(,)? => $($bound:tt)+) => {
        const _: () = { const fn check<T: $($bound)+>() {} $(check::<$ty>();)+ };
    };
}

#[allow(unused_macros)]
macro_rules! assert_not_impl {
    ($($ty:ty),+ $(,)? => $bound:path) => {
        $(const _: () = {
            trait Ambiguous<Tag> { fn check() {} }
            struct Implemented;
            impl<T: ?Sized> Ambiguous<()> for T {}
            impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
            let _ = <$ty as Ambiguous<_>>::check;
        };)+
    };
}

#[allow(unused_imports)]
pub(crate) use {assert_impl, assert_not_impl};

pub(crate) fn topic() -> Result<UUri, Box<dyn Error>> {
    Ok(TOPIC_STR.parse()?)
}

pub(crate) fn trusted_setup(align: u32, max_payload_len: u32) -> Result<RouteSetup, UStatusCode> {
    let path = WriterTrust::TrustedSealed.admission_path()?;
    RouteSetup::new(path, RouteDirection::Bidirectional, align, max_payload_len)
}

/// Minimal `up_core::WireCodec` encoding a `u32` in big-endian bytes.
pub(crate) struct U32BeCodec;

impl WireCodec for U32BeCodec {
    type Message = u32;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x7002)
    }

    fn encode(&self, msg: &u32, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let dst = out.get_mut(..4).ok_or(UCode::ResourceExhausted)?;
        dst.copy_from_slice(&msg.to_be_bytes());
        Ok(4)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut u32) -> Result<(), UStatusCode> {
        let raw: [u8; 4] = bytes
            .try_into()
            .map_err(|_| UStatusCode::INVALID_ARGUMENT)?;
        *out = u32::from_be_bytes(raw);
        Ok(())
    }
}

/// Minimal `up_core::WireEnvelope` framing payloads with a 2-byte length header and 1-byte XOR tag.
pub(crate) struct XorTagEnvelope;

impl WireEnvelope for XorTagEnvelope {
    fn header_len(&self) -> usize {
        2
    }

    fn trailer_len(&self) -> usize {
        1
    }

    fn seal(
        &self,
        header: &mut [u8],
        payload: &[u8],
        trailer: &mut [u8],
    ) -> Result<(), UStatusCode> {
        let len = u16::try_from(payload.len()).map_err(|_| UCode::OutOfRange)?;
        let hdr = header.get_mut(..2).ok_or(UCode::InvalidArgument)?;
        hdr.copy_from_slice(&len.to_be_bytes());
        let tag = payload.iter().fold(0xA5u8, |acc, &b| acc ^ b);
        let trl = trailer.first_mut().ok_or(UCode::InvalidArgument)?;
        *trl = tag;
        Ok(())
    }

    fn verify<'a>(&self, frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        if frame.len() < 3 {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let len_bytes: [u8; 2] = frame
            .get(..2)
            .and_then(|s| s.try_into().ok())
            .ok_or(UStatusCode::INVALID_ARGUMENT)?;
        let expected_len = usize::from(u16::from_be_bytes(len_bytes));
        let payload_end = frame.len().saturating_sub(1);
        let payload = frame
            .get(2..payload_end)
            .ok_or(UStatusCode::INVALID_ARGUMENT)?;
        if payload.len() != expected_len {
            return Err(UStatusCode::DATA_LOSS);
        }
        let expected_tag = payload.iter().fold(0xA5u8, |acc, &b| acc ^ b);
        if frame.last().copied() != Some(expected_tag) {
            return Err(UStatusCode::DATA_LOSS);
        }
        Ok(payload)
    }
}
