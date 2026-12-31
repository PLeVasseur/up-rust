// SPDX-License-Identifier: Apache-2.0
//! Bare-metal `up elf` probe for up-core (status, hex, uuid, issuer, uri, attributes,
//! platform, profiles, transport, scoped loans, in-place decode, and disjoint transform).
//! Both public text accessors are reached from opaque linked-image inputs. The stack audit
//! must account for the linked `core::str::from_utf8` leaf.
#![deny(unsafe_op_in_unsafe_fn)]

use core::hint::black_box;
use core::str::FromStr;
use up_core::attributes::{
    ct_eq_bytes, AuthoritySink, EncodingClass, EndpointError, NotificationHeader, PublishHeader,
    RequestHeader, ResponseHeader, RpcPriority, SendDecision, SendOutcomes, SendRefusal, TokenBuf,
    TraceParent, TraceParentError, TraceRules, UAttributesError, UMessage,
};
use up_core::diag::{
    CompactFaultTelemetry, FaultCode, FaultEntry, FaultObserver, FaultTelemetry, NoopObserver,
};
use up_core::frame::{
    AdmissionPath, BidiRoute, DrainMark, PayloadSizing, RouteSpec, RxHeader, RxRoute,
    TransportOrigin, TxRoute,
};
use up_core::hex;
use up_core::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::loan::{
    bridge_with, publish_ref_with, publish_tx_with, publish_with, receive_and_transform_with,
    receive_rx_with, receive_with, transform_with, wipe_slice, EnvelopedInPlaceReader,
    EnvelopedNativeReader, EnvelopedNativeWriter, EnvelopedTransform, EnvelopedWriter, LoanReader,
    LoanTransform, LoanWriter, PublishFailure, ReceiveOutcome, RoutePort, SliceWriter, SlotCursor,
    TransformOutcome, UZeroCopyDisjointSlots, UZeroCopyTransformCore, VerifiedReader,
    WireInPlaceReader, WireWriter,
};
use up_core::loopback::{Loopback, LoopbackSnapshot};
use up_core::messaging::{
    McuEndpoint, MessagingError, RpcClient, RpcServeError, RpcServer, RxBytesOutcome, SendOpts,
    Subscriber,
};
use up_core::platform::{CapacityProfile, Endian, PowerOfTwoAlign};
use up_core::profiles::{
    capacity_profile, widen_attributes_into, widen_frame_into, Compact, CompactAttributes,
    CompactBus, CompactFrame, Ecu, EcuAttributes, EcuBus, HeaderProfile, LargeTokenAttributes,
    LargeTokenBus, LargeTokenProfile, NarrowAttributes, Standard, StandardAttributes, StandardBus,
    Traced, TracedAttributes, TracedBus, TracedFrame,
};
use up_core::status::{FaultClass, NonZeroStatusCode};
use up_core::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
use up_core::transport::{
    deliver_copy, prepare_bidi_route, publish_copy, write_at, write_tx_at, CommitRefused,
    DeliveryError, Exposure, HandoffRefused, ReturnRefused, RxCopy, RxPoll, ServiceReport,
    SettledCommitError, UOwnedTransportCore, UZeroCopyRefSubmit,
};
use up_core::uri::{UUriError, UriTextBuf};
use up_core::uuid::{SafetyIdIssuer, SafetyIdRefusal, SafetySeed74, UuidError, UuidV7State};
use up_core::wire::{
    check_view_layout, check_wire_format, decode_into_checked, decode_view_checked, encode_checked,
    inspect_checked, inspect_view_checked, layout_admits, open_native_view, wire_outer_extent,
    write_checked, NoEnvelope, UNativeWire, UNativeWireView, USerializedWireCore,
    USerializedWireLen, USerializedWireOwned, USerializedWireView, UpNativeLayout, VerifiedSpan,
    VerifiedView, WireEnvelope, WireEnvelopeVerify,
};
use up_core::{
    AuthorityName, EncodingId, EntityId, FrameMeta, FrameMetaRef, MethodAddress, RefusalCode,
    ReplyAddress, RouteDirection, RouteHandle, RouteSetup, TopicAddress, UAttributes,
    UAttributesRef, UCode, UMessageType, UPriority, UStatus, UStatusCode, UTransportCore, UUri,
    UUriRef, UZeroCopyRx, UZeroCopyTransportCore, UZeroCopyTx, UuidIssuer, WireFormatId, UUID,
};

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

/// Dedicated uninlined leaf symbol so `up elf audit` directly measures
/// `SafetyIdIssuer::next_id` stack frame size on every target ISA.
#[no_mangle]
#[inline(never)]
pub fn audit_safety_id_next(issuer: &mut SafetyIdIssuer, wall: Option<EpochMs>) -> u64 {
    match issuer.next_id(black_box(wall)) {
        Ok(id) => id.msb() ^ id.lsb(),
        Err(SafetyIdRefusal::PeriodExhausted) => issuer.refusals(),
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_time_and_safety_id(
    now_raw: u64,
    mono_raw: u64,
    ttl_raw: u32,
    seed_bytes: &[u8; 10],
) -> u64 {
    static ZERO_TIME: (
        EpochMs,
        MonoMs,
        BootMs,
        DurationMs,
        Option<TtlMs>,
        ExpiryStatus,
    ) = (
        EpochMs::ZERO,
        MonoMs::ZERO,
        BootMs::ZERO,
        DurationMs::ZERO,
        None,
        ExpiryStatus::Unbounded,
    );
    let now = EpochMs::from_millis(black_box(now_raw));
    let mono = MonoMs::from_millis(black_box(mono_raw));
    let boot = BootMs::from_millis(black_box(mono_raw));
    let dur = DurationMs::from_secs(black_box(ttl_raw));
    let z = black_box(&ZERO_TIME);
    let mut acc = now.saturating_add(dur).as_millis()
        ^ now.saturating_sub(dur).as_millis()
        ^ now.saturating_duration_since(z.0).as_millis()
        ^ mono.saturating_add(dur).as_millis()
        ^ mono.saturating_duration_since(z.1).as_millis()
        ^ boot.saturating_add(dur).as_millis()
        ^ boot.saturating_duration_since(z.2).as_millis()
        ^ z.3.as_millis()
        ^ u64::from(z.4.is_some())
        ^ u64::from(z.5.is_expired())
        ^ DurationMs::from_mins(black_box(ttl_raw)).as_millis();
    if let Some(ttl) = TtlMs::new(black_box(ttl_raw)) {
        let edl = EpochDeadline::after_ttl(now, ttl).unwrap_or(EpochDeadline::at_instant(now));
        let mdl = MonoDeadline::after_saturating(mono, ttl.to_duration());
        let bdl = BootDeadline::after_saturating(boot, ttl.to_duration());
        acc ^= u64::from(edl.is_expired_at(now))
            ^ u64::from(edl.is_reached_at(now))
            ^ edl.remaining_until_wake(now).as_millis()
            ^ u64::from(mdl.is_expired_at(mono))
            ^ mdl.remaining_at(mono).as_millis()
            ^ u64::from(bdl.is_expired_at(boot))
            ^ bdl.remaining_at(boot).as_millis();
        if let Some(anchored) = BootDeadline::anchor_wire_ttl(now, ttl, now, boot, DurationMs::ZERO)
        {
            acc ^= anchored.cutoff().as_millis();
        }
        let hdr = UAttributesRef::empty().with_ttl_ms(ttl);
        acc ^= u64::from(hdr.is_expired_at(now));
        acc ^= match hdr.expiry_status_at(now) {
            ExpiryStatus::Unbounded => 1,
            ExpiryStatus::Live { remaining, .. } => remaining.as_millis(),
            ExpiryStatus::Expired => 2,
        };
    }
    let seed = SafetySeed74::from_be_bytes(black_box(*seed_bytes));
    if let Ok(mut safety_issuer) =
        SafetyIdIssuer::seed(black_box(7), seed, EpochMs::from_millis(black_box(100)))
    {
        acc ^= audit_safety_id_next(&mut safety_issuer, Some(now));
        acc ^= audit_safety_id_next(&mut safety_issuer, None);
        acc ^= safety_issuer.last_good_time().as_millis()
            ^ safety_issuer.sequence()
            ^ u64::from(safety_issuer.is_exhausted());
    }
    let mut basic = UuidIssuer::empty();
    let entropy = Entropy62::from_u64_masked(black_box(now_raw));
    acc ^= basic.issue_next(now, entropy).map_or(3, |u| u.lsb());
    acc ^= basic
        .issue_from_bytes(now, black_box([0xFF; 8]))
        .map_or(4, |u| u.msb());
    acc ^ basic.last_issued_at().map_or(0, EpochMs::as_millis)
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

/// Explicit ECU profile for owned construction; Standard (2048 B token) only exercises borrowed operations.
type Header = EcuAttributes;
type LargeHeader = StandardAttributes;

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

#[inline(never)]
fn owned_from(view: &UAttributesRef<'_>, other: &UAttributesRef<'_>, has_payload: bool) -> u32 {
    // Borrow the result in place: moving the header out of it would need its size again.
    match &Header::from_ref(black_box(view)) {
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

// Both conversions use the same code path and keep their distinct results for equality.
#[inline(never)]
fn small_header(view: &UAttributesRef<'_>) -> Result<NarrowAttributes, UAttributesError> {
    NarrowAttributes::from_ref(view)
}

#[inline(never)]
fn small_from(view: &UAttributesRef<'_>) -> u32 {
    let Ok(ref owned) = small_header(view) else { return 1 };
    let Ok(ref fresh) = small_header(view) else { return 2 };
    u32::from(owned.as_attributes_ref() == *view)
        ^ (u32::from(fresh.as_attributes_ref() == *view) << 1)
        ^ (u32::from(owned == fresh) << 2)
        ^ (owned.ttl() << 3)
}

#[inline(never)]
fn audit_in_place(view: &UAttributesRef<'_>, len: Option<usize>) -> u32 {
    let mut attrs = NarrowAttributes::empty_raw();
    let mut acc = u32::from(attrs.copy_from_raw_ref(black_box(view)).is_ok());
    acc ^= attrs.ttl();
    let mut frame = TracedFrame::empty_raw();
    acc ^= frame.copy_from_raw_ref(black_box(view), black_box(len), WireFormatId(3)).map_or_else(code, |()| 1);
    acc ^ frame.payload_len().unwrap_or(0)
}
#[no_mangle]
pub fn audit_text(text: &[u8]) -> u32 {
    let mut acc = u32::from(ct_eq_bytes(black_box(text), black_box(b"bearer")));
    let mut scratch = [0xA5u8; 16];
    wipe_slice(black_box(&mut scratch));
    acc ^= u32::from(scratch[0]);
    if let Ok(mut t) = TokenBuf::<256>::from_bytes(black_box(text)) {
        acc ^= t.len() as u32 ^ u32::from(t.is_empty()) ^ t.capacity() as u32 ^ t.expose_secret().len() as u32;
        acc ^= u32::from(t.ct_eq_bytes(black_box(b"bearer")));
        if let Ok(fresh) = TokenBuf::<256>::from_bytes(black_box(text)) {
            acc ^= u32::from(t == fresh) ^ u32::from(t.ct_eq(&fresh)) << 1;
        }
        t.clear();
        acc ^= t.len() as u32;
    }
    if let Ok(t) = TraceParent::<128>::from_bytes(black_box(text)) {
        acc ^= t.len() as u32 ^ u32::from(t.is_empty()) ^ t.capacity() as u32 ^ t.as_bytes().len() as u32;
        if let Ok(fresh) = TraceParent::<128>::from_bytes(black_box(text)) {
            acc ^= u32::from(fresh == t);
        }
        acc ^= u32::from(t.is_valid(TraceRules::KnownPrefix));
        let result = black_box(t.validate(TraceRules::NonEmptyExtension));
        acc ^= u32::from(result.is_ok()) << 1;
        acc ^= u32::from(result == Err(TraceParentError::EmptyExtension)) << 2;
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
            let reply_id = UUID::from_words(id.msb(), id.lsb() ^ 1);
            acc ^= UAttributesRef::response(reply_id, &request).map_or(2, |x| x.ttl);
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
    black_box(audit_builders(black_box(view.clone()), token, trace, black_box(9)));
    black_box(audit_validate(black_box(&view), black_box(true), black_box(true)));
    black_box(owned_from(black_box(&view), black_box(&view), black_box(true)));
    black_box(audit_constructors(black_box(&id), &method, &reply, black_box(9)));
    black_box(small_from(black_box(&view)));
    black_box(audit_in_place(black_box(&view), black_box(Some(4))));
    if let Some(header) = black_box(None::<&LargeHeader>) {
        black_box(audit_getters(header, black_box(true)) ^ audit_same(header, &view) ^ u32::from(header == black_box(header)));
    }
    if let Some(header) = black_box(None::<&mut StandardAttributes>) {
        black_box(audit_init_validated_standard(header, &view, black_box(true)));
    }
    if let Some(header) = black_box(None::<&mut LargeTokenAttributes>) {
        black_box(audit_init_validated_large(header, &view, black_box(true)));
    }
    let message = UMessage { attributes: Some(view), payload: Some(token) };
    black_box(audit_send(black_box(&message), black_box(14), black_box(3), black_box(true)));
}

#[no_mangle]
#[inline(never)]
pub fn audit_init_validated_standard(
    out: &mut StandardAttributes,
    view: &UAttributesRef<'_>,
    has_payload: bool,
) -> u32 {
    match out.init_validated(
        black_box(view),
        TraceRules::KnownPrefix,
        black_box(has_payload),
    ) {
        Ok(()) => 1,
        Err(code) => code.raw_code() as u32,
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_init_validated_large(
    out: &mut LargeTokenAttributes,
    view: &UAttributesRef<'_>,
    has_payload: bool,
) -> u32 {
    match out.init_validated(
        black_box(view),
        TraceRules::KnownPrefix,
        black_box(has_payload),
    ) {
        Ok(()) => 1,
        Err(code) => code.raw_code() as u32,
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_value_types(now: u64, out_uri: &mut [u8], out_uuid: &mut [u8]) -> u32 {
    let mut acc = UStatusCode::INVALID_ARGUMENT.raw_code() as u32
        ^ RefusalCode::RESOURCE_EXHAUSTED.code().to_i32() as u32;
    if let Ok(local) = UUri::local(
        black_box(0x10AB),
        black_box(1),
        black_box(1),
        black_box(0x8001),
    ) {
        let view = local.to_uri_ref();
        acc ^= u32::from(view.is_concrete())
            ^ (u32::from(view.is_event()) << 1)
            ^ (u32::from(UUri::any().to_uri_ref().matches(&view)) << 2);
        acc ^= local.render_into(black_box(out_uri)).unwrap_or(0) as u32;
        acc ^= view.render_into(black_box(out_uri)).unwrap_or(0) as u32;
    }
    let mut issuer = UuidIssuer::empty();
    let id = issuer
        .issue_next(
            EpochMs::from_millis(black_box(now)),
            Entropy62::from_u64_masked(black_box(7)),
        )
        .unwrap_or(UUID::NIL);
    acc ^= id.encode_hyphenated_into(black_box(out_uuid)).unwrap_or(0) as u32;
    acc ^= id.as_bytes()[0] as u32;
    acc
}

/// Frames of the transport probe: no token, a full traceparent.
type Meta = TracedFrame;
type Bus = TracedBus<2, 32>;

fn code(status: UStatusCode) -> u32 {
    status.raw_code() as u32
}

fn direction(n: u8) -> RouteDirection {
    match n {
        0 => RouteDirection::SendOnly,
        1 => RouteDirection::ReceiveOnly,
        _ => RouteDirection::Bidirectional,
    }
}

#[no_mangle]
pub fn audit_setup(align: u32, len: Option<u32>, way: u8, origin: u32) -> u32 {
    let way = direction(black_box(way));
    let mut acc = u32::from(way.allows_send()) ^ u32::from(way.allows_receive()) << 1;
    acc ^= u32::from(PayloadSizing::Bounded.admits(black_box(len), black_box(Some(3)))) << 2;
    match RouteSetup::new(AdmissionPath::DirectTrustedSealed, way, black_box(align), 32) {
        Ok(setup) => {
            let s = black_box(setup).with_sizing(PayloadSizing::Fixed).with_max_metadata_len(black_box(9));
            acc ^= s.align() ^ s.max_payload_len() ^ s.max_metadata_len().unwrap_or(1);
            acc ^= u32::from(matches!(s.path(), AdmissionPath::DirectTrustedSealed));
            acc ^= u32::from(s.direction().allows_send()) ^ u32::from(s.sizing().admits(len, len)) << 3;
        }
        Err(e) => acc ^= code(e),
    }
    let h = RouteHandle::new(TransportOrigin(black_box(origin)), 1, 2);
    acc ^ h.origin().0 ^ h.index() ^ h.generation() ^ u32::from(h == black_box(h))
}

#[no_mangle]
pub fn audit_describe(header: &UAttributesRef<'_>, payload: Option<&[u8]>, len: Option<usize>, format: u16) -> u32 {
    let mut acc = 0;
    match Meta::describe(header, black_box(payload), WireFormatId(format)) {
        Ok(meta) => acc ^= meta.payload_len().unwrap_or(7) ^ u32::from(meta.describes(payload)),
        Err(e) => acc ^= code(e),
    }
    match Meta::for_len(header, black_box(len), WireFormatId(format)) {
        Ok(mut meta) => {
            acc ^= u32::from(meta.wire_format() == WireFormatId(3)) ^ meta.attributes().ttl();
            acc ^= meta.record_written(PayloadSizing::Fixed, black_box(Some(1))).map_or_else(code, |()| 1);
        }
        Err(e) => acc ^= code(e),
    }
    acc
}

#[no_mangle]
pub fn audit_frame(meta: &Meta, len: Option<usize>, out: &mut Option<Meta>) -> u32 {
    let same = u32::from(*meta == *black_box(meta));
    let Ok(owner) = UAttributes::<0, 55>::from_ref(black_box(&meta.attributes().as_attributes_ref())) else { return 9 };
    if let Err(e) = Meta::check_attributes_len(&owner, black_box(len)) { return code(e); }
    let same = same ^ u32::from(meta.validate_for_send().is_ok()) << 1;
    match Meta::from_attributes(owner, black_box(len), WireFormatId(1)) {
        Ok(moved) => {
            *out = Some(moved);
            same
        }
        Err(e) => same ^ code(e),
    }
}

#[no_mangle]
pub fn audit_lease(route: RouteHandle, len: u32, forged: &TxReservation, loan: &RxLease) -> u32 {
    let mut t = LeaseTable::<3>::new(black_box(TransportOrigin(1)));
    let mut acc = t.free_slots() as u32 ^ t.origin().0;
    acc ^= t.reserved(forged).map_or_else(code, |found| found.1 ^ found.0.index());
    acc ^= t.ready_len(loan).map_or_else(code, |len| len);
    match t.reserve(black_box(route), black_box(8)) {
        Ok(tx) => {
            acc ^= tx.origin().0 ^ tx.slot() ^ tx.generation() as u32 ^ (tx.generation() >> 32) as u32 ^ tx.capacity();
            acc ^= t.commit(tx, black_box(len)).map_or_else(|e| code(e.status()), |()| 1);
        }
        Err(e) => acc ^= code(e),
    }
    if let Ok(tx) = t.reserve(black_box(route), 0) {
        acc ^= t.abort(tx).map_or_else(|e| code(e.status()), |()| 2);
    }
    let mark = t.drain_mark();
    if let Some(rx) = t.take_ready(black_box(route), black_box(mark)) {
        acc ^= rx.origin().0 ^ rx.slot() ^ rx.generation() as u32 ^ (rx.generation() >> 32) as u32;
        acc ^= t.unloan(rx).map_or_else(|e| code(e.status()), |()| 4);
    }
    if let Some(rx) = t.take_ready(black_box(route), DrainMark(u64::MAX)) {
        acc ^= t.release(rx).map_or_else(|e| code(e.status()), |()| 8);
    }
    acc ^= u32::from(t.discard(black_box(0), route));
    acc ^ u32::from(t.state(black_box(0)) == Some(LeaseState::Free))
}

fn commit_code(result: Result<(), CommitRefused>) -> u32 {
    match result {
        Ok(()) => 0,
        Err(refused) => code(refused.status()) ^ u32::from(matches!(refused.exposure(), Exposure::Uncertain)) << 8 ^ u32::from(refused.into_reservation().is_some()) << 9,
    }
}

fn settled_code(result: Result<(), SettledCommitError>) -> u32 {
    match result {
        Ok(()) => 0,
        Err(err) => code(err.status()) ^ u32::from(matches!(err.exposure(), Exposure::Uncertain)) << 8,
    }
}

fn copy_code(result: Result<RxCopy, UStatusCode>) -> u32 {
    match result {
        Ok(RxCopy::Frame { payload_len }) => payload_len.unwrap_or(77),
        Ok(RxCopy::Empty) => 78,
        Ok(RxCopy::WorkLimit) => 79,
        Err(e) => code(e),
    }
}

// Route construction owns a temporary route entry. Release it before any
// send can reserve a frame, including on the classic and owned paths.
#[inline(never)]
fn prepare_loan(bus: &mut Bus, meta: &Meta, setup: RouteSetup) -> Result<RouteHandle, UStatusCode> {
    UZeroCopyTransportCore::prepare_loan_route(bus, meta, setup)
}

#[inline(never)]
fn prepare_classic(bus: &mut Bus, meta: &Meta, setup: RouteSetup) -> Result<RouteHandle, UStatusCode> {
    UTransportCore::prepare_classic_route(bus, meta, setup)
}

#[inline(never)]
fn prepare_owned(bus: &mut Bus, meta: &Meta, setup: RouteSetup) -> Result<RouteHandle, UStatusCode> {
    UOwnedTransportCore::prepare_owned_route(bus, meta, setup)
}

#[inline(never)]
fn direct_loan(bus: &mut Bus, route: RouteHandle, meta: &Meta, payload: &[u8]) -> u32 {
    use UZeroCopyTransportCore as Core;
    let mut acc = bus.admission(route).map_or_else(code, |path| u32::from(matches!(path, AdmissionPath::DirectTrustedSealed)));
    if let Ok(tx) = Core::reserve_loan(bus, route, meta) {
        acc ^= bus.slot_mut(&tx).map_or_else(code, |slot| slot.len() as u32);
        acc ^= write_at(bus, &tx, black_box(0), payload).map_or_else(code, |()| 1);
        acc ^= commit_code(Core::commit_loan(bus, tx, black_box(Some(2))));
    }
    let mark = Core::loan_drain_mark(bus);
    if let Ok(RxPoll::Frame(rx)) = Core::try_receive_loan(bus, route, mark) {
        acc ^= bus.view(&rx).map_or_else(code, |bytes| bytes.map_or(5, |bytes| bytes.len() as u32));
        acc ^= bus.lease_meta(&rx).map_or_else(code, |meta| meta.payload_len().unwrap_or(6));
        acc ^= bus.return_loan(rx).map_or_else(|e| code(e.status()), |()| 1);
    }
    acc
}

#[inline(never)]
fn receive_copy(bus: &mut Bus, route: RouteHandle, meta: &mut Meta, out: &mut [u8]) -> u32 {
    match deliver_copy(bus, route, black_box(DrainMark(9)), meta, out) {
        Ok(copied) => copy_code(Ok(copied)),
        Err(DeliveryError::Poll(e)) => code(e),
        Err(DeliveryError::Return(e)) => code(e.status()),
        Err(DeliveryError::Retained(e, loan)) => {
            code(e) ^ bus.return_loan(loan).map_or_else(|e| code(e.status()), |()| 1)
        }
    }
}

struct CursorWriter;
impl LoanWriter for CursorWriter {
    fn write(&mut self, slot: &mut [u8]) -> Result<u32, UStatusCode> {
        let mut cursor = SlotCursor::new();
        let _ = cursor.put_u8(slot, 0x11);
        let _ = cursor.put_u16(Endian::Little, slot, 0x2233);
        let _ = cursor.put_zeros(slot, 1);
        let _ = black_box((cursor.written(), cursor.remaining(slot), cursor.is_overrun()));
        cursor.finish()
    }
}

struct ByteSum(u32);
impl LoanReader for ByteSum {
    fn read(&mut self, meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.0 ^= meta.payload_len().unwrap_or(0);
        if let Some(slice) = bytes {
            self.0 ^= slice.first().copied().map_or(0, u32::from);
        }
        Ok(())
    }
}

struct CopyXor;
impl LoanTransform for CopyXor {
    fn apply(&mut self, _meta: &FrameMetaRef<'_>, input: Option<&[u8]>, out: &mut [u8]) -> Result<u32, UStatusCode> {
        let Some(src) = input else { return Ok(0); };
        let mut cursor = SlotCursor::new();
        cursor.put_slice(out, src)?;
        cursor.finish()
    }
}

#[inline(never)]
fn audit_loan_helpers(bus: &mut Bus, route: RouteHandle, meta: &Meta, payload: &[u8]) -> u32 {
    use UZeroCopyTransportCore as Core;
    let mut writer = SliceWriter(payload);
    let mut acc = match publish_with(bus, route, meta, &mut writer) {
        Ok(()) => 1,
        Err(PublishFailure::Reserve(e)) => code(e),
        Err(PublishFailure::Write { fault, abort_refused }) => {
            code(fault.status()) ^ abort_refused.map_or(0, |d| code(d.status()))
        }
        Err(PublishFailure::Commit(d)) => code(d.status()),
    };
    let mut cursor_writer = CursorWriter;
    acc ^= match publish_with(bus, route, meta, &mut cursor_writer) {
        Ok(()) => 2,
        Err(err) => err.into_settled().map_or_else(|e| code(e.status()), |s| code(s.status())),
    };
    let mut reader = ByteSum(0);
    let mark = Core::loan_drain_mark(bus);
    acc ^= match receive_with(bus, route, mark, &mut reader) {
        Ok(ReceiveOutcome::Frame) => reader.0,
        Ok(ReceiveOutcome::Empty) => 3,
        Ok(ReceiveOutcome::WorkLimit) => 4,
        Ok(ReceiveOutcome::Failed(f)) => code(f.status()),
        Err(err) => code(err.return_refused().status()),
    };
    if let Ok(RxPoll::Frame(rx)) = Core::try_receive_loan(bus, route, mark) {
        if let Ok(tx) = Core::reserve_loan(bus, route, meta) {
            let mut xform = CopyXor;
            acc ^= match transform_with(bus, rx, tx, meta.payload_len().is_some(), &mut xform) {
                Ok(n) => n,
                Err(err) => err.cause().map_or(0, code),
            };
        } else {
            acc ^= bus.return_loan(rx).map_or_else(|e| code(e.status()), |()| 5);
        }
    }
    let mark2 = Core::loan_drain_mark(bus);
    let _ = receive_with(bus, route, mark2, &mut reader);
    acc ^ reader.0
}

#[inline(never)]
fn finish_loan(bus: &mut Bus, route: RouteHandle, meta: &Meta) -> u32 {
    use UZeroCopyTransportCore as Core;
    let mut acc = 0;
    if let Ok(tx) = Core::reserve_loan(bus, route, meta) {
        acc ^= Core::abort_loan(bus, tx).map_or_else(|e| code(e.status()), |()| 1);
    }
    acc ^= bus.service(black_box(4)).map_or_else(code, |r: ServiceReport| r.completed ^ r.faulted ^ u32::from(r.more_work));
    acc ^= bus.close_route(route).map_or_else(code, |()| 1);
    acc ^ bus.free_slots() as u32
}

/// Keep reservation and delivery temporaries off the publish path.
#[inline(never)]
fn zero_copy_steps(bus: &mut Bus, meta: &mut Meta, payload: &[u8], out: &mut [u8], setup: RouteSetup) -> u32 {
    let route = match prepare_loan(bus, meta, setup) {
        Ok(route) => route,
        Err(e) => return code(e),
    };
    let mut acc = direct_loan(bus, route, meta, payload);
    acc ^= commit_code(publish_copy(bus, route, meta, Some(payload)));
    acc ^= receive_copy(bus, route, meta, out);
    acc ^= audit_loan_helpers(bus, route, meta, payload);
    acc ^ finish_loan(bus, route, meta)
}

/// Classic sends and delivery using caller-provided metadata storage.
#[no_mangle]
#[inline(never)]
pub fn audit_copy_cores(bus: &mut Bus, meta: &mut Meta, payload: &[u8], out: &mut [u8], setup: RouteSetup) -> u32 {
    use UTransportCore as Classic;
    let Ok(route) = prepare_classic(bus, meta, setup) else { return 7 };
    let mut acc = settled_code(Classic::send(bus, route, meta, Some(payload)));
    let mark = Classic::classic_drain_mark(bus);
    acc ^= copy_code(Classic::try_receive_classic(bus, route, mark, meta, out));
    acc ^ bus.close_route(route).map_or_else(code, |()| 2)
}

/// Keep the owned handoff temporary off the classic publish call path.
#[no_mangle]
#[inline(never)]
pub fn audit_owned_core(bus: &mut Bus, meta: &mut Meta, payload: &[u8], out: &mut [u8], setup: RouteSetup) -> u32 {
    use UOwnedTransportCore as Owned;
    let mut acc = 0;
    let Ok(route) = prepare_owned(bus, meta, setup) else { return 8 };
    acc ^= audit_handoff(bus, route, meta, payload);
    let mark = Owned::owned_drain_mark(bus);
    acc ^= copy_code(Owned::try_receive_owned(bus, route, mark, meta, out));
    acc ^ bus.close_route(route).map_or_else(code, |()| 4)
}

/// A completed handoff releases its snapshot before receive allocates a new one.
#[inline(never)]
fn audit_handoff(bus: &mut Bus, route: RouteHandle, meta: &Meta, payload: &[u8]) -> u32 {
    use UOwnedTransportCore as Owned;
    let raw = UStatusCode::from_raw(black_box(-42));
    let exposure = if black_box(true) { Exposure::Uncertain } else { Exposure::NotExposed };
    let mut acc = CommitRefused::new(raw, exposure).map_or(0, |err| code(err.status()));
    if let Ok(err) = HandoffRefused::new(raw, exposure, None) {
        acc ^= u32::from(matches!(err.exposure(), Exposure::Uncertain));
    }
    if let Ok(tx) = Owned::reserve_owned(bus, route, Some(payload.len())) {
        if let Err(refused) = Owned::handoff(bus, tx, meta, Some(payload)) {
            acc ^= code(refused.status());
            if let Some(tx) = refused.into_reservation() {
                acc ^= Owned::abort_owned(bus, tx).map_or_else(|e| code(e.status()), |()| 1);
            }
        }
    }
    acc
}

struct Word;
impl USerializedWireCore for Word {
    type Message = u8;
    fn wire_format(&self) -> WireFormatId {
        WireFormatId(9)
    }
    fn encode(&self, message: &u8, out: &mut [u8]) -> Result<usize, UStatusCode> {
        self.write_into(message, out)
    }
    fn decode_into(&self, bytes: &[u8], out: &mut u8) -> Result<(), UStatusCode> {
        *out = self.inspect(bytes)?;
        Ok(())
    }
}
impl USerializedWireLen for Word {
    fn encoded_len(&self, _message: &u8) -> Result<usize, UStatusCode> {
        Ok(1)
    }
}
impl USerializedWireOwned for Word {
    fn decode(&self, bytes: &[u8]) -> Result<u8, UStatusCode> {
        self.inspect(bytes)
    }
}
impl<'a> USerializedWireView<'a> for Word {
    type View = &'a [u8];
    fn wire_format(&self) -> WireFormatId {
        WireFormatId(9)
    }
    fn decode_view(&self, bytes: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        if bytes.is_empty() {
            Err(UStatusCode::from_code(UCode::InvalidArgument))
        } else {
            Ok(bytes)
        }
    }
}
impl UNativeWire for Word {
    type Native = u8;
    fn layout_id(&self) -> u32 {
        4
    }
    fn inspect(&self, bytes: &[u8]) -> Result<u8, UStatusCode> {
        bytes.first().copied().ok_or(UStatusCode::from_code(UCode::InvalidArgument))
    }
    fn write_into(&self, value: &u8, out: &mut [u8]) -> Result<usize, UStatusCode> {
        match out.first_mut() {
            Some(slot) => {
                *slot = *value;
                Ok(1)
            }
            None => Err(UStatusCode::from_code(UCode::OutOfRange)),
        }
    }
}
impl<'a> UNativeWireView<'a> for Word {
    type View = &'a [u8];
    fn layout_id(&self) -> u32 {
        4
    }
    fn inspect_view(&self, bytes: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        if bytes.is_empty() {
            Err(UStatusCode::from_code(UCode::InvalidArgument))
        } else {
            Ok(bytes)
        }
    }
}
struct TinyEnvelope(u8);
impl WireEnvelope for TinyEnvelope {
    fn header_len(&self) -> usize {
        2
    }
    fn payload_align(&self) -> PowerOfTwoAlign {
        match PowerOfTwoAlign::new(4) {
            Some(a) => a,
            None => PowerOfTwoAlign::ONE,
        }
    }
    fn seal_in_place(&mut self, header_slot: &mut [u8], body: &[u8], outer_len: usize) -> Result<(), UStatusCode> {
        if header_slot.len() != 2 {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        }
        self.0 = self.0.wrapping_add(1);
        header_slot[0] = self.0;
        header_slot[1] = (outer_len as u8) ^ body.first().copied().unwrap_or(0);
        Ok(())
    }
}
impl WireEnvelopeVerify for TinyEnvelope {
    fn verify_span(&mut self, bytes: &[u8]) -> Result<VerifiedSpan, UStatusCode> {
        if bytes.len() < 4 {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        }
        Ok(VerifiedSpan::Payload { offset: 4, len: bytes.len() - 4 })
    }
}
struct TinyViewSink(u8);
impl LoanReader for TinyViewSink {
    fn read(&mut self, _meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        let slice = bytes.ok_or(UStatusCode::from_code(UCode::InvalidArgument))?;
        let view = inspect_view_checked(&Word, 4, slice)?;
        self.0 ^= view[0];
        Ok(())
    }
}
struct CompactAttrCodec;
impl USerializedWireCore for CompactAttrCodec {
    type Message = UAttributes<0, 0>;
    fn wire_format(&self) -> WireFormatId {
        WireFormatId(9)
    }
    fn encode(&self, _message: &Self::Message, _out: &mut [u8]) -> Result<usize, UStatusCode> {
        Ok(0)
    }
    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
        let mut view = UAttributesRef::empty();
        if !bytes.is_empty() {
            view.encoding = Some(EncodingId(1));
        }
        out.copy_from_raw_ref(&view)
            .map_err(|_| UStatusCode::from_code(UCode::ResourceExhausted))
    }
}
impl UpNativeLayout for Word {
    const LAYOUT_ID: u32 = 4;
    const SIZE: usize = 12;
    const ALIGN: usize = 4;
    const LITTLE_ENDIAN: bool = true;
    const GENERATION: u32 = 1;
    const INITIALIZED: usize = 9;
}

struct FullWord;
impl UpNativeLayout for FullWord {
    const LAYOUT_ID: u32 = 4;
    const SIZE: usize = 12;
    const ALIGN: usize = 4;
    const LITTLE_ENDIAN: bool = true;
    const GENERATION: u32 = 1;
    const INITIALIZED: usize = 12;
}

#[no_mangle]
#[inline(never)]
pub fn audit_wire(bytes: &[u8], out: &mut [u8], len: usize, align: usize) -> u32 {
    let mut acc = u32::from(layout_admits::<Word>(black_box(len), black_box(align)));
    acc ^= Word.encoded_len(black_box(&5)).map_or_else(code, |n| n as u32);
    acc ^= encode_checked(&Word, black_box(&5), out).map_or_else(code, |n| n as u32);
    acc ^= write_checked(&Word, black_box(&6), out).map_or_else(code, |n| n as u32) << 1;
    let mut decoded = 0u8;
    acc ^= decode_into_checked(&Word, WireFormatId(9), black_box(bytes), &mut decoded)
        .map_or_else(code, |()| u32::from(decoded)) << 2;
    acc ^= Word.decode(black_box(bytes)).map_or_else(code, u32::from) << 3;
    acc ^= decode_view_checked(&Word, WireFormatId(9), black_box(bytes))
        .map_or_else(code, |v| u32::from(v[0])) << 4;
    acc ^= inspect_view_checked(&Word, black_box(4), black_box(bytes))
        .map_or_else(code, |v| u32::from(v[0])) << 5;
    acc ^= check_wire_format(&Word, WireFormatId(9)).map_or_else(code, |()| 1);
    acc ^= check_view_layout(&Word, black_box(4)).map_or_else(code, |()| 2);
    let mut env = TinyEnvelope(black_box(1));
    acc ^= wire_outer_extent(&env, 1).map_or_else(code, |n| n as u32);
    let mut env_buf = [0u8; 8];
    let mut cur = SlotCursor::new();
    if let Ok(res) = cur.reserve_span(&mut env_buf, 2) {
        let _ = cur.align_to(&mut env_buf, env.payload_align());
        if let Ok(body) = cur.write_native_tail(&mut env_buf, &Word, black_box(&7)) {
            if let Ok((hdr, slice, outer)) = cur.split_reserved_and_body(&mut env_buf, res, body) {
                acc ^= u32::from(hdr.len() as u8) ^ u32::from(slice.first().copied().unwrap_or(0)) ^ (outer as u32);
            }
            let _ = cur.backfill(&mut env_buf, res, &[1, 2]);
        }
    }
    let mut ew = EnvelopedWriter::new(&mut env, &Word, black_box(&7));
    acc ^= ew.write_slot(&mut env_buf).map_or_else(code, |n| n);
    let mut enw = EnvelopedNativeWriter::new(&mut env, &Word, black_box(&8));
    acc ^= enw.write_slot(&mut env_buf).map_or_else(code, |n| n);
    let mut ww = WireWriter::new(&Word, black_box(&9));
    acc ^= ww.write(&mut env_buf).map_or_else(code, |n| n);
    let mut sink = TinyViewSink(0);
    let mut meta = FrameMeta::<0, 0>::empty_raw();
    acc ^= meta.decode_attributes_into(&CompactAttrCodec, black_box(bytes), Some(1)).map_or_else(code, |()| 3);
    let meta_ref = meta.as_frame_ref();
    let mut vr = VerifiedReader::new(&mut env, &mut sink);
    acc ^= vr.read_verified(&meta_ref, Some(&env_buf[..5])).map_or_else(code, |()| u32::from(sink.0));
    let mut nat_val = 0u8;
    let mut enr = EnvelopedNativeReader::new(&mut env, &Word, 4, &mut nat_val);
    acc ^= enr.read_native(Some(&env_buf[..5])).map_or_else(code, |()| u32::from(nat_val));
    acc ^= match open_native_view(&mut env, &Word, 4, &env_buf[..5]) {
        Ok(VerifiedView::Value(v)) => u32::from(v.first().copied().unwrap_or(0)),
        Ok(VerifiedView::HeaderOnly(s)) => code(s),
        Err(s) => code(s),
    };
    let mut eir = EnvelopedInPlaceReader::new(&mut env, &Word, &mut decoded);
    acc ^= eir.read_into(&meta_ref, Some(&env_buf[..5])).map_or_else(code, |()| u32::from(decoded));
    let mut wir = WireInPlaceReader::new(&Word, &mut decoded);
    acc ^= wir.read_into(&meta_ref, Some(&env_buf[..1])).map_or_else(code, |()| u32::from(decoded));
    let mut tx_env = TinyEnvelope(2);
    let mut out_buf = [0u8; 8];
    let mut xform = EnvelopedTransform::re_seal(&mut env, &mut tx_env);
    acc ^= xform.apply_slot(Some(&env_buf[..5]), &mut out_buf).map_or_else(code, |n| n);
    let spans = [(0usize, 1usize)];
    let mut san = EnvelopedTransform::re_seal_sanitized(&mut env, &mut tx_env, &spans);
    acc ^= san.apply_slot(Some(&env_buf[..5]), &mut out_buf).map_or_else(code, |n| n);
    let mut strip = EnvelopedTransform::strip(&mut env);
    acc ^= strip.apply_slot(Some(&env_buf[..5]), &mut out_buf).map_or_else(code, |n| n);
    let mut prot = EnvelopedTransform::protect(&mut tx_env);
    acc ^= prot.apply_slot(Some(&env_buf[..1]), &mut out_buf).map_or_else(code, |n| n);
    let mut no_env = NoEnvelope;
    acc ^= no_env.verify_span(&env_buf[..1]).map_or_else(code, |_| 1);
    acc ^ inspect_checked(&Word, black_box(4), bytes).map_or_else(code, u32::from)
}

struct MiniPort<const MTU: usize> {
    origin: TransportOrigin,
    route: RouteHandle,
    rx_meta: FrameMeta<0, 0>,
    tx_meta: FrameMeta<0, 0>,
    rx_buf: [u8; MTU],
    tx_buf: [u8; MTU],
    rx_len: u32,
    tx_cap: u32,
}

impl<const MTU: usize> MiniPort<MTU> {
    fn new(origin: TransportOrigin) -> Self {
        Self {
            origin,
            route: RouteHandle::new(origin, 0, 1),
            rx_meta: FrameMeta::empty_raw(),
            tx_meta: FrameMeta::empty_raw(),
            rx_buf: [0u8; MTU],
            tx_buf: [0u8; MTU],
            rx_len: 0,
            tx_cap: 0,
        }
    }
}

impl<const MTU: usize> UZeroCopyTransportCore<0, 0> for MiniPort<MTU> {
    fn prepare_loan_route(&mut self, _meta: &FrameMeta<0, 0>, _setup: RouteSetup) -> Result<RouteHandle, UStatusCode> {
        Ok(self.route)
    }
    fn close_route(&mut self, _route: RouteHandle) -> Result<(), UStatusCode> {
        Ok(())
    }
    fn admission(&self, _route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        Ok(AdmissionPath::DirectTrustedSealed)
    }
    fn reserve_loan(&mut self, _route: RouteHandle, meta: &FrameMeta<0, 0>) -> Result<TxReservation, UStatusCode> {
        let cap = meta.payload_len().unwrap_or(0);
        if (cap as usize) > MTU {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        let _ = self.tx_meta.copy_from_raw_ref(&meta.attributes().as_attributes_ref(), Some(cap as usize), meta.wire_format());
        self.tx_cap = cap;
        Ok(TxReservation::issue(self.origin, 1, 1, cap))
    }
    fn slot_mut(&mut self, _reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        self.tx_buf.get_mut(..self.tx_cap as usize).ok_or(UStatusCode::from_code(UCode::Internal))
    }
    fn commit_loan(&mut self, _reservation: TxReservation, written: Option<u32>) -> Result<(), CommitRefused> {
        let n = written.unwrap_or(0);
        if (n as usize) <= MTU {
            if let (Some(dst), Some(src)) = (self.rx_buf.get_mut(..n as usize), self.tx_buf.get(..n as usize)) {
                dst.copy_from_slice(src);
            }
            let _ = self.rx_meta.copy_from_raw_ref(&self.tx_meta.attributes().as_attributes_ref(), Some(n as usize), self.tx_meta.wire_format());
            self.rx_len = n;
        }
        Ok(())
    }
    fn abort_loan(&mut self, _reservation: TxReservation) -> Result<(), CommitRefused> {
        self.tx_buf.fill(0);
        Ok(())
    }
    fn loan_drain_mark(&self) -> DrainMark {
        DrainMark(u64::MAX)
    }
    fn try_receive_loan(&mut self, _route: RouteHandle, _mark: DrainMark) -> Result<RxPoll, UStatusCode> {
        if self.rx_len == 0 {
            Ok(RxPoll::Empty)
        } else {
            Ok(RxPoll::Frame(RxLease::issue(self.origin, 0, 1)))
        }
    }
    fn view(&self, _loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        Ok(self.rx_buf.get(..self.rx_len as usize))
    }
    fn lease_meta(&self, _loan: &RxLease) -> Result<&FrameMeta<0, 0>, UStatusCode> {
        Ok(&self.rx_meta)
    }
    fn return_loan(&mut self, _loan: RxLease) -> Result<(), ReturnRefused> {
        self.rx_len = 0;
        Ok(())
    }
    fn service(&mut self, _work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        Ok(ServiceReport { completed: 0, faulted: 0, more_work: false })
    }
}

impl<const MTU: usize> UZeroCopyTransformCore<0, 0> for MiniPort<MTU> {
    fn transform_into<X: LoanTransform>(&mut self, _rx: &RxLease, _tx: &TxReservation, op: &mut X) -> Result<u32, UStatusCode> {
        let input = self.rx_buf.get(..self.rx_len as usize);
        let output = self.tx_buf.get_mut(..self.tx_cap as usize).ok_or(UStatusCode::from_code(UCode::Internal))?;
        let rx_ref = self.rx_meta.as_frame_ref();
        op.apply(&rx_ref, input, output)
    }
}

impl<const MTU: usize> UZeroCopyDisjointSlots for MiniPort<MTU> {
    fn disjoint_slots_mut(&mut self, _rx: &RxLease, _tx: &TxReservation) -> Result<(&mut [u8], &[u8], bool), UStatusCode> {
        let input = self.rx_buf.get(..self.rx_len as usize).ok_or(UStatusCode::from_code(UCode::Internal))?;
        let output = self.tx_buf.get_mut(..self.tx_cap as usize).ok_or(UStatusCode::from_code(UCode::Internal))?;
        Ok((output, input, true))
    }
}

struct MiniCopyTransform;

impl LoanTransform for MiniCopyTransform {
    fn apply(&mut self, _rx_meta: &FrameMetaRef<'_>, input: Option<&[u8]>, output: &mut [u8]) -> Result<u32, UStatusCode> {
        let Some(src) = input else {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        };
        let Some(dst) = output.get_mut(..src.len()) else {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        };
        dst.copy_from_slice(src);
        Ok(src.len() as u32)
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_bridge_and_scoped(seed: u32) -> u32 {
    static TOPIC: UUri = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 0x8001);
    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0x8000_0000_0000_0000 | u64::from(seed));
    let hdr = UAttributesRef {
        id: Some(id),
        kind: Some(UMessageType::Publish),
        source: Some(&TOPIC),
        encoding: Some(EncodingId(1)),
        ..UAttributesRef::empty()
    };
    let Ok(meta) = FrameMeta::<0, 0>::for_len(&hdr, Some(8), WireFormatId(9)) else {
        return 1;
    };
    let Ok(setup) = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 4, 8) else {
        return 2;
    };
    let mut rx_port = MiniPort::<8>::new(TransportOrigin(1));
    let mut tx_port = MiniPort::<16>::new(TransportOrigin(2));
    let (Ok(r_in), Ok(r_out)) = (
        rx_port.prepare_loan_route(&meta, setup),
        tx_port.prepare_loan_route(&meta, setup),
    ) else {
        return 3;
    };
    let mut acc = 0u32;
    let mut env_a = TinyEnvelope(1);
    let mut env_b = TinyEnvelope(2);
    let mut ew = EnvelopedWriter::new(&mut env_a, &Word, black_box(&7));
    if ew.publish_on(&mut rx_port, r_in, &meta).is_ok() {
        let mut xform = EnvelopedTransform::re_seal(&mut env_a, &mut env_b);
        if let Ok(TransformOutcome::Transformed(n)) = xform.receive_and_transform_on(
            &mut rx_port,
            r_in,
            DrainMark(u64::MAX),
            r_in,
            &meta,
        ) {
            acc ^= n;
        }
        let mut copy_op = MiniCopyTransform;
        if let Ok(TransformOutcome::Transformed(n)) = receive_and_transform_with(
            &mut rx_port,
            r_in,
            DrainMark(u64::MAX),
            r_in,
            &meta,
            &mut copy_op,
        ) {
            acc ^= n << 2;
        }
        if let Ok(RxPoll::Frame(rx_lease)) = rx_port.try_receive_loan(r_in, DrainMark(u64::MAX)) {
            if let Ok(tx_res) = tx_port.reserve_loan(r_out, &meta) {
                let mut xform2 = EnvelopedTransform::re_seal(&mut env_b, &mut env_a);
                if let Ok(n) = xform2.bridge_on(&mut rx_port, rx_lease, &mut tx_port, tx_res, true) {
                    acc ^= n << 4;
                }
            } else {
                let _ = rx_port.return_loan(rx_lease);
            }
        }
        if publish_with(&mut rx_port, r_in, &meta, &mut SliceWriter(&[1, 2])).is_ok() {
            if let Ok(RxPoll::Frame(rx_lease)) = rx_port.try_receive_loan(r_in, DrainMark(u64::MAX)) {
                if let Ok(tx_res) = tx_port.reserve_loan(r_out, &meta) {
                    if let Ok(n) = bridge_with(&mut rx_port, rx_lease, &mut tx_port, tx_res, true, &mut copy_op) {
                        acc ^= n << 8;
                    }
                } else {
                    let _ = rx_port.return_loan(rx_lease);
                }
            }
        }
    }
    acc
}

/// Builds one frame in its caller's storage, so its stack is not held by the
/// operations that follow.
#[inline(never)]
fn make_frame(header: &UAttributesRef<'_>, len: usize, out: &mut Option<Meta>) {
    *out = Meta::for_len(header, Some(len), WireFormatId(3)).ok();
}

#[inline(never)]
fn audit_transports(header: &UAttributesRef<'_>, payload: &[u8]) {
    static ROUTE: RouteHandle = RouteHandle::new(TransportOrigin(1), 0, 0);
    let forged = (TxReservation::issue(TransportOrigin(2), 0, 0, 4), RxLease::issue(TransportOrigin(1), 0, 0));
    black_box(audit_lease(black_box(ROUTE), black_box(4), black_box(&forged.0), black_box(&forged.1)));
    black_box(audit_setup(black_box(8), black_box(Some(4)), black_box(2), black_box(7)));
    black_box(audit_describe(header, black_box(Some(payload)), black_box(Some(4)), black_box(3)));
    black_box(audit_wire(black_box(payload), black_box(&mut [0; 4]), black_box(16), black_box(8)));
    let mut meta = None;
    make_frame(header, payload.len(), &mut meta);
    if let Some(meta) = &meta {
        let mut other = None;
        black_box(audit_frame(meta, black_box(Some(4)), &mut other));
    }
    black_box(audit_new_bus(black_box(1)));
}

// Let the constructor's temporaries go out of scope before the transport calls.
#[inline(never)]
fn make_bus(origin: TransportOrigin) -> Bus {
    Bus::new(origin)
}

fn route_header(id: UUID) -> UAttributesRef<'static> {
    static TOPIC: UUri = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 0x8001);
    UAttributesRef {
        id: Some(id),
        kind: Some(UMessageType::Publish),
        source: Some(black_box(&TOPIC)),
        traceparent: Some(black_box(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")),
        encoding: Some(EncodingId(1)),
        ..UAttributesRef::empty()
    }
}

// Discard the borrowed header before the bus starts using its owned frame.
#[inline(never)]
fn route_frame(id: UUID, len: usize, out: &mut Option<Meta>) {
    make_frame(black_box(&route_header(id)), len, out);
}

#[inline(never)]
fn audit_bus_snapshot(bus: &mut Bus) -> u32 {
    let snap: LoopbackSnapshot = black_box(bus.snapshot());
    let mut acc = u32::from(snap.peak_in_use) ^ snap.reserve_exhausted ^ snap.frames_discarded;
    acc ^= u32::from(snap.compact_8b()[0]) ^ u32::from(snap.to_le_bytes()[0]);
    bus.reset_peaks();
    acc
}

#[inline(never)]
fn exercise_bus(high: u64, low: u64, payload: &[u8]) -> u32 {
    let mut input = None;
    route_frame(UUID::from_words(high, low), payload.len(), &mut input);
    let Some(meta) = &mut input else { return 9 };
    let mut bus = make_bus(black_box(TransportOrigin(9)));
    let mut out = [0; 32];
    let Ok(setup) = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 32)
        else { return 10 };
    let mut acc = black_box(zero_copy_steps(&mut bus, meta, payload, &mut out, black_box(setup)));
    acc ^= black_box(audit_bus_snapshot(&mut bus));
    acc ^= black_box(bus.free_slots() as u32) ^ black_box(bus.loan_drain_mark().0 as u32);
    acc = acc.rotate_left(5) ^ black_box(audit_copy_cores(&mut bus, meta, payload, &mut out, black_box(setup)));
    acc = acc.rotate_left(5) ^ black_box(audit_owned_core(&mut bus, meta, payload, &mut out, black_box(setup)));
    acc ^= bus.free_slots() as u32 ^ UTransportCore::classic_drain_mark(&bus).0 as u32;
    bus.clear_all();
    acc ^ u32::from(black_box(&out)[0]) ^ meta.attributes().id().map_or(0, |id| id.lsb() as u32) ^ bus.free_slots() as u32
}

/// `Loopback::new` at a small compact profile.
#[no_mangle]
#[inline(never)]
pub fn audit_new_bus(origin: u32) -> usize {
    black_box(CompactBus::<1, 8>::new(TransportOrigin(origin))).free_slots()
}

/// Entry points taking an opaque u32 seed keep distinct stack paths in the linked image.
#[no_mangle]
#[inline(never)]
pub fn audit_owned(seed: u32) -> u32 {
    let view = UAttributesRef::empty().with_ttl(seed).with_token(black_box(b"bearer"));
    owned_from(black_box(&view), black_box(&view), black_box(false))
}

#[no_mangle]
#[inline(never)]
pub fn audit_small(seed: u32) -> u32 {
    let view = UAttributesRef::empty().with_ttl(seed).with_token(black_box(b"short"));
    small_from(black_box(&view))
}

#[no_mangle]
#[inline(never)]
pub fn audit_zero_copy(seed: u32) -> u32 {
    let low = 0x8000_0000_0000_0000 | u64::from(seed);
    exercise_bus(black_box(0x0189_c7a6_8a3c_7123), low, black_box(b"dma!"))
}

#[no_mangle]
#[inline(never)]
pub fn audit_builders<'a>(view: UAttributesRef<'a>, token: &'a [u8], trace: &'a [u8], raw: u32) -> u32 {
    let built = view
        .with_priority(black_box(UPriority::CS4))
        .with_ttl(black_box(raw))
        .with_encoding(black_box(EncodingId(raw as u16)))
        .with_traceparent(black_box(trace))
        .with_token(black_box(token))
        .with_permission_level(black_box(raw))
        .with_commstatus(black_box(UStatusCode::from_raw(raw as i32)));
    audit_validate(black_box(&built), black_box(true), black_box(false))
}

fn dimensions<const S: usize, const M: usize, const T: usize, const P: usize>(
    _: Option<&Loopback<S, M, T, P>>,
) -> CapacityProfile {
    CapacityProfile {
        token: T as u32, trace: P as u32, slots: S as u32, slot_bytes: M as u32,
        listeners: 0, waiters: 0, stack_bytes: 4096,
    }
}

#[inline(never)]
fn platform_ops(seed: u32) -> u64 {
    use up_core::platform as pal;
    let target = black_box(pal::TargetProfile::HOST);
    let width = target.width;
    let order = pal::Endian::from_little_endian(black_box(target.endian.is_little()));
    let mut acc = width.address_max() ^ width.object_max() ^ width.alignment_max() ^ u64::from(width.bits());
    let at = pal::u32_to_usize(black_box(seed));
    let n = black_box(pal::usize_to_u64(at));
    acc ^= u64::from(pal::extent_fits(width, n, black_box(16)));
    acc ^= u64::from(pal::usize_to_u32(black_box(at)).unwrap_or(0));
    acc ^= pal::u64_to_usize(n).unwrap_or(0) as u64;
    let mut buf = [0u8; 16];
    acc ^= u64::from(pal::write_u16(order, black_box(&mut buf), at, seed as u16));
    acc ^= u64::from(pal::read_u16(order, black_box(&buf), at).unwrap_or(0));
    acc ^= u64::from(pal::write_u32(order, black_box(&mut buf), at, seed));
    acc ^= u64::from(pal::read_u32(order, black_box(&buf), at).unwrap_or(0));
    acc ^= u64::from(pal::write_u48(order, black_box(&mut buf), at, n));
    acc ^= pal::read_u48(order, black_box(&buf), at).unwrap_or(0);
    acc ^= u64::from(pal::write_u64(order, black_box(&mut buf), at, n));
    acc ^= pal::read_u64(order, black_box(&buf), at).unwrap_or(0);
    if let Some(a) = pal::PowerOfTwoAlign::new(black_box(seed)) {
        acc ^= u64::from(a.bytes()) ^ u64::from(a.sum_is_aligned_u64(n, black_box(3)));
        acc ^= a.round_up_u64(n).unwrap_or(0) ^ a.round_up_usize(at).unwrap_or(0) as u64;
        if let Some(d) = pal::NativeAbiDescriptor::from_layout::<FullWord>(target, black_box(Some(n))) {
            let local = black_box(d);
            acc ^= u64::from(local.admits_on(target, n, a, black_box(a)));
            acc ^= u64::from(local.agrees(black_box(&d)));
        }
    }
    acc
}

#[no_mangle]
#[inline(never)]
pub fn audit_platform(seed: u32) -> u32 {
    let target = black_box(up_core::platform::TargetProfile::HOST);
    let profile = dimensions(None::<&EcuBus<2, 32>>);
    let mut bad = profile;
    bad.stack_bytes = 0;
    let fit = u32::from(black_box(profile).fits_on(target))
        ^ (u32::from(black_box(bad).fits_on(target)) << 1);
    let observed = platform_ops(seed);
    observed as u32 ^ (observed >> 32) as u32 ^ fit
}

/// Minimal ref-only zero-copy TX port modeling SHM/DMA/wire transports that encode
/// `&FrameMetaRef<'_>` directly without materializing `StandardFrame` or `LargeTokenFrame`.
struct RefTxPort {
    origin: TransportOrigin,
    slot: [u8; 32],
    last_token_len: u32,
}

impl RefTxPort {
    fn new(origin: TransportOrigin) -> Self {
        Self {
            origin,
            slot: [0; 32],
            last_token_len: 0,
        }
    }
}

impl UZeroCopyRefSubmit for RefTxPort {
    fn prepare_loan_route_ref(
        &mut self,
        metadata: &FrameMetaRef<'_>,
        _setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.last_token_len = metadata.attributes().token.map_or(0, |t| t.len() as u32);
        Ok(RouteHandle::new(self.origin, 0, 0))
    }

    fn reserve_loan_ref(
        &mut self,
        _route: RouteHandle,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<TxReservation, UStatusCode> {
        metadata.validate_for_send()?;
        let cap = metadata.payload_len().unwrap_or(0);
        if cap as usize > self.slot.len() {
            return Err(UStatusCode::from_code(UCode::InvalidArgument));
        }
        self.last_token_len = metadata.attributes().token.map_or(0, |t| t.len() as u32);
        Ok(TxReservation::issue(self.origin, 0, 1, cap))
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> UZeroCopyTransportCore<TOKEN_CAP, TRACE_CAP>
    for RefTxPort
{
    fn prepare_loan_route(
        &mut self,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        self.prepare_loan_route_ref(&metadata.as_frame_ref(), setup)
    }
    fn close_route(&mut self, _route: RouteHandle) -> Result<(), UStatusCode> {
        Ok(())
    }
    fn admission(&self, _route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        Ok(AdmissionPath::DirectTrustedSealed)
    }
    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Result<TxReservation, UStatusCode> {
        self.reserve_loan_ref(route, &metadata.as_frame_ref())
    }
    fn slot_mut(&mut self, reservation: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        self.slot
            .get_mut(..reservation.capacity() as usize)
            .ok_or(UStatusCode::from_code(UCode::OutOfRange))
    }
    fn commit_loan(
        &mut self,
        _reservation: TxReservation,
        _written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        Ok(())
    }
    fn abort_loan(&mut self, _reservation: TxReservation) -> Result<(), CommitRefused> {
        Ok(())
    }
    fn loan_drain_mark(&self) -> DrainMark {
        DrainMark(0)
    }
    fn try_receive_loan(
        &mut self,
        _route: RouteHandle,
        _mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode> {
        Ok(RxPoll::Empty)
    }
    fn view(&self, _loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        Err(UStatusCode::from_code(UCode::FailedPrecondition))
    }
    fn lease_meta(&self, _loan: &RxLease) -> Result<&FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode> {
        Err(UStatusCode::from_code(UCode::FailedPrecondition))
    }
    fn return_loan(&mut self, loan: RxLease) -> Result<(), ReturnRefused> {
        Err(ReturnRefused::rejected(self.origin, loan))
    }
    fn service(&mut self, _work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        Ok(ServiceReport {
            completed: 0,
            faulted: 0,
            more_work: false,
        })
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_standard_ref_tx(token: &[u8], payload: &[u8]) -> u32 {
    static REPLY: UUri =
        UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 0);
    static METHOD: UUri =
        UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 7);
    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012);
    let hdr = UAttributesRef {
        kind: Some(UMessageType::Request),
        id: Some(id),
        source: Some(black_box(&REPLY)),
        sink: Some(black_box(&METHOD)),
        priority: 5,
        ttl: 500,
        token: Some(black_box(token)),
        encoding: Some(EncodingId(1)),
        ..UAttributesRef::empty()
    };
    let Ok(meta) = FrameMetaRef::describe(black_box(&hdr), Some(black_box(payload)), WireFormatId(1))
    else {
        return 1;
    };
    let Ok(setup) = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::SendOnly, 8, 32)
    else {
        return 2;
    };
    let mut port = RefTxPort::new(TransportOrigin(5));
    let Ok(route) = port.prepare_loan_route_ref(&meta, setup) else {
        return 3;
    };
    let mut writer = SliceWriter(payload);
    let r_std = publish_ref_with::<RefTxPort, SliceWriter<'_>, { Standard::TOKEN_CAP }, { Standard::TRACE_CAP }>(
        &mut port, route, &meta, &mut writer,
    );
    let mut writer2 = SliceWriter(payload);
    let r_large = publish_ref_with::<RefTxPort, SliceWriter<'_>, { LargeTokenProfile::TOKEN_CAP }, { LargeTokenProfile::TRACE_CAP }>(
        &mut port, route, &meta, &mut writer2,
    );
    let mut rp = RoutePort::<RefTxPort, { Standard::TOKEN_CAP }, { Standard::TRACE_CAP }>::new(&mut port, route);
    let mut writer3 = SliceWriter(payload);
    let r_rp = rp.publish_ref_with(&meta, &mut writer3);
    let route_idx = rp.route().index();
    let drain = rp.drain_mark().0 as u32;
    port.last_token_len
        ^ u32::from(r_std.is_ok())
        ^ (u32::from(r_large.is_ok()) << 1)
        ^ (u32::from(r_rp.is_ok()) << 2)
        ^ route_idx
        ^ drain
        ^ u32::from(meta == black_box(&meta).clone())
}

#[no_mangle]
#[inline(never)]
pub fn audit_profiles_and_widening(seed: u32) -> u32 {
    let header = UAttributesRef::empty().with_ttl(seed);
    let mut acc = capacity_profile::<Ecu>(2, 64, 0, 0, 4096).map_or(0, |p| p.token ^ p.trace);
    acc ^= Standard::MAX_FRAME_META_BYTES as u32 ^ u32::from(Compact::STACK_SAFE_BY_VALUE);
    let mut compact_attrs = CompactAttributes::empty_raw();
    let mut traced_attrs = TracedAttributes::empty_raw();
    if let Err(err) = compact_attrs.copy_from_ref_budget(black_box(&header)) {
        acc ^= code(err.to_status_code()) ^ u32::from(matches!(err.to_attributes_error(), UAttributesError::TokenTooLong));
    }
    widen_attributes_into::<Compact, Traced>(&compact_attrs, &mut traced_attrs);
    traced_attrs.widen_from(&compact_attrs);
    let mut compact_frame = CompactFrame::empty_raw();
    let mut traced_frame = TracedFrame::empty_raw();
    if let Ok(mref) = FrameMetaRef::for_len(black_box(&header), Some(4), WireFormatId(1)) {
        let _ = compact_frame.copy_from_meta_ref(&mref);
        acc ^= u32::from(mref.describes(Some(b"abcd")));
    }
    let _ = compact_frame.init_validated(black_box(&header), Some(4), WireFormatId(1));
    widen_frame_into::<Compact, Traced>(&compact_frame, &mut traced_frame);
    traced_frame.widen_from(&compact_frame);
    acc ^ traced_frame.payload_len().unwrap_or(0)
}

#[inline(never)]
fn split_tx_rx_steps(
    bus: &mut Bus,
    meta: &FrameMetaRef<'_>,
    setup: RouteSetup,
    payload: &[u8],
) -> u32 {
    let Ok(bidi): Result<BidiRoute, UStatusCode> = prepare_bidi_route(bus, meta, setup) else {
        return 3;
    };
    let (tx_route, rx_route): (TxRoute, RxRoute) = bidi.split();
    let mut writer = SliceWriter(payload);
    let mut acc = u32::from(publish_tx_with(bus, tx_route, meta, &mut writer).is_ok());
    if let Ok(tx) = UZeroCopyTx::reserve_tx_ref(bus, tx_route, meta) {
        acc ^= u32::from(write_tx_at(bus, &tx, 0, payload).is_ok()) << 1;
        acc ^= commit_code(UZeroCopyTx::commit_tx(bus, tx, Some(payload.len() as u32))) << 2;
    }
    let mark = UZeroCopyRx::rx_drain_mark(bus);
    let mut reader = ByteSum(0);
    acc ^= match receive_rx_with(bus, rx_route, mark, &mut reader) {
        Ok(ReceiveOutcome::Frame) => reader.0,
        _ => 7,
    };
    if let Ok(RxPoll::Frame(rx)) = UZeroCopyRx::try_receive_rx(bus, rx_route, mark) {
        acc ^= UZeroCopyRx::rx_meta_ref(bus, &rx).map_or_else(code, |m| m.payload_len().unwrap_or(0));
        acc ^= UZeroCopyRx::return_rx(bus, rx).map_or_else(|e| code(e.status()), |()| 1);
    }
    acc ^ u32::from(bidi.tx() == tx_route) ^ u32::from(bidi.rx() == rx_route)
}

#[no_mangle]
#[inline(never)]
pub fn audit_split_tx_rx(seed: u32) -> u32 {
    let id = UUID::from_words(0x0189_c7a6_8a3c_7123, 0x8000_0000_0000_0000 | u64::from(seed));
    let hdr = route_header(id);
    let payload = black_box(b"split!");
    let Ok(meta) = FrameMetaRef::describe(black_box(&hdr), Some(payload), WireFormatId(3)) else {
        return 1;
    };
    let Ok(setup) = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 32)
    else {
        return 2;
    };
    let mut bus = make_bus(black_box(TransportOrigin(11)));
    split_tx_rx_steps(&mut bus, &meta, setup, payload)
}

struct BssCell<T>(core::cell::UnsafeCell<T>);
// SAFETY: Bare-metal ELF audit executes single-threaded under `_start` (`uvh_audit_entry`).
unsafe impl<T> Sync for BssCell<T> {}

static ECU_TELEMETRY: BssCell<FaultTelemetry<FaultEntry, 8>> =
    BssCell(core::cell::UnsafeCell::new(FaultTelemetry::EMPTY));
static COMPACT_TELEMETRY: BssCell<CompactFaultTelemetry<16>> =
    BssCell(core::cell::UnsafeCell::new(CompactFaultTelemetry::EMPTY));

#[inline]
fn batch_step_plain(count: u32, raw: i32) -> u32 {
    let mut acc = 0u32;
    let mut idx = 0u32;
    while idx < count {
        let nz = NonZeroStatusCode::from_status_or_internal(UStatusCode::from_raw(
            raw.wrapping_add(idx as i32),
        ));
        let fc = nz.fault_code();
        acc = acc.wrapping_add(fc.to_u32());
        idx = idx.wrapping_add(1);
    }
    acc
}

#[inline]
fn batch_step_with<O: FaultObserver>(count: u32, raw: i32, obs: &mut O) -> u32 {
    let mut acc = 0u32;
    let mut idx = 0u32;
    while idx < count {
        let nz = NonZeroStatusCode::from_status_or_internal(UStatusCode::from_raw(
            raw.wrapping_add(idx as i32),
        ));
        let fc = nz.fault_code();
        obs.on_fault(MonoMs::from_millis(u64::from(idx)), fc, idx);
        acc = acc.wrapping_add(fc.to_u32());
        idx = idx.wrapping_add(1);
    }
    acc
}

#[no_mangle]
#[inline(never)]
pub fn audit_batch_plain(count: u32, raw: i32) -> u32 {
    batch_step_plain(count, raw)
}

#[no_mangle]
#[inline(never)]
pub fn audit_batch_noop(count: u32, raw: i32) -> u32 {
    let mut obs = NoopObserver;
    batch_step_with(count, raw, &mut obs)
}

fn probe_question_mark(raw: u8) -> Result<(), NonZeroStatusCode> {
    if raw == 1 {
        let _ = hex::decode_nibble(b'z')?;
    } else if raw == 2 {
        let _ = UUID::parse_hyphenated(b"short")?;
    } else if raw == 3 {
        let _ = UUri::parse(b"bad")?;
    } else if raw == 4 {
        let _ = TokenBuf::<2>::from_bytes(b"too-long")?;
    } else if raw == 5 {
        UAttributesRef::empty().validate(false)?;
    } else if raw == 6 {
        Err(RefusalCode::UNAVAILABLE)?;
    }
    Ok(())
}

#[no_mangle]
#[inline(never)]
pub fn audit_diag(raw: i32, step: u8) -> u32 {
    let nz = NonZeroStatusCode::from_status_or_internal(UStatusCode::from_raw(black_box(raw)));
    let settled = SettledCommitError::from_nonzero(nz, Exposure::Uncertain);
    let mut acc = u32::from(settled.is_safe_to_retry())
        ^ u32::from(settled.fault_class() == FaultClass::Integrity);
    let fc = settled.fault_code();
    let (dtc, flags) = fc.to_uds_dtc();
    acc ^= fc.to_u32() ^ u32::from(dtc[0]) ^ u32::from(flags) ^ u32::from(fc.to_le_bytes()[0]);
    if let Err(err) = probe_question_mark(black_box(step)) {
        acc ^= err.fault_code().to_u32();
    }
    acc ^= audit_batch_plain(black_box(4), black_box(raw));
    acc ^= audit_batch_noop(black_box(4), black_box(raw));
    // SAFETY: Single-threaded bare-metal audit entry exclusively accesses these `.bss` statics.
    unsafe {
        let tel = &mut *ECU_TELEMETRY.0.get();
        tel.record(MonoMs::from_millis(u64::from(step)), fc, u32::from(step));
        acc ^= batch_step_with(black_box(2), black_box(raw), tel);
        if let Some(entry) = tel.ring.entry_from_oldest(0) {
            acc ^= entry.to_le_bytes()[0] as u32 ^ entry.code.to_u32();
        }
        acc ^= u32::from(tel.counters.to_le_bytes()[0]);
        let compact = &mut *COMPACT_TELEMETRY.0.get();
        compact.record_compact(MonoMs::from_millis(u64::from(step)), FaultCode::ttl_expired());
        if let Some(entry) = compact.ring.entry_from_newest(0) {
            acc ^= entry.to_le_bytes()[0] as u32;
        }
    }
    acc
}

/// Entry driven by the harness runtime; black_box keeps every probe live.
pub fn uvh_audit_entry() {
    black_box(audit_owned(black_box(1)));
    black_box(audit_small(black_box(1)));
    black_box(audit_zero_copy(black_box(1)));
    black_box(audit_platform(black_box(1)));
    audit_primitives();
    audit_attributes(
        UUID::from_words(black_box(0x0189_c7a6_8a3c_7123), black_box(0xb456_789a_bcde_f012)),
        black_box(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
        black_box(b"bearer"),
    );
    audit_routes();
    let low = black_box(0xb456_789a_bcde_f012);
    black_box(exercise_bus(black_box(0x0189_c7a6_8a3c_7123), low, black_box(b"dma!")));
    black_box(exercise_bus(black_box(0x16000), low, black_box(b"dma!")));
    black_box(audit_realistic_ecu_loop(black_box(9)));
}

// Keep scratch buffers for scalar probes out of the transport call paths.
#[inline(never)]
fn audit_primitives() {
    let mut out = [0u8; 16];
    let d: &[&[u8]] = &[b"a", b"", b"end"];
    let changed: &[&[u8]] = &[b"a", b"", b"enX"];
    black_box(audit_code(black_box(7)));
    black_box(audit_diag(black_box(14), black_box(4)));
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
    let seed_bytes = [0x02, 0xA5, 0xF0, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF1];
    black_box(audit_time_and_safety_id(
        black_box(1000),
        black_box(500),
        black_box(100),
        black_box(&seed_bytes),
    ));
    black_box(audit_uri(black_box(b"up://vcu.my_vin/AA/1/1/8001"), black_box(b"//*/FFFF/FFFF/FF/8001")));
    black_box(audit_uri(black_box(b"//VCU/AA/1/1/8001"), black_box(b"")));
    black_box(audit_authority(black_box(&[0xff]), black_box(1), black_box(0), black_box(1), black_box(0)));
    black_box(audit_uri_str(black_box("up:/AA/1/1/0"), black_box("vcu.my_vin")));
    black_box(audit_authority(black_box(b"[2001:db8::7]"), black_box(0xAA), black_box(1), black_box(2), black_box(0x8001)));
    black_box(audit_kinds(black_box(5), black_box(0xF000)));
    black_box(audit_text(black_box(b"bearer")));
    let mut uri_buf = [0u8; 32];
    let mut uuid_buf = [0u8; 36];
    black_box(audit_value_types(
        black_box(1_700_000_000_000),
        black_box(&mut uri_buf),
        black_box(&mut uuid_buf),
    ));
    black_box(audit_standard_ref_tx(black_box(b"bearer-jwt"), black_box(b"dma!")));
    black_box(audit_profiles_and_widening(black_box(1)));
    black_box(audit_split_tx_rx(black_box(1)));
    black_box(audit_bridge_and_scoped(black_box(1)));
}

static BSS_COMPACT_EP: BssCell<McuEndpoint<CompactBus<4, 32>, 0, 0>> =
    BssCell(core::cell::UnsafeCell::new(McuEndpoint {
        transport: CompactBus::<4, 32>::EMPTY,
        issuer: UuidIssuer::EMPTY,
    }));
static BSS_ECU_EP: BssCell<McuEndpoint<EcuBus<4, 32>, 512, 128>> =
    BssCell(core::cell::UnsafeCell::new(McuEndpoint {
        transport: EcuBus::<4, 32>::EMPTY,
        issuer: UuidIssuer::EMPTY,
    }));
static BSS_STANDARD_EP: BssCell<McuEndpoint<StandardBus<2, 32>, 2048, 128>> =
    BssCell(core::cell::UnsafeCell::new(McuEndpoint {
        transport: StandardBus::<2, 32>::EMPTY,
        issuer: UuidIssuer::EMPTY,
    }));
static BSS_LARGE_TOKEN_EP: BssCell<McuEndpoint<LargeTokenBus<2, 32>, 4096, 128>> =
    BssCell(core::cell::UnsafeCell::new(McuEndpoint {
        transport: LargeTokenBus::<2, 32>::EMPTY,
        issuer: UuidIssuer::EMPTY,
    }));

static MCU_TOPIC_URI: UUri =
    UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 0x8001);
static MCU_METHOD_URI: UUri =
    UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AB, 1), 1, 0x0001);
static MCU_REPLY_URI: UUri =
    UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10AC, 1), 1, 0x0000);

#[inline(never)]
fn audit_mcu_pubsub_step<const S: usize, const T: usize, const R: usize>(
    ep: &mut McuEndpoint<Loopback<S, 32, T, R>, T, R>,
    setup: RouteSetup,
    seed: u32,
) -> u32 {
    let Ok(topic) = TopicAddress::local(&MCU_TOPIC_URI) else {
        return 1;
    };
    let Ok(pub_h) = ep.open_publisher(topic, EncodingId(1), WireFormatId(1), setup) else {
        return 2;
    };
    let sub_h = Subscriber::from_route(pub_h.route(), Some(EncodingId(1)), WireFormatId(1));
    let mut acc = 0u32;
    let payload = [seed as u8, (seed >> 8) as u8, 0x5A, 0xA5];
    let opts = SendOpts::new()
        .with_ttl(TtlMs::MS_100)
        .with_priority(UPriority::CS2);
    let stamp0 = (
        EpochMs::from_millis(1_000),
        Entropy62::from_u64_masked(u64::from(seed)),
    );
    if ep.send_bytes_opts(pub_h, stamp0, opts, &payload).is_ok() {
        let mut rx_buf = [0u8; 8];
        let mark = ep.drain_mark();
        if let Ok(RxBytesOutcome::Frame(hdr)) = ep.receive_into(sub_h, mark, &mut rx_buf) {
            acc ^= hdr.ttl() ^ hdr.payload_len().unwrap_or(0) ^ u32::from(rx_buf[0]);
            acc ^= u32::from(hdr.is_expired_at(EpochMs::from_millis(1_010)));
        }
    }
    let stamp1 = (
        EpochMs::from_millis(1_001),
        Entropy62::from_u64_masked(u64::from(seed) ^ 1),
    );
    let _ = ep.send_empty(pub_h, stamp1);
    let _ = ep.transport_mut().close_route(pub_h.route());
    // First-order wire publish + receive (`Word` codec, format 9).
    if let Ok(wpub) = ep.open_publisher(topic, EncodingId(1), WireFormatId(9), setup) {
        let wsub = Subscriber::from_route(wpub.route(), Some(EncodingId(1)), WireFormatId(9));
        let msg = (seed as u8) ^ 0x33;
        let stamp2 = (
            EpochMs::from_millis(1_002),
            Entropy62::from_u64_masked(u64::from(seed) ^ 2),
        );
        if ep.send_wire(wpub, stamp2, 4, &Word, &msg).is_ok() {
            let mut decoded = 0u8;
            let mark = ep.drain_mark();
            if let Ok(RxBytesOutcome::Frame(hdr)) =
                ep.receive_wire_into(wsub, mark, &Word, &mut decoded)
            {
                acc ^= u32::from(decoded) ^ u32::from(hdr.wire_format().0);
            }
        }
        let _ = ep.transport_mut().close_route(wpub.route());
    }
    acc
}

#[inline(never)]
fn audit_mcu_rpc_serve<const S: usize, const T: usize, const R: usize>(
    ep: &mut McuEndpoint<Loopback<S, 32, T, R>, T, R>,
    srv: RpcServer<'_>,
    seed: u32,
) -> u32 {
    let mut rx_buf = [0u8; 8];
    let mark = ep.drain_mark();
    if let Ok(RxBytesOutcome::Frame(req_hdr)) = ep.poll_request(srv, mark, &mut rx_buf) {
        let reply_stamp = (
            EpochMs::from_millis(2_011),
            Entropy62::from_u64_masked(u64::from(seed) ^ 3),
        );
        if req_hdr.is_expired_at(EpochMs::from_millis(2_010)) {
            let _ = ep.reply_status(srv, req_hdr, reply_stamp, UStatusCode::DEADLINE_EXCEEDED);
        } else {
            let reply_byte = rx_buf[0].wrapping_add(1);
            let _ = ep.reply_ok(srv, req_hdr, reply_stamp, &[reply_byte]);
        }
        return 1;
    }
    0
}

#[inline(never)]
fn audit_mcu_rpc_step<const S: usize, const T: usize, const R: usize>(
    ep: &mut McuEndpoint<Loopback<S, 32, T, R>, T, R>,
    setup: RouteSetup,
    seed: u32,
) -> u32 {
    let Ok(method) = MethodAddress::local(&MCU_METHOD_URI) else {
        return 3;
    };
    let Ok(caller) = ReplyAddress::local(&MCU_REPLY_URI) else {
        return 4;
    };
    let Ok(srv) = ep.open_rpc_server(method, caller, EncodingId(1), WireFormatId(1), setup) else {
        return 5;
    };
    let cli = RpcClient::from_routes(
        (srv.req_route(), srv.resp_route()),
        caller,
        method,
        EncodingId(1),
        WireFormatId(1),
    )
    .with_ttl(TtlMs::MS_500)
    .with_priority(RpcPriority::CS5);
    let mut acc = 0u32;
    let req_bytes = [seed as u8, 0x42];
    let call_stamp = (
        EpochMs::from_millis(2_000),
        Entropy62::from_u64_masked(u64::from(seed)),
    );
    if let Ok(req_id) = ep.call_bytes(cli, call_stamp, &req_bytes) {
        acc ^= audit_mcu_rpc_serve(ep, srv, seed);
        let mut rx_buf = [0u8; 8];
        let mark2 = ep.drain_mark();
        if let Ok(RxBytesOutcome::Frame(resp_hdr)) = ep.poll_response(cli, mark2, &mut rx_buf) {
            acc ^= u32::from(resp_hdr.request_id() == Some(req_id));
            acc ^= u32::from(rx_buf[0]) << 8;
            acc ^= resp_hdr.commstatus().map_or(0, code);
        }
    }
    let _ = ep.transport_mut().close_route(srv.req_route());
    let _ = ep.transport_mut().close_route(srv.resp_route());
    acc
}

#[no_mangle]
#[inline(never)]
pub fn audit_mcu_pubsub_rpc_compact(seed: u32) -> u32 {
    // SAFETY: Single-threaded bare-metal audit entry owns `BSS_COMPACT_EP`.
    let ep = unsafe { &mut *BSS_COMPACT_EP.0.get() };
    if ep.transport().is_pristine() {
        let _ = ep.transport_mut().bind_origin(TransportOrigin(11));
    }
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    ) else {
        return 1;
    };
    audit_mcu_pubsub_step(ep, setup, black_box(seed))
        ^ audit_mcu_rpc_step(ep, setup, black_box(seed))
}

#[no_mangle]
#[inline(never)]
pub fn audit_mcu_pubsub_rpc_ecu(seed: u32) -> u32 {
    // SAFETY: Single-threaded bare-metal audit entry owns `BSS_ECU_EP`.
    let ep = unsafe { &mut *BSS_ECU_EP.0.get() };
    if ep.transport().is_pristine() {
        let _ = ep.transport_mut().bind_origin(TransportOrigin(12));
    }
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    ) else {
        return 1;
    };
    audit_mcu_pubsub_step(ep, setup, black_box(seed))
        ^ audit_mcu_rpc_step(ep, setup, black_box(seed))
}

#[no_mangle]
#[inline(never)]
pub fn audit_mcu_pubsub_rpc_standard(seed: u32) -> u32 {
    // SAFETY: Single-threaded bare-metal audit entry owns `BSS_STANDARD_EP`.
    let ep = unsafe { &mut *BSS_STANDARD_EP.0.get() };
    if ep.transport().is_pristine() {
        let _ = ep.transport_mut().bind_origin(TransportOrigin(13));
    }
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    ) else {
        return 1;
    };
    audit_mcu_pubsub_step(ep, setup, black_box(seed))
        ^ audit_mcu_rpc_step(ep, setup, black_box(seed))
}

#[no_mangle]
#[inline(never)]
pub fn audit_mcu_pubsub_rpc_large_token(seed: u32) -> u32 {
    // SAFETY: Single-threaded bare-metal audit entry owns `BSS_LARGE_TOKEN_EP`.
    let ep = unsafe { &mut *BSS_LARGE_TOKEN_EP.0.get() };
    if ep.transport().is_pristine() {
        let _ = ep.transport_mut().bind_origin(TransportOrigin(14));
    }
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    ) else {
        return 1;
    };
    audit_mcu_pubsub_step(ep, setup, black_box(seed))
        ^ audit_mcu_rpc_step(ep, setup, black_box(seed))
}

#[no_mangle]
#[inline(never)]
pub fn audit_typed_headers(seed: u32) -> u32 {
    let id = UUID::from_words(
        0x0189_c7a6_8a3c_7123,
        0x8000_0000_0000_0000 | u64::from(seed),
    );
    let id2 = UUID::from_words(
        0x0189_c7a6_8a3d_7123,
        0x8000_0000_0000_0001 | u64::from(seed),
    );
    let mut acc = UStatusCode::DEADLINE_EXCEEDED.raw_code() as u32;
    if let Ok(local_u) = UUri::local(0x10AB, 1, 1, 0x8001) {
        acc ^= local_u.uentity_id();
    }
    let ttl = TtlMs::new(seed | 1).unwrap_or(TtlMs::MS_100);
    if let Ok(topic) = TopicAddress::local(&MCU_TOPIC_URI) {
        if let Ok(ph) = PublishHeader::new(id, topic) {
            let ph = ph
                .with_ttl(ttl)
                .with_priority(UPriority::CS2)
                .with_encoding(EncodingId(1));
            acc ^= ph.as_attributes_ref().ttl;
        }
        if let Ok(reply) = ReplyAddress::local(&MCU_REPLY_URI) {
            if let Ok(nh) = NotificationHeader::new(id, topic, reply) {
                acc ^= nh.with_ttl(ttl).into_attributes_ref().ttl;
            }
        }
    }
    if let (Ok(method), Ok(reply)) = (
        MethodAddress::local(&MCU_METHOD_URI),
        ReplyAddress::local(&MCU_REPLY_URI),
    ) {
        if let Ok(qh) = RequestHeader::new(id, reply, method, TtlMs::MS_500) {
            let qref = qh
                .with_priority(RpcPriority::CS6)
                .with_encoding(EncodingId(1))
                .into_attributes_ref();
            if let Ok(meta) = FrameMetaRef::for_len(&qref, Some(4), WireFormatId(1)) {
                let rxh = RxHeader::from_meta_ref(&meta);
                acc ^= u32::from(rxh.is_expired_at(EpochMs::ZERO));
                if let Ok(rh) = ResponseHeader::from_header(id2, rxh, method, reply) {
                    acc ^= rh.with_ucode(UCode::Ok).into_attributes_ref().ttl;
                }
            }
            if let Ok(rh2) = ResponseHeader::to_request(&qref, id2) {
                acc ^= rh2.with_commstatus(UStatusCode::OK).into_attributes_ref().ttl;
            }
        }
    }
    let spec = RouteSpec::new(&MCU_TOPIC_URI, None, WireFormatId(1));
    acc ^= u32::from(spec.as_frame_meta_ref().wire_format().0);
    let err = MessagingError::Frame(UStatusCode::OUT_OF_RANGE);
    let srv_err = RpcServeError::from(err);
    let _ = black_box(AuthoritySink::new(&MCU_TOPIC_URI).is_err());
    acc ^ u32::from(matches!(srv_err, RpcServeError::Send(_)))
}

#[inline(never)]
fn audit_routes() {
    let low = black_box(0xb456_789a_bcde_f012);
    let mut header = route_header(UUID::from_words(black_box(0x0189_c7a6_8a3c_7123), low));
    audit_transports(black_box(&header), black_box(b"dma!"));
    header.id = Some(UUID::from_words(black_box(0x16000), low));
    audit_transports(black_box(&header), black_box(b"dma!"));
    black_box(audit_typed_headers(black_box(7)));
    black_box(audit_mcu_pubsub_rpc_compact(black_box(1)));
    black_box(audit_mcu_pubsub_rpc_ecu(black_box(2)));
    black_box(audit_mcu_pubsub_rpc_standard(black_box(3)));
    black_box(audit_mcu_pubsub_rpc_large_token(black_box(4)));
}

static BSS_ECU_LOOP_EP: BssCell<McuEndpoint<EcuBus<4, 160>, 512, 128>> =
    BssCell(core::cell::UnsafeCell::new(McuEndpoint {
        transport: EcuBus::<4, 160>::EMPTY,
        issuer: UuidIssuer::EMPTY,
    }));
static BSS_ECU_LOOP_TELEMETRY: BssCell<FaultTelemetry<FaultEntry, 8>> =
    BssCell(core::cell::UnsafeCell::new(FaultTelemetry::EMPTY));

const ECU_WIRE_FORMAT: WireFormatId = WireFormatId(17);
const ECU_WIRE_MAGIC: [u8; 4] = *b"UPE1";
const ECU_WIRE_FIXED_HDR: usize = 42;

/// Realistic `#![no_std]` header/payload wire codec for the composed ECU probe.
struct EcuWireCodec;

impl USerializedWireCore for EcuWireCodec {
    type Message = EcuAttributes;

    fn wire_format(&self) -> WireFormatId {
        ECU_WIRE_FORMAT
    }

    fn encode(&self, msg: &EcuAttributes, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let token = msg.token().unwrap_or(&[]);
        let trace = msg.traceparent().unwrap_or(&[]);
        let total = ECU_WIRE_FIXED_HDR
            .checked_add(token.len())
            .and_then(|n| n.checked_add(trace.len()))
            .and_then(|n| n.checked_add(4))
            .ok_or(UStatusCode::OUT_OF_RANGE)?;
        if total > out.len() || token.len() > u16::MAX as usize || trace.len() > u8::MAX as usize {
            return Err(UStatusCode::OUT_OF_RANGE);
        }
        let id = msg.id().ok_or(UStatusCode::INVALID_ARGUMENT)?;
        let src = msg.source().ok_or(UStatusCode::INVALID_ARGUMENT)?;
        let kind = msg.kind().map_or(0i32, UMessageType::to_i32);
        let enc = msg.encoding().map_or(0u32, EncodingId::to_u32);
        out[0..4].copy_from_slice(&ECU_WIRE_MAGIC);
        out[4..8].copy_from_slice(&kind.to_le_bytes());
        out[8..12].copy_from_slice(&msg.priority().to_le_bytes());
        out[12..16].copy_from_slice(&msg.ttl().to_le_bytes());
        out[16..20].copy_from_slice(&enc.to_le_bytes());
        out[20..28].copy_from_slice(&id.msb().to_le_bytes());
        out[28..36].copy_from_slice(&id.lsb().to_le_bytes());
        out[36..38].copy_from_slice(&src.uentity_type_id().to_le_bytes());
        out[38..40].copy_from_slice(&(token.len() as u16).to_le_bytes());
        out[40] = trace.len() as u8;
        out[41] = src.uentity_major_version();
        let tok_end = ECU_WIRE_FIXED_HDR + token.len();
        out[ECU_WIRE_FIXED_HDR..tok_end].copy_from_slice(token);
        let trc_end = tok_end + trace.len();
        out[tok_end..trc_end].copy_from_slice(trace);
        let mut crc = 0x5A5A_A5A5u32;
        let mut idx = 0usize;
        while idx < trc_end {
            crc = crc.rotate_left(5) ^ u32::from(out[idx]);
            idx += 1;
        }
        out[trc_end..trc_end + 4].copy_from_slice(&crc.to_le_bytes());
        Ok(total)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut EcuAttributes) -> Result<(), UStatusCode> {
        if bytes.len() < ECU_WIRE_FIXED_HDR + 4 || bytes[0..4] != ECU_WIRE_MAGIC {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let kind_raw = i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let prio_raw = i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let ttl = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let enc_raw = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let msb = u64::from_le_bytes([
            bytes[20], bytes[21], bytes[22], bytes[23], bytes[24], bytes[25], bytes[26], bytes[27],
        ]);
        let lsb = u64::from_le_bytes([
            bytes[28], bytes[29], bytes[30], bytes[31], bytes[32], bytes[33], bytes[34], bytes[35],
        ]);
        let ue_type = u16::from_le_bytes([bytes[36], bytes[37]]);
        let tok_len = usize::from(u16::from_le_bytes([bytes[38], bytes[39]]));
        let trc_len = usize::from(bytes[40]);
        let major = bytes[41];
        let tok_end = ECU_WIRE_FIXED_HDR
            .checked_add(tok_len)
            .ok_or(UStatusCode::OUT_OF_RANGE)?;
        let trc_end = tok_end
            .checked_add(trc_len)
            .ok_or(UStatusCode::OUT_OF_RANGE)?;
        if trc_end + 4 != bytes.len() {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let expected_crc = u32::from_le_bytes([
            bytes[trc_end],
            bytes[trc_end + 1],
            bytes[trc_end + 2],
            bytes[trc_end + 3],
        ]);
        let mut crc = 0x5A5A_A5A5u32;
        let mut idx = 0usize;
        while idx < trc_end {
            crc = crc.rotate_left(5) ^ u32::from(bytes[idx]);
            idx += 1;
        }
        if crc != expected_crc {
            return Err(UStatusCode::DATA_LOSS);
        }
        let kind = UMessageType::from_i32(kind_raw)
            .map_err(|_| UStatusCode::INVALID_ARGUMENT)?
            .ok_or(UStatusCode::INVALID_ARGUMENT)?;
        let priority = UPriority::originate(
            UPriority::from_i32(prio_raw).map_err(|_| UStatusCode::INVALID_ARGUMENT)?,
        );
        let source = UUri::local(ue_type, 1, major, 0x8001).map_err(UStatusCode::from)?;
        let topic = TopicAddress::local(&source).map_err(UStatusCode::from)?;
        let id = UUID::from_words(msb, lsb);
        let mut view = match kind {
            UMessageType::Publish => {
                UAttributesRef::publish(id, topic).map_err(UStatusCode::from)?
            }
            _ => return Err(UStatusCode::INVALID_ARGUMENT),
        };
        view = view.with_priority(priority).with_ttl(ttl);
        if enc_raw != 0 {
            let enc = EncodingId::from_u32(enc_raw).map_err(|_| UStatusCode::INVALID_ARGUMENT)?;
            view = view.with_encoding(enc);
        }
        if tok_len > 0 {
            view = view.with_token(&bytes[ECU_WIRE_FIXED_HDR..tok_end]);
        }
        if trc_len > 0 {
            view = view.with_traceparent(&bytes[tok_end..trc_end]);
        }
        out.copy_from_raw_ref(&view).map_err(UStatusCode::from)
    }
}

/// Realistic composed bare-metal ECU control loop with zero internal `#[inline(never)]` splits.
///
/// Composes `McuEndpoint` (`Ecu` profile), `128 B` RX scratch + stack-resident `EcuAttributes`
/// decode via `EcuWireCodec`, `WireWriter` + `Loopback`, `UAttributes::validate_with`, and
/// `FaultTelemetry::record` in a single unsplit call chain.
#[no_mangle]
#[inline(never)]
pub fn audit_realistic_ecu_loop(seed: u32) -> u32 {
    // SAFETY: Single-threaded bare-metal audit entry (`uvh_audit_entry`) owns these statics.
    let ep = unsafe { &mut *BSS_ECU_LOOP_EP.0.get() };
    // SAFETY: Single-threaded bare-metal audit entry owns `BSS_ECU_LOOP_TELEMETRY`.
    let tel = unsafe { &mut *BSS_ECU_LOOP_TELEMETRY.0.get() };
    if ep.transport().is_pristine() {
        let _ = ep.transport_mut().bind_origin(TransportOrigin(21));
    }
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        160,
    ) else {
        tel.record(
            MonoMs::from_millis(u64::from(seed)),
            FaultCode::from_refusal(RefusalCode::INVALID_ARGUMENT),
            seed,
        );
        return 1;
    };
    let Ok(topic) = TopicAddress::local(&MCU_TOPIC_URI) else {
        return 2;
    };
    let Ok(pub_h) = ep.open_publisher(topic, EncodingId(1), ECU_WIRE_FORMAT, setup) else {
        tel.record(
            MonoMs::from_millis(u64::from(seed)),
            FaultCode::from_refusal(RefusalCode::RESOURCE_EXHAUSTED),
            seed,
        );
        return 3;
    };
    let sub_h = Subscriber::from_route(pub_h.route(), Some(EncodingId(1)), ECU_WIRE_FORMAT);
    let mut acc = 0u32;

    let mut decoded_header = EcuAttributes::EMPTY;
    let mut rx_scratch = [0u8; 128];

    let msg_id = UUID::from_words(
        0x0189_c7a6_8a3c_7123,
        0x8000_0000_0000_0000 | u64::from(seed),
    );
    let trace = black_box(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
    let token = black_box(b"ecu-sess-01");
    if let Ok(tx_view) = UAttributesRef::publish(msg_id, topic) {
        let tx_view = tx_view
            .with_priority(UPriority::CS3)
            .with_ttl_ms(TtlMs::MS_100)
            .with_encoding(EncodingId(1))
            .with_token(token)
            .with_traceparent(trace);
        if let Err(err) =
            decoded_header.init_validated(&tx_view, TraceRules::NonEmptyExtension, true)
        {
            tel.record(MonoMs::from_millis(u64::from(seed)), err.fault_code(), seed);
        }
    }

    let stamp = (
        EpochMs::from_millis(10_000),
        Entropy62::from_u64_masked(u64::from(seed)),
    );
    if let Err(err) = ep.send_wire(pub_h, stamp, 128, &EcuWireCodec, &decoded_header) {
        let fc = match err.into_settled() {
            Ok(settled) => settled.fault_code(),
            Err(held) => NonZeroStatusCode::from_status_or_internal(held.status()).fault_code(),
        };
        tel.record(MonoMs::from_millis(u64::from(seed)), fc, seed);
    }

    let direct_view = decoded_header.as_attributes_ref();
    if let Ok(direct_meta) = FrameMetaRef::for_len(&direct_view, Some(128), ECU_WIRE_FORMAT) {
        let mut writer = WireWriter::new(&EcuWireCodec, &decoded_header);
        if let Err(fail) = publish_ref_with(
            ep.transport_mut(),
            pub_h.route(),
            &direct_meta,
            &mut writer,
        ) {
            let fc = match fail.into_settled() {
                Ok(settled) => settled.fault_code(),
                Err(held) => {
                    NonZeroStatusCode::from_status_or_internal(held.status()).fault_code()
                }
            };
            tel.record(
                MonoMs::from_millis(u64::from(seed).wrapping_add(1)),
                fc,
                seed,
            );
        }
    }

    decoded_header.clear();

    let mark = ep.drain_mark();
    match ep.receive_into(sub_h, mark, &mut rx_scratch) {
        Ok(RxBytesOutcome::Frame(rx_hdr)) => {
            let rx_len = rx_hdr.payload_len().unwrap_or(0) as usize;
            let capped = if rx_len <= rx_scratch.len() { rx_len } else { 0 };
            if rx_hdr.is_expired_at(EpochMs::from_millis(10_500)) {
                tel.record(
                    MonoMs::from_millis(u64::from(seed).wrapping_add(2)),
                    FaultCode::ttl_expired(),
                    rx_len as u32,
                );
            }
            match decode_into_checked(
                &EcuWireCodec,
                ECU_WIRE_FORMAT,
                &rx_scratch[..capped],
                &mut decoded_header,
            ) {
                Ok(()) => match decoded_header.validate_with(TraceRules::NonEmptyExtension, true) {
                    Ok(()) => {
                        acc ^= decoded_header.ttl()
                            ^ decoded_header.token().map_or(0, <[u8]>::len) as u32
                            ^ decoded_header.traceparent().map_or(0, <[u8]>::len) as u32;
                    }
                    Err(err) => {
                        tel.record(
                            MonoMs::from_millis(u64::from(seed).wrapping_add(3)),
                            err.fault_code(),
                            seed,
                        );
                    }
                },
                Err(status) => {
                    tel.record(
                        MonoMs::from_millis(u64::from(seed).wrapping_add(4)),
                        NonZeroStatusCode::from_status_or_internal(status).fault_code(),
                        seed,
                    );
                }
            }
        }
        Ok(RxBytesOutcome::Failed(fault)) => {
            tel.record(
                MonoMs::from_millis(u64::from(seed).wrapping_add(5)),
                fault.fault_code(),
                seed,
            );
        }
        Ok(RxBytesOutcome::Empty | RxBytesOutcome::WorkLimit) => {}
        Err(refused) => {
            tel.record(
                MonoMs::from_millis(u64::from(seed).wrapping_add(6)),
                NonZeroStatusCode::from_status_or_internal(refused.status()).fault_code(),
                seed,
            );
        }
    }

    let mark2 = ep.drain_mark();
    if let Ok(RxBytesOutcome::Frame(hdr2)) =
        ep.receive_wire_into(sub_h, mark2, &EcuWireCodec, &mut decoded_header)
    {
        acc ^= hdr2.ttl()
            ^ u32::from(
                decoded_header
                    .validate_with(TraceRules::NonEmptyExtension, true)
                    .is_ok(),
            );
    }
    if let Some(entry) = tel.ring.entry_from_newest(0) {
        acc ^= entry.code.to_u32();
    }
    decoded_header.clear();
    let _ = ep.transport_mut().close_route(pub_h.route());
    acc
}
