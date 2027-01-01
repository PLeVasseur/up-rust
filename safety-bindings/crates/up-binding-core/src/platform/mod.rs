// SPDX-License-Identifier: Apache-2.0
//! Physical memory, alignment, observation, synchronization, and teardown contracts.
#![forbid(unsafe_code)]

pub mod align;
pub mod providers;
pub use providers as ports;

/// Bounded operations with 32-bit atomic words.
#[cfg(target_has_atomic = "32")]
pub mod atomic {
    pub use crate::atomic::*;
}
/// Slot-arena descriptors, read-only and atomic mapped arenas, immutable receive loans, and
/// one-shot statics.
pub mod region {
    pub use crate::region::*;
    pub use crate::rx_impl::{RxBacking, RxPin};
}
/// Word-wide volatile erasure and checked write-once slot initialization.
pub mod uninit {
    pub use crate::uninit::*;
}
/// CPU and device ordering and cache maintenance.
pub mod barrier {
    pub use crate::barrier::*;
}
/// Nonblocking revocation and finalization.
#[cfg(target_has_atomic = "32")]
pub mod teardown {
    pub use crate::teardown::*;
}
/// Wait-free `.bss`-native SPSC aligned slot pool.
#[cfg(target_has_atomic = "32")]
pub mod spsc_pool {
    pub use crate::spsc_pool::*;
}

pub use crate::custody::CustodyRefused;
pub use crate::trust::WriterTrust;
pub use align::{
    Align1, Align128, Align16, Align32, Align4, Align64, Align8, Alignment, CacheAligned, ALIGN_1,
    ALIGN_128, ALIGN_16, ALIGN_32, ALIGN_4, ALIGN_64, ALIGN_8,
};
#[cfg(target_has_atomic = "32")]
pub use atomic::{
    Consumer, PortableCounter64, Producer, SeqLockCopy, SeqLockReader, SeqLockWriter, SeqStamp,
    SpscRing,
};
pub use barrier::{CacheMaintenance, CoherentCacheToken, HardwareBarrier};
pub use providers::{
    draw_exact, ClockDomain, ClockProvider, DrawFault, EntropyProvider, EntropyUse, ReadFault,
};
#[cfg(target_has_atomic = "32")]
pub use region::StaticOnce;
#[cfg(target_has_atomic = "8")]
pub use region::{AtomicMappedArena, SharedAtomicMemory};
pub use region::{
    MappedArena, MappedMemory, MappedRange, MappingAccess, RegionDescriptor, RxBacking, RxPin,
};
#[cfg(target_has_atomic = "32")]
pub use spsc_pool::{SlotRead, SlotRx, SlotTx, SlotWrite, SpscSlotPool};
#[cfg(target_has_atomic = "32")]
pub use teardown::{Active, ActiveRef, PinnedForeignOwner, RevokeFence, TeardownBarriers};
pub use uninit::{volatile_zero, volatile_zero_uninit, zero_init_uninit, SlotWriter, WriteError};

use up_core::{RefusalCode, UCode};

pub(crate) const REFUSAL_INVALID_ARGUMENT: RefusalCode =
    RefusalCode::from_code(UCode::InvalidArgument).unwrap();
pub(crate) const REFUSAL_INTERNAL: RefusalCode = RefusalCode::from_code(UCode::Internal).unwrap();
pub(crate) const REFUSAL_FAILED_PRECONDITION: RefusalCode =
    RefusalCode::from_code(UCode::FailedPrecondition).unwrap();
pub(crate) const REFUSAL_OUT_OF_RANGE: RefusalCode =
    RefusalCode::from_code(UCode::OutOfRange).unwrap();
pub(crate) const REFUSAL_UNAVAILABLE: RefusalCode =
    RefusalCode::from_code(UCode::Unavailable).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_RESOURCE_EXHAUSTED: RefusalCode =
    RefusalCode::from_code(UCode::ResourceExhausted).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_ABORTED: RefusalCode = RefusalCode::from_code(UCode::Aborted).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_DATA_LOSS: RefusalCode = RefusalCode::from_code(UCode::DataLoss).unwrap();
