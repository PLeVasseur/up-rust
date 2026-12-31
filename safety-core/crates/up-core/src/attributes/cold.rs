// SPDX-License-Identifier: Apache-2.0
//! Traits only callers use: `Debug` with redacted credentials, `Display`,
//! `Error`, `Hash` and `Default`.
//!
//! This module is not compiled under `--cfg charon`, so `core::fmt` and
//! `core::hash` stay out of the proof model. Each `fmt` is `#[inline]`, so the
//! `up-core` object code itself references no `core::fmt` routine.

use super::{
    AuthoritySink, BudgetExceeded, EncodingId, EndpointError, HeaderTextField, MethodAddress,
    NotificationHeader, PublishHeader, ReplyAddress, RequestHeader, ResponseHeader, RpcPriority,
    SendRefusal, TokenBuf, TopicAddress, TraceParent, TraceParentError, UAttributes,
    UAttributesError, UAttributesRef, UAttributesValidationError, UMessage, UMessageType,
    UPriority,
};
use crate::uri::UUri;
use core::fmt;
use core::hash::{Hash, Hasher};

impl EndpointError {
    /// Static ASCII diagnostic description without `core::fmt`.
    #[must_use]
    pub const fn as_static_str(self) -> &'static str {
        match self {
            EndpointError::Malformed(_) => "address is not well formed",
            EndpointError::Wildcard => "address has a wildcard field",
            EndpointError::NotTopic => "resource is not a topic",
            EndpointError::NotMethod => "resource is not an RPC method",
            EndpointError::NotReply => "resource is not the reply endpoint",
        }
    }
}

impl UAttributesValidationError {
    /// Static ASCII diagnostic description without `core::fmt`.
    #[must_use]
    pub const fn as_static_str(self) -> &'static str {
        use UAttributesValidationError as E;
        match self {
            E::MissingAttributes => "message has no attributes",
            E::MissingMessageType => "message type is unset",
            E::NotRequest => "header is not a request",
            E::PriorityOutOfRange => "priority number is not in 0..=7",
            E::MissingSource => "source address is missing",
            E::InvalidSource(_) => "source address does not fit the message type",
            E::MissingSink => "sink address is missing",
            E::InvalidSink(_) => "sink address does not fit the message type",
            E::SinkNotAuthorityOnly => "publish sink does not only name an authority",
            E::UnexpectedRequestId => "message type does not allow a request identifier",
            E::UnexpectedCommstatus => "message type does not allow a communication status",
            E::UnexpectedPermissionLevel => "message type does not allow a permission level",
            E::UnexpectedToken => "message type does not allow a token",
            E::PriorityBelowRpc => "request priority is below CS4",
            E::MissingTtl => "request has no time to live",
            E::MissingRequestId => "response has no request identifier",
            E::InvalidRequestId => "request identifier is not a uProtocol UUID",
            E::MissingId => "message identifier is missing",
            E::InvalidId => "message identifier is not a uProtocol UUID",
            E::InvalidTraceparent(_) => "traceparent is malformed",
            E::MissingEncoding => "payload has no encoding",
            E::UnexpectedEncoding => "encoding is set but there is no payload",
        }
    }
}

impl TraceParentError {
    /// Static ASCII diagnostic description without `core::fmt`.
    #[must_use]
    pub const fn as_static_str(self) -> &'static str {
        match self {
            Self::BadLength => "traceparent needs at least 55 bytes",
            Self::MalformedSyntax => "traceparent contains a byte outside visible ASCII",
            Self::BadSeparator => "traceparent fields must be separated by hyphens",
            Self::NonHex => "traceparent fields require lowercase hexadecimal digits",
            Self::ForbiddenVersion => "traceparent version ff is forbidden",
            Self::ZeroTraceId => "trace ID is all zero",
            Self::ZeroParentId => "parent ID is all zero",
            Self::InvalidExtension => "traceparent extension requires a later version and a hyphen",
            Self::EmptyExtension => "traceparent extension must be nonempty under this policy",
        }
    }
}

impl BudgetExceeded {
    /// Static ASCII diagnostic description without `core::fmt`.
    #[must_use]
    pub const fn as_static_str(self) -> &'static str {
        match self.field {
            HeaderTextField::Token => "token exceeds profile capacity",
            HeaderTextField::TraceParent => "traceparent exceeds profile capacity",
        }
    }
}

impl UAttributesError {
    /// Static ASCII diagnostic description without `core::fmt`.
    #[must_use]
    pub const fn as_static_str(self) -> &'static str {
        match self {
            UAttributesError::UnknownMessageType => "message type number is not in 0..=4",
            UAttributesError::UnknownPriority => "priority number is not in 0..=7",
            UAttributesError::EncodingTooWide => "encoding number exceeds 16 bits",
            UAttributesError::TokenTooLong => "token is longer than its capacity",
            UAttributesError::TraceParentTooLong => "traceparent is longer than its capacity",
        }
    }
}

/// Stands in for a present token. It carries nothing about the token.
struct Redacted;

impl fmt::Debug for Redacted {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Bytes that are usually text: quoted, with other bytes escaped.
struct Text<'a>(&'a [u8]);

impl fmt::Debug for Text<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.0.escape_ascii())
    }
}

/// The size of a payload instead of its content.
struct Length(usize);

impl fmt::Debug for Length {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}

/// Prints every field except the token, of which only the presence is shown.
///
/// ```
/// use core::fmt::Write as _;
/// use up_core::UAttributesRef;
///
/// # struct StackBuf { bytes: [u8; 320], len: usize }
/// # impl core::fmt::Write for StackBuf {
/// #     fn write_str(&mut self, s: &str) -> core::fmt::Result {
/// #         let end = self.len + s.len();
/// #         let dst = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
/// #         dst.copy_from_slice(s.as_bytes());
/// #         self.len = end;
/// #         Ok(())
/// #     }
/// # }
/// let header = UAttributesRef { token: Some(b"secret"), ..UAttributesRef::empty() };
/// let mut buf = StackBuf { bytes: [0; 320], len: 0 };
/// let _ = write!(&mut buf, "{header:?}");
/// let shown = core::str::from_utf8(&buf.bytes[..buf.len]).unwrap_or("");
/// assert!(shown.contains("token: Some(<redacted>)"));
/// assert!(!shown.contains("secret"));
/// ```
impl fmt::Debug for UAttributesRef<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_header("UAttributesRef", self, f)
    }
}

/// As for [`UAttributesRef`].
impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> fmt::Debug
    for UAttributes<TOKEN_CAP, TRACE_CAP>
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_header("UAttributes", &self.as_attributes_ref(), f)
    }
}

impl fmt::Debug for PublishHeader<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_header("PublishHeader", self.as_attributes_ref(), f)
    }
}

impl fmt::Debug for NotificationHeader<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_header("NotificationHeader", self.as_attributes_ref(), f)
    }
}

impl fmt::Debug for RequestHeader<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_header("RequestHeader", self.as_attributes_ref(), f)
    }
}

impl fmt::Debug for ResponseHeader<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_header("ResponseHeader", self.as_attributes_ref(), f)
    }
}

#[inline]
fn fmt_header(name: &str, header: &UAttributesRef<'_>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct(name)
        .field("kind", &header.kind)
        .field("id", &header.id)
        .field("source", &header.source)
        .field("sink", &header.sink)
        .field("priority", &header.priority)
        .field("ttl", &header.ttl)
        .field("permission_level", &header.permission_level)
        .field("token", &header.token.map(|_| Redacted))
        .field("request_id", &header.request_id)
        .field("commstatus", &header.commstatus)
        .field("traceparent", &header.traceparent.map(Text))
        .field("encoding", &header.encoding)
        .finish()
}

/// Prints the header, without its token, and the payload length.
impl fmt::Debug for UMessage<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UMessage")
            .field("attributes", &self.attributes)
            .field("payload", &self.payload.map(|bytes| Length(bytes.len())))
            .finish()
    }
}

/// Prints the static capacity and `<redacted>`: a token is a credential, so
/// neither its bytes nor its runtime length are shown.
impl<const N: usize> fmt::Debug for TokenBuf<N> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenBuf")
            .field("capacity", &N)
            .field("bytes", &Redacted)
            .finish()
    }
}

/// Prints the stored text.
impl<const N: usize> fmt::Debug for TraceParent<N> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TraceParent")
            .field(&Text(self.as_bytes()))
            .finish()
    }
}

impl Hash for UMessageType {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.to_i32().hash(state);
    }
}

impl Hash for UPriority {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.rank().hash(state);
    }
}

impl Hash for EncodingId {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// [`UAttributesRef::empty`].
impl Default for UAttributesRef<'_> {
    fn default() -> Self {
        UAttributesRef::empty()
    }
}

impl fmt::Display for TraceParentError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_static_str())
    }
}

impl core::error::Error for TraceParentError {}

impl fmt::Display for UAttributesError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_static_str())
    }
}

impl core::error::Error for UAttributesError {}

/// Prints only the field name and destination capacity — never token bytes or token length.
impl fmt::Debug for BudgetExceeded {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BudgetExceeded")
            .field("field", &self.field)
            .field("capacity", &self.capacity)
            .finish()
    }
}

/// Names the overflowing field and destination capacity without leaking credential length.
impl fmt::Display for BudgetExceeded {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.field {
            HeaderTextField::Token => "token",
            HeaderTextField::TraceParent => "traceparent",
        };
        let cap = self.capacity;
        write!(f, "{label} exceeds profile capacity of {cap} bytes")
    }
}

impl core::error::Error for BudgetExceeded {}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> PartialEq<UAttributesRef<'_>>
    for UAttributes<TOKEN_CAP, TRACE_CAP>
{
    #[inline]
    fn eq(&self, other: &UAttributesRef<'_>) -> bool {
        self.as_attributes_ref() == *other
    }
}

/// Names the problem. For [`EndpointError::Malformed`],
/// [`source`](core::error::Error::source) has the details.
impl fmt::Display for EndpointError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_static_str())
    }
}

impl core::error::Error for EndpointError {
    #[inline]
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            EndpointError::Malformed(error) => Some(error),
            _ => None,
        }
    }
}

/// Names the broken rule. For an invalid address or traceparent,
/// [`source`](core::error::Error::source) has the details.
impl fmt::Display for UAttributesValidationError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_static_str())
    }
}

impl core::error::Error for UAttributesValidationError {
    #[inline]
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            UAttributesValidationError::InvalidSource(error)
            | UAttributesValidationError::InvalidSink(error) => Some(error),
            UAttributesValidationError::InvalidTraceparent(error) => Some(error),
            _ => None,
        }
    }
}

impl fmt::Display for SendRefusal {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "send refused with {} (cause {})", self.code, self.cause)
    }
}

impl core::error::Error for SendRefusal {}

impl core::fmt::Display for UPriority {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::CS0 => "CS0",
            Self::CS1 => "CS1",
            Self::CS2 => "CS2",
            Self::CS3 => "CS3",
            Self::CS4 => "CS4",
            Self::CS5 => "CS5",
            Self::CS6 => "CS6",
        })
    }
}

impl core::fmt::Display for UMessageType {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_cloud_event_str())
    }
}

impl core::fmt::Display for EncodingId {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.0, f)
    }
}

impl From<UMessageType> for i32 {
    #[inline]
    fn from(kind: UMessageType) -> Self {
        kind.to_i32()
    }
}

impl TryFrom<i32> for UMessageType {
    type Error = UAttributesError;

    /// Convert `1..=4` into a [`UMessageType`]. Rejects unset `0` and unknown
    /// numbers with [`UAttributesError::UnknownMessageType`].
    #[inline]
    fn try_from(raw: i32) -> Result<Self, Self::Error> {
        match UMessageType::from_i32(raw) {
            Ok(Some(kind)) => Ok(kind),
            _ => Err(UAttributesError::UnknownMessageType),
        }
    }
}

impl From<UPriority> for i32 {
    #[inline]
    fn from(priority: UPriority) -> Self {
        priority.to_i32()
    }
}

impl TryFrom<i32> for UPriority {
    type Error = UAttributesError;

    /// Convert `1..=7` into a [`UPriority`]. Rejects unset `0` and unknown
    /// numbers with [`UAttributesError::UnknownPriority`].
    #[inline]
    fn try_from(raw: i32) -> Result<Self, Self::Error> {
        match UPriority::from_i32(raw) {
            Ok(Some(priority)) => Ok(priority),
            _ => Err(UAttributesError::UnknownPriority),
        }
    }
}

impl From<EncodingId> for u16 {
    #[inline]
    fn from(id: EncodingId) -> Self {
        id.0
    }
}

impl From<EncodingId> for u32 {
    #[inline]
    fn from(id: EncodingId) -> Self {
        id.to_u32()
    }
}

impl TryFrom<u32> for EncodingId {
    type Error = UAttributesError;

    #[inline]
    fn try_from(number: u32) -> Result<Self, Self::Error> {
        EncodingId::from_u32(number)
    }
}

impl<const N: usize> AsRef<[u8]> for TraceParent<N> {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl fmt::Display for RpcPriority {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.to_priority().fmt(f)
    }
}

impl From<RpcPriority> for UPriority {
    #[inline]
    fn from(priority: RpcPriority) -> Self {
        priority.to_priority()
    }
}

impl TryFrom<UPriority> for RpcPriority {
    type Error = UAttributesValidationError;

    #[inline]
    fn try_from(priority: UPriority) -> Result<Self, Self::Error> {
        RpcPriority::from_priority(priority).ok_or(UAttributesValidationError::PriorityBelowRpc)
    }
}

macro_rules! impl_uri_witness {
    ($($ty:ident => $err:ty),+ $(,)?) => {
        $(
            impl AsRef<UUri> for $ty<'_> {
                #[inline]
                fn as_ref(&self) -> &UUri {
                    self.uri()
                }
            }

            impl<'a> TryFrom<&'a UUri> for $ty<'a> {
                type Error = $err;

                #[inline]
                fn try_from(address: &'a UUri) -> Result<Self, Self::Error> {
                    $ty::new(address)
                }
            }
        )+
    };
}

impl_uri_witness!(
    TopicAddress => EndpointError,
    MethodAddress => EndpointError,
    ReplyAddress => EndpointError,
    AuthoritySink => UAttributesValidationError,
);

impl<'a, const TOKEN_CAP: usize, const TRACE_CAP: usize> From<&'a UAttributes<TOKEN_CAP, TRACE_CAP>>
    for UAttributesRef<'a>
{
    #[inline]
    fn from(header: &'a UAttributes<TOKEN_CAP, TRACE_CAP>) -> Self {
        header.as_attributes_ref()
    }
}
