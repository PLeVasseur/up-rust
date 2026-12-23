// SPDX-License-Identifier: Apache-2.0
//! Canonical uppercase URI text rendering (`UUri.canonical?` in `UPProtocol.Spec.Basics.UUri`).

use super::{
    array_byte_or, authority, byte_or, host, write_byte, UUri, UUriError, MAX_AUTHORITY_LEN,
    MAX_URI_TEXT_LEN,
};

/// Fixed-capacity rendered canonical URI text buffer (`octets[0..byte_len]`).
///
/// Representation fields are private so safe callers cannot forge an
/// over-capacity length. Not `Copy`:
///
/// ```compile_fail,E0382
/// let text = up_core::UUri::any().to_uri_text()?;
/// let moved = text;
/// assert_eq!(text.as_str(), moved.as_str());
/// # Ok::<(), up_core::UUriError>(())
/// ```
#[must_use]
#[derive(Clone)]
pub struct UriTextBuf {
    octets: [u8; MAX_URI_TEXT_LEN],
    byte_len: u8,
}

impl UriTextBuf {
    /// Construct a [`UriTextBuf`] from a valid UTF-8 byte slice of length
    /// `<= MAX_URI_TEXT_LEN` (160). Rejects invalid UTF-8 and over-capacity slices
    /// explicitly without silent clamping.
    ///
    /// # Errors
    ///
    /// [`UUriError::InvalidUtf8`] or [`UUriError::TextTooLong`].
    #[must_use = "check for UTF-8 or URI text capacity error"]
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, UUriError> {
        if !authority::is_valid_utf8(bytes) {
            return Err(UUriError::InvalidUtf8);
        }
        if bytes.len() > MAX_URI_TEXT_LEN {
            return Err(UUriError::TextTooLong);
        }
        let mut buf = [0u8; MAX_URI_TEXT_LEN];
        let mut idx: usize = 0;
        let mut copied = true;
        while idx < bytes.len() && copied {
            let cur = byte_or(bytes, idx, 0);
            let wrote = write_byte(&mut buf, idx, cur);
            if !wrote {
                copied = false;
            }
            idx = idx.wrapping_add(1);
        }
        if !copied {
            return Err(UUriError::TextTooLong);
        }
        Ok(Self {
            octets: buf,
            byte_len: bytes.len() as u8,
        })
    }

    /// Declared byte length of this rendered URI text.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.byte_len as usize
    }

    /// True iff this buffer has length 0.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.byte_len == 0
    }

    /// The text's UTF-8 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self.octets.as_slice().get(..self.byte_len as usize) {
            Some(bytes) => bytes,
            // Unreachable: every constructor keeps `byte_len` within capacity.
            None => &[],
        }
    }

    /// The text. This decodes the bytes again; [`UriTextBuf::as_bytes`] does
    /// not.
    #[must_use]
    #[inline]
    pub fn as_str(&self) -> &str {
        match core::str::from_utf8(self.as_bytes()) {
            Ok(text) => text,
            // Unreachable: every constructor stores valid UTF-8.
            Err(_) => "",
        }
    }
}

fn write_short_hex_u16(
    buf: &mut [u8; MAX_URI_TEXT_LEN],
    pos: usize,
    value: u16,
) -> Result<usize, UUriError> {
    if value < 16 {
        if !write_byte(buf, pos, host::upper_hex_byte(value as u8)) {
            return Err(UUriError::TextTooLong);
        }
        Ok(pos.wrapping_add(1))
    } else if value < 256 {
        if !write_byte(buf, pos, host::upper_hex_byte(value.wrapping_shr(4) as u8)) {
            return Err(UUriError::TextTooLong);
        }
        if !write_byte(buf, pos.wrapping_add(1), host::upper_hex_byte(value as u8)) {
            return Err(UUriError::TextTooLong);
        }
        Ok(pos.wrapping_add(2))
    } else if value < 4096 {
        if !write_byte(buf, pos, host::upper_hex_byte(value.wrapping_shr(8) as u8)) {
            return Err(UUriError::TextTooLong);
        }
        if !write_byte(
            buf,
            pos.wrapping_add(1),
            host::upper_hex_byte(value.wrapping_shr(4) as u8),
        ) {
            return Err(UUriError::TextTooLong);
        }
        if !write_byte(buf, pos.wrapping_add(2), host::upper_hex_byte(value as u8)) {
            return Err(UUriError::TextTooLong);
        }
        Ok(pos.wrapping_add(3))
    } else {
        if !write_byte(buf, pos, host::upper_hex_byte(value.wrapping_shr(12) as u8)) {
            return Err(UUriError::TextTooLong);
        }
        if !write_byte(
            buf,
            pos.wrapping_add(1),
            host::upper_hex_byte(value.wrapping_shr(8) as u8),
        ) {
            return Err(UUriError::TextTooLong);
        }
        if !write_byte(
            buf,
            pos.wrapping_add(2),
            host::upper_hex_byte(value.wrapping_shr(4) as u8),
        ) {
            return Err(UUriError::TextTooLong);
        }
        if !write_byte(buf, pos.wrapping_add(3), host::upper_hex_byte(value as u8)) {
            return Err(UUriError::TextTooLong);
        }
        Ok(pos.wrapping_add(4))
    }
}

fn copy_authority_to_text(
    src: &[u8; MAX_AUTHORITY_LEN],
    span_len: usize,
    dst: &mut [u8; MAX_URI_TEXT_LEN],
    pos: usize,
) -> Result<usize, UUriError> {
    if span_len > MAX_AUTHORITY_LEN {
        return Err(UUriError::AuthorityTooLong);
    }
    let mut idx: usize = 0;
    let mut cursor = pos;
    let mut copied = true;
    while idx < span_len && copied {
        let cur = array_byte_or(src, idx, 0);
        let wrote = write_byte(dst, cursor, cur);
        if !wrote {
            copied = false;
        } else {
            cursor = cursor.wrapping_add(1);
            idx = idx.wrapping_add(1);
        }
    }
    if !copied {
        return Err(UUriError::TextTooLong);
    }
    Ok(cursor)
}

/// Render a well-formed [`UUri`] into its canonical uppercase URI string (`UUri.canonical?`).
#[must_use = "handle rendered UriTextBuf or validation error"]
fn render_to_buf(uuri: &UUri) -> Result<UriTextBuf, UUriError> {
    let auth_len = uuri.authority_field.byte_len as usize;
    if auth_len > MAX_AUTHORITY_LEN {
        return Err(UUriError::AuthorityTooLong);
    }
    if !uuri.authority_field.is_valid() {
        return Err(UUriError::InvalidAuthority);
    }
    if !uuri.entity_field.is_valid() {
        return Err(UUriError::ZeroInstanceId);
    }
    let mut buf = [0u8; MAX_URI_TEXT_LEN];
    if !write_byte(&mut buf, 0, b'u')
        || !write_byte(&mut buf, 1, b'p')
        || !write_byte(&mut buf, 2, b':')
    {
        return Err(UUriError::TextTooLong);
    }
    let mut pos: usize = 3;
    if auth_len > 0 {
        if !write_byte(&mut buf, pos, b'/') || !write_byte(&mut buf, pos.wrapping_add(1), b'/') {
            return Err(UUriError::TextTooLong);
        }
        pos = match copy_authority_to_text(
            &uuri.authority_field.octets,
            auth_len,
            &mut buf,
            pos.wrapping_add(2),
        ) {
            Ok(p) => p,
            Err(err) => return Err(err),
        };
    }
    if !write_byte(&mut buf, pos, b'/') {
        return Err(UUriError::TextTooLong);
    }
    pos = match write_short_hex_u16(&mut buf, pos.wrapping_add(1), uuri.uentity_type_id()) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    if !write_byte(&mut buf, pos, b'/') {
        return Err(UUriError::TextTooLong);
    }
    pos = match write_short_hex_u16(&mut buf, pos.wrapping_add(1), uuri.uentity_instance_id()) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    if !write_byte(&mut buf, pos, b'/') {
        return Err(UUriError::TextTooLong);
    }
    pos = match write_short_hex_u16(&mut buf, pos.wrapping_add(1), uuri.major_field as u16) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    if !write_byte(&mut buf, pos, b'/') {
        return Err(UUriError::TextTooLong);
    }
    pos = match write_short_hex_u16(&mut buf, pos.wrapping_add(1), uuri.resource_field) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    Ok(UriTextBuf {
        octets: buf,
        byte_len: pos as u8,
    })
}

impl UUri {
    /// The canonical text `up:[//authority]/T/I/V/R` with minimal uppercase
    /// hexadecimal segments (`UUri.canonical?`).
    ///
    /// ```
    /// use up_core::uri::{UUri, UUriError};
    ///
    /// let address: UUri = "/00a/0001/01/8001".parse()?;
    /// assert_eq!(address.to_uri_text()?.as_str(), "up:/A/1/1/8001");
    /// # Ok::<(), UUriError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::AuthorityTooLong`] or [`UUriError::InvalidAuthority`] for a
    /// bad authority and [`UUriError::ZeroInstanceId`] for instance zero.
    #[must_use = "handle rendered UriTextBuf or validation error"]
    pub fn to_uri_text(&self) -> Result<UriTextBuf, UUriError> {
        render_to_buf(self)
    }
}
