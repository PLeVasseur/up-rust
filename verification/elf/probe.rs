// SPDX-License-Identifier: Apache-2.0
//! check-target-elf probe for up-core C4 (status, hex), C5 (uuid, issuer) and C6 (uri).
//! Both public text accessors are reached from opaque linked-image inputs. The stack audit
//! must account for the linked `core::str::from_utf8` leaf.

use core::hint::black_box;
use core::str::FromStr;
use up_core::hex;
use up_core::{RefusalCode, UCode, UStatus, UStatusCode};
use up_core::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
use up_core::{UuidError, UuidIssuer, UuidV7State, UUID};

#[no_mangle]
pub fn audit_code(raw: i32) -> i32 {
    let mut acc = 0i32;
    if let Some(c) = UCode::from_i32(black_box(raw)) {
        acc ^= c.to_i32() ^ i32::from(c.is_ok()) ^ c.as_str().len() as i32;
        acc ^= i32::from(c == black_box(c).clone());
        if let Some(r) = RefusalCode::from_code(c) {
            acc ^= r.code().to_i32() ^ i32::from(r == black_box(r).clone());
        }
        let s = UStatusCode::from(c);
        acc ^= i32::from(s == UStatusCode::from_code(c));
    }
    let s = UStatusCode::from_raw(black_box(raw));
    acc ^ s.raw_code() ^ i32::from(s.is_ok()) ^ s.canonical_code().map_or(-1, UCode::to_i32)
        ^ i32::from(s == black_box(s).clone())
}

#[no_mangle]
pub fn audit_status(raw: i32, text: &str, details: &[&[u8]], other: &[&[u8]]) -> i32 {
    let a = UStatus::with_details(UStatusCode::from_raw(black_box(raw)), Some(text), details);
    let b = UStatus::with_details(UStatusCode::from_raw(black_box(raw)), Some(text), other);
    let c = UStatus::from_raw(black_box(raw), black_box(None));
    let d = UStatus::with_message(UCode::Internal, black_box(text));
    let e = black_box(UStatus::success());
    let f = UStatus::from_code(UCode::from_i32(black_box(raw)).unwrap_or(UCode::Unknown));
    let mut acc = i32::from(a == b) ^ i32::from(c == d) ^ i32::from(e == f.clone());
    acc ^= a.raw_code() ^ a.code().raw_code() ^ i32::from(a.is_ok());
    acc ^= a.canonical_code().map_or(-1, UCode::to_i32);
    acc ^= a.message().map_or(0, str::len) as i32 ^ a.details().len() as i32;
    acc ^ i32::from(d.into_result().is_ok())
}

#[no_mangle]
pub fn audit_hex_scalar(n: u8, pair: &[u8; 2]) -> u32 {
    let n = black_box(n);
    let lo = hex::encode_byte_lower(n);
    let up = hex::encode_byte_upper(n);
    let mut acc = u32::from(lo[0]) ^ u32::from(up[1]);
    acc ^= hex::encode_nibble_lower(n).map_or(1000, u32::from);
    acc ^= hex::encode_nibble_upper(n).map_or(2000, u32::from);
    acc ^= hex::decode_nibble(n).map_or(3000, u32::from);
    let err = hex::decode_byte(*pair);
    acc ^= err.map_or(4000, u32::from);
    acc ^ u32::from(err == black_box(err).clone())
}

#[no_mangle]
pub fn audit_hex_field(text: &[u8], value: u16) -> u32 {
    let (digits, len) = hex::encode_u16_short_upper(black_box(value));
    let a = hex::decode_u16(black_box(text)).map_or(70_000, u32::from);
    let b = hex::decode_u32(black_box(text)).unwrap_or(7);
    a ^ b ^ u32::from(digits[0]) ^ len as u32
}

#[no_mangle]
pub fn audit_hex_slices(bytes: &[u8], text: &[u8], out: &mut [u8]) -> usize {
    let a = hex::encode_lower_into(black_box(bytes), out).unwrap_or(1);
    let b = hex::decode_into(black_box(text), out).unwrap_or(3);
    a ^ b
}

#[no_mangle]
pub fn audit_uuid(text: &[u8], words: &[u64; 2], ttl: Option<u32>, now: u64) -> u64 {
    let a = UUID::from_words(black_box(words[0]), black_box(words[1]));
    let b = UUID::from_be_bytes(black_box(a.to_be_bytes()));
    let c = black_box(a).clone();
    let mut acc = a.msb() ^ a.lsb() ^ a.timestamp_ms();
    acc ^= u64::from(a.version()) ^ u64::from(a.variant()) ^ u64::from(a.is_uprotocol());
    acc ^= u64::from(a.is_expired(black_box(ttl), black_box(now)));
    let key = a.as_u128();
    acc ^= (key >> 64) as u64 ^ key as u64;
    let h = a.to_hyphenated();
    acc ^= u64::from(h[0]) ^ u64::from(h[35]);
    acc ^= u64::from(a == b) ^ u64::from(a < c) ^ (a.cmp(&b) as i8 as u8) as u64;
    acc ^= u64::from(a.partial_cmp(&c).is_some());
    match UUID::parse_hyphenated(black_box(text)) {
        Ok(u) => acc ^= u.lsb(),
        Err(e) => acc ^= u64::from(e == black_box(e).clone()) ^ (e as u8) as u64,
    }
    match UUID::parse_uprotocol(black_box(text)) {
        Ok(u) => acc ^= u.msb(),
        Err(e) => acc ^= u64::from(e != UuidError::WrongVariant),
    }
    acc
}

#[no_mangle]
pub fn audit_uuid_str(text: &str) -> u64 {
    UUID::from_str(black_box(text)).map_or(17, |u| u.lsb())
}

#[no_mangle]
pub fn audit_issuer(now: u64, counter: u16, entropy: u64, revision: u64) -> u64 {
    let mut acc = 0u64;
    let mut issuer = UuidIssuer::empty();
    acc ^= issuer.issue(black_box(revision), black_box(now), black_box(entropy)).map_or(1, |u| u.lsb());
    acc ^= issuer.revision();
    if let Some(state) = issuer.newest() {
        acc ^= state.unix_ms() ^ u64::from(state.counter()) ^ state.entropy() ^ state.to_uuid().msb();
        acc ^= state.next(black_box(now), black_box(entropy)).map_or(2, |next| next.unix_ms());
    }
    match UuidV7State::new(black_box(now), black_box(counter), black_box(entropy)) {
        Ok(state) => {
            if let Ok(other) = UuidV7State::new(black_box(now), black_box(0), black_box(0)) {
                acc ^= u64::from(state == other);
            }
            match UuidIssuer::resume(state, black_box(revision)) {
                Ok(mut resumed) => acc ^= resumed.issue(revision, now, entropy).map_or(3, |u| u.msb()),
                Err(e) => acc ^= u64::from(e == UuidError::StaleRevision),
            }
        }
        Err(e) => acc ^= u64::from(e == UuidError::OutOfRange),
    }
    acc
}

fn uri_flags(u: &UUri) -> u32 {
    let flags = [
        u.is_valid(),
        u.has_unnamed_authority(),
        u.has_wildcard_authority(),
        u.has_wildcard_entity_type(),
        u.has_wildcard_entity_instance(),
        u.has_wildcard_version(),
        u.has_wildcard_resource_id(),
        u.is_wildcard(),
        u.is_concrete(),
        u.is_rpc_method(),
        u.is_rpc_response(),
        u.is_event(),
        u.is_notification_destination(),
    ];
    let mut acc = 0u32;
    for (bit, flag) in flags.iter().enumerate() {
        acc ^= u32::from(*flag) << bit;
    }
    acc ^ u.uentity_id() ^ u32::from(u.uentity_type_id()) ^ u32::from(u.uentity_instance_id())
        ^ u32::from(u.uentity_major_version()) ^ u32::from(u.resource_id())
}

#[inline(never)]
fn reason(checked: Result<(), UUriError>) -> u32 {
    checked.map_or_else(|e| u32::from(e.code()), |()| 0)
}

// Keep separate, named call paths so a linked-image audit can distinguish
// the two public conversions even if the production methods are inlined.
#[no_mangle]
#[inline(never)]
pub fn uvh_authority_as_str(a: &AuthorityName) -> u32 {
    let text = black_box(black_box(a).as_str());
    let bytes = black_box(text.as_bytes());
    black_box((text.len() as u32).rotate_left(8) ^ bytes.first().copied().map_or(0, u32::from))
}

#[no_mangle]
#[inline(never)]
pub fn uvh_uri_text_as_str(t: &UriTextBuf) -> u32 {
    let text = black_box(black_box(t).as_str());
    let bytes = black_box(text.as_bytes());
    black_box((text.len() as u32).rotate_left(16) ^ bytes.last().copied().map_or(0, u32::from))
}

#[no_mangle]
pub fn audit_uri(text: &[u8], pattern: &[u8]) -> u32 {
    let any = black_box(UUri::any());
    let mut acc = uri_flags(&any);
    let p = UUri::parse(black_box(pattern)).unwrap_or(any.clone());
    match UUri::parse(black_box(text)) {
        Ok(u) => {
            acc ^= uri_flags(&u);
            acc ^= u32::from(p.matches(&u)) ^ u32::from(any.matches(&u)) << 1;
            acc ^= p.checked_match(&u).map_or_else(|e| u32::from(e.code()), u32::from);
            acc ^= u32::from(p == u) ^ u32::from(p.authority() == u.authority());
            acc ^= u32::from(u == black_box(&u).clone()) ^ u32::from(u.entity_id() == p.entity_id());
            match u.to_uri_text() {
                Ok(t) => {
                    acc ^= uvh_uri_text_as_str(&t);
                    acc ^= t.len() as u32 ^ u32::from(t.is_empty()) ^ black_box(t.as_bytes()).len() as u32;
                }
                Err(e) => acc ^= u32::from(e.code()),
            }
            acc ^= u.authority_bytes().len() as u32;
            let r = u.to_uri_ref();
            acc ^= r.authority_bytes().len() as u32 ^ r.entity_id().as_u32();
            acc ^= u32::from(r.uentity_type_id()) ^ u32::from(r.uentity_instance_id());
            acc ^= u32::from(r.uentity_major_version()) ^ u32::from(r.resource_id());
            acc ^= u32::from(r.is_valid()) ^ reason(r.validate()) ^ reason(u.validate());
            acc ^= UUri::from(UUriRef::from(&u)).uentity_id() ^ r.to_owned_uuri().uentity_id();
            acc ^= u32::from(black_box(r).clone().is_valid());
        }
        Err(e) => acc ^= u32::from(e.code()) ^ u32::from(e == black_box(e).clone()),
    }
    acc
}

#[no_mangle]
pub fn audit_authority(host: &[u8], type_id: u64, instance_id: u64, major: u64, resource: u64) -> u32 {
    let mut acc = 0u32;
    let named = match AuthorityName::from_utf8_bytes(host) {
        Ok(a) => a,
        Err(e) => {
            acc ^= u32::from(e.code());
            AuthorityName::wildcard()
        }
    };
    let checked = AuthorityName::from_valid_bytes(host).unwrap_or(AuthorityName::empty());
    acc ^= named.len() as u32 ^ u32::from(named.is_empty()) ^ u32::from(named.is_wildcard()) ^ u32::from(named.is_valid());
    acc ^= named.as_bytes().len() as u32 ^ u32::from(named == black_box(&checked).clone());
    acc ^= uvh_authority_as_str(&named);
    let entity = EntityId::try_from_u64_parts(black_box(type_id), black_box(instance_id)).unwrap_or(EntityId::any());
    let direct_entity = EntityId::from_parts(black_box(type_id as u16), black_box(instance_id as u16));
    let packed = EntityId::from_packed(black_box(entity.as_u32()));
    acc ^= u32::from(entity.type_id())
        ^ u32::from(entity.instance_id())
        ^ u32::from(entity.is_valid())
        ^ u32::from(direct_entity == entity);
    acc ^= u32::from(entity.has_wildcard_type()) ^ u32::from(entity.has_wildcard_instance()) ^ u32::from(entity == packed.clone());
    match UUri::try_from_fields(named.clone(), type_id, instance_id, black_box(major), black_box(resource)) {
        Ok(u) => acc ^= uri_flags(&u) ^ u32::from(u.authority().len() as u8),
        Err(e) => acc ^= u32::from(e.code()),
    }
    let built = UUri::from_packed_fields(checked, packed, major as u8, resource as u16);
    match UUri::new(named, packed, major as u8, resource as u16) {
        Ok(u) => acc ^= u32::from(u == built),
        Err(e) => acc ^= u32::from(e.code()),
    }
    acc ^= built.to_uri_text().map_or(13, |t| t.len() as u32);
    match UUriRef::try_from_parts(host, entity, major as u8, resource as u16) {
        Ok(r) => acc ^= u32::from(r.is_valid()) ^ r.to_owned_uuri().uentity_id(),
        Err(e) => acc ^= u32::from(e.code()) ^ u32::from(e == UUriError::AuthorityTooLong),
    }
    match UriTextBuf::from_bytes(black_box(host)) {
        Ok(t) => {
            acc ^= uvh_uri_text_as_str(&t);
            acc ^= t.len() as u32 ^ u32::from(black_box(&t).clone().is_empty());
        }
        Err(e) => acc ^= u32::from(e.code()),
    }
    acc
}

#[no_mangle]
pub fn audit_uri_str(text: &str, host: &str) -> u32 {
    let address = black_box(text).parse::<UUri>().map_or_else(|e| u32::from(e.code()), |u| u.uentity_id());
    let name = black_box(host).parse::<AuthorityName>().map_or_else(|e| u32::from(e.code()), |a| a.len() as u32);
    address ^ name << 16
}

/// Entry driven by the harness runtime; black_box keeps every probe live.
pub fn uvh_audit_entry() {
    let mut out = [0u8; 16];
    let d: &[&[u8]] = &[b"a", b"", b"end"];
    let changed: &[&[u8]] = &[b"a", b"", b"enX"];
    black_box(audit_code(black_box(7)));
    black_box(audit_status(black_box(5), black_box("m"), black_box(d), black_box(d)));
    black_box(audit_status(black_box(5), black_box("m"), black_box(d), black_box(changed)));
    black_box(audit_hex_scalar(black_box(0x3c), black_box(&[b'4', b'f'])));
    black_box(audit_hex_field(black_box(b"beef"), black_box(0x1234)));
    black_box(audit_hex_slices(black_box(b"\x01\x02"), black_box(b"0a0b"), black_box(&mut out)));
    let text = b"0189c7a6-8a3c-7123-b456-789abcdef012";
    let words = [0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012];
    black_box(audit_uuid(black_box(text), black_box(&words), black_box(Some(100)), black_box(1101)));
    black_box(audit_uuid_str(black_box("0189c7a6-8a3c-7123-b456-789abcdef012")));
    black_box(audit_issuer(black_box(1000), black_box(5), black_box(42), black_box(1)));
    black_box(audit_uri(black_box(b"up://vcu.my_vin/AA/1/1/8001"), black_box(b"//*/FFFF/FFFF/FF/8001")));
    black_box(audit_uri(black_box(b"//VCU/AA/1/1/8001"), black_box(b"")));
    black_box(audit_authority(black_box(&[0xff]), black_box(1), black_box(0), black_box(1), black_box(0)));
    black_box(audit_uri_str(black_box("up:/AA/1/1/0"), black_box("vcu.my_vin")));
    black_box(audit_authority(black_box(b"[2001:db8::7]"), black_box(0xAA), black_box(1), black_box(2), black_box(0x8001)));
}
