// SPDX-License-Identifier: Apache-2.0
//! Strict-lint external consumer tests for compile-time domain literal macros
//! and zero-loop `const fn` domain constructors.

#![forbid(unsafe_code)]
#![deny(
    missing_docs,
    unused_must_use,
    elided_lifetimes_in_paths,
    clippy::panic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::todo,
    clippy::unimplemented,
    clippy::unreachable
)]

use up_core::attributes::{EndpointError, UAttributesValidationError};
use up_core::frame::{AdmissionPath, PayloadSizing};
use up_core::time::TtlMs;
use up_core::uri::UUriError;
use up_core::uuid::UuidError;
use up_core::{
    local_method, local_reply, local_topic, local_uuri, local_uuri_ref, route_setup, uuid_v7,
    AuthorityName, EntityId, MethodAddress, ReplyAddress, RouteDirection, RouteSetup, TopicAddress,
    UAttributesRef, UUri, UUriRef, UUID,
};

// Verify absolute path hygiene by shadowing prelude items locally.
#[allow(dead_code, non_camel_case_types)]
type Result<T> = T;
#[allow(dead_code, non_snake_case)]
fn Ok() {}
#[allow(dead_code, non_snake_case)]
fn Err() {}

const TOPIC_URI: UUri = local_uuri!(0x10A, 2, 1, 0x8001);
const METHOD_URI: UUri = local_uuri!(0x10A, 2, 1, 0x0001);
const REPLY_URI: UUri = local_uuri!(0x10A, 2, 1, 0);
const WILDCARD_TOPIC_URI: UUri = local_uuri!(0x10A, 0xFFFF, 1, 0x8001);

const TOPIC_REF: UUriRef<'static> = local_uuri_ref!(0x10A, 2, 1, 0x8001);
const TOPIC_ADDR: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const METHOD_ADDR: MethodAddress<'static> = local_method!(&METHOD_URI);
const REPLY_ADDR: ReplyAddress<'static> = local_reply!(&REPLY_URI);

const SEED_UUID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
const TX_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, SendOnly, 64, 1500)
    .with_sizing(PayloadSizing::Fixed)
    .with_max_metadata_len(256);

const CONST_PUBLISH: core::result::Result<UAttributesRef<'static>, UAttributesValidationError> =
    UAttributesRef::publish(SEED_UUID, TOPIC_ADDR);
const CONST_NOTIFY: core::result::Result<UAttributesRef<'static>, UAttributesValidationError> =
    UAttributesRef::notification(SEED_UUID, TOPIC_ADDR, REPLY_ADDR);
const CONST_REQUEST: core::result::Result<UAttributesRef<'static>, UAttributesValidationError> =
    UAttributesRef::request(SEED_UUID, REPLY_ADDR, METHOD_ADDR, 1_000);
const CONST_REQUEST_TYPED: core::result::Result<
    UAttributesRef<'static>,
    UAttributesValidationError,
> = UAttributesRef::request_typed(SEED_UUID, REPLY_ADDR, METHOD_ADDR, TtlMs::SEC_1);

const REMOTE_VIEW: core::result::Result<UUriRef<'static>, UUriError> =
    UUriRef::from_str_parts("vcu-1", EntityId::from_parts(0x10A, 2), 1, 0x8001);

const WILDCARD_AUTH_IS_WC: bool = AuthorityName::wildcard().is_wildcard();
const EMPTY_AUTH_IS_WC: bool = AuthorityName::empty().is_wildcard();
const TOPIC_IS_CONCRETE: bool = TOPIC_URI.is_concrete();
const TOPIC_IS_WILDCARD: bool = TOPIC_URI.is_wildcard();
const WILDCARD_TOPIC_IS_WC: bool = WILDCARD_TOPIC_URI.is_wildcard();
const WILDCARD_TOPIC_IS_CONCRETE: bool = WILDCARD_TOPIC_URI.is_concrete();

const CONST_FLAGS: [bool; 6] = [
    WILDCARD_AUTH_IS_WC,
    EMPTY_AUTH_IS_WC,
    TOPIC_IS_CONCRETE,
    TOPIC_IS_WILDCARD,
    WILDCARD_TOPIC_IS_WC,
    WILDCARD_TOPIC_IS_CONCRETE,
];

#[test]
fn const_macros_work_in_item_and_expression_positions() {
    assert!(TOPIC_URI.is_valid());
    assert_eq!(CONST_FLAGS, [true, false, true, false, true, false]);
    assert!(CONST_PUBLISH.is_ok());
    assert!(CONST_NOTIFY.is_ok());
    assert!(CONST_REQUEST.is_ok());
    assert_eq!(CONST_REQUEST, CONST_REQUEST_TYPED);

    // Expression-position invocations under `#![deny(clippy::panic, clippy::unwrap_used)]`.
    let inline_uri = local_uuri!(0x10A, 2, 1, 0x8001);
    let inline_ref = local_uuri_ref!(0x10A, 2, 1, 0x8001);
    let inline_topic = local_topic!(&TOPIC_URI);
    let inline_method = local_method!(&METHOD_URI);
    let inline_reply = local_reply!(&REPLY_URI);
    let inline_id = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
    let inline_setup = route_setup!(SnapshotUntrustedWriter, Bidirectional, 8, 256);

    assert_eq!(inline_uri, TOPIC_URI);
    assert_eq!(inline_ref, TOPIC_REF);
    assert_eq!(inline_ref, TOPIC_URI.to_uri_ref());
    assert_eq!(inline_topic, TOPIC_ADDR);
    assert_eq!(inline_method, METHOD_ADDR);
    assert_eq!(inline_reply, REPLY_ADDR);
    assert_eq!(inline_id, SEED_UUID);
    assert!(SEED_UUID.is_uprotocol());
    assert_eq!(
        &SEED_UUID.to_hyphenated(),
        b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f"
    );
    assert_eq!(TX_SETUP.path(), AdmissionPath::DirectTrustedSealed);
    assert_eq!(TX_SETUP.direction(), RouteDirection::SendOnly);
    assert_eq!(TX_SETUP.align(), 64);
    assert_eq!(TX_SETUP.max_payload_len(), 1500);
    assert_eq!(TX_SETUP.sizing(), PayloadSizing::Fixed);
    assert_eq!(TX_SETUP.max_metadata_len(), Some(256));
    assert_eq!(inline_setup.path(), AdmissionPath::SnapshotUntrustedWriter);
    assert_eq!(inline_setup.direction(), RouteDirection::Bidirectional);
    assert_eq!(inline_setup.align(), 8);
    assert_eq!(inline_setup.max_payload_len(), 256);
}

#[test]
fn const_fn_constructors_match_runtime_validation() {
    assert_eq!(
        UUri::local(0x10A, 0, 1, 0x8001),
        core::result::Result::Err(UUriError::ZeroInstanceId)
    );
    assert_eq!(
        UUriRef::local(0x10A, 0, 1, 0x8001),
        core::result::Result::Err(UUriError::ZeroInstanceId)
    );

    let too_long = "a".repeat(129);
    assert_eq!(
        UUriRef::from_str_parts(&too_long, EntityId::from_parts(1, 1), 1, 0),
        core::result::Result::Err(UUriError::AuthorityTooLong)
    );
    assert!(match REMOTE_VIEW {
        core::result::Result::Ok(view) => {
            view.is_valid() && view.authority_bytes() == b"vcu-1"
        }
        core::result::Result::Err(_) => false,
    });

    // Endpoint `local` refuses non-local, zero-instance, wildcard, and wrong-role URIs.
    let remote = UUri::from_packed_fields(
        AuthorityName::wildcard(),
        EntityId::from_parts(0x10A, 2),
        1,
        0x8001,
    );
    assert_eq!(
        TopicAddress::local(&remote),
        core::result::Result::Err(EndpointError::Malformed(UUriError::InvalidAuthority))
    );
    let zero_inst = UUri::from_packed_fields(
        AuthorityName::empty(),
        EntityId::from_parts(0x10A, 0),
        1,
        0x8001,
    );
    assert_eq!(
        TopicAddress::local(&zero_inst),
        core::result::Result::Err(EndpointError::Malformed(UUriError::ZeroInstanceId))
    );
    assert_eq!(
        TopicAddress::local(&WILDCARD_TOPIC_URI),
        core::result::Result::Err(EndpointError::Wildcard)
    );
    assert_eq!(
        TopicAddress::local(&METHOD_URI),
        core::result::Result::Err(EndpointError::NotTopic)
    );
    assert_eq!(
        MethodAddress::local(&TOPIC_URI),
        core::result::Result::Err(EndpointError::NotMethod)
    );
    assert_eq!(
        ReplyAddress::local(&METHOD_URI),
        core::result::Result::Err(EndpointError::NotReply)
    );

    // UUID `parse_*_array` matches slice parsers on valid and invalid inputs.
    let mixed = b"A1A2A3A4-B1B2-C1C2-D1D2-D3D4D5D6D7D8";
    assert_eq!(
        UUID::parse_hyphenated_array(mixed),
        UUID::parse_hyphenated(mixed)
    );
    assert_eq!(
        UUID::parse_hyphenated_array(b"0190e4c3_1a2b-7c3d-8e4f-5a6b7c8d9e0f"),
        core::result::Result::Err(UuidError::MisplacedHyphen)
    );
    assert_eq!(
        UUID::parse_hyphenated_array(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0g"),
        core::result::Result::Err(UuidError::InvalidDigit)
    );
    assert_eq!(
        UUID::parse_uprotocol_array(b"0190e4c3-1a2b-4c3d-8e4f-5a6b7c8d9e0f"),
        core::result::Result::Err(UuidError::WrongVersion)
    );
    assert_eq!(
        UUID::parse_uprotocol_array(b"0190e4c3-1a2b-7c3d-ce4f-5a6b7c8d9e0f"),
        core::result::Result::Err(UuidError::WrongVariant)
    );
}
