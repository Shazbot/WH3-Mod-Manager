//! Small readers over the validated manifest `Json`, with the JavaScript reading of a missing or mistyped field.
use whmm_core::json::{Json, JsonObject};

pub(crate) fn get<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
    value.get(key)
}

pub(crate) fn has(value: &Json, key: &str) -> bool {
    value.as_obj().is_some_and(|object| object.contains_key(key))
}

pub(crate) fn text<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Json::as_str)
}

pub(crate) fn number(value: &Json, key: &str) -> Option<f64> {
    match value.get(key) {
        Some(Json::Num(number)) => Some(*number),
        _ => None,
    }
}

pub(crate) fn array<'a>(value: &'a Json, key: &str) -> &'a [Json] {
    value.get(key).and_then(Json::as_arr).map_or(&[], Vec::as_slice)
}

pub(crate) fn object<'a>(value: &'a Json, key: &str) -> Option<&'a JsonObject> {
    value.get(key).and_then(Json::as_obj)
}

/// `String(value)` / a template-literal substitution (`undefined` for a missing field).
pub(crate) fn js_string(value: Option<&Json>) -> String {
    value.map_or_else(|| "undefined".to_string(), Json::to_js_string)
}

/// `Buffer.from(text, "hex")`: stops at the first pair that is not two hex digits; an odd trailing digit is dropped.
#[allow(clippy::chunks_exact_to_as_chunks)]
pub(crate) fn hex_bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().chunks_exact(2) {
        let digit = |byte: u8| (byte as char).to_digit(16);
        match (digit(pair[0]), digit(pair[1])) {
            (Some(high), Some(low)) => out.push((high * 16 + low) as u8),
            _ => break,
        }
    }
    out
}

/// `Buffer.from(text, "ascii")` (an alias of latin1 when writing): the low byte of every UTF-16 code unit.
pub(crate) fn latin1_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().map(|unit| (unit & 0xff) as u8).collect()
}

/// `normalizePackFilePathKey`: `/` to `\`, runs of `\` collapsed, leading `\` dropped, trimmed (JS whitespace), lower-cased.
pub(crate) fn pack_file_key(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut previous_separator = false;
    for ch in value.chars() {
        let separator = ch == '/' || ch == '\\';
        if separator {
            if !previous_separator {
                text.push('\\');
            }
        } else {
            text.push(ch);
        }
        previous_separator = separator;
    }
    let text = text.trim_start_matches('\\');
    whmm_core::js::lower(js_trim(text))
}

/// `String.prototype.trim`.
pub(crate) fn js_trim(text: &str) -> &str {
    let is_space = |ch: char| ch.len_utf16() == 1 && whmm_core::js::is_js_whitespace(ch as u16);
    text.trim_matches(is_space)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_stops_at_the_first_bad_pair_and_drops_an_odd_digit() {
        assert_eq!(hex_bytes("0aFF"), vec![0x0a, 0xff]);
        assert_eq!(hex_bytes("abc"), vec![0xab]);
        assert_eq!(hex_bytes("ab zz cd"), vec![0xab]);
        assert_eq!(hex_bytes("abzzcd"), vec![0xab]);
        assert!(hex_bytes("").is_empty());
    }

    #[test]
    fn ascii_writes_the_low_byte_of_each_code_unit() {
        assert_eq!(latin1_bytes("aZ"), vec![0x61, 0x5a]);
        assert_eq!(latin1_bytes("\u{e9}\u{141}"), vec![0xe9, 0x41]);
        assert_eq!(latin1_bytes("\u{1f600}"), vec![0x3d, 0x00]);
    }

    #[test]
    fn pack_keys_collapse_separators_and_lower_case() {
        assert_eq!(pack_file_key("//A/b\\\\C.TXT"), "a\\b\\c.txt");
        assert_eq!(pack_file_key(" \u{feff}x/Y "), "x\\y");
        // the dotted capital I lower-cases to two code points
        assert_eq!(pack_file_key("\u{130}"), "i\u{307}");
    }
}
