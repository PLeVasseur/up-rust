// SPDX-License-Identifier: Apache-2.0
//! check-target-elf probe for up-core C4 (adapted from the slice's elf/audit.rs).
//! Opaque inputs keep every public operation in the linked image.

use core::hint::black_box;
use up_core::hex;
use up_core::{RefusalCode, UCode, UStatus, UStatusCode};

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

/// Entry driven by the harness runtime; black_box keeps every probe live.
pub fn uvh_audit_entry() {
    let mut out = [0u8; 16];
    let d: &[&[u8]] = &[b"a"];
    black_box(audit_code(black_box(7)));
    black_box(audit_status(black_box(5), black_box("m"), black_box(d), black_box(d)));
    black_box(audit_hex_scalar(black_box(0x3c), black_box(&[b'4', b'f'])));
    black_box(audit_hex_field(black_box(b"beef"), black_box(0x1234)));
    black_box(audit_hex_slices(black_box(b"\x01\x02"), black_box(b"0a0b"), black_box(&mut out)));
}
