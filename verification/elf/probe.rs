// SPDX-License-Identifier: Apache-2.0
//! Bare-metal `up-elf-check` audit probe for clean-room `up-core` (`Tx`, `Rx`, `WireCodec`,
//! `WireEnvelope`, `NoEnvelope`, `encode_framed`, `decode_framed`, `UMessage`, `Loopback`,
//! `LeaseTable`, `LeaseError`, `profiles`, `prelude`, `status`, `hex`, `uuid`, `time`, `uri`,
//! `attributes`, `frame`, `platform`).
//!
//! All static storage is zero-initialized (`.bss`, `0 B .data`) behind a single atomic guard,
//! keeping worst-case call-graph + IRQ stack strictly within `4,096 B` on all 5 bare-metal ISAs
//! with zero `core::fmt`, zero `core::panicking`, and zero soft-div/soft-float symbols.
#![deny(unsafe_op_in_unsafe_fn)]

use core::cell::UnsafeCell;
use core::hint::black_box;
use core::str::FromStr;
use core::sync::atomic::{AtomicBool, Ordering};

use up_core::attributes::{
    ct_eq_bytes, AuthoritySink, EncodingClass, EndpointError, TokenBuf, TraceParent,
    TraceParentError, TraceRules, UAttributesError,
};
use up_core::frame::{
    AdmissionPath, BidiRoute, DrainMark, PayloadSizing, RxHeader, RxRoute, TransportOrigin, TxRoute,
};
use up_core::hex;
use up_core::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::loopback::{Loopback, LOOPBACK_ALIGN};
use up_core::platform::{
    extent_fits, u32_to_usize, u64_to_usize, usize_to_u32, usize_to_u64, Endian, PowerOfTwoAlign,
    TargetProfile, WordWidth,
};
use up_core::prelude::*;
use up_core::profiles::{
    capacity_profile, widen_attributes_into, widen_frame_into, Compact, CompactAttributes,
    CompactBus, CompactFrame, Ecu, EcuAttributes, EcuBus, EcuFrame, HeaderProfile,
    LargeTokenAttributes, LargeTokenFrame, LargeTokenProfile, Narrow, NarrowAttributes,
    NarrowFrame, Standard, StandardAttributes, StandardFrame, Traced, TracedAttributes,
    TracedFrame,
};
use up_core::status::{FaultClass, NonZeroStatusCode};
use up_core::time::{
    BootDeadline, BootMs, DurationMs, Entropy62, EpochDeadline, EpochMs, ExpiryStatus,
    MonoDeadline, MonoMs, TtlMs,
};
use up_core::uri::{UUriError, UriTextBuf};
use up_core::uuid::{SafetyIdIssuer, SafetyIdRefusal, SafetySeed74, UuidError, UuidV7State};
use up_core::wire::{decode_framed, encode_framed, NoEnvelope, WireCodec, WireEnvelope};
use up_core::{
    AuthorityName, EncodingId, EntityId, FrameMeta, FrameMetaRef, LeaseError, MethodAddress,
    RefusalCode, ReplyAddress, RouteDirection, RouteHandle, RouteSetup, RouteSpec, Rx,
    TopicAddress, Tx, UAttributes, UAttributesRef, UCode, UMessage, UMessageType, UPriority,
    UStatus, UStatusCode, UUri, UUriRef, UuidIssuer, WireFormatId, UUID,
};

const TOPIC_URI: UUri = local_uuri!(0x10AB, 1, 1, 0x8001);
const CALLER_URI: UUri = local_uuri!(0x00AA, 1, 1, 0x0000);
const METHOD_URI: UUri = local_uuri!(0x00BB, 1, 1, 0x0007);
const TOPIC_ADDR: TopicAddress<'static> = local_topic!(&TOPIC_URI);
const CALLER_ADDR: ReplyAddress<'static> = local_reply!(&CALLER_URI);
const METHOD_ADDR: MethodAddress<'static> = local_method!(&METHOD_URI);
const SAMPLE_ID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
const REPLY_ID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e10");
const BIDI_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 64);

struct AuditStorage {
    ecu_bus: EcuBus<2, 64>,
    compact_bus: CompactBus<2, 64>,
    ecu_attrs: EcuAttributes,
    ecu_frame: EcuFrame,
    std_attrs: StandardAttributes,
    std_frame: StandardFrame,
    large_attrs: LargeTokenAttributes,
    large_frame: LargeTokenFrame,
    narrow_attrs: NarrowAttributes,
    narrow_frame: NarrowFrame,
    traced_attrs: TracedAttributes,
    traced_frame: TracedFrame,
    compact_attrs: CompactAttributes,
    compact_frame: CompactFrame,
    wire_buf: [u8; 64],
}

impl AuditStorage {
    const EMPTY: Self = Self {
        ecu_bus: EcuBus::<2, 64>::EMPTY,
        compact_bus: CompactBus::<2, 64>::EMPTY,
        ecu_attrs: EcuAttributes::EMPTY,
        ecu_frame: EcuFrame::EMPTY,
        std_attrs: StandardAttributes::EMPTY,
        std_frame: StandardFrame::EMPTY,
        large_attrs: LargeTokenAttributes::EMPTY,
        large_frame: LargeTokenFrame::EMPTY,
        narrow_attrs: NarrowAttributes::EMPTY,
        narrow_frame: NarrowFrame::EMPTY,
        traced_attrs: TracedAttributes::EMPTY,
        traced_frame: TracedFrame::EMPTY,
        compact_attrs: CompactAttributes::EMPTY,
        compact_frame: CompactFrame::EMPTY,
        wire_buf: [0u8; 64],
    };
}

struct BssVault {
    in_use: AtomicBool,
    storage: UnsafeCell<AuditStorage>,
}

// SAFETY: Access to `storage` is exclusively gated by `in_use.swap(true, AcqRel)` on a single
// bare-metal audit entry with no concurrent preemption.
unsafe impl Sync for BssVault {}

static AUDIT_BSS: BssVault = BssVault {
    in_use: AtomicBool::new(false),
    storage: UnsafeCell::new(AuditStorage::EMPTY),
};

fn with_bss<F>(f: F) -> u32
where
    F: FnOnce(&mut AuditStorage) -> u32,
{
    if AUDIT_BSS.in_use.swap(true, Ordering::AcqRel) {
        return 0;
    }
    // SAFETY: `in_use` transitioned `false -> true`, granting unique access until release below.
    let out = f(unsafe { &mut *AUDIT_BSS.storage.get() });
    AUDIT_BSS.in_use.store(false, Ordering::Release);
    out
}

struct ProbePairCodec(WireFormatId);

impl WireCodec for ProbePairCodec {
    type Message = (u16, u32);

    fn wire_format(&self) -> WireFormatId {
        self.0
    }

    fn encode(&self, msg: &(u16, u32), out: &mut [u8]) -> Result<usize, UStatusCode> {
        let [a0, a1] = msg.0.to_be_bytes();
        let [b0, b1, b2, b3] = msg.1.to_be_bytes();
        let Some(dst) = out.get_mut(..6) else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        dst.copy_from_slice(&[a0, a1, b0, b1, b2, b3]);
        Ok(6)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut (u16, u32)) -> Result<(), UStatusCode> {
        let [a0, a1, b0, b1, b2, b3] = *bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *out = (
            u16::from_be_bytes([a0, a1]),
            u32::from_be_bytes([b0, b1, b2, b3]),
        );
        Ok(())
    }
}

struct ProbeXorEnvelope {
    magic: u8,
}

impl WireEnvelope for ProbeXorEnvelope {
    fn header_len(&self) -> usize {
        2
    }

    fn trailer_len(&self) -> usize {
        1
    }

    fn seal(
        &self,
        header: &mut [u8],
        payload: &[u8],
        trailer: &mut [u8],
    ) -> Result<(), UStatusCode> {
        let Ok(len_u8) = u8::try_from(payload.len()) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        let [h0, h1] = header else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let [t0] = trailer else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *h0 = self.magic;
        *h1 = len_u8;
        let mut xor = self.magic ^ len_u8;
        for &b in payload {
            xor ^= b;
        }
        *t0 = xor;
        Ok(())
    }

    fn verify<'a>(&self, frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        let Some(&magic) = frame.first() else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Some(&len_u8) = frame.get(1) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        if magic != self.magic {
            return Err(UStatusCode::DATA_LOSS);
        }
        let Some(end) = 2usize.checked_add(usize::from(len_u8)) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        let Some(total) = end.checked_add(1) else {
            return Err(UStatusCode::OUT_OF_RANGE);
        };
        if frame.len() != total {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let Some(payload) = frame.get(2..end) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Some(&tag) = frame.get(end) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let mut xor = magic ^ len_u8;
        for &b in payload {
            xor ^= b;
        }
        if xor != tag {
            return Err(UStatusCode::DATA_LOSS);
        }
        Ok(payload)
    }
}

struct ProbeHeaderCodec {
    id: UUID,
}

impl WireCodec for ProbeHeaderCodec {
    type Message = CompactAttributes;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(7)
    }

    fn encode(&self, msg: &CompactAttributes, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(first) = out.first_mut() else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        *first = if msg.encoding().is_some() { 0x5A } else { 0xA5 };
        Ok(1)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut CompactAttributes) -> Result<(), UStatusCode> {
        let [tag] = *bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Ok(mut view) = UAttributesRef::publish(self.id, TOPIC_ADDR) else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        if tag == 0x5A {
            view = view.with_encoding(EncodingId(1));
        } else if tag != 0xA5 {
            return Err(UStatusCode::DATA_LOSS);
        }
        out.copy_from_raw_ref(&view)
            .map_err(|_| UStatusCode::RESOURCE_EXHAUSTED)
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_code(raw: i32) -> i32 {
    let mut acc = 0i32;
    if let Some(c) = UCode::from_i32(black_box(raw)) {
        acc ^= c.to_i32() ^ i32::from(c.is_ok()) ^ c.as_str().len() as i32;
        if let Some(r) = RefusalCode::from_code(c) {
            acc ^= r.code().to_i32() ^ i32::from(r.to_nonzero().is_retryable());
        }
        let s = UStatusCode::from(c);
        acc ^= i32::from(s == UStatusCode::from_code(c));
    }
    let s = UStatusCode::from_raw(black_box(raw));
    let nz = NonZeroStatusCode::from_status_or_internal(s);
    let cls = match nz.fault_class() {
        FaultClass::Transient => 1,
        FaultClass::Capacity => 2,
        FaultClass::ProtocolViolation => 3,
        FaultClass::Security => 4,
        FaultClass::Unsupported => 5,
        FaultClass::Integrity => 6,
    };
    acc ^ s.raw_code() ^ i32::from(s.is_ok()) ^ cls
}

#[no_mangle]
#[inline(never)]
pub fn audit_status(raw: i32, text: &str, details: &[&[u8]], other: &[&[u8]]) -> i32 {
    let a = UStatus::with_details(UStatusCode::from_raw(black_box(raw)), Some(text), details);
    let b = UStatus::with_details(UStatusCode::from_raw(black_box(raw)), Some(text), other);
    let c = UStatus::from_raw(black_box(raw), black_box(None));
    let d = UStatus::with_message(UCode::Internal, black_box(text));
    let e = black_box(UStatus::success());
    let f = UStatus::from_code(UCode::from_i32(black_box(raw)).unwrap_or(UCode::Unknown));
    let mut acc = i32::from(a == b) ^ i32::from(c == d) ^ i32::from(e == f);
    acc ^= a.raw_code() ^ a.code().raw_code() ^ i32::from(a.is_ok()) ^ i32::from(a.is_err());
    acc ^= a.canonical_code().map_or(-1, UCode::to_i32);
    acc ^= a.message().map_or(0, str::len) as i32 ^ a.details().len() as i32;
    acc ^ i32::from(d.into_result().is_ok())
}

#[no_mangle]
#[inline(never)]
pub fn audit_hex(n: u8, pair: &[u8; 2], text: &[u8], value: u16, out: &mut [u8]) -> u32 {
    let n = black_box(n);
    let lo = hex::encode_byte_lower(n);
    let up = hex::encode_byte_upper(n);
    let mut acc = u32::from(lo[0]) ^ u32::from(up[1]);
    acc ^= hex::encode_nibble_lower(n).map_or(1000, u32::from);
    acc ^= hex::encode_nibble_upper(n).map_or(2000, u32::from);
    acc ^= hex::decode_nibble(n).map_or(3000, u32::from);
    acc ^= hex::decode_byte(*pair).map_or(4000, u32::from);
    let (digits, len) = hex::encode_u16_short_upper(black_box(value));
    acc ^= hex::decode_u16(black_box(text)).map_or(70_000, u32::from);
    acc ^= hex::decode_u32(black_box(text)).unwrap_or(7);
    acc ^= u32::from(digits[0]) ^ len as u32;
    acc ^= hex::encode_lower_into(pair, out).unwrap_or(1) as u32;
    acc ^ hex::decode_into(black_box(text), out).unwrap_or(3) as u32
}

#[no_mangle]
#[inline(never)]
pub fn audit_uuid(
    text: &[u8],
    text_str: &str,
    words: &[u64; 2],
    ttl: Option<u32>,
    now: u64,
) -> u64 {
    let a = UUID::from_words(black_box(words[0]), black_box(words[1]));
    let b = UUID::from_be_bytes(black_box(a.to_be_bytes()));
    let mut acc = a.msb() ^ a.lsb() ^ a.timestamp_ms();
    acc ^= u64::from(a.version()) ^ u64::from(a.variant()) ^ u64::from(a.is_uprotocol());
    acc ^= u64::from(a.is_expired(black_box(ttl), black_box(now)));
    let h = a.to_hyphenated();
    acc ^= u64::from(h[0]) ^ u64::from(h[35]) ^ u64::from(a == b);
    acc ^= UUID::parse_hyphenated(black_box(text)).map_or_else(|e| (e as u8) as u64, |u| u.lsb());
    acc ^= UUID::parse_uprotocol(black_box(text))
        .map_or_else(|e| u64::from(e != UuidError::WrongVariant), |u| u.msb());
    acc ^ UUID::from_str(black_box(text_str)).map_or(17, |u| u.lsb())
}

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
pub fn audit_time_and_issuer(
    now_raw: u64,
    mono_raw: u64,
    ttl_raw: u32,
    seed_bytes: &[u8; 10],
) -> u64 {
    let now = EpochMs::from_millis(black_box(now_raw));
    let mono = MonoMs::from_millis(black_box(mono_raw));
    let boot = BootMs::from_millis(black_box(mono_raw));
    let dur = DurationMs::from_secs(black_box(ttl_raw));
    let mut acc = now.saturating_add(dur).as_millis()
        ^ mono.saturating_add(dur).as_millis()
        ^ boot.saturating_add(dur).as_millis();
    if let Some(ttl) = TtlMs::new(black_box(ttl_raw)) {
        let edl = EpochDeadline::after_ttl(now, ttl).unwrap_or(EpochDeadline::at_instant(now));
        let mdl = MonoDeadline::after_saturating(mono, ttl.to_duration());
        let bdl = BootDeadline::after_saturating(boot, ttl.to_duration());
        acc ^= u64::from(edl.is_expired_at(now))
            ^ edl.remaining_until_wake(now).as_millis()
            ^ mdl.remaining_at(mono).as_millis()
            ^ bdl.remaining_at(boot).as_millis();
        if let Some(anchored) = BootDeadline::anchor_wire_ttl(now, ttl, now, boot, DurationMs::ZERO)
        {
            acc ^= anchored.cutoff().as_millis();
        }
        let hdr = UAttributesRef::empty().with_ttl_ms(ttl);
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
        acc ^= safety_issuer.sequence() ^ u64::from(safety_issuer.is_exhausted());
    }
    let mut basic = UuidIssuer::EMPTY;
    let entropy = Entropy62::from_u64_masked(black_box(now_raw));
    acc ^= basic.issue_next(now, entropy).map_or(3, |u| u.lsb());
    if let Ok(state) = UuidV7State::new(black_box(now_raw & 0xFFFF_FFFF_FFFF), 1, 2) {
        if let Ok(mut resumed) = UuidIssuer::resume(state, 1) {
            acc ^= resumed
                .issue(1, now_raw & 0xFFFF_FFFF_FFFF, 3)
                .map_or(5, |u| u.msb());
        }
    }
    acc
}

// Keep separate, named call paths so a linked-image audit directly measures
// the public `core::str::from_utf8` leaves on both `AuthorityName` and `UriTextBuf`.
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
#[inline(never)]
pub fn audit_uri(text: &[u8], pattern: &[u8], host: &[u8], text_str: &str) -> u32 {
    let any = black_box(UUri::any());
    let mut acc = any.uentity_id() ^ u32::from(any.is_wildcard());
    let p = UUri::parse(black_box(pattern)).unwrap_or_else(|_| any.clone());
    if let Ok(u) = UUri::parse(black_box(text)) {
        acc ^= u32::from(p.matches(&u)) ^ u.uentity_id();
        acc ^= p
            .checked_match(&u)
            .map_or_else(|e| u32::from(e.code()), u32::from);
        if let Ok(t) = u.to_uri_text() {
            acc ^= uvh_uri_text_as_str(&t);
        }
        let r = u.to_uri_ref();
        acc ^= u32::from(r.is_valid()) ^ UUri::from(UUriRef::from(&u)).uentity_id();
    }
    if let Ok(a) = AuthorityName::from_utf8_bytes(black_box(host)) {
        acc ^= uvh_authority_as_str(&a);
        if let Ok(u) = UUri::new(a, EntityId::from_parts(0x10AB, 1), 1, 0x8001) {
            acc ^= u32::from(u.is_concrete()) ^ u32::from(u.is_event());
        }
    }
    if let Ok(buf) = UriTextBuf::from_bytes(black_box(host)) {
        acc ^= uvh_uri_text_as_str(&buf);
    }
    acc ^ black_box(text_str)
        .parse::<UUri>()
        .map_or_else(|e: UUriError| u32::from(e.code()), |u| u.uentity_id())
}

#[no_mangle]
#[inline(never)]
pub fn audit_attributes_and_text(raw_kind: i32, wide_enc: u32, token: &[u8], trace: &[u8]) -> u32 {
    let mut acc = 0u32;
    if let Ok(Some(k)) = UMessageType::from_i32(black_box(raw_kind)) {
        acc ^= k.to_i32() as u32 ^ k.as_cloud_event_str().len() as u32;
    }
    if let Ok(p) = UPriority::from_i32(black_box(raw_kind)) {
        acc ^= UPriority::originate(p).to_i32() as u32;
    }
    if let Ok(e) = EncodingId::from_u32(black_box(wide_enc)) {
        acc ^= e.to_u32() ^ u32::from(matches!(e.class(), EncodingClass::Reserved));
    }
    acc ^= u32::from(ct_eq_bytes(black_box(token), black_box(b"bearer")));
    if let Ok(mut tb) = TokenBuf::<64>::from_bytes(black_box(token)) {
        acc ^= tb.len() as u32 ^ u32::from(tb.ct_eq_bytes(black_box(b"bearer")));
        tb.clear();
    }
    if let Ok(tp) = TraceParent::<64>::from_bytes(black_box(trace)) {
        acc ^= tp.len() as u32
            ^ u32::from(tp.is_valid(TraceRules::KnownPrefix))
            ^ u32::from(
                tp.validate(TraceRules::NonEmptyExtension) == Err(TraceParentError::EmptyExtension),
            );
    }
    let sink_ok = AuthoritySink::new(&TOPIC_URI).is_err();
    let ep_err = TopicAddress::new(&CALLER_URI).map_or_else(
        |e| match e {
            EndpointError::Malformed(u) => u32::from(u.code()),
            _ => 40,
        },
        |_| 0,
    );
    let _ = UAttributesError::TokenTooLong;
    acc ^ u32::from(sink_ok) ^ ep_err
}

#[no_mangle]
#[inline(never)]
pub fn audit_platform(seed: u32) -> u32 {
    let profile = TargetProfile::HOST;
    let mut acc = profile.width.bits() ^ u32::from(profile.endian.is_little());
    acc ^= u32::from(Endian::from_little_endian(seed & 1 == 0).is_little());
    acc ^= u32::from(extent_fits(WordWidth::Bits32, 0x1000, u64::from(seed)));
    acc ^= u64_to_usize(u64::from(seed)).unwrap_or(0) as u32;
    acc ^= usize_to_u32(u32_to_usize(seed)).unwrap_or(0);
    acc ^= usize_to_u64(u32_to_usize(seed)) as u32;
    if let Some(a) = PowerOfTwoAlign::new(black_box(8)) {
        acc ^= a.bytes()
            ^ a.round_up_u64(u64::from(seed)).unwrap_or(0) as u32
            ^ a.round_up_usize(seed as usize).unwrap_or(0) as u32
            ^ u32::from(a.sum_is_aligned_u64(0x1000, u64::from(seed)));
    }
    if let Some(cap) = capacity_profile::<Ecu>(4, 64, 4, 4, 4096) {
        acc ^= cap.token ^ cap.trace ^ cap.stack_bytes;
    }
    acc ^ LOOPBACK_ALIGN
}

#[no_mangle]
#[inline(never)]
pub fn audit_lease_table(seed: u32) -> u32 {
    let origin = TransportOrigin(seed | 1);
    let route = RouteHandle::new(origin, 0, 0);
    let mut table = LeaseTable::<2>::EMPTY;
    let mut acc = u32::from(table.bind_origin_pristine(origin).is_ok());
    if let Ok(tx) = table.reserve(route, 32) {
        acc ^= u32::from(table.state(0) == Some(LeaseState::Reserved));
        acc ^= u32::from(table.commit(tx, 16).is_ok());
    }
    let mark = table.drain_mark();
    if let Some(rx) = table.take_ready(route, mark) {
        acc ^= table.ready_len(&rx).unwrap_or(0);
        acc ^= u32::from(table.release(rx).is_ok());
    }
    let foreign = TxReservation::issue(TransportOrigin(99), 0, 0, 16);
    if let Err(err) = table.abort(foreign) {
        let status: UStatusCode = err.status();
        acc ^= status.raw_code() as u32 ^ u32::from(err.into_token().is_some());
    }
    let foreign_rx = RxLease::issue(TransportOrigin(99), 0, 0);
    if let Err(err) = table.release(foreign_rx) {
        let status: UStatusCode = err.into();
        acc ^= status.raw_code() as u32;
    }
    let _ = LeaseError::<u32>::consumed(UStatusCode::INTERNAL);
    acc ^ (table.free_slots() as u32)
}

#[no_mangle]
#[inline(never)]
pub fn audit_wire_and_frame(storage: &mut AuditStorage, seed: u32) -> u32 {
    let codec = ProbePairCodec(WireFormatId(9));
    let env = ProbeXorEnvelope { magic: 0xA5 };
    let msg = (seed as u16, seed.rotate_left(7));
    let mut acc = 0u32;
    if let Ok(n) = encode_framed(&codec, &env, &msg, &mut storage.wire_buf) {
        acc ^= n as u32;
        if let Some(framed) = storage.wire_buf.get(..n) {
            let mut decoded = (0u16, 0u32);
            if decode_framed(&codec, &env, framed, &mut decoded).is_ok() {
                acc ^= u32::from(decoded.0) ^ decoded.1;
            }
        }
    }
    if let Ok(n) = encode_framed(&codec, &NoEnvelope, &msg, &mut storage.wire_buf) {
        if let Some(raw) = storage.wire_buf.get(..n) {
            let mut decoded = (0u16, 0u32);
            if decode_framed(&codec, &NoEnvelope, raw, &mut decoded).is_ok() {
                acc ^= decoded.1;
            }
        }
    }
    let hdr_codec = ProbeHeaderCodec { id: SAMPLE_ID };
    if let Ok(view) = UAttributesRef::publish(SAMPLE_ID, TOPIC_ADDR) {
        let view = view.with_encoding(EncodingId(1));
        if storage.compact_attrs.copy_from_raw_ref(&view).is_ok() {
            if let Ok(n) = encode_framed(
                &hdr_codec,
                &NoEnvelope,
                &storage.compact_attrs,
                &mut storage.wire_buf,
            ) {
                if let Some(encoded) = storage.wire_buf.get(..n) {
                    if storage
                        .compact_frame
                        .decode_attributes_into(&hdr_codec, encoded, Some(4))
                        .is_ok()
                    {
                        let rx_hdr = RxHeader::from_meta(&storage.compact_frame);
                        acc ^=
                            rx_hdr.payload_len().unwrap_or(0) ^ u32::from(rx_hdr.wire_format().0);
                    }
                }
            }
        }
    }
    storage.compact_attrs.clear();
    storage.compact_frame.clear();
    acc
}

#[no_mangle]
#[inline(never)]
pub fn audit_tx_rx_and_umessage(storage: &mut AuditStorage, seed: u32) -> u32 {
    let mut acc = 0u32;
    let bus = &mut storage.compact_bus;
    if bus.is_pristine() {
        let _ = bus.bind_origin(TransportOrigin(3));
    }
    let spec = RouteSpec::new(&TOPIC_URI, None, WireFormatId(1));
    let Ok(route) = bus.prepare_tx(spec, BIDI_SETUP) else {
        return 1;
    };
    let tx_r = TxRoute::new(route);
    let rx_r = RxRoute::new(route);
    let bidi_r = BidiRoute::new(route);
    acc ^= tx_r.handle().index() ^ rx_r.handle().index() ^ bidi_r.handle().index();

    let payload = seed.to_le_bytes();
    if let Ok(msg) = UMessage::publish(SAMPLE_ID, TOPIC_ADDR) {
        let msg = msg
            .with_priority(UPriority::CS3)
            .with_ttl(TtlMs::SEC_1)
            .with_payload(EncodingId(1), &payload);
        acc ^= u32::from(msg.can_send());
        if bus.send(route, &msg, WireFormatId(1)).is_ok() {
            let mark: DrainMark = bus.drain_mark();
            if let Ok(Some(len)) = bus.recv(route, mark, |rx| Ok(rx.payload_len().unwrap_or(0))) {
                acc ^= len as u32;
            }
        }
    }

    // Zero-copy send_with + encode_framed -> poll + decode_framed + release.
    let codec = ProbePairCodec(WireFormatId(9));
    let env = ProbeXorEnvelope { magic: 0x5A };
    let wire_spec = RouteSpec::new(&TOPIC_URI, None, WireFormatId(9));
    if let Ok(wroute) = bus.prepare_rx(wire_spec, BIDI_SETUP) {
        if let Ok(view) = UAttributesRef::publish(SAMPLE_ID, TOPIC_ADDR) {
            let view = view.with_encoding(EncodingId(1));
            if let Ok(meta) = FrameMetaRef::for_len(&view, Some(16), WireFormatId(9)) {
                let pair = (seed as u16, seed);
                if bus
                    .send_with(wroute, &meta, |slot| {
                        encode_framed(&codec, &env, &pair, slot)
                    })
                    .is_ok()
                {
                    let mark = bus.drain_mark();
                    if let Ok(Some(lease)) = bus.poll(wroute, mark) {
                        acc ^= u32::from(bus.verify_loan_tail_wiped(&lease));
                        if let Ok(Some(bytes)) = bus.payload(&lease) {
                            let mut out = (0u16, 0u32);
                            if decode_framed(&codec, &env, bytes, &mut out).is_ok() {
                                acc ^= out.1;
                            }
                        }
                        let _ = bus.release(lease);
                    }
                }
            }
        }
        let _ = bus.retire_rx(wroute);
    }

    let _ = bus.retire_tx(route);
    acc ^ u32::from(bus.verify_free_slots_wiped())
}

#[no_mangle]
#[inline(never)]
pub fn audit_ecu_rpc_and_profiles(storage: &mut AuditStorage, seed: u32) -> u32 {
    let mut acc = 0u32;
    let bus = &mut storage.ecu_bus;
    if bus.is_pristine() {
        let _ = bus.bind_origin(TransportOrigin(5));
    }
    let req_spec = RouteSpec::new(&CALLER_URI, Some(&METHOD_URI), WireFormatId(1));
    let res_spec = RouteSpec::new(&METHOD_URI, Some(&CALLER_URI), WireFormatId(1));
    let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        64,
    ) else {
        return 1;
    };
    let setup = setup.with_sizing(PayloadSizing::Bounded);
    if let (Ok(req_r), Ok(res_r)) = (
        bus.prepare_tx(req_spec, setup),
        bus.prepare_tx(res_spec, setup),
    ) {
        let body = seed.to_be_bytes();
        if let Ok(req) = UMessage::request(SAMPLE_ID, CALLER_ADDR, METHOD_ADDR, TtlMs::SEC_1) {
            let req = req
                .with_token(b"ecu-bearer")
                .with_payload(EncodingId(1), &body);
            let _ = bus.send(req_r, &req, WireFormatId(1));
        }
        let m1 = bus.drain_mark();
        let captured = &mut storage.ecu_attrs;
        let _ = bus.recv(req_r, m1, |incoming| {
            if let Some(hdr) = incoming.attributes() {
                let _ = captured.copy_from_raw_ref(hdr);
            }
            Ok(incoming.payload_len().unwrap_or(0))
        });
        if let Ok(reply) = UMessage::response(REPLY_ID, &captured.as_attributes_ref()) {
            let reply = reply
                .with_commstatus(UStatusCode::OK)
                .with_payload(EncodingId(1), &body);
            let _ = bus.send(res_r, &reply, WireFormatId(1));
        }
        let m2 = bus.drain_mark();
        if let Ok(Some(ok)) = bus.recv(
            res_r,
            m2,
            |rx| Ok(rx.kind() == Some(UMessageType::Response)),
        ) {
            acc ^= u32::from(ok);
        }
        let _ = bus.retire_tx(req_r);
        let _ = bus.retire_tx(res_r);
    }

    // Exercise profile widening across all 6 profiles in BSS storage (0 stack copies).
    if let Ok(view) = UAttributesRef::publish(SAMPLE_ID, TOPIC_ADDR) {
        let view = view.with_encoding(EncodingId(1));
        let _ = storage.compact_attrs.copy_from_raw_ref(&view);
        let _ = storage
            .compact_frame
            .init_validated(&view, Some(4), WireFormatId(1));
        widen_attributes_into::<Compact, Traced>(&storage.compact_attrs, &mut storage.traced_attrs);
        widen_attributes_into::<Traced, Narrow>(&storage.traced_attrs, &mut storage.narrow_attrs);
        widen_attributes_into::<Narrow, Ecu>(&storage.narrow_attrs, &mut storage.ecu_attrs);
        widen_attributes_into::<Ecu, Standard>(&storage.ecu_attrs, &mut storage.std_attrs);
        widen_attributes_into::<Standard, LargeTokenProfile>(
            &storage.std_attrs,
            &mut storage.large_attrs,
        );
        widen_frame_into::<Compact, Traced>(&storage.compact_frame, &mut storage.traced_frame);
        widen_frame_into::<Traced, Narrow>(&storage.traced_frame, &mut storage.narrow_frame);
        widen_frame_into::<Narrow, Ecu>(&storage.narrow_frame, &mut storage.ecu_frame);
        widen_frame_into::<Ecu, Standard>(&storage.ecu_frame, &mut storage.std_frame);
        widen_frame_into::<Standard, LargeTokenProfile>(
            &storage.std_frame,
            &mut storage.large_frame,
        );
        acc ^= u32::from(
            Standard::as_frame_ref(&storage.std_frame)
                .payload_len()
                .unwrap_or(0),
        );
        Standard::clear_attributes(&mut storage.std_attrs);
        Standard::clear_frame(&mut storage.std_frame);
        storage.large_attrs.clear();
        storage.large_frame.clear();
        storage.ecu_attrs.clear();
        storage.ecu_frame.clear();
        storage.narrow_attrs.clear();
        storage.narrow_frame.clear();
        storage.traced_attrs.clear();
        storage.traced_frame.clear();
        storage.compact_attrs.clear();
        storage.compact_frame.clear();
    }
    bus.clear_all();
    acc ^ u32::from(bus.verify_free_slots_wiped())
}

pub fn up_audit_entry() {
    let seed = black_box(7u32);
    let mut hex_out = [0u8; 8];
    let details_a: &[&[u8]] = &[b"alpha"];
    let details_b: &[&[u8]] = &[b"beta"];
    let trace = black_box(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
    let token = black_box(b"bearer");
    let seed10 = black_box([0x02u8, 0xA5, 0xF0, 0x0D, 0x11, 0x22, 0x33, 0x44, 0x55, 0xF1]);

    black_box(audit_code(black_box(14)));
    black_box(audit_status(
        black_box(5),
        black_box("missing"),
        details_a,
        details_b,
    ));
    black_box(audit_hex(
        black_box(0xA5),
        black_box(b"a5"),
        black_box(b"10AB"),
        black_box(0x10AB),
        &mut hex_out,
    ));
    black_box(audit_uuid(
        black_box(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f"),
        black_box("0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f"),
        black_box(&[SAMPLE_ID.msb(), SAMPLE_ID.lsb()]),
        black_box(Some(1000)),
        black_box(1_800_000_000_000),
    ));
    black_box(audit_time_and_issuer(
        black_box(1_800_000_000_000),
        black_box(500),
        black_box(1000),
        &seed10,
    ));
    black_box(audit_uri(
        black_box(b"//vehicle-1/10AB/1/1/8001"),
        black_box(b"//*/FFFF/FFFF/FF/FFFF"),
        black_box(b"vehicle-1"),
        black_box("/10AB/1/1/8001"),
    ));
    black_box(audit_attributes_and_text(
        black_box(1),
        black_box(1),
        token,
        trace,
    ));
    black_box(audit_platform(seed));
    black_box(audit_lease_table(seed));
    black_box(with_bss(|storage| {
        let a = audit_wire_and_frame(storage, seed);
        let b = audit_tx_rx_and_umessage(storage, seed);
        let c = audit_ecu_rpc_and_profiles(storage, seed);
        a ^ b ^ c
    }));
}
