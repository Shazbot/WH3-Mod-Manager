//! JavaScript coercions the flow code relies on: `String.prototype.trim`, `Number(value)` and the replacement
//! patterns of `String.prototype.replace`.
use crate::json::Json;
use whmm_core::js::is_js_whitespace;

pub(crate) fn is_trim_char(ch: char) -> bool {
    // Every JS WhiteSpace and LineTerminator code point is in the BMP, so one UTF-16 unit decides.
    (ch as u32) <= 0xffff && is_js_whitespace(ch as u32 as u16)
}

/// `String.prototype.trim`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_trim_char)
}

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
    let text = text.trim_start_matches(is_trim_char);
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

/// `Number(value)` for a JSON value; `None` is `undefined` (NaN).
pub fn to_number(value: Option<&Json>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Json::Null) => 0.0,
        Some(Json::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Json::Num(number)) => *number,
        Some(Json::Str(text)) => string_to_number(text),
        Some(other) => string_to_number(&other.to_js_string()),
    }
}

/// The replacement of one match under `String.prototype.replace(regex, template)` when the regex has no capture
/// groups (`GetSubstitution` with m = 0): `$$`, `$&`, `` $` `` and `$'` expand, every other `$` stays literal
/// (`$1` included: n > m).
pub fn expand_replacement(template: &str, matched: &str, before: &str, after: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '$' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            Some('$') => {
                chars.next();
                out.push('$');
            }
            Some('&') => {
                chars.next();
                out.push_str(matched);
            }
            Some('`') => {
                chars.next();
                out.push_str(before);
            }
            Some('\'') => {
                chars.next();
                out.push_str(after);
            }
            _ => out.push('$'),
        }
    }
    out
}

/// `text.replace(new RegExp(escaped(literal), "g"), template)`: every non-overlapping occurrence of `literal`
/// replaced, with the replacement patterns above (audit B1: a player's `$&` in an option value is expanded).
pub fn replace_literal_with_pattern(text: &str, literal: &str, template: &str) -> String {
    if literal.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(found) = text[cursor..].find(literal) {
        let start = cursor + found;
        let end = start + literal.len();
        out.push_str(&text[cursor..start]);
        out.push_str(&expand_replacement(template, literal, &text[..start], &text[end..]));
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
#[allow(clippy::approx_constant)]
mod tests {
    use super::*;

    #[test]
    fn number_coercion_edge_cases() {
        let nan = f64::NAN;
        let cases: &[(&str, f64)] = &[
            ("1e3", 1000.0),
            (" 12 ", 12.0),
            ("", 0.0),
            ("   ", 0.0),
            ("0x10", 16.0),
            ("0X1f", 31.0),
            ("0b101", 5.0),
            ("0o17", 15.0),
            ("Infinity", f64::INFINITY),
            ("-Infinity", f64::NEG_INFINITY),
            ("+Infinity", f64::INFINITY),
            ("1.", 1.0),
            (".5", 0.5),
            ("-.5", -0.5),
            ("+5", 5.0),
            ("1e", nan),
            ("1e+", nan),
            (".", nan),
            ("-", nan),
            ("1_0", nan),
            ("inf", nan),
            ("infinity", nan),
            ("nan", nan),
            ("NaN", nan),
            ("0x", nan),
            ("-0x10", nan),
            ("0x1g", nan),
            ("12px", nan),
            ("1 2", nan),
            ("\u{feff}7\u{a0}", 7.0),
            ("1e1000", f64::INFINITY),
        ];
        for (text, expected) in cases {
            let actual = string_to_number(text);
            if expected.is_nan() {
                assert!(actual.is_nan(), "{text:?} gave {actual}");
            } else {
                assert_eq!(actual, *expected, "{text:?}");
            }
        }
        assert!(string_to_number("-0").is_sign_negative() && string_to_number("-0") == 0.0);
    }

    #[test]
    fn parse_float_edge_cases() {
        let cases: &[(&str, f64)] = &[
            ("1e3", 1000.0),
            (" 12 ", 12.0),
            ("12px", 12.0),
            ("0x10", 0.0),
            ("1.", 1.0),
            (".5", 0.5),
            ("-.5e-1", -0.05),
            ("1e", 1.0),
            ("1e+", 1.0),
            ("3.14.15", 3.14),
            ("1_000", 1.0),
            ("Infinity", f64::INFINITY),
            ("-Infinityx", f64::NEG_INFINITY),
            ("\u{a0}\n7", 7.0),
        ];
        for (text, expected) in cases {
            assert_eq!(parse_float(text), *expected, "{text:?}");
        }
        for text in ["", "  ", "abc", ".", "-", "e5", "infinity", "+-1", "--1"] {
            assert!(parse_float(text).is_nan(), "{text:?}");
        }
        assert!(parse_float("-0").is_sign_negative() && parse_float("-0") == 0.0);
    }

    #[test]
    fn number_of_json_values() {
        let value = |text: &str| Json::parse(text).unwrap();
        assert_eq!(to_number(Some(&value("null"))), 0.0);
        assert_eq!(to_number(Some(&value("true"))), 1.0);
        assert_eq!(to_number(Some(&value("[]"))), 0.0);
        assert_eq!(to_number(Some(&value("[5]"))), 5.0);
        assert!(to_number(Some(&value("[1,2]"))).is_nan());
        assert!(to_number(Some(&value("{}"))).is_nan());
        assert!(to_number(None).is_nan());
        assert_eq!(to_number(Some(&value("\" 2.5 \""))), 2.5);
    }

    #[test]
    fn trim_uses_the_javascript_whitespace_set() {
        assert_eq!(js_trim("\u{feff} \u{a0}\t a b\r\n\u{2028}"), "a b");
        // U+0085 and U+200B are not JS whitespace.
        assert_eq!(js_trim("\u{85}x\u{200b}"), "\u{85}x\u{200b}");
    }

    #[test]
    fn replacement_patterns_expand_as_in_string_replace() {
        assert_eq!(replace_literal_with_pattern("a{{x}}b", "{{x}}", "inf$&_$$"), "ainf{{x}}_$b");
        assert_eq!(replace_literal_with_pattern("a{{x}}b", "{{x}}", "[$`|$']"), "a[a|b]b");
        assert_eq!(replace_literal_with_pattern("{{x}}", "{{x}}", "out_$&_$1"), "out_{{x}}_$1");
        assert_eq!(replace_literal_with_pattern("{{x}}", "{{x}}", "$"), "$");
        assert_eq!(replace_literal_with_pattern("{{x}}", "{{x}}", "$<n>$0$10"), "$<n>$0$10");
        // Global: every occurrence, each with its own before/after.
        assert_eq!(replace_literal_with_pattern("{{x}}-{{x}}", "{{x}}", "<$`>"), "<>-<{{x}}->");
    }
}
