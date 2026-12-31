// SPDX-License-Identifier: Apache-2.0
//! Zero-allocation bare-metal MCU messaging endpoint and `Copy` role handles.
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Transport.Core`, `UPProtocol.Spec.Basics.UAttributes`
//! - **Proof bridge:** `UpCoreTransport.Frame`, `UpCoreTransport.Loan`, `UpCoreAttributes.Endpoint`
//! - **Bare-metal ELF probes:** `elf:audit_mcu_pubsub_rpc_compact`,
//!   `elf:audit_mcu_pubsub_rpc_ecu`, `elf:audit_mcu_pubsub_rpc_standard`,
//!   `elf:audit_mcu_pubsub_rpc_large_token`, `elf:audit_typed_headers`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, `.bss`-placeable
//!   [`McuEndpoint`], `Copy` value-bound role handles, `60 B` `Copy` [`RxHeader`],
//!   atomic dual-route RPC rollback, zero closures (`FnMut`-free).
//!
//! Separates owned transport + monotonic UUID state ([`McuEndpoint`]) from tiny
//! `Copy` value-bound role handles ([`Publisher`], [`Notifier`], [`Subscriber`],
//! [`RpcServer`], [`RpcClient`]) so one MCU transport can host many concurrent
//! pub/sub/RPC channels without mutable-borrow aliasing conflicts.
//!
//! All outbound metadata flows through borrowed [`FrameMetaRef`] without
//! constructing multi-KiB owned [`crate::FrameMeta`] values on the caller stack,
//! and inbound metadata projects into a `60`-byte `Copy` [`RxHeader`] so RPC
//! handlers can reply on the same endpoint without borrow conflicts.
//!
//! ```
//! use up_core::prelude::*;
//! use up_core::profiles::compact::*;
//!
//! const URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
//! const TOPIC: TopicAddress<'static> = local_topic!(&URI);
//! const SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);
//!
//! let mut ep = McuEndpoint {
//!     transport: Loopback::<2, 32>::new(TransportOrigin(1)),
//!     issuer: UuidIssuer::EMPTY,
//! };
//! let pub_h = ep.open_publisher(TOPIC, EncodingId(1), WireFormatId(1), SETUP)?;
//! let sub_h = Subscriber::from_route(pub_h.route(), Some(EncodingId(1)), WireFormatId(1));
//! ep.send_bytes(
//!     pub_h,
//!     (EpochMs::from_millis(1_700_000_000_000), Entropy62::from_u64_masked(1)),
//!     b"ok",
//! )
//! .abandon_err()?;
//! let mut rx = [0u8; 8];
//! let mark = ep.drain_mark();
//! let outcome = ep.receive_into(sub_h, mark, &mut rx).abandon_err()?;
//! assert!(matches!(outcome, RxBytesOutcome::Frame(h) if h.payload_len() == Some(2)));
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::attributes::{
    AuthoritySink, EncodingId, MethodAddress, ReplyAddress, RpcPriority, TopicAddress,
    UAttributesRef, UAttributesValidationError, UMessageType, UPriority,
};
use crate::frame::{
    DrainMark, FrameMeta, FrameMetaRef, RouteDirection, RouteHandle, RouteSetup, RouteSpec,
    RxHeader, WireFormatId,
};
use crate::loan::{
    publish_ref_with, receive_with_policy, refusal_status, writer_format_mismatch, AcquiredOutcome,
    LoanReader, LoanWriter, PublishFailure, ReadPolicy, ReceiveFailure, ReceiveFault,
    ReceiveOutcome, SliceWriter, WireWriter,
};
use crate::status::{UCode, UStatusCode};
use crate::time::{Entropy62, EpochMs, TtlMs};
use crate::transport::{
    copy_into, CommitRefused, Exposure, ReturnRefused, RxPoll, SettledCommitError,
    UZeroCopyRefSubmit, UZeroCopyTransportCore,
};
use crate::uuid::{UuidError, UuidIssuer, UUID};
use crate::wire::{decode_into_checked, USerializedWireCore};

/// Per-message overrides for [`McuEndpoint::send_bytes_opts`] (`Copy`, zero mutable borrows).
///
/// Replaces stateful `&mut`-holding builder operations with a plain value type so
/// callers can construct reusable option presets even in `const` contexts.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct SendOpts<'a> {
    ttl: Option<TtlMs>,
    priority: Option<UPriority>,
    traceparent: Option<&'a [u8]>,
}

impl<'a> SendOpts<'a> {
    /// Empty overrides (inherits the handle's defaults and attaches no traceparent).
    pub const fn new() -> Self {
        Self {
            ttl: None,
            priority: None,
            traceparent: None,
        }
    }

    /// Override the message time to live with a validated positive [`TtlMs`].
    #[must_use = "use the updated send options"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        self.ttl = Some(ttl);
        self
    }

    /// Override the message priority class.
    #[must_use = "use the updated send options"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        self.priority = Some(priority);
        self
    }

    /// Attach a borrowed W3C traceparent to the message.
    #[must_use = "use the updated send options"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        self.traceparent = Some(traceparent);
        self
    }
}

/// Role-bound Publish handle (`Copy`, zero const generics, zero mutable borrows).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct Publisher<'a> {
    route: RouteHandle,
    topic: TopicAddress<'a>,
    sink: Option<AuthoritySink<'a>>,
    encoding: EncodingId,
    format: WireFormatId,
    default_ttl: Option<TtlMs>,
    default_priority: UPriority,
}

impl<'a> Publisher<'a> {
    /// Bind an already-prepared route handle to a Publish role.
    pub const fn from_route(
        route: RouteHandle,
        topic: TopicAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
    ) -> Self {
        Self {
            route,
            topic,
            sink: None,
            encoding,
            format,
            default_ttl: None,
            default_priority: UPriority::CS1,
        }
    }

    /// Return a copy of this handle with an authority-only sink restriction.
    #[must_use = "use the updated publisher handle"]
    pub const fn with_authority_sink(mut self, sink: AuthoritySink<'a>) -> Self {
        self.sink = Some(sink);
        self
    }

    /// Return a copy of this handle with a validated positive default [`TtlMs`].
    #[must_use = "use the updated publisher handle"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        self.default_ttl = Some(ttl);
        self
    }

    /// Return a copy of this handle with a default priority class.
    #[must_use = "use the updated publisher handle"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        self.default_priority = priority;
        self
    }

    /// Underlying transport route handle.
    pub const fn route(self) -> RouteHandle {
        self.route
    }

    /// Payload encoding attached to present payloads.
    pub const fn encoding(self) -> EncodingId {
        self.encoding
    }

    /// Wire format bound to this route.
    pub const fn wire_format(self) -> WireFormatId {
        self.format
    }
}

/// Role-bound Notification handle (`TopicAddress` -> `ReplyAddress`, `Copy`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct Notifier<'a> {
    route: RouteHandle,
    topic: TopicAddress<'a>,
    sink: ReplyAddress<'a>,
    encoding: EncodingId,
    format: WireFormatId,
    default_ttl: Option<TtlMs>,
    default_priority: UPriority,
}

impl<'a> Notifier<'a> {
    /// Bind an already-prepared route handle to a Notification role.
    pub const fn from_route(
        route: RouteHandle,
        topic: TopicAddress<'a>,
        sink: ReplyAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
    ) -> Self {
        Self {
            route,
            topic,
            sink,
            encoding,
            format,
            default_ttl: None,
            default_priority: UPriority::CS1,
        }
    }

    /// Return a copy of this handle with a validated positive default [`TtlMs`].
    #[must_use = "use the updated notifier handle"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        self.default_ttl = Some(ttl);
        self
    }

    /// Return a copy of this handle with a default priority class.
    #[must_use = "use the updated notifier handle"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        self.default_priority = priority;
        self
    }

    /// Underlying transport route handle.
    pub const fn route(self) -> RouteHandle {
        self.route
    }
}

/// Role-bound Subscribe handle (`Copy`, zero lifetimes, zero const generics).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct Subscriber {
    route: RouteHandle,
    expected_encoding: Option<EncodingId>,
    format: WireFormatId,
}

impl Subscriber {
    /// Bind an already-prepared route handle to a Subscriber role.
    pub const fn from_route(
        route: RouteHandle,
        expected_encoding: Option<EncodingId>,
        format: WireFormatId,
    ) -> Self {
        Self {
            route,
            expected_encoding,
            format,
        }
    }

    /// Underlying transport route handle.
    pub const fn route(self) -> RouteHandle {
        self.route
    }

    /// Expected payload encoding, if enforced on receive.
    #[must_use]
    pub const fn expected_encoding(self) -> Option<EncodingId> {
        self.expected_encoding
    }

    /// Wire format expected on received frames.
    pub const fn wire_format(self) -> WireFormatId {
        self.format
    }

    fn filter(self) -> RxFilter {
        RxFilter {
            kind: None,
            encoding: self.expected_encoding,
            format: self.format,
        }
    }
}

/// Role-bound RPC Server handle (`Copy`): pairs request RX and response TX routes
/// with typed [`MethodAddress`] and [`ReplyAddress`] witnesses.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct RpcServer<'a> {
    req_route: RouteHandle,
    resp_route: RouteHandle,
    method: MethodAddress<'a>,
    caller: ReplyAddress<'a>,
    encoding: EncodingId,
    format: WireFormatId,
}

impl<'a> RpcServer<'a> {
    /// Bind already-prepared request and response routes to an RPC Server role.
    pub const fn from_routes(
        routes: (RouteHandle, RouteHandle),
        method: MethodAddress<'a>,
        caller: ReplyAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
    ) -> Self {
        Self {
            req_route: routes.0,
            resp_route: routes.1,
            method,
            caller,
            encoding,
            format,
        }
    }

    /// Request receive route (`caller -> method`).
    pub const fn req_route(self) -> RouteHandle {
        self.req_route
    }

    /// Response transmit route (`method -> caller`).
    pub const fn resp_route(self) -> RouteHandle {
        self.resp_route
    }

    /// Method address served by this responder.
    pub const fn method(self) -> MethodAddress<'a> {
        self.method
    }

    /// Caller reply address paired with this responder.
    pub const fn caller(self) -> ReplyAddress<'a> {
        self.caller
    }
}

/// Role-bound RPC Client handle (`Copy`): symmetric `(req_route, resp_route)` pair.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct RpcClient<'a> {
    req_route: RouteHandle,
    resp_route: RouteHandle,
    caller: ReplyAddress<'a>,
    method: MethodAddress<'a>,
    encoding: EncodingId,
    format: WireFormatId,
    default_ttl: TtlMs,
    default_priority: RpcPriority,
}

impl<'a> RpcClient<'a> {
    /// Bind already-prepared request and response routes to an RPC Client role
    /// (default TTL [`TtlMs::SEC_1`], default priority [`RpcPriority::CS4`]).
    pub const fn from_routes(
        routes: (RouteHandle, RouteHandle),
        caller: ReplyAddress<'a>,
        method: MethodAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
    ) -> Self {
        Self {
            req_route: routes.0,
            resp_route: routes.1,
            caller,
            method,
            encoding,
            format,
            default_ttl: TtlMs::SEC_1,
            default_priority: RpcPriority::CS4,
        }
    }

    /// Return a copy of this client handle with a validated positive default [`TtlMs`].
    #[must_use = "use the updated RPC client handle"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        self.default_ttl = ttl;
        self
    }

    /// Return a copy of this client handle with an RPC-eligible priority (`CS4..=CS6`).
    #[must_use = "use the updated RPC client handle"]
    pub const fn with_priority(mut self, priority: RpcPriority) -> Self {
        self.default_priority = priority;
        self
    }

    /// Request transmit route (`caller -> method`).
    pub const fn req_route(self) -> RouteHandle {
        self.req_route
    }

    /// Response receive route (`method -> caller`).
    pub const fn resp_route(self) -> RouteHandle {
        self.resp_route
    }
}

/// Move-only unified outbound messaging refusal preserving retained slot custody.
#[must_use = "handle the send refusal and recover any retained reservation"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum MessagingError {
    /// Monotonic UUIDv7 issuance failed.
    Uuid(UuidError),
    /// Header construction or validation failed.
    Header(UAttributesValidationError),
    /// Frame metadata description or wire-format check failed.
    Frame(UStatusCode),
    /// Transport reservation, write/abort, or commit failed.
    Transport(PublishFailure),
}

impl MessagingError {
    /// Representative nonzero status code for this failure.
    pub const fn status(&self) -> UStatusCode {
        match self {
            MessagingError::Uuid(_) => UStatusCode::UNAVAILABLE,
            MessagingError::Header(_) => UStatusCode::INVALID_ARGUMENT,
            MessagingError::Frame(code) => refusal_status(*code),
            MessagingError::Transport(failure) => failure.status(),
        }
    }

    /// Whether any receiver may have observed the frame.
    pub const fn exposure(&self) -> Exposure {
        match self {
            MessagingError::Transport(failure) => failure.exposure(),
            _ => Exposure::NotExposed,
        }
    }

    /// Convert into a settled error only when no reservation custody remains.
    ///
    /// # Errors
    ///
    /// Returns `Err(self)` intact if any live reservation remains attached.
    #[must_use = "recover any retained reservation on Err"]
    pub fn into_settled(self) -> Result<SettledCommitError, Self> {
        match self {
            MessagingError::Transport(failure) => match failure.into_settled() {
                Ok(settled) => Ok(settled),
                Err(still_held) => Err(MessagingError::Transport(still_held)),
            },
            other => Ok(SettledCommitError::not_exposed(other.status())),
        }
    }
}

/// Outcome of a zero-boilerplate receive when no unreturned lease custody remains.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum RxBytesOutcome {
    /// One frame was received, checked, and copied or decoded; the loan was returned.
    Frame(RxHeader),
    /// No frame was queued below the drain mark.
    Empty,
    /// The polling budget ran out.
    WorkLimit,
    /// Polling, access, format/encoding validation, or decode failed; any loan was returned.
    Failed(ReceiveFault),
}

/// Move-only RPC server refusal unifying receive-return and response-send failures.
#[must_use = "handle the RPC refusal and recover any retained lease or reservation"]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum RpcServeError {
    /// Returning an acquired request loan was refused.
    Receive(ReceiveFailure),
    /// Sending the RPC response failed.
    Send(MessagingError),
}

#[derive(Copy, Clone)]
struct RxFilter {
    kind: Option<UMessageType>,
    encoding: Option<EncodingId>,
    format: WireFormatId,
}

impl<R: LoanReader> ReadPolicy<R> for RxFilter {
    fn read(
        &self,
        reader: &mut R,
        metadata: &FrameMetaRef<'_>,
        payload: Option<&[u8]>,
    ) -> Result<(), UStatusCode> {
        if !check_rx_filter(RxHeader::from_meta_ref(metadata), *self) {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        reader.read(metadata, payload)
    }
}

fn check_rx_filter(header: RxHeader, filter: RxFilter) -> bool {
    if header.wire_format() != filter.format {
        return false;
    }
    if let Some(expected_kind) = filter.kind {
        match header.kind() {
            Some(actual) if actual == expected_kind => {}
            _ => return false,
        }
    }
    if let Some(expected_enc) = filter.encoding {
        match header.encoding() {
            Some(actual) if actual == expected_enc => {}
            _ => return false,
        }
    }
    true
}

fn validate_rx_loan<'a, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&'a [u8]>, UStatusCode>,
    filter: RxFilter,
) -> Result<(RxHeader, Option<&'a [u8]>), AcquiredOutcome> {
    let header_meta = match metadata {
        Ok(m) => m,
        Err(refusal) => {
            return Err(AcquiredOutcome::AccessFailed(
                CommitRefused::not_exposed(refusal).status(),
            ));
        }
    };
    let bytes = match payload {
        Ok(b) => b,
        Err(refusal) => {
            return Err(AcquiredOutcome::AccessFailed(
                CommitRefused::not_exposed(refusal).status(),
            ));
        }
    };
    if !header_meta.describes(bytes) {
        return Err(AcquiredOutcome::AccessFailed(UStatusCode::INTERNAL));
    }
    let summary = RxHeader::from_meta(header_meta);
    if !check_rx_filter(summary, filter) {
        return Err(AcquiredOutcome::ReaderFailed(UStatusCode::INVALID_ARGUMENT));
    }
    Ok((summary, bytes))
}

fn finish_rx_bytes_return(
    returned: Result<(), ReturnRefused>,
    outcome: AcquiredOutcome,
    header: RxHeader,
) -> Result<RxBytesOutcome, ReceiveFailure> {
    match returned {
        Ok(()) => match outcome {
            AcquiredOutcome::Frame => Ok(RxBytesOutcome::Frame(header)),
            AcquiredOutcome::AccessFailed(code) => {
                Ok(RxBytesOutcome::Failed(ReceiveFault::Access(code)))
            }
            AcquiredOutcome::ReaderFailed(code) => {
                Ok(RxBytesOutcome::Failed(ReceiveFault::Reader(code)))
            }
        },
        Err(return_refused) => Err(ReceiveFailure::new(outcome, return_refused)),
    }
}

#[inline(never)]
fn inspect_copy_loan<const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
    filter: RxFilter,
    out: &mut [u8],
) -> (AcquiredOutcome, RxHeader) {
    let (summary, bytes) = match validate_rx_loan(metadata, payload, filter) {
        Ok(pair) => pair,
        Err(outcome) => return (outcome, RxHeader::EMPTY),
    };
    if let Some(slice) = bytes {
        if !copy_into(out, 0, slice) {
            return (
                AcquiredOutcome::ReaderFailed(UStatusCode::RESOURCE_EXHAUSTED),
                RxHeader::EMPTY,
            );
        }
    }
    (AcquiredOutcome::Frame, summary)
}

#[inline(never)]
fn inspect_wire_loan<W: USerializedWireCore, const TOKEN_CAP: usize, const TRACE_CAP: usize>(
    metadata: Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode>,
    payload: Result<Option<&[u8]>, UStatusCode>,
    filter: RxFilter,
    codec: &W,
    out: &mut W::Message,
) -> (AcquiredOutcome, RxHeader) {
    let (summary, bytes) = match validate_rx_loan(metadata, payload, filter) {
        Ok(pair) => pair,
        Err(outcome) => return (outcome, RxHeader::EMPTY),
    };
    if codec.wire_format() != filter.format {
        return (
            AcquiredOutcome::ReaderFailed(UStatusCode::INVALID_ARGUMENT),
            RxHeader::EMPTY,
        );
    }
    let slice = match bytes {
        Some(slice) => slice,
        None => {
            return (
                AcquiredOutcome::ReaderFailed(UStatusCode::INVALID_ARGUMENT),
                RxHeader::EMPTY,
            );
        }
    };
    match decode_into_checked(codec, summary.wire_format(), slice, out) {
        Ok(()) => (AcquiredOutcome::Frame, summary),
        Err(refusal) => (
            AcquiredOutcome::ReaderFailed(CommitRefused::not_exposed(refusal).status()),
            RxHeader::EMPTY,
        ),
    }
}

fn route_setup_with_direction(
    setup: RouteSetup,
    direction: RouteDirection,
) -> Result<RouteSetup, UStatusCode> {
    let mut updated = match RouteSetup::new(
        setup.path(),
        direction,
        setup.align(),
        setup.max_payload_len(),
    ) {
        Ok(s) => s.with_sizing(setup.sizing()),
        Err(code) => return Err(code),
    };
    if let Some(meta_len) = setup.max_metadata_len() {
        updated = updated.with_max_metadata_len(meta_len);
    }
    Ok(updated)
}

/// Owns a bare-metal transport core and monotonic [`UuidIssuer`] (zero heap, `.bss`-placeable).
///
/// Construct directly via struct literal (`McuEndpoint { transport, issuer }`) — including in
/// `const` and `static` `.bss` items — and pair one `McuEndpoint` with any number of `Copy`
/// role handles ([`Publisher`], [`Notifier`], [`Subscriber`], [`RpcServer`], [`RpcClient`]) on
/// the same bus.
#[must_use]
#[cfg_attr(not(charon), derive(Debug))]
pub struct McuEndpoint<T, const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    /// Underlying bare-metal zero-copy transport core.
    pub transport: T,
    /// Monotonic UUIDv7 issuer bound to this endpoint.
    pub issuer: UuidIssuer,
}

impl<T, const TOKEN_CAP: usize, const TRACE_CAP: usize> McuEndpoint<T, TOKEN_CAP, TRACE_CAP> {
    /// Borrow the underlying transport core.
    #[must_use]
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutably borrow the underlying transport core.
    #[must_use]
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Borrow the monotonic UUID issuer.
    #[must_use = "borrows the monotonic UUID issuer"]
    pub const fn issuer(&self) -> &UuidIssuer {
        &self.issuer
    }

    /// Mutably borrow the monotonic UUID issuer.
    #[must_use = "borrows the monotonic UUID issuer"]
    pub fn issuer_mut(&mut self) -> &mut UuidIssuer {
        &mut self.issuer
    }
}

impl<T, const TOKEN_CAP: usize, const TRACE_CAP: usize> McuEndpoint<T, TOKEN_CAP, TRACE_CAP>
where
    T: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>,
{
    /// Take a drain mark on the underlying transport.
    pub fn drain_mark(&self) -> DrainMark {
        self.transport.loan_drain_mark()
    }

    /// Receive using a custom zero-copy [`LoanReader`] on `sub`.
    ///
    /// Rejects frames failing [`Subscriber::wire_format`] or
    /// [`Subscriber::expected_encoding`] with [`ReceiveFault::Reader`]
    /// (`INVALID_ARGUMENT`) before invoking `reader`.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] if returning an acquired lease is refused.
    #[must_use = "handle return refusal before handling the receive outcome"]
    pub fn receive_with<R: LoanReader>(
        &mut self,
        sub: Subscriber,
        mark: DrainMark,
        reader: &mut R,
    ) -> Result<ReceiveOutcome, ReceiveFailure> {
        receive_with_policy(&mut self.transport, sub.route, mark, &sub.filter(), reader)
    }

    #[inline(never)]
    fn receive_copy_checked(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
        filter: RxFilter,
        out: &mut [u8],
    ) -> Result<RxBytesOutcome, ReceiveFailure> {
        let rx = match self.transport.try_receive_loan(route, mark) {
            Ok(RxPoll::Frame(rx)) => rx,
            Ok(RxPoll::Empty) => return Ok(RxBytesOutcome::Empty),
            Ok(RxPoll::WorkLimit) => return Ok(RxBytesOutcome::WorkLimit),
            Err(refusal) => {
                return Ok(RxBytesOutcome::Failed(ReceiveFault::Poll(
                    CommitRefused::not_exposed(refusal).status(),
                )));
            }
        };
        let (outcome, header) = inspect_copy_loan(
            self.transport.lease_meta(&rx),
            self.transport.view(&rx),
            filter,
            out,
        );
        finish_rx_bytes_return(self.transport.return_loan(rx), outcome, header)
    }

    /// Receive the oldest frame on `sub`, validate format/encoding, copy any payload into `out`,
    /// return the loan, and return a compact `60`-byte [`RxHeader`].
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] if returning an acquired lease is refused.
    #[inline(never)]
    #[must_use = "handle return refusal before handling the received frame"]
    pub fn receive_into(
        &mut self,
        sub: Subscriber,
        mark: DrainMark,
        out: &mut [u8],
    ) -> Result<RxBytesOutcome, ReceiveFailure> {
        self.receive_copy_checked(sub.route, mark, sub.filter(), out)
    }

    /// Receive and decode a frame in place from the loaned slot via [`USerializedWireCore`],
    /// returning the loan and a compact `60`-byte [`RxHeader`].
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] if returning an acquired lease is refused.
    #[inline(never)]
    #[must_use = "handle return refusal before handling the decoded frame"]
    pub fn receive_wire_into<W: USerializedWireCore>(
        &mut self,
        sub: Subscriber,
        mark: DrainMark,
        codec: &W,
        out: &mut W::Message,
    ) -> Result<RxBytesOutcome, ReceiveFailure> {
        let rx = match self.transport.try_receive_loan(sub.route, mark) {
            Ok(RxPoll::Frame(rx)) => rx,
            Ok(RxPoll::Empty) => return Ok(RxBytesOutcome::Empty),
            Ok(RxPoll::WorkLimit) => return Ok(RxBytesOutcome::WorkLimit),
            Err(refusal) => {
                return Ok(RxBytesOutcome::Failed(ReceiveFault::Poll(
                    CommitRefused::not_exposed(refusal).status(),
                )));
            }
        };
        let (outcome, header) = inspect_wire_loan(
            self.transport.lease_meta(&rx),
            self.transport.view(&rx),
            sub.filter(),
            codec,
            out,
        );
        finish_rx_bytes_return(self.transport.return_loan(rx), outcome, header)
    }

    /// Poll an RPC request on `rpc`, validating request kind and format, copying payload bytes
    /// into `out`, and returning the loan before the caller handles the request.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] if returning an acquired request lease is refused.
    #[inline(never)]
    #[must_use = "handle return refusal before handling the RPC request"]
    pub fn poll_request(
        &mut self,
        rpc: RpcServer<'_>,
        mark: DrainMark,
        out: &mut [u8],
    ) -> Result<RxBytesOutcome, ReceiveFailure> {
        let filter = RxFilter {
            kind: Some(UMessageType::Request),
            encoding: None,
            format: rpc.format,
        };
        self.receive_copy_checked(rpc.req_route, mark, filter, out)
    }

    /// Poll an RPC response on `rpc`, validating response kind and format and copying payload
    /// bytes into `out`.
    ///
    /// # Errors
    ///
    /// [`ReceiveFailure`] if returning an acquired response lease is refused.
    #[inline(never)]
    #[must_use = "handle return refusal before handling the RPC response"]
    pub fn poll_response(
        &mut self,
        rpc: RpcClient<'_>,
        mark: DrainMark,
        out: &mut [u8],
    ) -> Result<RxBytesOutcome, ReceiveFailure> {
        let filter = RxFilter {
            kind: Some(UMessageType::Response),
            encoding: None,
            format: rpc.format,
        };
        self.receive_copy_checked(rpc.resp_route, mark, filter, out)
    }
}

impl<T, const TOKEN_CAP: usize, const TRACE_CAP: usize> McuEndpoint<T, TOKEN_CAP, TRACE_CAP>
where
    T: UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP> + UZeroCopyRefSubmit,
{
    /// Prepare a route and return a `Copy` [`Publisher`] handle without allocating [`FrameMeta`].
    ///
    /// # Errors
    ///
    /// Transport route admission refusal.
    #[inline(never)]
    #[must_use = "handle publisher route preparation failure"]
    pub fn open_publisher<'a>(
        &mut self,
        topic: TopicAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
        setup: RouteSetup,
    ) -> Result<Publisher<'a>, UStatusCode> {
        let metadata = RouteSpec::new(topic.uri(), None, format).as_frame_meta_ref();
        match self.transport.prepare_loan_route_ref(&metadata, setup) {
            Ok(route) => Ok(Publisher::from_route(route, topic, encoding, format)),
            Err(code) => Err(refusal_status(code)),
        }
    }

    /// Prepare a route and return a `Copy` [`Notifier`] handle.
    ///
    /// # Errors
    ///
    /// Transport route admission refusal.
    #[inline(never)]
    #[must_use = "handle notifier route preparation failure"]
    pub fn open_notifier<'a>(
        &mut self,
        topic: TopicAddress<'a>,
        sink: ReplyAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
        setup: RouteSetup,
    ) -> Result<Notifier<'a>, UStatusCode> {
        let metadata = RouteSpec::new(topic.uri(), Some(sink.uri()), format).as_frame_meta_ref();
        match self.transport.prepare_loan_route_ref(&metadata, setup) {
            Ok(route) => Ok(Notifier::from_route(route, topic, sink, encoding, format)),
            Err(code) => Err(refusal_status(code)),
        }
    }

    /// Prepare a route from [`RouteSpec`] and return a `Copy` [`Subscriber`] handle.
    ///
    /// # Errors
    ///
    /// Transport route admission refusal.
    #[inline(never)]
    #[must_use = "handle subscriber route preparation failure"]
    pub fn open_subscriber(
        &mut self,
        spec: RouteSpec<'_>,
        expected_encoding: Option<EncodingId>,
        setup: RouteSetup,
    ) -> Result<Subscriber, UStatusCode> {
        let metadata = spec.as_frame_meta_ref();
        match self.transport.prepare_loan_route_ref(&metadata, setup) {
            Ok(route) => Ok(Subscriber::from_route(
                route,
                expected_encoding,
                spec.format,
            )),
            Err(code) => Err(refusal_status(code)),
        }
    }

    fn open_rpc_routes(
        &mut self,
        caller: ReplyAddress<'_>,
        method: MethodAddress<'_>,
        format: WireFormatId,
        setup: RouteSetup,
        server_side: bool,
    ) -> Result<(RouteHandle, RouteHandle), UStatusCode> {
        let (req_dir, resp_dir) = match setup.direction() {
            RouteDirection::Bidirectional => {
                (RouteDirection::Bidirectional, RouteDirection::Bidirectional)
            }
            _ if server_side => (RouteDirection::ReceiveOnly, RouteDirection::SendOnly),
            _ => (RouteDirection::SendOnly, RouteDirection::ReceiveOnly),
        };
        let req_setup = match route_setup_with_direction(setup, req_dir) {
            Ok(s) => s,
            Err(code) => return Err(code),
        };
        let resp_setup = match route_setup_with_direction(setup, resp_dir) {
            Ok(s) => s,
            Err(code) => return Err(code),
        };
        let req_meta = RouteSpec::new(caller.uri(), Some(method.uri()), format).as_frame_meta_ref();
        let req_route = match self.transport.prepare_loan_route_ref(&req_meta, req_setup) {
            Ok(route) => route,
            Err(code) => return Err(refusal_status(code)),
        };
        let resp_meta =
            RouteSpec::new(method.uri(), Some(caller.uri()), format).as_frame_meta_ref();
        match self
            .transport
            .prepare_loan_route_ref(&resp_meta, resp_setup)
        {
            Ok(resp_route) => Ok((req_route, resp_route)),
            Err(code) => {
                let _ = self.transport.close_route(req_route);
                Err(refusal_status(code))
            }
        }
    }

    /// Prepare both request (`caller -> method`) and response (`method -> caller`) routes
    /// atomically, rolling back the request route if preparing the response route fails.
    ///
    /// If `setup.direction()` is [`RouteDirection::Bidirectional`], both routes are opened
    /// bidirectional (for in-process loopback); otherwise request is `ReceiveOnly` and response
    /// is `SendOnly`.
    ///
    /// # Errors
    ///
    /// Transport route admission refusal.
    #[inline(never)]
    #[must_use = "handle RPC server route preparation failure"]
    pub fn open_rpc_server<'a>(
        &mut self,
        method: MethodAddress<'a>,
        caller: ReplyAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
        setup: RouteSetup,
    ) -> Result<RpcServer<'a>, UStatusCode> {
        match self.open_rpc_routes(caller, method, format, setup, true) {
            Ok(routes) => Ok(RpcServer::from_routes(
                routes, method, caller, encoding, format,
            )),
            Err(code) => Err(code),
        }
    }

    /// Prepare both request (`caller -> method`) and response (`method -> caller`) routes
    /// atomically for an RPC client.
    ///
    /// # Errors
    ///
    /// Transport route admission refusal.
    #[inline(never)]
    #[must_use = "handle RPC client route preparation failure"]
    pub fn open_rpc_client<'a>(
        &mut self,
        caller: ReplyAddress<'a>,
        method: MethodAddress<'a>,
        encoding: EncodingId,
        format: WireFormatId,
        setup: RouteSetup,
    ) -> Result<RpcClient<'a>, UStatusCode> {
        match self.open_rpc_routes(caller, method, format, setup, false) {
            Ok(routes) => Ok(RpcClient::from_routes(
                routes, caller, method, encoding, format,
            )),
            Err(code) => Err(code),
        }
    }

    #[inline]
    fn send_frame_writer<W: LoanWriter>(
        &mut self,
        route: RouteHandle,
        header: &UAttributesRef<'_>,
        max_len: usize,
        format: WireFormatId,
        writer: &mut W,
    ) -> Result<(), MessagingError> {
        let metadata = match FrameMetaRef::for_len(header, Some(max_len), format) {
            Ok(m) => m,
            Err(code) => return Err(MessagingError::Frame(code)),
        };
        match publish_ref_with(&mut self.transport, route, &metadata, writer) {
            Ok(()) => Ok(()),
            Err(failure) => Err(MessagingError::Transport(failure)),
        }
    }

    #[inline]
    fn send_frame_empty(
        &mut self,
        route: RouteHandle,
        header: &UAttributesRef<'_>,
        format: WireFormatId,
    ) -> Result<(), MessagingError> {
        let metadata = match FrameMetaRef::for_len(header, None, format) {
            Ok(m) => m,
            Err(code) => return Err(MessagingError::Frame(code)),
        };
        let mut empty_writer = SliceWriter(&[]);
        match publish_ref_with(&mut self.transport, route, &metadata, &mut empty_writer) {
            Ok(()) => Ok(()),
            Err(failure) => Err(MessagingError::Transport(failure)),
        }
    }

    fn build_publish_header<'a>(
        &mut self,
        handle: Publisher<'a>,
        stamp: (EpochMs, Entropy62),
        opts: SendOpts<'a>,
        encoding: Option<EncodingId>,
    ) -> Result<UAttributesRef<'a>, MessagingError> {
        let id = match self.issuer.issue_next(stamp.0, stamp.1) {
            Ok(id) => id,
            Err(err) => return Err(MessagingError::Uuid(err)),
        };
        let mut header = match UAttributesRef::publish(id, handle.topic) {
            Ok(h) => h,
            Err(err) => return Err(MessagingError::Header(err)),
        };
        let priority = match opts.priority {
            Some(v) => v,
            None => handle.default_priority,
        };
        header.priority = priority.to_i32();
        header.ttl = match opts.ttl {
            Some(v) => v.as_millis(),
            None => match handle.default_ttl {
                Some(v) => v.as_millis(),
                None => 0,
            },
        };
        header.sink = match handle.sink {
            Some(sink) => Some(sink.uri()),
            None => None,
        };
        header.traceparent = opts.traceparent;
        header.encoding = encoding;
        Ok(header)
    }

    /// Publish `bytes` on `handle` using per-message [`SendOpts`] overrides.
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn send_bytes_opts<'a>(
        &mut self,
        handle: Publisher<'a>,
        stamp: (EpochMs, Entropy62),
        opts: SendOpts<'a>,
        bytes: &[u8],
    ) -> Result<(), MessagingError> {
        let header = match self.build_publish_header(handle, stamp, opts, Some(handle.encoding)) {
            Ok(h) => h,
            Err(err) => return Err(err),
        };
        let mut writer = SliceWriter(bytes);
        self.send_frame_writer(
            handle.route,
            &header,
            bytes.len(),
            handle.format,
            &mut writer,
        )
    }

    /// Publish `bytes` on `handle` using the handle's default TTL and priority.
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn send_bytes(
        &mut self,
        handle: Publisher<'_>,
        stamp: (EpochMs, Entropy62),
        bytes: &[u8],
    ) -> Result<(), MessagingError> {
        self.send_bytes_opts(handle, stamp, SendOpts::new(), bytes)
    }

    /// Publish an absent-payload event on `handle` (zero encoding, zero payload copy).
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn send_empty(
        &mut self,
        handle: Publisher<'_>,
        stamp: (EpochMs, Entropy62),
    ) -> Result<(), MessagingError> {
        let header = match self.build_publish_header(handle, stamp, SendOpts::new(), None) {
            Ok(h) => h,
            Err(err) => return Err(err),
        };
        self.send_frame_empty(handle.route, &header, handle.format)
    }

    /// Encode `message` directly into a reserved transport slot via [`USerializedWireCore`]
    /// using [`WireWriter`].
    ///
    /// # Errors
    ///
    /// [`MessagingError::Frame`] with [`UCode::InvalidArgument`] if `codec.wire_format()`
    /// disagrees with `handle.wire_format()`, otherwise as [`Self::send_bytes`].
    #[inline(never)]
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn send_wire<W: USerializedWireCore>(
        &mut self,
        handle: Publisher<'_>,
        stamp: (EpochMs, Entropy62),
        max_len: usize,
        codec: &W,
        message: &W::Message,
    ) -> Result<(), MessagingError> {
        let mut writer = WireWriter::new(codec, message);
        self.send_with(handle, stamp, max_len, &mut writer)
    }

    /// Publish a present payload directly into a reserved slot using a custom [`LoanWriter`].
    ///
    /// # Errors
    ///
    /// [`MessagingError::Frame`] with [`UCode::InvalidArgument`] before issuing a UUID if
    /// the writer requires a different format, otherwise as [`Self::send_bytes`].
    #[inline(never)]
    #[must_use = "handle publication failure and recover any retained reservation"]
    pub fn send_with<W: LoanWriter>(
        &mut self,
        handle: Publisher<'_>,
        stamp: (EpochMs, Entropy62),
        max_len: usize,
        writer: &mut W,
    ) -> Result<(), MessagingError> {
        if writer_format_mismatch(writer, handle.format) {
            return Err(MessagingError::Frame(UStatusCode::INVALID_ARGUMENT));
        }
        let header = match self.build_publish_header(
            handle,
            stamp,
            SendOpts::new(),
            Some(handle.encoding),
        ) {
            Ok(h) => h,
            Err(err) => return Err(err),
        };
        self.send_frame_writer(handle.route, &header, max_len, handle.format, writer)
    }

    /// Send a Notification with `bytes` payload on `handle`.
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle notification failure and recover any retained reservation"]
    pub fn notify_bytes(
        &mut self,
        handle: Notifier<'_>,
        stamp: (EpochMs, Entropy62),
        bytes: &[u8],
    ) -> Result<(), MessagingError> {
        let id = match self.issuer.issue_next(stamp.0, stamp.1) {
            Ok(id) => id,
            Err(err) => return Err(MessagingError::Uuid(err)),
        };
        let mut header = match UAttributesRef::notification(id, handle.topic, handle.sink) {
            Ok(h) => h,
            Err(err) => return Err(MessagingError::Header(err)),
        };
        header.priority = handle.default_priority.to_i32();
        header.encoding = Some(handle.encoding);
        header.ttl = match handle.default_ttl {
            Some(ttl) => ttl.as_millis(),
            None => 0,
        };
        let mut writer = SliceWriter(bytes);
        self.send_frame_writer(
            handle.route,
            &header,
            bytes.len(),
            handle.format,
            &mut writer,
        )
    }

    fn build_response_header<'a>(
        &mut self,
        rpc: RpcServer<'a>,
        req: RxHeader,
        stamp: (EpochMs, Entropy62),
        status: UStatusCode,
        encoding: Option<EncodingId>,
    ) -> Result<UAttributesRef<'a>, MessagingError> {
        let id = match self.issuer.issue_next(stamp.0, stamp.1) {
            Ok(id) => id,
            Err(err) => return Err(MessagingError::Uuid(err)),
        };
        let mut header = match UAttributesRef::response_from_header(id, req, rpc.method, rpc.caller)
        {
            Ok(h) => h,
            Err(err) => return Err(MessagingError::Header(err)),
        };
        header.commstatus = Some(status);
        header.encoding = encoding;
        Ok(header)
    }

    /// Send a successful RPC response (`commstatus = OK`) with `bytes` payload answering `req`.
    ///
    /// Derives `source = rpc.method`, `sink = rpc.caller`, `request_id = req.id()`,
    /// `priority = req.priority()`, and `ttl = req.ttl()` automatically.
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle RPC reply failure and recover any retained reservation"]
    pub fn reply_ok(
        &mut self,
        rpc: RpcServer<'_>,
        req: RxHeader,
        stamp: (EpochMs, Entropy62),
        bytes: &[u8],
    ) -> Result<(), MessagingError> {
        let header = match self.build_response_header(
            rpc,
            req,
            stamp,
            UStatusCode::from_code(UCode::Ok),
            Some(rpc.encoding),
        ) {
            Ok(h) => h,
            Err(err) => return Err(err),
        };
        let mut writer = SliceWriter(bytes);
        self.send_frame_writer(
            rpc.resp_route,
            &header,
            bytes.len(),
            rpc.format,
            &mut writer,
        )
    }

    /// Send an absent-payload RPC status response (`commstatus = status`, no encoding) answering `req`.
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle RPC status reply failure and recover any retained reservation"]
    pub fn reply_status(
        &mut self,
        rpc: RpcServer<'_>,
        req: RxHeader,
        stamp: (EpochMs, Entropy62),
        status: UStatusCode,
    ) -> Result<(), MessagingError> {
        let header = match self.build_response_header(rpc, req, stamp, status, None) {
            Ok(h) => h,
            Err(err) => return Err(err),
        };
        self.send_frame_empty(rpc.resp_route, &header, rpc.format)
    }

    /// Send an RPC request with `bytes` payload on `rpc` and return the issued request [`UUID`].
    ///
    /// # Errors
    ///
    /// [`MessagingError`] preserving retained reservation custody on transport refusal.
    #[inline(never)]
    #[must_use = "handle RPC call failure and correlate the returned request UUID"]
    pub fn call_bytes(
        &mut self,
        rpc: RpcClient<'_>,
        stamp: (EpochMs, Entropy62),
        bytes: &[u8],
    ) -> Result<UUID, MessagingError> {
        let id = match self.issuer.issue_next(stamp.0, stamp.1) {
            Ok(id) => id,
            Err(err) => return Err(MessagingError::Uuid(err)),
        };
        let mut header =
            match UAttributesRef::request_typed(id, rpc.caller, rpc.method, rpc.default_ttl) {
                Ok(h) => h,
                Err(err) => return Err(MessagingError::Header(err)),
            };
        header.priority = rpc.default_priority.to_priority().to_i32();
        header.encoding = Some(rpc.encoding);
        let mut writer = SliceWriter(bytes);
        match self.send_frame_writer(rpc.req_route, &header, bytes.len(), rpc.format, &mut writer) {
            Ok(()) => Ok(id),
            Err(err) => Err(err),
        }
    }
}

/// Cold `Display` and `Default` implementations excluded from Charon extraction.
/// Move-only custody carriers (`MessagingError`, `RpcServeError`) intentionally do NOT
/// implement `core::error::Error`.
#[cfg(not(charon))]
mod cold {
    use super::{refusal_status, MessagingError, ReceiveFailure, RpcServeError, SendOpts};
    use core::fmt;

    impl From<ReceiveFailure> for RpcServeError {
        #[inline]
        fn from(error: ReceiveFailure) -> Self {
            RpcServeError::Receive(error)
        }
    }

    impl From<MessagingError> for RpcServeError {
        #[inline]
        fn from(error: MessagingError) -> Self {
            RpcServeError::Send(error)
        }
    }

    impl Default for SendOpts<'_> {
        #[inline]
        fn default() -> Self {
            Self::new()
        }
    }

    impl fmt::Display for MessagingError {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                MessagingError::Uuid(err) => write!(f, "uuid issuance failed: {err}"),
                MessagingError::Header(err) => write!(f, "invalid message header: {err}"),
                MessagingError::Frame(code) => {
                    write!(f, "invalid frame metadata: {}", refusal_status(*code))
                }
                MessagingError::Transport(err) => write!(f, "transport publish failed: {err}"),
            }
        }
    }

    impl fmt::Display for RpcServeError {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                RpcServeError::Receive(err) => write!(f, "rpc receive failed: {err}"),
                RpcServeError::Send(err) => write!(f, "rpc reply failed: {err}"),
            }
        }
    }
}
