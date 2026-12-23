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
