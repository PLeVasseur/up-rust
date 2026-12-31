// SPDX-License-Identifier: Apache-2.0
//! Collision-free, capacity-agnostic prelude for `#![no_std]` callers.
//!
//! This prelude intentionally **omits** raw const-generic owning types
//! (`UAttributes`, `FrameMeta`, `TokenBuf`, `TraceParent`, `Loopback`) so that:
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
//! ```compile_fail,E0412
//! use up_core::prelude::*;
//!
//! fn needs_explicit_profile(_: FrameMeta) {}
//! ```

pub use crate::attributes::{
    BudgetExceeded, EncodingClass, EncodingId, EndpointError, HeaderTextField, MethodAddress,
    ReplyAddress, SendDecision, SendOutcomes, SendRefusal, TopicAddress, TraceParentError,
    TraceRules, UAttributesError, UAttributesRef, UAttributesValidationError, UMessage,
    UMessageType, UPriority,
};
pub use crate::frame::{
    AdmissionPath, BidiRoute, DrainMark, FrameMetaRef, PayloadSizing, RouteDirection, RouteHandle,
    RouteSetup, RxRoute, TransportOrigin, TxRoute, WireFormatId,
};
pub use crate::hex::HexError;
pub use crate::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
pub use crate::loan::{
    publish_ref_with, publish_tx_with, publish_with, receive_rx_with, receive_with, transform_with,
    AcquiredOutcome, LoanReader, LoanTransform, LoanWriter, PublishFailure, ReceiveFailure,
    ReceiveFault, ReceiveOutcome, RoutePort, SliceWriter, SlotCursor, TransformFailure,
    UZeroCopyTransformCore, WriteFault,
};
pub use crate::profiles::{
    capacity_profile, widen_attributes_into, widen_frame_into, HeaderProfile, WidensTo,
};
pub use crate::status::{RefusalCode, UCode, UStatus, UStatusCode};
pub use crate::transport::{
    deliver_copy, deliver_loan, prepare_bidi_route, prepare_rx_route, prepare_tx_route,
    publish_copy, write_at, write_tx_at, CommitRefused, DeliveryError, Exposure, HandoffRefused,
    ReturnRefused, RxCopy, RxPoll, ServiceReport, SettledCommitError, UOwnedTransportCore,
    UTransportCore, UZeroCopyRefSubmit, UZeroCopyRx, UZeroCopyTransportCore, UZeroCopyTx,
};
pub use crate::uri::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
pub use crate::uuid::{UuidError, UuidIssuer, UuidV7State, UUID};
pub use crate::wire::{
    encode_checked, inspect_checked, layout_admits, write_checked, UNativeWire, USerializedWire,
    USerializedWireInPlace, UpNativeLayout,
};
