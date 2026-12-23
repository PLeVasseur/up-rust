// SPDX-License-Identifier: Apache-2.0
//! Sealed RFC 3986 host, IPv4, IPv6, IPvFuture, and hex character grammar
//! refined against `UPProtocol.Spec.Basics.{UUri,Hex}`.

use super::{byte_or, WILDCARD_AUTHORITY_BYTE};
use crate::hex;

pub(crate) fn is_ascii_digit(byte: u8) -> bool {
    byte.wrapping_sub(b'0') < 10
}

pub(crate) fn is_ascii_lower(byte: u8) -> bool {
    byte.wrapping_sub(b'a') < 26
}

pub(crate) fn is_ascii_upper(byte: u8) -> bool {
    byte.wrapping_sub(b'A') < 26
}

/// Either-case hexadecimal digit (`Char.isHexDigit`), through [`hex::decode_nibble`].
pub(crate) fn is_hex_digit(byte: u8) -> bool {
    hex::decode_nibble(byte).is_ok()
}

/// The value of a hexadecimal digit (`Hex.value`), through [`hex::decode_nibble`];
/// zero for any other byte.
pub(crate) fn hex_nibble_value(byte: u8) -> u8 {
    hex::decode_nibble(byte).unwrap_or(0)
}

/// The uppercase digit of the low nibble (`Hex.digit false`), through
/// [`hex::encode_nibble_upper`]. The masked nibble is at most 15, so the
/// fallback is unreachable.
pub(crate) fn upper_hex_byte(nibble: u8) -> u8 {
    hex::encode_nibble_upper(nibble & 0x0F).unwrap_or(b'0')
}

pub(crate) fn is_host_char(byte: u8) -> bool {
    is_ascii_lower(byte) || is_ascii_digit(byte) || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

pub(crate) fn is_ipv_future_tail_char(byte: u8) -> bool {
    is_host_char(byte)
        || is_ascii_upper(byte)
        || matches!(
            byte,
            b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':'
        )
}

pub(crate) fn is_valid_ipv4_octet_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start >= stop || stop > bytes.len() {
        return false;
    }
    let span_len = stop.wrapping_sub(start);
    if span_len > 3 {
        return false;
    }
    let d0 = match bytes.get(start) {
        Some(&x) => x,
        None => return false,
    };
    if !is_ascii_digit(d0) {
        return false;
    }
    if span_len == 1 {
        return true;
    }
    if d0 == b'0' {
        return false;
    }
    let d1 = match bytes.get(start.wrapping_add(1)) {
        Some(&x) => x,
        None => return false,
    };
    if !is_ascii_digit(d1) {
        return false;
    }
    if span_len == 2 {
        return true;
    }
    let d2 = match bytes.get(start.wrapping_add(2)) {
        Some(&x) => x,
        None => return false,
    };
    if !is_ascii_digit(d2) {
        return false;
    }
    let v0 = (d0.wrapping_sub(b'0') as u16).wrapping_mul(100);
    let v1 = (d1.wrapping_sub(b'0') as u16).wrapping_mul(10);
    let v2 = d2.wrapping_sub(b'0') as u16;
    v0.wrapping_add(v1).wrapping_add(v2) < 256
}

pub(crate) fn is_valid_ipv4_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start > stop || stop > bytes.len() {
        return false;
    }
    let mut seg_start = start;
    let mut dots: usize = 0;
    let mut idx = start;
    while idx < stop {
        let cur = match bytes.get(idx) {
            Some(&x) => x,
            None => return false,
        };
        if cur == b'.' {
            if dots >= 3 || !is_valid_ipv4_octet_range(bytes, seg_start, idx) {
                return false;
            }
            dots = dots.wrapping_add(1);
            seg_start = idx.wrapping_add(1);
        }
        idx = idx.wrapping_add(1);
    }
    dots == 3 && is_valid_ipv4_octet_range(bytes, seg_start, stop)
}

fn all_hex_digits(bytes: &[u8], start: usize, stop: usize) -> bool {
    let mut idx = start;
    let mut valid = true;
    while idx < stop && valid {
        let cur = byte_or(bytes, idx, 0);
        if !is_hex_digit(cur) {
            valid = false;
        }
        idx = idx.wrapping_add(1);
    }
    valid
}

pub(crate) fn is_valid_h16_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start >= stop || stop > bytes.len() {
        return false;
    }
    let span_len = stop.wrapping_sub(start);
    if span_len > 4 {
        return false;
    }
    all_hex_digits(bytes, start, stop)
}

pub(crate) fn count_ipv6_groups_range(
    bytes: &[u8],
    start: usize,
    stop: usize,
    allow_v4: bool,
) -> Option<usize> {
    if start > stop || stop > bytes.len() {
        return None;
    }
    if start == stop {
        return Some(0);
    }
    let mut seg_start = start;
    let mut count: usize = 0;
    let mut idx = start;
    while idx < stop {
        let cur = match bytes.get(idx) {
            Some(&x) => x,
            None => return None,
        };
        if cur == b':' {
            if !is_valid_h16_range(bytes, seg_start, idx) {
                return None;
            }
            count = count.wrapping_add(1);
            seg_start = idx.wrapping_add(1);
        }
        idx = idx.wrapping_add(1);
    }
    if is_valid_h16_range(bytes, seg_start, stop) {
        Some(count.wrapping_add(1))
    } else if allow_v4 && is_valid_ipv4_range(bytes, seg_start, stop) {
        Some(count.wrapping_add(2))
    } else {
        None
    }
}

fn find_double_colon(bytes: &[u8], start: usize, stop: usize) -> Option<usize> {
    if start > stop || stop > bytes.len() || stop.wrapping_sub(start) < 2 {
        return None;
    }
    let limit = stop.wrapping_sub(1);
    let mut idx = start;
    while idx < limit {
        let b0 = match bytes.get(idx) {
            Some(&x) => x,
            None => return None,
        };
        let b1 = match bytes.get(idx.wrapping_add(1)) {
            Some(&x) => x,
            None => return None,
        };
        if b0 == b':' && b1 == b':' {
            return Some(idx);
        }
        idx = idx.wrapping_add(1);
    }
    None
}

pub(crate) fn is_valid_ipv6_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start > stop || stop > bytes.len() {
        return false;
    }
    match find_double_colon(bytes, start, stop) {
        None => matches!(count_ipv6_groups_range(bytes, start, stop, true), Some(8)),
        Some(pos) => {
            let right_start = pos.wrapping_add(2);
            let None = find_double_colon(bytes, right_start, stop) else {
                return false;
            };
            let left_count = match count_ipv6_groups_range(bytes, start, pos, false) {
                Some(v) => v,
                None => return false,
            };
            let right_count = match count_ipv6_groups_range(bytes, right_start, stop, true) {
                Some(v) => v,
                None => return false,
            };
            left_count < 8 && right_count < 8usize.wrapping_sub(left_count)
        }
    }
}

fn scan_hex_stop(bytes: &[u8], start: usize, stop: usize) -> usize {
    let mut idx = start;
    let mut scanning = true;
    while idx < stop && scanning {
        let cur = byte_or(bytes, idx, 0);
        if is_hex_digit(cur) {
            idx = idx.wrapping_add(1);
        } else {
            scanning = false;
        }
    }
    idx
}

fn all_ipv_future_tail(bytes: &[u8], start: usize, stop: usize) -> bool {
    let mut idx = start;
    let mut valid = true;
    while idx < stop && valid {
        let cur = byte_or(bytes, idx, 0);
        if !is_ipv_future_tail_char(cur) {
            valid = false;
        }
        idx = idx.wrapping_add(1);
    }
    valid
}

pub(crate) fn is_valid_ipv_future_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start >= stop || stop > bytes.len() {
        return false;
    }
    let first = match bytes.get(start) {
        Some(&x) => x,
        None => return false,
    };
    if first != b'v' && first != b'V' {
        return false;
    }
    let ver_start = start.wrapping_add(1);
    let dot_pos = scan_hex_stop(bytes, ver_start, stop);
    if dot_pos == ver_start || dot_pos >= stop {
        return false;
    }
    let dot = match bytes.get(dot_pos) {
        Some(&x) => x,
        None => return false,
    };
    if dot != b'.' {
        return false;
    }
    let tail_start = dot_pos.wrapping_add(1);
    if tail_start >= stop {
        return false;
    }
    all_ipv_future_tail(bytes, tail_start, stop)
}

fn all_host_chars(bytes: &[u8], start: usize, stop: usize) -> bool {
    let mut idx = start;
    let mut valid = true;
    while idx < stop && valid {
        let cur = byte_or(bytes, idx, 0);
        if !is_host_char(cur) {
            valid = false;
        }
        idx = idx.wrapping_add(1);
    }
    valid
}

pub(crate) fn is_valid_host_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start >= stop || stop > bytes.len() {
        return false;
    }
    let span_len = stop.wrapping_sub(start);
    let first = match bytes.get(start) {
        Some(&x) => x,
        None => return false,
    };
    let last = match bytes.get(stop.wrapping_sub(1)) {
        Some(&x) => x,
        None => return false,
    };
    if first == b'[' && last == b']' {
        let inner_start = start.wrapping_add(1);
        let inner_stop = stop.wrapping_sub(1);
        if inner_start > inner_stop {
            return false;
        }
        return is_valid_ipv6_range(bytes, inner_start, inner_stop)
            || is_valid_ipv_future_range(bytes, inner_start, inner_stop);
    }
    if span_len == 1 && first == WILDCARD_AUTHORITY_BYTE {
        return true;
    }
    all_host_chars(bytes, start, stop)
}

pub(crate) fn is_valid_host(bytes: &[u8]) -> bool {
    is_valid_host_range(bytes, 0, bytes.len())
}
