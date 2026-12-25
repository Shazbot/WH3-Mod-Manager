//! JavaScript string to number: `Number(string)`, `parseFloat` and `parseInt(text, 10)`.
use super::{is_js_whitespace_char, js_trim};

/// `Number(string)` (the StringToNumber grammar: trimmed, empty is 0, `Infinity`, `0x`/`0o`/`0b` literals, decimal
/// literals; anything else NaN. Rust's own float parser also accepts `inf`, `nan` and `1_0`-free forms JS rejects, so
/// the text is validated first).
pub fn string_to_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    if let Some(rest) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return radix_literal(rest, 16);
    }
    if let Some(rest) = text.strip_prefix("0o").or_else(|| text.strip_prefix("0O")) {
        return radix_literal(rest, 8);
    }
    if let Some(rest) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
        return radix_literal(rest, 2);
    }
    let (negative, unsigned) = match text.as_bytes()[0] {
        b'+' => (false, &text[1..]),
        b'-' => (true, &text[1..]),
        _ => (false, text),
    };
    if unsigned == "Infinity" {
        return if negative { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    if !is_decimal_literal(unsigned) {
        return f64::NAN;
    }
    // `unsigned` is digits[.digits][e[+-]digits] or .digits...: Rust parses all of these, `1.` and `.5` included.
    let value = unsigned.parse::<f64>().unwrap_or(f64::NAN);
    if negative {
        -value
    } else {
        value
    }
}

fn radix_literal(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
        return f64::NAN;
    }
    match u128::from_str_radix(digits, radix) {
        Ok(value) => value as f64,
        // Beyond 128 bits: accumulate in floating point (the rounding of such literals is not pinned by a test).
        Err(_) => digits.chars().fold(0.0, |acc, ch| acc * f64::from(radix) + f64::from(ch.to_digit(radix).unwrap_or(0))),
    }
}

/// `StrUnsignedDecimalLiteral` without `Infinity`: `digits [. digits?] [exp]` or `. digits [exp]`.
fn is_decimal_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    let int_digits = count_digits(bytes, &mut index);
    let mut frac_digits = 0;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        frac_digits = count_digits(bytes, &mut index);
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            index += 1;
        }
        if count_digits(bytes, &mut index) == 0 {
            return false;
        }
    }
    index == bytes.len()
}

fn count_digits(bytes: &[u8], index: &mut usize) -> usize {
    let start = *index;
    while *index < bytes.len() && bytes[*index].is_ascii_digit() {
        *index += 1;
    }
    *index - start
}

/// `parseInt(text, 10)`: leading JS whitespace skipped, an optional sign, then the decimal digits; NaN when there are none.
pub fn parse_int10(text: &str) -> f64 {
    let trimmed = js_trim(text);
    let (negative, rest) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    let value: f64 = digits.parse().unwrap_or(f64::NAN);
    if negative { -value } else { value }
}

/// `parseFloat(text)`: leading JS whitespace skipped, then the longest prefix that is a decimal literal (or
/// `Infinity`); NaN when there is none. `0x10` is 0 and `1e` is 1.
pub fn parse_float(text: &str) -> f64 {
    let text = text.trim_start_matches(is_js_whitespace_char);
    let (negative, unsigned) = match text.as_bytes().first() {
        Some(b'+') => (false, &text[1..]),
        Some(b'-') => (true, &text[1..]),
        _ => (false, text),
    };
    let sign = |value: f64| if negative { -value } else { value };
    if unsigned.starts_with("Infinity") {
        return sign(f64::INFINITY);
    }
    let bytes = unsigned.as_bytes();
    let mut index = 0;
    let int_digits = count_digits(bytes, &mut index);
    let mut frac_digits = 0;
    if index < bytes.len() && bytes[index] == b'.' {
        let mut after = index + 1;
        frac_digits = count_digits(bytes, &mut after);
        if int_digits > 0 || frac_digits > 0 {
            index = after;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return f64::NAN;
    }
    // An exponent only counts with at least one digit.
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        let mut after = index + 1;
        if after < bytes.len() && (bytes[after] == b'+' || bytes[after] == b'-') {
            after += 1;
        }
        if count_digits(bytes, &mut after) > 0 {
            index = after;
        }
    }
    sign(unsigned[..index].parse::<f64>().unwrap_or(f64::NAN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_edges() {
        for (text, expected) in [("", 0.0), (" \u{FEFF}\u{2028}", 0.0), ("0x10", 16.0), ("0X1f", 31.0), ("0o17", 15.0), ("0b101", 5.0),
            ("\u{FEFF}7\u{a0}", 7.0), ("1.", 1.0), (".5", 0.5), ("+Infinity", f64::INFINITY), ("-Infinity", f64::NEG_INFINITY),
            // ties go to the even double
            ("9007199254740993", 9_007_199_254_740_992.0), ("0x20000000000001", 9_007_199_254_740_992.0)]
        {
            assert_eq!(string_to_number(text), expected, "{text:?}");
        }
        for text in ["+-1", "--1", "0x+1", "-0x10", "0x", "1e", "inf", "nan", "1_000", "\u{85}1", "\u{180E}1", "\u{12000}1", "1\u{12000}"] {
            assert!(string_to_number(text).is_nan(), "{text:?}");
        }
        assert!(string_to_number("-0").is_sign_negative());
    }

    #[test]
    fn parse_float_edges() {
        for (text, expected) in [("0x10", 0.0), ("12px", 12.0), ("1e", 1.0), ("\u{FEFF}\u{2028}-.5e1", -5.0), ("Infinityx", f64::INFINITY)] {
            assert_eq!(parse_float(text), expected, "{text:?}");
        }
        for text in ["", "+-1", ".", "\u{85}1", "\u{180E}1", "\u{12000}1"] {
            assert!(parse_float(text).is_nan(), "{text:?}");
        }
        assert!(parse_float("-0").is_sign_negative());
    }

    #[test]
    fn parse_int_edges() {
        for (text, expected) in [("0x10", 0.0), ("12.9", 12.0), ("\u{FEFF} -7px", -7.0), ("+08", 8.0)] {
            assert_eq!(parse_int10(text), expected, "{text:?}");
        }
        for text in ["", "+-1", "-", ".5", "\u{85}1", "\u{180E}1", "\u{12000}1"] {
            assert!(parse_int10(text).is_nan(), "{text:?}");
        }
        assert!(parse_int10("-0").is_sign_negative());
    }
}
