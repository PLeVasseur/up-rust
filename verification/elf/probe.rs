// SPDX-License-Identifier: Apache-2.0
//! check-target-elf probe for up-core C4 (status, hex) and C5 (uuid, issuer).
//! Opaque inputs keep every public operation in the linked image.

use core::hint::black_box;
use core::str::FromStr;
use up_core::hex;
use up_core::{RefusalCode, UCode, UStatus, UStatusCode};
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

/// Entry driven by the harness runtime; black_box keeps every probe live.
pub fn uvh_audit_entry() {
    let mut out = [0u8; 16];
    let d: &[&[u8]] = &[b"a"];
    black_box(audit_code(black_box(7)));
    black_box(audit_status(black_box(5), black_box("m"), black_box(d), black_box(d)));
    black_box(audit_hex_scalar(black_box(0x3c), black_box(&[b'4', b'f'])));
    black_box(audit_hex_field(black_box(b"beef"), black_box(0x1234)));
    black_box(audit_hex_slices(black_box(b"\x01\x02"), black_box(b"0a0b"), black_box(&mut out)));
    let text = b"0189c7a6-8a3c-7123-b456-789abcdef012";
    let words = [0x0189_c7a6_8a3c_7123, 0xb456_789a_bcde_f012];
    black_box(audit_uuid(black_box(text), black_box(&words), black_box(Some(100)), black_box(1101)));
    black_box(audit_uuid_str(black_box("0189c7a6-8a3c-7123-b456-789abcdef012")));
    black_box(audit_issuer(black_box(1000), black_box(5), black_box(42), black_box(1)));
}
