// SPDX-License-Identifier: Apache-2.0
//! The owned message header and move-only request credentials.

use std::fmt;
use std::sync::Arc;
use zeroize::{Zeroize, Zeroizing};

use up_core::attributes::{EndpointError, UAttributesError, UAttributesValidationError};
use up_core::{
    EncodingId, MethodAddress, ReplyAddress, TopicAddress, UAttributesRef, UMessageType, UPriority,
    UStatusCode, UUID, UUri,
};

/// Maximum hosted credential length in bytes (4,096 B).
pub const MAX_TOKEN_BYTES: usize = 4096;

/// Maximum hosted traceparent length in bytes (4,096 B).
pub const MAX_TRACEPARENT_LEN: usize = 4096;

/// Why raw credential input was refused when constructing an [`AuthToken`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[must_use]
pub enum TokenInputError {
    /// Credential input was empty.
    Empty,
    /// Credential input exceeded [`MAX_TOKEN_BYTES`] (4,096 bytes).
    TooLong,
    /// Credential bytes were not valid UTF-8.
    InvalidUtf8,
    /// Credential contained a forbidden C0/DEL/C1 control or line/paragraph separator.
    ControlCharacter,
    /// Credential contained a forbidden Unicode bidirectional control character.
    BidiControl,
    /// Credential had leading or trailing whitespace.
    SurroundingWhitespace,
}

impl fmt::Display for TokenInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TokenInputError::Empty => "auth token must not be empty",
            TokenInputError::TooLong => "auth token exceeds maximum length of 4096 bytes",
            TokenInputError::InvalidUtf8 => "auth token must be valid UTF-8",
            TokenInputError::ControlCharacter => {
                "auth token must not contain control or line/paragraph separator characters"
            }
            TokenInputError::BidiControl => {
                "auth token must not contain Unicode bidirectional control characters"
            }
            TokenInputError::SurroundingWhitespace => {
                "auth token must not have leading or trailing whitespace"
            }
        })
    }
}

impl std::error::Error for TokenInputError {}

/// Why importing a borrowed or core header into hosted [`UAttributes`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[must_use]
pub enum UAttributesImportError {
    /// The header broke a uProtocol validation rule.
    Validation(UAttributesValidationError),
    /// The header carried a token rejected by [`AuthToken::try_new`].
    Token(TokenInputError),
    /// The header carried a traceparent exceeding [`MAX_TRACEPARENT_LEN`] (4,096 bytes).
    TraceParentTooLong,
}

impl From<UAttributesValidationError> for UAttributesImportError {
    fn from(error: UAttributesValidationError) -> Self {
        UAttributesImportError::Validation(error)
    }
}

impl From<TokenInputError> for UAttributesImportError {
    fn from(error: TokenInputError) -> Self {
        UAttributesImportError::Token(error)
    }
}

impl fmt::Display for UAttributesImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UAttributesImportError::Validation(error) => fmt::Display::fmt(error, f),
            UAttributesImportError::Token(error) => fmt::Display::fmt(error, f),
            UAttributesImportError::TraceParentTooLong => {
                f.write_str("traceparent exceeds maximum length of 4096 bytes")
            }
        }
    }
}

impl std::error::Error for UAttributesImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            UAttributesImportError::Validation(error) => Some(error),
            UAttributesImportError::Token(error) => Some(error),
            UAttributesImportError::TraceParentTooLong => None,
        }
    }
}

fn validate_token_str(text: &str) -> Result<(), TokenInputError> {
    if text.is_empty() {
        return Err(TokenInputError::Empty);
    }
    if text.len() > MAX_TOKEN_BYTES {
        return Err(TokenInputError::TooLong);
    }
    for ch in text.chars() {
        if matches!(
            ch,
            '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{061C}'
        ) {
            return Err(TokenInputError::BidiControl);
        }
        if matches!(
            ch,
            '\u{0000}'..='\u{001F}'
                | '\u{007F}'
                | '\u{0080}'..='\u{009F}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            return Err(TokenInputError::ControlCharacter);
        }
    }
    if text.chars().next().is_some_and(char::is_whitespace)
        || text.chars().next_back().is_some_and(char::is_whitespace)
    {
        return Err(TokenInputError::SurroundingWhitespace);
    }
    Ok(())
}

fn validate_token_bytes(bytes: &[u8]) -> Result<&str, TokenInputError> {
    if bytes.is_empty() {
        return Err(TokenInputError::Empty);
    }
    if bytes.len() > MAX_TOKEN_BYTES {
        return Err(TokenInputError::TooLong);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| TokenInputError::InvalidUtf8)?;
    validate_token_str(text)?;
    Ok(text)
}

struct ZeroizedTokenBytes(Zeroizing<Box<[u8]>>);

fn token_from_exact_vec(mut bytes: Vec<u8>) -> AuthToken {
    let boxed = if bytes.len() == bytes.capacity() {
        // Exact capacity: zero-copy, zero-reallocation pointer transfer.
        bytes.into_boxed_slice()
    } else {
        // Excess capacity: copy <= 4,096 B into exact-size `Box<[u8]>`, then volatile-zeroize
        // `0..cap` (including spare capacity) of the caller's old buffer before freeing it.
        let exact: Box<[u8]> = bytes.as_slice().into();
        bytes.zeroize();
        exact
    };
    AuthToken(Arc::new(ZeroizedTokenBytes(Zeroizing::new(boxed))))
}

/// Move-only validated request credentials bounded to [`AuthToken::MAX_LEN`] (4,096 bytes).
///
/// `AuthToken` is neither `Clone` nor `Copy`, prints `<redacted>` in `Debug` (without length or
/// content), validates every input before allocating on the heap, supports explicit immutable
/// sharing via [`AuthToken::share`], and zeroes its buffer when the last owner drops.
///
/// ```
/// use up_rust::AuthToken;
///
/// # fn main() -> Result<(), up_rust::TokenInputError> {
/// let token = AuthToken::try_new(b"secret")?;
/// let shared = token.share();
/// assert_eq!(token.as_bytes(), b"secret");
/// assert_eq!(token.len(), 6);
/// assert!(!token.is_empty());
/// assert!(std::ptr::eq(token.as_bytes().as_ptr(), shared.as_bytes().as_ptr()));
/// # Ok(())
/// # }
/// ```
///
/// ```compile_fail,E0599
/// use up_rust::AuthToken;
///
/// fn duplicate(token: AuthToken) -> (AuthToken, AuthToken) {
///     (token.clone(), token)
/// }
/// ```
#[must_use]
pub struct AuthToken(Arc<ZeroizedTokenBytes>);

impl AuthToken {
    /// Maximum credential length in bytes (`4,096`).
    pub const MAX_LEN: usize = MAX_TOKEN_BYTES;

    /// Validates borrowed `bytes` before allocating and returns an immutable [`AuthToken`].
    ///
    /// Owned buffers (`Vec<u8>`, `String`, `Box<[u8]>`) must go through [`TryFrom`] so
    /// excess-capacity copies and rejected inputs are zeroized before deallocation.
    ///
    /// ```compile_fail,E0308
    /// use up_rust::AuthToken;
    ///
    /// let _ = AuthToken::try_new(Vec::from(b"secret"));
    /// ```
    ///
    /// # Errors
    ///
    /// [`TokenInputError`] if `bytes` is empty, longer than [`Self::MAX_LEN`], not valid UTF-8,
    /// contains control/bidi/line-separator characters, or has leading or trailing whitespace.
    pub fn try_new(bytes: &[u8]) -> Result<Self, TokenInputError> {
        validate_token_bytes(bytes)?;
        Ok(AuthToken(Arc::new(ZeroizedTokenBytes(Zeroizing::new(
            Box::<[u8]>::from(bytes),
        )))))
    }

    /// Explicitly shares the immutable backing allocation without copying credential bytes.
    pub fn share(&self) -> Self {
        AuthToken(Arc::clone(&self.0))
    }

    /// Borrows the raw credential bytes for explicit authentication checks, never for logging.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0.0
    }

    /// Byte length of the credential.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.0.len()
    }

    /// True iff the credential has zero bytes (always `false` for a valid token).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.0.is_empty()
    }
}

impl PartialEq for AuthToken {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for AuthToken {}

impl TryFrom<&str> for AuthToken {
    type Error = TokenInputError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        validate_token_str(text)?;
        Ok(AuthToken(Arc::new(ZeroizedTokenBytes(Zeroizing::new(
            Box::<[u8]>::from(text.as_bytes()),
        )))))
    }
}

impl TryFrom<String> for AuthToken {
    type Error = TokenInputError;

    fn try_from(mut text: String) -> Result<Self, Self::Error> {
        if let Err(err) = validate_token_str(&text) {
            text.zeroize();
            return Err(err);
        }
        Ok(token_from_exact_vec(text.into_bytes()))
    }
}

impl TryFrom<&[u8]> for AuthToken {
    type Error = TokenInputError;

    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::try_new(bytes)
    }
}

impl TryFrom<Vec<u8>> for AuthToken {
    type Error = TokenInputError;

    fn try_from(mut bytes: Vec<u8>) -> Result<Self, Self::Error> {
        if let Err(err) = validate_token_bytes(&bytes) {
            bytes.zeroize();
            return Err(err);
        }
        Ok(token_from_exact_vec(bytes))
    }
}

impl TryFrom<Box<[u8]>> for AuthToken {
    type Error = TokenInputError;

    fn try_from(mut bytes: Box<[u8]>) -> Result<Self, Self::Error> {
        if let Err(err) = validate_token_bytes(&bytes) {
            bytes.zeroize();
            return Err(err);
        }
        Ok(AuthToken(Arc::new(ZeroizedTokenBytes(Zeroizing::new(
            bytes,
        )))))
    }
}

impl fmt::Debug for AuthToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthToken(<redacted>)")
    }
}

/// An owned message header.
///
/// It is the heap-backed counterpart of the proved borrowed [`UAttributesRef`]. The message type, the
/// ID and the source are always present, so their getters return no `Option`. The constructors check
/// the role of every address. The `with_*` methods do not check, so every checked consumer
/// ([`UMessage::from_parts`](crate::UMessage::from_parts),
/// [`UMessage::encode`](crate::UMessage::encode),
/// [`OwnedFrame::from_parts`](crate::OwnedFrame::from_parts),
/// [`LoanRequest::new`](crate::LoanRequest::new)) runs [`UAttributes::validate`].
///
/// A header has an encoding exactly when its message has a payload. `Debug` never prints the token.
/// Cloning a `UAttributes` increments the shared [`AuthToken`] reference count without copying
/// credential bytes.
///
/// ```
/// use up_rust::{EncodingId, UAttributes, UUri};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
/// let event = UAttributes::publish(up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001), topic)?.with_encoding(EncodingId(1));
/// assert_eq!(event.validate(true), Ok(()));
/// assert!(event.validate(false).is_err(), "an encoding needs a payload");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq, Eq)]
#[must_use]
pub struct UAttributes(Box<Fields>);

#[derive(PartialEq, Eq)]
struct Fields {
    kind: UMessageType,
    id: UUID,
    source: UUri,
    sink: Option<UUri>,
    priority: i32,
    ttl: u32,
    permission_level: Option<u32>,
    token: Option<AuthToken>,
    request_id: Option<UUID>,
    commstatus: Option<UStatusCode>,
    traceparent: Option<Box<[u8]>>,
    encoding: Option<EncodingId>,
}

impl Clone for Fields {
    fn clone(&self) -> Self {
        Self {
            kind: self.kind,
            id: self.id,
            source: self.source.clone(),
            sink: self.sink.clone(),
            priority: self.priority,
            ttl: self.ttl,
            permission_level: self.permission_level,
            token: self.token.as_ref().map(AuthToken::share),
            request_id: self.request_id,
            commstatus: self.commstatus,
            traceparent: self.traceparent.clone(),
            encoding: self.encoding,
        }
    }
}

fn source_error(error: EndpointError) -> UAttributesValidationError {
    UAttributesValidationError::InvalidSource(error)
}

fn sink_error(error: EndpointError) -> UAttributesValidationError {
    UAttributesValidationError::InvalidSink(error)
}

impl UAttributes {
    fn from_validated_ref_no_token(
        view: &UAttributesRef<'_>,
    ) -> Result<Self, UAttributesValidationError> {
        view.validate(view.encoding.is_some())?;
        Ok(UAttributes(Box::new(Fields {
            kind: view
                .kind
                .ok_or(UAttributesValidationError::MissingMessageType)?,
            id: view.id.ok_or(UAttributesValidationError::MissingId)?,
            source: view
                .source
                .ok_or(UAttributesValidationError::MissingSource)?
                .clone(),
            sink: view.sink.cloned(),
            priority: view.priority,
            ttl: view.ttl,
            permission_level: view.permission_level,
            token: None,
            request_id: view.request_id,
            commstatus: view.commstatus,
            traceparent: view.traceparent.map(Box::<[u8]>::from),
            encoding: view.encoding,
        })))
    }

    /// A Publish header for the event `source`.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidSource`] unless `source` is a concrete topic, and
    /// [`UAttributesValidationError::InvalidId`] unless `id` is a uProtocol UUID.
    pub fn publish(id: UUID, source: UUri) -> Result<Self, UAttributesValidationError> {
        let topic = TopicAddress::new(&source).map_err(source_error)?;
        Self::from_validated_ref_no_token(&UAttributesRef::publish(id, topic)?)
    }

    /// A Notification header from the topic `source` to the entity `sink`.
    ///
    /// # Errors
    ///
    /// As [`UAttributes::publish`], and [`UAttributesValidationError::InvalidSink`] unless the
    /// resource of `sink` is 0.
    pub fn notification(
        id: UUID,
        source: UUri,
        sink: UUri,
    ) -> Result<Self, UAttributesValidationError> {
        let topic = TopicAddress::new(&source).map_err(source_error)?;
        let entity = ReplyAddress::new(&sink).map_err(sink_error)?;
        Self::from_validated_ref_no_token(&UAttributesRef::notification(id, topic, entity)?)
    }

    /// A Request header from the caller's reply address `source` to the method `sink`, with priority
    /// CS4 and `ttl_ms` milliseconds to live. The order is source, then sink, as everywhere.
    ///
    /// Swapped addresses are refused, because a method is not a reply address:
    ///
    /// ```
    /// use up_rust::{UAttributes, UUri};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let id = up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001);
    /// let caller: UUri = "/A/1/1/0".parse()?;
    /// let method: UUri = "//vehicle-1/B/1/1/7".parse()?;
    /// assert!(UAttributes::request(id, caller.clone(), method.clone(), 1_000).is_ok());
    /// assert!(UAttributes::request(id, method, caller, 1_000).is_err());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::InvalidSource`] unless `source` is a concrete address with
    /// resource 0, [`UAttributesValidationError::InvalidSink`] unless `sink` is a concrete method,
    /// [`UAttributesValidationError::MissingTtl`] for a zero `ttl_ms`, and
    /// [`UAttributesValidationError::InvalidId`] unless `id` is a uProtocol UUID.
    pub fn request(
        id: UUID,
        source: UUri,
        sink: UUri,
        ttl_ms: u32,
    ) -> Result<Self, UAttributesValidationError> {
        let caller = ReplyAddress::new(&source).map_err(source_error)?;
        let method = MethodAddress::new(&sink).map_err(sink_error)?;
        Self::from_validated_ref_no_token(&UAttributesRef::request(id, caller, method, ttl_ms)?)
    }

    /// The Response header to `request`. The reversed addresses, the correlation ID, the priority and
    /// the time to live come from the request.
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::NotRequest`] when `request` is of another type, otherwise the
    /// first rule that `request` or `id` breaks.
    pub fn response(id: UUID, request: &UAttributes) -> Result<Self, UAttributesValidationError> {
        Self::from_validated_ref_no_token(&UAttributesRef::response(
            id,
            &request.as_attributes_ref(),
        )?)
    }

    /// The same header with a sink. On a Publish it restricts delivery to one authority.
    pub fn with_sink(mut self, sink: UUri) -> Self {
        self.0.sink = Some(sink);
        self
    }

    /// The same header with an explicit priority.
    pub fn with_priority(mut self, priority: UPriority) -> Self {
        self.0.priority = priority.to_i32();
        self
    }

    /// The same header with a time to live in milliseconds. Zero means that it never expires.
    pub fn with_ttl(mut self, ttl_ms: u32) -> Self {
        self.0.ttl = ttl_ms;
        self
    }

    /// The same header with validated request credentials stored in one shared [`AuthToken`].
    /// `Debug` never prints them.
    pub fn with_token(mut self, token: AuthToken) -> Self {
        self.0.token = Some(token);
        self
    }

    /// The same header with a permission level.
    pub fn with_permission_level(mut self, level: u32) -> Self {
        self.0.permission_level = Some(level);
        self
    }

    /// The same header with a communication status.
    pub fn with_commstatus(mut self, status: impl Into<UStatusCode>) -> Self {
        self.0.commstatus = Some(status.into());
        self
    }

    /// The same header with a W3C trace context bounded to [`MAX_TRACEPARENT_LEN`] (4,096 bytes).
    ///
    /// # Errors
    ///
    /// [`UAttributesImportError::TraceParentTooLong`] if `traceparent` exceeds
    /// [`MAX_TRACEPARENT_LEN`] bytes; no heap allocation occurs on refusal.
    pub fn with_traceparent(
        mut self,
        traceparent: impl AsRef<[u8]>,
    ) -> Result<Self, UAttributesImportError> {
        let bytes = traceparent.as_ref();
        if bytes.len() > MAX_TRACEPARENT_LEN {
            return Err(UAttributesImportError::TraceParentTooLong);
        }
        self.0.traceparent = Some(Box::<[u8]>::from(bytes));
        Ok(self)
    }

    /// The same header with a payload encoding. Set it exactly when the message has a payload, even an
    /// empty one.
    pub fn with_encoding(mut self, encoding: EncodingId) -> Self {
        self.0.encoding = Some(encoding);
        self
    }

    /// The message type.
    pub fn kind(&self) -> UMessageType {
        self.0.kind
    }

    /// The message ID.
    pub fn id(&self) -> UUID {
        self.0.id
    }

    /// The sending endpoint.
    #[must_use = "borrows the source"]
    pub fn source(&self) -> &UUri {
        &self.0.source
    }

    /// The destination, or the authority that a Publish is restricted to.
    #[must_use]
    pub fn sink(&self) -> Option<&UUri> {
        self.0.sink.as_ref()
    }

    /// The open priority number, read by [`UPriority::from_i32`].
    #[must_use]
    pub fn priority(&self) -> i32 {
        self.0.priority
    }

    /// The time to live in milliseconds. Zero is absent.
    #[must_use]
    pub fn ttl(&self) -> u32 {
        self.0.ttl
    }

    /// The permission level.
    #[must_use]
    pub fn permission_level(&self) -> Option<u32> {
        self.0.permission_level
    }

    /// The request credentials, for explicit use and never for logging.
    #[must_use]
    pub fn token(&self) -> Option<&[u8]> {
        self.0.token.as_ref().map(AuthToken::as_bytes)
    }

    /// The correlation ID of a Response.
    #[must_use]
    pub fn request_id(&self) -> Option<UUID> {
        self.0.request_id
    }

    /// The communication status of a Response.
    #[must_use]
    pub fn commstatus(&self) -> Option<UStatusCode> {
        self.0.commstatus
    }

    /// The W3C trace context.
    #[must_use]
    pub fn traceparent(&self) -> Option<&[u8]> {
        self.0.traceparent.as_deref()
    }

    /// The payload encoding. It is present exactly when the message has a payload.
    #[must_use]
    pub fn encoding(&self) -> Option<EncodingId> {
        self.0.encoding
    }

    /// Whether the time to live has run out at `now_ms`, in milliseconds since the Unix epoch.
    #[must_use]
    pub fn is_expired_at(&self, now_ms: u64) -> bool {
        self.0.ttl != 0 && self.0.id.is_expired(Some(self.0.ttl), now_ms)
    }

    /// Checks every rule of the proved [`UAttributesRef::validate`], for a message with or without a
    /// payload.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks.
    pub fn validate(&self, has_payload: bool) -> Result<(), UAttributesValidationError> {
        self.as_attributes_ref().validate(has_payload)
    }

    /// The proved borrowed view.
    pub fn as_attributes_ref(&self) -> UAttributesRef<'_> {
        UAttributesRef {
            kind: Some(self.0.kind),
            id: Some(self.0.id),
            source: Some(&self.0.source),
            sink: self.0.sink.as_ref(),
            priority: self.0.priority,
            ttl: self.0.ttl,
            permission_level: self.0.permission_level,
            token: self.0.token.as_ref().map(AuthToken::as_bytes),
            request_id: self.0.request_id,
            commstatus: self.0.commstatus,
            traceparent: self.0.traceparent.as_deref(),
            encoding: self.0.encoding,
        }
    }

    /// A copy in the fixed-capacity form of `up-core`, for a synchronous transport core.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] or [`UAttributesError::TraceParentTooLong`] when a text does
    /// not fit. Nothing is shortened.
    pub fn to_core<const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &self,
    ) -> Result<up_core::UAttributes<TOKEN_CAP, TRACE_CAP>, UAttributesError> {
        up_core::UAttributes::from_ref(&self.as_attributes_ref())
    }
}

/// Copies a borrowed header, for example one that a codec has just decoded. A header that breaks a
/// rule, carries an invalid [`AuthToken`], or carries a traceparent longer than
/// [`MAX_TRACEPARENT_LEN`] is refused before heap allocation.
impl TryFrom<&UAttributesRef<'_>> for UAttributes {
    type Error = UAttributesImportError;

    fn try_from(view: &UAttributesRef<'_>) -> Result<Self, Self::Error> {
        view.validate(view.encoding.is_some())?;
        if let Some(bytes) = view.token {
            validate_token_bytes(bytes)?;
        }
        if view
            .traceparent
            .is_some_and(|bytes| bytes.len() > MAX_TRACEPARENT_LEN)
        {
            return Err(UAttributesImportError::TraceParentTooLong);
        }
        let token = view.token.map(|bytes| {
            AuthToken(Arc::new(ZeroizedTokenBytes(Zeroizing::new(
                Box::<[u8]>::from(bytes),
            ))))
        });
        Ok(UAttributes(Box::new(Fields {
            kind: view
                .kind
                .ok_or(UAttributesValidationError::MissingMessageType)?,
            id: view.id.ok_or(UAttributesValidationError::MissingId)?,
            source: view
                .source
                .ok_or(UAttributesValidationError::MissingSource)?
                .clone(),
            sink: view.sink.cloned(),
            priority: view.priority,
            ttl: view.ttl,
            permission_level: view.permission_level,
            token,
            request_id: view.request_id,
            commstatus: view.commstatus,
            traceparent: view.traceparent.map(Box::<[u8]>::from),
            encoding: view.encoding,
        })))
    }
}

/// As for [`UAttributesRef`].
impl<const TOKEN_CAP: usize, const TRACE_CAP: usize>
    TryFrom<&up_core::UAttributes<TOKEN_CAP, TRACE_CAP>> for UAttributes
{
    type Error = UAttributesImportError;

    fn try_from(core: &up_core::UAttributes<TOKEN_CAP, TRACE_CAP>) -> Result<Self, Self::Error> {
        Self::try_from(&core.as_attributes_ref())
    }
}

/// Prints every field except the token, of which only the presence is shown.
impl fmt::Debug for UAttributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.as_attributes_ref(), f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_token_enforces_4096_byte_limit_and_character_rules() -> Result<(), TokenInputError> {
        assert_eq!(AuthToken::MAX_LEN, 4096);
        assert_eq!(MAX_TOKEN_BYTES, 4096);

        let exact = "a".repeat(4096);
        let tok = AuthToken::try_new(exact.as_bytes())?;
        assert_eq!(tok.len(), 4096);
        assert!(!tok.is_empty());
        assert_eq!(AuthToken::try_from(exact.as_str())?, tok);
        assert_eq!(AuthToken::try_from(exact.clone())?, tok);
        assert_eq!(AuthToken::try_from(exact.as_bytes())?, tok);
        assert_eq!(AuthToken::try_from(exact.into_bytes())?, tok);

        let shared = tok.share();
        assert!(std::ptr::eq(
            tok.as_bytes().as_ptr(),
            shared.as_bytes().as_ptr()
        ));
        assert_eq!(format!("{tok:?}"), "AuthToken(<redacted>)");
        assert_eq!(format!("{tok:#?}"), "AuthToken(<redacted>)");

        let too_long = "a".repeat(4097);
        assert_eq!(
            AuthToken::try_new(too_long.as_bytes()),
            Err(TokenInputError::TooLong)
        );
        assert_eq!(
            AuthToken::try_from(too_long.as_str()),
            Err(TokenInputError::TooLong)
        );
        assert_eq!(AuthToken::try_from(too_long), Err(TokenInputError::TooLong));

        assert_eq!(AuthToken::try_new(b""), Err(TokenInputError::Empty));
        assert_eq!(AuthToken::try_from(""), Err(TokenInputError::Empty));
        assert_eq!(
            AuthToken::try_from(String::new()),
            Err(TokenInputError::Empty)
        );
        assert_eq!(
            AuthToken::try_new(&[0xFF, 0xFE]),
            Err(TokenInputError::InvalidUtf8)
        );

        // Internal single space (e.g. Bearer scheme) is allowed; surrounding whitespace is not.
        let bearer = AuthToken::try_new(b"Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig")?;
        assert_eq!(
            bearer.as_bytes(),
            b"Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig"
        );
        for bad_ws in [
            " token",
            "token ",
            " token ",
            "\u{00A0}token",
            "token\u{3000}",
        ] {
            assert_eq!(
                AuthToken::try_new(bad_ws.as_bytes()),
                Err(TokenInputError::SurroundingWhitespace)
            );
        }

        // C0 controls (0x00..=0x1F), DEL (0x7F), C1 controls (U+0080..=U+009F), U+2028, U+2029.
        for code in (0x00u32..=0x1F)
            .chain(std::iter::once(0x7F))
            .chain(0x80..=0x9F)
            .chain([0x2028, 0x2029])
        {
            let ch = char::from_u32(code).expect("valid scalar");
            let input = format!("tok{ch}en");
            assert_eq!(
                AuthToken::try_new(input.as_bytes()),
                Err(TokenInputError::ControlCharacter)
            );
        }

        // Unicode bidirectional controls.
        for code in (0x202Au32..=0x202E)
            .chain(0x2066..=0x2069)
            .chain([0x200E, 0x200F, 0x061C])
        {
            let ch = char::from_u32(code).expect("valid scalar");
            let input = format!("tok{ch}en");
            assert_eq!(
                AuthToken::try_new(input.as_bytes()),
                Err(TokenInputError::BidiControl)
            );
        }

        Ok(())
    }

    #[test]
    fn attributes_import_rejects_invalid_and_oversized_tokens() {
        let id = UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0001);
        let caller: UUri = "/A/1/1/0".parse().expect("caller");
        let method: UUri = "/B/1/1/7".parse().expect("method");
        let mut view = UAttributesRef::request(
            id,
            ReplyAddress::new(&caller).expect("reply"),
            MethodAddress::new(&method).expect("method"),
            1_000,
        )
        .expect("request");

        let too_long = vec![b'x'; 4097];
        for (token, expected) in [
            (too_long.as_slice(), TokenInputError::TooLong),
            (b"".as_slice(), TokenInputError::Empty),
            (
                b"bad\x00token".as_slice(),
                TokenInputError::ControlCharacter,
            ),
            ("bad\u{202E}token".as_bytes(), TokenInputError::BidiControl),
            (
                b" padded".as_slice(),
                TokenInputError::SurroundingWhitespace,
            ),
        ] {
            view.token = Some(token);
            assert_eq!(
                UAttributes::try_from(&view),
                Err(UAttributesImportError::Token(expected))
            );
        }
    }

    #[test]
    fn auth_token_try_from_owned_buffers_preserves_exact_cap_and_bounds_excess()
    -> Result<(), TokenInputError> {
        // Exact-capacity String, Vec<u8>, and Box<[u8]> transfer without reallocation.
        let owned_str = String::from("secret-string-token");
        assert_eq!(owned_str.len(), owned_str.capacity());
        let str_ptr = owned_str.as_ptr();
        let tok_str = AuthToken::try_from(owned_str)?;
        assert!(std::ptr::eq(tok_str.as_bytes().as_ptr(), str_ptr));

        let owned_vec = b"secret-vec-token".to_vec();
        assert_eq!(owned_vec.len(), owned_vec.capacity());
        let vec_ptr = owned_vec.as_ptr();
        let tok_vec = AuthToken::try_from(owned_vec)?;
        assert!(std::ptr::eq(tok_vec.as_bytes().as_ptr(), vec_ptr));

        let owned_box: Box<[u8]> = b"secret-box-token".to_vec().into_boxed_slice();
        let box_ptr = owned_box.as_ptr();
        let tok_box = AuthToken::try_from(owned_box)?;
        assert!(std::ptr::eq(tok_box.as_bytes().as_ptr(), box_ptr));

        // Over-allocated Vec/String with dirty spare capacity copies into exact-size Box<[u8]>
        // (<= 4,096 B) and zeroes the old allocation (verified in --release by tests/zeroize_probe.rs).
        let mut spare = Vec::with_capacity(64);
        spare.extend_from_slice(b"hdr:SECRET_SUFFIX_BYTES");
        spare.truncate(4);
        let tok_spare = AuthToken::try_from(spare)?;
        assert_eq!(tok_spare.as_bytes(), b"hdr:");

        let mut spare_str = String::with_capacity(64);
        spare_str.push_str("hdr:SECRET_SUFFIX_BYTES");
        spare_str.truncate(4);
        assert_eq!(AuthToken::try_from(spare_str)?.as_bytes(), b"hdr:");

        // Rejected owned buffers (including dirty spare capacity) fail cleanly after zeroizing.
        let mut bad_vec = Vec::with_capacity(64);
        bad_vec.extend_from_slice(b"bad\nsecret_spare");
        bad_vec.truncate(10);
        assert_eq!(
            AuthToken::try_from(bad_vec),
            Err(TokenInputError::ControlCharacter)
        );
        let mut bad_str = String::with_capacity(64);
        bad_str.push_str(" padded secret_spare");
        bad_str.truncate(8);
        assert_eq!(
            AuthToken::try_from(bad_str),
            Err(TokenInputError::SurroundingWhitespace)
        );
        assert_eq!(
            AuthToken::try_from(b"bad\x00box".to_vec().into_boxed_slice()),
            Err(TokenInputError::ControlCharacter)
        );
        Ok(())
    }

    #[test]
    fn hosted_traceparent_enforces_4096_byte_cap_at_import_and_setter()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(MAX_TRACEPARENT_LEN, 4096);
        let id = UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0001);
        let request = UAttributes::request(id, "/A/1/1/0".parse()?, "/B/1/1/7".parse()?, 1_000)?;
        let prefix = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-";

        let mut exact = prefix.to_vec();
        exact.resize(MAX_TRACEPARENT_LEN, b'x');
        let exact_view = request.as_attributes_ref().with_traceparent(&exact);
        assert_eq!(exact_view.validate(false), Ok(()));
        let imported = UAttributes::try_from(&exact_view)?;
        assert_eq!(imported.traceparent(), Some(exact.as_slice()));
        let set = request.clone().with_traceparent(&exact)?;
        assert_eq!(set.traceparent(), Some(exact.as_slice()));

        let mut over = exact;
        over.push(b'x');
        assert_eq!(over.len(), MAX_TRACEPARENT_LEN + 1);
        let over_view = request.as_attributes_ref().with_traceparent(&over);
        // Borrowed safety-core grammar remains unchanged.
        assert_eq!(over_view.validate(false), Ok(()));
        assert_eq!(
            UAttributes::try_from(&over_view),
            Err(UAttributesImportError::TraceParentTooLong)
        );
        assert_eq!(
            request.clone().with_traceparent(&over),
            Err(UAttributesImportError::TraceParentTooLong)
        );
        // Token errors take precedence over traceparent length without allocating.
        let bad_both = over_view.with_token(b"");
        assert_eq!(
            UAttributes::try_from(&bad_both),
            Err(UAttributesImportError::Token(TokenInputError::Empty))
        );
        assert_eq!(
            UAttributesImportError::TraceParentTooLong.to_string(),
            "traceparent exceeds maximum length of 4096 bytes"
        );
        Ok(())
    }
}
