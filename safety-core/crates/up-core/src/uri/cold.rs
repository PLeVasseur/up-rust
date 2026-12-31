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

impl UUriError {
    /// Static ASCII diagnostic description without `core::fmt`.
    #[must_use]
    pub const fn as_static_str(self) -> &'static str {
        match self {
            UUriError::InvalidUtf8 => "input is not valid UTF-8",
            UUriError::AuthorityTooLong => "authority is longer than 128 bytes",
            UUriError::InvalidAuthority => "authority is not a valid host",
            UUriError::FieldOutOfRange => "address field exceeds its bit width",
            UUriError::ZeroInstanceId => "entity instance identifier is zero",
            UUriError::InvalidSyntax => {
                "URI text has a bad scheme, slash layout or hexadecimal segment"
            }
            UUriError::TextTooLong => "URI text is longer than 160 bytes",
        }
    }
}

impl fmt::Display for UUriError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_static_str())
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

impl From<u32> for EntityId {
    #[inline]
    fn from(packed: u32) -> Self {
        EntityId::from_packed(packed)
    }
}

impl From<EntityId> for u32 {
    #[inline]
    fn from(id: EntityId) -> Self {
        id.as_u32()
    }
}

impl AsRef<[u8]> for AuthorityName {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl AsRef<str> for AuthorityName {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl TryFrom<&[u8]> for AuthorityName {
    type Error = UUriError;

    #[inline]
    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        AuthorityName::from_valid_bytes(bytes)
    }
}

impl TryFrom<&str> for AuthorityName {
    type Error = UUriError;

    #[inline]
    fn try_from(text: &str) -> Result<Self, Self::Error> {
        AuthorityName::from_valid_bytes(text.as_bytes())
    }
}

impl AsRef<[u8]> for UriTextBuf {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl AsRef<str> for UriTextBuf {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl TryFrom<&[u8]> for UriTextBuf {
    type Error = UUriError;

    #[inline]
    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        UriTextBuf::from_bytes(bytes)
    }
}

impl TryFrom<&str> for UriTextBuf {
    type Error = UUriError;

    #[inline]
    fn try_from(text: &str) -> Result<Self, Self::Error> {
        UriTextBuf::from_bytes(text.as_bytes())
    }
}

impl TryFrom<&[u8]> for UUri {
    type Error = UUriError;

    #[inline]
    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        UUri::parse(bytes)
    }
}

impl TryFrom<&str> for UUri {
    type Error = UUriError;

    #[inline]
    fn try_from(text: &str) -> Result<Self, Self::Error> {
        UUri::parse(text.as_bytes())
    }
}

/// Prints type and instance identifiers in hexadecimal.
impl fmt::Debug for EntityId {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "EntityId({:#X}, {:#X})",
            self.type_id(),
            self.instance_id()
        )
    }
}

/// Empty local authority.
impl Default for AuthorityName {
    #[inline]
    fn default() -> Self {
        AuthorityName::empty()
    }
}

/// Prints the text, not the 128-byte storage.
///
/// ```
/// use core::fmt::Write as _;
///
/// # struct StackBuf { bytes: [u8; 32], len: usize }
/// # impl core::fmt::Write for StackBuf {
/// #     fn write_str(&mut self, s: &str) -> core::fmt::Result {
/// #         let end = self.len + s.len();
/// #         let dst = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
/// #         dst.copy_from_slice(s.as_bytes());
/// #         self.len = end;
/// #         Ok(())
/// #     }
/// # }
/// let host = up_core::AuthorityName::wildcard();
/// let mut buf = StackBuf { bytes: [0; 32], len: 0 };
/// let _ = write!(&mut buf, "{host:?}");
/// assert_eq!(core::str::from_utf8(&buf.bytes[..buf.len]), Ok(r#"AuthorityName("*")"#));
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

/// Prints the canonical URI text (`UUri("up://...")`).
impl fmt::Debug for UUri {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UUri(\"")?;
        write_parts(&self.to_uri_ref(), f)?;
        f.write_str("\")")
    }
}

/// Prints the canonical URI text (`UUriRef("up://...")`).
impl fmt::Debug for UUriRef<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UUriRef(\"")?;
        write_parts(self, f)?;
        f.write_str("\")")
    }
}

impl PartialEq<UUriRef<'_>> for UUri {
    #[inline]
    fn eq(&self, other: &UUriRef<'_>) -> bool {
        self.to_uri_ref() == *other
    }
}

impl PartialEq<UUri> for UUriRef<'_> {
    #[inline]
    fn eq(&self, other: &UUri) -> bool {
        *self == other.to_uri_ref()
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
/// use core::fmt::Write as _;
/// use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
///
/// # struct StackBuf { bytes: [u8; 64], len: usize }
/// # impl core::fmt::Write for StackBuf {
/// #     fn write_str(&mut self, s: &str) -> core::fmt::Result {
/// #         let end = self.len + s.len();
/// #         let dst = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
/// #         dst.copy_from_slice(s.as_bytes());
/// #         self.len = end;
/// #         Ok(())
/// #     }
/// # }
/// let address: UUri = "//vehicle-1/10A/2/1/8001".parse()?;
/// assert_eq!(address.to_uri_text()?.as_str(), "up://vehicle-1/10A/2/1/8001");
///
/// let local: UUri = "/a/1/1/0".parse()?;
/// assert_eq!(local.to_uri_text()?.as_str(), "up:/A/1/1/0");
///
/// let zero = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(0x10A, 0), 1, 0x8001);
/// let mut buf = StackBuf { bytes: [0; 64], len: 0 };
/// let _ = write!(&mut buf, "{zero}");
/// assert_eq!(&buf.bytes[..buf.len], b"up:/10A/0/1/8001");
/// assert_eq!(UUri::parse(&buf.bytes[..buf.len]), Err(UUriError::ZeroInstanceId));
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
