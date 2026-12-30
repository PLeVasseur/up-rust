// SPDX-License-Identifier: Apache-2.0
//! The 76 non-wire upstream UUri Gherkin rows (31 pattern matching, 13 valid
//! and 32 invalid serializations), authority capacity boundaries, IP
//! literals, predicates, equality and `matches` against `checked_match`,
//! exact refusal precedence of `validate`, `new`, rendering and
//! `checked_match`, and the
//! `Debug` / `Display` adaptors.

use up_core::uri::{
    AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf, MAX_AUTHORITY_LEN,
    MAX_URI_TEXT_LEN,
};

fn assert_err_code<T>(res: Result<T, UUriError>, expected: UUriError, label: &str) {
    let actual = match res {
        Ok(_) => 0,
        Err(err) => err.code(),
    };
    assert_eq!(actual, expected.code(), "{label}: unexpected error variant");
}

#[test]
fn gherkin_uuri_pattern_matching_31_rows() {
    let cases: &[(&str, &str, &str, bool)] = &[
        ("r022", "/AA/1/1/A1FB", "/AA/1/1/A1FB", true),
        ("r023", "/AA/1/1/A1FB", "//*/AA/1/1/A1FB", true),
        ("r024", "/AA/1/1/A1FB", "/FFFF/1/1/A1FB", true),
        ("r025", "/AA/1/1/A1FB", "//*/FFFF/1/1/A1FB", true),
        ("r026", "/AA/1/1/A1FB", "/FFFF/FFFF/1/A1FB", true),
        ("r027", "/AA/1/1/A1FB", "//*/FFFF/FFFF/1/A1FB", true),
        ("r028", "/AA/1/1/A1FB", "/AA/1/FF/A1FB", true),
        ("r029", "/AA/1/1/A1FB", "//*/AA/1/FF/A1FB", true),
        ("r030", "/AA/1/1/A1FB", "/AA/1/1/FFFF", true),
        ("r031", "/AA/1/1/A1FB", "//*/AA/1/1/FFFF", true),
        ("r032", "/AA/1/1/A1FB", "/FFFF/FFFF/FF/FFFF", true),
        ("r033", "/AA/1/1/A1FB", "//*/FFFF/FFFF/FF/FFFF", true),
        ("r034", "/1/1/1/A1FB", "/1/1/1/A1FB", true),
        ("r035", "/1/1/1/A1FB", "//*/1/1/1/A1FB", true),
        ("r036", "/1/1/1/A1FB", "/FFFF/FFFF/1/A1FB", true),
        ("r037", "/1/1/1/A1FB", "//*/FFFF/FFFF/1/A1FB", true),
        ("r038", "/1/1/1/A1FB", "/FFFF/FFFF/FF/FFFF", true),
        ("r039", "/1/1/1/A1FB", "//*/FFFF/FFFF/FF/FFFF", true),
        (
            "r040",
            "//vcu.my_vin/AA/1/1/A1FB",
            "//vcu.my_vin/AA/1/1/A1FB",
            true,
        ),
        ("r041", "//vcu.my_vin/AA/1/1/A1FB", "//*/AA/1/1/A1FB", true),
        ("r042", "/AA/1/1/A1FB", "//mcu1/AA/1/1/A1FB", false),
        (
            "r043",
            "//vcu.my_vin/AA/1/1/A1FB",
            "//mcu1/AA/1/1/A1FB",
            false,
        ),
        (
            "r044",
            "//vcu/B1A5/1/1/A1FB",
            "//vc/FFFF/FFFF/FF/FFFF",
            false,
        ),
        ("r045", "/B1A5/1/1/A1FB", "//*/25B1/1/FF/FFFF", false),
        ("r046", "/B1A5/1/1/A1FB", "//*/FFFF/FFFF/2/FFFF", false),
        ("r047", "/B1A5/1/1/A1FB", "//*/FFFF/FFFF/FF/ABCD", false),
        ("r048", "/B1A5/1/1/A1FB", "/25B1/1/1/A1FB", false),
        ("r049", "/B1A5/1/1/A1FB", "/B1A5/2/1/A1FB", false),
        ("r050", "/B1A5/1/1/A1FB", "/B1A5/40/1/A1FB", false),
        ("r051", "/B1A5/1/1/A1FB", "/B1A5/1/4/A1FB", false),
        ("r052", "/B1A5/1/1/A1FB", "/B1A5/1/1/90FB", false),
    ];
    assert_eq!(cases.len(), 31);
    for &(id, uri_s, pat_s, expected) in cases {
        let uri_res = UUri::parse(uri_s.as_bytes());
        assert!(uri_res.is_ok(), "row {id}: failed to parse uri {uri_s}");
        let pat_res = UUri::parse(pat_s.as_bytes());
        assert!(pat_res.is_ok(), "row {id}: failed to parse pattern {pat_s}");
        if let (Ok(uri), Ok(pat)) = (uri_res, pat_res) {
            assert_eq!(
                pat.checked_match(&uri).ok(),
                Some(expected),
                "row {id}: checked_match mismatch"
            );
            assert_eq!(pat.matches(&uri), expected, "row {id}: matches mismatch");
        }
    }
}

#[test]

fn gherkin_uuri_uri_serialization_valid_13_rows() {
    let cases: &[(&str, &str, u16, u16, u8, u16, &str)] = &[
        ("r064", "", 0x0001, 0x0001, 0x01, 0xA1FB, "up:/1/1/1/A1FB"),
        (
            "r065",
            "192.168.5.10",
            0x0001,
            0x0001,
            0x01,
            0xA1FB,
            "up://192.168.5.10/1/1/1/A1FB",
        ),
        (
            "r066",
            "[2001::7]",
            0x0001,
            0x0001,
            0x01,
            0xA1FB,
            "up://[2001::7]/1/1/1/A1FB",
        ),
        (
            "r067",
            "my_vin",
            0x0001,
            0x1000,
            0x02,
            0x001A,
            "up://my_vin/1/1000/2/1A",
        ),
        (
            "r068",
            "*",
            0x0101,
            0x0001,
            0xA0,
            0xA1FB,
            "up://*/101/1/A0/A1FB",
        ),
        (
            "r069",
            "mcu1",
            0xFFFF,
            0x0001,
            0x01,
            0xA1FB,
            "up://mcu1/FFFF/1/1/A1FB",
        ),
        (
            "r070",
            "vcu.my_vin",
            0x0101,
            0x01A4,
            0x01,
            0x8000,
            "up://vcu.my_vin/101/1A4/1/8000",
        ),
        (
            "r071",
            "vcu.my_vin",
            0x0101,
            0xFFFF,
            0x01,
            0xA1FB,
            "up://vcu.my_vin/101/FFFF/1/A1FB",
        ),
        (
            "r072",
            "vcu.my_vin",
            0xFFFF,
            0xFFFF,
            0x01,
            0xA1FB,
            "up://vcu.my_vin/FFFF/FFFF/1/A1FB",
        ),
        (
            "r073",
            "vcu.my_vin",
            0x0101,
            0x0001,
            0x00,
            0xA1FB,
            "up://vcu.my_vin/101/1/0/A1FB",
        ),
        (
            "r074",
            "vcu.my_vin",
            0x0101,
            0x0001,
            0xFF,
            0xA1FB,
            "up://vcu.my_vin/101/1/FF/A1FB",
        ),
        (
            "r075",
            "vcu.my_vin",
            0x0101,
            0x0001,
            0x01,
            0x0000,
            "up://vcu.my_vin/101/1/1/0",
        ),
        (
            "r076",
            "vcu.my_vin",
            0x0101,
            0x0001,
            0x01,
            0xFFFF,
            "up://vcu.my_vin/101/1/1/FFFF",
        ),
    ];
    assert_eq!(cases.len(), 13);
    for &(id, auth_s, t, i, v, res, expected_uri) in cases {
        let auth_res = AuthorityName::from_valid_bytes(auth_s.as_bytes());
        assert!(auth_res.is_ok(), "row {id}: bad auth");
        if let Ok(auth) = auth_res {
            let u_res = UUri::try_from_fields(auth, t as u64, i as u64, v as u64, res as u64);
            assert!(u_res.is_ok(), "row {id}: try_from_fields failed");
            if let Ok(u) = u_res {
                let ren_res = u.to_uri_text();
                assert!(ren_res.is_ok(), "row {id}: render failed");
                if let Ok(rendered) = ren_res {
                    assert_eq!(rendered.as_str(), expected_uri, "row {id}: render mismatch");
                }
                let par_res = UUri::parse(expected_uri.as_bytes());
                assert!(par_res.is_ok(), "row {id}: parse failed");
                if let Ok(parsed) = par_res {
                    assert!(parsed == u, "row {id}: parsed mismatch");
                }
            }
        }
    }
}

#[test]
fn gherkin_uuri_uri_serialization_invalid_32_rows() {
    let cases: &[(&str, &str, &str)] = &[
        ("r077", "", "not a URI"),
        ("r078", "  ", "not a URI"),
        ("r079", "$$", "not a URI"),
        ("r080", "up:", "not a URI"),
        ("r081", "up:/", "not a URI"),
        ("r082", "/", "not a URI"),
        ("r083", "//", "not a URI"),
        ("r084", "//vcu.my_vin", "just an authority"),
        ("r085", "//vcu.my_vin//2A/1/A1FB", "missing entity ID"),
        (
            "r086",
            "//vcu.my-vin/ABCD//1/A1FB",
            "missing entity instance ID",
        ),
        ("r087", "//vcu.my_vin/101/2A//A1FB", "missing version"),
        ("r088", "up://vcu.my_vin/101/2A/1/", "missing resource ID"),
        (
            "r089",
            "//vcu.my-vin/10ABCD/1/A1FB",
            "legacy three-segment format with packed instance ID",
        ),
        (
            "r090",
            "//vcu.my_vin/101/1/1/A/unexpected",
            "too many path segments",
        ),
        ("r091", "xy://vcu.my_vin/101/1/1/A", "unsupported schema"),
        ("r092", "//vcu.my_vin/101/1/1/A?foo=bar", "URI with query"),
        ("r093", "//vcu.my_vin/101/1/1/A#foo", "URI with fragment"),
        (
            "r094",
            "//VCU.my-vin/101/1/1/A",
            "server-based authority with upper-case letters",
        ),
        (
            "r095",
            "//vcu.my-vin:1516/101/1/1/A",
            "server-based authority with port",
        ),
        (
            "r096",
            "//user:pwd@vcu.my-vin/101/1/1/A",
            "server-based authority with user info",
        ),
        (
            "r097",
            "//[2001:db87aa::8]/101/1/1/A",
            "invalid IP literal authority",
        ),
        (
            "r098",
            "//MY_VIN/101/1/1/A",
            "registry-based authority with uppercase characters",
        ),
        (
            "r099",
            "//reg_based:1516/101/1/1/A",
            "registry-based authority name with invalid characters",
        ),
        (
            "r100",
            "up://vcu.my-vin/1G1/1/1/A1FB",
            "non-hex entity type ID",
        ),
        (
            "r101",
            "/12345/2A/1/A1FB",
            "entity type ID exceeds max length",
        ),
        (
            "r102",
            "up://vcu.my-vin/101/G/1/A1FB",
            "non-hex entity instance ID",
        ),
        ("r103", "/101/0/1/A1FB", "entity instance ID has zero value"),
        (
            "r104",
            "/101/12345/1/A1FB",
            "entity instance ID exceeds max length",
        ),
        ("r105", "up:/101/1/G/A1FB", "non-hex version"),
        (
            "r106",
            "//vcu.my-vin/101/1/123/A1FB",
            "version exceeds max length",
        ),
        ("r107", "/101/1/1/G1FB", "non-hex resource ID"),
        (
            "r108",
            "up://vcu.my-vin/101/1/1/12345",
            "resource ID exceeds max length",
        ),
    ];
    assert_eq!(cases.len(), 32);
    for &(id, uri_s, reason) in cases {
        assert!(
            UUri::parse(uri_s.as_bytes()).is_err(),
            "row {id} ({reason}): expected Err for {uri_s:?}"
        );
    }
}

#[test]
fn authority_boundary_and_negative_capacity_rejection() {
    let mut a128 = [b'a'; MAX_AUTHORITY_LEN];
    if let Some(s) = a128.get_mut(1) {
        *s = b'_';
    }
    if let Some(s) = a128.get_mut(63) {
        *s = b'-';
    }
    if let Some(s) = a128.get_mut(127) {
        *s = b'~';
    }
    let auth128_res = AuthorityName::from_valid_bytes(&a128);
    assert!(auth128_res.is_ok(), "128-byte authority must succeed");
    if let Ok(auth128) = auth128_res {
        assert_eq!(auth128.len(), 128);
        assert_eq!(auth128.as_bytes(), a128);
    }

    let mut uri_128 = [0u8; 143];
    if let Some(s) = uri_128.get_mut(0..5) {
        s.copy_from_slice(b"up://");
    }
    if let Some(s) = uri_128.get_mut(5..133) {
        s.copy_from_slice(&a128);
    }
    if let Some(s) = uri_128.get_mut(133..143) {
        s.copy_from_slice(b"/1/1/1/1A0");
    }
    let u128_res = UUri::parse(&uri_128);
    assert!(u128_res.is_ok(), "128-byte URI must parse");
    if let Ok(u128) = u128_res {
        assert_eq!(u128.authority().len(), 128);
        let ren_res = u128.to_uri_text();
        assert!(ren_res.is_ok(), "128-byte URI must render");
        if let Ok(rendered) = ren_res {
            assert_eq!(rendered.as_bytes(), uri_128);
        }
    }

    // Over-capacity 129-byte authority explicitly rejected (never clamped)
    let a129 = [b'a'; 129];
    assert_err_code(
        AuthorityName::from_utf8_bytes(&a129),
        UUriError::AuthorityTooLong,
        "129-byte from_utf8_bytes",
    );
    assert_err_code(
        AuthorityName::from_valid_bytes(&a129),
        UUriError::AuthorityTooLong,
        "129-byte from_valid_bytes",
    );
    assert_err_code(
        UUriRef::try_from_parts(&a129, EntityId::from_parts(1, 1), 1, 1),
        UUriError::AuthorityTooLong,
        "129-byte UUriRef",
    );

    let mut uri_129 = [0u8; 144];
    if let Some(s) = uri_129.get_mut(0..5) {
        s.copy_from_slice(b"up://");
    }
    if let Some(s) = uri_129.get_mut(5..134) {
        s.copy_from_slice(&a129);
    }
    if let Some(s) = uri_129.get_mut(134..144) {
        s.copy_from_slice(b"/1/1/1/1A0");
    }
    assert_err_code(
        UUri::parse(&uri_129),
        UUriError::AuthorityTooLong,
        "129-byte URI parse",
    );

    // Over-capacity 161-byte UriTextBuf explicitly rejected (never clamped)
    let txt160 = [b'a'; MAX_URI_TEXT_LEN];
    assert!(UriTextBuf::from_bytes(&txt160).is_ok());
    let txt161 = [b'a'; 161];
    assert_err_code(
        UriTextBuf::from_bytes(&txt161),
        UUriError::TextTooLong,
        "161-byte UriTextBuf",
    );

    // Invalid UTF-8 rejected explicitly on AuthorityName, UUriRef, UriTextBuf
    let bad_utf8 = [0xC0u8, 0xAF];
    assert_err_code(
        AuthorityName::from_utf8_bytes(&bad_utf8),
        UUriError::InvalidUtf8,
        "invalid UTF-8 authority",
    );
    assert_err_code(
        UriTextBuf::from_bytes(&bad_utf8),
        UUriError::InvalidUtf8,
        "invalid UTF-8 UriTextBuf",
    );
    assert_err_code(
        UUriRef::try_from_parts(&bad_utf8, EntityId::from_parts(1, 1), 1, 1),
        UUriError::InvalidUtf8,
        "invalid UTF-8 UUriRef",
    );
    let surrogate = [0xEDu8, 0xA0, 0x80];
    assert_err_code(
        AuthorityName::from_utf8_bytes(&surrogate),
        UUriError::InvalidUtf8,
        "UTF-8 surrogate",
    );
    let before_surrogate = [0xEDu8, 0x9F, 0xBF];
    assert!(AuthorityName::from_utf8_bytes(&before_surrogate).is_ok());

    // Underscore hostname & borrowed UUriRef roundtrip
    let u_under_res = UUri::parse(b"UP://a_b/0001/0001/01/000a");
    assert!(u_under_res.is_ok(), "underscore URI must parse");
    if let Ok(u_under) = u_under_res {
        let uref = u_under.to_uri_ref();
        assert_eq!(uref.authority_bytes(), b"a_b");
        assert!(uref.is_valid());
        assert_eq!(uref.to_owned_uuri(), u_under);
        assert_eq!(UUri::from(UUriRef::from(&u_under)), u_under);
        let ren_res = u_under.to_uri_text();
        assert!(ren_res.is_ok());
        if let Ok(rendered) = ren_res {
            assert_eq!(rendered.as_str(), "up://a_b/1/1/1/A");
        }
    }
}

#[test]
fn ip_literals_ipv4_ipv6_ipvfuture() {
    let valid = |host: String| AuthorityName::from_valid_bytes(host.as_bytes()).is_ok();
    for (ipv4, expected) in [
        ("0.0.0.0", true),
        ("255.255.255.255", true),
        ("192.168.5.10", true),
        ("01.2.3.4", false),
        ("256.0.0.1", false),
        ("1.2.3", false),
        ("1.2.3.4.5", false),
        ("1.2.3.", false),
    ] {
        // Outside a literal, digits and dots are always a registered name.
        assert!(valid(ipv4.to_string()), "{ipv4}");
        assert_eq!(valid(format!("[::{ipv4}]")), expected, "{ipv4}");
    }
    for (ipv6, expected) in [
        ("::", true),
        ("::1", true),
        ("2001::7", true),
        ("2001:db8::192.0.2.1", true),
        ("1:2:3:4:5:6:192.0.2.1", true),
        ("1:2:3:4:5:6:7:8", true),
        ("1:2:3:4:5:6:7::8", false),
        ("1:2:3:4:5:6:7:8:9", false),
        (":::", false),
        ("1::2::3", false),
        ("192.0.2.1::1", false),
        ("2001:db87aa::8", false),
    ] {
        assert_eq!(valid(format!("[{ipv6}]")), expected, "{ipv6}");
        assert!(!valid(ipv6.to_string()), "{ipv6} without brackets");
    }
    for (future, expected) in [
        ("v1.a", true),
        ("V1A.host:80!$&'()*+,;=", true),
        ("v.a", false),
        ("v1.", false),
        ("x1.a", false),
        ("v1.a/b", false),
    ] {
        assert_eq!(valid(format!("[{future}]")), expected, "{future}");
    }

    assert!(UUri::parse(b"up://[v1.a_B:1]/1/1/1/1").is_ok());
    assert!(UUri::parse(b"up://[::ffff:192.168.0.1]/1/1/1/1").is_ok());
    assert!(UUri::parse(b"up://[1:2:3:4:5:6:7::8]/1/1/1/1").is_err());
}

#[test]
fn predicates_roles_wildcards_and_regression_m05_m08_m09() {
    let any = UUri::any();
    assert!(any.is_valid());
    assert!(any.has_wildcard_authority());
    assert!(any.has_wildcard_entity_type());
    assert!(any.has_wildcard_entity_instance());
    assert!(any.has_wildcard_version());
    assert!(any.has_wildcard_resource_id());
    assert!(any.is_wildcard());
    assert!(!any.is_concrete());
    assert!(!any.is_rpc_method());
    assert!(!any.is_rpc_response());
    assert!(!any.is_event());
    assert!(!any.is_notification_destination());

    let reply_res = UUri::parse(b"/1/1/1/0");
    assert!(reply_res.is_ok());
    if let Ok(reply) = reply_res {
        assert!(reply.is_concrete());
        assert!(reply.is_rpc_response());
        assert!(reply.is_notification_destination());
        assert!(!reply.is_rpc_method());
        assert!(!reply.is_event());

        // Regression M05: instance_id == 0 must fail is_valid()
        let zero_inst =
            UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(1, 0), 1, 0);
        assert!(!zero_inst.is_valid());

        // Regression M08: checked_match with invalid candidate must return Err(ZeroInstanceId)
        assert_err_code(
            reply.checked_match(&zero_inst),
            UUriError::ZeroInstanceId,
            "checked_match invalid candidate",
        );
    }

    let method_res = UUri::parse(b"/1/1/1/7FFF");
    assert!(method_res.is_ok());
    if let Ok(method) = method_res {
        assert!(method.is_rpc_method());
        assert!(!method.is_event());
        assert!(!method.is_rpc_response());
    }

    let topic_res = UUri::parse(b"/1/1/1/8000");
    assert!(topic_res.is_ok());
    if let Ok(topic) = topic_res {
        assert!(topic.is_event());
        assert!(!topic.is_rpc_method());
        assert!(!topic.is_rpc_response());
    }

    let topic_max_res = UUri::parse(b"/1/1/1/FFFE");
    assert!(topic_max_res.is_ok());
    if let Ok(topic_max) = topic_max_res {
        assert!(topic_max.is_event());
    }

    // Regression M09: local 3-digit major version must be rejected
    assert_err_code(
        UUri::parse(b"/1/1/001/0"),
        UUriError::InvalidSyntax,
        "local 3-digit major 001",
    );
    assert_err_code(
        UUri::parse(b"/1/1/100/1"),
        UUriError::InvalidSyntax,
        "local 3-digit major 100",
    );
}

/// The parsed address, after asserting that `text` parses.
fn uri(text: &[u8]) -> UUri {
    let parsed = UUri::parse(text);
    assert!(parsed.is_ok(), "{text:?} must parse");
    parsed.unwrap_or(UUri::any())
}

#[test]
fn equality_unnamed_authority_and_matches_against_checked_match() {
    let a = uri(b"//vcu.my_vin/AA/1/1/A1FB");
    let b = uri(b"UP://vcu.my_vin/00aa/0001/01/a1fb");
    let c = uri(b"//vcu.my_vin2/AA/1/1/A1FB");
    assert!(a == b);
    assert!(a != c);
    assert!(a != uri(b"//vcu.my_vin/AA/1/1/A1FC"));
    assert!(a.authority() == b.authority());
    assert!(a.authority() != c.authority());
    assert!(a.entity_id() == EntityId::from_parts(0xAA, 1));
    assert!(!a.has_unnamed_authority());
    assert!(uri(b"/AA/1/1/A1FB").has_unnamed_authority());
    assert!(!UUri::any().has_unnamed_authority());
    assert!(UUriError::InvalidSyntax == UUriError::InvalidSyntax);
    assert!(UUriError::InvalidSyntax != UUriError::TextTooLong);

    let zero = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(1, 0), 1, 1);
    let patterns = [UUri::any(), a, c, zero.clone(), uri(b"/FFFF/1/FF/A1FB")];
    for pattern in &patterns {
        for candidate in &patterns {
            let checked = pattern.checked_match(candidate);
            if pattern.is_valid() && candidate.is_valid() {
                assert!(checked == Ok(pattern.matches(candidate)));
            } else {
                assert!(checked == Err(UUriError::ZeroInstanceId));
            }
        }
    }
    // Matching ignores validity: the zero-instance address still matches itself.
    assert!(zero.matches(&zero));
    assert!(UUri::any().matches(&zero));
}

#[test]
fn refusal_precedence_of_rendering_and_checked_match() {
    // UTF-8 within capacity is stored without the host check.
    let upper = AuthorityName::from_utf8_bytes(b"Vehicle").unwrap_or(AuthorityName::wildcard());
    assert!(upper.len() == 7 && !upper.is_valid());
    let bad_authority = UUri::from_packed_fields(upper.clone(), EntityId::from_parts(1, 1), 1, 1);
    let zero_instance =
        UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(1, 0), 1, 1);
    let both = UUri::from_packed_fields(upper, EntityId::from_parts(1, 0), 1, 1);
    let good = UUri::any();

    // The authority is checked before the instance, by every entry point.
    let refusals = [
        (&good, None),
        (&bad_authority, Some(UUriError::InvalidAuthority)),
        (&zero_instance, Some(UUriError::ZeroInstanceId)),
        (&both, Some(UUriError::InvalidAuthority)),
    ];
    for (address, refusal) in refusals {
        assert_eq!(address.validate().err(), refusal);
        assert_eq!(address.is_valid(), refusal.is_none());
        let view = address.to_uri_ref();
        assert_eq!(view.validate().err(), refusal);
        assert_eq!(view.is_valid(), refusal.is_none());
        let rebuilt = UUri::new(
            address.authority().clone(),
            address.entity_id(),
            address.uentity_major_version(),
            address.resource_id(),
        );
        assert_eq!(rebuilt.err(), refusal);
    }

    // Rendering refuses in the same order.
    assert_eq!(
        bad_authority.to_uri_text().err(),
        Some(UUriError::InvalidAuthority)
    );
    assert_eq!(
        zero_instance.to_uri_text().err(),
        Some(UUriError::ZeroInstanceId)
    );
    assert_eq!(both.to_uri_text().err(), Some(UUriError::InvalidAuthority));

    // checked_match: the pattern before the candidate, the authority before the instance.
    assert_eq!(
        good.checked_match(&bad_authority),
        Err(UUriError::InvalidAuthority)
    );
    assert_eq!(
        bad_authority.checked_match(&good),
        Err(UUriError::InvalidAuthority)
    );
    assert_eq!(
        bad_authority.checked_match(&zero_instance),
        Err(UUriError::InvalidAuthority)
    );
    assert_eq!(
        zero_instance.checked_match(&bad_authority),
        Err(UUriError::ZeroInstanceId)
    );
    assert_eq!(good.checked_match(&both), Err(UUriError::InvalidAuthority));
    assert_eq!(good.checked_match(&good), Ok(true));
    // Raw matching still decides the refused pairs.
    assert!(good.matches(&bad_authority) && good.matches(&both));
}

#[test]
fn debug_and_display() {
    let a = uri(b"//vehicle-1/10A/2/1/8001");
    assert_eq!(a, uri(b"up://vehicle-1/010a/0002/01/8001"));
    assert_eq!(format!("{a}"), "up://vehicle-1/10A/2/1/8001");
    for text in [
        b"/AA/1/1/A1FB".as_slice(),
        b"//*/FFFF/FFFF/FF/FFFF",
        b"//192.168.1.1/1/1/1/0",
        b"//[2001:db8::7]/AA/1/1/1",
        b"up://vcu.my_vin/0/1/0/7FFF",
    ] {
        let parsed = uri(text);
        assert_eq!(
            UUri::parse(parsed.to_string().as_bytes()),
            Ok(parsed),
            "{text:?}"
        );
    }
    assert_eq!(
        format!("{a:?}"),
        "UUri { authority_field: AuthorityName(\"vehicle-1\"), entity_field: EntityId \
         { packed: 131338 }, major_field: 1, resource_field: 32769 }"
    );
    assert_eq!(
        format!("{:?}", a.to_uri_ref()),
        "UUriRef { authority: \"vehicle-1\", entity_id: EntityId { packed: 131338 }, \
         major_version: 1, resource_id: 32769 }"
    );
    assert_eq!(
        format!("{:?}", a.to_uri_text()),
        "Ok(UriTextBuf(\"up://vehicle-1/10A/2/1/8001\"))"
    );
    assert_eq!(format!("{:?}", UUriError::ZeroInstanceId), "ZeroInstanceId");

    // Ill-formed addresses keep the `UUri.parts` layout.
    let local = AuthorityName::empty();
    let zero = UUri::from_packed_fields(local, EntityId::from_parts(0x10A, 0), 1, 0x8001);
    assert_eq!(zero.to_string(), "up:/10A/0/1/8001");
    let upper =
        AuthorityName::from_utf8_bytes("V\u{e9}h".as_bytes()).unwrap_or(AuthorityName::empty());
    let raw = UUri::from_packed_fields(upper, EntityId::from_parts(1, 2), 3, 4);
    assert_eq!(raw.to_string(), "up://V\u{e9}h/1/2/3/4");
    assert_eq!(raw.to_uri_ref().to_string(), raw.to_string());
    let name = AuthorityName::from_utf8_bytes(&[b'a'; 128]).unwrap_or(AuthorityName::empty());
    let longest =
        UUri::from_packed_fields(name, EntityId::from_parts(0xffff, 0xffff), 0xff, 0xffff);
    assert_eq!(longest.to_string().len(), 151);
    assert_eq!(longest.to_uri_ref().to_string(), longest.to_string());
}

#[test]
fn entity_wildcards_are_independent() {
    let any_instance = EntityId::from_parts(1, 0xFFFF);
    assert!(any_instance.has_wildcard_instance());
    assert!(!any_instance.has_wildcard_type());
    let any_type = EntityId::from_parts(0xFFFF, 1);
    assert!(any_type.has_wildcard_type());
    assert!(!any_type.has_wildcard_instance());
}

#[test]
fn borrowed_and_owned_display_agree_at_the_authority_limit() -> Result<(), UUriError> {
    let longest = [b'a'; 128];
    for host in [b"abc".as_slice(), b"VCU", &longest] {
        let view = UUriRef::try_from_parts(host, EntityId::from_parts(1, 2), 3, 4)?;
        let owned = view.to_owned_uuri();
        assert_eq!(view.to_string(), owned.to_string());
    }
    Ok(())
}
