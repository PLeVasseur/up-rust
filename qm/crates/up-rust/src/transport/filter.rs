// SPDX-License-Identifier: Apache-2.0
//! Validated local device identity and the address filter that every classic transport shares.

use std::fmt;
use std::str::FromStr;

use up_core::uri::{WILDCARD_ENTITY_INSTANCE_ID, WILDCARD_RESOURCE_ID};
use up_core::{AuthorityName, UCode, UMessageType, UUri, UUriError};

use crate::attributes::UAttributes;
use crate::status::UStatus;

/// First resource ID of an event.
const FIRST_TOPIC: u16 = 0x8000;

/// Why an [`AuthorityName`] cannot identify the local device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalAuthorityError {
    /// The wildcard authority `"*"` cannot name a concrete local device.
    Wildcard,
    /// The authority breaks uProtocol host grammar or length rules.
    Invalid(UUriError),
}

impl fmt::Display for LocalAuthorityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocalAuthorityError::Wildcard => {
                f.write_str("the wildcard authority \"*\" cannot name a local device")
            }
            LocalAuthorityError::Invalid(error) => write!(f, "local authority: {error}"),
        }
    }
}

impl std::error::Error for LocalAuthorityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LocalAuthorityError::Wildcard => None,
            LocalAuthorityError::Invalid(error) => Some(error),
        }
    }
}

/// An invalid local authority is an `INVALID_ARGUMENT`.
impl From<LocalAuthorityError> for UStatus {
    fn from(error: LocalAuthorityError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// A validated local device authority: either unnamed (`""`) or a concrete non-wildcard device name.
///
/// Wildcards (`"*"`) are refused so a local-only filter (`up:/EF/3/4/0`) can never silently widen to
/// match remote authorities.
///
/// ```
/// use up_rust::{AuthorityName, LocalAuthority, LocalAuthorityError};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let device: LocalAuthority = "device1".parse()?;
/// assert_eq!(device.as_authority().as_str(), "device1");
/// assert!(LocalAuthority::unnamed().is_unnamed());
/// assert_eq!(
///     LocalAuthority::new(AuthorityName::wildcard()),
///     Err(LocalAuthorityError::Wildcard)
/// );
/// assert_eq!("*".parse::<LocalAuthority>(), Err(LocalAuthorityError::Wildcard));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[must_use]
pub struct LocalAuthority(AuthorityName);

impl LocalAuthority {
    /// Unnamed local device: an empty authority matches only another empty authority.
    pub const fn unnamed() -> Self {
        LocalAuthority(AuthorityName::empty())
    }

    /// Validates `authority` as a local device identity, refusing `"*"` and invalid host names.
    ///
    /// # Errors
    ///
    /// [`LocalAuthorityError::Wildcard`] for `"*"`, or [`LocalAuthorityError::Invalid`] for an
    /// authority that breaks uProtocol host rules.
    pub fn new(authority: AuthorityName) -> Result<Self, LocalAuthorityError> {
        if authority.is_wildcard() {
            return Err(LocalAuthorityError::Wildcard);
        }
        if !authority.is_valid() {
            return Err(LocalAuthorityError::Invalid(UUriError::InvalidAuthority));
        }
        Ok(LocalAuthority(authority))
    }

    /// The validated underlying authority.
    #[must_use = "borrows the authority name"]
    pub fn as_authority(&self) -> &AuthorityName {
        &self.0
    }

    /// True iff this local authority is the unnamed empty authority.
    #[must_use]
    pub const fn is_unnamed(&self) -> bool {
        self.0.is_empty()
    }
}

impl Default for LocalAuthority {
    fn default() -> Self {
        LocalAuthority::unnamed()
    }
}

impl TryFrom<AuthorityName> for LocalAuthority {
    type Error = LocalAuthorityError;

    fn try_from(authority: AuthorityName) -> Result<Self, Self::Error> {
        LocalAuthority::new(authority)
    }
}

impl FromStr for LocalAuthority {
    type Err = LocalAuthorityError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "*" {
            return Err(LocalAuthorityError::Wildcard);
        }
        let authority = AuthorityName::from_valid_bytes(text.as_bytes())
            .map_err(LocalAuthorityError::Invalid)?;
        LocalAuthority::new(authority)
    }
}

impl fmt::Display for LocalAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// Which messages a listener or a pull wants.
///
/// Both addresses may contain wildcards. Without a sink, the filter accepts messages without a sink,
/// and a Publish that is restricted to the local authority.
///
/// The empty authority means "this device". [`MessageFilter::accepts`] and
/// [`MessageFilter::resolved_eq`] therefore substitute a validated [`LocalAuthority`] for an empty
/// authority (never for an explicit `"*"` wildcard) before comparing.
/// The Lean specification's `Uri.accepts` compares authorities literally, so its refinement
/// proof does not cover this substitution.
///
/// ```
/// use up_rust::{LocalAuthority, MessageFilter, UAttributes, UUri};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let any: UUri = "//*/FFFF/FFFF/FF/FFFF".parse()?;
/// let inbox: UUri = "/EF/3/4/0".parse()?;
/// let filter = MessageFilter::new(&any, Some(&inbox))?;
///
/// let id = up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001);
/// let topic: UUri = "//cloud/10AB/1/1/8001".parse()?;
/// let to_device1 = UAttributes::notification(id, topic, "//device1/EF/3/4/0".parse()?)?;
/// let device1: LocalAuthority = "device1".parse()?;
/// let device2: LocalAuthority = "device2".parse()?;
/// assert!(filter.accepts(&device1, &to_device1));
/// assert!(!filter.accepts(&device2, &to_device1));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct MessageFilter {
    source: UUri,
    sink: Option<UUri>,
}

/// Why a pair of filter addresses is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageFilterError {
    /// The source filter is malformed.
    Source(UUriError),
    /// The sink filter is malformed.
    Sink(UUriError),
    /// The two resource IDs select no kind of message. Without a sink the source has to be a topic, a
    /// sink with resource 0 needs a source that can send to it, a method needs a caller (resource 0),
    /// and a wildcard sink needs a wildcard source.
    Resources,
}

impl fmt::Display for MessageFilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MessageFilterError::Source(error) => write!(f, "source filter: {error}"),
            MessageFilterError::Sink(error) => write!(f, "sink filter: {error}"),
            MessageFilterError::Resources => {
                f.write_str("the source and sink resources select no kind of message")
            }
        }
    }
}

impl std::error::Error for MessageFilterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MessageFilterError::Source(error) | MessageFilterError::Sink(error) => Some(error),
            MessageFilterError::Resources => None,
        }
    }
}

/// An invalid filter is an `INVALID_ARGUMENT`.
impl From<MessageFilterError> for UStatus {
    fn from(error: MessageFilterError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// `address`, with the validated local authority in place of an empty one (never replacing `"*"`).
fn resolved(address: &UUri, local: &LocalAuthority) -> UUri {
    if address.has_unnamed_authority() {
        UUri::from_packed_fields(
            local.as_authority().clone(),
            address.entity_id(),
            address.uentity_major_version(),
            address.resource_id(),
        )
    } else {
        address.clone()
    }
}

impl MessageFilter {
    /// A filter for messages from `source` to `sink`.
    ///
    /// # Errors
    ///
    /// [`MessageFilterError`] for a malformed address or a pair that selects no kind of message.
    pub fn new(source: &UUri, sink: Option<&UUri>) -> Result<Self, MessageFilterError> {
        source.validate().map_err(MessageFilterError::Source)?;
        sink.map_or(Ok(()), UUri::validate)
            .map_err(MessageFilterError::Sink)?;
        let from = source.resource_id();
        let selects = match sink.map(UUri::resource_id) {
            None => from >= FIRST_TOPIC,
            Some(0) => from != 0,
            Some(WILDCARD_RESOURCE_ID) => from == WILDCARD_RESOURCE_ID,
            Some(to) => from == 0 && to < FIRST_TOPIC,
        };
        if !selects {
            return Err(MessageFilterError::Resources);
        }
        Ok(MessageFilter {
            source: source.clone(),
            sink: sink.cloned(),
        })
    }

    /// The source filter.
    #[must_use = "borrows the filter address"]
    pub fn source(&self) -> &UUri {
        &self.source
    }

    /// The sink filter.
    #[must_use]
    pub fn sink(&self) -> Option<&UUri> {
        self.sink.as_ref()
    }

    /// Whether `self` and `other` resolve to the exact same filter on device `local`.
    ///
    /// Only empty authorities (`up:/...`) are replaced by `local`; an explicit wildcard authority
    /// (`//*/...`) never compares equal to a concrete or empty authority.
    #[must_use]
    pub fn resolved_eq(&self, other: &Self, local: &LocalAuthority) -> bool {
        if resolved(&self.source, local) != resolved(&other.source, local) {
            return false;
        }
        match (&self.sink, &other.sink) {
            (None, None) => true,
            (Some(left), Some(right)) => resolved(left, local) == resolved(right, local),
            _ => false,
        }
    }

    /// Whether the filter accepts a message with this header, on the device named `local`. With an
    /// unnamed `local`, an empty authority equals only another empty one.
    #[must_use]
    pub fn accepts(&self, local: &LocalAuthority, header: &UAttributes) -> bool {
        let pair = |filter: &UUri, address: &UUri| {
            resolved(filter, local).matches(&resolved(address, local))
        };
        if !pair(&self.source, header.source()) {
            return false;
        }
        match (&self.sink, header.sink()) {
            (None, None) => true,
            (Some(filter), Some(sink)) => pair(filter, sink),
            (None, Some(sink)) => {
                header.kind() == UMessageType::Publish
                    && names_whole_authority(sink, local.as_authority())
            }
            (Some(_), None) => false,
        }
    }
}

/// Whether `sink` selects all of the authority `local` and nothing else.
fn names_whole_authority(sink: &UUri, local: &AuthorityName) -> bool {
    !local.is_empty()
        && sink.authority() == local
        && sink.has_wildcard_entity_type()
        && sink.uentity_instance_id() == WILDCARD_ENTITY_INSTANCE_ID
        && sink.has_wildcard_version()
        && sink.has_wildcard_resource_id()
}
