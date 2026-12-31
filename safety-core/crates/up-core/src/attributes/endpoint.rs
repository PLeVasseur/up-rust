// SPDX-License-Identifier: Apache-2.0
//! Address roles, and headers built from them.
//!
//! `source` and `sink` are both a [`UUri`], and an RPC address pair is easy to
//! write the wrong way round. The constructors below take a different type for
//! each role instead, so a swapped pair does not compile.

use super::header::same_uuid;
use super::kind::UPriority;
use super::validate::UAttributesValidationError;
use super::{UAttributesRef, UMessageType};
use crate::diag::{FaultCode, DOMAIN_ENDPOINT};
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
    /// use up_core::attributes::{MethodAddress, ReplyAddress, UAttributesRef};
    /// use up_core::{UUri, UUID};
    ///
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    /// let caller: UUri = "/A/1/1/0".parse()?;
    /// let method: UUri = "//vehicle-1/B/1/1/7".parse()?;
    /// let (source, sink) = (ReplyAddress::new(&caller)?, MethodAddress::new(&method)?);
    ///
    /// let mut header = UAttributesRef::request(id, source, sink, 1_000)?;
    /// header.token = Some(b"credential");
    /// assert_eq!(header.validate(false), Ok(()));
    /// # Ok(())
    /// # }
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
}
