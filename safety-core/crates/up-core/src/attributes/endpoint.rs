// SPDX-License-Identifier: Apache-2.0
//! Address roles, kind-specific typed header builders, and headers built from them.
//!
//! `source` and `sink` are both a [`UUri`], and an RPC address pair is easy to
//! write the wrong way round. The constructors and typed header builders below
//! encode each role and message kind in the type system, so swapped addresses
//! and illegal field combinations do not compile.

use super::header::{same_uuid, same_uuid_const};
use super::kind::{is_rpc_priority, UPriority};
use super::validate::{check_publish_sink, UAttributesValidationError};
use super::{EncodingId, UAttributesRef, UMessageType};
use crate::diag::{FaultCode, DOMAIN_ENDPOINT};
use crate::frame::RxHeader;
use crate::status::{RefusalCode, UCode, UStatusCode};
use crate::time::TtlMs;
use crate::uri::{UUri, UUriError};
use crate::uuid::UUID;

/// Why an address cannot take a role (`endpoint`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum EndpointError {
    /// The address is not well formed.
    Malformed(UUriError),
    /// A field is a wildcard, so the address is a filter.
    Wildcard,
    /// The resource is not a topic, `0x8000..=0xFFFE`.
    NotTopic,
    /// The resource is not an RPC method, `1..=0x7FFF`.
    NotMethod,
    /// The resource is not the reply endpoint, `0`.
    NotReply,
}

impl EndpointError {
    /// Canonical [`RefusalCode`] corresponding to this endpoint refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        RefusalCode::INVALID_ARGUMENT
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_ENDPOINT`].
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            EndpointError::Malformed(_) => 1,
            EndpointError::Wildcard => 2,
            EndpointError::NotTopic => 3,
            EndpointError::NotMethod => 4,
            EndpointError::NotReply => 5,
        };
        FaultCode::for_domain_refusal(DOMAIN_ENDPOINT, detail, self.refusal_code())
    }
}

/// The resource interval an endpoint must lie in.
pub(super) enum EndpointRole {
    /// `0x8000..=0xFFFE`.
    Topic,
    /// `1..=0x7FFF`.
    Method,
    /// Resource zero.
    Reply,
}

const fn check_role(address: &UUri, role: &EndpointRole) -> Result<(), EndpointError> {
    match role {
        EndpointRole::Topic => {
            if address.is_event() {
                Ok(())
            } else {
                Err(EndpointError::NotTopic)
            }
        }
        EndpointRole::Method => {
            if address.is_rpc_method() {
                Ok(())
            } else {
                Err(EndpointError::NotMethod)
            }
        }
        EndpointRole::Reply => {
            if address.is_rpc_response() {
                Ok(())
            } else {
                Err(EndpointError::NotReply)
            }
        }
    }
}

/// A well-formed, concrete local address (empty authority) with the right role.
const fn check_local_endpoint(address: &UUri, role: &EndpointRole) -> Result<(), EndpointError> {
    if !address.has_unnamed_authority() {
        return Err(EndpointError::Malformed(UUriError::InvalidAuthority));
    }
    if !address.entity_id().is_valid() {
        return Err(EndpointError::Malformed(UUriError::ZeroInstanceId));
    }
    if !address.is_concrete() {
        return Err(EndpointError::Wildcard);
    }
    check_role(address, role)
}

/// A well-formed, concrete address with the right role (`endpoint`).
pub(super) fn check_endpoint(address: &UUri, role: &EndpointRole) -> Result<(), EndpointError> {
    match address.validate() {
        Ok(()) => {}
        Err(error) => return Err(EndpointError::Malformed(error)),
    }
    if !address.is_concrete() {
        return Err(EndpointError::Wildcard);
    }
    check_role(address, role)
}

/// The address of a topic, resource `0x8000..=0xFFFE`: the source of a Publish
/// or a Notification.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct TopicAddress<'a> {
    address: &'a UUri,
}

impl<'a> TopicAddress<'a> {
    /// Check that `address` is a concrete topic.
    ///
    /// # Errors
    ///
    /// The first of [`EndpointError::Malformed`], [`EndpointError::Wildcard`]
    /// and [`EndpointError::NotTopic`] that applies.
    #[must_use = "handle an address without the topic role"]
    pub fn new(address: &'a UUri) -> Result<Self, EndpointError> {
        match check_endpoint(address, &EndpointRole::Topic) {
            Ok(()) => Ok(TopicAddress { address }),
            Err(error) => Err(error),
        }
    }

    /// Check at compile time or run time that `address` is a concrete local
    /// topic (empty authority, nonzero instance, no wildcards, resource
    /// `0x8000..=0xFFFE`).
    ///
    /// # Errors
    ///
    /// [`EndpointError::Malformed`] for a non-local authority or zero instance,
    /// [`EndpointError::Wildcard`] for any wildcard field, and
    /// [`EndpointError::NotTopic`] when the resource is outside
    /// `0x8000..=0xFFFE`.
    #[must_use = "handle an address without the local topic role"]
    pub const fn local(address: &'a UUri) -> Result<Self, EndpointError> {
        match check_local_endpoint(address, &EndpointRole::Topic) {
            Ok(()) => Ok(TopicAddress { address }),
            Err(error) => Err(error),
        }
    }

    /// The address.
    #[must_use = "returns the address without side effects"]
    pub const fn uri(self) -> &'a UUri {
        self.address
    }
}

/// The address of an RPC method, resource `1..=0x7FFF`: the sink of a Request.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct MethodAddress<'a> {
    address: &'a UUri,
}

impl<'a> MethodAddress<'a> {
    /// Check that `address` is a concrete RPC method.
    ///
    /// # Errors
    ///
    /// The first of [`EndpointError::Malformed`], [`EndpointError::Wildcard`]
    /// and [`EndpointError::NotMethod`] that applies.
    #[must_use = "handle an address without the method role"]
    pub fn new(address: &'a UUri) -> Result<Self, EndpointError> {
        match check_endpoint(address, &EndpointRole::Method) {
            Ok(()) => Ok(MethodAddress { address }),
            Err(error) => Err(error),
        }
    }

    /// Check at compile time or run time that `address` is a concrete local
    /// RPC method (empty authority, nonzero instance, no wildcards, resource
    /// `1..=0x7FFF`).
    ///
    /// # Errors
    ///
    /// [`EndpointError::Malformed`] for a non-local authority or zero instance,
    /// [`EndpointError::Wildcard`] for any wildcard field, and
    /// [`EndpointError::NotMethod`] when the resource is outside `1..=0x7FFF`.
    #[must_use = "handle an address without the local method role"]
    pub const fn local(address: &'a UUri) -> Result<Self, EndpointError> {
        match check_local_endpoint(address, &EndpointRole::Method) {
            Ok(()) => Ok(MethodAddress { address }),
            Err(error) => Err(error),
        }
    }

    /// The address.
    #[must_use = "returns the address without side effects"]
    pub const fn uri(self) -> &'a UUri {
        self.address
    }
}

/// A reply endpoint, resource `0`: the source of a Request, or the sink of a
/// Notification.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct ReplyAddress<'a> {
    address: &'a UUri,
}

impl<'a> ReplyAddress<'a> {
    /// Check that `address` is a concrete reply endpoint.
    ///
    /// # Errors
    ///
    /// The first of [`EndpointError::Malformed`], [`EndpointError::Wildcard`]
    /// and [`EndpointError::NotReply`] that applies.
    #[must_use = "handle an address without the reply role"]
    pub fn new(address: &'a UUri) -> Result<Self, EndpointError> {
        match check_endpoint(address, &EndpointRole::Reply) {
            Ok(()) => Ok(ReplyAddress { address }),
            Err(error) => Err(error),
        }
    }

    /// Check at compile time or run time that `address` is a concrete local
    /// reply endpoint (empty authority, nonzero instance, no wildcards,
    /// resource `0`).
    ///
    /// # Errors
    ///
    /// [`EndpointError::Malformed`] for a non-local authority or zero instance,
    /// [`EndpointError::Wildcard`] for any wildcard field, and
    /// [`EndpointError::NotReply`] when the resource is not `0`.
    #[must_use = "handle an address without the local reply role"]
    pub const fn local(address: &'a UUri) -> Result<Self, EndpointError> {
        match check_local_endpoint(address, &EndpointRole::Reply) {
            Ok(()) => Ok(ReplyAddress { address }),
            Err(error) => Err(error),
        }
    }

    /// The address.
    #[must_use = "returns the address without side effects"]
    pub const fn uri(self) -> &'a UUri {
        self.address
    }
}

/// A validated authority-only Publish sink (`//authority/FFFF/FFFF/FF/FFFF`).
///
/// Prevents passing a concrete endpoint URI as a Publish sink.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct AuthoritySink<'a> {
    address: &'a UUri,
}

impl<'a> AuthoritySink<'a> {
    /// Check that `address` names one non-wildcard authority with wildcard entity,
    /// version, and resource fields.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidSink`] if the URI is malformed, or
    /// [`UAttributesValidationError::SinkNotAuthorityOnly`] otherwise.
    #[must_use = "handle an address that is not an authority-only publish sink"]
    pub fn new(address: &'a UUri) -> Result<Self, UAttributesValidationError> {
        match check_publish_sink(address) {
            Ok(()) => Ok(AuthoritySink { address }),
            Err(error) => Err(error),
        }
    }

    /// The validated authority-only URI.
    #[must_use = "returns the address without side effects"]
    pub const fn uri(self) -> &'a UUri {
        self.address
    }
}

/// RPC-eligible priority classes (`CS4`, `CS5`, `CS6`).
///
/// Using this type on [`RequestHeader`] and [`crate::messaging::RpcClient`] makes
/// sub-`CS4` RPC priorities a compile-time error.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub enum RpcPriority {
    /// Default RPC floor (`CS4`, number `5`).
    CS4,
    /// Important RPC traffic (`CS5`, number `6`).
    CS5,
    /// Highest RPC priority (`CS6`, number `7`).
    CS6,
}

impl RpcPriority {
    /// Convert into the open [`UPriority`] enum.
    pub const fn to_priority(self) -> UPriority {
        match self {
            RpcPriority::CS4 => UPriority::CS4,
            RpcPriority::CS5 => UPriority::CS5,
            RpcPriority::CS6 => UPriority::CS6,
        }
    }

    /// Convert into the signed priority number (`5..=7`).
    #[must_use]
    pub const fn to_i32(self) -> i32 {
        self.to_priority().to_i32()
    }

    /// Narrow a [`UPriority`] if it is RPC-eligible (`CS4..=CS6`).
    #[must_use]
    pub const fn from_priority(priority: UPriority) -> Option<Self> {
        match priority {
            UPriority::CS4 => Some(RpcPriority::CS4),
            UPriority::CS5 => Some(RpcPriority::CS5),
            UPriority::CS6 => Some(RpcPriority::CS6),
            _ => None,
        }
    }
}

impl<'a> UAttributesRef<'a> {
    /// A Publish header from `source`. Set `encoding` before attaching a
    /// payload.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol
    /// UUID.
    #[must_use = "handle an identifier that is not a uProtocol UUID"]
    pub const fn publish(
        id: UUID,
        source: TopicAddress<'a>,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        if !id.is_uprotocol() {
            return Err(UAttributesValidationError::InvalidId);
        }
        Ok(UAttributesRef {
            kind: Some(UMessageType::Publish),
            id: Some(id),
            source: Some(source.address),
            ..UAttributesRef::empty()
        })
    }

    /// A Notification header from the topic `source` to `sink`. Set `encoding`
    /// before attaching a payload.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol
    /// UUID.
    #[must_use = "handle an identifier that is not a uProtocol UUID"]
    pub const fn notification(
        id: UUID,
        source: TopicAddress<'a>,
        sink: ReplyAddress<'a>,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        if !id.is_uprotocol() {
            return Err(UAttributesValidationError::InvalidId);
        }
        Ok(UAttributesRef {
            kind: Some(UMessageType::Notification),
            id: Some(id),
            source: Some(source.address),
            sink: Some(sink.address),
            ..UAttributesRef::empty()
        })
    }

    /// A Request header from the caller's reply address `source` to the method
    /// `sink`, with priority CS4 and `ttl_ms` milliseconds to live. Set `token`,
    /// `permission_level`, `priority` and `encoding` as needed.
    ///
    /// ```
    /// use up_core::{MethodAddress, ReplyAddress, UAttributesRef, UStatusCode, UUri, UUID};
    ///
    /// let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    /// let caller: UUri = "/A/1/1/0".parse()?;
    /// let method: UUri = "//vehicle-1/B/1/1/7".parse()?;
    /// let (source, sink) = (ReplyAddress::new(&caller)?, MethodAddress::new(&method)?);
    ///
    /// let mut header = UAttributesRef::request(id, source, sink, 1_000)?;
    /// header.token = Some(b"credential");
    /// assert_eq!(header.validate(false), Ok(()));
    /// # Ok::<(), UStatusCode>(())
    /// ```
    ///
    /// Swapping the addresses does not compile:
    ///
    /// ```compile_fail,E0308
    /// use up_core::attributes::{MethodAddress, ReplyAddress, UAttributesRef};
    /// # use up_core::UUID;
    /// fn swapped(id: UUID, source: ReplyAddress<'_>, sink: MethodAddress<'_>) {
    ///     let _ = UAttributesRef::request(id, sink, source, 1_000);
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::MissingTtl`] if `ttl_ms` is zero,
    /// otherwise [`UAttributesValidationError::InvalidId`] if `id` is not a
    /// uProtocol UUID.
    #[must_use = "handle a zero time to live or an invalid identifier"]
    pub const fn request(
        id: UUID,
        source: ReplyAddress<'a>,
        sink: MethodAddress<'a>,
        ttl_ms: u32,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        if ttl_ms == 0 {
            return Err(UAttributesValidationError::MissingTtl);
        }
        if !id.is_uprotocol() {
            return Err(UAttributesValidationError::InvalidId);
        }
        Ok(UAttributesRef {
            kind: Some(UMessageType::Request),
            id: Some(id),
            source: Some(source.address),
            sink: Some(sink.address),
            priority: UPriority::originate(None).to_i32(),
            ttl: ttl_ms,
            ..UAttributesRef::empty()
        })
    }

    /// A Request header using a validated positive [`TtlMs`], eliminating zero
    /// TTL and unit ambiguity at compile time.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol
    /// UUID.
    #[must_use = "handle an invalid identifier"]
    pub const fn request_typed(
        id: UUID,
        source: ReplyAddress<'a>,
        sink: MethodAddress<'a>,
        ttl: TtlMs,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        Self::request(id, source, sink, ttl.as_millis())
    }

    /// The Response header to `request`, with its own distinct `id`. It takes the
    /// reversed addresses, the correlation identifier, the priority and the time
    /// to live from the request (`Rpc.providerReply`), so none of them can be
    /// mixed up. Set `commstatus`, and `encoding` before attaching a payload.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::NotRequest`] if `request` is of another
    /// type, otherwise the first rule that `request` breaks, otherwise
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol
    /// UUID or equals `request.id`.
    #[must_use = "handle a header that is not a valid request"]
    pub fn response(
        id: UUID,
        request: &UAttributesRef<'a>,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        match request.kind {
            Some(UMessageType::Request) => {}
            _ => return Err(UAttributesValidationError::NotRequest),
        }
        match request.validate(request.encoding.is_some()) {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        if !id.is_uprotocol() || same_uuid(Some(id), request.id) {
            return Err(UAttributesValidationError::InvalidId);
        }
        Ok(UAttributesRef {
            kind: Some(UMessageType::Response),
            id: Some(id),
            source: request.sink,
            sink: request.source,
            priority: request.priority,
            ttl: request.ttl,
            request_id: request.id,
            ..UAttributesRef::empty()
        })
    }

    /// Build a Response header answering `request` with `id` (argument-ordered alias of
    /// [`Self::response`]).
    ///
    /// # Errors
    ///
    /// As for [`Self::response`].
    #[must_use = "handle a header that is not a valid request"]
    pub fn response_to(
        request: &UAttributesRef<'a>,
        id: UUID,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        Self::response(id, request)
    }

    /// Build a Response header from a compact `Copy` [`RxHeader`] and route-bound
    /// `(method, caller)` addresses without borrowing the transport or re-scanning URIs.
    ///
    /// Rejects a response `id` that is not a uProtocol UUIDv7 or that equals the
    /// correlated request's identifier.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::NotRequest`], [`UAttributesValidationError::PriorityBelowRpc`],
    /// [`UAttributesValidationError::MissingTtl`], [`UAttributesValidationError::MissingRequestId`],
    /// [`UAttributesValidationError::InvalidRequestId`], or [`UAttributesValidationError::InvalidId`].
    #[must_use = "handle an invalid received request header or response UUID"]
    pub const fn response_from_header(
        id: UUID,
        request: RxHeader,
        method: MethodAddress<'a>,
        caller: ReplyAddress<'a>,
    ) -> Result<UAttributesRef<'a>, UAttributesValidationError> {
        match request.kind() {
            Some(UMessageType::Request) => {}
            _ => return Err(UAttributesValidationError::NotRequest),
        }
        if !is_rpc_priority(request.priority()) {
            return Err(UAttributesValidationError::PriorityBelowRpc);
        }
        if request.ttl() == 0 {
            return Err(UAttributesValidationError::MissingTtl);
        }
        let req_id = match request.id() {
            Some(req_uuid) => {
                if req_uuid.is_uprotocol() {
                    req_uuid
                } else {
                    return Err(UAttributesValidationError::InvalidRequestId);
                }
            }
            None => return Err(UAttributesValidationError::MissingRequestId),
        };
        if !id.is_uprotocol() || same_uuid_const(id, req_id) {
            return Err(UAttributesValidationError::InvalidId);
        }
        Ok(UAttributesRef {
            kind: Some(UMessageType::Response),
            id: Some(id),
            source: Some(method.address),
            sink: Some(caller.address),
            priority: request.priority(),
            ttl: request.ttl(),
            request_id: Some(req_id),
            ..UAttributesRef::empty()
        })
    }
}

/// Kind-specific builder for a valid Publish header.
///
/// Exposes only Publish-legal setters (no `token`, `permission_level`, or `commstatus`,
/// and restricts optional sinks to [`AuthoritySink`]).
///
/// ```compile_fail,E0599
/// use up_core::attributes::PublishHeader;
/// use up_core::{TopicAddress, UUID};
/// fn forbidden(id: UUID, topic: TopicAddress<'_>) {
///     let _ = PublishHeader::new(id, topic).unwrap().with_token(b"secret");
/// }
/// ```
#[must_use]
pub struct PublishHeader<'a> {
    header: UAttributesRef<'a>,
}

impl<'a> PublishHeader<'a> {
    /// Start a Publish header from a concrete topic.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol UUID.
    #[must_use = "handle an invalid UUID"]
    pub const fn new(
        id: UUID,
        source: TopicAddress<'a>,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::publish(id, source) {
            Ok(header) => Ok(Self { header }),
            Err(error) => Err(error),
        }
    }

    /// Restrict publication to one remote authority.
    #[must_use = "use the updated publish header"]
    pub const fn with_authority_sink(mut self, sink: AuthoritySink<'a>) -> Self {
        self.header = self.header.with_sink(sink.uri());
        self
    }

    /// Set the priority class.
    #[must_use = "use the updated publish header"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        self.header = self.header.with_priority(priority);
        self
    }

    /// Set a validated positive time to live ([`TtlMs`]).
    #[must_use = "use the updated publish header"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        self.header = self.header.with_ttl_ms(ttl);
        self
    }

    /// Attach a borrowed W3C traceparent.
    #[must_use = "use the updated publish header"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        self.header = self.header.with_traceparent(traceparent);
        self
    }

    /// Set the payload encoding identifier.
    #[must_use = "use the updated publish header"]
    pub const fn with_encoding(mut self, encoding: EncodingId) -> Self {
        self.header = self.header.with_encoding(encoding);
        self
    }

    /// Borrow the underlying [`UAttributesRef`].
    #[must_use = "borrows the underlying header"]
    pub const fn as_attributes_ref(&self) -> &UAttributesRef<'a> {
        &self.header
    }

    /// Unwrap the underlying [`UAttributesRef`].
    pub const fn into_attributes_ref(self) -> UAttributesRef<'a> {
        self.header
    }
}

/// Kind-specific builder for a valid Notification header.
///
/// Exposes only Notification-legal setters (no `token`, `permission_level`, or `commstatus`).
#[must_use]
pub struct NotificationHeader<'a> {
    header: UAttributesRef<'a>,
}

impl<'a> NotificationHeader<'a> {
    /// Start a Notification header from `source` to `sink`.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol UUID.
    #[must_use = "handle an invalid UUID"]
    pub const fn new(
        id: UUID,
        source: TopicAddress<'a>,
        sink: ReplyAddress<'a>,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::notification(id, source, sink) {
            Ok(header) => Ok(Self { header }),
            Err(error) => Err(error),
        }
    }

    /// Set the priority class.
    #[must_use = "use the updated notification header"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        self.header = self.header.with_priority(priority);
        self
    }

    /// Set a validated positive time to live ([`TtlMs`]).
    #[must_use = "use the updated notification header"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        self.header = self.header.with_ttl_ms(ttl);
        self
    }

    /// Attach a borrowed W3C traceparent.
    #[must_use = "use the updated notification header"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        self.header = self.header.with_traceparent(traceparent);
        self
    }

    /// Set the payload encoding identifier.
    #[must_use = "use the updated notification header"]
    pub const fn with_encoding(mut self, encoding: EncodingId) -> Self {
        self.header = self.header.with_encoding(encoding);
        self
    }

    /// Borrow the underlying [`UAttributesRef`].
    #[must_use = "borrows the underlying header"]
    pub const fn as_attributes_ref(&self) -> &UAttributesRef<'a> {
        &self.header
    }

    /// Unwrap the underlying [`UAttributesRef`].
    pub const fn into_attributes_ref(self) -> UAttributesRef<'a> {
        self.header
    }
}

/// Kind-specific builder for a valid RPC Request header.
///
/// Requires a validated positive [`TtlMs`] and accepts only [`RpcPriority`] (`CS4..=CS6`).
///
/// ```compile_fail,E0308
/// use up_core::attributes::RequestHeader;
/// use up_core::time::TtlMs;
/// use up_core::{MethodAddress, ReplyAddress, UPriority, UUID};
/// fn sub_rpc(id: UUID, caller: ReplyAddress<'_>, method: MethodAddress<'_>) {
///     let _ = RequestHeader::new(id, caller, method, TtlMs::MS_500)
///         .unwrap()
///         .with_priority(UPriority::CS1);
/// }
/// ```
#[must_use]
pub struct RequestHeader<'a> {
    header: UAttributesRef<'a>,
}

impl<'a> RequestHeader<'a> {
    /// Start a Request header from `source` to `sink` with positive [`TtlMs`] and default `CS4`.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol UUID.
    #[must_use = "handle an invalid UUID"]
    pub const fn new(
        id: UUID,
        source: ReplyAddress<'a>,
        sink: MethodAddress<'a>,
        ttl: TtlMs,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::request_typed(id, source, sink, ttl) {
            Ok(header) => Ok(Self { header }),
            Err(error) => Err(error),
        }
    }

    /// Set an RPC-eligible priority (`CS4`, `CS5`, or `CS6`).
    #[must_use = "use the updated request header"]
    pub const fn with_priority(mut self, priority: RpcPriority) -> Self {
        self.header = self.header.with_priority(priority.to_priority());
        self
    }

    /// Set the request permission level.
    #[must_use = "use the updated request header"]
    pub const fn with_permission_level(mut self, level: u32) -> Self {
        self.header = self.header.with_permission_level(level);
        self
    }

    /// Attach borrowed request credential bytes.
    #[must_use = "use the updated request header"]
    pub const fn with_token(mut self, token: &'a [u8]) -> Self {
        self.header = self.header.with_token(token);
        self
    }

    /// Attach a borrowed W3C traceparent.
    #[must_use = "use the updated request header"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        self.header = self.header.with_traceparent(traceparent);
        self
    }

    /// Set the payload encoding identifier.
    #[must_use = "use the updated request header"]
    pub const fn with_encoding(mut self, encoding: EncodingId) -> Self {
        self.header = self.header.with_encoding(encoding);
        self
    }

    /// Borrow the underlying [`UAttributesRef`].
    #[must_use = "borrows the underlying header"]
    pub const fn as_attributes_ref(&self) -> &UAttributesRef<'a> {
        &self.header
    }

    /// Unwrap the underlying [`UAttributesRef`].
    pub const fn into_attributes_ref(self) -> UAttributesRef<'a> {
        self.header
    }
}

/// Kind-specific builder for a valid RPC Response header.
///
/// Preserves reversed addresses, correlation identifier, priority, and TTL from the request,
/// rejects responses reusing the request identifier, and exposes only Response-legal setters
/// (no `token` or `permission_level`).
#[must_use]
pub struct ResponseHeader<'a> {
    header: UAttributesRef<'a>,
}

impl<'a> ResponseHeader<'a> {
    /// Start a Response header answering a borrowed request header.
    ///
    /// # Errors
    ///
    /// As for [`UAttributesRef::response_to`].
    #[must_use = "handle an invalid request header or UUID"]
    pub fn to_request(
        request: &UAttributesRef<'a>,
        id: UUID,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::response_to(request, id) {
            Ok(header) => Ok(Self { header }),
            Err(error) => Err(error),
        }
    }

    /// Start a Response header from a compact `Copy` [`RxHeader`] and route-bound addresses.
    ///
    /// # Errors
    ///
    /// As for [`UAttributesRef::response_from_header`].
    #[must_use = "handle an invalid received request header or UUID"]
    pub const fn from_header(
        id: UUID,
        request: RxHeader,
        method: MethodAddress<'a>,
        caller: ReplyAddress<'a>,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::response_from_header(id, request, method, caller) {
            Ok(header) => Ok(Self { header }),
            Err(error) => Err(error),
        }
    }

    /// Set the response communication status code.
    #[must_use = "use the updated response header"]
    pub const fn with_commstatus(mut self, code: UStatusCode) -> Self {
        self.header = self.header.with_commstatus(code);
        self
    }

    /// Set the response communication status from a canonical [`UCode`].
    #[must_use = "use the updated response header"]
    pub const fn with_ucode(mut self, code: UCode) -> Self {
        self.header = self.header.with_ucode(code);
        self
    }

    /// Attach a borrowed W3C traceparent.
    #[must_use = "use the updated response header"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        self.header = self.header.with_traceparent(traceparent);
        self
    }

    /// Set the payload encoding identifier.
    #[must_use = "use the updated response header"]
    pub const fn with_encoding(mut self, encoding: EncodingId) -> Self {
        self.header = self.header.with_encoding(encoding);
        self
    }

    /// Borrow the underlying [`UAttributesRef`].
    #[must_use = "borrows the underlying header"]
    pub const fn as_attributes_ref(&self) -> &UAttributesRef<'a> {
        &self.header
    }

    /// Unwrap the underlying [`UAttributesRef`].
    pub const fn into_attributes_ref(self) -> UAttributesRef<'a> {
        self.header
    }
}
