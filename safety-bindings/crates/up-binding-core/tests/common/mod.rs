// SPDX-License-Identifier: Apache-2.0
//! Shared integration-test fixtures, compile-time trait assertions, and wire codecs for
//! `up-binding-core`.
#![forbid(unsafe_code)]
#![allow(dead_code)]

use core::cell::Cell;
use core::error::Error;
use up_binding_core::local::SlotStorage;
use up_binding_core::WriterTrust;
use up_core::wire::{USerializedWireCore, USerializedWireOwned};
use up_core::{
    EncodingId, FrameMeta, RouteDirection, RouteSetup, TopicAddress, UAttributes, UAttributesRef,
    UCode, UStatusCode, UUri, WireFormatId, UUID,
};

pub(crate) type TestResult = Result<(), Box<dyn Error>>;
pub(crate) type CompactHeader = UAttributes<0, 0>;
pub(crate) type CompactFrame = FrameMeta<0, 0>;

const TOPIC_STR: &str = "//vehicle-1/10AB/1/1/8001";
const V7_ID: UUID = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
const DMA_FORMAT: WireFormatId = WireFormatId(0x7002);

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

pub(crate) fn publish_frame(len: Option<usize>) -> Result<CompactFrame, Box<dyn Error>> {
    let t = topic()?;
    let mut header = UAttributesRef::publish(V7_ID, TopicAddress::new(&t)?)?;
    header.encoding = len.map(|_| EncodingId(1));
    Ok(FrameMeta::for_len(&header, len, DMA_FORMAT)?)
}

pub(crate) fn trusted_setup(align: u32, max_payload_len: u32) -> Result<RouteSetup, UStatusCode> {
    let path = WriterTrust::TrustedSealed.admission_path()?;
    RouteSetup::new(path, RouteDirection::Bidirectional, align, max_payload_len)
}

/// Non-owning borrowed byte slice implementing `SlotStorage` for alignment/wiping tests.
pub(crate) struct BorrowedSlots<'m, const SLOT_LEN: usize> {
    bytes: &'m mut [u8],
    advertised_align: usize,
}

impl<'m, const SLOT_LEN: usize> BorrowedSlots<'m, SLOT_LEN> {
    pub(crate) fn new(bytes: &'m mut [u8], advertised_align: usize) -> Self {
        Self {
            bytes,
            advertised_align,
        }
    }
}

impl<const SLOT_LEN: usize> SlotStorage for BorrowedSlots<'_, SLOT_LEN> {
    fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    fn align(&self) -> usize {
        self.advertised_align
    }

    fn slot(&self, index: u32) -> Option<&[u8]> {
        let start = usize::try_from(index).ok()?.checked_mul(SLOT_LEN)?;
        self.bytes.get(start..start.checked_add(SLOT_LEN)?)
    }

    fn slot_mut(&mut self, index: u32) -> Option<&mut [u8]> {
        let start = usize::try_from(index).ok()?.checked_mul(SLOT_LEN)?;
        self.bytes.get_mut(start..start.checked_add(SLOT_LEN)?)
    }
}

/// Configurable behavior for [`FixedTopicWire`] encoding and decoding fault injection.
#[derive(Clone, Copy)]
pub(crate) enum WireFaultMode {
    Normal,
    UnwindOnEncode,
    ScribbleOneByte(u8, u8),
    DecodeInvalidId(UUID),
}

/// Shared `USerializedWireCore` + `USerializedWireOwned` test codec for DMA/slot custody tests.
pub(crate) struct FixedTopicWire {
    pub(crate) topic: UUri,
    pub(crate) format: WireFormatId,
    pub(crate) mode: WireFaultMode,
    pub(crate) decode_calls: Cell<usize>,
}

impl FixedTopicWire {
    pub(crate) fn new(topic: UUri) -> Self {
        Self {
            topic,
            format: DMA_FORMAT,
            mode: WireFaultMode::Normal,
            decode_calls: Cell::new(0),
        }
    }

    pub(crate) fn with_format(mut self, format: WireFormatId) -> Self {
        self.format = format;
        self
    }

    pub(crate) fn with_mode(mut self, mode: WireFaultMode) -> Self {
        self.mode = mode;
        self
    }
}

impl USerializedWireCore for FixedTopicWire {
    type Message = CompactHeader;

    fn wire_format(&self) -> WireFormatId {
        self.format
    }

    fn encode(&self, header: &CompactHeader, out: &mut [u8]) -> Result<usize, UStatusCode> {
        match self.mode {
            WireFaultMode::UnwindOnEncode => {
                out.fill(0xCC);
                std::panic::resume_unwind(Box::new("host codec panic"));
            }
            WireFaultMode::ScribbleOneByte(fill, first) => {
                out.fill(fill);
                if let Some(slot) = out.first_mut() {
                    *slot = first;
                }
                Ok(1)
            }
            WireFaultMode::DecodeInvalidId(_) => Err(UCode::Unimplemented.into()),
            WireFaultMode::Normal => {
                if header.source() != Some(&self.topic) {
                    return Err(UCode::InvalidArgument.into());
                }
                let encoding = header
                    .encoding()
                    .map_or(0u32, |id| id.to_u32().saturating_add(1));
                let id = header.id().ok_or(UCode::InvalidArgument)?;
                let room = out.get_mut(..20).ok_or(UCode::ResourceExhausted)?;
                let (id_out, enc_out) = room.split_at_mut(16);
                id_out.copy_from_slice(&id.to_be_bytes());
                enc_out.copy_from_slice(&encoding.to_be_bytes());
                Ok(20)
            }
        }
    }

    fn decode_into(&self, bytes: &[u8], out: &mut CompactHeader) -> Result<(), UStatusCode> {
        self.decode_calls
            .set(self.decode_calls.get().saturating_add(1));
        let bad = UStatusCode::from(UCode::InvalidArgument);
        match self.mode {
            WireFaultMode::UnwindOnEncode | WireFaultMode::ScribbleOneByte(_, _) => {
                Err(UCode::Unimplemented.into())
            }
            WireFaultMode::DecodeInvalidId(bad_id) => {
                let topic = TopicAddress::new(&self.topic).map_err(|_| bad)?;
                let mut raw = UAttributesRef::publish(V7_ID, topic).map_err(|_| bad)?;
                raw.id = Some(bad_id);
                raw.encoding = Some(EncodingId(1));
                out.copy_from_raw_ref(&raw)
                    .map_err(|_| UCode::ResourceExhausted.into())
            }
            WireFaultMode::Normal => {
                let raw: &[u8; 20] = bytes.try_into().map_err(|_| bad)?;
                let (id_b, enc_b) = raw.split_at(16);
                let id: [u8; 16] = id_b.try_into().map_err(|_| bad)?;
                let enc: [u8; 4] = enc_b.try_into().map_err(|_| bad)?;
                let topic = TopicAddress::new(&self.topic).map_err(|_| bad)?;
                let mut hdr =
                    UAttributesRef::publish(UUID::from_be_bytes(id), topic).map_err(|_| bad)?;
                hdr.encoding = u32::from_be_bytes(enc)
                    .checked_sub(1)
                    .map(|n| {
                        EncodingId::from_u32(n).map_err(|_| UStatusCode::from(UCode::OutOfRange))
                    })
                    .transpose()?;
                out.copy_from_raw_ref(&hdr)
                    .map_err(|_| UCode::ResourceExhausted.into())
            }
        }
    }
}

impl USerializedWireOwned for FixedTopicWire {
    fn decode(&self, bytes: &[u8]) -> Result<CompactHeader, UStatusCode> {
        let mut out = CompactHeader::empty_raw();
        self.decode_into(bytes, &mut out)?;
        Ok(out)
    }
}

/// Minimal configurable `USerializedWireCore` + `USerializedWireOwned` probe for raw-zero and
/// error-scrubbing tests across arbitrary `<T, R>` capacities.
pub(crate) struct ProbeStatusWire<const T: usize, const R: usize> {
    pub(crate) decode_err: UStatusCode,
}

impl<const T: usize, const R: usize> USerializedWireCore for ProbeStatusWire<T, R> {
    type Message = UAttributes<T, R>;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(7)
    }

    fn encode(&self, _: &Self::Message, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(first) = out.first_mut() else {
            return Err(UStatusCode::from_code(UCode::ResourceExhausted));
        };
        *first = 0x5A;
        Ok(1)
    }

    fn decode_into(&self, _: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
        let _ = out.copy_from_raw_ref(&UAttributesRef::empty().with_token(b"partial-secret"));
        Err(self.decode_err)
    }
}

impl<const T: usize, const R: usize> USerializedWireOwned for ProbeStatusWire<T, R> {
    fn decode(&self, _: &[u8]) -> Result<Self::Message, UStatusCode> {
        Err(self.decode_err)
    }
}
