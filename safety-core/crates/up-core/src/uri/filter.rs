// SPDX-License-Identifier: Apache-2.0
//! Wildcard pattern matching (`UUri.rawAccepts` and `UUri.checkedMatch`).

use super::{UUri, UUriError, UUriRef};
use crate::status::bytes_eq;

impl UUri {
    /// Whether `self`, read as a pattern, matches `candidate`
    /// (`UUri.rawAccepts`). Wildcards count on the pattern side only, and
    /// neither address is checked for validity: use [`UUri::checked_match`]
    /// for addresses built from decoded input.
    ///
    /// ```
    /// use up_core::uri::UUri;
    ///
    /// let pattern: UUri = "/10A/FFFF/1/FFFF".parse()?;
    /// let hit: UUri = "/10A/3/1/8001".parse()?;
    /// let miss: UUri = "/10B/3/1/8001".parse()?;
    /// assert!(pattern.matches(&hit) && !pattern.matches(&miss));
    /// // A wildcard in the candidate does not match a concrete pattern field.
    /// assert!(!hit.matches(&pattern));
    /// # Ok::<(), up_core::uri::UUriError>(())
    /// ```
    #[must_use]
    pub fn matches(&self, candidate: &UUri) -> bool {
        self.to_uri_ref().matches(&candidate.to_uri_ref())
    }

    /// Submit `candidate` to the filter `self` after checking both
    /// (`UUri.checkedMatch`): `Ok` carries [`UUri::matches`].
    ///
    /// ```
    /// use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
    ///
    /// let filter = UUri::any();
    /// let zero_instance =
    ///     UUri::from_packed_fields(AuthorityName::empty(), EntityId::from_parts(1, 0), 1, 1);
    /// assert_eq!(filter.checked_match(&zero_instance), Err(UUriError::ZeroInstanceId));
    /// ```
    ///
    /// # Errors
    ///
    /// For the pattern and then the candidate: [`UUriError::AuthorityTooLong`]
    /// or [`UUriError::InvalidAuthority`] for a bad authority, and
    /// [`UUriError::ZeroInstanceId`] for instance zero.
    #[must_use = "handle the checked match result or validation error"]
    pub fn checked_match(&self, candidate: &UUri) -> Result<bool, UUriError> {
        if let Err(err) = self.validate() {
            return Err(err);
        }
        if let Err(err) = candidate.validate() {
            return Err(err);
        }
        Ok(self.matches(candidate))
    }
}

const fn field_matches_u16(wildcard: bool, pattern: u16, candidate: u16) -> bool {
    wildcard || pattern == candidate
}

const fn field_matches_u8(wildcard: bool, pattern: u8, candidate: u8) -> bool {
    wildcard || pattern == candidate
}

impl UUriRef<'_> {
    /// Whether `self`, read as a pattern, matches `candidate` without copying
    /// into an owned [`UUri`] (`UUri.rawAccepts`).
    #[must_use]
    pub fn matches(&self, candidate: &UUriRef<'_>) -> bool {
        let auth_ok = if self.has_wildcard_authority() {
            true
        } else {
            bytes_eq(self.authority_bytes(), candidate.authority_bytes())
        };
        if !auth_ok {
            return false;
        }
        if !field_matches_u16(
            self.has_wildcard_entity_type(),
            self.uentity_type_id(),
            candidate.uentity_type_id(),
        ) {
            return false;
        }
        if !field_matches_u16(
            self.has_wildcard_entity_instance(),
            self.uentity_instance_id(),
            candidate.uentity_instance_id(),
        ) {
            return false;
        }
        if !field_matches_u8(
            self.has_wildcard_version(),
            self.uentity_major_version(),
            candidate.uentity_major_version(),
        ) {
            return false;
        }
        field_matches_u16(
            self.has_wildcard_resource_id(),
            self.resource_id(),
            candidate.resource_id(),
        )
    }

    /// Submit `candidate` to the filter `self` after checking both, without
    /// copying into an owned [`UUri`] (`UUri.checkedMatch`).
    ///
    /// # Errors
    ///
    /// As for [`UUri::checked_match`].
    #[must_use = "handle the checked match result or validation error"]
    pub fn checked_match(&self, candidate: &UUriRef<'_>) -> Result<bool, UUriError> {
        if let Err(err) = self.validate() {
            return Err(err);
        }
        if let Err(err) = candidate.validate() {
            return Err(err);
        }
        Ok(self.matches(candidate))
    }
}
