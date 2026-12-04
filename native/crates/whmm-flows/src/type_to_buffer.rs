//! `typeToBuffer` (`src/packFileSerializer.ts`): the bytes TypeScript writes for one cell value of a column type. S7-2's
//! Save Changes reuses this module for the cells a node rewrote with a JS number (audit B7/B8), so every conversion
//! follows what `DataView` and `BigInt` do with a JS value, not what a typed Rust cast does.
//!
//! * `setUint8` / `setInt16` / `setInt32` apply `ToUint8` / `ToInt16` / `ToInt32`: truncate toward zero, wrap modulo
//!   2^n, and `NaN` and the infinities become 0 (so `300` is `0x2c`, `-1` is `0xff`, `2^31` is `i32::MIN`).
//! * `ColourRGB` is the one big-endian type (`setInt32` without the little-endian flag).
//! * `Boolean` is `Number(value)` after `"true"` and `"false"` are mapped, so `"yes"` is `NaN`, hence 0.
//! * `F32` rounds the double to the nearest float (`Math.fround`); `F64` keeps it.
//! * `I64` is `BigInt(value)`: a number must be an integer (`RangeError` otherwise), a string must be a BigInt literal
//!   (`SyntaxError` otherwise), and `setBigInt64` wraps modulo 2^64.
//!
//! Not modelled: a value of a type the TypeScript would reject with a `TypeError` carrying the engine's wording (a
//! number given to a string column, an array or an object) returns an `Err` with a short text of the same kind.
use crate::js_coerce::{js_trim, to_number};
use crate::json::Json;

/// `ToUint32`-style wrap of a double to the low `bits` bits (`bits <= 32`).
fn wrap(number: f64, bits: u32) -> u32 {
    if !number.is_finite() {
        return 0;
    }
    let truncated = number.trunc();
    let modulus = 2f64.powi(bits as i32);
    let wrapped = truncated.rem_euclid(modulus);
    wrapped as u32
}

/// `BigInt.asUintN(64, BigInt(number))` of an integral double.
fn integral_to_u64(number: f64) -> u64 {
    let bits = number.to_bits();
    let negative = bits >> 63 == 1;
    let exponent = ((bits >> 52) & 0x7ff) as i64;
    if exponent == 0 {
        return 0;
    }
    let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    let shift = exponent - 1075;
    let magnitude = if shift >= 64 {
        0
    } else if shift >= 0 {
        mantissa << shift
    } else if shift > -64 {
        mantissa >> (-shift)
    } else {
        0
    };
    if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    }
}

/// `StringToBigInt` modulo 2^64: decimal with an optional sign, or an unsigned `0x` / `0o` / `0b` literal; the empty
/// string is 0.
fn string_to_u64(text: &str) -> Result<u64, String> {
    let trimmed = js_trim(text);
    let fail = || format!("Cannot convert {text} to a BigInt");
    if trimmed.is_empty() {
        return Ok(0);
    }
    let (negative, digits, radix) = if let Some(rest) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        (false, rest, 16)
    } else if let Some(rest) = trimmed.strip_prefix("0o").or_else(|| trimmed.strip_prefix("0O")) {
        (false, rest, 8)
    } else if let Some(rest) = trimmed.strip_prefix("0b").or_else(|| trimmed.strip_prefix("0B")) {
        (false, rest, 2)
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest, 10)
    } else {
        (false, trimmed.strip_prefix('+').unwrap_or(trimmed), 10)
    };
    if digits.is_empty() {
        return Err(fail());
    }
    let mut value: u64 = 0;
    for ch in digits.chars() {
        let digit = ch.to_digit(radix).ok_or_else(fail)?;
        value = value.wrapping_mul(u64::from(radix)).wrapping_add(u64::from(digit));
    }
    Ok(if negative { value.wrapping_neg() } else { value })
}

/// `BigInt(value)` as the 64 bits `setBigInt64` stores.
fn big_int_bits(value: &Json) -> Result<u64, String> {
    match value {
        Json::Str(text) => string_to_u64(text),
        Json::Bool(flag) => Ok(u64::from(*flag)),
        Json::Num(number) => {
            if !number.is_finite() || number.fract() != 0.0 {
                return Err(format!("The number {} cannot be converted to a BigInt because it is not an integer", crate::json::Json::Num(*number).to_js_string()));
            }
            Ok(integral_to_u64(*number))
        }
        Json::Null => Err("Cannot convert null to a BigInt".into()),
        other => Err(format!("Cannot convert {} to a BigInt", other.to_js_string())),
    }
}

fn string_of<'a>(value: &'a Json, ty: &str) -> Result<&'a str, String> {
    match value {
        Json::Str(text) => Ok(text),
        other => Err(format!(
            "The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object. Received {} (writing a {ty} cell)",
            other.to_js_string()
        )),
    }
}

fn string_u8_payload(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if bytes.len() > 0xffff {
        return Err(format!("StringU8 value is too long: {} bytes", bytes.len()));
    }
    let mut out = (bytes.len() as u16).to_le_bytes().to_vec();
    out.extend_from_slice(bytes);
    Ok(out)
}

/// `typeToBuffer(type, value)`. `Err` carries the message of the error TypeScript throws.
pub fn type_to_buffer(ty: &str, value: &Json) -> Result<Vec<u8>, String> {
    match ty {
        "Boolean" => {
            let mapped = match value {
                Json::Str(text) if text == "true" => Json::Str("1".into()),
                Json::Str(text) if text == "false" => Json::Str("0".into()),
                other => other.clone(),
            };
            Ok(vec![wrap(to_number(Some(&mapped)), 8) as u8])
        }
        "ColourRGB" => Ok((wrap(to_number(Some(value)), 32) as i32).to_be_bytes().to_vec()),
        "I32" => Ok((wrap(to_number(Some(value)), 32) as i32).to_le_bytes().to_vec()),
        "I16" => Ok((wrap(to_number(Some(value)), 16) as u16 as i16).to_le_bytes().to_vec()),
        "F32" => Ok((to_number(Some(value)) as f32).to_le_bytes().to_vec()),
        "F64" => Ok(to_number(Some(value)).to_le_bytes().to_vec()),
        "I64" => Ok((big_int_bits(value)? as i64).to_le_bytes().to_vec()),
        "StringU16" => {
            let text = string_of(value, ty)?;
            let units: Vec<u16> = text.encode_utf16().collect();
            let mut out = (wrap(units.len() as f64, 16) as u16).to_le_bytes().to_vec();
            for unit in units {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        "StringU8" => string_u8_payload(string_of(value, ty)?),
        "OptionalStringU8" => {
            let exists = value.is_truthy() && !matches!(value, Json::Str(text) if text.is_empty());
            if !exists {
                return Ok(vec![0]);
            }
            let mut out = vec![1];
            out.extend(string_u8_payload(string_of(value, ty)?)?);
            Ok(out)
        }
        other => Err(format!("NO WAY TO RESOLVE {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn num(value: f64) -> Json {
        Json::Num(value)
    }

    fn text(value: &str) -> Json {
        Json::Str(value.into())
    }

    /// Cases whose expected bytes come from the TypeScript function itself, run in Node (`DataView`, `BigInt`).
    #[test]
    fn integers_truncate_and_wrap_like_data_view() {
        assert_eq!(hex(&type_to_buffer("I32", &num(2147483648.0)).unwrap()), "00000080");
        assert_eq!(hex(&type_to_buffer("I32", &num(-1.9)).unwrap()), "ffffffff");
        assert_eq!(hex(&type_to_buffer("I32", &num(4294967297.0)).unwrap()), "01000000");
        assert_eq!(hex(&type_to_buffer("I32", &num(f64::NAN)).unwrap()), "00000000");
        assert_eq!(hex(&type_to_buffer("I32", &num(f64::INFINITY)).unwrap()), "00000000");
        assert_eq!(hex(&type_to_buffer("I32", &text("12.7")).unwrap()), "0c000000");
        assert_eq!(hex(&type_to_buffer("I32", &text("")).unwrap()), "00000000");
        assert_eq!(hex(&type_to_buffer("I16", &num(40000.0)).unwrap()), "409c");
        assert_eq!(hex(&type_to_buffer("I16", &num(-32769.0)).unwrap()), "ff7f");
        assert_eq!(hex(&type_to_buffer("ColourRGB", &num(16711680.0)).unwrap()), "00ff0000");
        assert_eq!(hex(&type_to_buffer("ColourRGB", &num(-1.0)).unwrap()), "ffffffff");
    }

    #[test]
    fn booleans_are_number_of_the_value_wrapped_to_a_byte() {
        assert_eq!(hex(&type_to_buffer("Boolean", &text("true")).unwrap()), "01");
        assert_eq!(hex(&type_to_buffer("Boolean", &text("false")).unwrap()), "00");
        assert_eq!(hex(&type_to_buffer("Boolean", &text("yes")).unwrap()), "00");
        assert_eq!(hex(&type_to_buffer("Boolean", &num(257.0)).unwrap()), "01");
        assert_eq!(hex(&type_to_buffer("Boolean", &num(-1.0)).unwrap()), "ff");
        assert_eq!(hex(&type_to_buffer("Boolean", &num(0.5)).unwrap()), "00");
        assert_eq!(hex(&type_to_buffer("Boolean", &Json::Bool(true)).unwrap()), "01");
    }

    #[test]
    fn floats_round_to_the_column_width() {
        assert_eq!(hex(&type_to_buffer("F32", &num(0.1)).unwrap()), "cdcccc3d");
        assert_eq!(hex(&type_to_buffer("F32", &num(1e40)).unwrap()), "0000807f");
        assert_eq!(hex(&type_to_buffer("F64", &num(0.1)).unwrap()), "9a9999999999b93f");
        assert_eq!(hex(&type_to_buffer("F64", &text("abc")).unwrap()), "000000000000f87f");
        assert_eq!(hex(&type_to_buffer("F32", &num(-0.0)).unwrap()), "00000080");
    }

    #[test]
    fn i64_is_big_int_of_the_value() {
        assert_eq!(hex(&type_to_buffer("I64", &num(5.0)).unwrap()), "0500000000000000");
        assert_eq!(hex(&type_to_buffer("I64", &num(-1.0)).unwrap()), "ffffffffffffffff");
        assert_eq!(hex(&type_to_buffer("I64", &text("")).unwrap()), "0000000000000000");
        assert_eq!(hex(&type_to_buffer("I64", &text(" 0x10 ")).unwrap()), "1000000000000000");
        assert_eq!(hex(&type_to_buffer("I64", &text("-3")).unwrap()), "fdffffffffffffff");
        assert_eq!(hex(&type_to_buffer("I64", &text("18446744073709551617")).unwrap()), "0100000000000000");
        assert_eq!(hex(&type_to_buffer("I64", &num(9007199254740993.0)).unwrap()), "0000000000002000");
        assert_eq!(hex(&type_to_buffer("I64", &num(1e20)).unwrap()), "000010632d5ec76b");
        assert_eq!(hex(&type_to_buffer("I64", &num(1e30)).unwrap()), "0000000000007546");
        assert_eq!(hex(&type_to_buffer("I64", &Json::Bool(true)).unwrap()), "0100000000000000");
        assert_eq!(type_to_buffer("I64", &num(1.5)).unwrap_err(), "The number 1.5 cannot be converted to a BigInt because it is not an integer");
        assert_eq!(type_to_buffer("I64", &num(f64::NAN)).unwrap_err(), "The number NaN cannot be converted to a BigInt because it is not an integer");
        assert_eq!(type_to_buffer("I64", &text("12abc")).unwrap_err(), "Cannot convert 12abc to a BigInt");
        assert_eq!(type_to_buffer("I64", &text("0x")).unwrap_err(), "Cannot convert 0x to a BigInt");
        assert_eq!(type_to_buffer("I64", &text("-0x10")).unwrap_err(), "Cannot convert -0x10 to a BigInt");
    }

    #[test]
    fn strings_carry_their_length_and_unset_optionals_are_one_byte() {
        assert_eq!(hex(&type_to_buffer("StringU8", &text("")).unwrap()), "0000");
        assert_eq!(hex(&type_to_buffer("StringU8", &text("aé")).unwrap()), "030061c3a9");
        assert_eq!(hex(&type_to_buffer("StringU16", &text("aé")).unwrap()), "02006100e900");
        assert_eq!(hex(&type_to_buffer("StringU16", &text("\u{1F600}")).unwrap()), "02003dd800de");
        assert_eq!(hex(&type_to_buffer("OptionalStringU8", &text("")).unwrap()), "00");
        assert_eq!(hex(&type_to_buffer("OptionalStringU8", &text("0")).unwrap()), "01010030");
        assert_eq!(hex(&type_to_buffer("OptionalStringU8", &num(0.0)).unwrap()), "00");
        assert_eq!(type_to_buffer("StringU8", &text(&"x".repeat(65536))).unwrap_err(), "StringU8 value is too long: 65536 bytes");
        assert_eq!(hex(&type_to_buffer("StringU8", &text(&"x".repeat(65535))).unwrap()[..4]), "ffff7878");
        assert_eq!(type_to_buffer("Weird", &text("")).unwrap_err(), "NO WAY TO RESOLVE Weird");
    }
}
