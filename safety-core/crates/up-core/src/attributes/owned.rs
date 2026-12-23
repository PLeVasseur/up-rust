// SPDX-License-Identifier: Apache-2.0
//! Owned headers.

use super::header::{
    same_encoding, same_kind, same_status, same_text, same_u32, same_uuid, same_uuri,
};
use super::{
    EncodingId, TokenBuf, TraceParent, TraceRules, UAttributesError, UAttributesRef,
    UAttributesValidationError, UMessageType, DEFAULT_TOKEN_CAPACITY, DEFAULT_TRACEPARENT_CAPACITY,
};
use crate::status::UStatusCode;
use crate::uri::UUri;
use crate::uuid::UUID;

/// An owned header. The token is stored in a [`TokenBuf<TOKEN_CAP>`](TokenBuf)
/// and the traceparent in a [`TraceParent<TRACE_CAP>`](TraceParent). The fields
/// are private, so a value can only be built by [`UAttributes::from_ref`],
/// which refuses text that does not fit.
///
/// ```
/// use up_core::{UAttributes, UAttributesError, UAttributesRef};
///
/// # fn main() -> Result<(), UAttributesError> {
/// let jwt = [b'j'; 1500];
/// let view = UAttributesRef { token: Some(&jwt), ..UAttributesRef::empty() };
/// let owned: UAttributes = UAttributes::from_ref(&view)?;
/// assert!(owned.as_attributes_ref() == view);
///
/// let refused = UAttributes::<1024>::from_ref(&view).err();
/// assert_eq!(refused, Some(UAttributesError::TokenTooLong));
/// # Ok(())
/// # }
/// ```
///
/// The default `UAttributes<2048, 128>` stores about 2.5 KiB inline.
/// [`Self::from_ref`] can need roughly twice the header size on the stack
/// while constructing the result. The 4096-byte ELF budget covers only the
/// linked probe specializations, which borrow the default header and build
/// smaller ones. Measure the chosen capacities in the target caller.
/// The header is move-only and can be read through a borrow:
///
/// ```compile_fail,E0382
/// fn duplicate(header: up_core::UAttributes) -> [up_core::UAttributes; 2] {
///     [header, header]
/// }
/// ```
#[must_use]
pub struct UAttributes<
    const TOKEN_CAP: usize = DEFAULT_TOKEN_CAPACITY,
    const TRACE_CAP: usize = DEFAULT_TRACEPARENT_CAPACITY,
> {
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

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> UAttributes<TOKEN_CAP, TRACE_CAP> {
    /// Copy a borrowed header.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] if the token exceeds `TOKEN_CAP`
    /// bytes, otherwise [`UAttributesError::TraceParentTooLong`] if the
    /// traceparent exceeds `TRACE_CAP`. Nothing is shortened.
    #[must_use = "handle text that does not fit"]
    pub fn from_ref(view: &UAttributesRef<'_>) -> Result<Self, UAttributesError> {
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

    /// Same-capacity storage for a transport slot. Every inline byte comes
    /// from the original bounded buffer, including its zeroed unused tail.
    #[inline(always)]
    pub(crate) fn snapshot(&self) -> Self {
        Self {
            kind: self.kind,
            id: self.id,
            source: copy_uuri(self.source()),
            sink: copy_uuri(self.sink()),
            priority: self.priority,
            ttl: self.ttl,
            permission_level: self.permission_level,
            token: match &self.token {
                Some(t) => Some(t.snapshot()),
                None => None,
            },
            request_id: self.request_id,
            commstatus: self.commstatus,
            traceparent: match &self.traceparent {
                Some(t) => Some(t.clone()),
                None => None,
            },
            encoding: self.encoding,
        }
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
