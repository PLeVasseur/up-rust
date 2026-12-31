// SPDX-License-Identifier: Apache-2.0
//! W3C traceparent validation (`traceValueWithPolicy` and its instances).
//!
//! Text is read as bytes. A value the specification accepts is ASCII, and a byte outside
//! visible ASCII is refused, so reading bytes agrees with reading UTF-8 characters.

use super::text::{BoundedText, MAX_TEXT_LEN};
use super::UAttributesError;
use crate::diag::{FaultCode, DOMAIN_TRACE_PARENT};
use crate::status::{bytes_eq, RefusalCode, UStatusCode};

/// An owned traceparent of at most `N` bytes. Holding one does not mean it is valid: check it
/// with [`TraceParent::validate`].
///
/// # Stack Budget
///
/// Inline size is `N + 4` bytes (rounded up to 4-byte alignment): `4 B` for
/// `profiles::compact::TraceParent` (`N = 0`), `60 B` for
/// `profiles::traced::TraceParent` (`N = 55`), and `132 B` for
/// `profiles::ecu::TraceParent` (`N = 128`).
///
/// ```
/// use up_core::attributes::{TraceParent, TraceRules, UAttributesError};
/// use up_core::profiles::EcuTraceParent;
///
/// let text = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
/// let trace = EcuTraceParent::from_bytes(text)?;
/// assert_eq!(trace.validate(TraceRules::KnownPrefix), Ok(()));
/// assert_eq!(TraceParent::<54>::from_bytes(text), Err(UAttributesError::TraceParentTooLong));
/// # Ok::<(), UAttributesError>(())
/// ```
#[must_use]
#[derive(Clone)]
pub struct TraceParent<const N: usize> {
    text: BoundedText<N>,
}

impl<const N: usize> TraceParent<N> {
    /// All-zero empty traceparent buffer (`0` active bytes), suitable for `.bss` static placement.
    pub const EMPTY: Self = Self {
        text: BoundedText::ZERO,
    };

    /// Copy `text`.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TraceParentTooLong`] above `N` bytes. Nothing is shortened.
    #[must_use = "handle text that does not fit"]
    pub fn from_bytes(text: &[u8]) -> Result<TraceParent<N>, UAttributesError> {
        match BoundedText::from_bytes(text) {
            Some(copy) => Ok(TraceParent { text: copy }),
            None => Err(UAttributesError::TraceParentTooLong),
        }
    }

    /// Zero all stored traceparent bytes in place and reset length to zero.
    pub fn clear(&mut self) {
        self.text.clear();
    }

    /// Overwrite this traceparent buffer in place from `text` and zero unused
    /// tail bytes. Leaves `self` unchanged on refusal.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TraceParentTooLong`] above `N` bytes.
    #[must_use = "handle text that does not fit"]
    pub fn copy_from_bytes(&mut self, text: &[u8]) -> Result<(), UAttributesError> {
        if text.len() > N || text.len() > MAX_TEXT_LEN {
            return Err(UAttributesError::TraceParentTooLong);
        }
        self.text.copy_from_bytes(text);
        Ok(())
    }

    /// Overwrite an optional traceparent slot in place, zeroing cleared storage and unused tails.
    /// Callers must preflight `bytes` length against `N` and `MAX_TEXT_LEN`.
    pub(super) fn put_into(dst: &mut Option<Self>, bytes: Option<&[u8]>) {
        match bytes {
            None => {
                if let Some(stored) = dst {
                    stored.text.clear();
                }
                *dst = None;
            }
            Some(text) => {
                if dst.is_none() {
                    *dst = Some(Self {
                        text: BoundedText::ZERO,
                    });
                }
                if let Some(stored) = dst {
                    stored.text.copy_from_bytes(text);
                }
            }
        }
    }

    /// The stored bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// The number of stored bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.text.len()
    }

    /// Whether no byte is stored.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.text.len() == 0
    }

    /// The most bytes this type can store, `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Validate the stored bytes as a standalone traceparent.
    ///
    /// # Errors
    ///
    /// Returns the first [`TraceParentError`] from [`TraceRules::validate`].
    /// An empty value fails here even though a header treats it as absent.
    pub fn validate(&self, rules: TraceRules) -> Result<(), TraceParentError> {
        rules.validate(self.as_bytes())
    }

    /// Whether [`Self::validate`] succeeds.
    #[must_use]
    pub fn is_valid(&self, rules: TraceRules) -> bool {
        rules.accepts(self.as_bytes())
    }
}

/// Equal stored bytes.
impl<const N: usize> PartialEq for TraceParent<N> {
    fn eq(&self, other: &Self) -> bool {
        bytes_eq(self.as_bytes(), other.as_bytes())
    }
}

impl<const N: usize> Eq for TraceParent<N> {}

/// What a later version may put after the flags (`TraceExtensionPolicy`): the two policies the
/// specification names.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, Default, PartialEq, Eq, Hash))]
pub enum TraceRules {
    /// Any extension is accepted (`knownPrefixPolicy`): the send check.
    #[cfg_attr(not(charon), default)]
    KnownPrefix,
    /// A bare trailing `-` is refused (`nonEmptyExtensionPolicy`).
    NonEmptyExtension,
}

/// Why a standalone traceparent failed validation, in check order.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum TraceParentError {
    /// The fixed prefix needs at least 55 bytes.
    BadLength,
    /// A byte is outside visible ASCII (`0x21..=0x7e`).
    MalformedSyntax,
    /// A mandatory field separator is missing or misplaced.
    BadSeparator,
    /// A fixed field contains something other than lowercase hexadecimal digits.
    NonHex,
    /// Version `ff` is reserved.
    ForbiddenVersion,
    /// All 32 trace ID digits are zero.
    ZeroTraceId,
    /// All 16 parent ID digits are zero.
    ZeroParentId,
    /// A suffix lacks its leading hyphen or follows version `00`.
    InvalidExtension,
    /// A bare trailing hyphen violates [`TraceRules::NonEmptyExtension`].
    EmptyExtension,
}

impl TraceParentError {
    /// Canonical [`RefusalCode`] corresponding to this traceparent refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        RefusalCode::INVALID_ARGUMENT
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_TRACE_PARENT`].
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            TraceParentError::BadLength => 1,
            TraceParentError::MalformedSyntax => 2,
            TraceParentError::BadSeparator => 3,
            TraceParentError::NonHex => 4,
            TraceParentError::ForbiddenVersion => 5,
            TraceParentError::ZeroTraceId => 6,
            TraceParentError::ZeroParentId => 7,
            TraceParentError::InvalidExtension => 8,
            TraceParentError::EmptyExtension => 9,
        };
        FaultCode::for_domain_refusal(DOMAIN_TRACE_PARENT, detail, self.refusal_code())
    }
}

enum ByteClass {
    /// `0-9a-f`.
    LowerHex,
    /// Visible ASCII, `0x21..=0x7e`.
    Visible,
    /// The digit `0`.
    Zero,
}

fn is_in_class(byte: u8, category: &ByteClass) -> bool {
    match category {
        ByteClass::LowerHex => (b'0' <= byte && byte <= b'9') || (b'a' <= byte && byte <= b'f'),
        ByteClass::Visible => 0x21 <= byte && byte <= 0x7e,
        ByteClass::Zero => byte == b'0',
    }
}

/// Every position in `start..stop` holds a byte of `category`.
fn is_run(text: &[u8], start: usize, stop: usize, category: &ByteClass) -> bool {
    let mut index = start;
    while index < stop {
        match text.get(index) {
            Some(byte) => {
                if !is_in_class(*byte, category) {
                    return false;
                }
            }
            None => return false,
        }
        match index.checked_add(1) {
            Some(next) => index = next,
            None => return false,
        }
    }
    true
}

fn has_byte(text: &[u8], index: usize, expected: u8) -> bool {
    match text.get(index) {
        Some(byte) => *byte == expected,
        None => false,
    }
}

/// Visible ASCII only (`headerChars`).
fn has_header_characters(text: &[u8]) -> bool {
    is_run(text, 0, text.len(), &ByteClass::Visible)
}

fn has_separators(text: &[u8]) -> bool {
    has_byte(text, 2, b'-') && has_byte(text, 35, b'-') && has_byte(text, 52, b'-')
}

fn has_hex_fields(text: &[u8]) -> bool {
    is_run(text, 0, 2, &ByteClass::LowerHex)
        && is_run(text, 3, 35, &ByteClass::LowerHex)
        && is_run(text, 36, 52, &ByteClass::LowerHex)
        && is_run(text, 53, 55, &ByteClass::LowerHex)
}

/// Both version digits are `digit`.
fn has_version(text: &[u8], digit: u8) -> bool {
    has_byte(text, 0, digit) && has_byte(text, 1, digit)
}

impl TraceRules {
    /// The verdict on an extension of a text of `length` bytes.
    fn accepts_extension(self, length: usize) -> bool {
        match self {
            TraceRules::KnownPrefix => true,
            TraceRules::NonEmptyExtension => length != 56,
        }
    }

    fn validate_tail(self, text: &[u8]) -> Result<(), TraceParentError> {
        let length = text.len();
        if length == 55 {
            return Ok(());
        }
        if !has_byte(text, 55, b'-') || has_version(text, b'0') {
            return Err(TraceParentError::InvalidExtension);
        }
        if !self.accepts_extension(length) {
            return Err(TraceParentError::EmptyExtension);
        }
        Ok(())
    }

    /// Check `vv-<32 hex>-<16 hex>-<2 hex>[-extension]` (`traceValueWithPolicy`).
    ///
    /// # Errors
    ///
    /// Returns the first [`TraceParentError`], checking the prefix length, visible
    /// characters, separators, digits, version, IDs and extension in that order.
    pub fn validate(self, text: &[u8]) -> Result<(), TraceParentError> {
        if text.len() < 55 {
            return Err(TraceParentError::BadLength);
        }
        if !has_header_characters(text) {
            return Err(TraceParentError::MalformedSyntax);
        }
        if !has_separators(text) {
            return Err(TraceParentError::BadSeparator);
        }
        if !has_hex_fields(text) {
            return Err(TraceParentError::NonHex);
        }
        if has_version(text, b'f') {
            return Err(TraceParentError::ForbiddenVersion);
        }
        if is_run(text, 3, 35, &ByteClass::Zero) {
            return Err(TraceParentError::ZeroTraceId);
        }
        if is_run(text, 36, 52, &ByteClass::Zero) {
            return Err(TraceParentError::ZeroParentId);
        }
        self.validate_tail(text)
    }

    /// Whether [`Self::validate`] succeeds.
    #[must_use]
    pub fn accepts(self, text: &[u8]) -> bool {
        match self.validate(text) {
            Ok(()) => true,
            Err(_) => false,
        }
    }

    /// An empty value denotes an absent trace (`traceValueOptional`).
    #[must_use]
    pub fn accepts_optional(self, text: &[u8]) -> bool {
        text.is_empty() || self.accepts(text)
    }
}

#[cfg(test)]
mod tests {
    use super::{TraceParent, TraceParentError, TraceRules, UAttributesError};

    #[test]
    fn prefix_errors_precede_extension_policy() -> Result<(), UAttributesError> {
        use TraceParentError::{EmptyExtension, ForbiddenVersion, ZeroParentId, ZeroTraceId};
        use TraceRules::{KnownPrefix, NonEmptyExtension};

        // All four inputs end in a bare marker. Only a valid
        // prefix reaches the policy decision in the public validator.
        for (bytes, prefix_error) in [
            (
                b"ff-00000000000000000000000000000001-2000000000000000-cf-",
                Some(ForbiddenVersion),
            ),
            (
                b"b7-00000000000000000000000000000000-6000000000000000-7f-",
                Some(ZeroTraceId),
            ),
            (
                b"ae-00000000000000000000000000000001-0000000000000000-cf-",
                Some(ZeroParentId),
            ),
            (
                b"b7-00000000000000000000000000000002-6000000000000000-7f-",
                None,
            ),
        ] {
            let trace = TraceParent::<56>::from_bytes(bytes)?;
            assert_eq!(NonEmptyExtension.validate_tail(bytes), Err(EmptyExtension));
            assert_eq!(trace.validate(KnownPrefix).err(), prefix_error);
            assert_eq!(
                trace.validate(NonEmptyExtension),
                Err(prefix_error.unwrap_or(EmptyExtension))
            );
            for rules in [KnownPrefix, NonEmptyExtension] {
                assert_eq!(trace.validate(rules).is_ok(), trace.is_valid(rules));
            }
        }
        Ok(())
    }
}
