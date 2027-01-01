// SPDX-License-Identifier: Apache-2.0
//! Payload encoding identifiers and their registry classes
//! (`UPProtocol.Basics.Registry.encodingClass`).

use super::UAttributesError;

/// A sixteen-bit payload encoding identifier (`Id16`).
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct EncodingId(pub u16);

impl PartialEq for EncodingId {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for EncodingId {}

impl From<u16> for EncodingId {
    fn from(number: u16) -> Self {
        EncodingId(number)
    }
}

/// Largest encoding identifier.
const ENCODING_MAX: u32 = 0xFFFF;

impl EncodingId {
    /// The bilateral contract encoding, `0`.
    pub const CONTRACT: EncodingId = EncodingId(0);

    /// Narrow a 32-bit encoding number to an identifier
    /// (`mergeEncoding? [number]`).
    ///
    /// # Errors
    ///
    /// [`UAttributesError::EncodingTooWide`] above `0xFFFF`. Nothing is
    /// truncated.
    ///
    /// ```
    /// use up_core::attributes::UAttributesError;
    /// use up_core::EncodingId;
    ///
    /// assert_eq!(EncodingId::from_u32(0xFFFF), Ok(EncodingId(0xFFFF)));
    /// assert_eq!(EncodingId::from_u32(0x1_0000), Err(UAttributesError::EncodingTooWide));
    /// ```
    #[must_use = "handle an over-wide encoding"]
    pub const fn from_u32(number: u32) -> Result<EncodingId, UAttributesError> {
        if number <= ENCODING_MAX {
            let [b0, b1, _, _] = number.to_le_bytes();
            Ok(EncodingId(u16::from_le_bytes([b0, b1])))
        } else {
            Err(UAttributesError::EncodingTooWide)
        }
    }

    /// The identifier widened to 32 bits.
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        self.0 as u32
    }

    /// The registry interval that holds this identifier (`encodingClass`).
    /// Transports accept every class.
    ///
    /// ```
    /// use up_core::attributes::EncodingClass;
    /// use up_core::EncodingId;
    ///
    /// assert_eq!(EncodingId::CONTRACT.class(), EncodingClass::Contract);
    /// assert_eq!(EncodingId(0xDFFF).class(), EncodingClass::Registry);
    /// assert_eq!(EncodingId(0xF000).class(), EncodingClass::PrivateUse);
    /// assert_eq!(EncodingId(0xFFFF).class(), EncodingClass::Reserved);
    /// ```
    pub const fn class(self) -> EncodingClass {
        let number = self.0;
        if number == 0 {
            EncodingClass::Contract
        } else if number < 0xE000 {
            EncodingClass::Registry
        } else if number < 0xF000 || number == 0xFFFF {
            EncodingClass::Reserved
        } else {
            EncodingClass::PrivateUse
        }
    }
}

/// The registry interval of an encoding identifier. An interval does not imply
/// an assigned payload schema.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum EncodingClass {
    /// `0`: bilateral contract.
    Contract,
    /// `1..=0xDFFF`: registry assignment space, including unassigned values.
    Registry,
    /// `0xE000..=0xEFFF` and `0xFFFF`: neither a wildcard nor available for
    /// private use.
    Reserved,
    /// `0xF000..=0xFFFE`: private agreements.
    PrivateUse,
}
