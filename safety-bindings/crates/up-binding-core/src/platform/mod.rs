// SPDX-License-Identifier: Apache-2.0
//! Physical memory, observation, synchronization and teardown contracts.
#![forbid(unsafe_code)]

pub mod atomic;
pub mod providers;

/// Exclusive transmit grants and immutable receive loans.
pub mod region {
    pub use crate::region::*;
}
/// Checked write-once payload initialization.
pub mod uninit {
    pub use crate::uninit::*;
}
/// CPU and device ordering and cache maintenance.
pub mod barrier {
    pub use crate::barrier::*;
}
/// Nonblocking revocation and finalization.
pub mod teardown {
    pub use crate::teardown::*;
}

pub use atomic::{
    Consumer, PortableCounter64, Producer, SeqLockCopy, SeqLockReader, SeqLockWriter, SpscRing,
};
pub use barrier::{CacheMaintenance, CoherentCacheToken, HardwareBarrier};
pub use providers::{
    draw_exact, ClockDomain, ClockProvider, DrawFault, EntropyProvider, EntropyUse, ReadFault,
};
pub use region::{
    ForeignReadGrant, OwnedReadMapping, RegionDescriptor, RegionSpec, RxSlotRegion, SharedRxPin,
    StaticOnce, TxSlotRegion, VerifiedRawSpan,
};
pub use teardown::{Active, PinnedForeignOwner, RevokeFence};
pub use uninit::UninitWriteCursor;

use up_core::{RefusalCode, UCode};

// Only constant initializers use this conversion. A success code fails compilation.
pub(crate) const REFUSAL_INVALID_ARGUMENT: RefusalCode =
    RefusalCode::from_code(UCode::InvalidArgument).unwrap();
pub(crate) const REFUSAL_INTERNAL: RefusalCode = RefusalCode::from_code(UCode::Internal).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_FAILED_PRECONDITION: RefusalCode =
    RefusalCode::from_code(UCode::FailedPrecondition).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_RESOURCE_EXHAUSTED: RefusalCode =
    RefusalCode::from_code(UCode::ResourceExhausted).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_ABORTED: RefusalCode = RefusalCode::from_code(UCode::Aborted).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_OUT_OF_RANGE: RefusalCode =
    RefusalCode::from_code(UCode::OutOfRange).unwrap();
#[cfg(target_has_atomic = "32")]
pub(crate) const REFUSAL_DATA_LOSS: RefusalCode = RefusalCode::from_code(UCode::DataLoss).unwrap();
#[cfg(not(target_has_atomic = "32"))]
pub(crate) const REFUSAL_UNIMPLEMENTED: RefusalCode =
    RefusalCode::from_code(UCode::Unimplemented).unwrap();
