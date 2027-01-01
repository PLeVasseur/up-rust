// SPDX-License-Identifier: Apache-2.0
//! Borrowed headers and messages.

use super::{
    EncodingId, MethodAddress, ReplyAddress, TopicAddress, UAttributesValidationError,
    UMessageType, UPriority,
};
use crate::frame::{FrameMetaRef, WireFormatId};
use crate::status::{bytes_eq, UCode, UStatusCode};
use crate::time::{evaluate_expiry, DurationMs, EpochMs, ExpiryStatus, TtlMs};
use crate::uri::UUri;
use crate::uuid::UUID;

/// A borrowed header (`Header UMessageType Id16`). Optional fields and
/// implicit scalar defaults are kept apart, and text is of any length.
///
/// Holding one does not mean it is valid: see [`UAttributesRef::validate`]. It
/// is `Clone` but not `Copy`, because it is larger than 64 bytes.
#[must_use]
pub struct UAttributesRef<'a> {
    /// Message type. `None` is the unset type.
    pub kind: Option<UMessageType>,
    /// Message identifier.
    pub id: Option<UUID>,
    /// Sending endpoint.
    pub source: Option<&'a UUri>,
    /// Destination or authority restriction.
    pub sink: Option<&'a UUri>,
    /// Open priority number, read by [`UPriority::from_i32`](super::UPriority::from_i32).
    pub priority: i32,
    /// Time to live in milliseconds. Zero is absent.
    pub ttl: u32,
    /// Permission level. An explicit zero differs from absence.
    pub permission_level: Option<u32>,
    /// Request credentials. Never printed.
    pub token: Option<&'a [u8]>,
    /// Correlation identifier.
    pub request_id: Option<UUID>,
    /// Communication status, including unrecognized codes.
    pub commstatus: Option<UStatusCode>,
    /// Distributed tracing context.
    pub traceparent: Option<&'a [u8]>,
    /// Payload encoding. Its presence tracks payload presence.
    pub encoding: Option<EncodingId>,
}

impl UAttributesRef<'_> {
    /// The header with every field unset or zero: no kind, so it is not valid.
    #[must_use = "a header to fill in"]
    pub const fn empty() -> Self {
        UAttributesRef {
            kind: None,
            id: None,
            source: None,
            sink: None,
            priority: 0,
            ttl: 0,
            permission_level: None,
            token: None,
            request_id: None,
            commstatus: None,
            traceparent: None,
            encoding: None,
        }
    }
}

// Written out because a derive clones each field through a trait call that the
// proof model would need as an external. Every field is `Copy`.
impl Clone for UAttributesRef<'_> {
    fn clone(&self) -> Self {
        UAttributesRef {
            kind: self.kind,
            id: self.id,
            source: self.source,
            sink: self.sink,
            priority: self.priority,
            ttl: self.ttl,
            permission_level: self.permission_level,
            token: self.token,
            request_id: self.request_id,
            commstatus: self.commstatus,
            traceparent: self.traceparent,
            encoding: self.encoding,
        }
    }
}

pub(super) fn same_kind(left: Option<UMessageType>, right: Option<UMessageType>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn same_uuid(left: Option<UUID>, right: Option<UUID>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

pub(super) const fn same_uuid_const(left: UUID, right: UUID) -> bool {
    left.msb() == right.msb() && left.lsb() == right.lsb()
}

pub(crate) fn same_uuri(left: Option<&UUri>, right: Option<&UUri>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => *a == *b,
        (None, None) => true,
        _ => false,
    }
}

pub(crate) fn same_u32(left: Option<u32>, right: Option<u32>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn same_status(left: Option<UStatusCode>, right: Option<UStatusCode>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn same_text(left: Option<&[u8]>, right: Option<&[u8]>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => bytes_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn same_encoding(left: Option<EncodingId>, right: Option<EncodingId>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Field-wise equality; text compares its bytes and addresses use [`UUri`]
/// equality. Not constant-time, so do not use it to check a credential.
impl PartialEq for UAttributesRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        same_kind(self.kind, other.kind)
            && same_uuid(self.id, other.id)
            && same_uuri(self.source, other.source)
            && same_uuri(self.sink, other.sink)
            && self.priority == other.priority
            && self.ttl == other.ttl
            && same_u32(self.permission_level, other.permission_level)
            && same_text(self.token, other.token)
            && same_uuid(self.request_id, other.request_id)
            && same_status(self.commstatus, other.commstatus)
            && same_text(self.traceparent, other.traceparent)
            && same_encoding(self.encoding, other.encoding)
    }
}

impl Eq for UAttributesRef<'_> {}

/// A first-class uProtocol message (`UMessage`).
///
/// Pairs an optional borrowed header ([`UAttributesRef`]) with an optional
/// payload slice. Absence of attributes or payload remains observable, and a
/// present empty payload (`Some(&[])`) stays distinct from an absent payload
/// (`None`).
#[must_use]
pub struct UMessage<'a> {
    /// Optional header.
    pub attributes: Option<UAttributesRef<'a>>,
    /// Optional payload.
    pub payload: Option<&'a [u8]>,
}

const fn optional_payload_len(payload: Option<&[u8]>) -> Option<usize> {
    match payload {
        Some(bytes) => Some(bytes.len()),
        None => None,
    }
}

impl<'a> UMessage<'a> {
    /// An empty message with neither attributes nor payload.
    #[must_use = "a message with unset attributes and payload"]
    pub const fn empty() -> Self {
        UMessage {
            attributes: None,
            payload: None,
        }
    }

    /// Construct a message from a borrowed header and optional payload slice.
    #[must_use = "use the constructed message"]
    pub const fn new(header: UAttributesRef<'a>, payload: Option<&'a [u8]>) -> Self {
        UMessage {
            attributes: Some(header),
            payload,
        }
    }

    /// Construct a Publish message from `source` with no payload attached yet.
    ///
    /// Chain [`Self::with_payload`] to attach an encoded payload.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol UUID.
    #[must_use = "handle an invalid message identifier"]
    pub const fn publish(
        id: UUID,
        source: TopicAddress<'a>,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::publish(id, source) {
            Ok(header) => Ok(Self::new(header, None)),
            Err(error) => Err(error),
        }
    }

    /// Construct a Notification message from `source` to `sink` with no payload attached yet.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol UUID.
    #[must_use = "handle an invalid message identifier"]
    pub const fn notification(
        id: UUID,
        source: TopicAddress<'a>,
        sink: ReplyAddress<'a>,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::notification(id, source, sink) {
            Ok(header) => Ok(Self::new(header, None)),
            Err(error) => Err(error),
        }
    }

    /// Construct an RPC Request message from `source` to `sink` with positive [`TtlMs`].
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidId`] if `id` is not a uProtocol UUID.
    #[must_use = "handle an invalid message identifier"]
    pub const fn request(
        id: UUID,
        source: ReplyAddress<'a>,
        sink: MethodAddress<'a>,
        ttl: TtlMs,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::request_typed(id, source, sink, ttl) {
            Ok(header) => Ok(Self::new(header, None)),
            Err(error) => Err(error),
        }
    }

    /// Construct an RPC Response message answering a borrowed request header.
    ///
    /// # Errors
    ///
    /// As for [`UAttributesRef::response`].
    #[must_use = "handle an invalid request header or response UUID"]
    pub fn response(
        id: UUID,
        request: &UAttributesRef<'a>,
    ) -> Result<Self, UAttributesValidationError> {
        match UAttributesRef::response(id, request) {
            Ok(header) => Ok(Self::new(header, None)),
            Err(error) => Err(error),
        }
    }

    /// Construct an RPC Response message answering this request message.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::MissingAttributes`] if `self.attributes`
    /// is `None`, otherwise as for [`UAttributesRef::response`].
    #[must_use = "handle a missing or invalid request message"]
    pub fn response_to(&self, id: UUID) -> Result<Self, UAttributesValidationError> {
        match &self.attributes {
            Some(request) => Self::response(id, request),
            None => Err(UAttributesValidationError::MissingAttributes),
        }
    }

    /// Attach a payload slice together with its [`EncodingId`], keeping payload
    /// presence and header encoding coupled.
    #[must_use = "use the updated message"]
    pub const fn with_payload(mut self, encoding: EncodingId, payload: &'a [u8]) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_encoding(encoding));
        }
        self.payload = Some(payload);
        self
    }

    /// Set the destination or authority-restriction sink on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_sink(mut self, sink: &'a UUri) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_sink(sink));
        }
        self
    }

    /// Set the priority class on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_priority(priority));
        }
        self
    }

    /// Set a validated positive time to live on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_ttl(mut self, ttl: TtlMs) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_ttl_ms(ttl));
        }
        self
    }

    /// Attach borrowed request credentials on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_token(mut self, token: &'a [u8]) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_token(token));
        }
        self
    }

    /// Set the permission level on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_permission_level(mut self, level: u32) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_permission_level(level));
        }
        self
    }

    /// Set the response communication status on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_commstatus(mut self, code: UStatusCode) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_commstatus(code));
        }
        self
    }

    /// Attach a borrowed W3C traceparent on the header, if present.
    #[must_use = "use the updated message"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        if let Some(header) = self.attributes {
            self.attributes = Some(header.with_traceparent(traceparent));
        }
        self
    }

    /// Borrow the message header, if present.
    #[must_use]
    pub const fn attributes(&self) -> Option<&UAttributesRef<'a>> {
        match &self.attributes {
            Some(header) => Some(header),
            None => None,
        }
    }

    /// Borrow the payload bytes, if present.
    #[must_use]
    pub const fn payload(&self) -> Option<&'a [u8]> {
        self.payload
    }

    /// Length of the payload in bytes, or `None` when no payload is present.
    #[must_use]
    pub const fn payload_len(&self) -> Option<usize> {
        optional_payload_len(self.payload)
    }

    /// Message kind from the header, if present.
    #[must_use]
    pub const fn kind(&self) -> Option<UMessageType> {
        match &self.attributes {
            Some(header) => header.kind,
            None => None,
        }
    }

    /// Message identifier from the header, if present.
    #[must_use]
    pub const fn id(&self) -> Option<UUID> {
        match &self.attributes {
            Some(header) => header.id,
            None => None,
        }
    }

    /// Source address from the header, if present.
    #[must_use]
    pub const fn source(&self) -> Option<&'a UUri> {
        match &self.attributes {
            Some(header) => header.source,
            None => None,
        }
    }

    /// Sink address from the header, if present.
    #[must_use]
    pub const fn sink(&self) -> Option<&'a UUri> {
        match &self.attributes {
            Some(header) => header.sink,
            None => None,
        }
    }

    /// Payload encoding from the header, if present.
    #[must_use]
    pub const fn encoding(&self) -> Option<EncodingId> {
        match &self.attributes {
            Some(header) => header.encoding,
            None => None,
        }
    }

    /// Describe this message as capacity-erased [`FrameMetaRef`] for wire `format`.
    ///
    /// # Errors
    ///
    /// * [`UStatusCode::INVALID_ARGUMENT`] if `attributes` is `None` or payload
    ///   presence disagrees with `encoding`.
    /// * [`UStatusCode::OUT_OF_RANGE`] if the payload length exceeds `u32::MAX`.
    #[must_use = "handle a message that cannot be described as a frame"]
    pub fn to_frame_meta_ref(&self, format: WireFormatId) -> Result<FrameMetaRef<'a>, UStatusCode> {
        match &self.attributes {
            Some(header) => FrameMetaRef::describe(header, self.payload, format),
            None => Err(UStatusCode::INVALID_ARGUMENT),
        }
    }
}

impl Clone for UMessage<'_> {
    fn clone(&self) -> Self {
        let attributes = match &self.attributes {
            Some(header) => Some(header.clone()),
            None => None,
        };
        UMessage {
            attributes,
            payload: self.payload,
        }
    }
}

fn same_header(left: &Option<UAttributesRef<'_>>, right: &Option<UAttributesRef<'_>>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Equal headers and equal payload bytes.
impl PartialEq for UMessage<'_> {
    fn eq(&self, other: &Self) -> bool {
        same_header(&self.attributes, &other.attributes) && same_text(self.payload, other.payload)
    }
}

impl Eq for UMessage<'_> {}

impl<'a> UAttributesRef<'a> {
    /// Set the destination or authority-restriction sink address.
    #[must_use = "use the updated header"]
    pub const fn with_sink(mut self, sink: &'a UUri) -> Self {
        self.sink = Some(sink);
        self
    }

    /// Set the priority class (`UPriority::CS4.to_i32() == 5`; raw `0` is unset).
    #[must_use = "use the updated header"]
    pub const fn with_priority(mut self, priority: UPriority) -> Self {
        self.priority = priority.to_i32();
        self
    }

    /// Set the time to live in milliseconds (`0` denotes absent).
    #[must_use = "use the updated header"]
    pub const fn with_ttl(mut self, ttl: u32) -> Self {
        self.ttl = ttl;
        self
    }

    /// Set a validated positive time to live ([`TtlMs`]).
    #[must_use = "use the updated header"]
    pub const fn with_ttl_ms(mut self, ttl: TtlMs) -> Self {
        self.ttl = ttl.as_millis();
        self
    }

    /// The positive time to live, or `None` when `self.ttl == 0`.
    #[must_use]
    pub const fn ttl_ms(&self) -> Option<TtlMs> {
        TtlMs::new(self.ttl)
    }

    /// Fail-closed 3-state TTL evaluation at `now`.
    ///
    /// Returns [`ExpiryStatus::Unbounded`] when `ttl == 0`, and fails closed
    /// with [`ExpiryStatus::Expired`] whenever `ttl > 0` and `id` is missing
    /// (`None`) or not a valid uProtocol UUIDv7.
    pub const fn expiry_status_at(&self, now: EpochMs) -> ExpiryStatus {
        evaluate_expiry(self.id, self.ttl, now)
    }

    /// Fail-closed expiry predicate at `now`.
    ///
    /// Returns `true` when `ttl > 0` and `id` is missing, non-UUIDv7, or
    /// `created + ttl < now`.
    #[must_use]
    pub const fn is_expired_at(&self, now: EpochMs) -> bool {
        self.expiry_status_at(now).is_expired()
    }

    /// Remaining duration until the inclusive deadline at `now`, or `None` if
    /// unbounded or expired (including missing/non-v7 ID with `ttl > 0`).
    #[must_use]
    pub const fn remaining_ttl_at(&self, now: EpochMs) -> Option<DurationMs> {
        self.expiry_status_at(now).remaining()
    }

    /// Decode [`Self::priority`] into a canonical [`UPriority`] (`Ok(None)`
    /// for unset `0`).
    ///
    /// # Errors
    ///
    /// [`super::UAttributesError::UnknownPriority`] for a priority outside `0..=7`.
    #[must_use = "handle an unknown priority"]
    pub const fn priority_class(&self) -> Result<Option<UPriority>, super::UAttributesError> {
        UPriority::from_i32(self.priority)
    }

    /// Set the payload encoding identifier.
    #[must_use = "use the updated header"]
    pub const fn with_encoding(mut self, encoding: EncodingId) -> Self {
        self.encoding = Some(encoding);
        self
    }

    /// Set the borrowed W3C traceparent bytes.
    #[must_use = "use the updated header"]
    pub const fn with_traceparent(mut self, traceparent: &'a [u8]) -> Self {
        self.traceparent = Some(traceparent);
        self
    }

    /// Set the borrowed request credential token bytes (redacted in `Debug`).
    #[must_use = "use the updated header"]
    pub const fn with_token(mut self, token: &'a [u8]) -> Self {
        self.token = Some(token);
        self
    }

    /// Set the permission level (`Some(0)` is distinct from `None`).
    #[must_use = "use the updated header"]
    pub const fn with_permission_level(mut self, level: u32) -> Self {
        self.permission_level = Some(level);
        self
    }

    /// Set the response communication status code (including unrecognized numbers).
    #[must_use = "use the updated header"]
    pub const fn with_commstatus(mut self, code: UStatusCode) -> Self {
        self.commstatus = Some(code);
        self
    }

    /// Set the response communication status from a canonical [`UCode`].
    #[must_use = "use the updated header"]
    pub const fn with_ucode(mut self, code: UCode) -> Self {
        self.commstatus = Some(UStatusCode::from_code(code));
        self
    }

    /// Explicitly expose the borrowed credential bytes, if present, for
    /// auditable auth and wire boundaries and never for logging.
    #[must_use]
    pub const fn expose_token(&self) -> Option<&'a [u8]> {
        self.token
    }

    /// Full-scan comparison of the borrowed token against `expected` via
    /// [`super::text::ct_eq_bytes`], scanning `expected` even when no token is
    /// present. Returns `false` when no token is present.
    #[must_use]
    pub fn token_ct_eq(&self, expected: &[u8]) -> bool {
        let token = self.token;
        match token {
            Some(bytes) => super::text::ct_eq_bytes(bytes, expected),
            None => {
                let _ = super::text::ct_eq_bytes(expected, expected);
                false
            }
        }
    }
}
