// SPDX-License-Identifier: Apache-2.0
//! What an owned route needs, fixed once when a transport prepares the route.

use std::fmt;

use up_core::{RouteDirection, UCode, UUri};

use super::filter::{MessageFilter, MessageFilterError};
use crate::status::UStatus;

/// The limits of one owned route. Every limit starts at zero, so a route has only what the
/// integrator states. Each setter names its limit.
///
/// ```
/// use up_rust::{OwnedBudget, OwnedRouteError, RouteDirection};
///
/// let budget = OwnedBudget::new()
///     .with_receiver_limit(4)
///     .with_return_limit(4)
///     .with_work_limit(8)
///     .with_max_payload_bytes(1024);
/// assert_eq!(budget.validate(RouteDirection::ReceiveOnly), Ok(()));
/// // The same limits do not allow sending.
/// assert_eq!(
///     budget.validate(RouteDirection::Bidirectional),
///     Err(OwnedRouteError::ZeroSenderLimit)
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct OwnedBudget {
    sender_limit: u32,
    receiver_limit: u32,
    return_limit: u32,
    work_limit: u32,
    max_payload_bytes: u32,
    sender_backing_bytes: Option<u64>,
}

impl OwnedBudget {
    /// A budget of zero.
    pub const fn new() -> Self {
        OwnedBudget {
            sender_limit: 0,
            receiver_limit: 0,
            return_limit: 0,
            work_limit: 0,
            max_payload_bytes: 0,
            sender_backing_bytes: None,
        }
    }

    /// The most reservations that may be open at once.
    pub const fn with_sender_limit(mut self, frames: u32) -> Self {
        self.sender_limit = frames;
        self
    }

    /// The most received frames that may wait for the application.
    pub const fn with_receiver_limit(mut self, frames: u32) -> Self {
        self.receiver_limit = frames;
        self
    }

    /// The most returned buffers that may wait for the transport. At least the receiver limit.
    pub const fn with_return_limit(mut self, frames: u32) -> Self {
        self.return_limit = frames;
        self
    }

    /// The most frames that one step of the transport looks at.
    pub const fn with_work_limit(mut self, frames: u32) -> Self {
        self.work_limit = frames;
        self
    }

    /// The longest payload in bytes.
    pub const fn with_max_payload_bytes(mut self, bytes: u32) -> Self {
        self.max_payload_bytes = bytes;
        self
    }

    /// The memory that all unsent frames may use together. The default is the sender limit times the
    /// longest payload.
    pub const fn with_sender_backing_bytes(mut self, bytes: u64) -> Self {
        self.sender_backing_bytes = Some(bytes);
        self
    }

    /// The most reservations that may be open at once.
    #[must_use]
    pub const fn sender_limit(&self) -> u32 {
        self.sender_limit
    }

    /// The most received frames that may wait for the application.
    #[must_use]
    pub const fn receiver_limit(&self) -> u32 {
        self.receiver_limit
    }

    /// The most returned buffers that may wait for the transport.
    #[must_use]
    pub const fn return_limit(&self) -> u32 {
        self.return_limit
    }

    /// The most frames that one step of the transport looks at.
    #[must_use]
    pub const fn work_limit(&self) -> u32 {
        self.work_limit
    }

    /// The longest payload in bytes.
    #[must_use]
    pub const fn max_payload_bytes(&self) -> u32 {
        self.max_payload_bytes
    }

    /// The memory that all unsent frames may use together.
    #[must_use]
    pub fn sender_backing_bytes(&self) -> u64 {
        self.sender_backing_bytes.unwrap_or_else(|| {
            u64::from(self.sender_limit).saturating_mul(u64::from(self.max_payload_bytes))
        })
    }

    /// Checks the limits against what the route does. A limit for a direction that the route does not
    /// have is refused too, because it reserves nothing.
    ///
    /// # Errors
    ///
    /// The first limit that is wrong, in the order of the variants of [`OwnedRouteError`].
    pub fn validate(&self, direction: RouteDirection) -> Result<(), OwnedRouteError> {
        if direction.allows_send() {
            if self.sender_limit == 0 {
                return Err(OwnedRouteError::ZeroSenderLimit);
            }
            if self.sender_backing_bytes() < u64::from(self.max_payload_bytes) {
                return Err(OwnedRouteError::BackingBelowOnePayload);
            }
        } else if self.sender_limit != 0 || self.sender_backing_bytes.is_some() {
            return Err(OwnedRouteError::UnusedSenderLimit);
        }
        if direction.allows_receive() {
            if self.receiver_limit == 0 {
                return Err(OwnedRouteError::ZeroReceiverLimit);
            }
            if self.return_limit < self.receiver_limit {
                return Err(OwnedRouteError::ReturnLimitBelowReceiverLimit);
            }
        } else if self.receiver_limit != 0 || self.return_limit != 0 {
            return Err(OwnedRouteError::UnusedReceiverLimit);
        }
        if self.work_limit == 0 {
            return Err(OwnedRouteError::ZeroWorkLimit);
        }
        Ok(())
    }
}

/// Why an owned route was refused at setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnedRouteError {
    /// The route sends but may not hold a reservation.
    ZeroSenderLimit,
    /// The memory for unsent frames is smaller than one payload.
    BackingBelowOnePayload,
    /// The route never sends but has a sender limit.
    UnusedSenderLimit,
    /// The route receives but may not hold a frame.
    ZeroReceiverLimit,
    /// Fewer buffers can be returned than received.
    ReturnLimitBelowReceiverLimit,
    /// The route never receives but has a receiver or return limit.
    UnusedReceiverLimit,
    /// The transport may not do any work.
    ZeroWorkLimit,
    /// The addresses are not valid.
    Addresses(MessageFilterError),
}

impl fmt::Display for OwnedRouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OwnedRouteError::ZeroSenderLimit => {
                f.write_str("the route sends but its sender limit is 0")
            }
            OwnedRouteError::BackingBelowOnePayload => {
                f.write_str("the sender backing is smaller than one payload")
            }
            OwnedRouteError::UnusedSenderLimit => {
                f.write_str("the route never sends but has a sender limit")
            }
            OwnedRouteError::ZeroReceiverLimit => {
                f.write_str("the route receives but its receiver limit is 0")
            }
            OwnedRouteError::ReturnLimitBelowReceiverLimit => {
                f.write_str("the return limit is below the receiver limit")
            }
            OwnedRouteError::UnusedReceiverLimit => {
                f.write_str("the route never receives but has a receiver or return limit")
            }
            OwnedRouteError::ZeroWorkLimit => f.write_str("the work limit is 0"),
            OwnedRouteError::Addresses(error) => write!(f, "route addresses: {error}"),
        }
    }
}

impl std::error::Error for OwnedRouteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            OwnedRouteError::Addresses(error) => Some(error),
            _ => None,
        }
    }
}

/// A refused route setup is an `INVALID_ARGUMENT`.
impl From<OwnedRouteError> for UStatus {
    fn from(error: OwnedRouteError) -> Self {
        UStatus::fail(UCode::InvalidArgument, error.to_string())
    }
}

/// One owned route: its direction, its addresses and its limits.
///
/// A transport takes it in its own setup method and returns the
/// [`RouteHandle`](up_core::RouteHandle) that
/// [`reserve_owned`](super::UOwnedTransport::reserve_owned) and
/// [`receive_owned`](super::UOwnedTransport::receive_owned) take.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct OwnedRouteConfig {
    direction: RouteDirection,
    addresses: MessageFilter,
    budget: OwnedBudget,
}

impl OwnedRouteConfig {
    /// A route for messages from `source` to `sink`, both of which may hold wildcards.
    ///
    /// ```
    /// use up_rust::{OwnedBudget, OwnedRouteConfig, RouteDirection, UUri};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
    /// let budget = OwnedBudget::new().with_sender_limit(2).with_work_limit(8);
    /// let route = OwnedRouteConfig::new(RouteDirection::SendOnly, &topic, None, budget)?;
    /// assert_eq!(route.addresses().source(), &topic);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// The first refusal of [`OwnedBudget::validate`] or [`MessageFilter::new`].
    pub fn new(
        direction: RouteDirection,
        source: &UUri,
        sink: Option<&UUri>,
        budget: OwnedBudget,
    ) -> Result<Self, OwnedRouteError> {
        budget.validate(direction)?;
        let addresses = MessageFilter::new(source, sink).map_err(OwnedRouteError::Addresses)?;
        Ok(OwnedRouteConfig {
            direction,
            addresses,
            budget,
        })
    }

    /// Which operations the route allows.
    pub fn direction(&self) -> RouteDirection {
        self.direction
    }

    /// Which messages travel on the route.
    #[must_use = "borrows the addresses"]
    pub fn addresses(&self) -> &MessageFilter {
        &self.addresses
    }

    /// The limits of the route.
    pub fn budget(&self) -> OwnedBudget {
        self.budget
    }
}
