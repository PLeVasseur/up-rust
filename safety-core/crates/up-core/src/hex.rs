// SPDX-License-Identifier: Apache-2.0
//! Checked hexadecimal digits, bytes and fields over ASCII bytes
//! (`Spec/Basics/Hex.lean`).
//!
//! # Verification
//! - **Formal spec (`v0.11.5`):** `UPProtocol.Spec.Basics.Hex` (`digit`, `value`, `read?`, `short`)
//! - **Proof bridge:** `UpCoreStatusHex.Hex`, `UpCoreStatusHex.HexSlice`
//! - **Bare-metal ELF probes:** `elf:audit_hex`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, panic-free,
//!   leaves destination untouched on refusal.
//!
//! Encoding writes lowercase digits unless a function says otherwise.
//! Decoding accepts either case. Every refusal is a [`HexError`], and the
//! slice functions leave their output buffer unchanged when they refuse.
//!
//! ```
//! use up_core::hex;
//!
//! let mut text = [0u8; 4];
//! assert_eq!(hex::encode_lower_into(&[0xab, 0x01], &mut text), Ok(4));
//! assert_eq!(&text, b"ab01");
//!
//! let mut bytes = [0u8; 2];
//! assert_eq!(hex::decode_into(b"AB01", &mut bytes), Ok(2));
//! assert_eq!(bytes, [0xab, 0x01]);
//! ```

use crate::diag::{FaultCode, DOMAIN_HEX};
use crate::status::{RefusalCode, UStatusCode};

/// Why a hexadecimal conversion was refused.
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::decode_nibble(b'g'), Err(HexError::InvalidDigit));
/// assert_ne!(HexError::InvalidDigit, HexError::InvalidLength);
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug))]
pub enum HexError {
    /// A byte is not an ASCII hexadecimal digit.
    InvalidDigit,
    /// The text is empty, too long or has an odd number of digits.
    InvalidLength,
    /// A nibble value is greater than `15`.
    NibbleOutOfRange,
    /// The output buffer cannot hold the result.
    OutputTooSmall,
}

impl HexError {
    /// Canonical [`RefusalCode`] corresponding to this hexadecimal refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        match self {
            HexError::InvalidDigit | HexError::InvalidLength | HexError::NibbleOutOfRange => {
                RefusalCode::INVALID_ARGUMENT
            }
            HexError::OutputTooSmall => RefusalCode::OUT_OF_RANGE,
        }
    }

    /// Canonical non-success status code for this refusal.
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_HEX`].
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self {
            HexError::InvalidDigit => 1,
            HexError::InvalidLength => 2,
            HexError::NibbleOutOfRange => 3,
            HexError::OutputTooSmall => 4,
        };
        FaultCode::for_domain_refusal(DOMAIN_HEX, detail, self.refusal_code())
    }
}

impl PartialEq for HexError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (HexError::InvalidDigit, HexError::InvalidDigit)
                | (HexError::InvalidLength, HexError::InvalidLength)
                | (HexError::NibbleOutOfRange, HexError::NibbleOutOfRange)
                | (HexError::OutputTooSmall, HexError::OutputTooSmall)
        )
    }
}

impl Eq for HexError {}

#[cfg(not(charon))]
mod cold {
    use super::HexError;

    impl HexError {
        /// Static ASCII diagnostic description without `core::fmt`.
        #[must_use]
        pub const fn as_static_str(self) -> &'static str {
            match self {
                HexError::InvalidDigit => "invalid hexadecimal digit",
                HexError::InvalidLength => "invalid hexadecimal length",
                HexError::NibbleOutOfRange => "nibble out of range",
                HexError::OutputTooSmall => "output buffer too small",
            }
        }
    }

    impl core::fmt::Display for HexError {
        #[inline]
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str(self.as_static_str())
        }
    }

    impl core::error::Error for HexError {}
}

/// The ASCII digit of `nibble`, which must be at most `15` (`Hex.digit`).
const fn digit(lower: bool, nibble: u8) -> u8 {
    if nibble < 10 {
        nibble | b'0'
    } else if lower {
        nibble.wrapping_add(b'a' - 10)
    } else {
        nibble.wrapping_add(b'A' - 10)
    }
}

/// The lowercase digit of a nibble (`Hex.digit true`).
///
/// # Errors
///
/// [`HexError::NibbleOutOfRange`] when `nibble > 15`.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::encode_nibble_lower(0x0b), Ok(b'b'));
/// assert_eq!(hex::encode_nibble_lower(0x10), Err(HexError::NibbleOutOfRange));
/// ```
#[must_use = "handle the refused nibble"]
pub const fn encode_nibble_lower(nibble: u8) -> Result<u8, HexError> {
    if nibble > 0x0f {
        Err(HexError::NibbleOutOfRange)
    } else {
        Ok(digit(true, nibble))
    }
}

/// The uppercase digit of a nibble (`Hex.digit false`).
///
/// # Errors
///
/// [`HexError::NibbleOutOfRange`] when `nibble > 15`.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::encode_nibble_upper(0x0b), Ok(b'B'));
/// assert_eq!(hex::encode_nibble_upper(0xff), Err(HexError::NibbleOutOfRange));
/// ```
#[must_use = "handle the refused nibble"]
pub const fn encode_nibble_upper(nibble: u8) -> Result<u8, HexError> {
    if nibble > 0x0f {
        Err(HexError::NibbleOutOfRange)
    } else {
        Ok(digit(false, nibble))
    }
}

/// Two lowercase digits, most significant first (`Hex.digits true 2`).
///
/// # Examples
///
/// ```
/// assert_eq!(up_core::hex::encode_byte_lower(0xa7), *b"a7");
/// ```
#[must_use]
pub const fn encode_byte_lower(byte: u8) -> [u8; 2] {
    [digit(true, byte >> 4), digit(true, byte & 0x0f)]
}

/// Two uppercase digits, most significant first (`Hex.digits false 2`).
///
/// # Examples
///
/// ```
/// assert_eq!(up_core::hex::encode_byte_upper(0xa7), *b"A7");
/// ```
#[must_use]
pub const fn encode_byte_upper(byte: u8) -> [u8; 2] {
    [digit(false, byte >> 4), digit(false, byte & 0x0f)]
}

/// The value of one digit of either case (`Hex.value`).
///
/// # Errors
///
/// [`HexError::InvalidDigit`] for any byte that is not a hexadecimal digit.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::decode_nibble(b'7'), Ok(7));
/// assert_eq!(hex::decode_nibble(b'c'), Ok(12));
/// assert_eq!(hex::decode_nibble(b'C'), Ok(12));
/// assert_eq!(hex::decode_nibble(b' '), Err(HexError::InvalidDigit));
/// ```
#[must_use = "handle the invalid digit"]
pub const fn decode_nibble(byte: u8) -> Result<u8, HexError> {
    match byte {
        // Cannot wrap: each arm subtracts at most the arm's lower bound.
        b'0'..=b'9' => Ok(byte.wrapping_sub(b'0')),
        b'a'..=b'f' => Ok(byte.wrapping_sub(b'a' - 10)),
        b'A'..=b'F' => Ok(byte.wrapping_sub(b'A' - 10)),
        _ => Err(HexError::InvalidDigit),
    }
}

/// The byte of two digits, most significant first (`Hex.read? 2`).
///
/// # Errors
///
/// [`HexError::InvalidDigit`] when either byte is not a hexadecimal digit.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::decode_byte(*b"7F"), Ok(0x7f));
/// assert_eq!(hex::decode_byte(*b"7g"), Err(HexError::InvalidDigit));
/// ```
#[must_use = "handle the invalid digits"]
pub const fn decode_byte(pair: [u8; 2]) -> Result<u8, HexError> {
    let [high, low] = pair;
    match (decode_nibble(high), decode_nibble(low)) {
        (Ok(high), Ok(low)) => Ok((high << 4) | low),
        _ => Err(HexError::InvalidDigit),
    }
}

/// Write two lowercase digits per byte to the front of `out` and return the
/// number written. `out` is unchanged on error.
///
/// # Errors
///
/// [`HexError::OutputTooSmall`] when `out` is shorter than twice `bytes`.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// let mut out = [b'?'; 5];
/// assert_eq!(hex::encode_lower_into(&[0x00, 0xff], &mut out), Ok(4));
/// assert_eq!(&out, b"00ff?");
///
/// let mut short = [b'?'; 3];
/// assert_eq!(
///     hex::encode_lower_into(&[0x00, 0xff], &mut short),
///     Err(HexError::OutputTooSmall)
/// );
/// assert_eq!(&short, b"???");
/// ```
#[must_use = "handle the short output"]
pub fn encode_lower_into(bytes: &[u8], out: &mut [u8]) -> Result<usize, HexError> {
    if bytes.len() > out.len() / 2 {
        return Err(HexError::OutputTooSmall);
    }
    let mut index: usize = 0;
    while let Some(&byte) = bytes.get(index) {
        let [high, low] = encode_byte_lower(byte);
        // Cannot wrap: `index < bytes.len() <= out.len() / 2`.
        let offset = index.wrapping_add(index);
        if let Some(slot) = out.get_mut(offset) {
            *slot = high;
        }
        if let Some(slot) = out.get_mut(offset.wrapping_add(1)) {
            *slot = low;
        }
        index = index.wrapping_add(1);
    }
    // Cannot wrap: `bytes.len() <= out.len() / 2`.
    Ok(bytes.len().wrapping_add(bytes.len()))
}

/// Decode digit pairs of either case to the front of `out` and return the
/// number of bytes written. Every digit is checked before the first write,
/// so `out` is unchanged on error.
///
/// # Errors
///
/// [`HexError::InvalidLength`] for an odd number of digits,
/// [`HexError::OutputTooSmall`] when `out` cannot hold the bytes, and
/// [`HexError::InvalidDigit`] when any byte is not a hexadecimal digit.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// let mut out = [0x55; 3];
/// assert_eq!(hex::decode_into(b"00Ff", &mut out), Ok(2));
/// assert_eq!(out, [0x00, 0xff, 0x55]);
///
/// let mut untouched = [0x55; 2];
/// assert_eq!(hex::decode_into(b"0", &mut untouched), Err(HexError::InvalidLength));
/// assert_eq!(hex::decode_into(b"001122", &mut untouched), Err(HexError::OutputTooSmall));
/// assert_eq!(hex::decode_into(b"0z", &mut untouched), Err(HexError::InvalidDigit));
/// assert_eq!(untouched, [0x55; 2]);
/// ```
#[must_use = "handle the invalid text"]
pub fn decode_into(text: &[u8], out: &mut [u8]) -> Result<usize, HexError> {
    if text.len() & 1 != 0 {
        return Err(HexError::InvalidLength);
    }
    let count = text.len() / 2;
    if count > out.len() {
        return Err(HexError::OutputTooSmall);
    }
    if let Err(error) = check_digits(text) {
        return Err(error);
    }
    decode_pairs(text, out, count);
    Ok(count)
}

/// Check that every byte is a hexadecimal digit.
fn check_digits(text: &[u8]) -> Result<(), HexError> {
    let mut index: usize = 0;
    while let Some(&c) = text.get(index) {
        if let Err(error) = decode_nibble(c) {
            return Err(error);
        }
        // Cannot wrap: `index < text.len()`.
        index = index.wrapping_add(1);
    }
    Ok(())
}

/// Write the first `count` checked digit pairs of `text` to `out`. Requires
/// `2 * count <= text.len()` and `count <= out.len()`.
fn decode_pairs(text: &[u8], out: &mut [u8], count: usize) {
    let mut pair: usize = 0;
    while pair < count {
        let byte = pair_at(text, pair);
        if let Some(slot) = out.get_mut(pair) {
            *slot = byte;
        }
        // Cannot wrap: `pair < count`.
        pair = pair.wrapping_add(1);
    }
}

/// The byte of digit pair `pair` of checked `text`. Callers guarantee the
/// pair exists and is valid, so the zero fallbacks are unreachable.
fn pair_at(text: &[u8], pair: usize) -> u8 {
    // Cannot wrap: callers keep `2 * pair < text.len()`.
    let offset = pair.wrapping_add(pair);
    let Some(&high) = text.get(offset) else {
        return 0;
    };
    let Some(&low) = text.get(offset.wrapping_add(1)) else {
        return 0;
    };
    let (Ok(high), Ok(low)) = (decode_nibble(high), decode_nibble(low)) else {
        return 0;
    };
    (high << 4) | low
}

/// Read `1..=max_digits` digits of either case (`Hex.read?`). Requires
/// `max_digits <= 16`, so the value always fits in 64 bits.
fn decode_bounded(text: &[u8], max_digits: usize) -> Result<u64, HexError> {
    if text.is_empty() || text.len() > max_digits {
        return Err(HexError::InvalidLength);
    }
    let mut number: u64 = 0;
    let mut index: usize = 0;
    while let Some(&c) = text.get(index) {
        let value = match decode_nibble(c) {
            Ok(value) => value,
            Err(error) => return Err(error),
        };
        // At most 15 digits precede this one, so no set bit is shifted out.
        number = (number << 4) | u64::from(value);
        // Cannot wrap: `index < text.len()`.
        index = index.wrapping_add(1);
    }
    Ok(number)
}

/// Read one to four digits of either case (`Hex.read? 4`).
///
/// # Errors
///
/// [`HexError::InvalidLength`] for empty or longer text and
/// [`HexError::InvalidDigit`] for any non-digit byte.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::decode_u16(b"0"), Ok(0));
/// assert_eq!(hex::decode_u16(b"fFfF"), Ok(0xffff));
/// assert_eq!(hex::decode_u16(b""), Err(HexError::InvalidLength));
/// assert_eq!(hex::decode_u16(b"10000"), Err(HexError::InvalidLength));
/// assert_eq!(hex::decode_u16(b"-1"), Err(HexError::InvalidDigit));
/// ```
#[must_use = "handle the invalid field"]
pub fn decode_u16(text: &[u8]) -> Result<u16, HexError> {
    match decode_bounded(text, 4) {
        Ok(value) => Ok(value as u16),
        Err(error) => Err(error),
    }
}

/// Read one to eight digits of either case (`Hex.read? 8`).
///
/// # Errors
///
/// [`HexError::InvalidLength`] for empty or longer text and
/// [`HexError::InvalidDigit`] for any non-digit byte.
///
/// # Examples
///
/// ```
/// use up_core::hex::{self, HexError};
///
/// assert_eq!(hex::decode_u32(b"DEADbeef"), Ok(0xdead_beef));
/// assert_eq!(hex::decode_u32(b"123456789"), Err(HexError::InvalidLength));
/// assert_eq!(hex::decode_u32(b"0x10"), Err(HexError::InvalidDigit));
/// ```
#[must_use = "handle the invalid field"]
pub fn decode_u32(text: &[u8]) -> Result<u32, HexError> {
    match decode_bounded(text, 8) {
        Ok(value) => Ok(value as u32),
        Err(error) => Err(error),
    }
}

/// The minimal uppercase digits of a 16-bit value, with one digit for zero
/// (`Hex.short`): the first `len` bytes of the buffer, followed by zeros.
///
/// # Examples
///
/// ```
/// use up_core::hex::encode_u16_short_upper;
///
/// assert_eq!(encode_u16_short_upper(0), (*b"0\0\0\0", 1));
/// assert_eq!(encode_u16_short_upper(0x1ab), (*b"1AB\0", 3));
/// assert_eq!(encode_u16_short_upper(0xbeef), (*b"BEEF", 4));
/// ```
#[must_use]
pub const fn encode_u16_short_upper(value: u16) -> ([u8; 4], usize) {
    let d3 = digit(false, (value >> 12) as u8);
    let d2 = digit(false, ((value >> 8) & 0x0f) as u8);
    let d1 = digit(false, ((value >> 4) & 0x0f) as u8);
    let d0 = digit(false, (value & 0x0f) as u8);
    if value < 0x10 {
        ([d0, 0, 0, 0], 1)
    } else if value < 0x100 {
        ([d1, d0, 0, 0], 2)
    } else if value < 0x1000 {
        ([d2, d1, d0, 0], 3)
    } else {
        ([d3, d2, d1, d0], 4)
    }
}
