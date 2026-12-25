//! JavaScript whitespace: the set `String.prototype.trim` and the `\s` class use.

/// The ECMAScript WhiteSpace and LineTerminator set on one UTF-16 code unit: U+FEFF is in, U+0085 and U+180E are not.
#[inline]
pub fn is_js_whitespace(c: u16) -> bool {
    matches!(
        c,
        0x09 | 0x0a | 0x0b | 0x0c | 0x0d | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff
    )
}

/// The same set on a `char`; an astral character is never whitespace.
#[inline]
pub fn is_js_whitespace_char(c: char) -> bool {
    u16::try_from(u32::from(c)).is_ok_and(is_js_whitespace)
}

/// `String.prototype.trim`.
#[inline]
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace_char)
}

/// `String.prototype.trim` on UTF-16 code units; lone surrogates stay.
#[inline]
pub fn js_trim_units(units: &[u16]) -> &[u16] {
    js_trim_end_units(js_trim_start_units(units))
}

/// `String.prototype.trimStart` on UTF-16 code units.
#[inline]
pub fn js_trim_start_units(units: &[u16]) -> &[u16] {
    let start = units.iter().position(|&unit| !is_js_whitespace(unit)).unwrap_or(units.len());
    &units[start..]
}

/// `String.prototype.trimEnd` on UTF-16 code units.
#[inline]
pub fn js_trim_end_units(units: &[u16]) -> &[u16] {
    let end = units.iter().rposition(|&unit| !is_js_whitespace(unit)).map_or(0, |last| last + 1);
    &units[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_edges() {
        assert_eq!(js_trim("\u{FEFF}\u{2028} a b\u{A0}\u{3000}"), "a b");
        assert_eq!(js_trim("\u{85}a\u{180E}"), "\u{85}a\u{180E}");
        assert_eq!(js_trim("\u{200B}a\u{200B}"), "\u{200B}a\u{200B}");
        // U+12000 has the low 16 bits of U+2000.
        assert_eq!(js_trim("\u{12000}a\u{12000}"), "\u{12000}a\u{12000}");
        assert!(!is_js_whitespace_char('\u{12000}'));
        assert_eq!(js_trim(""), "");
        assert_eq!(js_trim(" \t\r\n"), "");
    }

    #[test]
    fn trim_units_edges() {
        assert_eq!(js_trim_units(&[0xfeff, 0xd800, 0x20, 0xdc00, 0x2028]), [0xd800, 0x20, 0xdc00]);
        assert_eq!(js_trim_units(&[0x85, 0x180e]), [0x85, 0x180e]);
        assert_eq!(js_trim_start_units(&[0x20, 0x61, 0x20]), [0x61, 0x20]);
        assert_eq!(js_trim_end_units(&[0x20, 0x61, 0x20]), [0x20, 0x61]);
        assert_eq!(js_trim_units(&[0x20, 0x20]), [0u16; 0]);
        assert_eq!(js_trim_units(&[]), [0u16; 0]);
    }
}
