// SPDX-License-Identifier: Apache-2.0
//! Audited `#![no_std]` physical slot custody for shared-memory and DMA uProtocol transports
//! (`iceoryx2`, `LoLa`, and bare-metal DMA).
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
//!
//! `up-core` proves who may use a slot. This crate executes the physical byte, alignment,
//! scrubbing, mapping, and teardown steps once so transport adapters stay `#![forbid(unsafe_code)]`.
//!
//! # Target / Platform Support
//!
//! | Surface | Target / Configuration Gate | Notes |
//! |---|---|---|
//! | Core custody, layouts, scrubbing | All `#![no_std]` targets (`0 B .data`, `0` heap) | [`FrameLayout`], [`TxEnvelope`], [`RxPin`], [`SlotWriter`], [`CustodyRefused`], [`ScrubRef`] |
//! | Atomic operations and SPSC pools | `target_has_atomic = "32"` | [`platform::atomic`], [`platform::spsc_pool`] |
//!
//! # Core Modules
//!
//! | Module | Role |
//! |---|---|
//! | [`frame`] | Base-relative [`FrameLayout`], [`FrameExtents`], checked [`frame::FrameSlices`] / [`frame::FrameSlicesUninit`] |
//! | [`tx`] | 2-method [`TxBacking`], [`PublishError`], RAII auto-scrubbing [`TxEnvelope`], [`SlotWriter`], [`WriteError`], word-wide [`tx::volatile_zero`] / [`tx::volatile_zero_uninit`] / [`tx::zero_init_uninit`] |
//! | [`rx`] | Immutable [`RxBacking`], `Send + Sync` [`RxPin`], [`rx::MappingAccess`], [`rx::MappedMemory`], [`rx::MappedRange`], and unified [`MappedArena`] |
//! | [`custody`] | Uniform `#![no_std]` move-only [`CustodyRefused`] (`!Copy`, `!Clone`, `!Error`) and [`ResultCustodyExt`] |
//! | [`scrub`] | `#![forbid(unsafe_code)]` [`Clearable`], [`ScrubRef`], and bounded-stack [`Scrubbing`] |
//! | [`local`] | Writable-RAM [`local::SlotCustody`] (scoped `write_slot`/`read_next`, `O(1)` `grant`), [`local::AlignedSlots`], [`local::SlotStorage`], [`local::header`] |
//! | [`copy_route`] | Private [`Snapshot`] of an untrusted payload |
//! | [`trust`] | [`WriterTrust`], from which the admission path follows |
//! | [`platform`] | Alignment, [`RegionDescriptor`], [`StaticOnce`], atomic snapshots, SPSC queues, cache maintenance, [`PinnedForeignOwner`], [`TeardownBarriers`] and [`platform::ports`] |
//!
//! # Quickstart — Zero-`unsafe` Transport TX With Automatic Volatile Scrubbing
//!
//! ```
//! use core::mem::MaybeUninit;
//! use up_binding_core::{FrameLayout, PublishError, SlotWriter, TxBacking, TxEnvelope};
//! use up_core::frame::AdmissionPath;
//! use up_core::{RouteDirection, RouteSetup};
//!
//! struct LocalLoan<'a>(&'a mut [MaybeUninit<u8>], &'a mut bool);
//! // SAFETY: Exclusive writable slice; `publish` flips the sent flag once initialized.
//! unsafe impl TxBacking for LocalLoan<'_> {
//!     type CommitCtx<'a> = ();
//!     fn as_uninit_mut(&mut self) -> &mut [MaybeUninit<u8>] { self.0 }
//!     unsafe fn publish(self, _: &FrameLayout, (): ()) -> Result<(), PublishError<Self>> {
//!         *self.1 = true;
//!         Ok(())
//!     }
//! }
//!
//! let setup = RouteSetup::new(
//!     AdmissionPath::DirectTrustedSealed,
//!     RouteDirection::Bidirectional,
//!     8,
//!     64,
//! )
//! .expect("valid route setup");
//! let mut buf = [MaybeUninit::new(0xEE); 64];
//! let mut sent = false;
//! let mut env = TxEnvelope::open(LocalLoan(&mut buf, &mut sent), &setup, 4, 3, Some(8))
//!     .expect("slot fits");
//! env.write_prefix(|prefix, meta| {
//!     prefix.put_zeros(4)?;
//!     meta.put_slice(b"hdr")
//! })
//! .expect("prefix written");
//! env.fill_payload_writer(|w: &mut SlotWriter<'_>| {
//!     w.put_zeros(2)?;
//!     w.put_slice(b"hi")?;
//!     w.backfill_prefix(2, |tag, body| {
//!         tag.copy_from_slice(&[0xE2, body.len() as u8]);
//!         Ok(())
//!     })
//! })
//! .expect("payload written");
//! env.commit_payload(
//!     |prefix, layout| {
//!         prefix.copy_from_slice(&(layout.payload_offset() as u32).to_le_bytes());
//!     },
//!     (),
//! )
//! .expect("published");
//! assert!(sent);
//! ```
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

#[macro_use]
#[path = "platform/sync.rs"]
mod sync;

pub mod copy_route;
pub mod custody;
pub mod frame;
pub mod local;
pub mod platform;
pub mod scrub;
pub mod trust;

/// Audited transmit custody: 2-method [`TxBacking`], [`PublishError`], RAII [`TxEnvelope`],
/// [`SlotWriter`], [`tx::WriteError`], and word-wide volatile erasure helpers.
pub mod tx {
    pub use crate::tx_envelope::{PublishError, TxBacking, TxEnvelope};
    pub use crate::uninit::{
        volatile_zero, volatile_zero_uninit, zero_init_uninit, SlotWriter, WriteError,
    };
}

/// Audited immutable receive custody: [`RxBacking`], `Send + Sync` [`RxPin`],
/// [`rx::MappingAccess`], [`rx::MappedMemory`], [`rx::MappedRange`], and unified [`MappedArena`].
pub mod rx {
    pub use crate::region::{MappedArena, MappedMemory, MappedRange, MappingAccess};
    pub use crate::rx_impl::{RxBacking, RxPin};
}

#[path = "platform/atomic.rs"]
mod atomic;
#[path = "platform/barrier.rs"]
mod barrier;
#[path = "platform/region.rs"]
mod region;
mod rx_impl;
mod slot;
#[path = "platform/spsc_pool.rs"]
mod spsc_pool;
#[path = "platform/teardown.rs"]
mod teardown;
mod tx_envelope;
#[path = "platform/uninit.rs"]
mod uninit;

pub use copy_route::Snapshot;
pub use custody::{CustodyRefused, ResultCustodyExt};
pub use frame::{FrameExtents, FrameLayout};
pub use platform::{
    PinnedForeignOwner, RegionDescriptor, RevokeFence, StaticOnce, TeardownBarriers,
};
pub use rx::{MappedArena, RxBacking, RxPin};
pub use scrub::{Clearable, ScrubRef, Scrubbing};
pub use trust::WriterTrust;
pub use tx::{PublishError, SlotWriter, TxBacking, TxEnvelope, WriteError};

#[cfg(test)]
extern crate std;
