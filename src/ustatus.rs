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

use std::error::Error;

use bytes::Bytes;

use crate::SerializationError;

pub use up_rust_core::ucode::UCode;

/// The classic conversion on [`UCode`], with its classic error type.
pub trait UCodeExt: Sized {
    /// Converts from the protobuf wire value.
    ///
    /// # Errors
    ///
    /// Returns an error if `value` is not a defined code.
    fn try_from_i32(value: i32) -> Result<Self, SerializationError>;
}

impl UCodeExt for UCode {
    fn try_from_i32(value: i32) -> Result<Self, SerializationError> {
        UCode::from_i32(value)
            .ok_or_else(|| SerializationError::new(format!("unknown UCode value: {value}")))
    }
}

/// Minimal `google.protobuf.Any` carrier: a type URL plus serialized bytes.
#[derive(Debug, Clone, PartialEq)]
#[repr(C)]
pub struct UAny {
    type_url: String,
    value: Bytes,
}

impl UAny {
    /// Creates a carrier from a type URL and serialized value bytes.
    pub fn new<V: Into<Bytes>>(type_url: String, value: V) -> Self {
        UAny {
            type_url,
            value: value.into(),
        }
    }

    /// Returns the type URL identifying the payload type.
    pub fn type_url(&self) -> &str {
        &self.type_url
    }

    /// Returns the serialized value bytes.
    pub fn value(&self) -> &[u8] {
        &self.value
    }
}

/// Operation status: a [`UCode`] with optional message and details.
// [impl->req~ustatus-data-model-impl~2]
#[derive(Debug, Clone, PartialEq)]
#[repr(C)]
pub struct UStatus {
    code: UCode,
    message: Option<String>,
    details: Vec<UAny>,
}

impl From<up_rust_core::transport::StartupError> for UStatus {
    fn from(refusal: up_rust_core::transport::StartupError) -> Self {
        UStatus::fail_with_code(refusal.code(), refusal.to_string())
    }
}

impl UStatus {
    /// Creates a status representing a success.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let status = UStatus::ok();
    /// assert_eq!(status.code(), UCode::Ok);
    /// ```
    #[must_use]
    pub fn ok() -> Self {
        UStatus {
            code: UCode::Ok,
            message: None,
            details: vec![],
        }
    }

    /// Creates a status representing a failure.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let status = UStatus::fail_with_code(UCode::DataLoss, "something went wrong");
    /// assert_eq!(status.code(), UCode::DataLoss);
    /// assert_eq!(status.message().unwrap(), "something went wrong");
    /// ```
    pub fn fail_with_code<M: Into<std::string::String>>(code: UCode, msg: M) -> Self {
        Self::new(code, Some(msg), None)
    }

    /// Creates a status from a code and an optional message.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let status = UStatus::new(UCode::DataLoss, Some("something went wrong"), None);
    /// assert_eq!(status.code(), UCode::DataLoss);
    /// assert_eq!(status.message().unwrap(), "something went wrong");
    /// assert!(status.details().is_empty());
    /// ```
    pub fn new<M: Into<std::string::String>>(
        code: UCode,
        msg: Option<M>,
        details: Option<Vec<UAny>>,
    ) -> Self {
        UStatus {
            code,
            message: msg.map(|m| m.into()),
            details: details.unwrap_or_default(),
        }
    }

    /// Checks if this status represents a failure.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let failed_status = UStatus::fail_with_code(UCode::Internal, "something went wrong");
    /// assert!(failed_status.is_failed());
    ///
    /// let succeeded_status = UStatus::ok();
    /// assert!(!succeeded_status.is_failed());
    /// ```
    #[must_use]
    pub fn is_failed(&self) -> bool {
        self.code() != UCode::Ok
    }

    /// Checks if this status represents a success.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let succeeded_status = UStatus::ok();
    /// assert!(succeeded_status.is_success());
    ///
    /// let failed_status = UStatus::fail_with_code(UCode::Internal, "something went wrong");
    /// assert!(!failed_status.is_success());
    /// ```
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.code() == UCode::Ok
    }

    /// Gets this status' error message.
    ///
    /// # Returns
    ///
    /// an empty string if this instance has been created without a message.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let failed_status = UStatus::fail_with_code(UCode::Internal, "my error message");
    /// assert_eq!(failed_status.message(), Some("my error message"));
    ///
    /// let succeeded_status = UStatus::ok();
    /// assert!(succeeded_status.message().is_none());
    /// ```
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Gets this status' error message or a default value if none is set.
    ///
    /// # Arguments
    ///
    /// * `default` - The default value to return if this status has no message.
    ///
    /// # Returns
    ///
    /// the error message if set, otherwise the provided default value.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let failed_status = UStatus::fail_with_code(UCode::Internal, "my error message");
    /// assert_eq!(failed_status.message_or_default("default"), "my error message");
    ///
    /// let succeeded_status = UStatus::ok();
    /// assert_eq!(succeeded_status.message_or_default("default"), "default");
    /// ```
    #[must_use]
    pub fn message_or_default<'a>(&'a self, default: &'a str) -> &'a str {
        self.message().unwrap_or(default)
    }

    /// Gets this status' error code.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UCode, UStatus};
    ///
    /// let status_with_code = UStatus::fail_with_code(UCode::Internal, "my error message");
    /// assert_eq!(status_with_code.code(), UCode::Internal);
    /// ```
    #[must_use]
    pub fn code(&self) -> UCode {
        self.code
    }

    /// Gets this status' details.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use up_rust::{UAny, UCode, UStatus};
    ///
    /// let details = vec![UAny::new("type.googleapis.com/google.protobuf.StringValue".to_string(), b"the string".as_ref())];
    /// let status_with_details = UStatus::new(UCode::Internal, Some("my error message"), Some(details.clone()));
    /// assert_eq!(status_with_details.details(), details.as_slice());
    ///
    /// let status_without_details = UStatus::fail_with_code(UCode::Internal, "my error message");
    /// assert!(status_without_details.details().is_empty());
    /// ```
    #[must_use]
    pub fn details(&self) -> &[UAny] {
        &self.details
    }
}

impl std::fmt::Display for UStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = String::from("UStatus [");
        s.push_str(&format!("code: {:?}", self.code()));
        if let Some(msg) = self.message() {
            s.push_str(&format!(", message: {msg}"));
        }
        if !self.details().is_empty() {
            s.push_str(&format!(", details: {:?}", self.details()));
        }
        s.push(']');
        write!(f, "{s}")
    }
}

impl Error for UStatus {}

#[cfg(feature = "up-core-api")]
mod core_types_support {
    use protobuf::{well_known_types::any::Any, Message};

    use super::*;

    use crate::up_core_api::{ucode::UCode as UCodeProto, ustatus::UStatus as UStatusProto};
    use crate::{ProtobufMappable, SerializationError};

    impl From<UCodeProto> for UCode {
        fn from(ucode_proto: UCodeProto) -> Self {
            match ucode_proto {
                UCodeProto::OK => UCode::Ok,
                UCodeProto::CANCELLED => UCode::Cancelled,
                UCodeProto::UNKNOWN => UCode::Unknown,
                UCodeProto::INVALID_ARGUMENT => UCode::InvalidArgument,
                UCodeProto::DEADLINE_EXCEEDED => UCode::DeadlineExceeded,
                UCodeProto::NOT_FOUND => UCode::NotFound,
                UCodeProto::ALREADY_EXISTS => UCode::AlreadyExists,
                UCodeProto::PERMISSION_DENIED => UCode::PermissionDenied,
                UCodeProto::RESOURCE_EXHAUSTED => UCode::ResourceExhausted,
                UCodeProto::FAILED_PRECONDITION => UCode::FailedPrecondition,
                UCodeProto::ABORTED => UCode::Aborted,
                UCodeProto::OUT_OF_RANGE => UCode::OutOfRange,
                UCodeProto::UNIMPLEMENTED => UCode::Unimplemented,
                UCodeProto::INTERNAL => UCode::Internal,
                UCodeProto::UNAVAILABLE => UCode::Unavailable,
                UCodeProto::DATA_LOSS => UCode::DataLoss,
                UCodeProto::UNAUTHENTICATED => UCode::Unauthenticated,
            }
        }
    }

    impl From<UCode> for UCodeProto {
        fn from(ucode: UCode) -> Self {
            match ucode {
                UCode::Ok => UCodeProto::OK,
                UCode::Cancelled => UCodeProto::CANCELLED,
                UCode::Unknown => UCodeProto::UNKNOWN,
                UCode::InvalidArgument => UCodeProto::INVALID_ARGUMENT,
                UCode::DeadlineExceeded => UCodeProto::DEADLINE_EXCEEDED,
                UCode::NotFound => UCodeProto::NOT_FOUND,
                UCode::AlreadyExists => UCodeProto::ALREADY_EXISTS,
                UCode::PermissionDenied => UCodeProto::PERMISSION_DENIED,
                UCode::ResourceExhausted => UCodeProto::RESOURCE_EXHAUSTED,
                UCode::FailedPrecondition => UCodeProto::FAILED_PRECONDITION,
                UCode::Aborted => UCodeProto::ABORTED,
                UCode::OutOfRange => UCodeProto::OUT_OF_RANGE,
                UCode::Unimplemented => UCodeProto::UNIMPLEMENTED,
                UCode::Internal => UCodeProto::INTERNAL,
                UCode::Unavailable => UCodeProto::UNAVAILABLE,
                UCode::DataLoss => UCodeProto::DATA_LOSS,
                UCode::Unauthenticated => UCodeProto::UNAUTHENTICATED,
            }
        }
    }

    impl From<Any> for UAny {
        fn from(value: Any) -> Self {
            UAny {
                type_url: value.type_url,
                value: value.value.into(),
            }
        }
    }

    impl From<&UAny> for Any {
        fn from(value: &UAny) -> Self {
            Any {
                type_url: value.type_url.clone(),
                value: value.value.clone().into(),
                ..Default::default()
            }
        }
    }

    impl TryFrom<UStatusProto> for UStatus {
        type Error = SerializationError;

        fn try_from(status_proto: UStatusProto) -> Result<Self, Self::Error> {
            // an unsupported UCode value is considered a serialization error because we cannot
            // simply map it to OK (value 0) or UNKNOWN (value 2) without risking data loss
            let code = status_proto
                .code
                .enum_value()
                .map_err(|e| SerializationError::new(format!("unsupported UCode {e}")))
                .map(UCode::from)?;
            let details = status_proto
                .details
                .into_iter()
                .map(UAny::from)
                .collect::<Vec<_>>();
            Ok(UStatus::new(code, status_proto.message, details.into()))
        }
    }

    impl From<&UStatus> for UStatusProto {
        fn from(value: &UStatus) -> Self {
            UStatusProto {
                code: UCodeProto::from(value.code()).into(),
                message: value.message().map(|m| m.to_string()),
                details: value.details().iter().map(Any::from).collect(),
                ..Default::default()
            }
        }
    }

    impl ProtobufMappable for UStatus {
        fn parse_from_protobuf_bytes(proto: &[u8]) -> Result<Self, SerializationError> {
            let proto = UStatusProto::parse_from_bytes(proto)?;
            UStatus::try_from(proto)
        }

        fn parse_from_packed_protobuf_bytes(proto: &[u8]) -> Result<Self, SerializationError> {
            let any = Any::parse_from_bytes(proto)?;
            match any.unpack::<UStatusProto>() {
                Ok(Some(v)) => UStatus::try_from(v),
                Ok(None) => Err(SerializationError::new(
                    "cannot unpack UStatus, type mismatch",
                )),
                Err(e) => Err(SerializationError::from(e)),
            }
        }

        fn write_to_protobuf_bytes(&self) -> Result<Vec<u8>, SerializationError> {
            UStatusProto::from(self)
                .write_to_bytes()
                .map_err(SerializationError::from)
        }

        fn write_to_packed_protobuf_bytes(&self) -> Result<Vec<u8>, SerializationError> {
            Any::pack(&UStatusProto::from(self))
                .map_err(SerializationError::from)
                .and_then(|any| any.write_to_protobuf_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_UCODES: &[UCode] = &[
        UCode::Ok,
        UCode::Cancelled,
        UCode::Unknown,
        UCode::InvalidArgument,
        UCode::DeadlineExceeded,
        UCode::NotFound,
        UCode::AlreadyExists,
        UCode::PermissionDenied,
        UCode::Unauthenticated,
        UCode::ResourceExhausted,
        UCode::FailedPrecondition,
        UCode::Aborted,
        UCode::OutOfRange,
        UCode::Unimplemented,
        UCode::Internal,
        UCode::Unavailable,
        UCode::DataLoss,
    ];

    #[test]
    // [utest->req~ustatus-data-model-impl~2]
    fn test_ustatus_fail_with_code() {
        for code in ALL_UCODES {
            let ustatus = UStatus::fail_with_code(*code, "the message");
            assert!(ustatus.code() == *code && ustatus.message() == Some("the message"));
        }
    }

    #[test]
    // [utest->req~ustatus-data-model-proto~1]
    #[cfg(feature = "up-core-api")]
    fn test_proto_serialization() {
        use crate::ProtobufMappable;

        let ustatus = UStatus::fail_with_code(UCode::Cancelled, "the message");
        let proto = ustatus
            .write_to_protobuf_bytes()
            .expect("failed to serialize to protobuf");
        let deserialized_status = UStatus::parse_from_protobuf_bytes(proto.as_slice())
            .expect("failed to deserialize protobuf");
        assert_eq!(ustatus, deserialized_status);
    }

    #[test]
    fn test_is_failed() {
        assert!(!UStatus::ok().is_failed());
        for code in ALL_UCODES {
            let ustatus = UStatus::fail_with_code(*code, "the message");
            assert_eq!(ustatus.is_failed(), *code != UCode::Ok);
        }
    }

    #[test]
    fn test_is_success() {
        assert!(UStatus::ok().is_success());
        for code in ALL_UCODES {
            let ustatus = UStatus::fail_with_code(*code, "the message");
            assert_eq!(ustatus.is_success(), *code == UCode::Ok);
        }
    }

    #[cfg(feature = "up-core-api")]
    mod proto_serialization_tests {
        //! Direction-isolated unit tests for `UStatus` protobuf encoding, decoding,
        //! and refusal paths under `up-core-api`.
        //!
        //! Decoding/encoding through the generated protobuf types isolates the SDK
        //! adapter direction rather than providing an independent external codec
        //! oracle. Structured field assertions are used instead of comparing
        //! non-canonical serialized wire bytes as the sole oracle.

        use protobuf::{
            well_known_types::{any::Any, wrappers::StringValue},
            EnumOrUnknown, Message,
        };

        use super::*;
        use crate::{
            up_core_api::{ucode::UCode as UCodeProto, ustatus::UStatus as UStatusProto},
            ProtobufMappable,
        };

        const UNDEFINED_UCODE_VALUE: i32 = 17;

        fn hand_built_proto_with_details(
            code: EnumOrUnknown<UCodeProto>,
            msg: &str,
        ) -> UStatusProto {
            UStatusProto {
                code,
                message: Some(msg.to_string()),
                details: vec![
                    Any {
                        type_url: "type.googleapis.com/example.FirstDetail".to_string(),
                        value: vec![0x0a, 0x05, b'f', b'i', b'r', b's', b't'],
                        ..Default::default()
                    },
                    Any {
                        type_url: "type.googleapis.com/example.SecondDetail".to_string(),
                        value: vec![0x12, 0x06, b's', b'e', b'c', b'o', b'n', b'd'],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }
        }

        // Purpose: verify plain protobuf encoding of UStatus preserves code, message,
        // and ordered multi-entry details without invoking the SDK reader.
        // Oracle: decode bytes only with generated UStatusProto::parse_from_bytes and
        // assert exact code, message, detail count, order, type_url, and payload bytes.
        // Not established: interoperability with an independent external protobuf
        // codec or canonical wire-byte determinism.
        #[test]
        fn write_to_protobuf_bytes_preserves_code_message_and_ordered_details() {
            let status = UStatus::new(
                UCode::FailedPrecondition,
                Some("precondition violated"),
                Some(vec![
                    UAny::new(
                        "type.googleapis.com/example.FirstDetail".to_string(),
                        vec![0x0a, 0x05, b'f', b'i', b'r', b's', b't'],
                    ),
                    UAny::new(
                        "type.googleapis.com/example.SecondDetail".to_string(),
                        vec![0x12, 0x06, b's', b'e', b'c', b'o', b'n', b'd'],
                    ),
                ]),
            );

            let bytes = status
                .write_to_protobuf_bytes()
                .expect("write_to_protobuf_bytes should succeed");
            let decoded = UStatusProto::parse_from_bytes(&bytes)
                .expect("generated UStatus proto should parse written bytes");

            assert_eq!(
                decoded.code.enum_value(),
                Ok(UCodeProto::FAILED_PRECONDITION)
            );
            assert_eq!(decoded.message.as_deref(), Some("precondition violated"));
            let [first, second] = decoded.details.as_slice() else {
                panic!("expected 2 details, got {}", decoded.details.len());
            };
            assert_eq!(first.type_url, "type.googleapis.com/example.FirstDetail");
            assert_eq!(
                first.value.as_slice(),
                &[0x0a, 0x05, b'f', b'i', b'r', b's', b't']
            );
            assert_eq!(second.type_url, "type.googleapis.com/example.SecondDetail");
            assert_eq!(
                second.value.as_slice(),
                &[0x12, 0x06, b's', b'e', b'c', b'o', b'n', b'd']
            );
        }

        // Purpose: verify Any-packed protobuf encoding of UStatus wraps the message
        // under uprotocol.v1.UStatus and preserves code, message, and ordered details
        // without invoking the SDK reader.
        // Oracle: decode bytes only with generated Any::parse_from_bytes, assert the
        // Any type_url names uprotocol.v1.UStatus, unpack as UStatusProto, and assert
        // exact code, message, detail count, order, type_url, and payload bytes.
        // Not established: interoperability with an independent external protobuf
        // codec or canonical wire-byte determinism.
        #[test]
        fn write_to_packed_protobuf_bytes_packs_ustatus_any_with_ordered_details() {
            let status = UStatus::new(
                UCode::InvalidArgument,
                Some("invalid argument supplied"),
                Some(vec![
                    UAny::new(
                        "type.googleapis.com/example.AlphaDetail".to_string(),
                        vec![0x08, 0x01, 0x10, 0x02],
                    ),
                    UAny::new(
                        "type.googleapis.com/example.BetaDetail".to_string(),
                        vec![0x1a, 0x04, b'b', b'e', b't', b'a'],
                    ),
                ]),
            );

            let bytes = status
                .write_to_packed_protobuf_bytes()
                .expect("write_to_packed_protobuf_bytes should succeed");
            let any =
                Any::parse_from_bytes(&bytes).expect("generated Any should parse packed bytes");

            assert_eq!(any.type_url, "type.googleapis.com/uprotocol.v1.UStatus");
            let unpacked = any
                .unpack::<UStatusProto>()
                .expect("Any::unpack should not fail with a protobuf error")
                .expect("Any should unpack as uprotocol.v1.UStatus");

            assert_eq!(unpacked.code.enum_value(), Ok(UCodeProto::INVALID_ARGUMENT));
            assert_eq!(
                unpacked.message.as_deref(),
                Some("invalid argument supplied")
            );
            let [first, second] = unpacked.details.as_slice() else {
                panic!("expected 2 details, got {}", unpacked.details.len());
            };
            assert_eq!(first.type_url, "type.googleapis.com/example.AlphaDetail");
            assert_eq!(first.value.as_slice(), &[0x08, 0x01, 0x10, 0x02]);
            assert_eq!(second.type_url, "type.googleapis.com/example.BetaDetail");
            assert_eq!(
                second.value.as_slice(),
                &[0x1a, 0x04, b'b', b'e', b't', b'a']
            );
        }

        // Purpose: verify plain protobuf decoding of UStatus restores code, message,
        // and ordered multi-entry details from hand-built protobuf input without
        // invoking the SDK writer.
        // Oracle: encode hand-built UStatusProto only with Message::write_to_bytes,
        // decode via UStatus::parse_from_protobuf_bytes, and assert exact code,
        // message, detail count, order, type_url, and payload bytes.
        // Not established: interoperability with an independent external protobuf
        // codec or malformed wire-framing handling beyond the generated parser.
        #[test]
        fn parse_from_protobuf_bytes_decodes_code_message_and_ordered_details() {
            let proto = hand_built_proto_with_details(
                UCodeProto::RESOURCE_EXHAUSTED.into(),
                "resource quota exhausted",
            );
            let bytes = proto
                .write_to_bytes()
                .expect("generated UStatus proto should serialize");

            let decoded = UStatus::parse_from_protobuf_bytes(&bytes)
                .expect("parse_from_protobuf_bytes should decode valid bytes");

            assert_eq!(decoded.code(), UCode::ResourceExhausted);
            assert_eq!(decoded.message(), Some("resource quota exhausted"));
            let [first, second] = decoded.details() else {
                panic!("expected 2 details, got {}", decoded.details().len());
            };
            assert_eq!(first.type_url(), "type.googleapis.com/example.FirstDetail");
            assert_eq!(first.value(), &[0x0a, 0x05, b'f', b'i', b'r', b's', b't']);
            assert_eq!(
                second.type_url(),
                "type.googleapis.com/example.SecondDetail"
            );
            assert_eq!(
                second.value(),
                &[0x12, 0x06, b's', b'e', b'c', b'o', b'n', b'd']
            );
        }

        // Purpose: verify Any-packed protobuf decoding of UStatus restores code,
        // message, and ordered details from hand-built Any-packed input and refuses
        // a packed message of a different protobuf type on the type-mismatch branch.
        // Oracle: encode hand-built UStatusProto and StringValue via Any::pack and
        // Message::write_to_bytes only; assert exact decoded fields for UStatus and
        // exact SerializationError message "cannot unpack UStatus, type mismatch"
        // for the wrong Any type.
        // Not established: interoperability with an independent external protobuf
        // codec or handling of truncated/corrupt Any wire payloads.
        #[test]
        fn parse_from_packed_protobuf_bytes_decodes_ustatus_and_refuses_wrong_any_type() {
            let proto = hand_built_proto_with_details(
                UCodeProto::PERMISSION_DENIED.into(),
                "access denied for caller",
            );
            let packed_any =
                Any::pack(&proto).expect("Any::pack should pack hand-built UStatusProto");
            let packed_bytes = packed_any
                .write_to_bytes()
                .expect("generated Any should serialize packed UStatusProto");

            let decoded = UStatus::parse_from_packed_protobuf_bytes(&packed_bytes)
                .expect("parse_from_packed_protobuf_bytes should decode packed UStatus");

            assert_eq!(decoded.code(), UCode::PermissionDenied);
            assert_eq!(decoded.message(), Some("access denied for caller"));
            let [first, second] = decoded.details() else {
                panic!("expected 2 details, got {}", decoded.details().len());
            };
            assert_eq!(first.type_url(), "type.googleapis.com/example.FirstDetail");
            assert_eq!(first.value(), &[0x0a, 0x05, b'f', b'i', b'r', b's', b't']);
            assert_eq!(
                second.type_url(),
                "type.googleapis.com/example.SecondDetail"
            );
            assert_eq!(
                second.value(),
                &[0x12, 0x06, b's', b'e', b'c', b'o', b'n', b'd']
            );

            let wrong_payload = StringValue {
                value: "not a UStatus".to_string(),
                ..Default::default()
            };
            let wrong_any = Any::pack(&wrong_payload).expect("Any::pack should pack StringValue");
            let wrong_bytes = wrong_any
                .write_to_bytes()
                .expect("generated Any should serialize packed StringValue");

            let err = UStatus::parse_from_packed_protobuf_bytes(&wrong_bytes)
                .expect_err("packed non-UStatus Any must be refused");
            assert_eq!(err.to_string(), "cannot unpack UStatus, type mismatch");
        }

        // Purpose: verify TryFrom<UStatusProto> and plain parse_from_protobuf_bytes
        // refuse an undefined UCode wire value instead of silently remapping it.
        // Oracle: assert UCode::from_i32(17).is_none(), construct UStatusProto with
        // EnumOrUnknown::from_i32(17), encode only with Message::write_to_bytes, and
        // assert both paths return SerializationError "unsupported UCode 17".
        // Not established: behavior for future spec revisions that define code 17 or
        // encoding through an independent external protobuf codec.
        #[test]
        fn try_from_and_parse_from_protobuf_bytes_refuse_unknown_ucode() {
            assert!(
                UCode::from_i32(UNDEFINED_UCODE_VALUE).is_none(),
                "wire value {UNDEFINED_UCODE_VALUE} must be undefined in UCode"
            );

            let proto = hand_built_proto_with_details(
                EnumOrUnknown::from_i32(UNDEFINED_UCODE_VALUE),
                "undefined status code",
            );

            let try_from_err = UStatus::try_from(proto.clone())
                .expect_err("TryFrom<UStatusProto> must refuse unknown UCode");
            assert_eq!(try_from_err.to_string(), "unsupported UCode 17");

            let bytes = proto
                .write_to_bytes()
                .expect("generated UStatusProto with unknown enum value should serialize");
            let parse_err = UStatus::parse_from_protobuf_bytes(&bytes)
                .expect_err("parse_from_protobuf_bytes must refuse unknown UCode");
            assert_eq!(parse_err.to_string(), "unsupported UCode 17");
        }

        // Purpose: verify Any-packed protobuf decoding refuses an undefined UCode
        // wire value through the same unsupported-UCode error branch as plain read.
        // Oracle: assert UCode::from_i32(17).is_none(), pack a hand-built UStatusProto
        // carrying EnumOrUnknown::from_i32(17) via Any::pack and Message::write_to_bytes
        // only, and assert SerializationError "unsupported UCode 17".
        // Not established: behavior for future spec revisions that define code 17 or
        // encoding through an independent external protobuf codec.
        #[test]
        fn parse_from_packed_protobuf_bytes_refuses_unknown_ucode() {
            assert!(
                UCode::from_i32(UNDEFINED_UCODE_VALUE).is_none(),
                "wire value {UNDEFINED_UCODE_VALUE} must be undefined in UCode"
            );

            let proto = hand_built_proto_with_details(
                EnumOrUnknown::from_i32(UNDEFINED_UCODE_VALUE),
                "undefined packed status code",
            );
            let packed_any =
                Any::pack(&proto).expect("Any::pack should pack UStatusProto with unknown UCode");
            let packed_bytes = packed_any
                .write_to_bytes()
                .expect("generated Any should serialize packed UStatusProto");

            let err = UStatus::parse_from_packed_protobuf_bytes(&packed_bytes)
                .expect_err("parse_from_packed_protobuf_bytes must refuse unknown UCode");
            assert_eq!(err.to_string(), "unsupported UCode 17");
        }
    }
}
