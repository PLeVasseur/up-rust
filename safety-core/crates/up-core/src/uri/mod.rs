// SPDX-License-Identifier: Apache-2.0
//! uProtocol addresses (`UUri`): authority validation, checked construction,
//! URI text parsing and canonical rendering, and wildcard pattern matching
//! (`Spec/Basics/UUri.lean`).
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Basics.UUri`
//! - **Proof bridge:** `UpCoreUri.Headline`, `UpCoreUri.UriCodec`, `UpCoreUri.Common`
//! - **Bare-metal ELF probes:** `elf:audit_uri`, `elf:uvh_authority_as_str`,
//!   `elf:uvh_uri_text_as_str`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, fail-closed
//!   UTF-8 and host grammar validation, explicit non-`Copy` inline buffers.
//!
//! This module is wire-format agnostic. Protobuf or any other serialization
//! of a `UUri` belongs to a wire crate.
//!
//! [`UUri`], [`AuthorityName`] and [`UriTextBuf`] own 128 bytes or more, so they
//! are `Clone` but not `Copy`: pass them by reference, or borrow a small
//! [`UUriRef`]. Outside `--cfg charon`, every type has `Debug`, the addresses
//! and [`UUriError`] have `Display`, and address types are usable as map keys.
//!
//! ```
//! use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
//!
//! let vehicle: AuthorityName = "vehicle-1".parse()?;
//! let address = UUri::new(vehicle, EntityId::from_parts(0x10A, 2), 1, 0x8001)?;
//! assert!(address.is_event());
//! assert_eq!(address.authority().as_str(), "vehicle-1");
//! assert_eq!(address.to_uri_text()?.as_str(), "up://vehicle-1/10A/2/1/8001");
//!
//! let pattern: UUri = "//*/FFFF/FFFF/FF/8001".parse()?;
//! assert!(pattern.checked_match(&address)?);
//! # Ok::<(), UUriError>(())
//! ```

mod authority;
#[cfg(not(charon))]
mod cold;
mod filter;
mod host;
mod parse;
mod render;
#[cfg(test)]
mod tests;

pub use render::UriTextBuf;

use crate::status::{RefusalCode, UStatusCode};

/// Maximum UTF-8 byte length of a `UUri` authority (`UUri.wellFormed`).
pub const MAX_AUTHORITY_LEN: usize = 128;

/// Capacity of a rendered URI text buffer. The longest canonical text is
/// `up://` plus 128 authority bytes plus `/FFFF/FFFF/FF/FFFF`, 151 bytes.
pub const MAX_URI_TEXT_LEN: usize = 160;

/// Wildcard authority byte (`"*"`, `UUri.anyAuthority`).
pub const WILDCARD_AUTHORITY_BYTE: u8 = b'*';

/// Wildcard uEntity type identifier (`UUri.anyId`).
pub const WILDCARD_ENTITY_TYPE_ID: u16 = 0xFFFF;

/// Wildcard uEntity instance identifier (`UUri.anyId`).
pub const WILDCARD_ENTITY_INSTANCE_ID: u16 = 0xFFFF;

/// Wildcard major version (`UUri.anyVersion`).
pub const WILDCARD_VERSION_MAJOR: u8 = 0xFF;

/// Wildcard resource identifier (`UUri.anyId`).
pub const WILDCARD_RESOURCE_ID: u16 = 0xFFFF;

/// Why a `UUri` operation was refused. Every capacity limit fails closed
/// instead of clamping.
#[must_use]
#[derive(Clone, Copy)]
#[cfg_attr(not(charon), derive(Debug))]
pub enum UUriError {
    /// Input bytes are not valid UTF-8.
    InvalidUtf8,
    /// The authority is longer than [`MAX_AUTHORITY_LEN`] bytes.
    AuthorityTooLong,
    /// The authority violates the host grammar.
    InvalidAuthority,
    /// A scalar field exceeds its bit width.
    FieldOutOfRange,
    /// The entity instance identifier is zero, which checked use forbids.
    ZeroInstanceId,
    /// The URI text has a bad scheme, slash layout or hexadecimal segment.
    InvalidSyntax,
    /// The text is longer than [`MAX_URI_TEXT_LEN`] bytes.
    TextTooLong,
}

/// Fixed-capacity authority: `octets[0..byte_len]` is valid UTF-8 of at
/// most [`MAX_AUTHORITY_LEN`] bytes and the remaining octets are zero.
///
/// # Stack Budget
///
/// Inline size is `129 B` (`[u8; 128]` + `u8` length). Borrow via `&AuthorityName`
/// or [`UUriRef`] rather than passing by value across deep bare-metal call chains.
///
/// The fields are private, so safe callers only obtain validated values.
///
/// Not `Copy`, so 129 bytes are never duplicated by an assignment:
///
/// ```compile_fail,E0382
/// let host = up_core::AuthorityName::wildcard();
/// let moved = host;
/// assert_eq!(host.len(), moved.len());
/// ```
#[must_use]
#[derive(Clone)]
pub struct AuthorityName {
    pub(crate) octets: [u8; MAX_AUTHORITY_LEN],
    pub(crate) byte_len: u8,
}

/// Packed uEntity identifier (`ue_id`): the service type in the low 16 bits
/// and the deployment instance in the high 16 bits.
#[must_use]
#[derive(Clone, Copy)]
#[cfg_attr(not(charon), derive(PartialOrd, Ord))]
pub struct EntityId {
    packed: u32,
}

/// A uProtocol address or filter pattern (`UUri`).
///
/// # Stack Budget
///
/// Inline size is `140 B` (`AuthorityName` + `EntityId` + major version + resource ID).
/// Pass by `&UUri` or project a `24 B` `Copy` [`UUriRef`] via [`UUri::to_uri_ref`].
///
/// [`UUri::new`], [`UUri::local`], [`UUri::for_authority`] and [`UUri::parse`]
/// build addresses that are valid in checked use. Not `Copy`; borrow with
/// `&UUri` or [`UUri::to_uri_ref`]:
///
/// ```compile_fail,E0382
/// let address = up_core::UUri::any();
/// let moved = address;
/// assert!(address.matches(&moved));
/// ```
#[must_use]
#[derive(Clone)]
#[cfg_attr(not(charon), derive(PartialOrd, Ord))]
pub struct UUri {
    pub(crate) authority_field: AuthorityName,
    pub(crate) entity_field: EntityId,
    pub(crate) major_field: u8,
    pub(crate) resource_field: u16,
}

/// Borrowed view of a `UUri` whose authority is a UTF-8 slice of at most
/// [`MAX_AUTHORITY_LEN`] bytes.
#[must_use]
// Comparing `&[u8]` fields would add externals to the proof model and only
// callers compare views, so these traits are compiled out for Charon.
#[derive(Clone, Copy)]
#[cfg_attr(not(charon), derive(PartialEq, Eq, Hash, PartialOrd, Ord))]
pub struct UUriRef<'a> {
    authority_slice: &'a [u8],
    entity_field: EntityId,
    major_field: u8,
    resource_field: u16,
}

/// `bytes[index]`, or `fallback` past the end.
pub(crate) fn byte_or(bytes: &[u8], index: usize, fallback: u8) -> u8 {
    match bytes.get(index) {
        Some(&value) => value,
        None => fallback,
    }
}

/// `buf[index]`, or `fallback` past the end.
pub(crate) fn array_byte_or<const N: usize>(buf: &[u8; N], index: usize, fallback: u8) -> u8 {
    match buf.as_slice().get(index) {
        Some(&value) => value,
        None => fallback,
    }
}

/// Store `value` at `buf[index]`; false past the end.
pub(crate) fn write_byte<const N: usize>(buf: &mut [u8; N], index: usize, value: u8) -> bool {
    if let Some(slot) = buf.as_mut_slice().get_mut(index) {
        *slot = value;
        true
    } else {
        false
    }
}

/// Store `value` at `buf[index]`; false past the end.
pub(crate) fn write_usize<const N: usize>(
    buf: &mut [usize; N],
    index: usize,
    value: usize,
) -> bool {
    if let Some(slot) = buf.as_mut_slice().get_mut(index) {
        *slot = value;
        true
    } else {
        false
    }
}

/// `buf[index]`, or zero past the end.
pub(crate) fn read_usize_or<const N: usize>(buf: &[usize; N], index: usize) -> usize {
    match buf.as_slice().get(index) {
        Some(&value) => value,
        None => 0,
    }
}

impl UUriError {
    /// A stable number for each variant, `1..=7` in declaration order.
    ///
    /// ```
    /// use up_core::uri::UUriError;
    ///
    /// assert_eq!(UUriError::InvalidUtf8.code(), 1);
    /// assert_eq!(UUriError::TextTooLong.code(), 7);
    /// ```
    #[must_use]
    pub const fn code(&self) -> u8 {
        match self {
            UUriError::InvalidUtf8 => 1,
            UUriError::AuthorityTooLong => 2,
            UUriError::InvalidAuthority => 3,
            UUriError::FieldOutOfRange => 4,
            UUriError::ZeroInstanceId => 5,
            UUriError::InvalidSyntax => 6,
            UUriError::TextTooLong => 7,
        }
    }

    /// Canonical [`RefusalCode`] corresponding to this URI refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        RefusalCode::INVALID_ARGUMENT
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }
}

impl PartialEq for UUriError {
    fn eq(&self, other: &Self) -> bool {
        self.code() == other.code()
    }
}

impl Eq for UUriError {}

impl EntityId {
    /// The all-wildcard identifier `0xFFFF_FFFF`.
    #[must_use = "constructs an EntityId without side effects"]
    pub const fn any() -> Self {
        Self {
            packed: 0xFFFF_FFFF,
        }
    }

    /// The identifier with packed value `packed`.
    #[must_use = "constructs an EntityId without side effects"]
    pub const fn from_packed(packed: u32) -> Self {
        Self { packed }
    }

    /// Pack a service type and a deployment instance.
    ///
    /// ```
    /// use up_core::uri::EntityId;
    ///
    /// let id = EntityId::from_parts(0x10A, 2);
    /// assert_eq!(id.as_u32(), 0x0002_010A);
    /// assert_eq!((id.type_id(), id.instance_id()), (0x10A, 2));
    /// ```
    #[must_use = "constructs an EntityId without side effects"]
    pub const fn from_parts(type_id: u16, instance_id: u16) -> Self {
        let packed = ((instance_id as u32).wrapping_shl(16)) | (type_id as u32);
        Self { packed }
    }

    /// Width-checked construction from wide scalars.
    ///
    /// # Errors
    ///
    /// [`UUriError::FieldOutOfRange`] when either value exceeds 16 bits.
    #[must_use = "check for out-of-range entity scalar fields"]
    pub const fn try_from_u64_parts(type_id: u64, instance_id: u64) -> Result<Self, UUriError> {
        if type_id < 65536 && instance_id < 65536 {
            let [t0, t1, _, _, _, _, _, _] = type_id.to_le_bytes();
            let [i0, i1, _, _, _, _, _, _] = instance_id.to_le_bytes();
            let packed = u32::from_le_bytes([t0, t1, i0, i1]);
            Ok(Self { packed })
        } else {
            Err(UUriError::FieldOutOfRange)
        }
    }

    /// The packed 32-bit `ue_id`.
    #[must_use]
    pub const fn as_u32(&self) -> u32 {
        self.packed
    }

    /// The service type (`ue_id & 0xFFFF`).
    #[must_use]
    pub const fn type_id(&self) -> u16 {
        (self.packed & 0xFFFF) as u16
    }

    /// The deployment instance (`ue_id >> 16`).
    #[must_use]
    pub const fn instance_id(&self) -> u16 {
        let [_, _, b2, b3] = self.packed.to_le_bytes();
        u16::from_le_bytes([b2, b3])
    }

    /// Whether the service type is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_type(&self) -> bool {
        self.type_id() == WILDCARD_ENTITY_TYPE_ID
    }

    /// Whether the instance is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_instance(&self) -> bool {
        self.instance_id() == WILDCARD_ENTITY_INSTANCE_ID
    }

    /// Whether the instance is nonzero, as checked use requires.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.instance_id() != 0
    }
}

impl PartialEq for EntityId {
    fn eq(&self, other: &Self) -> bool {
        self.packed == other.packed
    }
}

impl Eq for EntityId {}

impl UUri {
    /// The unrestricted filter `//*/FFFF/FFFF/FF/FFFF` (`UUri.all`).
    #[must_use = "constructs a UUri filter without side effects"]
    pub const fn any() -> Self {
        Self {
            authority_field: AuthorityName::wildcard(),
            entity_field: EntityId::any(),
            major_field: WILDCARD_VERSION_MAJOR,
            resource_field: WILDCARD_RESOURCE_ID,
        }
    }

    /// An address that is valid in checked use (`UUri.wellFormed`), from
    /// native-width fields.
    ///
    /// ```
    /// use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
    ///
    /// let topic = UUri::new(AuthorityName::empty(), EntityId::from_parts(0x10A, 2), 1, 0x8001)?;
    /// assert!(topic.is_valid() && topic.is_event());
    ///
    /// let zero = EntityId::from_parts(0x10A, 0);
    /// assert_eq!(
    ///     UUri::new(AuthorityName::empty(), zero, 1, 0x8001),
    ///     Err(UUriError::ZeroInstanceId)
    /// );
    /// # Ok::<(), UUriError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As for [`UUri::validate`].
    #[must_use = "check for an invalid authority or a zero instance"]
    pub fn new(
        authority: AuthorityName,
        entity_id: EntityId,
        major_version: u8,
        resource_id: u16,
    ) -> Result<Self, UUriError> {
        let address = Self::from_packed_fields(authority, entity_id, major_version, resource_id);
        match address.validate() {
            Ok(()) => Ok(address),
            Err(err) => Err(err),
        }
    }

    /// Construct a checked local address (empty authority, nonzero
    /// `instance_id`) at compile time or run time (`UUri.wellFormed`).
    ///
    /// ```
    /// use up_core::uri::UUriError;
    /// use up_core::UUri;
    ///
    /// const TOPIC: Result<UUri, UUriError> = UUri::local(0x10A, 2, 1, 0x8001);
    /// assert!(TOPIC.is_ok());
    /// assert_eq!(UUri::local(0x10A, 0, 1, 0x8001), Err(UUriError::ZeroInstanceId));
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::ZeroInstanceId`] when `instance_id == 0`.
    #[must_use = "check for a zero entity instance identifier"]
    pub const fn local(
        type_id: u16,
        instance_id: u16,
        major_version: u8,
        resource_id: u16,
    ) -> Result<Self, UUriError> {
        if instance_id == 0 {
            Err(UUriError::ZeroInstanceId)
        } else {
            Ok(Self::from_packed_fields(
                AuthorityName::empty(),
                EntityId::from_parts(type_id, instance_id),
                major_version,
                resource_id,
            ))
        }
    }

    /// An authority-only filter (`//authority/FFFF/FFFF/FF/FFFF`) for Publish
    /// authority sinks, checked in `const` context.
    ///
    /// Callers supplying a raw [`AuthorityName`] built via
    /// [`AuthorityName::from_utf8_bytes`] should still call [`UUri::validate`].
    ///
    /// # Errors
    ///
    /// [`UUriError::AuthorityTooLong`] for an over-capacity authority and
    /// [`UUriError::InvalidAuthority`] when `authority` is empty or the
    /// wildcard `"*"`.
    #[must_use = "check for an empty or wildcard authority"]
    pub const fn for_authority(authority: AuthorityName) -> Result<Self, UUriError> {
        if authority.byte_len as usize > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        if authority.is_empty() || authority.is_wildcard() {
            return Err(UUriError::InvalidAuthority);
        }
        Ok(Self::from_packed_fields(
            authority,
            EntityId::any(),
            WILDCARD_VERSION_MAJOR,
            WILDCARD_RESOURCE_ID,
        ))
    }

    /// Overwrite this address in place from `src` without creating a by-value copy.
    pub(crate) fn copy_from(&mut self, src: &Self) {
        self.authority_field.copy_from(&src.authority_field);
        self.entity_field = src.entity_field;
        self.major_field = src.major_field;
        self.resource_field = src.resource_field;
    }

    /// Assemble an address from its parts without checking them, for raw
    /// filters and decoded input. Prefer [`UUri::new`], or call
    /// [`UUri::validate`] before use.
    #[must_use = "constructs a UUri without side effects"]
    pub const fn from_packed_fields(
        authority: AuthorityName,
        entity_id: EntityId,
        major_version: u8,
        resource_id: u16,
    ) -> Self {
        Self {
            authority_field: authority,
            entity_field: entity_id,
            major_field: major_version,
            resource_field: resource_id,
        }
    }

    /// Width-checked construction from wide decoded integers
    /// (`UUri.fromFields?`). Code that already has `u16` and `u8` fields uses
    /// [`UUri::new`]. Instance zero and a host outside the grammar are
    /// accepted here; [`UUri::validate`] refuses them.
    ///
    /// ```
    /// use up_core::uri::{AuthorityName, UUri, UUriError};
    ///
    /// let local = AuthorityName::empty;
    /// assert!(UUri::try_from_fields(local(), 0x10A, 2, 1, 0x8001).is_ok());
    /// assert_eq!(
    ///     UUri::try_from_fields(local(), 0x1_0000, 2, 1, 0x8001),
    ///     Err(UUriError::FieldOutOfRange)
    /// );
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::AuthorityTooLong`] or [`UUriError::InvalidUtf8`] for a
    /// corrupt authority, and [`UUriError::FieldOutOfRange`] when a type,
    /// instance or resource exceeds 16 bits or the major exceeds 8 bits.
    #[must_use = "check for invalid authority or out-of-range UUri fields"]
    pub fn try_from_fields(
        authority: AuthorityName,
        type_id: u64,
        instance_id: u64,
        major_version: u64,
        resource_id: u64,
    ) -> Result<Self, UUriError> {
        if authority.byte_len as usize > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        if !authority::is_valid_utf8_range(
            authority.octets.as_slice(),
            0,
            authority.byte_len as usize,
        ) {
            return Err(UUriError::InvalidUtf8);
        }
        if type_id < 65536 && instance_id < 65536 && major_version < 256 && resource_id < 65536 {
            let [t0, t1, _, _, _, _, _, _] = type_id.to_le_bytes();
            let [i0, i1, _, _, _, _, _, _] = instance_id.to_le_bytes();
            let [m0, _, _, _, _, _, _, _] = major_version.to_le_bytes();
            let [r0, r1, _, _, _, _, _, _] = resource_id.to_le_bytes();
            let entity_id =
                EntityId::from_parts(u16::from_le_bytes([t0, t1]), u16::from_le_bytes([i0, i1]));
            Ok(Self {
                authority_field: authority,
                entity_field: entity_id,
                major_field: m0,
                resource_field: u16::from_le_bytes([r0, r1]),
            })
        } else {
            Err(UUriError::FieldOutOfRange)
        }
    }

    /// The authority. Clone it to keep an owned copy.
    #[must_use = "returns the URI authority without side effects"]
    pub const fn authority(&self) -> &AuthorityName {
        &self.authority_field
    }

    /// The authority's UTF-8 bytes, empty for the local device.
    #[must_use]
    pub fn authority_bytes(&self) -> &[u8] {
        self.authority_field.as_bytes()
    }

    /// The packed entity identifier.
    #[must_use = "returns the packed EntityId without side effects"]
    pub const fn entity_id(&self) -> EntityId {
        self.entity_field
    }

    /// The packed 32-bit `ue_id`.
    #[must_use]
    pub const fn uentity_id(&self) -> u32 {
        self.entity_field.as_u32()
    }

    /// The service type (`ue_id & 0xFFFF`).
    #[must_use]
    pub const fn uentity_type_id(&self) -> u16 {
        self.entity_field.type_id()
    }

    /// The deployment instance (`ue_id >> 16`).
    #[must_use]
    pub const fn uentity_instance_id(&self) -> u16 {
        self.entity_field.instance_id()
    }

    /// The major version (`ue_version_major`).
    #[must_use]
    pub const fn uentity_major_version(&self) -> u8 {
        self.major_field
    }

    /// The resource identifier.
    #[must_use]
    pub const fn resource_id(&self) -> u16 {
        self.resource_field
    }

    /// A borrowed view of this address, small enough to copy.
    ///
    /// ```
    /// use up_core::uri::{UUri, UUriError};
    ///
    /// let address: UUri = "//vehicle-1/10A/2/1/8001".parse()?;
    /// let view = address.to_uri_ref();
    /// assert_eq!(view.authority_bytes(), b"vehicle-1");
    /// assert_eq!(view.to_owned_uuri(), address);
    /// # Ok::<(), UUriError>(())
    /// ```
    #[must_use = "borrows the address without side effects"]
    pub fn to_uri_ref(&self) -> UUriRef<'_> {
        UUriRef {
            authority_slice: self.authority_field.as_bytes(),
            entity_field: self.entity_field,
            major_field: self.major_field,
            resource_field: self.resource_field,
        }
    }

    /// Checked-use validity (`UUri.wellFormed`): an empty or host-grammar
    /// authority of at most 128 bytes, and a nonzero instance.
    /// [`UUri::validate`] also says why not.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.authority_field.is_valid() && self.entity_field.is_valid()
    }

    /// Checked-use validity (`UUri.wellFormed`) with the reason for a refusal.
    ///
    /// ```
    /// use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
    ///
    /// let raw = UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_packed(7), 1, 0);
    /// assert_eq!(raw.validate(), Err(UUriError::ZeroInstanceId));
    /// ```
    ///
    /// # Errors
    ///
    /// The first of [`UUriError::AuthorityTooLong`],
    /// [`UUriError::InvalidAuthority`] and [`UUriError::ZeroInstanceId`] that
    /// applies.
    pub fn validate(&self) -> Result<(), UUriError> {
        if self.authority_field.byte_len as usize > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        if !self.authority_field.is_valid() {
            return Err(UUriError::InvalidAuthority);
        }
        if !self.entity_field.is_valid() {
            return Err(UUriError::ZeroInstanceId);
        }
        Ok(())
    }

    /// Whether the authority is empty, so the address names the local device.
    #[must_use]
    pub const fn has_unnamed_authority(&self) -> bool {
        self.authority_field.is_empty()
    }

    /// Whether the authority is the wildcard `"*"`.
    #[must_use]
    pub const fn has_wildcard_authority(&self) -> bool {
        self.authority_field.is_wildcard()
    }

    /// Whether the service type is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_entity_type(&self) -> bool {
        self.entity_field.has_wildcard_type()
    }

    /// Whether the instance is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_entity_instance(&self) -> bool {
        self.entity_field.has_wildcard_instance()
    }

    /// Whether the major version is the wildcard `0xFF`.
    #[must_use]
    pub const fn has_wildcard_version(&self) -> bool {
        self.major_field == WILDCARD_VERSION_MAJOR
    }

    /// Whether the resource is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_resource_id(&self) -> bool {
        self.resource_field == WILDCARD_RESOURCE_ID
    }

    /// Whether any of the five fields is a wildcard (not `UUri.concrete`).
    #[must_use]
    pub const fn is_wildcard(&self) -> bool {
        self.has_wildcard_authority()
            || self.has_wildcard_entity_type()
            || self.has_wildcard_entity_instance()
            || self.has_wildcard_version()
            || self.has_wildcard_resource_id()
    }

    /// Whether no field is a wildcard (`UUri.concrete`).
    #[must_use]
    pub const fn is_concrete(&self) -> bool {
        !self.is_wildcard()
    }

    /// Whether the resource is an RPC method, `1..=0x7FFF` (`UUri.method`).
    #[must_use]
    pub const fn is_rpc_method(&self) -> bool {
        matches!(self.resource_field, 1..=0x7FFF)
    }

    /// Whether the resource is the reply endpoint `0` (`UUri.reply`), the
    /// same test as [`UUri::is_notification_destination`].
    #[must_use]
    pub const fn is_rpc_response(&self) -> bool {
        self.resource_field == 0
    }

    /// Whether the resource is a topic, `0x8000..=0xFFFE` (`UUri.topic`).
    #[must_use]
    pub const fn is_event(&self) -> bool {
        matches!(self.resource_field, 0x8000..=0xFFFE)
    }

    /// Whether the resource is the notification endpoint `0` (`UUri.reply`),
    /// the same test as [`UUri::is_rpc_response`].
    #[must_use]
    pub const fn is_notification_destination(&self) -> bool {
        self.resource_field == 0
    }
}

/// Field-wise equality; authorities compare their active bytes.
impl PartialEq for UUri {
    fn eq(&self, other: &Self) -> bool {
        self.entity_field == other.entity_field
            && self.major_field == other.major_field
            && self.resource_field == other.resource_field
            && self.authority_field == other.authority_field
    }
}

impl Eq for UUri {}

impl<'a> UUriRef<'a> {
    /// A checked local borrowed view (empty authority, nonzero `instance_id`),
    /// usable in `const` and `static` `.rodata` tables.
    ///
    /// ```
    /// use up_core::uri::UUriError;
    /// use up_core::UUriRef;
    ///
    /// const VIEW: Result<UUriRef<'static>, UUriError> = UUriRef::local(0x10A, 2, 1, 0x8001);
    /// assert!(VIEW.is_ok());
    /// assert_eq!(UUriRef::local(0x10A, 0, 1, 0x8001), Err(UUriError::ZeroInstanceId));
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::ZeroInstanceId`] when `instance_id == 0`.
    #[must_use = "check for a zero entity instance identifier"]
    pub const fn local(
        type_id: u16,
        instance_id: u16,
        major_version: u8,
        resource_id: u16,
    ) -> Result<Self, UUriError> {
        if instance_id == 0 {
            Err(UUriError::ZeroInstanceId)
        } else {
            Ok(Self {
                authority_slice: &[],
                entity_field: EntityId::from_parts(type_id, instance_id),
                major_field: major_version,
                resource_field: resource_id,
            })
        }
    }

    /// A `const`-constructible view over an already-UTF-8 `authority` string
    /// slice and the remaining address fields.
    ///
    /// Like [`UUriRef::try_from_parts`], this checks authority capacity only;
    /// call [`UUriRef::validate`] to enforce the host grammar and nonzero
    /// instance.
    ///
    /// ```
    /// use up_core::uri::UUriError;
    /// use up_core::{EntityId, UUriRef};
    ///
    /// const VIEW: Result<UUriRef<'static>, UUriError> =
    ///     UUriRef::from_str_parts("vcu-1", EntityId::from_parts(0x10A, 2), 1, 0x8001);
    /// assert!(VIEW.is_ok());
    /// ```
    ///
    /// # Errors
    ///
    /// [`UUriError::AuthorityTooLong`] when `authority` is longer than
    /// [`MAX_AUTHORITY_LEN`] bytes.
    #[must_use = "check for an authority capacity error"]
    pub const fn from_str_parts(
        authority: &'a str,
        entity_id: EntityId,
        major_version: u8,
        resource_id: u16,
    ) -> Result<Self, UUriError> {
        let authority_bytes = authority.as_bytes();
        if authority_bytes.len() > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        Ok(Self {
            authority_slice: authority_bytes,
            entity_field: entity_id,
            major_field: major_version,
            resource_field: resource_id,
        })
    }

    /// A view over `authority_bytes` and the other fields.
    ///
    /// # Errors
    ///
    /// [`UUriError::InvalidUtf8`] for an authority that is not UTF-8 and
    /// [`UUriError::AuthorityTooLong`] for one longer than 128 bytes.
    #[must_use = "check for UTF-8 or authority capacity error"]
    pub fn try_from_parts(
        authority_bytes: &'a [u8],
        entity_id: EntityId,
        major_version: u8,
        resource_id: u16,
    ) -> Result<Self, UUriError> {
        if !authority::is_valid_utf8(authority_bytes) {
            return Err(UUriError::InvalidUtf8);
        }
        if authority_bytes.len() > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        Ok(Self {
            authority_slice: authority_bytes,
            entity_field: entity_id,
            major_field: major_version,
            resource_field: resource_id,
        })
    }

    /// The authority bytes.
    #[must_use]
    pub const fn authority_bytes(&self) -> &'a [u8] {
        self.authority_slice
    }

    /// The authority as UTF-8 text, empty for the local device.
    #[must_use]
    #[inline]
    pub fn authority_str(&self) -> &'a str {
        match core::str::from_utf8(self.authority_slice) {
            Ok(text) => text,
            // Unreachable: `try_from_parts`, `from_str_parts`, and `to_uri_ref` store valid UTF-8.
            Err(_) => "",
        }
    }

    /// The packed entity identifier.
    #[must_use = "returns the packed EntityId without side effects"]
    pub const fn entity_id(&self) -> EntityId {
        self.entity_field
    }

    /// The packed 32-bit `ue_id`.
    #[must_use]
    pub const fn uentity_id(&self) -> u32 {
        self.entity_field.as_u32()
    }

    /// The service type (`ue_id & 0xFFFF`).
    #[must_use]
    pub const fn uentity_type_id(&self) -> u16 {
        self.entity_field.type_id()
    }

    /// The deployment instance (`ue_id >> 16`).
    #[must_use]
    pub const fn uentity_instance_id(&self) -> u16 {
        self.entity_field.instance_id()
    }

    /// The major version.
    #[must_use]
    pub const fn uentity_major_version(&self) -> u8 {
        self.major_field
    }

    /// The resource identifier.
    #[must_use]
    pub const fn resource_id(&self) -> u16 {
        self.resource_field
    }

    /// Whether the authority is empty, so the address names the local device.
    #[must_use]
    pub const fn has_unnamed_authority(&self) -> bool {
        self.authority_slice.is_empty()
    }

    /// Whether the authority is the wildcard `"*"`.
    #[must_use]
    pub fn has_wildcard_authority(&self) -> bool {
        self.authority_slice.len() == 1
            && byte_or(self.authority_slice, 0, 0) == WILDCARD_AUTHORITY_BYTE
    }

    /// Whether the service type is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_entity_type(&self) -> bool {
        self.entity_field.has_wildcard_type()
    }

    /// Whether the instance is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_entity_instance(&self) -> bool {
        self.entity_field.has_wildcard_instance()
    }

    /// Whether the major version is the wildcard `0xFF`.
    #[must_use]
    pub const fn has_wildcard_version(&self) -> bool {
        self.major_field == WILDCARD_VERSION_MAJOR
    }

    /// Whether the resource is the wildcard `0xFFFF`.
    #[must_use]
    pub const fn has_wildcard_resource_id(&self) -> bool {
        self.resource_field == WILDCARD_RESOURCE_ID
    }

    /// Whether any of the five fields is a wildcard (not `UUri.concrete`).
    #[must_use]
    pub fn is_wildcard(&self) -> bool {
        self.has_wildcard_authority()
            || self.has_wildcard_entity_type()
            || self.has_wildcard_entity_instance()
            || self.has_wildcard_version()
            || self.has_wildcard_resource_id()
    }

    /// Whether no field is a wildcard (`UUri.concrete`).
    #[must_use]
    pub fn is_concrete(&self) -> bool {
        !self.is_wildcard()
    }

    /// Whether the resource is an RPC method, `1..=0x7FFF` (`UUri.method`).
    #[must_use]
    pub const fn is_rpc_method(&self) -> bool {
        matches!(self.resource_field, 1..=0x7FFF)
    }

    /// Whether the resource is the reply endpoint `0` (`UUri.reply`).
    #[must_use]
    pub const fn is_rpc_response(&self) -> bool {
        self.resource_field == 0
    }

    /// Whether the resource is a topic, `0x8000..=0xFFFE` (`UUri.topic`).
    #[must_use]
    pub const fn is_event(&self) -> bool {
        matches!(self.resource_field, 0x8000..=0xFFFE)
    }

    /// Whether the resource is the notification endpoint `0` (`UUri.reply`).
    #[must_use]
    pub const fn is_notification_destination(&self) -> bool {
        self.resource_field == 0
    }

    /// Checked-use validity, as for [`UUri::is_valid`].
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let len = self.authority_slice.len();
        if len > MAX_AUTHORITY_LEN {
            return false;
        }
        (len == 0 || host::is_valid_host_range(self.authority_slice, 0, len))
            && self.entity_field.is_valid()
    }

    /// Checked-use validity with the reason for a refusal, as for
    /// [`UUri::validate`].
    ///
    /// # Errors
    ///
    /// The first of [`UUriError::AuthorityTooLong`],
    /// [`UUriError::InvalidAuthority`] and [`UUriError::ZeroInstanceId`] that
    /// applies.
    pub fn validate(&self) -> Result<(), UUriError> {
        let len = self.authority_slice.len();
        if len > MAX_AUTHORITY_LEN {
            return Err(UUriError::AuthorityTooLong);
        }
        if len != 0 && !host::is_valid_host_range(self.authority_slice, 0, len) {
            return Err(UUriError::InvalidAuthority);
        }
        if !self.entity_field.is_valid() {
            return Err(UUriError::ZeroInstanceId);
        }
        Ok(())
    }

    /// Copy into an owned [`UUri`]. The view already holds a UTF-8 authority
    /// within capacity, so this cannot fail.
    #[must_use = "copies the address without side effects"]
    pub fn to_owned_uuri(self) -> UUri {
        let len = self.authority_slice.len();
        let authority = match authority::copy_authority_range(self.authority_slice, 0, len) {
            Ok(authority) => authority,
            // Unreachable: `try_from_parts` and `to_uri_ref` bound the length.
            Err(_) => AuthorityName::empty(),
        };
        UUri::from_packed_fields(
            authority,
            self.entity_field,
            self.major_field,
            self.resource_field,
        )
    }
}

impl<'a> From<&'a UUri> for UUriRef<'a> {
    /// [`UUri::to_uri_ref`].
    fn from(address: &'a UUri) -> Self {
        address.to_uri_ref()
    }
}

impl From<UUriRef<'_>> for UUri {
    /// [`UUriRef::to_owned_uuri`].
    fn from(view: UUriRef<'_>) -> Self {
        view.to_owned_uuri()
    }
}
