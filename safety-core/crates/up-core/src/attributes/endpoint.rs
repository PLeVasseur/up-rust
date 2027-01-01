// SPDX-License-Identifier: Apache-2.0
//! Address roles and typed header constructors.
//!
//! `source` and `sink` are both a [`UUri`], and an RPC address pair is easy to
//! write the wrong way round. The address witnesses below encode each role in
//! the type system, so swapped addresses do not compile.

use super::header::{same_uuid, same_uuid_const};
use super::kind::{is_rpc_priority, UPriority};
use super::validate::{check_publish_sink, UAttributesValidationError};
use super::{UAttributesRef, UMessageType};
use crate::frame::RxHeader;
use crate::status::{RefusalCode, UStatusCode};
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
/// Using this type makes sub-`CS4` RPC priorities unrepresentable at compile time.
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
