// SPDX-License-Identifier: Apache-2.0
//! Forged over-capacity values, which only crate code can build: every checked
//! use refuses them and no accessor reads past the storage.

use super::{AuthorityName, EntityId, UUri, UUriError, MAX_AUTHORITY_LEN};

fn forged_name(byte_len: u8) -> AuthorityName {
    AuthorityName {
        octets: [b'a'; MAX_AUTHORITY_LEN],
        byte_len,
    }
}

fn forged(byte_len: u8) -> UUri {
    UUri::from_packed_fields(forged_name(byte_len), EntityId::from_parts(1, 1), 1, 1)
}

#[test]
fn over_capacity_authority_fails_closed() {
    let bad = forged(200);
    let refused = Err(UUriError::AuthorityTooLong);
    assert!(!bad.is_valid() && !bad.authority().is_valid());
    assert_eq!(bad.validate(), refused);
    assert_eq!(bad.to_uri_text().map(|_| ()), refused);
    assert_eq!(UUri::any().checked_match(&bad).map(|_| ()), refused);
    assert_eq!(bad.checked_match(&UUri::any()).map(|_| ()), refused);
    let entity = EntityId::from_parts(1, 1);
    assert_eq!(
        UUri::new(forged_name(200), entity, 1, 1).map(|_| ()),
        refused
    );
    assert_eq!(
        UUri::try_from_fields(forged_name(200), 1, 1, 1, 1).map(|_| ()),
        refused
    );
    // The infallible views have no bytes to lend, and full capacity is lent whole.
    assert_eq!(bad.authority().as_bytes(), b"");
    assert_eq!(bad.authority().as_str(), "");
    assert_eq!(forged(128).authority_bytes().len(), 128);
    // Equality stays reflexive and length-sensitive for forged values.
    assert!(bad == bad.clone() && bad != forged(201) && forged_name(200) != forged_name(128));
    assert!(UUri::any().matches(&bad) && !forged(128).matches(&bad));
}
