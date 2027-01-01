// SPDX-License-Identifier: Apache-2.0
//! Collision-free, capacity-agnostic prelude for `#![no_std]` callers.
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** pure re-export facade over verified modules
//! - **Proof bridge:** compiles clean with every scoped profile glob (`0` `E0659`)
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, omits owning
//!   profile types and backend ledger tokens so capacities stay explicit.
//!
//! This prelude intentionally **omits** raw const-generic owning types
//! (`UAttributes`, `FrameMeta`, `TokenBuf`, `TraceParent`, `Loopback`) and
//! backend ledger tokens (`LeaseTable`, `TxReservation`, `RxLease`) so that:
//!
//! 1. Importing `up_core::prelude::*` alone never introduces an implicit default
//!    capacity profile.
//! 2. Pairing `use up_core::prelude::*;` with any scoped profile module
//!    (`use up_core::profiles::ecu::*;`, `compact::*`, `traced::*`, `narrow::*`,
//!    `standard::*`, `large_token::*`) compiles with **zero `E0659` glob collisions**.
//!
//! ```
//! use up_core::prelude::*;
//! use up_core::profiles::ecu::*;
//!
//! let mut bus = Loopback::<2, 64>::new(TransportOrigin(1));
//! let mut attrs = Attributes::empty_raw();
//! let mut frame = FrameMeta::empty_raw();
//! attrs.clear();
//! frame.clear();
//! assert_eq!(TOKEN_CAP, 512);
//! assert_eq!(TRACE_CAP, 128);
//! assert_eq!(Profile::MAX_FRAME_META_BYTES, 1024);
//! assert_eq!(bus.free_slots(), 2);
//! ```
//!
//! Importing only `prelude::*` omits owning profile types so capacities stay explicit:
//!
//! ```compile_fail,E0425
//! use up_core::prelude::*;
//!
//! fn needs_explicit_profile(_: FrameMeta) {}
//! ```

pub use crate::attributes::{
    AuthoritySink, BudgetExceeded, EncodingClass, EncodingId, EndpointError, HeaderTextField,
    MethodAddress, ReplyAddress, RpcPriority, TopicAddress, TraceParentError, TraceRules,
    UAttributesError, UAttributesRef, UAttributesValidationError, UMessage, UMessageType,
    UPriority,
};
pub use crate::frame::{
    AdmissionPath, BidiRoute, DrainMark, DrainProfile, FrameMetaRef, LeaseEvidence,
    LoanAccessClass, PayloadSizing, RouteDirection, RouteHandle, RouteSetup, RouteSpec, RxHeader,
    RxRoute, TransportOrigin, TxRoute, WireFormatId,
};
pub use crate::hex::HexError;
pub use crate::lease::{CommitExposure, LeaseError, ReleaseOutcome, SettledCommitError};
pub use crate::platform::PowerOfTwoAlign;
pub use crate::profiles::{
    capacity_profile, widen_attributes_into, widen_frame_into, HeaderProfile, WidensTo,
};
pub use crate::status::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatus, UStatusCode};
pub use crate::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
pub use crate::transport::{Rx, Tx};
pub use crate::uri::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
pub use crate::uuid::{
    SafetyIdIssuer, SafetyIdRefusal, SafetySeed74, UuidError, UuidIssuer, UuidV7State, UUID,
};
pub use crate::wire::{decode_framed, encode_framed, NoEnvelope, WireCodec, WireEnvelope};
pub use crate::{
    local_method, local_reply, local_topic, local_uuri, local_uuri_ref, route_setup, uuid_v7,
};
