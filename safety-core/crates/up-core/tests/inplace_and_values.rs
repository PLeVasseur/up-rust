// SPDX-License-Identifier: Apache-2.0
//! Verification of in-place header initialization, value-type ergonomics,
//! typed-time expiry helpers, and status/URI/UUID conversion contracts.
#![forbid(unsafe_code)]
#![allow(clippy::arithmetic_side_effects)]

mod common;

use common::{TRACE_00, V7_ID as ID_A, V7_REPLY_ID as ID_B};
use core::error::Error;
use up_core::attributes::{
    SendDecision, SendOutcomes, SendRefusal, TokenBuf, TraceParent, TraceParentError, TraceRules,
    UAttributesError, UMessage,
};
use up_core::frame::TransportOrigin;
use up_core::hex::HexError;
use up_core::loan::{ReceiveFault, WriteFault};
use up_core::loopback::Loopback;
use up_core::profiles::{EcuAttributes, LargeTokenAttributes, StandardAttributes};
use up_core::time::{Entropy62, EpochMs};
use up_core::uri::{UUriError, UriTextBuf};
use up_core::uuid::UuidError;
use up_core::{
    AuthorityName, EncodingId, EntityId, MethodAddress, RefusalCode, ReplyAddress, TopicAddress,
    UAttributesRef, UCode, UPriority, UStatus, UStatusCode, UUri, UuidIssuer, UUID,
};

macro_rules! local_uri {
    ($entity:expr, $resource:expr) => {
        match UUri::local($entity, 1, 1, $resource) {
            Ok(uri) => uri,
            Err(_) => panic!("valid local URI"),
        }
    };
}
const TOPIC_CONST: UUri = local_uri!(0x10AB, 0x8001);
const METHOD_CONST: UUri = local_uri!(0x00BB, 7);
const REPLY_CONST: UUri = local_uri!(0x00AA, 0);
const ANY_CONST: UUri = UUri::any();

#[test]
fn init_validated_is_atomic_and_never_leaks_credentials_on_refusal() -> Result<(), UStatusCode> {
    let mut std_attrs = StandardAttributes::EMPTY;
    let mut large_attrs = LargeTokenAttributes::EMPTY;
    let rules = TraceRules::KnownPrefix;

    let reply = ReplyAddress::new(&REPLY_CONST)?;
    let method = MethodAddress::new(&METHOD_CONST)?;
    let topic = TopicAddress::new(&TOPIC_CONST)?;

    // Refused: invalid header (Publish with token) leaves EMPTY destination untouched.
    let mut bad_pub = UAttributesRef::publish(ID_A, topic)?;
    bad_pub.token = Some(b"secret-never-copy");
    assert_eq!(
        std_attrs.init_validated(&bad_pub, rules, false),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(std_attrs, StandardAttributes::EMPTY);
    assert_eq!(std_attrs.token(), None);

    // Refused: Request missing TTL leaves LargeTokenAttributes::EMPTY untouched.
    let mut bad_req = UAttributesRef::request(ID_A, reply, method, 1_000)?;
    bad_req.ttl = 0;
    bad_req.token = Some(b"secret-missing-ttl");
    assert_eq!(
        large_attrs.init_validated(&bad_req, rules, false),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(large_attrs, LargeTokenAttributes::EMPTY);
    assert_eq!(large_attrs.token(), None);

    // Refused: over-capacity token (> 2048 B for Standard, > 4096 B for LargeToken)
    // leaves EMPTY untouched and never exposes partial bytes.
    let oversized_std = [0xA5u8; 2049];
    let mut over_std_req = UAttributesRef::request(ID_A, reply, method, 1_000)?;
    over_std_req.token = Some(&oversized_std);
    assert_eq!(
        std_attrs.init_validated(&over_std_req, rules, false),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    assert_eq!(std_attrs, StandardAttributes::EMPTY);

    let oversized_large = [0x5Au8; 4097];
    let mut over_large_req = UAttributesRef::request(ID_A, reply, method, 1_000)?;
    over_large_req.token = Some(&oversized_large);
    assert_eq!(
        large_attrs.init_validated(&over_large_req, rules, false),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    assert_eq!(large_attrs, LargeTokenAttributes::EMPTY);

    // Refused: malformed traceparent (> 128 B) fails format check before capacity check.
    let oversized_trace = [b'a'; 129];
    let mut over_trace_req = UAttributesRef::request(ID_A, reply, method, 1_000)?;
    over_trace_req.token = Some(b"secret-before-trace-fail");
    over_trace_req.traceparent = Some(&oversized_trace);
    assert_eq!(
        large_attrs.init_validated(&over_trace_req, rules, false),
        Err(UStatusCode::INVALID_ARGUMENT)
    );
    assert_eq!(large_attrs, LargeTokenAttributes::EMPTY);

    // Valid 129-byte traceparent (passes format validation, fails capacity check).
    let mut long_valid_trace = [b'0'; 129];
    let prefix = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-";
    if let Some(dst) = long_valid_trace.get_mut(..prefix.len()) {
        dst.copy_from_slice(prefix);
    }
    over_trace_req.traceparent = Some(&long_valid_trace);
    assert_eq!(
        large_attrs.init_validated(&over_trace_req, rules, false),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    assert_eq!(large_attrs, LargeTokenAttributes::EMPTY);

    // Accepted initialization writes the credential and traceparent cleanly.
    let secret_a = b"token-alpha-secret";
    let mut ok_req = UAttributesRef::request(ID_A, reply, method, 5_000)?;
    ok_req.token = Some(secret_a);
    ok_req.traceparent = Some(TRACE_00);
    ok_req.encoding = Some(EncodingId(1));
    large_attrs.init_validated(&ok_req, rules, true)?;
    assert_eq!(large_attrs.token(), Some(&secret_a[..]));
    assert_eq!(large_attrs.traceparent(), Some(TRACE_00));

    // Refused overwrite with a second secret leaves the prior valid state intact.
    let mut refused_overwrite = UAttributesRef::request(ID_B, reply, method, 5_000)?;
    refused_overwrite.token = Some(b"token-beta-must-not-appear");
    refused_overwrite.traceparent = Some(&long_valid_trace);
    assert_eq!(
        large_attrs.init_validated(&refused_overwrite, rules, false),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    assert_eq!(large_attrs.id(), Some(ID_A));
    assert_eq!(large_attrs.token(), Some(&secret_a[..]));
    assert!(!format!("{large_attrs:?}").contains("token-alpha"));
    assert!(!format!("{large_attrs:?}").contains("token-beta"));

    // Valid overwrite with Publish (no token) clears prior credential cleanly.
    let ok_pub = UAttributesRef::publish(ID_B, topic)?;
    large_attrs.init_validated(&ok_pub, rules, false)?;
    assert_eq!(large_attrs.id(), Some(ID_B));
    assert_eq!(large_attrs.token(), None);

    // TokenBuf and TraceParent clear + copy_from_bytes.
    let mut tok = TokenBuf::<8>::EMPTY;
    assert_eq!(
        tok.copy_from_bytes(b"123456789"),
        Err(UAttributesError::TokenTooLong)
    );
    assert!(tok.is_empty());
    tok.copy_from_bytes(b"abcd")?;
    assert_eq!(tok.len(), 4);
    assert_eq!(
        tok.copy_from_bytes(b"123456789"),
        Err(UAttributesError::TokenTooLong)
    );
    assert_eq!(tok.len(), 4);
    tok.clear();
    assert!(tok.is_empty());

    let mut tp = TraceParent::<8>::EMPTY;
    assert_eq!(
        tp.copy_from_bytes(b"123456789"),
        Err(UAttributesError::TraceParentTooLong)
    );
    assert!(tp.is_empty());
    tp.copy_from_bytes(b"trace")?;
    assert_eq!(tp.as_ref(), b"trace");
    tp.clear();
    assert!(tp.is_empty());

    Ok(())
}

#[test]
fn value_types_and_conversion_lattice() -> Result<(), Box<dyn Error>> {
    // Status & RefusalCode named constants, Error impl, with_code_message, code-only Display.
    assert_eq!(UStatusCode::OK, UStatusCode::from_code(UCode::Ok));
    assert_eq!(
        UStatusCode::INVALID_ARGUMENT.refusal_code(),
        Some(RefusalCode::INVALID_ARGUMENT)
    );
    assert_eq!(UStatusCode::OK.refusal_code(), None);
    assert_eq!(
        UStatusCode::from(RefusalCode::RESOURCE_EXHAUSTED),
        UStatusCode::RESOURCE_EXHAUSTED
    );
    assert_eq!(UCode::from(RefusalCode::NOT_FOUND), UCode::NotFound);
    assert_eq!(
        UStatus::from(RefusalCode::UNAUTHENTICATED).code(),
        UStatusCode::UNAUTHENTICATED
    );
    let refusal_as_err: &dyn Error = &RefusalCode::PERMISSION_DENIED;
    assert_eq!(refusal_as_err.to_string(), "PERMISSION_DENIED");
    let msg_status = UStatus::with_code_message(UStatusCode::DEADLINE_EXCEEDED, "private-msg");
    assert_eq!(msg_status.message(), Some("private-msg"));
    assert_eq!(msg_status.to_string(), "DEADLINE_EXCEEDED");

    // UUID NIL, from_u128, as_bytes, parse_*_array, encode_hyphenated_into, issue_next, hex Debug.
    assert_eq!(UUID::NIL.as_u128(), 0);
    assert_eq!(UUID::from_u128(ID_A.as_u128()), ID_A);
    assert_eq!(UUID::from(*ID_A.as_bytes()), ID_A);
    assert_eq!(UUID::try_from(ID_A.as_bytes().as_slice()), Ok(ID_A));
    assert_eq!(
        format!("{ID_A:?}"),
        "UUID(01900000-0000-7abc-8000-000000000001)"
    );
    let mut uuid_buf = [b'?'; 36];
    assert_eq!(ID_A.encode_hyphenated_into(&mut uuid_buf), Ok(36));
    assert_eq!(&uuid_buf, b"01900000-0000-7abc-8000-000000000001");
    let mut short = [b'!'; 35];
    assert_eq!(
        ID_A.encode_hyphenated_into(&mut short),
        Err(HexError::OutputTooSmall)
    );
    assert_eq!(short, [b'!'; 35]);

    let mut issuer = UuidIssuer::empty();
    let t0 = EpochMs::from_millis(1_700_000_000_000);
    let e1 = Entropy62::from_u64_masked(1);
    let first = issuer.issue_next(t0, e1)?;
    let second = issuer.issue_next(t0, e1)?;
    assert!(second > first);
    assert_eq!(
        issuer.issue_next(EpochMs::from_millis(1_699_999_999_999), e1),
        Err(UuidError::ClockRollback)
    );

    // const UUri::{local, for_authority}, render_into, UUriRef predicates & matching.
    assert!(AuthorityName::wildcard().is_wildcard());
    assert!(!AuthorityName::empty().is_wildcard());
    assert_eq!(
        UUri::for_authority(AuthorityName::wildcard()),
        Err(UUriError::InvalidAuthority)
    );
    assert_eq!(
        UUri::for_authority(AuthorityName::empty()),
        Err(UUriError::InvalidAuthority)
    );
    let remote_sink = UUri::for_authority(AuthorityName::try_from("vehicle-1")?)?;
    assert_eq!(remote_sink.to_string(), "up://vehicle-1/FFFF/FFFF/FF/FFFF");
    assert_eq!(TOPIC_CONST.to_string(), "up:/10AB/1/1/8001");
    assert_eq!(ANY_CONST.to_string(), "up://*/FFFF/FFFF/FF/FFFF");
    let mut render_buf = [0u8; 32];
    let n = TOPIC_CONST.render_into(&mut render_buf)?;
    assert_eq!(render_buf.get(..n), Some(&b"up:/10AB/1/1/8001"[..]));
    let mut too_small = [b'x'; 8];
    assert_eq!(
        TOPIC_CONST.render_into(&mut too_small),
        Err(UUriError::TextTooLong)
    );
    assert_eq!(too_small, [b'x'; 8]);

    let topic_ref = TOPIC_CONST.to_uri_ref();
    let method_ref = METHOD_CONST.to_uri_ref();
    let any_ref = ANY_CONST.to_uri_ref();
    assert_eq!(TOPIC_CONST, topic_ref);
    assert_eq!(topic_ref, TOPIC_CONST);
    assert!(topic_ref.has_unnamed_authority());
    assert!(topic_ref.is_concrete() && !topic_ref.is_wildcard());
    assert!(topic_ref.is_event() && !topic_ref.is_rpc_method() && !topic_ref.is_rpc_response());
    assert!(any_ref.has_wildcard_authority() && any_ref.is_wildcard());
    assert!(method_ref.is_rpc_method());
    assert_eq!(any_ref.authority_str(), "*");
    assert_eq!(topic_ref.uentity_id(), TOPIC_CONST.uentity_id());
    assert!(any_ref.checked_match(&topic_ref)?);
    assert!(any_ref.matches(&method_ref));
    let mut ref_buf = [0u8; 32];
    let rn = topic_ref.render_into(&mut ref_buf)?;
    assert_eq!(ref_buf.get(..rn), Some(&b"up:/10AB/1/1/8001"[..]));

    // Extracted From/TryFrom/AsRef lattice and const fn to_status_code().
    assert_eq!(UUri::try_from("/10AB/1/1/8001")?, TOPIC_CONST);
    assert_eq!(UUri::try_from(&b"/10AB/1/1/8001"[..])?, TOPIC_CONST);
    let auth = AuthorityName::try_from("vehicle-1")?;
    let auth_str: &str = auth.as_ref();
    let auth_bytes: &[u8] = auth.as_ref();
    assert_eq!(auth_str, "vehicle-1");
    assert_eq!(auth_bytes, b"vehicle-1");
    let text: UriTextBuf = TOPIC_CONST.to_uri_text()?;
    let text_str: &str = text.as_ref();
    assert_eq!(text_str, "up:/10AB/1/1/8001");
    let eid = EntityId::from(0x0002_010Au32);
    assert_eq!(u32::from(eid), 0x0002_010A);
    assert_eq!(
        UUID::parse_uprotocol_array(b"01900000-0000-7abc-8000-000000000001"),
        Ok(ID_A)
    );
    assert_eq!(
        UUID::parse_hyphenated_array(b"01900000-0000-7abc-8000-000000000002"),
        Ok(ID_B)
    );
    let check = |got: UStatusCode, want: UStatusCode| assert_eq!(got, want);
    check(
        UUriError::ZeroInstanceId.to_status_code(),
        UStatusCode::INVALID_ARGUMENT,
    );
    check(HexError::OutputTooSmall.into(), UStatusCode::OUT_OF_RANGE);
    check(
        UuidError::ClockRollback.into(),
        UStatusCode::FAILED_PRECONDITION,
    );
    check(
        TraceParentError::BadLength.into(),
        UStatusCode::INVALID_ARGUMENT,
    );
    check(
        UAttributesError::TokenTooLong.into(),
        UStatusCode::RESOURCE_EXHAUSTED,
    );
    check(
        WriteFault::Slot(UStatusCode::OK).into(),
        UStatusCode::INTERNAL,
    );
    check(
        ReceiveFault::Poll(UStatusCode::OK).into(),
        UStatusCode::INTERNAL,
    );

    // UAttributesRef::{with_sink, is_expired_at, priority_class}, From<&UAttributes>, SendDecision::handed.
    let notif =
        UAttributesRef::publish(ID_A, TopicAddress::new(&TOPIC_CONST)?)?.with_sink(&REPLY_CONST);
    assert_eq!(notif.sink, Some(&REPLY_CONST));
    assert_eq!(notif.priority_class(), Ok(None));
    assert!(!notif.is_expired_at(EpochMs::from_millis(u64::MAX)));

    let reply = ReplyAddress::new(&REPLY_CONST)?;
    let method = MethodAddress::new(&METHOD_CONST)?;
    let req = UAttributesRef::request(ID_A, reply, method, 1_000)?;
    assert_eq!(req.priority_class(), Ok(Some(UPriority::CS4)));
    let created = ID_A.timestamp_ms();
    assert!(!req.is_expired_at(EpochMs::from_millis(created + 999)));
    assert!(req.is_expired_at(EpochMs::from_millis(created + 1_001)));

    let mut owned_req = EcuAttributes::EMPTY;
    owned_req.init_validated(&req, TraceRules::KnownPrefix, false)?;
    assert_eq!(owned_req.priority_class(), Ok(Some(UPriority::CS4)));
    assert!(!owned_req.is_expired_at(EpochMs::from_millis(created + 999)));
    assert!(owned_req.is_expired_at(EpochMs::from_millis(created + 1_001)));
    let borrowed_from_owned = UAttributesRef::from(&owned_req);
    assert_eq!(borrowed_from_owned, req);

    let msg = UMessage {
        attributes: Some(req),
        payload: None,
    };
    let decision = SendDecision::decide(&msg, SendOutcomes::accepted());
    assert_eq!(decision.handed(), Some(&msg));
    let outcomes = SendOutcomes {
        earlier: Some(SendRefusal {
            code: RefusalCode::UNAVAILABLE,
            cause: 1,
        }),
        ..SendOutcomes::accepted()
    };
    let refused = SendDecision::decide(&msg, outcomes);
    assert_eq!(refused.handed(), None);
    let _ = Loopback::<1, 8, 0, 0>::new(TransportOrigin(9));

    Ok(())
}
