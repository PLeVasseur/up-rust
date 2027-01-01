// SPDX-License-Identifier: Apache-2.0
//! Canonical uppercase URI text rendering (`UUri.canonical?` in `UPProtocol.Spec.Basics.UUri`).

use super::{
    authority, byte_or, host, write_byte, EntityId, UUri, UUriError, UUriRef, MAX_AUTHORITY_LEN,
    MAX_URI_TEXT_LEN,
};

/// Fixed-capacity rendered canonical URI text buffer (`octets[0..byte_len]`).
///
/// # Stack Budget
///
/// Inline size is `161 B` (`[u8; 160]` + `u8` length). Borrow via `&UriTextBuf`
/// or [`Self::as_str`] rather than moving by value across nested calls.
///
/// Representation fields are private so safe callers cannot forge an
/// over-capacity length. Not `Copy`:
///
/// ```compile_fail,E0382
/// let text = up_core::UUri::any().to_uri_text()?;
/// let moved = text;
/// assert_eq!(text.as_str(), moved.as_str());
/// # Ok::<(), up_core::uri::UUriError>(())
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
        let byte_len = match crate::platform::usize_to_u32(bytes.len()) {
            Some(len) => {
                let [b0, _, _, _] = len.to_le_bytes();
                b0
            }
            None => return Err(UUriError::TextTooLong),
        };
        Ok(Self {
            octets: buf,
            byte_len,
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

fn write_slice_byte(out: &mut [u8], pos: usize, value: u8) -> bool {
    if let Some(slot) = out.get_mut(pos) {
        *slot = value;
        true
    } else {
        false
    }
}

const fn short_hex_len(value: u16) -> usize {
    if value < 16 {
        1
    } else if value < 256 {
        2
    } else if value < 4096 {
        3
    } else {
        4
    }
}

fn write_slash_hex_u16(out: &mut [u8], pos: usize, value: u16) -> Result<usize, UUriError> {
    if !write_slice_byte(out, pos, b'/') {
        return Err(UUriError::TextTooLong);
    }
    let (digits, len) = crate::hex::encode_u16_short_upper(value);
    let slice = match digits.as_slice().get(..len) {
        Some(bytes) => bytes,
        None => return Err(UUriError::TextTooLong),
    };
    let start = pos.wrapping_add(1);
    if !crate::transport::copy_into(out, start, slice) {
        return Err(UUriError::TextTooLong);
    }
    Ok(start.wrapping_add(len))
}

fn validate_authority_bytes(authority_bytes: &[u8]) -> Result<(), UUriError> {
    let auth_len = authority_bytes.len();
    if auth_len > MAX_AUTHORITY_LEN {
        return Err(UUriError::AuthorityTooLong);
    }
    if auth_len != 0 && !host::is_valid_host_range(authority_bytes, 0, auth_len) {
        return Err(UUriError::InvalidAuthority);
    }
    Ok(())
}

fn write_uri_prefix(out: &mut [u8], authority_bytes: &[u8]) -> Result<usize, UUriError> {
    if !crate::transport::copy_into(out, 0, b"up:") {
        return Err(UUriError::TextTooLong);
    }
    let auth_len = authority_bytes.len();
    if auth_len == 0 {
        return Ok(3);
    }
    if !write_slice_byte(out, 3, b'/') {
        return Err(UUriError::TextTooLong);
    }
    if !write_slice_byte(out, 4, b'/') {
        return Err(UUriError::TextTooLong);
    }
    if !crate::transport::copy_into(out, 5, authority_bytes) {
        return Err(UUriError::TextTooLong);
    }
    Ok(auth_len.wrapping_add(5))
}

fn render_parts_into(
    authority_bytes: &[u8],
    entity: EntityId,
    major: u8,
    resource: u16,
    out: &mut [u8],
) -> Result<usize, UUriError> {
    if let Err(err) = validate_authority_bytes(authority_bytes) {
        return Err(err);
    }
    if !entity.is_valid() {
        return Err(UUriError::ZeroInstanceId);
    }
    let auth_len = authority_bytes.len();
    let prefix_len = if auth_len > 0 {
        // `auth_len <= 128`, so `5 + auth_len <= 133`.
        auth_len.wrapping_add(5)
    } else {
        3
    };
    // At most `133 + 4 + 4 + 4 + 2 + 4 = 151`.
    let needed = prefix_len
        .wrapping_add(4)
        .wrapping_add(short_hex_len(entity.type_id()))
        .wrapping_add(short_hex_len(entity.instance_id()))
        .wrapping_add(short_hex_len(major as u16))
        .wrapping_add(short_hex_len(resource));
    if needed > out.len() {
        return Err(UUriError::TextTooLong);
    }
    let pos = match write_uri_prefix(out, authority_bytes) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    let pos = match write_slash_hex_u16(out, pos, entity.type_id()) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    let pos = match write_slash_hex_u16(out, pos, entity.instance_id()) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    let pos = match write_slash_hex_u16(out, pos, major as u16) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    write_slash_hex_u16(out, pos, resource)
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
        let mut buf = [0u8; MAX_URI_TEXT_LEN];
        let len = match self.render_into(buf.as_mut_slice()) {
            Ok(len) => len,
            Err(err) => return Err(err),
        };
        let byte_len = match crate::platform::usize_to_u32(len) {
            Some(n) => {
                let [b0, _, _, _] = n.to_le_bytes();
                b0
            }
            None => return Err(UUriError::TextTooLong),
        };
        Ok(UriTextBuf {
            octets: buf,
            byte_len,
        })
    }

    /// Render canonical uppercase URI text directly into the front of `out`
    /// without constructing a 161-byte [`UriTextBuf`] temporary. Leaves `out`
    /// unchanged on error.
    ///
    /// # Errors
    ///
    /// [`UUriError::AuthorityTooLong`] or [`UUriError::InvalidAuthority`] for a
    /// bad authority, [`UUriError::ZeroInstanceId`] for instance zero, and
    /// [`UUriError::TextTooLong`] when `out` cannot hold the rendered URI.
    #[must_use = "handle rendered byte count or error"]
    pub fn render_into(&self, out: &mut [u8]) -> Result<usize, UUriError> {
        if self.authority_field.byte_len as usize > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        render_parts_into(
            self.authority_field.as_bytes(),
            self.entity_field,
            self.major_field,
            self.resource_field,
            out,
        )
    }
}

impl UUriRef<'_> {
    /// Render canonical uppercase URI text directly into the front of `out`.
    /// Leaves `out` unchanged on error.
    ///
    /// # Errors
    ///
    /// As for [`UUri::render_into`].
    #[must_use = "handle rendered byte count or error"]
    pub fn render_into(&self, out: &mut [u8]) -> Result<usize, UUriError> {
        render_parts_into(
            self.authority_bytes(),
            self.entity_id(),
            self.uentity_major_version(),
            self.resource_id(),
            out,
        )
    }
}
