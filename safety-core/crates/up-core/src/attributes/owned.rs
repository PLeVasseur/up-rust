// SPDX-License-Identifier: Apache-2.0
//! Owned headers.

use super::header::{
    same_encoding, same_kind, same_status, same_text, same_u32, same_uuid, same_uuri,
};
use super::text::MAX_TEXT_LEN;
use super::{
    EncodingId, TokenBuf, TraceParent, TraceRules, UAttributesError, UAttributesRef,
    UAttributesValidationError, UMessageType,
};
use crate::status::UStatusCode;
use crate::uri::UUri;
use crate::uuid::UUID;

/// An owned header. The token is stored in a [`TokenBuf<TOKEN_CAP>`](TokenBuf)
/// and the traceparent in a [`TraceParent<TRACE_CAP>`](TraceParent). Both
/// capacities are explicit (or selected via [`crate::profiles`]).
///
/// ```
/// use up_core::{EcuAttributes, StandardAttributes, UAttributesError, UAttributesRef};
///
/// # fn main() -> Result<(), UAttributesError> {
/// let jwt = [b'j'; 1500];
/// let view = UAttributesRef::empty().with_token(&jwt[..512]);
/// let owned = EcuAttributes::from_ref(&view)?;
/// assert_eq!(owned.as_attributes_ref(), view);
///
/// let larger = UAttributesRef::empty().with_token(&jwt[..513]);
/// assert_eq!(EcuAttributes::from_ref(&larger).err(), Some(UAttributesError::TokenTooLong));
///
/// let full = UAttributesRef::empty().with_token(&jwt);
/// let standard = StandardAttributes::from_ref(&full)?;
/// assert_eq!(standard.as_attributes_ref(), full);
/// # Ok(())
/// # }
/// ```
///
/// [`Self::from_ref`] returns the owned header by value; for constrained
/// stacks, initialize storage once with [`Self::empty_raw`] and populate it in
/// place with [`Self::copy_from_raw_ref`]. The header is move-only and can be
/// read through a borrow:
///
/// ```compile_fail,E0382
/// fn duplicate(header: up_core::EcuAttributes) -> [up_core::EcuAttributes; 2] {
///     [header, header]
/// }
/// ```
#[must_use]
pub struct UAttributes<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    kind: Option<UMessageType>,
    id: Option<UUID>,
    source: Option<UUri>,
    sink: Option<UUri>,
    priority: i32,
    ttl: u32,
    permission_level: Option<u32>,
    token: Option<TokenBuf<TOKEN_CAP>>,
    request_id: Option<UUID>,
    commstatus: Option<UStatusCode>,
    traceparent: Option<TraceParent<TRACE_CAP>>,
    encoding: Option<EncodingId>,
}

pub(crate) fn copy_uuri(address: Option<&UUri>) -> Option<UUri> {
    match address {
        Some(address) => Some(address.clone()),
        None => None,
    }
}

fn text_too_long(bytes: Option<&[u8]>, limit: usize) -> bool {
    match bytes {
        Some(text) => text.len() > limit || text.len() > MAX_TEXT_LEN,
        None => false,
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> UAttributes<TOKEN_CAP, TRACE_CAP> {
    /// An empty raw header matching [`UAttributesRef::empty`].
    ///
    /// Use this to initialize destination storage before calling
    /// [`Self::copy_from_raw_ref`] or
    /// [`USerializedWireInPlace::decode_into`](crate::USerializedWireInPlace::decode_into).
    #[must_use = "an empty header destination"]
    pub const fn empty_raw() -> Self {
        Self {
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

    fn copy_fields_from_ref(&mut self, view: &UAttributesRef<'_>) {
        TokenBuf::put_into(&mut self.token, view.token);
        TraceParent::put_into(&mut self.traceparent, view.traceparent);
        self.kind = view.kind;
        self.id = view.id;
        self.source = copy_uuri(view.source);
        self.sink = copy_uuri(view.sink);
        self.priority = view.priority;
        self.ttl = view.ttl;
        self.permission_level = view.permission_level;
        self.request_id = view.request_id;
        self.commstatus = view.commstatus;
        self.encoding = view.encoding;
    }

    /// Zero stored credential and traceparent bytes in place and reset every field to empty.
    pub fn clear(&mut self) {
        self.copy_fields_from_ref(&UAttributesRef::empty());
    }

    /// Overwrite this header in place from a borrowed view after checking both
    /// capacities. Any unused buffer tail or cleared credential is zeroed.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] if the token exceeds `TOKEN_CAP`
    /// bytes, otherwise [`UAttributesError::TraceParentTooLong`] if the
    /// traceparent exceeds `TRACE_CAP`. On refusal `self` is unchanged.
    #[must_use = "handle text that does not fit"]
    pub fn copy_from_raw_ref(&mut self, view: &UAttributesRef<'_>) -> Result<(), UAttributesError> {
        if text_too_long(view.token, TOKEN_CAP) {
            return Err(UAttributesError::TokenTooLong);
        }
        if text_too_long(view.traceparent, TRACE_CAP) {
            return Err(UAttributesError::TraceParentTooLong);
        }
        self.copy_fields_from_ref(view);
        Ok(())
    }

    /// Copy a borrowed header after preflighting both text capacities.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] if the token exceeds `TOKEN_CAP`
    /// bytes, otherwise [`UAttributesError::TraceParentTooLong`] if the
    /// traceparent exceeds `TRACE_CAP`. Nothing is shortened and no credential
    /// bytes are copied on refusal.
    #[must_use = "handle text that does not fit"]
    pub fn from_ref(view: &UAttributesRef<'_>) -> Result<Self, UAttributesError> {
        if text_too_long(view.token, TOKEN_CAP) {
            return Err(UAttributesError::TokenTooLong);
        }
        if text_too_long(view.traceparent, TRACE_CAP) {
            return Err(UAttributesError::TraceParentTooLong);
        }
        let (credentials, trace) = (view.token, view.traceparent);
        let token = match credentials {
            None => None,
            Some(bytes) => match TokenBuf::from_bytes(bytes) {
                Ok(text) => Some(text),
                Err(error) => return Err(error),
            },
        };
        let traceparent = match trace {
            None => None,
            Some(bytes) => match TraceParent::from_bytes(bytes) {
                Ok(text) => Some(text),
                Err(error) => return Err(error),
            },
        };
        Ok(UAttributes {
            kind: view.kind,
            id: view.id,
            source: copy_uuri(view.source),
            sink: copy_uuri(view.sink),
            priority: view.priority,
            ttl: view.ttl,
            permission_level: view.permission_level,
            token,
            request_id: view.request_id,
            commstatus: view.commstatus,
            traceparent,
            encoding: view.encoding,
        })
    }

    /// Same-capacity field-wise snapshot directly into destination storage.
    #[inline(never)]
    pub(crate) fn snapshot_into(&self, dst: &mut Self) {
        let view = self.as_attributes_ref();
        dst.copy_fields_from_ref(&view);
    }

    /// Borrow as the header that was copied.
    #[must_use = "borrows the header without side effects"]
    pub fn as_attributes_ref(&self) -> UAttributesRef<'_> {
        UAttributesRef {
            kind: self.kind,
            id: self.id,
            source: self.source(),
            sink: self.sink(),
            priority: self.priority,
            ttl: self.ttl,
            permission_level: self.permission_level,
            token: self.token(),
            request_id: self.request_id,
            commstatus: self.commstatus,
            traceparent: self.traceparent(),
            encoding: self.encoding,
        }
    }

    /// The message type. `None` is the unset type.
    #[must_use]
    pub const fn kind(&self) -> Option<UMessageType> {
        self.kind
    }

    /// The message identifier.
    #[must_use]
    pub const fn id(&self) -> Option<UUID> {
        self.id
    }

    /// The sending endpoint.
    #[must_use]
    pub const fn source(&self) -> Option<&UUri> {
        match &self.source {
            Some(address) => Some(address),
            None => None,
        }
    }

    /// The destination or authority restriction.
    #[must_use]
    pub const fn sink(&self) -> Option<&UUri> {
        match &self.sink {
            Some(address) => Some(address),
            None => None,
        }
    }

    /// The open priority number.
    #[must_use]
    pub const fn priority(&self) -> i32 {
        self.priority
    }

    /// The time to live in milliseconds. Zero is absent.
    #[must_use]
    pub const fn ttl(&self) -> u32 {
        self.ttl
    }

    /// The permission level.
    #[must_use]
    pub const fn permission_level(&self) -> Option<u32> {
        self.permission_level
    }

    /// The request credentials, for explicit use and never for logging.
    #[must_use]
    pub fn token(&self) -> Option<&[u8]> {
        match &self.token {
            Some(text) => Some(text.as_bytes()),
            None => None,
        }
    }

    /// The correlation identifier.
    #[must_use]
    pub const fn request_id(&self) -> Option<UUID> {
        self.request_id
    }

    /// The communication status.
    #[must_use]
    pub const fn commstatus(&self) -> Option<UStatusCode> {
        self.commstatus
    }

    /// The distributed tracing context.
    #[must_use]
    pub fn traceparent(&self) -> Option<&[u8]> {
        match &self.traceparent {
            Some(text) => Some(text.as_bytes()),
            None => None,
        }
    }

    /// The payload encoding.
    #[must_use]
    pub const fn encoding(&self) -> Option<EncodingId> {
        self.encoding
    }

    /// [`UAttributesRef::is_valid_with`] on this header.
    #[must_use]
    pub fn is_valid_with(&self, rules: TraceRules, has_payload: bool) -> bool {
        self.as_attributes_ref().is_valid_with(rules, has_payload)
    }

    /// [`UAttributesRef::is_valid`] on this header.
    #[must_use]
    pub fn is_valid(&self, has_payload: bool) -> bool {
        self.as_attributes_ref().is_valid(has_payload)
    }

    /// [`UAttributesRef::validate_with`] on this header.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks.
    pub fn validate_with(
        &self,
        rules: TraceRules,
        has_payload: bool,
    ) -> Result<(), UAttributesValidationError> {
        self.as_attributes_ref().validate_with(rules, has_payload)
    }

    /// [`UAttributesRef::validate`] on this header.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks.
    pub fn validate(&self, has_payload: bool) -> Result<(), UAttributesValidationError> {
        self.as_attributes_ref().validate(has_payload)
    }
}

/// Field-wise equality; stored text compares its active bytes. Not
/// constant-time, so do not use it to check a credential.
impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> PartialEq
    for UAttributes<TOKEN_CAP, TRACE_CAP>
{
    fn eq(&self, other: &Self) -> bool {
        same_kind(self.kind, other.kind)
            && same_uuid(self.id, other.id)
            && same_uuri(self.source(), other.source())
            && same_uuri(self.sink(), other.sink())
            && self.priority == other.priority
            && self.ttl == other.ttl
            && same_u32(self.permission_level, other.permission_level)
            && same_text(self.token(), other.token())
            && same_uuid(self.request_id, other.request_id)
            && same_status(self.commstatus, other.commstatus)
            && same_text(self.traceparent(), other.traceparent())
            && same_encoding(self.encoding, other.encoding)
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> Eq for UAttributes<TOKEN_CAP, TRACE_CAP> {}
