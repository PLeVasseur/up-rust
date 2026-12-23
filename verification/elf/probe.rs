// SPDX-License-Identifier: Apache-2.0
//! check-target-elf probe for up-core C4 (status, hex), C5 (uuid, issuer) and C6 (uri).
//! Both public text accessors are reached from opaque linked-image inputs. The stack audit
//! must account for the linked `core::str::from_utf8` leaf.

use core::hint::black_box;
use core::str::FromStr;
use up_core::hex;
use up_core::{EncodingClass, EncodingId, EndpointError, MethodAddress, ReplyAddress, TopicAddress};
use up_core::{SendDecision, SendOutcomes, SendRefusal, TokenBuf, TraceParent, TraceRules};
use up_core::{UAttributes, UAttributesError, UAttributesRef, UMessage, UMessageType, UPriority};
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

/// The default 2048-byte token and 128-byte traceparent capacities. Only borrowed operations are
/// probed at this size: one such header is 2.5 KiB, and `from_ref` needs that twice, which is more
/// than the 4096-byte budget. `Small` covers the operations that make a header.
type Header = UAttributes;
type Small = UAttributes<512, 128>;

fn rules(strict: bool) -> TraceRules {
    if strict { TraceRules::NonEmptyExtension } else { TraceRules::KnownPrefix }
}

#[no_mangle]
pub fn audit_kinds(raw: i32, wide: u32) -> u32 {
    let mut acc = 0u32;
    match black_box(UMessageType::from_i32(black_box(raw))) {
        Ok(Some(k)) => {
            acc ^= black_box(k.to_i32()) as u32 ^ black_box(black_box(k).as_cloud_event_str()).len() as u32;
            acc ^= u32::from(black_box(k) == black_box(k).clone());
        }
        Ok(None) => acc ^= 1,
        Err(e) => acc ^= u32::from(matches!(black_box(e).clone(), UAttributesError::UnknownMessageType)),
    }
    if let Ok(choice) = UPriority::from_i32(black_box(raw)) {
        let p = UPriority::originate(choice);
        acc ^= p.to_i32() as u32 ^ u32::from(p.rank()) ^ u32::from(p.is_rpc_eligible());
        acc ^= u32::from(p == black_box(p).clone()) ^ u32::from(p < black_box(UPriority::CS3)) ^ (p.cmp(&UPriority::CS5) as i8 as u8) as u32;
    }
    acc ^= UPriority::effective_i32(black_box(raw)) as u32;
    if let Ok(e) = EncodingId::from_u32(black_box(wide)) {
        acc ^= e.to_u32() ^ u32::from(e == EncodingId::from(black_box(7)));
        acc ^= u32::from(matches!(e.class(), EncodingClass::Reserved)) ^ u32::from(e == EncodingId::CONTRACT);
    }
    acc
}

#[no_mangle]
pub fn audit_validate(view: &UAttributesRef<'_>, strict: bool, has_payload: bool) -> u32 {
    let rules = black_box(rules(strict));
    let mut acc = u32::from(view.is_valid(has_payload)) ^ u32::from(view.is_valid_with(rules, has_payload)) << 1;
    acc ^= u32::from(view.validate(has_payload).is_ok()) << 2 ^ u32::from(view.validate_with(rules, has_payload).is_ok()) << 3;
    acc ^= u32::from(view == &black_box(view).clone()) << 4;
    acc ^ u32::from(view.traceparent.is_some_and(|t| rules.accepts(t) == rules.accepts_optional(t))) << 5
}

#[no_mangle]
pub fn audit_owned(view: &UAttributesRef<'_>, other: &UAttributesRef<'_>, has_payload: bool) -> u32 {
    // Borrow the result in place: moving the header out of it would need its size again.
    match &Small::from_ref(black_box(view)) {
        Ok(owned) => audit_getters(owned, has_payload) ^ audit_same(owned, other),
        Err(_) => 1,
    }
}

#[inline(never)]
fn audit_getters<const T: usize, const P: usize>(owned: &UAttributes<T, P>, has_payload: bool) -> u32 {
    let mut acc = owned.kind().map_or(0, UMessageType::to_i32) as u32 ^ owned.priority() as u32 ^ owned.ttl();
    acc ^= owned.id().map_or(3, |i| i.lsb() as u32) ^ owned.request_id().map_or(5, |i| i.lsb() as u32);
    acc ^= owned.source().map_or(7, UUri::uentity_id) ^ owned.sink().map_or(9, UUri::uentity_id);
    acc ^= owned.permission_level().unwrap_or(11) ^ owned.commstatus().map_or(13, |c| c.raw_code() as u32);
    acc ^= owned.token().map_or(17, <[u8]>::len) as u32 ^ owned.traceparent().map_or(19, <[u8]>::len) as u32;
    acc ^= owned.encoding().map_or(23, EncodingId::to_u32);
    acc ^= u32::from(owned.is_valid(has_payload)) ^ u32::from(owned.validate(has_payload).is_ok()) << 1;
    acc ^= u32::from(owned.is_valid_with(TraceRules::NonEmptyExtension, has_payload)) << 2;
    acc ^ u32::from(owned.validate_with(TraceRules::NonEmptyExtension, has_payload).is_ok()) << 3
}

#[inline(never)]
fn audit_same<const T: usize, const P: usize>(owned: &UAttributes<T, P>, other: &UAttributesRef<'_>) -> u32 {
    u32::from(owned.as_attributes_ref() == *other)
}

#[no_mangle]
pub fn audit_small(view: &UAttributesRef<'_>) -> u32 {
    let Ok(owned) = UAttributes::<256, 128>::from_ref(view) else { return 1 };
    let Ok(fresh) = UAttributes::<256, 128>::from_ref(view) else { return 2 };
    u32::from(owned.as_attributes_ref() == *view)
        ^ (u32::from(fresh.as_attributes_ref() == *view) << 1)
        ^ (u32::from(owned == fresh) << 2)
}
#[no_mangle]
pub fn audit_text(text: &[u8]) -> u32 {
    let mut acc = 0u32;
    if let Ok(t) = TokenBuf::<256>::from_bytes(black_box(text)) {
        acc ^= t.len() as u32 ^ u32::from(t.is_empty()) ^ t.capacity() as u32 ^ t.as_bytes().len() as u32;
        if let Ok(fresh) = TokenBuf::<256>::from_bytes(black_box(text)) {
            acc ^= u32::from(t == fresh);
        }
    }
    if let Ok(t) = TraceParent::<128>::from_bytes(black_box(text)) {
        acc ^= t.len() as u32 ^ u32::from(t.is_empty()) ^ t.capacity() as u32 ^ t.as_bytes().len() as u32;
        if let Ok(fresh) = TraceParent::<128>::from_bytes(black_box(text)) {
            acc ^= u32::from(fresh == t);
        }
        acc ^= u32::from(t.is_valid(TraceRules::KnownPrefix));
        let result = black_box(t.validate(TraceRules::NonEmptyExtension));
        acc ^= u32::from(result.is_ok()) << 1;
        acc ^= u32::from(result == Err(up_core::TraceParentError::EmptyExtension)) << 2;
    }
    acc
}

#[no_mangle]
pub fn audit_constructors(id: &UUID, a: &UUri, b: &UUri, ttl: u32) -> u32 {
    let refused = |e: EndpointError| match e {
        EndpointError::Malformed(e) => u32::from(e.code()),
        _ => 40,
    };
    let mut acc = 0u32;
    let topic = TopicAddress::new(a);
    let method = MethodAddress::new(a);
    let reply = ReplyAddress::new(b);
    acc ^= topic.map_or_else(refused, |x| x.uri().uentity_id());
    acc ^= method.map_or_else(refused, |x| x.uri().uentity_id());
    acc ^= reply.map_or_else(refused, |x| x.uri().uentity_id());
    if let Ok(t) = topic {
        acc ^= u32::from(UAttributesRef::publish(*id, t).is_ok());
        if let Ok(r) = reply {
            acc ^= u32::from(UAttributesRef::notification(*id, t, r).is_ok()) << 1;
        }
    }
    if let (Ok(m), Ok(r)) = (method, reply) {
        if let Ok(request) = UAttributesRef::request(*id, r, m, black_box(ttl)) {
            acc ^= UAttributesRef::response(*id, &request).map_or(2, |x| x.ttl);
        }
    }
    acc
}

#[no_mangle]
pub fn audit_send(message: &UMessage<'_>, raw: i32, cause: u64, inside: bool) -> u32 {
    let refusal = UCode::from_i32(black_box(raw)).and_then(RefusalCode::from_code).map(|code| SendRefusal { code, cause });
    let mut acc = u32::from(message.can_send()) ^ u32::from(message.can_send_with(TraceRules::NonEmptyExtension)) << 1;
    acc ^= u32::from(message.validate().is_ok()) << 2 ^ u32::from(message.validate_with(TraceRules::NonEmptyExtension).is_ok()) << 3;
    acc ^= u32::from(*message == black_box(message).clone()) << 4;
    for outcomes in [
        SendOutcomes::accepted(),
        SendOutcomes { earlier: refusal, is_in_domain: inside, failure: None },
        SendOutcomes { earlier: None, is_in_domain: inside, failure: refusal },
    ] {
        acc ^= SendDecision::decide(message, black_box(outcomes)).code().to_i32() as u32;
        acc ^= SendDecision::decide_with(TraceRules::NonEmptyExtension, message, outcomes).code().to_i32() as u32;
    }
    acc
}

#[inline(never)]
fn audit_attributes(id: UUID, trace: &[u8], token: &[u8]) {
    let any = UUri::any();
    let method = UUri::parse(black_box(b"//vcu/AA/1/1/7")).unwrap_or(any.clone());
    let reply = UUri::parse(black_box(b"/BB/1/1/0")).unwrap_or(any.clone());
    let view = UAttributesRef {
        kind: Some(UMessageType::Request),
        id: Some(id),
        source: Some(&reply),
        sink: Some(&method),
        priority: 5,
        ttl: 9,
        token: Some(token),
        traceparent: Some(trace),
        encoding: Some(EncodingId(1)),
        ..UAttributesRef::empty()
    };
    black_box(audit_validate(black_box(&view), black_box(true), black_box(true)));
    black_box(audit_owned(black_box(&view), black_box(&view), black_box(true)));
    black_box(audit_constructors(black_box(&id), &method, &reply, black_box(9)));
    black_box(audit_small(black_box(&view)));
    if let Some(header) = black_box(None::<&Header>) {
        black_box(audit_getters(header, black_box(true)) ^ audit_same(header, &view) ^ u32::from(header == black_box(header)));
    }
    let message = UMessage { attributes: Some(view), payload: Some(token) };
    black_box(audit_send(black_box(&message), black_box(14), black_box(3), black_box(true)));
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
    black_box(audit_kinds(black_box(5), black_box(0xF000)));
    black_box(audit_text(black_box(b"bearer")));
    audit_attributes(
        UUID::from_words(black_box(words[0]), black_box(words[1])),
        black_box(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
        black_box(b"bearer"),
    );
}
