//! JavaScript primitives the TypeScript checks rely on: `Number#toString`, `Number#toFixed`, `\s`, UTF-16 ordering.
use std::cmp::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

mod date;
mod parse;
mod trim;
pub use date::{civil_from_days, days_from_civil};
pub use parse::{parse_float, parse_int10, string_to_number};
pub use trim::{is_js_whitespace, is_js_whitespace_char, js_trim, js_trim_end_units, js_trim_start_units, js_trim_units};

/// Node's `stats.*timeMs`: whole seconds and nanoseconds are converted separately, then added, which keeps
/// fractional-millisecond bits. Node on Windows wraps seconds to 32 bits for times before 1970 and from 2^32 on, so
/// this returns `None` before 1970, and values from 2^31 on must not be compared with Node's.
pub fn node_mtime_ms(time: SystemTime) -> Option<f64> {
    let duration = time.duration_since(UNIX_EPOCH).ok()?;
    Some(duration.as_secs() as f64 * 1_000.0 + f64::from(duration.subsec_nanos()) / 1_000_000.0)
}

/// `String(number)` (ECMAScript `Number::toString`, radix 10).
pub fn number_to_string(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v == 0.0 {
        return "0".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let (neg, a) = if v < 0.0 { (true, -v) } else { (false, v) };
    // Shortest round-trip digits, like `{:e}`: "d.ddde<exp>".
    let mut sci = format!("{a:e}");
    // Of two shortest forms equally close to the value, V8 takes the even one and `{:e}` the upper one. Formatting
    // to the same length rounds ties to even.
    let length = sci.find('e').expect("exponent");
    let precision = length.saturating_sub(2);
    // Such a tie has one digit more than the shortest form, which a double only leaves out from 16 digits on.
    if precision >= 14 {
        let even = format!("{a:.precision$e}");
        if even != sci && even.parse() == Ok(a) {
            sci = even;
        }
    }
    let (mantissa, exp) = sci.split_once('e').expect("exponent");
    let exp10: i32 = exp.parse().expect("exponent digits");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exp10 + 1;
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        let e = n - 1;
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
    }
    out
}

/// `x.toFixed(fraction_digits)` for finite `x` below 1e21 (larger values and non-finite ones print like `String(x)`).
/// Ties round up in magnitude ("pick the larger n"), unlike Rust's round-half-even formatting.
pub fn to_fixed(x: f64, fraction_digits: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 {
        return number_to_string(x);
    }
    let neg = x < 0.0;
    let a = x.abs();
    let mut text = if a.fract() == 0.0 {
        let mut s = format!("{a:.0}");
        if fraction_digits > 0 {
            s.push('.');
            s.extend(std::iter::repeat_n('0', fraction_digits));
        }
        s
    } else {
        // A double has at most 1074 fractional digits, so this is the exact expansion.
        let exact = format!("{a:.1100}");
        let (int_part, frac) = exact.split_once('.').expect("fraction");
        let keep = &frac[..fraction_digits];
        let round_up = frac.as_bytes()[fraction_digits] >= b'5';
        let mut digits: Vec<u8> = int_part.bytes().chain(keep.bytes()).collect();
        if round_up {
            let mut i = digits.len();
            loop {
                if i == 0 {
                    digits.insert(0, b'1');
                    break;
                }
                i -= 1;
                if digits[i] == b'9' {
                    digits[i] = b'0';
                } else {
                    digits[i] += 1;
                    break;
                }
            }
        }
        let split = digits.len() - fraction_digits;
        let mut s = String::from_utf8(digits[..split].to_vec()).expect("ascii");
        if fraction_digits > 0 {
            s.push('.');
            s.push_str(std::str::from_utf8(&digits[split..]).expect("ascii"));
        }
        s
    };
    if neg {
        text.insert(0, '-');
    }
    text
}

/// `a < b ? -1 : a > b ? 1 : 0` on JS strings: UTF-16 code unit order (`comparePackedFileNames`).
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.as_bytes().cmp(b.as_bytes());
    }
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `encodeURIComponent`: the UTF-8 bytes, all but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as `%XX`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The own property names of `Object.prototype`. Reading one of them from a plain object that does not define it
/// returns an inherited function (or `Object.prototype` itself for `__proto__`) instead of `undefined`.
const OBJECT_PROTOTYPE_MEMBERS: &[&str] = &[
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// `name in Object.prototype`: a key whose lookup in a plain `{}` record finds something even though it was never set.
pub fn is_object_prototype_member(name: &str) -> bool {
    OBJECT_PROTOTYPE_MEMBERS.contains(&name)
}

/// `String.prototype.toLowerCase` for the text we handle (Rust's `to_lowercase` implements the same final sigma rule).
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_mtime_ms_keeps_seconds_and_nanoseconds_separate() {
        use std::time::Duration;
        let at = |secs, nanos| node_mtime_ms(UNIX_EPOCH + Duration::new(secs, nanos));
        assert_eq!(at(1_700_000_000, 123_456_789), Some(1_700_000_000.0 * 1_000.0 + 123_456_789.0 / 1_000_000.0));
        assert_eq!(at(1_704_001_234, 1_100), Some(1_704_001_234_000.0 + 0.0011));
        assert_ne!(at(1_704_001_234, 1_100), Some(1_704_001_234_000_001_100.0 / 1_000_000.0));
        assert_eq!(at(0, 0), Some(0.0));
        assert_eq!(at(0, 500_000_000), Some(500.0));
        assert_eq!(node_mtime_ms(UNIX_EPOCH - Duration::new(1, 500_000_000)), None);
        assert_eq!(node_mtime_ms(UNIX_EPOCH - Duration::from_nanos(100)), None);
    }

    #[test]
    fn number_strings() {
        assert_eq!(number_to_string(0.0), "0");
        assert_eq!(number_to_string(-0.0), "0");
        assert_eq!(number_to_string(1.5), "1.5");
        assert_eq!(number_to_string(100.0), "100");
        assert_eq!(number_to_string(1e21), "1e+21");
        assert_eq!(number_to_string(1e-7), "1e-7");
        assert_eq!(number_to_string(0.000001), "0.000001");
        assert_eq!(number_to_string(123456789012345680000.0), "123456789012345680000");
        assert_eq!(number_to_string(-2.5e-10), "-2.5e-10");
        assert_eq!(number_to_string(1.100000023841858), "1.100000023841858");
        assert_eq!(number_to_string(f64::from(1.1f32)), "1.100000023841858");
    }

    #[test]
    fn fixed() {
        assert_eq!(to_fixed(5.0, 0), "5");
        assert_eq!(to_fixed(-0.0, 0), "0");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(-2.5, 0), "-3");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(1.0, 3), "1.000");
        assert_eq!(to_fixed(0.0625, 3), "0.063");
        assert_eq!(to_fixed(1.0005, 3), "1.000");
        assert_eq!(to_fixed(9.9996, 3), "10.000");
        assert_eq!(to_fixed(-0.0001, 3), "-0.000");
        assert_eq!(to_fixed(1e21, 3), "1e+21");
    }

    #[test]
    fn uri_component_edges() {
        assert_eq!(encode_uri_component(""), "");
        assert_eq!(encode_uri_component("aZ09-_.!~*'()"), "aZ09-_.!~*'()");
        assert_eq!(encode_uri_component("a b/+?#%\0"), "a%20b%2F%2B%3F%23%25%00");
        assert_eq!(encode_uri_component("\u{FEFF}\u{85}\u{12000}"), "%EF%BB%BF%C2%85%F0%92%80%80");
    }

    #[test]
    fn prototype_members() {
        assert!(is_object_prototype_member("constructor"));
        assert!(is_object_prototype_member("__proto__"));
        assert!(is_object_prototype_member("toString"));
        assert!(!is_object_prototype_member("key"));
        assert!(!is_object_prototype_member("Constructor"));
    }

    #[test]
    fn utf16_order() {
        assert_eq!(cmp_utf16("a", "b"), Ordering::Less);
        // U+FF61 sorts after an astral character in UTF-16 order (surrogates are 0xD800..).
        assert_eq!(cmp_utf16("\u{1F600}", "\u{FF61}"), Ordering::Less);
        assert_eq!("\u{1F600}".cmp("\u{FF61}"), Ordering::Greater);
    }
}

#[cfg(test)]
mod tie_tests {
    use super::number_to_string;

    #[test]
    fn ties_round_to_even_as_in_v8() {
        assert_eq!(number_to_string(-574.90264892578125), "-574.9026489257812");
        assert_eq!(number_to_string(2.5), "2.5");
        assert_eq!(number_to_string(100.0), "100");
        assert_eq!(number_to_string(0.1), "0.1");
        assert_eq!(number_to_string(5e-324), "5e-324");
        assert_eq!(number_to_string(1e21), "1e+21");
    }
}
