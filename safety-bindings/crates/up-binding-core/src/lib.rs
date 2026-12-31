// SPDX-License-Identifier: Apache-2.0
//! Physical custody of slots, shared by the transports that own memory: iceoryx2, LoLa and DMA.
//!
//! `up-core` proves who may use a slot. This crate does what has to happen to the bytes at each of
//! those steps, once, so that no transport has to get it right again. It never decides custody itself.
//!
//! # Local RAM and transport mappings
//!
//! [`platform`] separates exclusive TX initialization from immutable RX loans. The local storage
//! API requires writable RAM.
//!
//! | Module | Contents |
//! |---|---|
//! | [`slot`] | [`SlotStorage`], [`DisjointSlotStorage`], [`AdmissionError`], [`SlotCustody`], and [`StaticOnce`] |
//! | [`metadata`] | [`SlotLayout`] (pure offset/length calculator), and the header's way through a codec with `ingress_decode` validation and in-place decode |
//! | [`trust`] | [`WriterTrust`], from which the admission path follows |
//! | [`copy_route`] | [`Snapshot`], a private single-payload copy for a borrowed slice |
//! | [`platform`] | Exclusive TX/RX regions, [`platform::OwnedReadMapping`], [`platform::UninitWriteCursor`], atomic [`platform::SeqLockCopy`], [`platform::SpscRing`], [`platform::PortableCounter64`], [`platform::RevokeFence`], [`platform::PinnedForeignOwner`], and attested [`platform::CoherentCacheToken`] |
//!
//! [`Snapshot::capture`] copies an already borrowed slice. Concurrent publishers use
//! [`platform::SeqLockCopy`] with atomic words throughout.
//!
//! ```
//! use up_binding_core::{AlignedSlots, SlotCustody, WriterTrust};
//! # use up_core::frame::TransportOrigin;
//! # use up_core::profiles::{CompactAttributes, CompactFrame};
//! # use up_core::wire::{USerializedWireCore, USerializedWireOwned};
//! # use up_core::{UAttributesRef, UStatusCode, UUri};
//! use up_core::{EncodingId, RouteDirection, RouteHandle, RouteSetup, TopicAddress};
//! use up_core::{UUID, WireFormatId};
//!
//! # /// Keeps only the fields needed to rebuild a header; a real codec comes from a wire crate.
//! # struct Codec { id: UUID, topic: UUri, encoding: Option<EncodingId> }
//! # impl USerializedWireCore for Codec {
//! #     type Message = CompactAttributes;
//! #     fn wire_format(&self) -> WireFormatId { WireFormatId(9) }
//! #     fn encode(&self, _: &CompactAttributes, out: &mut [u8]) -> Result<usize, UStatusCode> {
//! #         *out.first_mut().ok_or(up_core::UCode::ResourceExhausted)? = 1;
//! #         Ok(1)
//! #     }
//! #     fn decode_into(&self, _: &[u8], out: &mut CompactAttributes) -> Result<(), UStatusCode> {
//! #         let topic = TopicAddress::new(&self.topic).map_err(|_| up_core::UCode::InvalidArgument)?;
//! #         let mut header = UAttributesRef::publish(self.id, topic)
//! #             .map_err(|_| up_core::UCode::InvalidArgument)?;
//! #         header.encoding = self.encoding;
//! #         out.copy_from_raw_ref(&header)
//! #             .map_err(|_| UStatusCode::from(up_core::UCode::ResourceExhausted))
//! #     }
//! # }
//! # impl USerializedWireOwned for Codec {
//! #     fn decode(&self, bytes: &[u8]) -> Result<CompactAttributes, UStatusCode> {
//! #         let mut out = CompactAttributes::empty_raw();
//! #         self.decode_into(bytes, &mut out)?;
//! #         Ok(out)
//! #     }
//! # }
//! # fn main() -> Result<(), Box<dyn core::error::Error>> {
//! let topic: UUri = "/10AB/1/1/8001".parse()?;
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
//! header.encoding = Some(EncodingId(1));
//! let frame = CompactFrame::for_len(&header, Some(5), WireFormatId(9))?;
//! # let codec = Codec { id, topic, encoding: Some(EncodingId(1)) };
//!
//! let path = WriterTrust::TrustedSealed.admission_path()?;
//! let setup = RouteSetup::new(path, RouteDirection::Bidirectional, 64, 128)?;
//! let origin = TransportOrigin(1);
//! let route = RouteHandle::new(origin, 0, 0);
//! let mut slots = SlotCustody::<_, 2>::new(origin, AlignedSlots::<2, 256>::new());
//! let mut scratch = [0u8; 64];
//!
//! let reservation = slots.grant(route, &setup, &codec, &frame, &mut scratch)?;
//! slots.payload_mut(&reservation)?.copy_from_slice(b"hello");
//! slots.publish(reservation, Some(5)).map_err(|e| e.status())?;
//!
//! let mark = slots.drain_mark();
//! let loan = slots.take(route, mark).ok_or("one frame is queued")?;
//! assert_eq!(slots.header(&loan, &codec)?, frame);
//! assert_eq!(slots.payload(&loan)?, Some(&b"hello"[..]));
//! slots.give_back(loan).map_err(|e| e.status())?;
//! assert_eq!(slots.free_slots(), 2);
//! assert!(slots.verify_free_slots_wiped());
//! # Ok(())
//! # }
//! ```
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod copy_route;
pub mod metadata;
pub mod platform;
pub mod slot;

// A forbid lint extends to all descendants. Keep the audited implementations
// private siblings and expose their public items through the safe platform module.
#[path = "platform/barrier.rs"]
mod barrier;
#[path = "platform/region.rs"]
mod region;
#[path = "platform/teardown.rs"]
mod teardown;
pub mod trust;
#[path = "platform/uninit.rs"]
mod uninit;

pub use copy_route::Snapshot;
pub use metadata::{read_header, read_header_into, write_header, SlotLayout};
pub use slot::{
    AdmissionError, AlignedSlots, DisjointSlotStorage, SlotCustody, SlotStorage, StaticOnce,
};
pub use trust::WriterTrust;

#[cfg(test)]
extern crate std;
