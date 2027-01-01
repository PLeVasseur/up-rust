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
//! | Core custody, layouts, scrubbing | All `#![no_std]` targets (`0 B .data`, `0` heap) | [`FrameLayout`], [`TxEnvelope`], [`RxPin`], [`SlotWriter`], [`CustodyRefused`], [`ScrubRef`], [`ZeroizeOnDrop`] |
//! | Atomic shared-memory snapshots | `target_has_atomic = "8"` | `AtomicMappedArena`, `SharedAtomicMemory` |
//! | Atomic rings, seqlocks, SPSC pools, teardown | `target_has_atomic = "32"` | `platform::atomic`, `platform::spsc_pool`, `platform::teardown`, `StaticOnce` |
//!
//! # Core Modules
//!
//! | Module | Role |
//! |---|---|
//! | [`frame`] | Base-relative [`FrameLayout`], [`FrameExtents`], checked [`frame::FrameSlices`] / [`frame::FrameSlicesUninit`] |
//! | [`tx`] | 2-method [`TxBacking`], [`PublishError`], RAII auto-scrubbing [`TxEnvelope`], [`SlotWriter`], [`WriteError`], word-wide [`tx::volatile_zero`] / [`tx::volatile_zero_uninit`] / [`tx::zero_init_uninit`] |
//! | [`rx`] | Immutable [`RxBacking`], `Send + Sync` [`RxPin`], [`rx::MappingAccess`], [`rx::MappedMemory`], [`rx::MappedRange`], [`MappedArena`], and interior-mutable `AtomicMappedArena` |
//! | [`custody`] | Uniform `#![no_std]` move-only [`CustodyRefused`] (`!Copy`, `!Clone`, `!Error`), [`Exposure`], [`SettledCommitError`], and [`ResultCustodyExt`] |
//! | [`scrub`] | `#![forbid(unsafe_code)]` [`Clearable`], [`ScrubRef`], [`ZeroizeOnDrop`], and bounded-stack [`Scrubbing`] |
//! | [`copy_route`] | Private [`Snapshot`] of an untrusted payload |
//! | [`trust`] | [`WriterTrust`], from which the admission path follows |
//! | [`platform`] | Alignment, [`RegionDescriptor`], `StaticOnce`, atomic snapshots, SPSC queues, cache maintenance, `PinnedForeignOwner`, `TeardownBarriers`, and [`platform::ports`] |
//!
//! # Quickstart — Zero-`unsafe` Transport TX/RX With Automatic Volatile Scrubbing
//!
//! ```
//! use up_binding_core::platform::SpscSlotPool;
//! use up_binding_core::SettledCommitError;
//! use up_core::{route_setup, RefusalCode};
//!
//! let pool = SpscSlotPool::<2, 64>::new();
//! let (mut tx, mut rx) = pool.try_split()?;
//! let setup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 64);
//! let mut env = tx.try_claim()?.envelope(&setup, 0, Some(2))?;
//! env.fill_payload_writer(|w| w.put_slice(b"hi"))?;
//! env.commit_no_prefix()?;
//! let pin = rx.try_receive().ok_or(RefusalCode::DATA_LOSS)?.pin()?;
//! assert_eq!(pin.payload(), Some(&b"hi"[..]));
//! # Ok::<(), SettledCommitError>(())
//! ```
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_has_atomic = "32")]
#[macro_use]
#[path = "platform/sync.rs"]
mod sync;

pub mod copy_route;
pub mod custody;
pub mod frame;
pub mod platform;
pub mod scrub;
pub mod trust;

/// Audited transmit custody: 2-method [`TxBacking`], [`PublishError`], [`Exposure`],
/// [`SettledCommitError`], RAII [`TxEnvelope`], [`SlotWriter`], [`WriteError`], and word-wide
/// volatile erasure helpers.
pub mod tx {
    pub use crate::custody::{Exposure, SettledCommitError};
    pub use crate::tx_envelope::{PublishError, TxBacking, TxEnvelope};
    pub use crate::uninit::{
        volatile_zero, volatile_zero_uninit, zero_init_uninit, SlotWriter, WriteError,
    };
}

/// Audited immutable receive custody: [`RxBacking`], `Send + Sync` [`RxPin`],
/// [`rx::MappingAccess`], [`rx::MappedMemory`], [`rx::MappedRange`], [`MappedArena`], and
/// interior-mutable atomic shared-memory arenas (`AtomicMappedArena`, `SharedAtomicMemory`).
pub mod rx {
    #[cfg(target_has_atomic = "8")]
    pub use crate::region::{AtomicMappedArena, SharedAtomicMemory};
    pub use crate::region::{MappedArena, MappedMemory, MappedRange, MappingAccess};
    pub use crate::rx_impl::{RxBacking, RxPin};
}

#[cfg(target_has_atomic = "32")]
#[path = "platform/atomic.rs"]
mod atomic;
#[path = "platform/barrier.rs"]
mod barrier;
#[path = "platform/region.rs"]
mod region;
mod rx_impl;
#[cfg(target_has_atomic = "32")]
#[path = "platform/spsc_pool.rs"]
mod spsc_pool;
#[cfg(target_has_atomic = "32")]
#[path = "platform/teardown.rs"]
mod teardown;
mod tx_envelope;
#[path = "platform/uninit.rs"]
mod uninit;

pub use copy_route::Snapshot;
pub use custody::{CustodyRefused, Exposure, ResultCustodyExt, SettledCommitError};
pub use frame::{FrameExtents, FrameLayout};
pub use platform::RegionDescriptor;
#[cfg(target_has_atomic = "32")]
pub use platform::{PinnedForeignOwner, RevokeFence, StaticOnce, TeardownBarriers};
#[cfg(target_has_atomic = "8")]
pub use rx::{AtomicMappedArena, SharedAtomicMemory};
pub use rx::{MappedArena, RxBacking, RxPin};
pub use scrub::{Clearable, ScrubRef, Scrubbing, ZeroizeOnDrop};
pub use trust::WriterTrust;
pub use tx::{PublishError, SlotWriter, TxBacking, TxEnvelope, WriteError};

#[cfg(test)]
extern crate std;
