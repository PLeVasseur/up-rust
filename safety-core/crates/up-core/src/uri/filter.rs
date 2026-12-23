// SPDX-License-Identifier: Apache-2.0
//! Wildcard pattern matching (`UUri.rawAccepts` and `UUri.checkedMatch`).

use super::{UUri, UUriError};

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
    /// # Ok::<(), up_core::UUriError>(())
    /// ```
    #[must_use]
    pub fn matches(&self, candidate: &UUri) -> bool {
        (self.has_wildcard_authority() || self.authority_field == candidate.authority_field)
            && (self.has_wildcard_entity_type()
                || self.uentity_type_id() == candidate.uentity_type_id())
            && (self.has_wildcard_entity_instance()
                || self.uentity_instance_id() == candidate.uentity_instance_id())
            && (self.has_wildcard_version() || self.major_field == candidate.major_field)
            && (self.has_wildcard_resource_id() || self.resource_field == candidate.resource_field)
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
