// SPDX-License-Identifier: Apache-2.0
//! Strict UTF-8 validation and [`AuthorityName`] methods.

use super::{
    array_byte_or, byte_or, host, write_byte, AuthorityName, UUriError, MAX_AUTHORITY_LEN,
    WILDCARD_AUTHORITY_BYTE,
};

fn is_utf8_cont(byte: u8) -> bool {
    (byte & 0xC0) == 0x80
}

pub(crate) fn is_valid_utf8_range(bytes: &[u8], start: usize, stop: usize) -> bool {
    if start > stop || stop > bytes.len() {
        return false;
    }
    let mut idx = start;
    while idx < stop {
        let b0 = match bytes.get(idx) {
            Some(&x) => x,
            None => return false,
        };
        if (b0 & 0x80) == 0 {
            idx = idx.wrapping_add(1);
        } else if (b0 & 0xE0) == 0xC0 {
            if stop.wrapping_sub(idx) < 2 {
                return false;
            }
            let b1 = match bytes.get(idx.wrapping_add(1)) {
                Some(&x) => x,
                None => return false,
            };
            if !is_utf8_cont(b1) {
                return false;
            }
            let code_point = (((b0 & 0x1F) as u32).wrapping_shl(6)) | ((b1 & 0x3F) as u32);
            if code_point < 128 {
                return false;
            }
            idx = idx.wrapping_add(2);
        } else if (b0 & 0xF0) == 0xE0 {
            if stop.wrapping_sub(idx) < 3 {
                return false;
            }
            let b1 = match bytes.get(idx.wrapping_add(1)) {
                Some(&x) => x,
                None => return false,
            };
            let b2 = match bytes.get(idx.wrapping_add(2)) {
                Some(&x) => x,
                None => return false,
            };
            if !is_utf8_cont(b1) || !is_utf8_cont(b2) {
                return false;
            }
            let code_point = (((b0 & 0x0F) as u32).wrapping_shl(12))
                | (((b1 & 0x3F) as u32).wrapping_shl(6))
                | ((b2 & 0x3F) as u32);
            if code_point < 2048 || matches!(code_point, 55296..=57343) {
                return false;
            }
            idx = idx.wrapping_add(3);
        } else if (b0 & 0xF8) == 0xF0 {
            if stop.wrapping_sub(idx) < 4 {
                return false;
            }
            let b1 = match bytes.get(idx.wrapping_add(1)) {
                Some(&x) => x,
                None => return false,
            };
            let b2 = match bytes.get(idx.wrapping_add(2)) {
                Some(&x) => x,
                None => return false,
            };
            let b3 = match bytes.get(idx.wrapping_add(3)) {
                Some(&x) => x,
                None => return false,
            };
            if !is_utf8_cont(b1) || !is_utf8_cont(b2) || !is_utf8_cont(b3) {
                return false;
            }
            let code_point = (((b0 & 0x07) as u32).wrapping_shl(18))
                | (((b1 & 0x3F) as u32).wrapping_shl(12))
                | (((b2 & 0x3F) as u32).wrapping_shl(6))
                | ((b3 & 0x3F) as u32);
            if !matches!(code_point, 65536..=1_114_111) {
                return false;
            }
            idx = idx.wrapping_add(4);
        } else {
            return false;
        }
    }
    true
}

pub(crate) fn is_valid_utf8(bytes: &[u8]) -> bool {
    is_valid_utf8_range(bytes, 0, bytes.len())
}

pub(crate) fn copy_authority_range(
    bytes: &[u8],
    start: usize,
    stop: usize,
) -> Result<AuthorityName, UUriError> {
    if start > stop || stop > bytes.len() {
        return Err(UUriError::InvalidSyntax);
    }
    let span_len = stop.wrapping_sub(start);
    if span_len > MAX_AUTHORITY_LEN {
        return Err(UUriError::AuthorityTooLong);
    }
    let mut buf = [0u8; MAX_AUTHORITY_LEN];
    let mut idx: usize = 0;
    let mut copied = true;
    while idx < span_len && copied {
        let cur = byte_or(bytes, start.wrapping_add(idx), 0);
        let wrote = write_byte(&mut buf, idx, cur);
        if !wrote {
            copied = false;
        }
        idx = idx.wrapping_add(1);
    }
    if !copied {
        return Err(UUriError::AuthorityTooLong);
    }
    let byte_len = match crate::platform::usize_to_u32(span_len) {
        Some(len) => {
            let [b0, _, _, _] = len.to_le_bytes();
            b0
        }
        None => return Err(UUriError::AuthorityTooLong),
    };
    Ok(AuthorityName {
        octets: buf,
        byte_len,
    })
}

impl AuthorityName {
    /// Empty local authority `""`.
    #[must_use = "constructs an empty local AuthorityName without side effects"]
    pub const fn empty() -> Self {
        Self {
            octets: [0u8; MAX_AUTHORITY_LEN],
            byte_len: 0,
        }
    }

    /// Wildcard authority `"*"`.
    #[must_use = "constructs a wildcard AuthorityName without side effects"]
    pub const fn wildcard() -> Self {
        let mut buf = [0u8; MAX_AUTHORITY_LEN];
        buf[0] = WILDCARD_AUTHORITY_BYTE;
        Self {
            octets: buf,
            byte_len: 1,
        }
    }

    /// Store any UTF-8 text of at most [`MAX_AUTHORITY_LEN`] bytes, for raw
    /// decoded input. The host grammar is not checked: use
    /// [`AuthorityName::from_valid_bytes`] or `str::parse` for that.
    ///
    /// # Errors
    ///
    /// [`UUriError::InvalidUtf8`] or [`UUriError::AuthorityTooLong`].
    #[must_use = "check for UTF-8 or authority capacity error"]
    pub fn from_utf8_bytes(bytes: &[u8]) -> Result<Self, UUriError> {
        if !is_valid_utf8(bytes) {
            return Err(UUriError::InvalidUtf8);
        }
        if bytes.len() > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        copy_authority_range(bytes, 0, bytes.len())
    }

    /// Construct a validated [`AuthorityName`] (empty local or satisfying the
    /// RFC 3986 host grammar of `UUri.hostOnly`, at most `MAX_AUTHORITY_LEN` bytes).
    ///
    /// ```
    /// use up_core::uri::{AuthorityName, UUriError};
    ///
    /// assert!(AuthorityName::from_valid_bytes(b"[2001:db8::1]").is_ok());
    /// assert_eq!(AuthorityName::from_valid_bytes(b"Upper.Case"), Err(UUriError::InvalidAuthority));
    /// assert_eq!("vehicle-1".parse(), AuthorityName::from_valid_bytes(b"vehicle-1"));
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::InvalidUtf8`], [`UUriError::AuthorityTooLong`] or
    /// [`UUriError::InvalidAuthority`].
    #[must_use = "check for UTF-8, capacity, or host grammar error"]
    pub fn from_valid_bytes(bytes: &[u8]) -> Result<Self, UUriError> {
        if !is_valid_utf8(bytes) {
            return Err(UUriError::InvalidUtf8);
        }
        if bytes.len() > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        if !bytes.is_empty() && !host::is_valid_host(bytes) {
            return Err(UUriError::InvalidAuthority);
        }
        copy_authority_range(bytes, 0, bytes.len())
    }

    /// Declared byte length of this authority.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.byte_len as usize
    }

    /// True iff this is the empty local authority (`len == 0`).
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.byte_len == 0
    }

    /// True iff this authority is the wildcard `"*"`.
    #[must_use]
    pub const fn is_wildcard(&self) -> bool {
        self.byte_len == 1 && self.octets[0] == WILDCARD_AUTHORITY_BYTE
    }

    /// Overwrite this authority in place from `src`.
    pub(crate) fn copy_from(&mut self, src: &Self) {
        let _ = crate::transport::copy_into(self.octets.as_mut_slice(), 0, src.octets.as_slice());
        self.byte_len = src.byte_len;
    }

    /// The authority's UTF-8 bytes, empty for the local device.
    ///
    /// ```
    /// use up_core::AuthorityName;
    ///
    /// assert_eq!(AuthorityName::wildcard().as_bytes(), b"*");
    /// assert_eq!(AuthorityName::empty().as_bytes(), b"");
    /// ```
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self.octets.as_slice().get(..self.byte_len as usize) {
            Some(bytes) => bytes,
            // Unreachable: every constructor keeps `byte_len` within capacity.
            None => &[],
        }
    }

    /// The authority as text, empty for the local device. This decodes the
    /// bytes again; [`AuthorityName::as_bytes`] does not.
    ///
    /// ```
    /// use up_core::uri::UUriError;
    /// use up_core::AuthorityName;
    ///
    /// let host: AuthorityName = "vcu.my_vin".parse()?;
    /// assert_eq!(host.as_str(), "vcu.my_vin");
    /// # Ok::<(), UUriError>(())
    /// ```
    // `#[inline]` keeps `core::str::from_utf8`, whose precompiled object has no stack record, out of
    // images that only use the bytes.
    #[must_use]
    #[inline]
    pub fn as_str(&self) -> &str {
        match core::str::from_utf8(self.as_bytes()) {
            Ok(text) => text,
            // Unreachable: every constructor stores valid UTF-8.
            Err(_) => "",
        }
    }

    /// Whether checked use accepts this authority: empty, or a host of the
    /// RFC 3986 grammar (`UUri.hostOnly`).
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let declared_len = self.byte_len as usize;
        if declared_len > MAX_AUTHORITY_LEN {
            return false;
        }
        declared_len == 0 || host::is_valid_host_range(self.octets.as_slice(), 0, declared_len)
    }
}

impl core::str::FromStr for AuthorityName {
    type Err = UUriError;

    /// [`AuthorityName::from_valid_bytes`] on the text's bytes.
    fn from_str(text: &str) -> Result<Self, UUriError> {
        AuthorityName::from_valid_bytes(text.as_bytes())
    }
}

/// Equal lengths and equal active bytes `0..len`. Bytes past the capacity
/// read as zero on both sides, so the relation is reflexive for every value.
impl PartialEq for AuthorityName {
    fn eq(&self, other: &Self) -> bool {
        if self.byte_len != other.byte_len {
            return false;
        }
        let len = self.byte_len as usize;
        let mut idx: usize = 0;
        while idx < len {
            if array_byte_or(&self.octets, idx, 0) != array_byte_or(&other.octets, idx, 0) {
                return false;
            }
            idx = idx.wrapping_add(1);
        }
        true
    }
}

impl Eq for AuthorityName {}
