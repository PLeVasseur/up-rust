// SPDX-License-Identifier: Apache-2.0
//! Shared integration-test fixtures, compile-time trait assertions, and wire codecs for `up-core`.
#![forbid(unsafe_code)]
#![allow(dead_code)]

use core::error::Error;
use core::fmt::{Debug, Display};
use core::hash::{Hash, Hasher};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use up_core::frame::{AdmissionPath, RouteDirection, RouteSetup, WireFormatId};
use up_core::transport::{CommitRefused, Exposure};
use up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_core::{
    EncodingId, FrameMeta, TopicAddress, UAttributes, UAttributesRef, UCode, UMessageType,
    UStatusCode, UUri, UUID,
};

pub(crate) type Outcome = Result<(), Box<dyn Error>>;

pub(crate) const V7_ID: UUID = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
pub(crate) const V7_REPLY_ID: UUID = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0002);
pub(crate) const V4_ID: UUID = UUID::from_words(0x0190_0000_0000_4abc, 0x8000_0000_0000_0001);
pub(crate) const TRACE_00: &[u8] = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
pub(crate) const DEFAULT_TOPIC: &str = "//vehicle-1/10AB/1/1/8001";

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
    ($ty:ty => $($bound:path),+ $(,)?) => {
        $(assert_not_impl!($ty => $bound);)+
    };
}

#[allow(unused_macros)]
macro_rules! assert_small_copy {
    ($($ty:ty),+ $(,)? => $max_bytes:expr) => {
        const _: () = {
            const fn check<T: Copy>() { assert!(core::mem::size_of::<T>() <= $max_bytes); }
            $(check::<$ty>();)+
        };
    };
}

#[allow(unused_imports)]
pub(crate) use {assert_impl, assert_not_impl, assert_small_copy};

pub(crate) fn ok<T, E: Display>(result: Result<T, E>) -> Result<T, Box<dyn Error>> {
    result.map_err(|error| error.to_string().into())
}

pub(crate) fn refused<T>(code: UCode) -> Result<T, UStatusCode> {
    Err(code.into())
}

pub(crate) fn checked_error(status: UStatusCode, exposure: Exposure) -> CommitRefused {
    CommitRefused::new(status, exposure)
        .unwrap_or_else(|| CommitRefused::not_exposed(UStatusCode::INTERNAL))
}

pub(crate) fn pre_fill(status: UStatusCode) -> CommitRefused {
    checked_error(status, Exposure::NotExposed)
}

pub(crate) fn route_setup(
    direction: RouteDirection,
    align: u32,
    max_payload_len: u32,
) -> Result<RouteSetup, UStatusCode> {
    RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        direction,
        align,
        max_payload_len,
    )
}

pub(crate) fn bidi_setup(max_payload_len: u32) -> Result<RouteSetup, UStatusCode> {
    route_setup(RouteDirection::Bidirectional, 8, max_payload_len)
}

pub(crate) fn topic() -> Result<UUri, Box<dyn Error>> {
    Ok(DEFAULT_TOPIC.parse()?)
}

pub(crate) fn pub_frame<const T: usize, const R: usize>(
    topic: &UUri,
    len: Option<usize>,
    format: WireFormatId,
) -> Result<FrameMeta<T, R>, Box<dyn Error>> {
    let mut header = UAttributesRef::publish(V7_ID, TopicAddress::new(topic)?)?;
    header.encoding = len.map(|_| EncodingId(1));
    header.validate(len.is_some())?;
    Ok(FrameMeta::for_len(&header, len, format)?)
}

pub(crate) fn addressed_frame<const T: usize, const R: usize>(
    source: &UUri,
    sink: Option<&UUri>,
    len: usize,
    format: WireFormatId,
    serial: u64,
) -> Result<FrameMeta<T, R>, Box<dyn Error>> {
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0000 | serial);
    let mut header = UAttributesRef::publish(id, TopicAddress::new(source)?)?;
    header.sink = sink;
    header.encoding = Some(EncodingId(1));
    header.validate(true)?;
    Ok(FrameMeta::for_len(&header, Some(len), format)?)
}

pub(crate) fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn check_hash_laws<T: Eq + Hash + Debug>(values: &[T], distinct: usize) {
    for a in values {
        for b in values {
            if a == b {
                assert_eq!(hash_of(a), hash_of(b), "{a:?} and {b:?}");
            }
        }
    }
    assert_eq!(values.iter().collect::<HashSet<_>>().len(), distinct);
}

/// Shared wire-format-agnostic header codec for Publish headers (optional XOR mask).
#[derive(Clone, Copy)]
pub(crate) struct CompactWire<const T: usize, const R: usize> {
    pub(crate) format: WireFormatId,
    pub(crate) mask: u8,
}

impl<const T: usize, const R: usize> USerializedWireCore for CompactWire<T, R> {
    type Message = UAttributes<T, R>;

    fn wire_format(&self) -> WireFormatId {
        self.format
    }

    fn encode(&self, header: &UAttributes<T, R>, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let view = header.as_attributes_ref();
        let supported = UAttributesRef {
            kind: Some(UMessageType::Publish),
            id: view.id,
            source: view.source,
            sink: view.sink,
            encoding: view.encoding,
            ..UAttributesRef::empty()
        };
        if view != supported || view.id.is_none() {
            return refused(UCode::InvalidArgument);
        }
        let mut bytes = Vec::new();
        bytes.push(u8::try_from(header.kind().map_or(0, UMessageType::to_i32)).unwrap_or(0));
        bytes.extend(header.id().map_or([0; 16], |id| id.to_be_bytes()));
        let enc = header
            .encoding()
            .map_or(0u32, |id| u32::from(id.0).saturating_add(1));
        bytes.extend(enc.to_be_bytes());
        let source = header.source().ok_or(UCode::InvalidArgument)?.to_string();
        bytes.push(u8::try_from(source.len()).map_err(|_| UCode::OutOfRange)?);
        bytes.extend(source.as_bytes());
        if let Some(sink) = header.sink() {
            bytes.extend(sink.to_string().as_bytes());
        }
        let room = out.get_mut(..bytes.len()).ok_or(UCode::ResourceExhausted)?;
        for (to, from) in room.iter_mut().zip(&bytes) {
            *to = from ^ self.mask;
        }
        Ok(bytes.len())
    }

    fn decode_into(&self, input: &[u8], out: &mut UAttributes<T, R>) -> Result<(), UStatusCode> {
        let bytes: Vec<u8> = input.iter().map(|byte| byte ^ self.mask).collect();
        let bad = UStatusCode::from(UCode::InvalidArgument);
        let kind = i32::from(*bytes.first().ok_or(bad)?);
        let id: [u8; 16] = bytes
            .get(1..17)
            .and_then(|b| b.try_into().ok())
            .ok_or(bad)?;
        let enc: [u8; 4] = bytes
            .get(17..21)
            .and_then(|b| b.try_into().ok())
            .ok_or(bad)?;
        let src_len = usize::from(*bytes.get(21).ok_or(bad)?);
        let (src, tail) = bytes
            .get(22..)
            .and_then(|b| b.split_at_checked(src_len))
            .ok_or(bad)?;
        let source = UUri::parse(src).map_err(|_| bad)?;
        let sink = (!tail.is_empty())
            .then(|| UUri::parse(tail).map_err(|_| bad))
            .transpose()?;
        let header = UAttributesRef {
            kind: UMessageType::from_i32(kind).map_err(|_| bad)?,
            id: Some(UUID::from_be_bytes(id)),
            source: Some(&source),
            sink: sink.as_ref(),
            encoding: u32::from_be_bytes(enc)
                .checked_sub(1)
                .map(|n| EncodingId::from_u32(n).map_err(|_| bad))
                .transpose()?,
            ..UAttributesRef::empty()
        };
        out.copy_from_raw_ref(&header).map_err(|_| bad)
    }
}

impl<const T: usize, const R: usize> USerializedWireOwned for CompactWire<T, R> {
    fn decode(&self, input: &[u8]) -> Result<UAttributes<T, R>, UStatusCode> {
        let mut out = UAttributes::empty_raw();
        self.decode_into(input, &mut out)?;
        Ok(out)
    }
}
