// SPDX-License-Identifier: Apache-2.0
//! Traits only callers use: `Debug`, `Display`, `Error`, `Hash`, `Ord` and the
//! equality of [`UriTextBuf`].
//!
//! This module is not compiled under `--cfg charon`, so `core::fmt` and
//! `core::hash` stay out of the proof model. Everything here reads the proved
//! accessors. Each `fmt` is `#[inline]`, like a derived `Debug`: it is
//! instantiated in the formatting crate, so the `up-core` object code itself
//! references no `core::fmt` routine.

use super::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};

impl fmt::Display for UUriError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UUriError::InvalidUtf8 => "input is not valid UTF-8",
            UUriError::AuthorityTooLong => "authority is longer than 128 bytes",
            UUriError::InvalidAuthority => "authority is not a valid host",
            UUriError::FieldOutOfRange => "address field exceeds its bit width",
            UUriError::ZeroInstanceId => "entity instance identifier is zero",
            UUriError::InvalidSyntax => {
                "URI text has a bad scheme, slash layout or hexadecimal segment"
            }
            UUriError::TextTooLong => "URI text is longer than 160 bytes",
        })
    }
}

impl core::error::Error for UUriError {}

impl Hash for UUriError {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.code().hash(state);
    }
}

impl Hash for EntityId {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_u32().hash(state);
    }
}

/// Prints the text, not the 128-byte storage.
///
/// ```
/// let host = up_core::AuthorityName::wildcard();
/// assert_eq!(format!("{host:?}"), r#"AuthorityName("*")"#);
/// ```
impl fmt::Debug for AuthorityName {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AuthorityName")
            .field(&self.as_str())
            .finish()
    }
}

/// Writes [`AuthorityName::as_str`].
impl fmt::Display for AuthorityName {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// `Hash` and `Ord` read the active bytes, as `PartialEq` does.
impl Hash for AuthorityName {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

impl Ord for AuthorityName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl PartialOrd for AuthorityName {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Hash for UUri {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.to_uri_ref().hash(state);
    }
}

/// Prints the text, not the 160-byte storage.
impl fmt::Debug for UriTextBuf {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("UriTextBuf").field(&self.as_str()).finish()
    }
}

/// Writes [`UriTextBuf::as_str`].
impl fmt::Display for UriTextBuf {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq for UriTextBuf {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for UriTextBuf {}

impl Hash for UriTextBuf {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

/// Prints the authority as text.
impl fmt::Debug for UUriRef<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UUriRef")
            .field("authority", &authority_text(self))
            .field("entity_id", &self.entity_id())
            .field("major_version", &self.uentity_major_version())
            .field("resource_id", &self.resource_id())
            .finish()
    }
}

/// The `UUri.parts` layout of any address, well formed or not.
#[inline]
fn write_parts(address: &UUriRef<'_>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let host = authority_text(address);
    f.write_str("up:")?;
    if !host.is_empty() {
        write!(f, "//{host}")?;
    }
    write!(
        f,
        "/{:X}/{:X}/{:X}/{:X}",
        address.uentity_type_id(),
        address.uentity_instance_id(),
        address.uentity_major_version(),
        address.resource_id()
    )
}

/// Writes a [`UUri`] as URI text `up:[//authority]/T/I/V/R` with minimal
/// uppercase hexadecimal segments (the layout of `UUri.parts`).
///
/// For a well-formed address the text is exactly [`UUri::to_uri_text`]
/// (`UUri.canonical?`). An address that is not well formed, for example one
/// with instance zero, is written in the same layout; [`UUri::parse`] refuses
/// that text.
///
/// ```
/// use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
///
/// let address: UUri = "//vehicle-1/10A/2/1/8001".parse()?;
/// assert_eq!(address.to_string(), "up://vehicle-1/10A/2/1/8001");
///
/// let local: UUri = "/a/1/1/0".parse()?;
/// assert_eq!(local.to_string(), "up:/A/1/1/0");
///
/// let zero = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10A, 0), 1, 0x8001);
/// assert_eq!(zero.to_string(), "up:/10A/0/1/8001");
/// assert_eq!(zero.to_string().parse::<UUri>(), Err(UUriError::ZeroInstanceId));
/// # Ok::<(), UUriError>(())
/// ```
impl fmt::Display for UUri {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_parts(&self.to_uri_ref(), f)
    }
}

/// The same text as the owned [`UUri`].
impl fmt::Display for UUriRef<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_parts(self, f)
    }
}

/// The authority as text. The fallback is unreachable, because a view only
/// holds valid UTF-8.
#[inline]
fn authority_text<'a>(address: &UUriRef<'a>) -> &'a str {
    core::str::from_utf8(address.authority_bytes()).unwrap_or("")
}
