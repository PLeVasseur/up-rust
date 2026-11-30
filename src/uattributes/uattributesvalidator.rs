/********************************************************************************
 * Copyright (c) 2023 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

use crate::prelude::*;
use crate::{UAttributes, UMessageType, UPriority, UUri};

use crate::UAttributesError;

/// *Role: standalone utility validating message attributes per message kind; used by transports at boundaries — see the [trait map](crate::guide::trait_map).*
///
/// `UAttributes` is the struct that defines the Payload. It serves as the configuration for various aspects
/// like time to live, priority, security tokens, and more. Each variant of `UAttributes` defines a different
/// type of message payload. The payload could represent a simple published payload with some state change,
/// an RPC request payload, or an RPC response payload.
///
/// `UAttributesValidator` is a trait implemented by all validators for `UAttributes`. It provides functionality
/// to help validate that a given `UAttributes` instance is correctly configured to define the Payload.
pub trait UAttributesValidator: Send {
    /// Checks if a given set of attributes complies with the rules specified for
    /// the type of message they describe.
    ///
    /// # Errors
    ///
    /// Returns an error if the attributes are not consistent with the rules specified for the message type.
    fn validate(&self, attributes: &UAttributes) -> Result<(), UAttributesError>;

    /// Verifies that this validator is appropriate for a set of attributes.
    ///
    /// # Errors
    ///
    /// Returns an error if [`UAttributes::type_`] does not match the type returned by [`UAttributesValidator::message_type`].
    fn validate_type(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        let expected_type = self.message_type();
        if expected_type == attributes.type_() {
            Ok(())
        } else {
            Err(UAttributesError::validation_error(format!(
                "Wrong Message Type [expected {}, got {}]",
                expected_type.to_cloudevent_type(),
                attributes.type_().to_cloudevent_type()
            )))
        }
    }

    /// Returns the type of message that this validator can be used with.
    fn message_type(&self) -> UMessageType;

    /// Verifies that a set of attributes contains a valid source URI.
    ///
    /// # Errors
    ///
    /// If the [`UAttributes::source`] property does not contain a valid URI as required by the type
    /// of message, an error is returned.
    fn validate_source(&self, attributes: &UAttributes) -> Result<(), UAttributesError>;

    /// Verifies that a set of attributes contains a valid sink URI.
    ///
    /// # Errors
    ///
    /// If the [`UAttributes::sink`] property does not contain a valid URI as required by the type
    /// of message, an error is returned.
    fn validate_sink(&self, attributes: &UAttributes) -> Result<(), UAttributesError>;
}

/// Verifies that a set of attributes contains a priority that is appropriate for an RPC request message.
///
/// # Errors
///
/// If [`UAttributes::priority`] contains a value that is less [`UPriority::UPRIORITY_CS4`].
// [impl->dsn~up-attributes-request-priority~1]
pub fn validate_rpc_priority(attributes: &UAttributes) -> Result<(), UAttributesError> {
    attributes
        .priority()
        .ok_or_else(|| {
            UAttributesError::ValidationError("RPC message must have a priority".to_string())
        })
        .and_then(|prio| {
            if prio < UPriority::CS4 {
                Err(UAttributesError::ValidationError(
                    "RPC message must have a priority of at least CS4".to_string(),
                ))
            } else {
                Ok(())
            }
        })
}

/// Enum that hold the implementations of uattributesValidator according to type.
#[derive(Debug)]
pub enum UAttributesValidators {
    /// Validates publish-message attributes.
    Publish,
    /// Validates notification-message attributes.
    Notification,
    /// Validates request-message attributes.
    Request,
    /// Validates response-message attributes.
    Response,
}

impl UAttributesValidators {
    /// Gets the validator corresponding to this enum value.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UAttributesValidators, UMessageBuilder, UUri};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let topic = UUri::try_from("//my-vehicle/D45/1/23/A001")?;
    /// let msg = UMessageBuilder::publish(topic).build()?;
    /// let validator = UAttributesValidators::Publish.validator();
    /// assert!(validator.validate(msg.attributes()).is_ok());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn validator(&self) -> Box<dyn UAttributesValidator> {
        match self {
            UAttributesValidators::Publish => Box::new(PublishValidator),
            UAttributesValidators::Notification => Box::new(NotificationValidator),
            UAttributesValidators::Request => Box::new(RequestValidator),
            UAttributesValidators::Response => Box::new(ResponseValidator),
        }
    }

    /// Gets a validator that can be used to check a given set of attributes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UAttributesValidators, UMessageBuilder, UMessageType, UUri};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let topic = UUri::try_from("//my-vehicle/D45/1/23/A001")?;
    /// let msg = UMessageBuilder::publish(topic).build()?;
    /// let validator = UAttributesValidators::validator_for_attributes(msg.attributes());
    /// assert!(validator.validate(msg.attributes()).is_ok());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn validator_for_attributes(attributes: &UAttributes) -> Box<dyn UAttributesValidator> {
        Self::validator_for(attributes.type_())
    }

    /// Gets a validator that can be used to check attributes of a given type of message.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UAttributesValidators, UMessageBuilder, UMessageType, UUri};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let topic = UUri::try_from("//my-vehicle/D45/1/23/A001")?;
    /// let msg = UMessageBuilder::publish(topic).build()?;
    /// let validator = UAttributesValidators::validator_for(UMessageType::Publish);
    /// assert!(validator.validate(msg.attributes()).is_ok());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn validator_for(message_type: UMessageType) -> Box<dyn UAttributesValidator> {
        match message_type {
            UMessageType::Publish => Box::new(PublishValidator),
            UMessageType::Notification => Box::new(NotificationValidator),
            UMessageType::Request => Box::new(RequestValidator),
            UMessageType::Response => Box::new(ResponseValidator),
        }
    }
}

/// Validates attributes describing a Publish message.
#[derive(Debug)]
pub struct PublishValidator;

impl UAttributesValidator for PublishValidator {
    fn message_type(&self) -> UMessageType {
        UMessageType::Publish
    }

    /// Checks if a given set of attributes complies with the rules specified for
    /// publish messages.
    ///
    /// # Errors
    ///
    /// Returns an error if any of the following checks fail for the given attributes:
    ///
    /// * [`UAttributesValidator::validate_type`]
    /// * [`UAttributesValidator::validate_source`]
    /// * [`UAttributesValidator::validate_sink`]
    fn validate(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        let error_message = vec![
            self.validate_type(attributes),
            self.validate_source(attributes),
            self.validate_sink(attributes),
        ]
        .into_iter()
        .filter_map(Result::err)
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ");

        if error_message.is_empty() {
            Ok(())
        } else {
            Err(UAttributesError::validation_error(error_message))
        }
    }

    /// Verifies that attributes for a publish message contain a valid source URI.
    ///
    /// # Errors
    ///
    /// Returns an error if the [`UAttributes::source`] property does not contain a valid topic according to
    /// [`UUri::verify_event`].
    fn validate_source(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-publish-source~2]
        attributes
            .source()
            .verify_event()
            .map_err(|e| UAttributesError::validation_error(format!("Invalid source URI: {e}")))
    }

    /// Verifies that attributes for a publish message either contain no sink URI, or
    /// contain a sink URI in the form that a uStreamer may set to indicate the authority
    /// of remote subscribers to the topic.
    ///
    /// The accepted form is the one for which
    /// [`up_rust_core::frame::header::is_publish_routing_sink`] returns `true`: a
    /// non-empty authority name that is not the wildcard `*`, and the wildcard value in
    /// the entity type, entity instance, major version and resource ID.
    ///
    /// This checks the form of the sink only. Attributes do not identify the uEntity that
    /// set the sink, so this check neither establishes that it was a uStreamer nor
    /// authorizes routing to that authority.
    ///
    /// Native frame metadata accepts the same sink:
    /// [`UAttributes::try_project_to_frame_metadata`] keeps it, and the classic carriage
    /// and the protobuf whole-frame envelope carry it unchanged. Acceptance by a
    /// validator or by frame metadata does not admit the message to a route: the local
    /// native Publish route refuses a frame with any sink, native Publish route setup
    /// (`TxTemplate::route`) refuses a route definition with one, and a listener or
    /// carrier route receives it only through a sink filter that matches it.
    ///
    /// # Errors
    ///
    /// Returns a validation error with the text "The sink URI of a publish message must
    /// have a non-empty, non-wildcard authority name and wildcards in all other fields" if
    /// the [`UAttributes::sink`] property contains a URI that
    ///
    /// * has an empty authority name or the wildcard authority name `*`, or
    /// * has a value other than the wildcard in its entity type, entity instance, major
    ///   version or resource ID.
    fn validate_sink(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-publish-sink~1]
        match attributes.sink.as_ref() {
            None => Ok(()),
            Some(sink) if up_rust_core::frame::header::is_publish_routing_sink(sink) => Ok(()),
            Some(_) => Err(UAttributesError::validation_error(
                "The sink URI of a publish message must have a non-empty, non-wildcard authority name and wildcards in all other fields",
            )),
        }
    }
}

/// Validates attributes describing a Notification message.
#[derive(Debug)]
pub struct NotificationValidator;

impl UAttributesValidator for NotificationValidator {
    fn message_type(&self) -> UMessageType {
        UMessageType::Notification
    }

    /// Checks if a given set of attributes complies with the rules specified for
    /// notification messages.
    ///
    /// # Errors
    ///
    /// Returns an error if any of the following checks fail for the given attributes:
    ///
    /// * [`UAttributesValidator::validate_type`]
    /// * [`UAttributesValidator::validate_source`]
    /// * [`UAttributesValidator::validate_sink`]
    fn validate(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        let error_message = vec![
            self.validate_type(attributes),
            self.validate_source(attributes),
            self.validate_sink(attributes),
        ]
        .into_iter()
        .filter_map(Result::err)
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ");

        if error_message.is_empty() {
            Ok(())
        } else {
            Err(UAttributesError::validation_error(error_message))
        }
    }

    /// Verifies that attributes for a notification message contain a source URI.
    ///
    /// # Errors
    ///
    /// Returns an error if the [`UAttributes::source`] property does not contain a valid topic according to
    /// [`UUri::verify_event`].
    fn validate_source(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-notification-source~2]
        attributes
            .source()
            .verify_event()
            .map_err(|e| UAttributesError::validation_error(format!("Invalid source URI: {e}")))
    }

    /// Verifies that attributes for a notification message contain a sink URI.
    ///
    /// # Errors
    ///
    /// Returns an error
    ///
    /// * if the attributes do not contain a sink URI, or
    /// * if the sink is not a valid destination according to [`UUri::is_notification_destination`], or
    /// * if the sink URI contains any wildcards.
    fn validate_sink(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-notification-sink~2]
        if let Some(sink) = attributes.sink() {
            if !sink.is_notification_destination() {
                Err(UAttributesError::validation_error(
                    "Destination's resource ID must be 0",
                ))
            } else {
                sink.verify_no_wildcards().map_err(|e| {
                    UAttributesError::validation_error(format!("Invalid sink URI: {e}"))
                })
            }
        } else {
            Err(UAttributesError::validation_error(
                "Attributes for a notification message must contain a sink URI",
            ))
        }
    }
}

/// Validate `UAttributes` with type `UMessageType::Request`
#[derive(Debug)]
pub struct RequestValidator;

impl RequestValidator {
    /// Verifies that a set of attributes representing an RPC request contain a valid time-to-live.
    ///
    /// # Errors
    ///
    /// Returns an error if [`UAttributes::ttl`] (time-to-live) is empty or contains a value less than 1.
    pub fn validate_ttl(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-request-ttl~1]
        match attributes.ttl {
            Some(ttl) if ttl > 0 => Ok(()),
            Some(invalid_ttl) => Err(UAttributesError::validation_error(format!(
                "RPC request message's TTL must be a positive integer [{invalid_ttl}]"
            ))),
            None => Err(UAttributesError::validation_error(
                "RPC request message must contain a TTL",
            )),
        }
    }
}

impl UAttributesValidator for RequestValidator {
    fn message_type(&self) -> UMessageType {
        UMessageType::Request
    }

    /// Checks if a given set of attributes complies with the rules specified for
    /// RPC request messages.
    ///
    /// # Errors
    ///
    /// Returns an error if any of the following checks fail for the given attributes:
    ///
    /// * [`UAttributesValidator::validate_type`]
    /// * [`RequestValidator::validate_ttl`]
    /// * [`UAttributesValidator::validate_source`]
    /// * [`UAttributesValidator::validate_sink`]
    /// * `validate_rpc_priority`
    fn validate(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        let error_message = vec![
            self.validate_type(attributes),
            self.validate_ttl(attributes),
            self.validate_source(attributes),
            self.validate_sink(attributes),
            validate_rpc_priority(attributes),
        ]
        .into_iter()
        .filter_map(Result::err)
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ");

        if error_message.is_empty() {
            Ok(())
        } else {
            Err(UAttributesError::validation_error(error_message))
        }
    }

    /// Verifies that attributes for a message representing an RPC request contain a reply-to-address.
    ///
    /// # Errors
    ///
    /// Returns an error if the [`UAttributes::source`] property does not contain a valid reply-to-address according to
    /// [`UUri::verify_rpc_response`].
    fn validate_source(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-request-source~2]
        attributes
            .source()
            .verify_rpc_response()
            .map_err(|e| UAttributesError::validation_error(format!("Invalid source URI: {e}")))
    }

    /// Verifies that attributes for a message representing an RPC request indicate the method to invoke.
    ///
    /// # Errors
    ///
    /// Returns an erro if the [`UAttributes::sink`] property does not contain a URI representing a method according to
    /// [`UUri::verify_rpc_method`].
    fn validate_sink(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-request-sink~2]
        if let Some(sink) = attributes.sink.as_ref() {
            UUri::verify_rpc_method(sink)
                .map_err(|e| UAttributesError::validation_error(format!("Invalid sink URI: {e}")))
        } else {
            Err(UAttributesError::validation_error("Attributes for a request message must contain a method-to-invoke in the sink property"))
        }
    }
}

/// Validate `UAttributes` with type `UMessageType::Response`
#[derive(Debug)]
pub struct ResponseValidator;

impl ResponseValidator {
    /// Verifies that the attributes contain a request ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the attributes do not contain a request ID.
    pub fn validate_reqid(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        if attributes.reqid.as_ref().is_none() {
            Err(UAttributesError::validation_error("Request ID is missing"))
        } else {
            Ok(())
        }
    }
}

impl UAttributesValidator for ResponseValidator {
    fn message_type(&self) -> UMessageType {
        UMessageType::Response
    }

    /// Checks if a given set of attributes complies with the rules specified for
    /// RPC response messages.
    ///
    /// # Errors
    ///
    /// Returns an error if any of the following checks fail for the given attributes:
    ///
    /// * [`UAttributesValidator::validate_type`]
    /// * [`UAttributesValidator::validate_source`]
    /// * [`UAttributesValidator::validate_sink`]
    /// * [`ResponseValidator::validate_reqid`]
    /// * `validate_rpc_priority`
    fn validate(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        let error_message = vec![
            self.validate_type(attributes),
            self.validate_source(attributes),
            self.validate_sink(attributes),
            self.validate_reqid(attributes),
            validate_rpc_priority(attributes),
        ]
        .into_iter()
        .filter_map(Result::err)
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ");

        if error_message.is_empty() {
            Ok(())
        } else {
            Err(UAttributesError::validation_error(error_message))
        }
    }

    /// Verifies that attributes for a message representing an RPC response indicate the method that has
    /// been invoked.
    ///  
    /// # Errors
    ///
    /// Returns an error if the [`UAttributes::source`] property does not contain a URI representing a method according to
    /// [`UUri::verify_rpc_method`].
    fn validate_source(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-response-source~2]
        attributes
            .source()
            .verify_rpc_method()
            .map_err(|e| UAttributesError::validation_error(format!("Invalid source URI: {e}")))
    }

    /// Verifies that attributes for a message representing an RPC response contain a valid
    /// reply-to-address.
    ///
    /// # Errors
    ///
    /// Returns an error if the [`UAttributes::sink`] property does not contain a valid reply-to-address according to
    /// [`UUri::verify_rpc_response`].
    fn validate_sink(&self, attributes: &UAttributes) -> Result<(), UAttributesError> {
        // [impl->dsn~up-attributes-response-sink~2]
        if let Some(sink) = &attributes.sink.as_ref() {
            UUri::verify_rpc_response(sink)
                .map_err(|e| UAttributesError::validation_error(format!("Invalid sink URI: {e}")))
        } else {
            Err(UAttributesError::validation_error("Missing Sink"))
        }
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{uattributes::TokenString, UCode, UPriority, UUri, UUID};

    #[test_case(UMessageType::Publish, UMessageType::Publish; "succeeds for Publish message")]
    #[test_case(UMessageType::Notification, UMessageType::Notification; "succeeds for Notification message")]
    #[test_case(UMessageType::Request, UMessageType::Request; "succeeds for Request message")]
    #[test_case(UMessageType::Response, UMessageType::Response; "succeeds for Response message")]
    fn test_get_validator_returns_matching_validator(
        message_type: UMessageType,
        expected_validator_type: UMessageType,
    ) {
        let validator: Box<dyn UAttributesValidator> =
            UAttributesValidators::validator_for(message_type);
        assert_eq!(validator.message_type(), expected_validator_type);
    }

    #[test_case(publish_topic(), None, None, true; "succeeds for topic only")]
    // [utest->dsn~up-attributes-publish-sink~1]
    #[test_case(publish_topic(), Some(destination()), None, false; "fails for message containing destination")]
    #[test_case(publish_topic(), None, Some(100), true; "succeeds for valid attributes")]
    // [utest->dsn~up-attributes-publish-source~1]
    #[test_case(uuri(0x0001_abcd, 0x0000), None, None, false; "fails for source with resource ID 0")]
    // [utest->dsn~up-attributes-publish-source~1]
    #[test_case(uuri(0x0001_abcd, 0x7999), None, None, false; "fails for source with RPC method resource ID")]
    // [utest->dsn~up-attributes-publish-source~1]
    #[test_case(uuri(0x0001_abcd, 0xFFFF), None, None, false; "fails for source with wildcard resource ID")]
    fn test_validate_attributes_for_publish_message(
        source: UUri,
        sink: Option<UUri>,
        ttl: Option<u32>,
        expected_result: bool,
    ) {
        let attributes = UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: UPriority::CS1.into(),
            reqid: None,
            sink,
            source,
            token: None,
            traceparent: None,
            ttl,
            type_: UMessageType::Publish,
        };
        let validator = UAttributesValidators::Publish.validator();
        let status = validator.validate(&attributes);
        assert!(status.is_ok() == expected_result);
        if status.is_ok() {
            assert!(UAttributesValidators::Notification
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Request
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Response
                .validator()
                .validate(&attributes)
                .is_err());
        }
    }

    const PUBLISH_SINK_ERROR: &str = "The sink URI of a publish message must have a non-empty, non-wildcard authority name and wildcards in all other fields";

    /// The Publish sink check, one case per accepted form and per field of the routing
    /// sink form. Each case keeps the valid topic of `publish_topic()` and sets only the
    /// sink, so an error can come only from the sink check. Oracle: for `None`,
    /// `validate_sink` and `validate` return `Ok`; otherwise `validate_sink` returns a
    /// `ValidationError` with exactly the given text and `validate` reports exactly that
    /// text and no other. Not established: who set the sink, or any transport's handling
    /// of it.
    #[test_case(None, None; "accepts an absent sink")]
    #[test_case(Some(sink_uri("vcu.othervin", 0xFFFF_FFFF, 0xFF, 0xFFFF)), None; "accepts a routing sink with a concrete authority and wildcards in all other fields")]
    #[test_case(Some(sink_uri("", 0xFFFF_FFFF, 0xFF, 0xFFFF)), Some(PUBLISH_SINK_ERROR); "refuses a sink with an empty authority")]
    #[test_case(Some(sink_uri("*", 0xFFFF_FFFF, 0xFF, 0xFFFF)), Some(PUBLISH_SINK_ERROR); "refuses a sink with the wildcard authority")]
    #[test_case(Some(sink_uri("vcu.othervin", 0xFFFF_0001, 0xFF, 0xFFFF)), Some(PUBLISH_SINK_ERROR); "refuses a sink with a concrete entity type")]
    #[test_case(Some(sink_uri("vcu.othervin", 0x0001_FFFF, 0xFF, 0xFFFF)), Some(PUBLISH_SINK_ERROR); "refuses a sink with a concrete entity instance")]
    #[test_case(Some(sink_uri("vcu.othervin", 0xFFFF_FFFF, 0x01, 0xFFFF)), Some(PUBLISH_SINK_ERROR); "refuses a sink with a concrete major version")]
    #[test_case(Some(sink_uri("vcu.othervin", 0xFFFF_FFFF, 0xFF, 0x0000)), Some(PUBLISH_SINK_ERROR); "refuses a sink with resource ID 0")]
    #[test_case(Some(sink_uri("vcu.othervin", 0xFFFF_FFFF, 0xFF, 0x8001)), Some(PUBLISH_SINK_ERROR); "refuses a sink with a topic resource ID")]
    #[test_case(Some(destination()), Some(PUBLISH_SINK_ERROR); "refuses a concrete destination")]
    fn publish_sink_check_has_exact_outcome(sink: Option<UUri>, expected_error: Option<&str>) {
        let attributes = UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: UPriority::CS1.into(),
            reqid: None,
            sink,
            source: publish_topic(),
            token: None,
            traceparent: None,
            ttl: None,
            type_: UMessageType::Publish,
        };
        let validator = UAttributesValidators::Publish.validator();
        let sink_result = validator.validate_sink(&attributes);
        let validate_result = validator.validate(&attributes);
        match expected_error {
            None => {
                assert!(
                    sink_result.is_ok(),
                    "validate_sink must accept the sink, got {sink_result:?}"
                );
                assert!(
                    validate_result.is_ok(),
                    "validate must accept the message, got {validate_result:?}"
                );
            }
            Some(text) => {
                assert!(
                    matches!(&sink_result, Err(UAttributesError::ValidationError(actual)) if actual == text),
                    "validate_sink must refuse the sink with a ValidationError of exactly {text:?}, got {sink_result:?}"
                );
                let expected = format!("Validation failure: {text}");
                assert!(
                    matches!(&validate_result, Err(UAttributesError::ValidationError(actual)) if *actual == expected),
                    "validate must report exactly {expected:?}, got {validate_result:?}"
                );
            }
        }
    }

    /// A Publish message with the routing sink passes the message validation that
    /// `UMessage::new` runs, and native frame metadata keeps the sink. Oracle:
    /// `UMessage::new` returns `Ok` with the sink kept; the attribute and message
    /// projections both return metadata whose sink is exactly that sink, and the
    /// projection back to a message returns a message equal to the original.
    /// Not established: any transport's handling of the sink.
    #[test]
    fn publish_with_routing_sink_is_a_valid_message_that_frame_projection_keeps() {
        let sink = sink_uri("vcu.othervin", 0xFFFF_FFFF, 0xFF, 0xFFFF);
        let attributes = UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: None,
            reqid: None,
            sink: Some(sink.clone()),
            source: publish_topic(),
            token: None,
            traceparent: None,
            ttl: None,
            type_: UMessageType::Publish,
        };
        let message = crate::UMessage::new(attributes.clone(), None)
            .expect("a publish message with the routing sink must pass validation");
        assert_eq!(message.sink(), Some(&sink));
        let from_attributes = attributes
            .try_project_to_frame_metadata()
            .expect("attribute projection must keep the routing sink");
        assert_eq!(from_attributes.sink(), Some(&sink));
        let from_message = crate::frame::metadata::try_project_umessage_to_frame_metadata(&message)
            .expect("message projection must keep the routing sink");
        assert_eq!(from_message, from_attributes);
        let round_trip = crate::frame::metadata::try_project_frame_to_umessage(from_message, None)
            .expect("the frame metadata must project back to a message");
        assert_eq!(round_trip, message);
    }

    // [utest->dsn~up-attributes-notification-sink~1]
    #[test_case(origin(), None, None, false; "fails for missing destination")]
    #[test_case(origin(), Some(destination()), None, true; "succeeds for both origin and destination")]
    #[test_case(origin(), Some(destination()), Some(100), true; "succeeds for valid attributes")]
    // [utest->dsn~up-attributes-notification-source~1]
    #[test_case(uuri(0x0001_abcd, 0x0000), Some(destination()), None, false; "fails for origin with resource ID 0")]
    // [utest->dsn~up-attributes-notification-source~1]
    #[test_case(uuri(0x0001_abcd, 0x7999), Some(destination()), None, false; "fails for origin with non-topic resource ID")]
    // [utest->dsn~up-attributes-notification-source~1]
    #[test_case(uuri(0x0001_abcd, 0xFFFF), Some(destination()), None, false; "fails for origin with wildcard resource ID")]
    // [utest->dsn~up-attributes-notification-sink~1]
    #[test_case(origin(), Some(uuri(0x0001_abcd, 0x7999)), None, false; "fails for destination with RPC method resource ID")]
    // [utest->dsn~up-attributes-notification-sink~1]
    #[test_case(origin(), Some(uuri(0x0001_abcd, 0x8000)), None, false; "fails for destination with topic resource ID")]
    // [utest->dsn~up-attributes-notification-sink~1]
    #[test_case(origin(), Some(uuri(0x0001_abcd, 0xFFFF)), None, false; "fails for destination with wildcard resource ID")]
    fn test_validate_attributes_for_notification_message(
        source: UUri,
        sink: Option<UUri>,
        ttl: Option<u32>,
        expected_result: bool,
    ) {
        let attributes = UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: UPriority::CS1.into(),
            reqid: None,
            sink,
            source,
            token: None,
            traceparent: None,
            ttl,
            type_: UMessageType::Notification,
        };
        let validator = UAttributesValidators::Notification.validator();
        let status = validator.validate(&attributes);
        assert!(status.is_ok() == expected_result);
        if status.is_ok() {
            assert!(UAttributesValidators::Publish
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Request
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Response
                .validator()
                .validate(&attributes)
                .is_err());
        }
    }

    #[test_case(Some(method_to_invoke()), reply_to_address(), None, Some(2000), Some(UPriority::CS4), None, true; "succeeds for mandatory attributes")]
    #[test_case(Some(method_to_invoke()), reply_to_address(), Some(1), Some(2000), Some(UPriority::CS4), Some("token"), true; "succeeds for valid attributes")]
    // [utest->dsn~up-attributes-request-source~1]
    #[test_case(Some(method_to_invoke()), uuri(0x0001_abcd, 0x0001), None, Some(2000), Some(UPriority::CS4), None, false; "fails for reply-to-address with resource ID other than 0")]
    // [utest->dsn~up-attributes-request-source~1]
    #[test_case(Some(method_to_invoke()), uuri(0x0001_abcd, 0xFFFF), None, Some(2000), Some(UPriority::CS4), None, false; "fails for reply-to-address with wildcard resource ID")]
    // [utest->dsn~up-attributes-request-sink~1]
    #[test_case(None, reply_to_address(), None, Some(2000), Some(UPriority::CS4), None, false; "fails for missing method-to-invoke")]
    // [utest->dsn~up-attributes-request-sink~1]
    #[test_case(Some(uuri(0x0001_abcd, 0x0000)), reply_to_address(), None, Some(2000), Some(UPriority::CS4), None, false; "fails for method-to-invoke with resource ID 0")]
    // [utest->dsn~up-attributes-request-sink~1]
    #[test_case(Some(uuri(0x0001_abcd, 0x8000)), reply_to_address(), None, Some(2000), Some(UPriority::CS4), None, false; "fails for method-to-invoke with topic resource ID")]
    // [utest->dsn~up-attributes-request-sink~1]
    #[test_case(Some(uuri(0x0001_abcd, 0xFFFF)), reply_to_address(), None, Some(2000), Some(UPriority::CS4), None, false; "fails for method-to-invoke with wildcard resource ID")]
    #[test_case(Some(method_to_invoke()), reply_to_address(), Some(1), Some(2000), None, None, false; "fails for missing priority")]
    #[test_case(Some(method_to_invoke()), reply_to_address(), Some(1), Some(2000), Some(UPriority::CS3), None, false; "fails for invalid priority")]
    // [utest->dsn~up-attributes-request-ttl~1]
    #[test_case(Some(method_to_invoke()), reply_to_address(), Some(1), None, Some(UPriority::CS4), None, false; "fails for missing ttl")]
    // [utest->dsn~up-attributes-request-ttl~1]
    #[test_case(Some(method_to_invoke()), reply_to_address(), Some(1), Some(0), Some(UPriority::CS4), None, false; "fails for ttl = 0")]
    #[test_case(Some(method_to_invoke()), reply_to_address(), Some(1), Some(2000), Some(UPriority::CS4), None, true; "succeeds for valid permission level")]
    #[allow(clippy::too_many_arguments)]
    fn test_validate_attributes_for_rpc_request_message(
        method_to_invoke: Option<UUri>,
        reply_to_address: UUri,
        perm_level: Option<u32>,
        ttl: Option<u32>,
        priority: Option<UPriority>,
        token: Option<&str>,
        expected_result: bool,
    ) {
        let attributes = UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: perm_level,
            priority,
            reqid: None,
            sink: method_to_invoke,
            source: reply_to_address,
            token: token.map(TokenString::from),
            traceparent: None,
            ttl,
            type_: UMessageType::Request,
        };
        let status = UAttributesValidators::Request
            .validator()
            .validate(&attributes);
        assert!(status.is_ok() == expected_result);
        if status.is_ok() {
            assert!(UAttributesValidators::Publish
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Notification
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Response
                .validator()
                .validate(&attributes)
                .is_err());
        }
    }

    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), None, None, Some(UPriority::CS4), true; "succeeds for mandatory attributes")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), Some(UCode::Cancelled), Some(100), Some(UPriority::CS4), true; "succeeds for valid attributes")]
    // [utest->dsn~up-attributes-response-sink~1]
    #[test_case(None, method_to_invoke(), Some(UUID::build()), None, None, Some(UPriority::CS4), false; "fails for missing reply-to-address")]
    // [utest->dsn~up-attributes-response-sink~1]
    #[test_case(Some(uuri(0x0001_abcd, 0x0001)), method_to_invoke(), Some(UUID::build()), None, None, Some(UPriority::CS4), false; "fails for reply-to-address with resource ID other than 0")]
    // [utest->dsn~up-attributes-response-sink~1]
    #[test_case(Some(uuri(0x0001_abcd, 0xFFFF)), method_to_invoke(), Some(UUID::build()), None, None, Some(UPriority::CS4), false; "fails for reply-to-address with wildcard resource ID")]
    // [utest->dsn~up-attributes-response-source~1]
    #[test_case(Some(reply_to_address()), uuri(0x0001_abcd, 0x0000), Some(UUID::build()), None, None, Some(UPriority::CS4), false; "fails for invoked-method with resource ID 0")]
    // [utest->dsn~up-attributes-response-source~1]
    #[test_case(Some(reply_to_address()), uuri(0x0001_abcd, 0x8000), Some(UUID::build()), None, None, Some(UPriority::CS4), false; "fails for invoked-method with topic resource ID")]
    // [utest->dsn~up-attributes-response-source~1]
    #[test_case(Some(reply_to_address()), uuri(0x0001_abcd, 0xFFFF), Some(UUID::build()), None, None, Some(UPriority::CS4), false; "fails for invoked-method with wildcard resource ID")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), Some(UCode::Cancelled), None, Some(UPriority::CS4), true; "succeeds for valid commstatus")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), None, Some(100), Some(UPriority::CS4), true; "succeeds for ttl > 0)")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), None, Some(0), Some(UPriority::CS4), true; "succeeds for ttl = 0")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), Some(UCode::Cancelled), Some(100), None, false; "fails for missing priority")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), Some(UUID::build()), Some(UCode::Cancelled), Some(100), Some(UPriority::CS3), false; "fails for invalid priority")]
    #[test_case(Some(reply_to_address()), method_to_invoke(), None, None, None, Some(UPriority::CS4), false; "fails for missing request id")]
    #[allow(clippy::too_many_arguments)]
    fn test_validate_attributes_for_rpc_response_message(
        reply_to_address: Option<UUri>,
        invoked_method: UUri,
        reqid: Option<UUID>,
        commstatus: Option<UCode>,
        ttl: Option<u32>,
        priority: Option<UPriority>,
        expected_result: bool,
    ) {
        let attributes = UAttributes {
            commstatus,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority,
            reqid,
            sink: reply_to_address,
            source: invoked_method,
            token: None,
            traceparent: None,
            ttl,
            type_: UMessageType::Response,
        };
        let status = UAttributesValidators::Response
            .validator()
            .validate(&attributes);
        assert!(status.is_ok() == expected_result);
        if status.is_ok() {
            assert!(UAttributesValidators::Publish
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Notification
                .validator()
                .validate(&attributes)
                .is_err());
            assert!(UAttributesValidators::Request
                .validator()
                .validate(&attributes)
                .is_err());
        }
    }

    fn uuri(entity_id: u32, resource_id: u16) -> UUri {
        UUri::try_from_parts("vcu.somevin", entity_id, 0x02, resource_id)
            .expect("failed to create URI with resource ID")
    }

    fn publish_topic() -> UUri {
        uuri(0x0001_5410, 0xa010)
    }

    fn origin() -> UUri {
        uuri(0x0001_3c00, 0x9a00)
    }

    fn destination() -> UUri {
        uuri(0x0001_3d07, 0x0000)
    }

    fn sink_uri(authority: &str, entity_id: u32, version: u8, resource_id: u16) -> UUri {
        UUri::try_from_parts(authority, entity_id, version, resource_id)
            .expect("failed to create sink URI")
    }

    fn reply_to_address() -> UUri {
        uuri(0x0001_010b, 0x0000)
    }

    fn method_to_invoke() -> UUri {
        uuri(0x0001_03ae, 0x00e2)
    }
}

/// Validator-level tests of the no-wildcards sentence in the source and sink rules of
/// this repository's `up-spec/basics/uattributes.adoc`: the URI "*MUST NOT* contain any
/// wildcard values in any of its fields". They cover the publish source, the notification
/// source and sink, and the request and response source and sink.
///
/// Each case starts from a control message that `validate`, `validate_source` and
/// `validate_sink` all accept. It sets one field of the source or the sink to that field's
/// wildcard value and expects three outcomes: the check for that URI returns
/// `UAttributesError::ValidationError` with the exact text given, the check for the other
/// URI still accepts the message, and `validate` reports that one text and no other.
///
/// A wildcard resource ID, `0xFFFF`, is also outside the resource-ID range that each of
/// these rules sets, so both of a rule's sentences refuse it. These cases record the text
/// the validator reports and do not attribute the refusal to either sentence. The
/// notification sink, request and response checks test the range first and report the
/// range text. The range test of the publish and notification source checks accepts any
/// resource ID from `0x8000` upwards, so those checks report the wildcard text.
///
/// `UUri::verify_no_wildcards` has its own tests in `src/uri.rs`. These tests check that
/// each validator check refuses a wildcard in the URI it checks, one field at a time; they
/// do not test URIs with more than one wildcard field.
#[cfg(test)]
mod no_wildcards_tests {
    use test_case::test_case;

    use super::*;
    use crate::UUID;

    /// The URI of a message that a case changes.
    #[derive(Clone, Copy, Debug)]
    enum Uri {
        Source,
        Sink,
    }

    /// The UUri field that a case sets to its wildcard value.
    #[derive(Clone, Copy, Debug)]
    enum Field {
        Authority,
        EntityInstance,
        EntityType,
        Version,
        ResourceId,
    }

    fn uuri(entity_id: u32, resource_id: u16) -> UUri {
        UUri::try_from_parts("vcu.somevin", entity_id, 0x02, resource_id)
            .expect("failed to create URI")
    }

    /// A message of the given type that every check of its validator accepts.
    fn control(message_type: UMessageType) -> UAttributes {
        let (source, sink, ttl, reqid, priority) = match message_type {
            UMessageType::Publish => (uuri(0x0001_5410, 0xa010), None, None, None, UPriority::CS1),
            UMessageType::Notification => (
                uuri(0x0001_3c00, 0x9a00),
                Some(uuri(0x0001_3d07, 0x0000)),
                None,
                None,
                UPriority::CS1,
            ),
            UMessageType::Request => (
                uuri(0x0001_010b, 0x0000),
                Some(uuri(0x0001_03ae, 0x00e2)),
                Some(2000),
                None,
                UPriority::CS4,
            ),
            UMessageType::Response => (
                uuri(0x0001_03ae, 0x00e2),
                Some(uuri(0x0001_010b, 0x0000)),
                None,
                Some(UUID::build()),
                UPriority::CS4,
            ),
        };
        UAttributes {
            commstatus: None,
            id: UUID::build(),
            payload_encoding_id: None,
            permission_level: None,
            priority: Some(priority),
            reqid,
            sink,
            source,
            token: None,
            traceparent: None,
            ttl,
            type_: message_type,
        }
    }

    /// A copy of `uri` with `field` set to its wildcard value and every other field kept.
    fn with_wildcard(uri: &UUri, field: Field) -> UUri {
        let mut authority = uri.authority_name();
        let mut instance = uri.ue_instance_id();
        let mut entity_type = uri.ue_type_id();
        let mut version = uri.ue_version_major();
        let mut resource_id = uri.resource_id();
        match field {
            Field::Authority => authority = "*",
            Field::EntityInstance => instance = 0xFFFF,
            Field::EntityType => entity_type = 0xFFFF,
            Field::Version => version = 0xFF,
            Field::ResourceId => resource_id = 0xFFFF,
        }
        let entity_id = (u32::from(instance) << 16) | u32::from(entity_type);
        let wildcard = UUri::try_from_parts(authority, entity_id, version, resource_id)
            .expect("failed to create URI with a wildcard");
        let wildcards = [
            wildcard.has_wildcard_authority(),
            wildcard.has_wildcard_entity_instance(),
            wildcard.has_wildcard_entity_type(),
            wildcard.has_wildcard_version(),
            wildcard.has_wildcard_resource_id(),
        ];
        assert_eq!(
            wildcards.iter().filter(|w| **w).count(),
            1,
            "{wildcard:?} must contain exactly one wildcard, in {field:?}"
        );
        wildcard
    }

    /// The text of a `ValidationError`; any other outcome fails the test.
    fn validation_text(result: Result<(), UAttributesError>, check: &str) -> String {
        match result {
            Err(UAttributesError::ValidationError(text)) => text,
            other => panic!("{check} must return a ValidationError, got {other:?}"),
        }
    }

    #[test_case(UMessageType::Publish; "publish")]
    #[test_case(UMessageType::Notification; "notification")]
    #[test_case(UMessageType::Request; "request")]
    #[test_case(UMessageType::Response; "response")]
    fn control_message_passes_every_check(message_type: UMessageType) {
        let attributes = control(message_type);
        assert!(attributes.source.verify_no_wildcards().is_ok());
        if let Some(sink) = attributes.sink.as_ref() {
            assert!(sink.verify_no_wildcards().is_ok());
        }
        let validator = UAttributesValidators::validator_for(message_type);
        assert!(
            validator.validate_source(&attributes).is_ok(),
            "validate_source must accept the control message"
        );
        assert!(
            validator.validate_sink(&attributes).is_ok(),
            "validate_sink must accept the control message"
        );
        assert!(
            validator.validate(&attributes).is_ok(),
            "validate must accept the control message"
        );
    }

    #[test_case(UMessageType::Publish, Uri::Source, Field::Authority,
        "Invalid source URI: Validation error: Authority must not contain wildcard character [*]";
        "publish source authority reports the wildcard text")]
    #[test_case(UMessageType::Publish, Uri::Source, Field::EntityInstance,
        "Invalid source URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "publish source entity instance reports the wildcard text")]
    #[test_case(UMessageType::Publish, Uri::Source, Field::EntityType,
        "Invalid source URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "publish source entity type reports the wildcard text")]
    #[test_case(UMessageType::Publish, Uri::Source, Field::Version,
        "Invalid source URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "publish source version reports the wildcard text")]
    #[test_case(UMessageType::Publish, Uri::Source, Field::ResourceId,
        "Invalid source URI: Validation error: Resource ID must not be set to wildcard value [0xFFFF]";
        "publish source resource ID reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Source, Field::Authority,
        "Invalid source URI: Validation error: Authority must not contain wildcard character [*]";
        "notification source authority reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Source, Field::EntityInstance,
        "Invalid source URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "notification source entity instance reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Source, Field::EntityType,
        "Invalid source URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "notification source entity type reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Source, Field::Version,
        "Invalid source URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "notification source version reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Source, Field::ResourceId,
        "Invalid source URI: Validation error: Resource ID must not be set to wildcard value [0xFFFF]";
        "notification source resource ID reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Sink, Field::Authority,
        "Invalid sink URI: Validation error: Authority must not contain wildcard character [*]";
        "notification sink authority reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Sink, Field::EntityInstance,
        "Invalid sink URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "notification sink entity instance reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Sink, Field::EntityType,
        "Invalid sink URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "notification sink entity type reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Sink, Field::Version,
        "Invalid sink URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "notification sink version reports the wildcard text")]
    #[test_case(UMessageType::Notification, Uri::Sink, Field::ResourceId,
        "Destination's resource ID must be 0";
        "notification sink resource ID reports the range text")]
    #[test_case(UMessageType::Request, Uri::Source, Field::Authority,
        "Invalid source URI: Validation error: Authority must not contain wildcard character [*]";
        "request source authority reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Source, Field::EntityInstance,
        "Invalid source URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "request source entity instance reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Source, Field::EntityType,
        "Invalid source URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "request source entity type reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Source, Field::Version,
        "Invalid source URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "request source version reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Source, Field::ResourceId,
        "Invalid source URI: Validation error: Resource ID must be 0x0";
        "request source resource ID reports the range text")]
    #[test_case(UMessageType::Request, Uri::Sink, Field::Authority,
        "Invalid sink URI: Validation error: Authority must not contain wildcard character [*]";
        "request sink authority reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Sink, Field::EntityInstance,
        "Invalid sink URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "request sink entity instance reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Sink, Field::EntityType,
        "Invalid sink URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "request sink entity type reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Sink, Field::Version,
        "Invalid sink URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "request sink version reports the wildcard text")]
    #[test_case(UMessageType::Request, Uri::Sink, Field::ResourceId,
        "Invalid sink URI: Validation error: Resource ID must be a value from ]0x0, 0x8000[";
        "request sink resource ID reports the range text")]
    #[test_case(UMessageType::Response, Uri::Source, Field::Authority,
        "Invalid source URI: Validation error: Authority must not contain wildcard character [*]";
        "response source authority reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Source, Field::EntityInstance,
        "Invalid source URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "response source entity instance reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Source, Field::EntityType,
        "Invalid source URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "response source entity type reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Source, Field::Version,
        "Invalid source URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "response source version reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Source, Field::ResourceId,
        "Invalid source URI: Validation error: Resource ID must be a value from ]0x0, 0x8000[";
        "response source resource ID reports the range text")]
    #[test_case(UMessageType::Response, Uri::Sink, Field::Authority,
        "Invalid sink URI: Validation error: Authority must not contain wildcard character [*]";
        "response sink authority reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Sink, Field::EntityInstance,
        "Invalid sink URI: Validation error: Entity instance ID must not be set to wildcard value [0xFFFF0000]";
        "response sink entity instance reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Sink, Field::EntityType,
        "Invalid sink URI: Validation error: Entity type ID must not be set to wildcard value [0xFFFF]";
        "response sink entity type reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Sink, Field::Version,
        "Invalid sink URI: Validation error: Entity version must not be set to wildcard value [0xFF]";
        "response sink version reports the wildcard text")]
    #[test_case(UMessageType::Response, Uri::Sink, Field::ResourceId,
        "Invalid sink URI: Validation error: Resource ID must be 0x0";
        "response sink resource ID reports the range text")]
    fn wildcard_field_is_refused_with_exact_text(
        message_type: UMessageType,
        uri: Uri,
        field: Field,
        expected: &str,
    ) {
        let validator = UAttributesValidators::validator_for(message_type);
        let control = control(message_type);
        assert!(
            validator.validate(&control).is_ok(),
            "validate must accept the control message"
        );

        let mut attributes = control.clone();
        match uri {
            Uri::Source => attributes.source = with_wildcard(&control.source, field),
            Uri::Sink => {
                let sink = control
                    .sink
                    .as_ref()
                    .expect("control message must have a sink");
                attributes.sink = Some(with_wildcard(sink, field));
            }
        }

        let (checked, other) = match uri {
            Uri::Source => (
                validator.validate_source(&attributes),
                validator.validate_sink(&attributes),
            ),
            Uri::Sink => (
                validator.validate_sink(&attributes),
                validator.validate_source(&attributes),
            ),
        };
        assert_eq!(
            validation_text(checked, &format!("the {uri:?} check")),
            expected,
            "the {uri:?} check must refuse a wildcard {field:?} with this text"
        );
        assert!(
            other.is_ok(),
            "the check of the other URI must still accept the message, got {other:?}"
        );
        assert_eq!(
            validation_text(validator.validate(&attributes), "validate"),
            format!("Validation failure: {expected}"),
            "validate must report the {uri:?} refusal and no other"
        );
    }
}
