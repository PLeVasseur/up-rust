// SPDX-License-Identifier: Apache-2.0
//! URI string parsing (`UUri.parse?` in `UPProtocol.Spec.Basics.UUri`).

use super::{
    authority, byte_or, host, read_usize_or, write_usize, AuthorityName, EntityId, UUri, UUriError,
    MAX_AUTHORITY_LEN,
};

fn is_valid_scheme_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start > stop || stop > bytes.len() {
        return false;
    }
    let span_len = stop.wrapping_sub(start);
    if span_len == 0 {
        return true;
    }
    if span_len != 3 {
        return false;
    }
    let b0 = match bytes.get(start) {
        Some(&x) => x,
        None => return false,
    };
    let b1 = match bytes.get(start.wrapping_add(1)) {
        Some(&x) => x,
        None => return false,
    };
    let b2 = match bytes.get(start.wrapping_add(2)) {
        Some(&x) => x,
        None => return false,
    };
    (b0 == b'u' || b0 == b'U') && (b1 == b'p' || b1 == b'P') && b2 == b':'
}

fn parse_hex_u16_range(bytes: &[u8], start: usize, stop: usize, max_width: usize) -> Option<u16> {
    if start >= stop || stop > bytes.len() {
        return None;
    }
    let span_len = stop.wrapping_sub(start);
    if span_len > max_width || max_width > 4 {
        return None;
    }
    let mut acc: u16 = 0;
    let mut valid = true;
    let mut idx = start;
    while idx < stop && valid {
        let cur = byte_or(bytes, idx, 0);
        if host::is_hex_digit(cur) {
            acc = acc
                .wrapping_shl(4)
                .wrapping_add(host::hex_nibble_value(cur) as u16);
        } else {
            valid = false;
        }
        idx = idx.wrapping_add(1);
    }
    if valid {
        Some(acc)
    } else {
        None
    }
}

/// Parse a uProtocol URI byte string into a checked [`UUri`] (`UUri.parse?`).
///
/// Accepts scheme-less (`/t/i/v/r`, `//auth/t/i/v/r`) and case-insensitive
/// `up:` forms, enforcing the sealed authority grammar, `<= 128`-byte authority
/// capacity, bounded hex segment widths (`4/4/2/4`), and nonzero `instance_id`.
#[must_use = "handle parsed UUri or parse error"]
fn parse_bytes(input: &[u8]) -> Result<UUri, UUriError> {
    let mut slashes = [0usize; 6];
    let mut slash_count: usize = 0;
    let mut idx: usize = 0;
    while idx < input.len() {
        let cur = match input.get(idx) {
            Some(&x) => x,
            None => return Err(UUriError::InvalidSyntax),
        };
        if cur == b'/' {
            if slash_count >= 6 {
                return Err(UUriError::InvalidSyntax);
            }
            let _ = write_usize(&mut slashes, slash_count, idx);
            slash_count = slash_count.wrapping_add(1);
        }
        idx = idx.wrapping_add(1);
    }

    if slash_count == 4 {
        let s0 = read_usize_or(&slashes, 0);
        let s1 = read_usize_or(&slashes, 1);
        let s2 = read_usize_or(&slashes, 2);
        let s3 = read_usize_or(&slashes, 3);
        if !is_valid_scheme_range(input, 0, s0) {
            return Err(UUriError::InvalidSyntax);
        }
        let type_id = match parse_hex_u16_range(input, s0.wrapping_add(1), s1, 4) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        let instance_id = match parse_hex_u16_range(input, s1.wrapping_add(1), s2, 4) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        let major = match parse_hex_u16_range(input, s2.wrapping_add(1), s3, 2) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        let resource_id = match parse_hex_u16_range(input, s3.wrapping_add(1), input.len(), 4) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        if instance_id == 0 {
            return Err(UUriError::ZeroInstanceId);
        }
        let [major_u8, _] = major.to_le_bytes();
        let entity_id = EntityId::from_parts(type_id, instance_id);
        Ok(UUri::from_packed_fields(
            AuthorityName::empty(),
            entity_id,
            major_u8,
            resource_id,
        ))
    } else if slash_count == 6 {
        let s0 = read_usize_or(&slashes, 0);
        let s1 = read_usize_or(&slashes, 1);
        let s2 = read_usize_or(&slashes, 2);
        let s3 = read_usize_or(&slashes, 3);
        let s4 = read_usize_or(&slashes, 4);
        let s5 = read_usize_or(&slashes, 5);
        if !is_valid_scheme_range(input, 0, s0) {
            return Err(UUriError::InvalidSyntax);
        }
        if s0.wrapping_add(1) != s1 {
            return Err(UUriError::InvalidSyntax);
        }
        let host_start = s1.wrapping_add(1);
        if host_start >= s2 {
            return Err(UUriError::InvalidAuthority);
        }
        let host_len = s2.wrapping_sub(host_start);
        if host_len > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        if !host::is_valid_host_range(input, host_start, s2) {
            return Err(UUriError::InvalidAuthority);
        }
        let type_id = match parse_hex_u16_range(input, s2.wrapping_add(1), s3, 4) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        let instance_id = match parse_hex_u16_range(input, s3.wrapping_add(1), s4, 4) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        let major = match parse_hex_u16_range(input, s4.wrapping_add(1), s5, 2) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        let resource_id = match parse_hex_u16_range(input, s5.wrapping_add(1), input.len(), 4) {
            Some(v) => v,
            None => return Err(UUriError::InvalidSyntax),
        };
        if instance_id == 0 {
            return Err(UUriError::ZeroInstanceId);
        }
        let auth = match authority::copy_authority_range(input, host_start, s2) {
            Ok(a) => a,
            Err(err) => return Err(err),
        };
        let [major_u8, _] = major.to_le_bytes();
        let entity_id = EntityId::from_parts(type_id, instance_id);
        Ok(UUri::from_packed_fields(
            auth,
            entity_id,
            major_u8,
            resource_id,
        ))
    } else {
        Err(UUriError::InvalidSyntax)
    }
}

impl UUri {
    /// Parse URI text into a checked [`UUri`] (`UUri.parse?`).
    ///
    /// Accepts `/t/i/v/r`, `//authority/t/i/v/r` and the same forms after a
    /// case-insensitive `up:` scheme. Segments are one to four (major: one
    /// or two) hexadecimal digits of either case.
    ///
    /// ```
    /// use up_core::uri::{UUri, UUriError};
    ///
    /// let address = UUri::parse(b"UP://host.example/a/1/ff/0")?;
    /// assert_eq!(address.uentity_major_version(), 0xFF);
    /// assert_eq!("up://host.example/A/1/FF/0".parse(), Ok(address));
    /// assert_eq!(UUri::parse(b"/a/0/1/0"), Err(UUriError::ZeroInstanceId));
    /// assert_eq!(UUri::parse(b"up:/a/1/1/0?q"), Err(UUriError::InvalidSyntax));
    /// # Ok::<(), UUriError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::InvalidSyntax`] for a bad scheme, slash layout or segment,
    /// [`UUriError::InvalidAuthority`] or [`UUriError::AuthorityTooLong`] for a
    /// bad authority, and [`UUriError::ZeroInstanceId`] for instance zero.
    #[must_use = "handle parsed UUri or parse error"]
    pub fn parse(input: &[u8]) -> Result<Self, UUriError> {
        parse_bytes(input)
    }
}

impl core::str::FromStr for UUri {
    type Err = UUriError;

    /// [`UUri::parse`] on the text's bytes.
    fn from_str(text: &str) -> Result<Self, UUriError> {
        UUri::parse(text.as_bytes())
    }
}
