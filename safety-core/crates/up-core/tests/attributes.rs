// SPDX-License-Identifier: Apache-2.0
//! Stage-5 message attributes over the real `uuid` and `uri` modules: one
//! accepted message per kind, one refusal per rule, owned text that does not
//! fit, and every row of the up-spec `uattributes_uuid_validation.feature`.
#![allow(clippy::panic, clippy::indexing_slicing)]

mod common;

use common::{TRACE_00, V4_ID, V7_ID, V7_REPLY_ID};
use std::sync::Mutex;
use up_core::attributes::{
    EncodingClass, EncodingId, EndpointError, MethodAddress, ReplyAddress, SendDecision,
    SendOutcomes, SendRefusal, TokenBuf, TopicAddress, TraceParent, TraceRules, UAttributes,
    UAttributesError, UAttributesRef, UAttributesValidationError as E, UMessage, UMessageType,
    UPriority,
};
use up_core::profiles::{
    EcuAttributes, EcuFrame, EcuTraceParent, LargeTokenAttributes, StandardAttributes,
    StandardFrame,
};
use up_core::uri::UUriError;
use up_core::{AuthorityName, RefusalCode, UCode, UStatusCode, UUri, WireFormatId, UUID};

const fn v7() -> UUID {
    V7_ID
}

const fn v7_reply() -> UUID {
    V7_REPLY_ID
}

const fn v4() -> UUID {
    V4_ID
}

/// Every address of these tests. Headers borrow their addresses, so the helpers
/// below keep them here and return `'static` headers.
static ADDRESSES: Mutex<Vec<&'static UUri>> = Mutex::new(Vec::new());

fn keep(address: UUri) -> &'static UUri {
    let kept: &'static UUri = Box::leak(Box::new(address));
    match ADDRESSES.lock() {
        Ok(mut addresses) => addresses.push(kept),
        Err(_) => panic!("another test panicked here"),
    }
    kept
}

fn uri(text: &[u8]) -> &'static UUri {
    match UUri::parse(text) {
        Ok(address) => keep(address),
        Err(_) => panic!("valid URI {:?}", core::str::from_utf8(text)),
    }
}

fn authority(text: &[u8]) -> AuthorityName {
    match AuthorityName::from_utf8_bytes(text) {
        Ok(name) => name,
        Err(_) => panic!("valid authority"),
    }
}

fn fields(name: &[u8], type_id: u64, instance: u64, major: u64, resource: u64) -> &'static UUri {
    match UUri::try_from_fields(authority(name), type_id, instance, major, resource) {
        Ok(address) => keep(address),
        Err(_) => panic!("fields in range"),
    }
}

fn address(resource: u64) -> &'static UUri {
    fields(b"vcu.my_vin", 0x10AB, 1, 1, resource)
}

fn refusal(code: UCode) -> RefusalCode {
    match RefusalCode::from_code(code) {
        Some(refused) => refused,
        None => panic!("not a refusal"),
    }
}

fn base(kind: UMessageType) -> UAttributesRef<'static> {
    UAttributesRef {
        kind: Some(kind),
        id: Some(v7()),
        ..UAttributesRef::empty()
    }
}

fn publish() -> UAttributesRef<'static> {
    UAttributesRef {
        source: Some(address(0x8001)),
        ..base(UMessageType::Publish)
    }
}

fn notification() -> UAttributesRef<'static> {
    UAttributesRef {
        source: Some(address(0x8001)),
        sink: Some(address(0)),
        ..base(UMessageType::Notification)
    }
}

fn request() -> UAttributesRef<'static> {
    UAttributesRef {
        source: Some(address(0)),
        sink: Some(address(1)),
        priority: 5,
        ttl: 1000,
        ..base(UMessageType::Request)
    }
}

fn response() -> UAttributesRef<'static> {
    UAttributesRef {
        source: Some(address(1)),
        sink: Some(address(0)),
        request_id: Some(v7()),
        ..base(UMessageType::Response)
    }
}

#[test]
fn accepts_one_message_per_kind() {
    for view in [publish(), notification(), request(), response()] {
        assert_eq!(view.validate(false), Ok(()));
        assert!(view.is_valid(false));
        assert!(view.is_valid_with(TraceRules::NonEmptyExtension, false));
    }
}

/// `uattributes_uuid_validation.feature`: every non-v7 version and every
/// non-RFC variant is refused with `UCode::InvalidArgument`.
#[test]
fn gherkin_uattributes_uuid_validation() {
    let rows: [&[u8]; 18] = [
        b"00000000-0001-0000-8000-0000000000ab",
        b"00000000-0001-1000-8000-0000000000ab",
        b"00000000-0001-2000-8000-0000000000ab",
        b"00000000-0001-3000-8000-0000000000ab",
        b"00000000-0001-4000-8000-0000000000ab",
        b"00000000-0001-5000-8000-0000000000ab",
        b"00000000-0001-6000-8000-0000000000ab",
        b"00000000-0001-8000-8000-0000000000ab",
        b"00000000-0001-9000-8000-0000000000ab",
        b"00000000-0001-a000-8000-0000000000ab",
        b"00000000-0001-b000-8000-0000000000ab",
        b"00000000-0001-c000-8000-0000000000ab",
        b"00000000-0001-d000-8000-0000000000ab",
        b"00000000-0001-e000-8000-0000000000ab",
        b"00000000-0001-f000-8000-0000000000ab",
        b"00000000-0001-7000-0000-0000000000ab",
        b"00000000-0001-7000-4000-0000000000ab",
        b"00000000-0001-7000-c000-0000000000ab",
    ];
    for text in rows {
        let Ok(id) = UUID::parse_hyphenated(text) else {
            panic!("row parses as a UUID");
        };
        assert!(!id.is_uprotocol());
        for view in [publish(), notification(), request(), response()] {
            let message = UMessage {
                attributes: Some(UAttributesRef {
                    id: Some(id),
                    ..view
                }),
                payload: None,
            };
            let decision = SendDecision::decide(&message, SendOutcomes::accepted());
            assert_eq!(decision, SendDecision::Invalid(E::InvalidId));
            assert_eq!(decision.code(), UCode::InvalidArgument);
        }
    }
    let Ok(good) = UUID::parse_hyphenated(b"00000000-0001-7000-8000-0000000000ab") else {
        panic!("valid");
    };
    let message = UMessage {
        attributes: Some(UAttributesRef {
            id: Some(good),
            ..publish()
        }),
        payload: None,
    };
    assert_eq!(
        SendDecision::decide(&message, SendOutcomes::accepted()).code(),
        UCode::Ok
    );
}

fn check_invalid(
    base: fn() -> UAttributesRef<'static>,
    mutate: fn(&mut UAttributesRef<'static>),
    expected: E,
) {
    let mut view = base();
    mutate(&mut view);
    assert_eq!(view.validate(false), Err(expected));
    assert!(!view.is_valid(false));
}

type AttrCase = (fn(&mut UAttributesRef<'static>), E);

fn check_invalid_cases(base: fn() -> UAttributesRef<'static>, cases: &[AttrCase]) {
    for &(mutate, expected) in cases {
        check_invalid(base, mutate, expected);
    }
}

#[test]
fn refuses_the_unset_kind_and_a_missing_or_wrong_identifier() {
    check_invalid_cases(
        publish,
        &[
            (|h| h.kind = None, E::MissingMessageType),
            (|h| h.id = None, E::MissingId),
            (|h| h.id = Some(v4()), E::InvalidId),
        ],
    );
}

#[test]
fn publish_rules() {
    let mut ok_sink = publish();
    ok_sink.sink = Some(uri(b"//vcu.my_vin/FFFF/FFFF/FF/FFFF"));
    assert_eq!(ok_sink.validate(false), Ok(()));
    check_invalid_cases(
        publish,
        &[
            (
                |h| h.sink = Some(uri(b"/FFFF/FFFF/FF/FFFF")),
                E::SinkNotAuthorityOnly,
            ),
            (
                |h| h.sink = Some(uri(b"//*/FFFF/FFFF/FF/FFFF")),
                E::SinkNotAuthorityOnly,
            ),
            (|h| h.sink = Some(address(0)), E::SinkNotAuthorityOnly),
            (
                |h| h.source = Some(address(1)),
                E::InvalidSource(EndpointError::NotTopic),
            ),
            (
                |h| h.commstatus = Some(UStatusCode::from_raw(0)),
                E::UnexpectedCommstatus,
            ),
            (|h| h.request_id = Some(v7()), E::UnexpectedRequestId),
            (
                |h| h.permission_level = Some(0),
                E::UnexpectedPermissionLevel,
            ),
            (|h| h.token = Some(b""), E::UnexpectedToken),
        ],
    );
}

#[test]
fn notification_rules() {
    check_invalid_cases(
        notification,
        &[
            (|h| h.sink = None, E::MissingSink),
            (
                |h| h.sink = Some(address(1)),
                E::InvalidSink(EndpointError::NotReply),
            ),
            (
                |h| h.commstatus = Some(UStatusCode::from_raw(3)),
                E::UnexpectedCommstatus,
            ),
        ],
    );
}

#[test]
fn request_rules() {
    for priority in [5, 6, 7] {
        let mut h = request();
        h.priority = priority;
        assert_eq!(h.validate(false), Ok(()));
    }
    for (priority, expected) in [
        (-1, E::PriorityOutOfRange),
        (0, E::PriorityBelowRpc),
        (4, E::PriorityBelowRpc),
        (8, E::PriorityOutOfRange),
    ] {
        let mut h = request();
        h.priority = priority;
        assert_eq!(h.validate(false), Err(expected));
    }
    check_invalid_cases(
        request,
        &[
            (|h| h.ttl = 0, E::MissingTtl),
            (
                |h| h.sink = Some(address(0x8000)),
                E::InvalidSink(EndpointError::NotMethod),
            ),
            (
                |h| h.commstatus = Some(UStatusCode::from_raw(0)),
                E::UnexpectedCommstatus,
            ),
        ],
    );
    assert!(request()
        .with_permission_level(0)
        .with_token(b"t")
        .is_valid(false));
}

#[test]
fn response_rules() {
    check_invalid_cases(
        response,
        &[
            (|h| h.request_id = None, E::MissingRequestId),
            (|h| h.request_id = Some(v4()), E::InvalidRequestId),
            (|h| h.token = Some(b"t"), E::UnexpectedToken),
        ],
    );
    assert!(response()
        .with_commstatus(UStatusCode::from_raw(99))
        .is_valid(false));
}

#[test]
fn address_rules_use_the_real_uri_module() {
    // Instance zero is not well formed; every wildcard field makes an address non-concrete.
    let zero_instance = fields(b"vcu.my_vin", 0x10AB, 0, 1, 0x8001);
    assert!(!zero_instance.is_valid());
    assert!(!UAttributesRef {
        source: Some(zero_instance),
        ..publish()
    }
    .is_valid(false));
    for pattern in [
        fields(b"*", 0x10AB, 1, 1, 0x8001),
        fields(b"vcu.my_vin", 0xFFFF, 1, 1, 0x8001),
        fields(b"vcu.my_vin", 0x10AB, 0xFFFF, 1, 0x8001),
        fields(b"vcu.my_vin", 0x10AB, 1, 0xFF, 0x8001),
        fields(b"vcu.my_vin", 0x10AB, 1, 1, 0xFFFF),
    ] {
        assert!(pattern.is_valid() && !pattern.is_concrete());
        assert!(!UAttributesRef {
            source: Some(pattern),
            ..publish()
        }
        .is_valid(false));
    }
    // A local (unnamed) source is fine; only the Publish sink must name an authority.
    assert!(UAttributesRef {
        source: Some(uri(b"/10AB/1/1/8001")),
        ..publish()
    }
    .is_valid(false));
    // An authority that violates the host grammar is refused by `UUri::is_valid`.
    let Ok(bad_host) = AuthorityName::from_utf8_bytes(b"UPPER") else {
        panic!("UTF-8 authority");
    };
    let Ok(malformed) = UUri::try_from_fields(bad_host, 0x10AB, 1, 1, 0x8001) else {
        panic!("fields in range");
    };
    assert!(!malformed.is_valid());
    assert!(!UAttributesRef {
        source: Some(&malformed),
        ..publish()
    }
    .is_valid(false));
    assert!(address(0).is_rpc_response() && !address(1).is_rpc_response());
    assert!(address(1).is_rpc_method() && address(0x7FFF).is_rpc_method());
    assert!(address(0x8000).is_event() && address(0xFFFE).is_event());
    assert!(!address(0xFFFF).is_event());
}

#[test]
fn priority_domain_and_payload_presence() {
    for (priority, valid) in [
        (0, true),
        (7, true),
        (-1, false),
        (8, false),
        (i32::MAX, false),
        (i32::MIN, false),
    ] {
        let mut h = publish();
        h.priority = priority;
        assert_eq!(h.is_valid(false), valid);
    }
    let encoded = publish().with_encoding(EncodingId(1));
    assert!(encoded.is_valid(true) && !encoded.is_valid(false));
    assert!(!publish().is_valid(true));
}

#[test]
fn traceparent_rules() {
    assert!(TraceRules::KnownPrefix.accepts(TRACE_00));
    assert!(TraceRules::NonEmptyExtension.accepts(TRACE_00));
    let refused: [&[u8]; 11] = [
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01- ",
        b"",
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-0",
        b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        b"00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
        b"00-00000000000000000000000000000000-00f067aa0ba902b7-01",
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-",
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-x",
        b"00_4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01x",
    ];
    use up_core::attributes::TraceParentError as T;
    let causes = [
        T::MalformedSyntax,
        T::BadLength,
        T::BadLength,
        T::ForbiddenVersion,
        T::NonHex,
        T::ZeroTraceId,
        T::ZeroParentId,
        T::InvalidExtension,
        T::InvalidExtension,
        T::BadSeparator,
        T::InvalidExtension,
    ];
    for (text, cause) in refused.into_iter().zip(causes) {
        let Ok(trace) = TraceParent::<64>::from_bytes(text) else {
            panic!("trace test input exceeds capacity");
        };
        for rules in [TraceRules::KnownPrefix, TraceRules::NonEmptyExtension] {
            assert_eq!(trace.validate(rules), Err(cause));
            assert_eq!(trace.is_valid(rules), trace.validate(rules).is_ok());
            assert_eq!(rules.validate(text), Err(cause));
            assert!(!rules.accepts(text));
            if !text.is_empty() {
                let header = publish()
                    .with_traceparent(text)
                    .with_encoding(EncodingId(1));
                assert_eq!(
                    header.validate_with(rules, false),
                    Err(E::InvalidTraceparent(cause))
                );
            }
        }
    }
    let bare: &[u8] = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-";
    let extended: &[u8] = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-x-y";
    let header = publish().with_traceparent(bare);
    assert_eq!(
        header.validate_with(TraceRules::NonEmptyExtension, false),
        Err(E::InvalidTraceparent(T::EmptyExtension))
    );
    assert_eq!(header.validate_with(TraceRules::KnownPrefix, false), Ok(()));
    let reserved = b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-";
    assert_eq!(
        publish()
            .with_traceparent(reserved)
            .validate_with(TraceRules::NonEmptyExtension, false),
        Err(E::InvalidTraceparent(T::ForbiddenVersion))
    );
    assert!(TraceRules::KnownPrefix.accepts(bare));
    assert!(!TraceRules::NonEmptyExtension.accepts(bare));
    assert!(TraceRules::KnownPrefix.accepts(extended));
    assert!(TraceRules::NonEmptyExtension.accepts(extended));
    assert!(!TraceRules::KnownPrefix
        .accepts(b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01- "));
    assert!(TraceRules::KnownPrefix.accepts_optional(b""));
    assert!(TraceRules::KnownPrefix.accepts_optional(TRACE_00));
    assert!(!TraceRules::KnownPrefix.accepts_optional(b"x"));
    assert!(UAttributesRef {
        traceparent: Some(TRACE_00),
        ..publish()
    }
    .is_valid(false));
    for traceparent in [None, Some(&b""[..])] {
        let header = UAttributesRef {
            traceparent,
            ..publish()
        };
        for rules in [TraceRules::KnownPrefix, TraceRules::NonEmptyExtension] {
            assert_eq!(header.validate_with(rules, false), Ok(()));
        }
    }
    assert!(!UAttributesRef {
        traceparent: Some(b"x"),
        ..publish()
    }
    .is_valid(false));
    let strict = UAttributesRef {
        traceparent: Some(bare),
        ..publish()
    };
    assert!(strict.is_valid(false));
    assert!(!strict.is_valid_with(TraceRules::NonEmptyExtension, false));
}

#[test]
fn a_long_valid_traceparent_is_accepted_whole() {
    let mut text = [b'x'; 300];
    text[..56].copy_from_slice(b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-");
    assert!(TraceRules::NonEmptyExtension.accepts(&text));
    text[299] = b' ';
    assert!(!TraceRules::KnownPrefix.accepts(&text));
}

#[test]
fn traceparent_over_capacity_is_refused_not_shortened() {
    let text = [b'a'; 129];
    assert_eq!(
        EcuTraceParent::from_bytes(&text),
        Err(UAttributesError::TraceParentTooLong)
    );
    assert_eq!(
        EcuTraceParent::from_bytes(&[b'a'; 4096]),
        Err(UAttributesError::TraceParentTooLong)
    );
    for length in [0, 1, 55, 127, 128] {
        let part = &text[..length];
        let Ok(owned) = EcuTraceParent::from_bytes(part) else {
            panic!("fits");
        };
        assert_eq!(owned.as_bytes(), part);
        assert_eq!((owned.len(), owned.is_empty()), (length, length == 0));
        assert_eq!(owned.capacity(), 128);
    }
}

#[test]
fn explicit_profile_token_capacities_are_exact() {
    let ecu_jwt = [b'j'; 512];
    let ecu_fits = UAttributesRef {
        token: Some(&ecu_jwt),
        ..request()
    };
    let Ok(ecu_owned) = EcuAttributes::from_ref(&ecu_fits) else {
        panic!("a 512-byte token fits the ECU profile");
    };
    assert_eq!(ecu_owned.as_attributes_ref(), ecu_fits);
    let ecu_too_long = [b't'; 513];
    assert_eq!(
        EcuAttributes::from_ref(&UAttributesRef {
            token: Some(&ecu_too_long),
            ..request()
        }),
        Err(UAttributesError::TokenTooLong)
    );
    let std_jwt = [b's'; 2048];
    let std_fits = request().with_token(&std_jwt);
    let Ok(std_owned) = StandardAttributes::from_ref(&std_fits) else {
        panic!("a 2048-byte token fits the Standard profile");
    };
    assert_eq!(std_owned.as_attributes_ref(), std_fits);
    let large_jwt = [b'l'; 4096];
    let large_fits = request().with_token(&large_jwt);
    let Ok(large_owned) = LargeTokenAttributes::from_ref(&large_fits) else {
        panic!("a 4096-byte token fits the LargeToken profile");
    };
    assert_eq!(large_owned.as_attributes_ref(), large_fits);
    assert_eq!(large_owned.token(), Some(&large_jwt[..]));
}

#[test]
fn token_capacity_is_generic() {
    let text = [b't'; 33];
    let view = |n: usize| UAttributesRef {
        token: Some(&text[..n]),
        ..request()
    };
    let Ok(fit_32) = UAttributes::<32, 128>::from_ref(&view(32)) else {
        panic!("32-byte token fits cap 32");
    };
    assert_eq!(fit_32.as_attributes_ref(), view(32));
    assert_eq!(
        UAttributes::<32, 128>::from_ref(&view(33)),
        Err(UAttributesError::TokenTooLong)
    );
    let Ok(fit_0) = UAttributes::<0, 128>::from_ref(&view(0)) else {
        panic!("empty token fits cap 0");
    };
    assert_eq!(fit_0.as_attributes_ref(), view(0));
    assert_eq!(fit_0.token(), Some(&b""[..]));
    assert_eq!(
        UAttributes::<0, 128>::from_ref(&view(1)),
        Err(UAttributesError::TokenTooLong)
    );
    let Ok(fit_8k) = UAttributes::<8192, 128>::from_ref(&view(33)) else {
        panic!("33-byte token fits cap 8192");
    };
    assert_eq!(fit_8k.as_attributes_ref(), view(33));
    let Ok(token) = TokenBuf::<4>::from_bytes(b"abcd") else {
        panic!("fits");
    };
    assert_eq!(token.as_bytes(), b"abcd");
    assert_eq!(
        (token.len(), token.is_empty(), token.capacity()),
        (4, false, 4)
    );
    let Ok(other) = TokenBuf::<4>::from_bytes(b"abcd") else {
        panic!("fits")
    };
    assert_eq!(token, other);
    let Ok(short) = TokenBuf::<4>::from_bytes(b"abc") else {
        panic!("3-byte token fits cap 4");
    };
    assert_eq!(short.as_bytes(), b"abc");
    assert_eq!(
        (short.len(), short.is_empty(), short.capacity()),
        (3, false, 4)
    );
    assert!(!format!("{token:?}").contains("abcd"));
}

#[test]
fn owned_header_reports_the_first_field_that_does_not_fit() {
    let token = [b't'; 65];
    let trace = [b'a'; 129];
    assert_eq!(
        UAttributes::<64, 128>::from_ref(&UAttributesRef {
            traceparent: Some(&trace),
            ..request()
        }),
        Err(UAttributesError::TraceParentTooLong)
    );
    assert_eq!(
        UAttributes::<64, 128>::from_ref(&UAttributesRef {
            token: Some(&token),
            traceparent: Some(&trace),
            ..request()
        }),
        Err(UAttributesError::TokenTooLong)
    );
}

#[test]
fn owned_header_round_trips_and_has_getters() {
    let views = [
        publish(),
        notification(),
        response(),
        UAttributesRef {
            token: Some(b"token"),
            traceparent: Some(TRACE_00),
            permission_level: Some(0),
            encoding: Some(EncodingId(0xF001)),
            ..request()
        },
        UAttributesRef {
            token: Some(b""),
            traceparent: Some(b""),
            ..request()
        },
    ];
    for view in views {
        let Ok(owned) = UAttributes::<512, 128>::from_ref(&view) else {
            panic!("fits");
        };
        let back = owned.as_attributes_ref();
        assert_eq!(back, view);
        for has_payload in [false, true] {
            assert_eq!(owned.is_valid(has_payload), view.is_valid(has_payload));
            assert_eq!(owned.validate(has_payload), view.validate(has_payload));
            for rules in [TraceRules::KnownPrefix, TraceRules::NonEmptyExtension] {
                let verdict = view.validate_with(rules, has_payload);
                assert_eq!(owned.validate_with(rules, has_payload), verdict);
                assert_eq!(owned.is_valid_with(rules, has_payload), verdict.is_ok());
            }
        }
        assert_eq!(owned.kind(), view.kind);
        assert_eq!(owned.id(), view.id);
        assert_eq!(owned.source(), view.source);
        assert_eq!(owned.sink(), view.sink);
        assert_eq!(owned.token(), view.token);
        assert_eq!(owned.traceparent(), view.traceparent);
        assert_eq!(owned.priority(), view.priority);
        assert_eq!(owned.ttl(), view.ttl);
        assert_eq!(owned.permission_level(), view.permission_level);
        assert_eq!(owned.request_id(), view.request_id);
        assert_eq!(owned.commstatus(), view.commstatus);
        assert_eq!(owned.encoding(), view.encoding);
    }
    let Ok(a) = UAttributes::<16, 128>::from_ref(&UAttributesRef {
        token: Some(b"a"),
        ..request()
    }) else {
        panic!("fits");
    };
    let Ok(b) = UAttributes::<16, 128>::from_ref(&UAttributesRef {
        token: Some(b"b"),
        ..request()
    }) else {
        panic!("fits");
    };
    assert_ne!(a, b);
}

#[test]
fn equality_is_field_wise() {
    assert_eq!(publish(), publish());
    assert_ne!(publish(), notification());
    assert_ne!(request().with_token(b"a"), request().with_token(b"b"));
    assert_ne!(request().with_token(b""), request());
    assert_ne!(request().with_sink(address(2)), request());
    let message = UMessage {
        attributes: Some(publish()),
        payload: Some(b"x"),
    };
    assert_eq!(message, message);
    assert_ne!(
        message,
        UMessage {
            payload: Some(b"y"),
            ..message.clone()
        }
    );
    assert_eq!(UPriority::CS3, UPriority::CS3);
    assert_ne!(UPriority::CS3, UPriority::CS4);
    assert_ne!(UMessageType::Request, UMessageType::Response);
    assert_ne!(TraceRules::KnownPrefix, TraceRules::NonEmptyExtension);
    assert_ne!(EncodingClass::Contract, EncodingClass::Registry);
}

#[test]
fn message_types_and_priorities() {
    let kinds = [
        (UMessageType::Publish, 1, "up-pub.v1"),
        (UMessageType::Request, 2, "up-req.v1"),
        (UMessageType::Response, 3, "up-res.v1"),
        (UMessageType::Notification, 4, "up-not.v1"),
    ];
    for (kind, number, cloud_event) in kinds {
        assert_eq!(kind.to_i32(), number);
        assert_eq!(kind.as_cloud_event_str(), cloud_event);
        assert_eq!(UMessageType::from_i32(number), Ok(Some(kind)));
    }
    assert_eq!(UMessageType::from_i32(0), Ok(None));
    for number in [-1, 5, i32::MIN, i32::MAX] {
        let refused = Err(UAttributesError::UnknownMessageType);
        assert_eq!(UMessageType::from_i32(number), refused);
    }
    let classes = [
        UPriority::CS0,
        UPriority::CS1,
        UPriority::CS2,
        UPriority::CS3,
        UPriority::CS4,
        UPriority::CS5,
        UPriority::CS6,
    ];
    for (rank, class) in (1_i32..).zip(classes) {
        assert_eq!(i32::from(class.rank()), rank);
        assert_eq!(class.to_i32(), rank);
        assert_eq!(class.is_rpc_eligible(), rank >= 5);
        assert_eq!(UPriority::from_i32(rank), Ok(Some(class)));
        assert_eq!(UPriority::originate(Some(class)), class);
        assert_eq!(UPriority::effective_i32(rank), rank);
    }
    assert_eq!(UPriority::from_i32(0), Ok(None));
    for number in [-1, 8, i32::MIN, i32::MAX] {
        assert_eq!(
            UPriority::from_i32(number),
            Err(UAttributesError::UnknownPriority)
        );
    }
    assert_eq!(UPriority::originate(None), UPriority::CS4);
    assert_eq!(UPriority::effective_i32(0), UPriority::CS1.to_i32());
    assert_eq!(UPriority::effective_i32(9), 9);
}

#[test]
fn encodings() {
    assert_eq!(EncodingId::from_u32(0xFFFF), Ok(EncodingId(0xFFFF)));
    assert_eq!(
        EncodingId::from_u32(0x1_0000),
        Err(UAttributesError::EncodingTooWide)
    );
    assert_eq!(EncodingId(0xABCD).to_u32(), 0xABCD);
    let class = |n: u16| EncodingId(n).class();
    assert_eq!(class(0), EncodingClass::Contract);
    assert_eq!(class(1), EncodingClass::Registry);
    assert_eq!(class(0xDFFF), EncodingClass::Registry);
    assert_eq!(class(0xE000), EncodingClass::Reserved);
    assert_eq!(class(0xEFFF), EncodingClass::Reserved);
    assert_eq!(class(0xF000), EncodingClass::PrivateUse);
    assert_eq!(class(0xFFFE), EncodingClass::PrivateUse);
    assert_eq!(class(0xFFFF), EncodingClass::Reserved);
}

#[test]
fn send_decisions_follow_the_refusal_order() {
    let unavailable = refusal(UCode::Unavailable);
    let denied = refusal(UCode::PermissionDenied);
    let good = UMessage {
        attributes: Some(publish()),
        payload: None,
    };
    let bad = UMessage {
        attributes: None,
        payload: None,
    };
    assert!(good.can_send() && good.can_send_with(TraceRules::NonEmptyExtension));
    assert!(!bad.can_send());
    assert!(!UMessage {
        attributes: Some(publish()),
        payload: Some(b""),
    }
    .can_send());
    assert!(UMessage {
        attributes: Some(UAttributesRef {
            encoding: Some(EncodingId(1)),
            ..publish()
        }),
        payload: Some(b""),
    }
    .can_send());

    let earlier = SendRefusal {
        code: denied,
        cause: 7,
    };
    let failure = SendRefusal {
        code: unavailable,
        cause: 9,
    };
    let mut outcomes = SendOutcomes {
        earlier: Some(earlier),
        is_in_domain: false,
        failure: Some(failure),
    };
    let invalid = SendDecision::decide(&bad, outcomes);
    assert_eq!(invalid, SendDecision::Invalid(E::MissingAttributes));
    assert_eq!(invalid.code(), UCode::InvalidArgument);
    let refused = SendDecision::decide(&good, outcomes);
    assert_eq!(refused, SendDecision::Earlier(earlier));
    assert_eq!(refused.code(), UCode::PermissionDenied);
    outcomes.earlier = None;
    let outside = SendDecision::decide(&good, outcomes);
    assert_eq!(outside, SendDecision::OutOfRange);
    assert_eq!(outside.code(), UCode::OutOfRange);
    outcomes.is_in_domain = true;
    let failed = SendDecision::decide(&good, outcomes);
    assert_eq!(failed, SendDecision::Runtime(failure));
    assert_eq!(failed.code(), UCode::Unavailable);
    outcomes.failure = None;
    assert_eq!(outcomes, SendOutcomes::accepted());
    let handed = SendDecision::decide(&good, outcomes);
    assert_eq!(handed, SendDecision::Handed(&good));
    assert_eq!(handed.code(), UCode::Ok);
    let bare: &[u8] = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-";
    let traced = UMessage {
        attributes: Some(UAttributesRef {
            traceparent: Some(bare),
            ..publish()
        }),
        payload: None,
    };
    assert_eq!(
        SendDecision::decide(&traced, outcomes),
        SendDecision::Handed(&traced)
    );
    assert_eq!(
        SendDecision::decide_with(TraceRules::NonEmptyExtension, &traced, outcomes),
        SendDecision::Invalid(E::InvalidTraceparent(
            up_core::attributes::TraceParentError::EmptyExtension
        ))
    );
}

/// Every reason, in the order the rules are checked: each row breaks one more
/// rule than the row after it.
#[test]
fn validation_names_the_first_broken_rule() {
    let zero_instance = fields(b"vcu.my_vin", 0x10AB, 0, 1, 0x8001);
    let any_version = fields(b"vcu.my_vin", 0x10AB, 1, 0xFF, 0x8001);
    let mut view = UAttributesRef {
        kind: None,
        id: None,
        source: None,
        sink: Some(zero_instance),
        priority: 8,
        permission_level: Some(0),
        token: Some(b""),
        request_id: Some(v4()),
        commstatus: Some(UStatusCode::from_raw(0)),
        traceparent: Some(b"x"),
        ..UAttributesRef::empty()
    };
    let malformed = EndpointError::Malformed(UUriError::ZeroInstanceId);
    macro_rules! step {
        ($reason:expr, $($field:ident = $value:expr),+) => {
            assert_eq!(view.validate(true), Err($reason));
            assert!(!view.is_valid(true));
            $(view.$field = $value;)+
        };
    }
    // Publish.
    step!(E::PriorityOutOfRange, priority = 0);
    step!(E::MissingMessageType, kind = Some(UMessageType::Publish));
    step!(E::MissingSource, source = Some(zero_instance));
    step!(E::InvalidSource(malformed), source = Some(any_version));
    step!(
        E::InvalidSource(EndpointError::Wildcard),
        source = Some(address(1))
    );
    step!(
        E::InvalidSource(EndpointError::NotTopic),
        source = Some(address(0x8001))
    );
    step!(E::InvalidSink(malformed), sink = Some(address(0)));
    step!(
        E::SinkNotAuthorityOnly,
        sink = Some(uri(b"//vcu.my_vin/FFFF/FFFF/FF/FFFF"))
    );
    step!(E::UnexpectedRequestId, request_id = None);
    step!(E::UnexpectedCommstatus, commstatus = None);
    step!(E::UnexpectedPermissionLevel, permission_level = None);
    step!(E::UnexpectedToken, token = None);
    step!(E::MissingId, id = Some(v4()));
    step!(E::InvalidId, id = Some(v7()));
    step!(
        E::InvalidTraceparent(up_core::attributes::TraceParentError::BadLength),
        traceparent = Some(b"")
    );
    step!(E::MissingEncoding, encoding = Some(EncodingId(1)));
    assert_eq!(view.validate(true), Ok(()));
    assert_eq!(view.validate(false), Err(E::UnexpectedEncoding));
    // Notification.
    view.kind = Some(UMessageType::Notification);
    view.sink = None;
    step!(E::MissingSink, sink = Some(address(1)));
    step!(
        E::InvalidSink(EndpointError::NotReply),
        sink = Some(address(0))
    );
    assert_eq!(view.validate(true), Ok(()));
    // Request.
    view.kind = Some(UMessageType::Request);
    step!(
        E::InvalidSource(EndpointError::NotReply),
        source = Some(address(0))
    );
    step!(
        E::InvalidSink(EndpointError::NotMethod),
        sink = Some(address(1))
    );
    step!(E::PriorityBelowRpc, priority = 5);
    step!(E::MissingTtl, ttl = 1);
    assert_eq!(view.validate(true), Ok(()));
    // Response.
    view.kind = Some(UMessageType::Response);
    step!(
        E::InvalidSource(EndpointError::NotMethod),
        source = Some(address(1))
    );
    view.sink = Some(address(0));
    step!(E::MissingRequestId, request_id = Some(v4()));
    step!(E::InvalidRequestId, request_id = Some(v7()));
    assert_eq!(view.validate(true), Ok(()));
}

#[test]
fn addresses_are_checked_for_their_role() {
    let zero_instance = fields(b"vcu.my_vin", 0x10AB, 0, 1, 0);
    let malformed = EndpointError::Malformed(UUriError::ZeroInstanceId);
    for resource in [0, 1, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF] {
        let endpoint = address(resource);
        let verdict = |matches: bool, refusal: EndpointError| match (resource, matches) {
            (0xFFFF, _) => Err(EndpointError::Wildcard),
            (_, true) => Ok(endpoint),
            (_, false) => Err(refusal),
        };
        assert_eq!(
            TopicAddress::new(endpoint).map(TopicAddress::uri),
            verdict(resource >= 0x8000, EndpointError::NotTopic)
        );
        assert_eq!(
            MethodAddress::new(endpoint).map(MethodAddress::uri),
            verdict((1..0x8000).contains(&resource), EndpointError::NotMethod)
        );
        assert_eq!(
            ReplyAddress::new(endpoint).map(ReplyAddress::uri),
            verdict(resource == 0, EndpointError::NotReply)
        );
    }
    assert_eq!(TopicAddress::new(zero_instance).err(), Some(malformed));
    assert_eq!(MethodAddress::new(zero_instance).err(), Some(malformed));
    assert_eq!(ReplyAddress::new(zero_instance).err(), Some(malformed));
}

#[test]
fn constructors_build_valid_headers() {
    let (Ok(topic), Ok(method), Ok(reply)) = (
        TopicAddress::new(address(0x8001)),
        MethodAddress::new(address(1)),
        ReplyAddress::new(address(0)),
    ) else {
        panic!("roles fit");
    };
    assert_eq!(UAttributesRef::publish(v7(), topic), Ok(publish()));
    assert_eq!(
        UAttributesRef::notification(v7(), topic, reply),
        Ok(notification())
    );
    assert_eq!(
        UAttributesRef::request(v7(), reply, method, 1000),
        Ok(request())
    );
    let answer = UAttributesRef {
        id: Some(v7_reply()),
        priority: 5,
        ttl: 1000,
        ..response()
    };
    assert_eq!(UAttributesRef::response(v7_reply(), &request()), Ok(answer));

    let bad_id = Err(E::InvalidId);
    assert_eq!(UAttributesRef::publish(v4(), topic), bad_id);
    assert_eq!(UAttributesRef::notification(v4(), topic, reply), bad_id);
    assert_eq!(UAttributesRef::request(v4(), reply, method, 1), bad_id);
    assert_eq!(UAttributesRef::response(v4(), &request()), bad_id);
    // `Rpc.providerReply`: response id must differ from request.id.
    assert_eq!(UAttributesRef::response(v7(), &request()), bad_id);
    let no_ttl = UAttributesRef::request(v4(), reply, method, 0);
    assert_eq!(no_ttl, Err(E::MissingTtl));

    // The answer copies nothing but the reply fields, whatever the request carries.
    let full = UAttributesRef {
        priority: 7,
        token: Some(b"t"),
        permission_level: Some(3),
        traceparent: Some(TRACE_00),
        encoding: Some(EncodingId(9)),
        ..request()
    };
    let Ok(built) = UAttributesRef::response(v7_reply(), &full) else {
        panic!("a request with a payload is answered");
    };
    assert_eq!((built.source, built.sink), (full.sink, full.source));
    assert_eq!((built.priority, built.ttl), (7, 1000));
    assert_eq!(built.request_id, full.id);
    assert_ne!(built.id, full.id);
    assert!(built.token.is_none() && built.permission_level.is_none());
    assert!(built.traceparent.is_none() && built.encoding.is_none());

    assert_eq!(
        UAttributesRef::response(v7_reply(), &publish()),
        Err(E::NotRequest)
    );
    let low = UAttributesRef {
        priority: 4,
        ..request()
    };
    assert_eq!(
        UAttributesRef::response(v7_reply(), &low),
        Err(E::PriorityBelowRpc)
    );
}

#[test]
fn capacity_choice_never_truncates_frame_credentials() {
    let bytes = [b'k'; 2049];
    for n in [512, 513, 1500, 2048, 2049] {
        let view = request().with_token(&bytes[..n]);
        let ecu = EcuAttributes::from_ref(&view);
        let std_hdr = StandardAttributes::from_ref(&view);
        let ecu_frame = EcuFrame::for_len(&view, None, WireFormatId(1));
        let std_frame = StandardFrame::for_len(&view, None, WireFormatId(1));
        for (limit, header, frame) in [
            (
                512,
                ecu.as_ref().map(|h| h.as_attributes_ref()),
                ecu_frame
                    .as_ref()
                    .map(|m| m.attributes().as_attributes_ref()),
            ),
            (
                2048,
                std_hdr.as_ref().map(|h| h.as_attributes_ref()),
                std_frame
                    .as_ref()
                    .map(|m| m.attributes().as_attributes_ref()),
            ),
        ] {
            if n <= limit {
                assert_eq!(header, Ok(view.clone()));
                assert_eq!(frame, Ok(view.clone()));
            } else {
                assert_eq!(header, Err(&UAttributesError::TokenTooLong));
                assert_eq!(
                    frame,
                    Err(&UStatusCode::from_code(UCode::ResourceExhausted))
                );
            }
        }
    }
}

#[test]
fn builders_preserve_raw_presence_and_leave_validation_explicit() {
    const H: UAttributesRef<'static> = UAttributesRef::empty()
        .with_priority(UPriority::CS4)
        .with_ttl(123)
        .with_token(b"credential")
        .with_traceparent(b"")
        .with_permission_level(0)
        .with_encoding(EncodingId(5))
        .with_commstatus(UStatusCode::from_raw(-9));
    assert_eq!(
        H,
        UAttributesRef {
            priority: 5,
            ttl: 123,
            token: Some(b"credential"),
            traceparent: Some(b""),
            permission_level: Some(0),
            encoding: Some(EncodingId(5)),
            commstatus: Some(UStatusCode::from_raw(-9)),
            ..UAttributesRef::empty()
        }
    );
    assert!(!format!("{H:?}").contains("credential"));
    assert_eq!(UAttributesRef::empty().priority, 0);
    assert_eq!(
        UAttributesRef {
            priority: 8,
            ..publish()
        }
        .validate(false),
        Err(E::PriorityOutOfRange)
    );
    assert_eq!(
        publish().with_token(b"x").validate(false),
        Err(E::UnexpectedToken)
    );
    assert_eq!(request().with_ttl(0).validate(false), Err(E::MissingTtl));
    assert_eq!(
        publish().with_encoding(EncodingId(1)).validate(false),
        Err(E::UnexpectedEncoding)
    );
}

#[test]
fn copy_from_raw_ref_preserves_state_on_refusal_and_shrinks_cleanly() {
    let mut owned = UAttributes::<8, 64>::empty_raw();
    assert_eq!(owned.as_attributes_ref(), UAttributesRef::empty());

    let long_view = request().with_token(b"12345678").with_traceparent(TRACE_00);
    assert_eq!(owned.copy_from_raw_ref(&long_view), Ok(()));
    assert_eq!(owned.as_attributes_ref(), long_view);

    // Token overflow takes precedence over trace overflow and preserves `owned`.
    let both_over = request()
        .with_token(b"123456789")
        .with_traceparent(&[b'x'; 65]);
    assert_eq!(
        owned.copy_from_raw_ref(&both_over),
        Err(UAttributesError::TokenTooLong)
    );
    assert_eq!(owned.as_attributes_ref(), long_view);

    // Trace overflow preserves `owned`.
    let trace_over = request().with_token(b"ab").with_traceparent(&[b'y'; 65]);
    assert_eq!(
        owned.copy_from_raw_ref(&trace_over),
        Err(UAttributesError::TraceParentTooLong)
    );
    assert_eq!(owned.as_attributes_ref(), long_view);

    // Long -> short -> empty -> absent transitions.
    let short_view = request().with_token(b"ab").with_traceparent(b"");
    assert_eq!(owned.copy_from_raw_ref(&short_view), Ok(()));
    assert_eq!(owned.as_attributes_ref(), short_view);

    let empty_view = request().with_token(b"");
    assert_eq!(owned.copy_from_raw_ref(&empty_view), Ok(()));
    assert_eq!(owned.as_attributes_ref(), empty_view);

    let absent_view = UAttributesRef::empty();
    assert_eq!(owned.copy_from_raw_ref(&absent_view), Ok(()));
    assert_eq!(owned.as_attributes_ref(), absent_view);
}

#[test]
fn message_type_wire_u8_and_empty_consts() {
    assert_eq!(core::mem::size_of::<UMessageType>(), 1);
    assert_eq!(core::mem::size_of::<Option<UMessageType>>(), 1);
    let kinds = [
        (UMessageType::Publish, 1u8),
        (UMessageType::Request, 2u8),
        (UMessageType::Response, 3u8),
        (UMessageType::Notification, 4u8),
    ];
    for (kind, byte) in kinds {
        assert_eq!(kind.as_wire_u8(), byte);
        assert_eq!(i32::from(kind.as_wire_u8()), kind.to_i32());
        assert_eq!(UMessageType::from_wire_u8(byte), Ok(Some(kind)));
    }
    assert_eq!(UMessageType::from_wire_u8(0), Ok(None));
    for byte in 5u8..=255 {
        assert_eq!(
            UMessageType::from_wire_u8(byte),
            Err(UAttributesError::UnknownMessageType)
        );
    }

    assert_eq!(TokenBuf::<8>::EMPTY.as_bytes(), b"");
    assert_eq!(TokenBuf::<8>::EMPTY.len(), 0);
    assert_eq!(TraceParent::<55>::EMPTY.as_bytes(), b"");
    assert_eq!(TraceParent::<55>::EMPTY.len(), 0);

    let mut attrs = UAttributes::<8, 64>::EMPTY;
    assert_eq!(attrs, UAttributes::<8, 64>::empty_raw());
    assert_eq!(attrs.as_attributes_ref(), UAttributesRef::empty());
    // Absent -> absent -> present -> absent in-place transitions.
    assert_eq!(attrs.copy_from_raw_ref(&UAttributesRef::empty()), Ok(()));
    assert_eq!(attrs.token(), None);
    let with_tok = request().with_token(b"secret");
    assert_eq!(attrs.copy_from_raw_ref(&with_tok), Ok(()));
    assert_eq!(attrs.token(), Some(&b"secret"[..]));
    assert_eq!(attrs.copy_from_raw_ref(&request()), Ok(()));
    assert_eq!(attrs.token(), None);
}

#[test]
fn token_hygiene_clear_ct_eq_expose_secret_and_redacted_debug() -> Result<(), UAttributesError> {
    let mut tok = TokenBuf::<16>::from_bytes(b"s3cr3t-key")?;
    assert_eq!(tok.expose_secret(), b"s3cr3t-key");
    assert_eq!(tok.as_bytes(), b"s3cr3t-key");
    assert_eq!(
        format!("{tok:?}"),
        "TokenBuf { capacity: 16, bytes: <redacted> }"
    );
    assert_eq!(
        format!("{:?}", TokenBuf::<16>::EMPTY),
        "TokenBuf { capacity: 16, bytes: <redacted> }"
    );

    let same = TokenBuf::<16>::from_bytes(b"s3cr3t-key")?;
    let diff_last = TokenBuf::<16>::from_bytes(b"s3cr3t-kez")?;
    let diff_len = TokenBuf::<16>::from_bytes(b"s3cr3t")?;
    assert!(tok.ct_eq(&same));
    assert!(!tok.ct_eq(&diff_last));
    assert!(!tok.ct_eq(&diff_len));
    assert!(tok.ct_eq_bytes(b"s3cr3t-key"));
    assert!(!tok.ct_eq_bytes(b"s3cr3t-kez"));
    assert!(!tok.ct_eq_bytes(b"s3cr3t"));

    assert!(up_core::attributes::ct_eq_bytes(b"", b""));
    assert!(up_core::attributes::ct_eq_bytes(b"bearer", b"bearer"));
    assert!(!up_core::attributes::ct_eq_bytes(b"bearer", b"beareR"));
    assert!(!up_core::attributes::ct_eq_bytes(b"bearer", b"beare"));
    assert!(TokenBuf::<0>::EMPTY.ct_eq(&TokenBuf::<0>::EMPTY));

    tok.clear();
    assert!(tok.is_empty());
    assert_eq!(tok.len(), 0);
    assert_eq!(tok.expose_secret(), b"");
    assert!(tok.ct_eq(&TokenBuf::<16>::EMPTY));
    assert!(!tok.ct_eq(&same));

    let req_view = request().with_token(b"bearer-token");
    assert_eq!(req_view.expose_token(), Some(&b"bearer-token"[..]));
    assert!(req_view.token_ct_eq(b"bearer-token"));
    assert!(!req_view.token_ct_eq(b"bearer-tokeN"));
    assert!(!UAttributesRef::empty().token_ct_eq(b""));

    let mut owned = EcuAttributes::from_ref(&req_view)?;
    assert_eq!(owned.expose_token(), Some(&b"bearer-token"[..]));
    assert!(owned.token_ct_eq(b"bearer-token"));
    assert!(!owned.token_ct_eq(b"wrong"));
    owned.clear();
    assert_eq!(owned.expose_token(), None);
    assert!(!owned.token_ct_eq(b"bearer-token"));
    assert!(!owned.token_ct_eq(b""));
    assert_eq!(owned.as_attributes_ref(), UAttributesRef::empty());
    Ok(())
}
