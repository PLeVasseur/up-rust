// SPDX-License-Identifier: Apache-2.0
//! Public caller workflows for addresses and borrowed status errors.
//! Static trait and signature checks live in `api_contract.rs`.
//!
//! The authority limit of 128 bytes is part of the protocol, not a deployment
//! capacity, and an address has no optional payload. So caller 3 works at that
//! limit, and caller 4 tells the empty (local) authority from the wildcard.
use std::collections::{BTreeSet, HashMap};
use up_core::uri::MAX_AUTHORITY_LEN;
use up_core::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf, UUID};

/// 1. Normal use: build an address from native-width fields, borrow its
///    authority without a `Result`, and write it out.
#[test]
fn normal_use() -> Result<(), UUriError> {
    let vehicle: AuthorityName = "vehicle-1".parse()?;
    let topic = UUri::new(vehicle, EntityId::from_parts(0x10A, 2), 1, 0x8001)?;
    assert!(topic.is_event());
    assert_eq!(topic.authority().as_bytes(), b"vehicle-1");
    assert_eq!(topic.authority().as_str(), "vehicle-1");

    let text: UriTextBuf = topic.to_uri_text()?;
    assert_eq!(text.as_str(), "up://vehicle-1/10A/2/1/8001");
    assert_eq!(UUri::parse(text.as_bytes())?, topic);
    Ok(())
}

/// 2. Refusal: the error names the field to repair, and the retry works.
#[test]
fn refusal_then_retry() -> Result<(), UUriError> {
    let local = AuthorityName::empty();
    let refused = UUri::new(local.clone(), EntityId::from_parts(0x10A, 0), 1, 0);
    assert_eq!(refused, Err(UUriError::ZeroInstanceId));
    let method = UUri::new(local, EntityId::from_parts(0x10A, 1), 1, 7)?;
    assert!(method.is_rpc_method());

    // Decoded input can be held raw, and says what is wrong with it.
    let shouting = AuthorityName::from_utf8_bytes(b"VEHICLE")?;
    let raw = UUri::from_packed_fields(shouting, method.entity_id(), 1, 7);
    assert_eq!(raw.validate(), Err(UUriError::InvalidAuthority));
    assert_eq!(
        UUri::any().checked_match(&raw),
        Err(UUriError::InvalidAuthority)
    );
    Ok(())
}

/// 3. Limits: the longest host fits everywhere and one byte more is refused.
#[test]
fn protocol_limits() -> Result<(), UUriError> {
    let entity = EntityId::from_parts(0xFFFF, 0xFFFF);
    let longest = "a".repeat(MAX_AUTHORITY_LEN);
    let address = UUri::new(longest.parse()?, entity, 0xFF, 0xFFFF)?;
    assert_eq!(address.authority().as_str(), longest);
    assert_eq!(address.to_uri_text()?.len(), 151);

    let oversize = "a".repeat(MAX_AUTHORITY_LEN + 1);
    assert_eq!(
        oversize.parse::<AuthorityName>(),
        Err(UUriError::AuthorityTooLong)
    );
    assert_eq!(
        UUriRef::try_from_parts(oversize.as_bytes(), entity, 1, 1),
        Err(UUriError::AuthorityTooLong)
    );
    Ok(())
}

/// 4. Presence: an empty authority is the local device, not "any device".
#[test]
fn local_is_not_any() -> Result<(), UUriError> {
    let local: UUri = "/10A/1/1/8001".parse()?;
    let remote: UUri = "//vehicle-1/10A/1/1/8001".parse()?;
    let anywhere: UUri = "//*/10A/1/1/8001".parse()?;
    assert!(local.has_unnamed_authority() && !local.has_wildcard_authority());
    assert!(!anywhere.has_unnamed_authority() && anywhere.has_wildcard_authority());

    assert!(!local.checked_match(&remote)?);
    assert!(anywhere.checked_match(&remote)? && anywhere.checked_match(&local)?);
    Ok(())
}

/// 5. Downstream composition: `?` into a boxed error, addresses as map keys,
///    a view returned from a helper, and `up-core` types used together.
#[test]
fn downstream_composition() -> Result<(), Box<dyn core::error::Error>> {
    fn view_of<'a>(host: &'a str, method: u16) -> Result<UUriRef<'a>, UUriError> {
        let view = UUriRef::try_from_parts(host.as_bytes(), EntityId::from_parts(7, 1), 1, method)?;
        view.validate()?;
        Ok(view)
    }

    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012);
    let mut pending: HashMap<UUri, UUID> = HashMap::new();
    pending.insert(view_of("vehicle-1", 3)?.to_owned_uuri(), id);
    assert_eq!(
        pending.get(&"//vehicle-1/7/1/1/3".parse::<UUri>()?),
        Some(&id)
    );

    let mut hosts = BTreeSet::new();
    for address in pending.keys() {
        hosts.insert(address.authority().clone());
    }
    assert!(hosts.contains(&"vehicle-1".parse()?));

    let error = view_of("Vehicle", 3).map_or_else(|error| error.to_string(), |_| String::new());
    assert_eq!(error, "authority is not a valid host");
    Ok(())
}

#[test]
fn propagate_borrowed_status() {
    use core::error::Error;
    use up_core::{UCode, UStatus, UStatusCode};

    fn check<'a>(message: &'a str, details: &'a [&'a [u8]]) -> Result<(), Box<dyn Error + 'a>> {
        UStatus::with_details(
            UStatusCode::from_code(UCode::Internal),
            Some(message),
            details,
        )
        .into_result()?;
        Ok(())
    }

    let message = String::from("private diagnostics");
    let details = [message.as_bytes()];
    let result = check(&message, &details);
    assert!(result.is_err());
    if let Err(error) = result {
        assert_eq!(error.to_string(), "INTERNAL");
        assert!(error.source().is_none());
    }
}

mod attributes {
    use std::collections::{BTreeMap, HashMap};
    use up_core::attributes::DEFAULT_TOKEN_CAPACITY;
    use up_core::{
        hex, EncodingId, EndpointError, MethodAddress, RefusalCode, ReplyAddress, SendDecision,
        SendOutcomes, SendRefusal, TopicAddress, UAttributes, UAttributesError, UAttributesRef,
        UAttributesValidationError, UCode, UMessage, UMessageType, UPriority, UStatus, UStatusCode,
        UUri, UuidIssuer, UUID,
    };

    type Outcome = Result<(), Box<dyn core::error::Error>>;

    /// 1. Normal use: a client sends a request with a token, and the server
    ///    answers it without naming an address or an identifier twice.
    #[test]
    fn normal_use() -> Outcome {
        let mut issuer = UuidIssuer::empty();
        let caller: UUri = "/A/1/1/0".parse()?;
        let method: UUri = "//vehicle-1/B/1/1/7".parse()?;

        let id = issuer.issue(0, 1_700_000_000_000, 42).map_err(|_| "id")?;
        let (source, sink) = (ReplyAddress::new(&caller)?, MethodAddress::new(&method)?);
        let mut request = UAttributesRef::request(id, source, sink, 1_000)?;
        request.token = Some(b"credential");
        request.encoding = Some(EncodingId(1));
        let message = UMessage {
            attributes: Some(request),
            payload: Some(b"question"),
        };
        let decision = SendDecision::decide(&message, SendOutcomes::accepted());
        assert_eq!(decision, SendDecision::Handed(&message));

        let received: UAttributes = match &message.attributes {
            Some(header) => UAttributes::from_ref(header)?,
            None => return Err("no header".into()),
        };
        assert_eq!(received.token(), Some(&b"credential"[..]));
        let answer = issuer.issue(1, 1_700_000_000_001, 43).map_err(|_| "id")?;
        let mut response = UAttributesRef::response(answer, &received.as_attributes_ref())?;
        response.commstatus = Some(UStatusCode::from(UCode::Ok));
        assert_eq!(response.request_id, Some(id));
        assert_eq!(
            (response.source, response.sink),
            (Some(&method), Some(&caller))
        );
        assert!(response.token.is_none() && response.is_valid(false));
        Ok(())
    }

    /// 2. Refusal then retry: the error names the rule, the address at fault
    ///    and, through `source()`, why that address was refused.
    #[test]
    fn refusal_then_retry() -> Outcome {
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let method: UUri = "/B/1/1/7".parse()?;
        assert_eq!(TopicAddress::new(&method), Err(EndpointError::NotTopic));

        let topic: UUri = "/B/1/1/8001".parse()?;
        let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
        header.source = Some(&method);
        let refused = UAttributesValidationError::InvalidSource(EndpointError::NotTopic);
        assert_eq!(header.validate(false), Err(refused));
        let detail = core::error::Error::source(&refused).map(ToString::to_string);
        assert_eq!(detail.as_deref(), Some("resource is not a topic"));
        header.source = Some(&topic);
        assert_eq!(header.validate(false), Ok(()));

        // Text that does not fit leaves the borrowed header for a second try.
        header.traceparent = Some(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
        let small = UAttributes::<0, 54>::from_ref(&header).err();
        assert_eq!(small, Some(UAttributesError::TraceParentTooLong));
        assert!(UAttributes::<0, 55>::from_ref(&header)?.as_attributes_ref() == header);
        Ok(())
    }

    /// 3. Capacities: any `N`, zero included. An exact fit is kept whole and one
    ///    byte more is refused.
    #[test]
    fn deployment_capacities() -> Outcome {
        fn fits<const TOKEN: usize, const TRACE: usize>() -> Outcome {
            let (token, trace) = (vec![b't'; TOKEN + 1], vec![b'x'; TRACE + 1]);
            let header = |token_len: usize, trace_len: usize| UAttributesRef {
                token: token.get(..token_len),
                traceparent: trace.get(..trace_len),
                ..UAttributesRef::empty()
            };
            let owned = UAttributes::<TOKEN, TRACE>::from_ref(&header(TOKEN, TRACE))?;
            assert!(owned.as_attributes_ref() == header(TOKEN, TRACE));
            let fresh = UAttributes::<TOKEN, TRACE>::from_ref(&header(TOKEN, TRACE))?;
            assert!(fresh == owned);
            for (view, error) in [
                (header(TOKEN + 1, TRACE), UAttributesError::TokenTooLong),
                (
                    header(TOKEN, TRACE + 1),
                    UAttributesError::TraceParentTooLong,
                ),
            ] {
                let refused = UAttributes::<TOKEN, TRACE>::from_ref(&view).err();
                assert_eq!(refused, Some(error));
            }
            Ok(())
        }
        fits::<0, 0>()?;
        fits::<1, 55>()?;
        fits::<64, 128>()?;
        fits::<DEFAULT_TOKEN_CAPACITY, 300>()
    }

    /// 4. Presence: `None` and `Some(&[])` differ for payloads and tokens, and
    ///    an explicit zero differs from an absent permission level.
    #[test]
    fn absent_is_not_empty() -> Outcome {
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let topic: UUri = "/B/1/1/8001".parse()?;
        let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
        let absent = UMessage {
            attributes: Some(header.clone()),
            payload: None,
        };
        let empty = UMessage {
            payload: Some(&[]),
            ..absent.clone()
        };
        assert!(absent != empty && absent.can_send());
        let missing = UAttributesValidationError::MissingEncoding;
        assert_eq!(empty.validate(), Err(missing));

        header.token = Some(&[]);
        let owned = UAttributes::<4>::from_ref(&header)?;
        assert_eq!(owned.token(), Some(&[][..]));
        assert_eq!(
            owned.validate(false),
            Err(UAttributesValidationError::UnexpectedToken)
        );
        header.token = None;
        header.permission_level = Some(0);
        assert_eq!(
            header.validate(false),
            Err(UAttributesValidationError::UnexpectedPermissionLevel)
        );
        Ok(())
    }

    /// 5. Downstream composition: a borrowed header returned from a decoder
    ///    helper, `?` over every error type, map keys, and refusals from the
    ///    caller's own stages carried through to a [`UStatus`].
    #[test]
    fn downstream_composition() -> Outcome {
        fn decode<'a>(
            kind: i32,
            topic: &'a UUri,
            trace: &'a [u8],
        ) -> Result<UAttributesRef<'a>, UAttributesError> {
            Ok(UAttributesRef {
                kind: UMessageType::from_i32(kind)?,
                source: Some(topic),
                encoding: Some(EncodingId::from_u32(1)?),
                traceparent: Some(trace),
                ..UAttributesRef::default()
            })
        }
        let topic: UUri = "/B/1/1/8001".parse()?;
        assert_eq!(
            decode(9, &topic, b"").err(),
            Some(UAttributesError::UnknownMessageType)
        );
        let mut header = decode(1, &topic, b"")?;
        header.id = Some(
            "01900000-0000-7abc-8000-000000000001"
                .parse::<UUID>()
                .map_err(|_| "id")?,
        );

        let mut payload = [0; 4];
        let length = hex::decode_into(b"0a0b", &mut payload).map_err(|_| "hex")?;
        let message = UMessage {
            attributes: Some(header),
            payload: payload.get(..length),
        };
        let code = RefusalCode::from_code(UCode::Unavailable).ok_or("a refusal")?;
        let failure = SendOutcomes {
            failure: Some(SendRefusal { code, cause: 7 }),
            ..SendOutcomes::accepted()
        };
        let decision = SendDecision::decide(&message, failure);
        assert_eq!(
            UStatus::from_code(decision.code()).canonical_code(),
            Some(UCode::Unavailable)
        );

        let mut queues: BTreeMap<UPriority, u32> = BTreeMap::new();
        for raw in [6, 1, 6] {
            *queues
                .entry(UPriority::originate(UPriority::from_i32(raw)?))
                .or_default() += 1;
        }
        assert_eq!(queues.into_iter().next_back(), Some((UPriority::CS5, 2)));
        let mut seen: HashMap<(UMessageType, EncodingId), &str> = HashMap::new();
        seen.insert((UMessageType::Publish, EncodingId(1)), "up-pub.v1");
        assert_eq!(
            seen.get(&(UMessageType::Publish, EncodingId(1))).copied(),
            Some(UMessageType::Publish.as_cloud_event_str())
        );
        Ok(())
    }
}
