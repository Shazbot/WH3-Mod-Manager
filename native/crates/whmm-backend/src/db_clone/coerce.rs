//! `coerceCellValue` of `src/DBClone.ts`, with the JavaScript conversions it relies on:
//! `Number(text)` (StringToNumber), `BigInt(text)` (StringToBigInt, then `BigInt.asIntN(64, ..)`), ToInt32 and
//! `String(number)`.
//!
//! `whmm_features::effects::js_number` is not used: it accepts `-+1` and `0x+1` and rejects hex, octal and binary
//! text beyond u64. The functions here follow the ECMAScript grammar:
//!
//! - StringToNumber: JS whitespace trim, empty is 0, `Infinity` with an optional sign, decimal literals with an
//!   optional single sign (`5.`, `.5`, `1e3`), and unsigned `0x`/`0o`/`0b` integers of any length, rounded to the
//!   nearest double (ties to even). Anything else, including `1_000`, `infinity` and `-0x10`, is NaN.
//! - StringToBigInt: the same trim, empty is 0, an optional single sign for decimal digits, unsigned `0x`/`0o`/`0b`,
//!   no fraction, exponent or `Infinity`. The value wraps to a signed 64-bit integer (`BigInt.asIntN(64, ..)`).
use whmm_core::db::FieldType;
use whmm_core::js::{is_js_whitespace, number_to_string};

use crate::error::CommandError;

/// `String.prototype.trim`: the JS whitespace and line terminators at both ends. (U+0085 is not one of them.)
pub(crate) fn trim_js(text: &[u16]) -> &[u16] {
    let start = text.iter().position(|unit| !is_js_whitespace(*unit)).unwrap_or(text.len());
    let end = text.iter().rposition(|unit| !is_js_whitespace(*unit)).map_or(start, |end| end + 1);
    &text[start..end]
}

/// The ASCII bytes of `text`, or None when it holds a unit above 0x7f (no numeric literal does).
fn ascii(text: &[u16]) -> Option<Vec<u8>> {
    text.iter().map(|unit| u8::try_from(*unit).ok().filter(u8::is_ascii)).collect()
}

fn digit_value(byte: u8, radix: u32) -> Option<u32> {
    (byte as char).to_digit(radix)
}

/// The radix of a `0x`/`0o`/`0b` prefix and the digits after it.
fn non_decimal(bytes: &[u8]) -> Option<(u32, &[u8])> {
    if bytes.len() < 2 || bytes[0] != b'0' {
        return None;
    }
    let radix = match bytes[1] {
        b'x' | b'X' => 16,
        b'o' | b'O' => 8,
        b'b' | b'B' => 2,
        _ => return None,
    };
    Some((radix, &bytes[2..]))
}

/// The nearest double (ties to even) of an unsigned integer in a power-of-two radix; None for an invalid digit or no
/// digits.
fn radix_to_f64(digits: &[u8], radix: u32) -> Option<f64> {
    let bits_per_digit = radix.trailing_zeros() as usize;
    let mut bits = Vec::<bool>::with_capacity(digits.len() * bits_per_digit);
    for byte in digits {
        let value = digit_value(*byte, radix)?;
        for shift in (0..bits_per_digit).rev() {
            bits.push(value >> shift & 1 == 1);
        }
    }
    if digits.is_empty() {
        return None;
    }
    let first = bits.iter().position(|bit| *bit).unwrap_or(bits.len());
    let bits = &bits[first..];
    if bits.len() <= 53 {
        return Some(bits.iter().fold(0_u64, |acc, bit| acc << 1 | u64::from(*bit)) as f64);
    }
    let mut mantissa = bits[..53].iter().fold(0_u64, |acc, bit| acc << 1 | u64::from(*bit));
    let guard = bits[53];
    let sticky = bits[54..].iter().any(|bit| *bit);
    if guard && (sticky || mantissa & 1 == 1) {
        mantissa += 1;
    }
    let exponent = bits.len() - 53;
    // `mantissa` is at most 2^53 and a double, so the product rounds exactly or overflows to infinity.
    Some(if exponent > 1023 { f64::INFINITY } else { mantissa as f64 * 2_f64.powi(exponent as i32) })
}

/// A StrDecimalLiteral without its sign: `digits [. digits] [e [+-] digits]`, at least one digit before or after the
/// point. Rebuilt in a form Rust's parser takes.
fn decimal_to_f64(text: &[u8]) -> Option<f64> {
    let mut at = 0;
    let digits = |at: &mut usize| {
        let start = *at;
        while text.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        &text[start..*at]
    };
    let int = digits(&mut at);
    let mut frac: &[u8] = &[];
    if text.get(at) == Some(&b'.') {
        at += 1;
        frac = digits(&mut at);
    }
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    let mut exponent: &[u8] = b"0";
    let mut exponent_sign: &[u8] = b"";
    if matches!(text.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(text.get(at), Some(b'+' | b'-')) {
            exponent_sign = &text[at..=at];
            at += 1;
        }
        exponent = digits(&mut at);
        if exponent.is_empty() {
            return None;
        }
    }
    if at != text.len() {
        return None;
    }
    let part = |bytes: &[u8], default: &str| if bytes.is_empty() { default.to_string() } else { String::from_utf8_lossy(bytes).into_owned() };
    format!("{}.{}e{}{}", part(int, "0"), part(frac, "0"), String::from_utf8_lossy(exponent_sign), part(exponent, "0")).parse().ok()
}

/// `Number(text)`.
pub(crate) fn string_to_number(text: &[u16]) -> f64 {
    let trimmed = trim_js(text);
    if trimmed.is_empty() {
        return 0.0;
    }
    let Some(bytes) = ascii(trimmed) else { return f64::NAN };
    if let Some((radix, digits)) = non_decimal(&bytes) {
        return radix_to_f64(digits, radix).unwrap_or(f64::NAN);
    }
    let (negative, rest) = match bytes[0] {
        b'+' => (false, &bytes[1..]),
        b'-' => (true, &bytes[1..]),
        _ => (false, &bytes[..]),
    };
    let magnitude = if rest == b"Infinity" { f64::INFINITY } else { decimal_to_f64(rest).unwrap_or(f64::NAN) };
    if negative { -magnitude } else { magnitude }
}

/// `BigInt.asIntN(64, BigInt(text))`; None when `BigInt(text)` throws.
pub(crate) fn string_to_i64_wrapping(text: &[u16]) -> Option<i64> {
    let trimmed = trim_js(text);
    if trimmed.is_empty() {
        return Some(0);
    }
    let bytes = ascii(trimmed)?;
    let (negative, radix, digits) = match non_decimal(&bytes) {
        Some((radix, digits)) => (false, radix, digits),
        None => match bytes[0] {
            b'+' => (false, 10, &bytes[1..]),
            b'-' => (true, 10, &bytes[1..]),
            _ => (false, 10, &bytes[..]),
        },
    };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0_u64;
    for byte in digits {
        value = value.wrapping_mul(u64::from(radix)).wrapping_add(u64::from(digit_value(*byte, radix)?));
    }
    Some((if negative { value.wrapping_neg() } else { value }) as i64)
}

/// ToInt32: NaN and the infinities are 0, other values wrap modulo 2^32 after truncation.
pub(crate) fn to_int32(number: f64) -> i32 {
    if !number.is_finite() {
        return 0;
    }
    ((number.trunc() % 4_294_967_296.0) as i64) as i32
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `coerceCellValue(fieldType, value)`: the text the cell is encoded from.
pub(crate) fn coerce_cell_value(field: &FieldType, value: &[u16]) -> Result<Vec<u16>, CommandError> {
    Ok(match field {
        FieldType::Boolean => {
            let number = if value == units("true") {
                1.0
            } else if value == units("false") {
                0.0
            } else {
                string_to_number(value)
            };
            units(&(to_int32(number) & 0xff).to_string())
        }
        FieldType::I16 => units(&i32::from(to_int32(string_to_number(value)) as i16).to_string()),
        FieldType::I32 | FieldType::ColourRGB => units(&to_int32(string_to_number(value)).to_string()),
        FieldType::I64 => match string_to_i64_wrapping(value) {
            Some(number) => units(&number.to_string()),
            None => {
                return Err(CommandError::invalid_args(format!("Cannot convert {} to a BigInt", String::from_utf16_lossy(value))));
            }
        },
        FieldType::F32 | FieldType::F64 => {
            let number = string_to_number(value);
            if number == 0.0 && number.is_sign_negative() { units("-0") } else { units(&number_to_string(number)) }
        }
        _ => value.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TYPES: [&str; 7] = ["Boolean", "I16", "I32", "ColourRGB", "I64", "F32", "F64"];

    /// `coerceCellValue` of Node for each input, in the order of `TYPES`; `ERR:` is the thrown message. Generated by
    /// running the TypeScript function itself (BigInt.asIntN(64, BigInt(text)), Number(text), `| 0`, `& 0xff`,
    /// `(n << 16) >> 16`, `String(n)`).
    #[rustfmt::skip]
    const NODE_CASES: &[(&str, [&str; 7])] = &[
    ("", ["0", "0", "0", "0", "0", "0", "0"]),
    (" 12 ", ["12", "12", "12", "12", "12", "12", "12"]),
    ("+5", ["5", "5", "5", "5", "5", "5", "5"]),
    ("-5", ["251", "-5", "-5", "-5", "-5", "-5", "-5"]),
    ("-+1", ["0", "0", "0", "0", "ERR:Cannot convert -+1 to a BigInt", "NaN", "NaN"]),
    ("0x10", ["16", "16", "16", "16", "16", "16", "16"]),
    ("-0x10", ["0", "0", "0", "0", "ERR:Cannot convert -0x10 to a BigInt", "NaN", "NaN"]),
    ("0x+1", ["0", "0", "0", "0", "ERR:Cannot convert 0x+1 to a BigInt", "NaN", "NaN"]),
    ("0x", ["0", "0", "0", "0", "ERR:Cannot convert 0x to a BigInt", "NaN", "NaN"]),
    ("0X1F", ["31", "31", "31", "31", "31", "31", "31"]),
    ("0x1ffffffffffffffff", ["0", "0", "0", "0", "-1", "36893488147419103000", "36893488147419103000"]),
    ("0xffffffffffffffffffffffffffffffffffffffff", ["0", "0", "0", "0", "-1", "1.461501637330903e+48", "1.461501637330903e+48"]),
    ("0b101", ["5", "5", "5", "5", "5", "5", "5"]),
    ("0o17", ["15", "15", "15", "15", "15", "15", "15"]),
    ("0b", ["0", "0", "0", "0", "ERR:Cannot convert 0b to a BigInt", "NaN", "NaN"]),
    ("0o", ["0", "0", "0", "0", "ERR:Cannot convert 0o to a BigInt", "NaN", "NaN"]),
    ("0o8", ["0", "0", "0", "0", "ERR:Cannot convert 0o8 to a BigInt", "NaN", "NaN"]),
    ("5.", ["5", "5", "5", "5", "ERR:Cannot convert 5. to a BigInt", "5", "5"]),
    (".5", ["0", "0", "0", "0", "ERR:Cannot convert .5 to a BigInt", "0.5", "0.5"]),
    (".", ["0", "0", "0", "0", "ERR:Cannot convert . to a BigInt", "NaN", "NaN"]),
    ("1e3", ["232", "1000", "1000", "1000", "ERR:Cannot convert 1e3 to a BigInt", "1000", "1000"]),
    ("1e400", ["0", "0", "0", "0", "ERR:Cannot convert 1e400 to a BigInt", "Infinity", "Infinity"]),
    ("-1e400", ["0", "0", "0", "0", "ERR:Cannot convert -1e400 to a BigInt", "-Infinity", "-Infinity"]),
    ("1e-400", ["0", "0", "0", "0", "ERR:Cannot convert 1e-400 to a BigInt", "0", "0"]),
    ("1e99999999999999999999", ["0", "0", "0", "0", "ERR:Cannot convert 1e99999999999999999999 to a BigInt", "Infinity", "Infinity"]),
    ("1e-99999999999999999999", ["0", "0", "0", "0", "ERR:Cannot convert 1e-99999999999999999999 to a BigInt", "0", "0"]),
    ("1E+2", ["100", "100", "100", "100", "ERR:Cannot convert 1E+2 to a BigInt", "100", "100"]),
    ("1e", ["0", "0", "0", "0", "ERR:Cannot convert 1e to a BigInt", "NaN", "NaN"]),
    ("1e+", ["0", "0", "0", "0", "ERR:Cannot convert 1e+ to a BigInt", "NaN", "NaN"]),
    ("5.e3", ["136", "5000", "5000", "5000", "ERR:Cannot convert 5.e3 to a BigInt", "5000", "5000"]),
    ("1.5", ["1", "1", "1", "1", "ERR:Cannot convert 1.5 to a BigInt", "1.5", "1.5"]),
    ("-1.5", ["255", "-1", "-1", "-1", "ERR:Cannot convert -1.5 to a BigInt", "-1.5", "-1.5"]),
    ("-0", ["0", "0", "0", "0", "0", "-0", "-0"]),
    ("+0", ["0", "0", "0", "0", "0", "0", "0"]),
    ("abc", ["0", "0", "0", "0", "ERR:Cannot convert abc to a BigInt", "NaN", "NaN"]),
    ("1_000", ["0", "0", "0", "0", "ERR:Cannot convert 1_000 to a BigInt", "NaN", "NaN"]),
    ("Infinity", ["0", "0", "0", "0", "ERR:Cannot convert Infinity to a BigInt", "Infinity", "Infinity"]),
    ("-Infinity", ["0", "0", "0", "0", "ERR:Cannot convert -Infinity to a BigInt", "-Infinity", "-Infinity"]),
    ("+Infinity", ["0", "0", "0", "0", "ERR:Cannot convert +Infinity to a BigInt", "Infinity", "Infinity"]),
    ("infinity", ["0", "0", "0", "0", "ERR:Cannot convert infinity to a BigInt", "NaN", "NaN"]),
    ("INFINITY", ["0", "0", "0", "0", "ERR:Cannot convert INFINITY to a BigInt", "NaN", "NaN"]),
    ("NaN", ["0", "0", "0", "0", "ERR:Cannot convert NaN to a BigInt", "NaN", "NaN"]),
    ("nan", ["0", "0", "0", "0", "ERR:Cannot convert nan to a BigInt", "NaN", "NaN"]),
    ("true", ["1", "0", "0", "0", "ERR:Cannot convert true to a BigInt", "NaN", "NaN"]),
    ("false", ["0", "0", "0", "0", "ERR:Cannot convert false to a BigInt", "NaN", "NaN"]),
    ("TRUE", ["0", "0", "0", "0", "ERR:Cannot convert TRUE to a BigInt", "NaN", "NaN"]),
    ("True", ["0", "0", "0", "0", "ERR:Cannot convert True to a BigInt", "NaN", "NaN"]),
    ("4294967295", ["255", "-1", "-1", "-1", "4294967295", "4294967295", "4294967295"]),
    ("4294967296", ["0", "0", "0", "0", "4294967296", "4294967296", "4294967296"]),
    ("2147483647", ["255", "-1", "2147483647", "2147483647", "2147483647", "2147483647", "2147483647"]),
    ("2147483648", ["0", "0", "-2147483648", "-2147483648", "2147483648", "2147483648", "2147483648"]),
    ("-2147483648", ["0", "0", "-2147483648", "-2147483648", "-2147483648", "-2147483648", "-2147483648"]),
    ("-2147483649", ["255", "-1", "2147483647", "2147483647", "-2147483649", "-2147483649", "-2147483649"]),
    ("65535", ["255", "-1", "65535", "65535", "65535", "65535", "65535"]),
    ("65536", ["0", "0", "65536", "65536", "65536", "65536", "65536"]),
    ("32768", ["0", "-32768", "32768", "32768", "32768", "32768", "32768"]),
    ("-32769", ["255", "32767", "-32769", "-32769", "-32769", "-32769", "-32769"]),
    ("255", ["255", "255", "255", "255", "255", "255", "255"]),
    ("256", ["0", "256", "256", "256", "256", "256", "256"]),
    ("257", ["1", "257", "257", "257", "257", "257", "257"]),
    ("-1", ["255", "-1", "-1", "-1", "-1", "-1", "-1"]),
    ("9007199254740993", ["0", "0", "0", "0", "9007199254740993", "9007199254740992", "9007199254740992"]),
    ("9223372036854775807", ["0", "0", "0", "0", "9223372036854775807", "9223372036854776000", "9223372036854776000"]),
    ("9223372036854775808", ["0", "0", "0", "0", "-9223372036854775808", "9223372036854776000", "9223372036854776000"]),
    ("-9223372036854775808", ["0", "0", "0", "0", "-9223372036854775808", "-9223372036854776000", "-9223372036854776000"]),
    ("-9223372036854775809", ["0", "0", "0", "0", "9223372036854775807", "-9223372036854776000", "-9223372036854776000"]),
    ("18446744073709551615", ["0", "0", "0", "0", "-1", "18446744073709552000", "18446744073709552000"]),
    ("18446744073709551616", ["0", "0", "0", "0", "0", "18446744073709552000", "18446744073709552000"]),
    ("0xffffffffffffffff", ["0", "0", "0", "0", "-1", "18446744073709552000", "18446744073709552000"]),
    ("-18446744073709551617", ["0", "0", "0", "0", "-1", "-18446744073709552000", "-18446744073709552000"]),
    ("12345678901234567890123456789012345678901234567890", ["0", "0", "0", "0", "-520181601930376494", "1.2345678901234567e+49", "1.2345678901234567e+49"]),
    ("1234567890123456789012345678901234567890", ["0", "0", "0", "0", "-5999815502254372142", "1.2345678901234568e+39", "1.2345678901234568e+39"]),
    ("-1234567890123456789012345678901234567890", ["0", "0", "0", "0", "5999815502254372142", "-1.2345678901234568e+39", "-1.2345678901234568e+39"]),
    ("0.1", ["0", "0", "0", "0", "ERR:Cannot convert 0.1 to a BigInt", "0.1", "0.1"]),
    ("123456789.123456789", ["21", "-13035", "123456789", "123456789", "ERR:Cannot convert 123456789.123456789 to a BigInt", "123456789.12345679", "123456789.12345679"]),
    ("1e21", ["0", "0", "-559939584", "-559939584", "ERR:Cannot convert 1e21 to a BigInt", "1e+21", "1e+21"]),
    ("1e-7", ["0", "0", "0", "0", "ERR:Cannot convert 1e-7 to a BigInt", "1e-7", "1e-7"]),
    ("123e-20", ["0", "0", "0", "0", "ERR:Cannot convert 123e-20 to a BigInt", "1.23e-18", "1.23e-18"]),
    ("5e-324", ["0", "0", "0", "0", "ERR:Cannot convert 5e-324 to a BigInt", "5e-324", "5e-324"]),
    ("1.7976931348623157e308", ["0", "0", "0", "0", "ERR:Cannot convert 1.7976931348623157e308 to a BigInt", "1.7976931348623157e+308", "1.7976931348623157e+308"]),
    ("\u{feff}12\u{feff}", ["12", "12", "12", "12", "12", "12", "12"]),
    ("\u{a0}12\u{a0}", ["12", "12", "12", "12", "12", "12", "12"]),
    ("\u{3080}12\u{3000}", ["0", "0", "0", "0", "ERR:Cannot convert \u{3080}12\u{3000} to a BigInt", "NaN", "NaN"]),
    ("\u{85}12\u{85}", ["0", "0", "0", "0", "ERR:Cannot convert \u{85}12\u{85} to a BigInt", "NaN", "NaN"]),
    ("\u{200b}12", ["0", "0", "0", "0", "ERR:Cannot convert \u{200b}12 to a BigInt", "NaN", "NaN"]),
    ("12\u{2028}", ["12", "12", "12", "12", "12", "12", "12"]),
    ("\u{9}\u{a}12\u{d}\u{b}\u{c} ", ["12", "12", "12", "12", "12", "12", "12"]),
    ("1 2", ["0", "0", "0", "0", "ERR:Cannot convert 1 2 to a BigInt", "NaN", "NaN"]),
    ("0x 1", ["0", "0", "0", "0", "ERR:Cannot convert 0x 1 to a BigInt", "NaN", "NaN"]),
    ("\u{663}", ["0", "0", "0", "0", "ERR:Cannot convert \u{663} to a BigInt", "NaN", "NaN"]),
    ("1e1000000000", ["0", "0", "0", "0", "ERR:Cannot convert 1e1000000000 to a BigInt", "Infinity", "Infinity"]),
    ("0.0000001", ["0", "0", "0", "0", "ERR:Cannot convert 0.0000001 to a BigInt", "1e-7", "1e-7"]),
    ("00012", ["12", "12", "12", "12", "12", "12", "12"]),
    ("-00012", ["244", "-12", "-12", "-12", "-12", "-12", "-12"]),
    ("0012.50", ["12", "12", "12", "12", "ERR:Cannot convert 0012.50 to a BigInt", "12.5", "12.5"]),
    ("0x0000000000000000000000000001", ["1", "1", "1", "1", "1", "1", "1"]),
    ("0x1fffffffffffff", ["255", "-1", "-1", "-1", "9007199254740991", "9007199254740991", "9007199254740991"]),
    ("0x20000000000001", ["0", "0", "0", "0", "9007199254740993", "9007199254740992", "9007199254740992"]),
    ("0x20000000000003", ["4", "4", "4", "4", "9007199254740995", "9007199254740996", "9007199254740996"]),
    ("0x3fffffffffffff8", ["0", "0", "0", "0", "288230376151711736", "288230376151711740", "288230376151711740"]),
    ("0x3fffffffffffffc", ["0", "0", "0", "0", "288230376151711740", "288230376151711740", "288230376151711740"]),
    ("0x1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000", ["0", "0", "0", "0", "0", "Infinity", "Infinity"]),
    ];

    fn run(field: &str, input: &str) -> String {
        let units: Vec<u16> = input.encode_utf16().collect();
        match coerce_cell_value(&FieldType::from_name(field), &units) {
            Ok(text) => String::from_utf16(&text).unwrap(),
            Err(error) => format!("ERR:{}", error.message),
        }
    }

    #[test]
    fn coercion_matches_node_for_every_field_type() {
        let mut failures = Vec::new();
        for (input, expected) in NODE_CASES {
            for (field, expected) in TYPES.iter().zip(expected) {
                let actual = run(field, input);
                if actual != *expected {
                    failures.push(format!("{field} of {input:?}: expected {expected}, got {actual}"));
                }
            }
        }
        assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn other_field_types_keep_the_text_and_lone_surrogates_are_not_numbers() {
        for field in ["StringU8", "StringU16", "OptionalStringU8", "Nope"] {
            assert_eq!(coerce_cell_value(&FieldType::from_name(field), &[0x61, 0xd800]).unwrap(), [0x61, 0xd800]);
        }
        assert!(string_to_number(&[0x31, 0xd800]).is_nan());
        assert!(string_to_i64_wrapping(&[0x31, 0xd800]).is_none());
        let error = coerce_cell_value(&FieldType::I64, &[0x31, 0xd800]).unwrap_err();
        assert!(error.message.starts_with("Cannot convert 1"), "{}", error.message);
    }

    #[test]
    fn number_rounding_is_to_nearest_even() {
        // 2^53 + 1 is a tie between 2^53 and 2^53 + 2: even mantissa wins; +3 ties up.
        assert_eq!(string_to_number(&"0x20000000000001".encode_utf16().collect::<Vec<_>>()), 9007199254740992.0);
        assert_eq!(string_to_number(&"0x20000000000003".encode_utf16().collect::<Vec<_>>()), 9007199254740996.0);
        assert!(string_to_number(&"0x1".repeat(1).encode_utf16().collect::<Vec<_>>()) == 1.0);
        let huge = format!("0x1{}", "0".repeat(300));
        assert_eq!(string_to_number(&huge.encode_utf16().collect::<Vec<_>>()), f64::INFINITY);
    }
}
