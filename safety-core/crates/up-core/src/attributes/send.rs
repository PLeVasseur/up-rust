// SPDX-License-Identifier: Apache-2.0
//! Checked submission (`Decision`, `sendWith`, `send`).

use super::{TraceRules, UAttributesValidationError, UMessage};
use crate::diag::{FaultCode, DETAIL_SEND_REFUSAL, DOMAIN_VALIDATION};
use crate::status::{RefusalCode, UCode, UStatusCode};

/// A refusal from outside this crate, with the identifier of its cause.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct SendRefusal {
    /// Why the message was refused.
    pub code: RefusalCode,
    /// The caller's identifier for the cause.
    pub cause: u64,
}

impl SendRefusal {
    /// The canonical [`RefusalCode`] carried by this refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        self.code
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.code.to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_VALIDATION`] / [`DETAIL_SEND_REFUSAL`].
    pub const fn fault_code(self) -> FaultCode {
        FaultCode::for_domain_refusal(DOMAIN_VALIDATION, DETAIL_SEND_REFUSAL, self.code)
    }
}

/// What the caller's own stages decided about a message. Named fields keep the
/// two refusals apart.
///
/// ```
/// use up_core::attributes::SendOutcomes;
///
/// let outside = SendOutcomes { is_in_domain: false, ..SendOutcomes::accepted() };
/// assert!(outside.earlier.is_none() && outside.failure.is_none());
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct SendOutcomes {
    /// An earlier contract refusal.
    pub earlier: Option<SendRefusal>,
    /// Whether the message lies in the intrinsic domain.
    pub is_in_domain: bool,
    /// A later negotiated, runtime or delivery failure.
    pub failure: Option<SendRefusal>,
}

impl SendOutcomes {
    /// Every stage accepted the message.
    pub const fn accepted() -> Self {
        SendOutcomes {
            earlier: None,
            is_in_domain: true,
            failure: None,
        }
    }
}

/// The outcome of a submission. A refusal keeps its stage and the supplied
/// cause.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub enum SendDecision<'a> {
    /// The header, or its agreement with the payload, failed validation.
    Invalid(UAttributesValidationError),
    /// [`SendOutcomes::earlier`].
    Earlier(SendRefusal),
    /// Outside the intrinsic domain.
    OutOfRange,
    /// [`SendOutcomes::failure`].
    Runtime(SendRefusal),
    /// Hand over this message, with both attributes and payload.
    Handed(&'a UMessage<'a>),
}

impl<'a> SendDecision<'a> {
    /// Borrow the handed message when this decision is [`SendDecision::Handed`].
    #[must_use]
    pub const fn handed(self) -> Option<&'a UMessage<'a>> {
        match self {
            SendDecision::Handed(message) => Some(message),
            _ => None,
        }
    }

    /// The operation status (`Decision.code`).
    #[must_use = "report the operation status"]
    pub const fn code(self) -> UCode {
        match self {
            SendDecision::Earlier(refusal) | SendDecision::Runtime(refusal) => refusal.code.code(),
            _ => self.own_code(),
        }
    }

    /// The status of a decision without a supplied refusal.
    // Kept out of `code`: Arm targets turn the joint five-way match into a jump
    // table, which a static stack audit cannot follow.
    #[inline(never)]
    const fn own_code(self) -> UCode {
        match self {
            SendDecision::Invalid(_) => UCode::InvalidArgument,
            SendDecision::OutOfRange => UCode::OutOfRange,
            _ => UCode::Ok,
        }
    }

    /// Validation first, then the supplied outcomes in field order
    /// (`sendWith`).
    #[must_use = "act on the decision"]
    pub fn decide_with(
        rules: TraceRules,
        message: &'a UMessage<'a>,
        outcomes: SendOutcomes,
    ) -> SendDecision<'a> {
        match message.validate_with(rules) {
            Ok(()) => {}
            Err(error) => return SendDecision::Invalid(error),
        }
        if let Some(refusal) = outcomes.earlier {
            return SendDecision::Earlier(refusal);
        }
        if !outcomes.is_in_domain {
            return SendDecision::OutOfRange;
        }
        if let Some(refusal) = outcomes.failure {
            return SendDecision::Runtime(refusal);
        }
        SendDecision::Handed(message)
    }

    /// [`SendDecision::decide_with`] under [`TraceRules::KnownPrefix`]
    /// (`send`).
    #[must_use = "act on the decision"]
    pub fn decide(message: &'a UMessage<'a>, outcomes: SendOutcomes) -> SendDecision<'a> {
        SendDecision::decide_with(TraceRules::KnownPrefix, message, outcomes)
    }
}
