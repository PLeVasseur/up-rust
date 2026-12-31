// SPDX-License-Identifier: Apache-2.0
//! Message types and priority classes.

use super::UAttributesError;
use core::cmp::Ordering;

/// The message kinds (`UMessageType` without its unset sentinel, which is
/// `None`).
///
/// Discriminants match the uProtocol wire values `1..=4` so `0` is uninhabited
/// and `Option<UMessageType>::None` uses the all-zero niche (`0x00`), keeping
/// static empty headers and frames in `.bss` (`0 B .data`).
#[must_use]
#[repr(u8)]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub enum UMessageType {
    /// Publish event (`1`, `"up-pub.v1"`).
    Publish = 1,
    /// RPC request (`2`, `"up-req.v1"`).
    Request = 2,
    /// RPC response (`3`, `"up-res.v1"`).
    Response = 3,
    /// Notification (`4`, `"up-not.v1"`).
    Notification = 4,
}

impl PartialEq for UMessageType {
    fn eq(&self, other: &Self) -> bool {
        self.to_i32() == other.to_i32()
    }
}

impl Eq for UMessageType {}

impl UMessageType {
    /// The message type number, `1..=4` (`(descriptor kind).1`). The unset
    /// type is `0`.
    ///
    /// ```
    /// use up_core::UMessageType;
    ///
    /// assert_eq!(UMessageType::Notification.to_i32(), 4);
    /// assert_eq!(None.map_or(0, UMessageType::to_i32), 0);
    /// ```
    #[must_use]
    pub const fn to_i32(self) -> i32 {
        match self {
            UMessageType::Publish => 1,
            UMessageType::Request => 2,
            UMessageType::Response => 3,
            UMessageType::Notification => 4,
        }
    }

    /// The CloudEvents type (`(descriptor kind).2`).
    ///
    /// ```
    /// use up_core::UMessageType;
    ///
    /// assert_eq!(UMessageType::Request.as_cloud_event_str(), "up-req.v1");
    /// ```
    #[must_use]
    pub const fn as_cloud_event_str(self) -> &'static str {
        match self {
            UMessageType::Publish => "up-pub.v1",
            UMessageType::Request => "up-req.v1",
            UMessageType::Response => "up-res.v1",
            UMessageType::Notification => "up-not.v1",
        }
    }

    /// The wire message type byte, `1..=4` (`(descriptor kind).1`). The unset
    /// type is `0`.
    ///
    /// ```
    /// use up_core::UMessageType;
    ///
    /// assert_eq!(UMessageType::Publish.as_wire_u8(), 1);
    /// assert_eq!(UMessageType::Notification.as_wire_u8(), 4);
    /// ```
    #[must_use]
    pub const fn as_wire_u8(self) -> u8 {
        match self {
            UMessageType::Publish => 1,
            UMessageType::Request => 2,
            UMessageType::Response => 3,
            UMessageType::Notification => 4,
        }
    }

    /// Read a wire message type byte (`kind?`). `Ok(None)` is the unset type `0`.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::UnknownMessageType`] for a byte outside `0..=4`.
    ///
    /// ```
    /// use up_core::attributes::UAttributesError;
    /// use up_core::UMessageType;
    ///
    /// assert_eq!(UMessageType::from_wire_u8(3), Ok(Some(UMessageType::Response)));
    /// assert_eq!(UMessageType::from_wire_u8(0), Ok(None));
    /// assert_eq!(UMessageType::from_wire_u8(5), Err(UAttributesError::UnknownMessageType));
    /// ```
    #[must_use = "handle an unknown message type"]
    pub const fn from_wire_u8(raw: u8) -> Result<Option<UMessageType>, UAttributesError> {
        match raw {
            0 => Ok(None),
            1 => Ok(Some(UMessageType::Publish)),
            2 => Ok(Some(UMessageType::Request)),
            3 => Ok(Some(UMessageType::Response)),
            4 => Ok(Some(UMessageType::Notification)),
            _ => Err(UAttributesError::UnknownMessageType),
        }
    }

    /// Read a message type number (`kind?`). `Ok(None)` is the unset type `0`.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::UnknownMessageType`] for a number outside `0..=4`.
    ///
    /// ```
    /// use up_core::attributes::UAttributesError;
    /// use up_core::UMessageType;
    ///
    /// assert_eq!(UMessageType::from_i32(3), Ok(Some(UMessageType::Response)));
    /// assert_eq!(UMessageType::from_i32(0), Ok(None));
    /// assert_eq!(UMessageType::from_i32(5), Err(UAttributesError::UnknownMessageType));
    /// ```
    #[must_use = "handle an unknown message type"]
    pub const fn from_i32(raw: i32) -> Result<Option<UMessageType>, UAttributesError> {
        match raw {
            0 => Ok(None),
            1 => Ok(Some(UMessageType::Publish)),
            2 => Ok(Some(UMessageType::Request)),
            3 => Ok(Some(UMessageType::Response)),
            4 => Ok(Some(UMessageType::Notification)),
            _ => Err(UAttributesError::UnknownMessageType),
        }
    }
}

/// The seven priority classes, lowest first (`UPriority` without its unset
/// sentinel, which is `None`).
///
/// ```
/// use up_core::UPriority;
///
/// assert!(UPriority::CS6 > UPriority::CS4);
/// assert!(None < Some(UPriority::CS0));
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub enum UPriority {
    /// Low priority, with no assured bandwidth (`1`).
    CS0,
    /// Default class when unset (`2`).
    CS1,
    /// Operations, administration and management (`3`).
    CS2,
    /// Streaming of multimedia content (`4`).
    CS3,
    /// Lowest class an RPC request may carry (`5`).
    CS4,
    /// Important traffic (`6`).
    CS5,
    /// Highest priority class (`7`).
    CS6,
}

impl PartialEq for UPriority {
    fn eq(&self, other: &Self) -> bool {
        self.rank() == other.rank()
    }
}

impl Eq for UPriority {}

impl Ord for UPriority {
    /// Compare the ranks.
    fn cmp(&self, other: &Self) -> Ordering {
        let (rank, other_rank) = (self.rank(), other.rank());
        if rank < other_rank {
            Ordering::Less
        } else if rank == other_rank {
            Ordering::Equal
        } else {
            Ordering::Greater
        }
    }
}

impl PartialOrd for UPriority {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl UPriority {
    /// Position in the priority order, `1..=7` (`UPriority.rank`). The unset
    /// class ranks below every other, at `0`.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            UPriority::CS0 => 1,
            UPriority::CS1 => 2,
            UPriority::CS2 => 3,
            UPriority::CS3 => 4,
            UPriority::CS4 => 5,
            UPriority::CS5 => 6,
            UPriority::CS6 => 7,
        }
    }

    /// The priority number (`Int32.ofNat priority.rank`). The unset class is
    /// `0`.
    ///
    /// ```
    /// use up_core::UPriority;
    ///
    /// assert_eq!(UPriority::CS4.to_i32(), 5);
    /// ```
    #[must_use]
    pub const fn to_i32(self) -> i32 {
        self.rank() as i32
    }

    /// Read a priority number. `Ok(None)` is the unset class `0`.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::UnknownPriority`] for a number outside `0..=7`.
    ///
    /// ```
    /// use up_core::attributes::UAttributesError;
    /// use up_core::UPriority;
    ///
    /// assert_eq!(UPriority::from_i32(7), Ok(Some(UPriority::CS6)));
    /// assert_eq!(UPriority::from_i32(-1), Err(UAttributesError::UnknownPriority));
    /// ```
    #[must_use = "handle an unknown priority"]
    pub const fn from_i32(raw: i32) -> Result<Option<UPriority>, UAttributesError> {
        match raw {
            0 => Ok(None),
            1 => Ok(Some(UPriority::CS0)),
            2 => Ok(Some(UPriority::CS1)),
            3 => Ok(Some(UPriority::CS2)),
            4 => Ok(Some(UPriority::CS3)),
            5 => Ok(Some(UPriority::CS4)),
            6 => Ok(Some(UPriority::CS5)),
            7 => Ok(Some(UPriority::CS6)),
            _ => Err(UAttributesError::UnknownPriority),
        }
    }

    /// At or above the CS4 floor of an RPC request (`UPriority.isRpcEligible`).
    #[must_use]
    pub const fn is_rpc_eligible(self) -> bool {
        self.rank() >= 5
    }

    /// The class a request is created with (`originatePriority`): CS4 unless
    /// one was chosen.
    ///
    /// ```
    /// use up_core::UPriority;
    ///
    /// assert_eq!(UPriority::originate(None), UPriority::CS4);
    /// assert_eq!(UPriority::originate(Some(UPriority::CS6)), UPriority::CS6);
    /// ```
    pub const fn originate(choice: Option<UPriority>) -> UPriority {
        match choice {
            Some(chosen) => chosen,
            None => UPriority::CS4,
        }
    }

    /// The number used for non-RPC scheduling (`effectivePriority`): the unset
    /// number reads as CS1 and every other number is kept.
    #[must_use]
    pub const fn effective_i32(raw: i32) -> i32 {
        if raw == 0 {
            2
        } else {
            raw
        }
    }
}

/// The number of CS4, CS5 or CS6 (`rpcPriority`).
pub(super) const fn is_rpc_priority(raw: i32) -> bool {
    raw == 5 || raw == 6 || raw == 7
}

/// The unset number or the number of a class (`priorityInDomain`).
pub(super) const fn is_known_priority(raw: i32) -> bool {
    0 <= raw && raw <= 7
}
