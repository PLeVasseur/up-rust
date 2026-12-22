// SPDX-License-Identifier: Apache-2.0
//! Behaviour of the hexadecimal helpers over every byte.

use up_core::hex::{
    decode_byte, decode_into, decode_nibble, decode_u16, decode_u32, encode_byte_lower,
    encode_byte_upper, encode_lower_into, encode_nibble_lower, encode_nibble_upper,
    encode_u16_short_upper,
};
use up_core::HexError;

#[test]
fn nibbles_and_bytes() {
    for byte in 0..=u8::MAX {
        let valid = byte.is_ascii_hexdigit();
        assert_eq!(decode_nibble(byte).is_ok(), valid);
        if !valid {
            assert_eq!(decode_nibble(byte), Err(HexError::InvalidDigit));
        }
        let lower = encode_byte_lower(byte);
        let upper = encode_byte_upper(byte);
        assert_eq!(decode_byte(lower), Ok(byte));
        assert_eq!(decode_byte(upper), Ok(byte));
        assert!(lower
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
        assert!(upper
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()));
        if byte <= 0x0f {
            let digit = encode_nibble_lower(byte);
            assert_eq!(digit.and_then(decode_nibble), Ok(byte));
            assert_eq!(encode_nibble_upper(byte).and_then(decode_nibble), Ok(byte));
        } else {
            assert_eq!(encode_nibble_lower(byte), Err(HexError::NibbleOutOfRange));
            assert_eq!(encode_nibble_upper(byte), Err(HexError::NibbleOutOfRange));
        }
    }
    assert_eq!(decode_byte(*b"0g"), Err(HexError::InvalidDigit));
}

#[test]
fn slices_round_trip_and_fail_closed() {
    let bytes = [0x00, 0x7f, 0x80, 0xab, 0xff];
    let mut text = [b'?'; 12];
    assert_eq!(encode_lower_into(&bytes, &mut text), Ok(10));
    assert_eq!(&text, b"007f80abff??");
    let mut back = [0x55; 6];
    assert_eq!(decode_into(b"007F80abFF", &mut back), Ok(5));
    assert_eq!(back, [0x00, 0x7f, 0x80, 0xab, 0xff, 0x55]);

    let mut small = [b'?'; 9];
    assert_eq!(
        encode_lower_into(&bytes, &mut small),
        Err(HexError::OutputTooSmall)
    );
    assert_eq!(small, [b'?'; 9]);
    let mut untouched = [0x55; 4];
    assert_eq!(
        decode_into(b"0011zz", &mut untouched),
        Err(HexError::InvalidDigit)
    );
    assert_eq!(
        decode_into(b"00112", &mut untouched),
        Err(HexError::InvalidLength)
    );
    assert_eq!(
        decode_into(b"0011223344", &mut untouched),
        Err(HexError::OutputTooSmall)
    );
    assert_eq!(untouched, [0x55; 4]);
    assert_eq!(decode_into(b"", &mut untouched), Ok(0));
}

#[test]
fn fields_and_short_segments() {
    assert_eq!(decode_u16(b"0"), Ok(0));
    assert_eq!(decode_u16(b"fFfF"), Ok(u16::MAX));
    assert_eq!(decode_u16(b""), Err(HexError::InvalidLength));
    assert_eq!(decode_u16(b"10000"), Err(HexError::InvalidLength));
    assert_eq!(decode_u16(b"12x"), Err(HexError::InvalidDigit));
    assert_eq!(decode_u32(b"DEADbeef"), Ok(0xdead_beef));
    assert_eq!(decode_u32(b"123456789"), Err(HexError::InvalidLength));
    for value in [0u16, 0xf, 0x10, 0xff, 0x100, 0xfff, 0x1000, u16::MAX] {
        let (buffer, len) = encode_u16_short_upper(value);
        let digits = buffer.get(..len).unwrap_or_default();
        assert_eq!(decode_u16(digits), Ok(value));
        assert!(buffer.iter().skip(len).all(|&c| c == 0));
        assert!(digits
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()));
    }
}
