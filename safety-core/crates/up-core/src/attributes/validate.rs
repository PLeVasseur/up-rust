// SPDX-License-Identifier: Apache-2.0
//! Send validation (`shape`, `validWith`, `valid`, `canSendWith`, `canSend`).

use super::endpoint::{check_endpoint, EndpointRole};
use super::kind::{is_known_priority, is_rpc_priority};
use super::{EndpointError, TraceParentError, TraceRules, UAttributesRef, UMessage, UMessageType};
use crate::diag::{FaultCode, DOMAIN_VALIDATION};
use crate::status::{RefusalCode, UStatusCode};
use crate::uri::UUri;

/// The first rule that a header or message breaks.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum UAttributesValidationError {
    /// The message has no attributes.
    MissingAttributes,
    /// The message type is unset.
    MissingMessageType,
    /// A response was asked for from a header that is not a Request.
    NotRequest,
    /// The priority number is outside `0..=7`.
    PriorityOutOfRange,
    /// The source is absent.
    MissingSource,
    /// The source cannot take the role this message type gives it.
    InvalidSource(EndpointError),
    /// A Notification, Request or Response has no sink.
    MissingSink,
    /// The sink cannot take the role this message type gives it.
    InvalidSink(EndpointError),
    /// The sink of a Publish does more than restrict the authority: it has to
    /// name one authority and leave every other field a wildcard.
    SinkNotAuthorityOnly,
    /// Only a Response has a correlation identifier.
    UnexpectedRequestId,
    /// Only a Response has a communication status.
    UnexpectedCommstatus,
    /// Only a Request has a permission level.
    UnexpectedPermissionLevel,
    /// Only a Request has a token.
    UnexpectedToken,
    /// A Request needs priority CS4, CS5 or CS6.
    PriorityBelowRpc,
    /// A Request needs a time to live above zero.
    MissingTtl,
    /// A Response has no correlation identifier.
    MissingRequestId,
    /// The correlation identifier is not a uProtocol UUID.
    InvalidRequestId,
    /// The message identifier is absent.
    MissingId,
    /// The message identifier is not a uProtocol UUID.
    InvalidId,
    /// The traceparent is neither empty nor accepted by the rules.
    InvalidTraceparent(TraceParentError),
    /// There is a payload but no encoding.
    MissingEncoding,
    /// There is an encoding but no payload.
    UnexpectedEncoding,
}

impl UAttributesValidationError {
    /// Canonical [`RefusalCode`] corresponding to this validation refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        RefusalCode::INVALID_ARGUMENT
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_VALIDATION`].
    pub const fn fault_code(self) -> FaultCode {
        use UAttributesValidationError as E;
        let detail = match self {
            E::MissingAttributes => 1,
            E::MissingMessageType => 2,
            E::NotRequest => 3,
            E::PriorityOutOfRange => 4,
            E::MissingSource => 5,
            E::InvalidSource(_) => 6,
            E::MissingSink => 7,
            E::InvalidSink(_) => 8,
            E::SinkNotAuthorityOnly => 9,
            E::UnexpectedRequestId => 10,
            E::UnexpectedCommstatus => 11,
            E::UnexpectedPermissionLevel => 12,
            E::UnexpectedToken => 13,
            E::PriorityBelowRpc => 14,
            E::MissingTtl => 15,
            E::MissingRequestId => 16,
            E::InvalidRequestId => 17,
            E::MissingId => 18,
            E::InvalidId => 19,
            E::InvalidTraceparent(_) => 20,
            E::MissingEncoding => 21,
            E::UnexpectedEncoding => 22,
        };
        FaultCode::for_domain_refusal(DOMAIN_VALIDATION, detail, self.refusal_code())
    }
}

/// Events come from a topic, requests from a reply address and responses from a method.
fn source_role(kind: UMessageType) -> EndpointRole {
    match kind {
        UMessageType::Request => EndpointRole::Reply,
        UMessageType::Response => EndpointRole::Method,
        _ => EndpointRole::Topic,
    }
}

/// A present address restricts only the authority (`publishSink`).
pub(super) fn check_publish_sink(address: &UUri) -> Result<(), UAttributesValidationError> {
    match address.validate() {
        Ok(()) => {}
        Err(error) => {
            return Err(UAttributesValidationError::InvalidSink(
                EndpointError::Malformed(error),
            ))
        }
    }
    if !address.has_unnamed_authority()
        && !address.has_wildcard_authority()
        && address.has_wildcard_entity_type()
        && address.has_wildcard_entity_instance()
        && address.has_wildcard_version()
        && address.has_wildcard_resource_id()
    {
        Ok(())
    } else {
        Err(UAttributesValidationError::SinkNotAuthorityOnly)
    }
}

impl UAttributesRef<'_> {
    fn check_priority(&self) -> Result<(), UAttributesValidationError> {
        if is_known_priority(self.priority) {
            Ok(())
        } else {
            Err(UAttributesValidationError::PriorityOutOfRange)
        }
    }

    fn check_source(&self, role: &EndpointRole) -> Result<(), UAttributesValidationError> {
        let source = self.source;
        match source {
            None => Err(UAttributesValidationError::MissingSource),
            Some(address) => match check_endpoint(address, role) {
                Ok(()) => Ok(()),
                Err(error) => Err(UAttributesValidationError::InvalidSource(error)),
            },
        }
    }

    fn check_sink(&self, role: &EndpointRole) -> Result<(), UAttributesValidationError> {
        let sink = self.sink;
        match sink {
            None => Err(UAttributesValidationError::MissingSink),
            Some(address) => match check_endpoint(address, role) {
                Ok(()) => Ok(()),
                Err(error) => Err(UAttributesValidationError::InvalidSink(error)),
            },
        }
    }

    /// Neither a correlation identifier nor a communication status.
    fn check_no_reply_fields(&self) -> Result<(), UAttributesValidationError> {
        if self.request_id.is_some() {
            Err(UAttributesValidationError::UnexpectedRequestId)
        } else if self.commstatus.is_some() {
            Err(UAttributesValidationError::UnexpectedCommstatus)
        } else {
            Ok(())
        }
    }

    /// Neither a permission level nor a token.
    fn check_no_credentials(&self) -> Result<(), UAttributesValidationError> {
        if self.permission_level.is_some() {
            Err(UAttributesValidationError::UnexpectedPermissionLevel)
        } else if self.token.is_some() {
            Err(UAttributesValidationError::UnexpectedToken)
        } else {
            Ok(())
        }
    }

    /// The sink of a Publish, if any.
    fn check_authority_sink(&self) -> Result<(), UAttributesValidationError> {
        let sink = self.sink;
        match sink {
            None => Ok(()),
            Some(address) => check_publish_sink(address),
        }
    }

    /// Requests go to a method, and notifications and responses to a reply address.
    fn check_kind_sink(&self, kind: UMessageType) -> Result<(), UAttributesValidationError> {
        match kind {
            UMessageType::Publish => self.check_authority_sink(),
            UMessageType::Request => self.check_sink(&EndpointRole::Method),
            _ => self.check_sink(&EndpointRole::Reply),
        }
    }

    /// No RPC fields at all.
    fn check_event_fields(&self) -> Result<(), UAttributesValidationError> {
        match self.check_no_reply_fields() {
            Ok(()) => self.check_no_credentials(),
            Err(error) => Err(error),
        }
    }

    /// No reply fields, an RPC priority and a positive TTL.
    fn check_request_fields(&self) -> Result<(), UAttributesValidationError> {
        match self.check_no_reply_fields() {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        if !is_rpc_priority(self.priority) {
            Err(UAttributesValidationError::PriorityBelowRpc)
        } else if self.ttl == 0 {
            Err(UAttributesValidationError::MissingTtl)
        } else {
            Ok(())
        }
    }

    /// No credentials and a UUIDv7 correlation identifier.
    fn check_response_fields(&self) -> Result<(), UAttributesValidationError> {
        match self.check_no_credentials() {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        match self.request_id {
            None => Err(UAttributesValidationError::MissingRequestId),
            Some(identifier) => {
                if identifier.is_uprotocol() {
                    Ok(())
                } else {
                    Err(UAttributesValidationError::InvalidRequestId)
                }
            }
        }
    }

    /// Message-specific address, exclusivity, correlation and RPC checks (`shape`). The unset
    /// type has no valid shape.
    fn check_shape(&self) -> Result<(), UAttributesValidationError> {
        let Some(kind) = self.kind else {
            return Err(UAttributesValidationError::MissingMessageType);
        };
        match self.check_source(&source_role(kind)) {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        match self.check_kind_sink(kind) {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        match kind {
            UMessageType::Request => self.check_request_fields(),
            UMessageType::Response => self.check_response_fields(),
            _ => self.check_event_fields(),
        }
    }

    /// A present uProtocol UUID (version 7, RFC 9562 variant).
    fn check_id(&self) -> Result<(), UAttributesValidationError> {
        match self.id {
            None => Err(UAttributesValidationError::MissingId),
            Some(identifier) => {
                if identifier.is_uprotocol() {
                    Ok(())
                } else {
                    Err(UAttributesValidationError::InvalidId)
                }
            }
        }
    }

    /// An absent, empty or accepted traceparent.
    fn check_traceparent(&self, rules: TraceRules) -> Result<(), UAttributesValidationError> {
        let traceparent = self.traceparent;
        match traceparent {
            None => Ok(()),
            Some(text) => {
                if text.is_empty() {
                    return Ok(());
                }
                match rules.validate(text) {
                    Ok(()) => Ok(()),
                    Err(error) => Err(UAttributesValidationError::InvalidTraceparent(error)),
                }
            }
        }
    }

    /// An encoding exactly when there is a payload.
    fn check_encoding(&self, has_payload: bool) -> Result<(), UAttributesValidationError> {
        match self.encoding {
            None => {
                if has_payload {
                    Err(UAttributesValidationError::MissingEncoding)
                } else {
                    Ok(())
                }
            }
            Some(_) => {
                if has_payload {
                    Ok(())
                } else {
                    Err(UAttributesValidationError::UnexpectedEncoding)
                }
            }
        }
    }

    /// Validation under explicit traceparent rules (`validWith`). `has_payload` states whether
    /// the message carries a payload, even an empty one.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks, checked in this order: priority range, message
    /// type, source, sink, the fields that this type requires or excludes, message identifier,
    /// traceparent, encoding.
    pub fn validate_with(
        &self,
        rules: TraceRules,
        has_payload: bool,
    ) -> Result<(), UAttributesValidationError> {
        match self.check_priority() {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        match self.check_shape() {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        match self.check_id() {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        match self.check_traceparent(rules) {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        self.check_encoding(has_payload)
    }

    /// Validation under [`TraceRules::KnownPrefix`] (`valid`).
    ///
    /// ```
    /// use up_core::attributes::{EndpointError, UAttributesValidationError};
    /// use up_core::{UAttributesRef, UMessageType, UUri};
    ///
    /// let method: UUri = "//vehicle-1/10AB/1/1/7".parse()?;
    /// let header = UAttributesRef {
    ///     kind: Some(UMessageType::Publish),
    ///     source: Some(&method),
    ///     ..UAttributesRef::empty()
    /// };
    /// assert_eq!(
    ///     header.validate(false),
    ///     Err(UAttributesValidationError::InvalidSource(EndpointError::NotTopic))
    /// );
    /// # Ok::<(), up_core::uri::UUriError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As for [`UAttributesRef::validate_with`].
    pub fn validate(&self, has_payload: bool) -> Result<(), UAttributesValidationError> {
        self.validate_with(TraceRules::KnownPrefix, has_payload)
    }

    /// Whether [`UAttributesRef::validate_with`] accepts the header.
    #[must_use]
    pub fn is_valid_with(&self, rules: TraceRules, has_payload: bool) -> bool {
        match self.validate_with(rules, has_payload) {
            Ok(()) => true,
            Err(_) => false,
        }
    }

    /// Whether [`UAttributesRef::validate`] accepts the header.
    #[must_use]
    pub fn is_valid(&self, has_payload: bool) -> bool {
        self.is_valid_with(TraceRules::KnownPrefix, has_payload)
    }
}

impl UMessage<'_> {
    /// The first stage of a single submission under `rules` (`canSendWith`).
    ///
    /// # Errors
    ///
    /// [`UAttributesValidationError::MissingAttributes`] without attributes, otherwise as for
    /// [`UAttributesRef::validate_with`].
    pub fn validate_with(&self, rules: TraceRules) -> Result<(), UAttributesValidationError> {
        match &self.attributes {
            Some(header) => header.validate_with(rules, self.payload.is_some()),
            None => Err(UAttributesValidationError::MissingAttributes),
        }
    }

    /// The first stage of a single submission (`canSend`), under [`TraceRules::KnownPrefix`].
    ///
    /// # Errors
    ///
    /// As for [`UMessage::validate_with`].
    pub fn validate(&self) -> Result<(), UAttributesValidationError> {
        self.validate_with(TraceRules::KnownPrefix)
    }

    /// Whether [`UMessage::validate_with`] accepts the message.
    #[must_use]
    pub fn can_send_with(&self, rules: TraceRules) -> bool {
        match self.validate_with(rules) {
            Ok(()) => true,
            Err(_) => false,
        }
    }

    /// Whether [`UMessage::validate`] accepts the message.
    #[must_use]
    pub fn can_send(&self) -> bool {
        self.can_send_with(TraceRules::KnownPrefix)
    }
}
