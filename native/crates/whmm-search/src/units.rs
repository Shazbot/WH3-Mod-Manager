//! UTF-16 code unit helpers: JavaScript strings are sequences of `u16`, so every offset, length and comparison of the
//! search is done on them.
use std::sync::OnceLock;

use whmm_core::search_prefilter::canonicalize_unit;
use whmm_core::vanilla_pack_index::lower_units;

/// `String.prototype.toLowerCase` over code units (lone surrogates pass through, final sigma follows the spec).
pub fn lower(units: &[u16]) -> Vec<u16> {
    lower_units(units)
}

pub fn encode(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A string for JSON: lone surrogates cannot cross, they become U+FFFD (one unit, so offsets stay valid).
pub fn to_string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Index of the first occurrence of `needle` in `hay` at or after `from`. `needle` must not be empty.
pub fn find_units(hay: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    let n = needle.len();
    if n == 0 || from > hay.len() || hay.len() - from < n {
        return None;
    }
    let first = needle[0];
    let last_start = hay.len() - n;
    let mut i = from;
    while i <= last_start {
        let p = hay[i..=last_start].iter().position(|&u| u == first)?;
        i += p;
        if hay[i..i + n] == *needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The non-unicode `Canonicalize` of every code unit.
pub fn canon_table() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| (0..=u16::MAX).map(canonicalize_unit).collect())
}

/// First position at or after `from` where `hay` equals `needle` after canonicalising both (`needle` is already
/// canonical). This is what an escaped literal in a `RegExp` with the `i` flag matches.
pub fn find_canonical(hay: &[u16], needle_canon: &[u16], from: usize) -> Option<usize> {
    let n = needle_canon.len();
    if n == 0 || from > hay.len() || hay.len() - from < n {
        return None;
    }
    let table = canon_table();
    let first = needle_canon[0];
    let last_start = hay.len() - n;
    let mut i = from;
    while i <= last_start {
        let p = hay[i..=last_start].iter().position(|&u| table[usize::from(u)] == first)?;
        i += p;
        if hay[i..i + n].iter().zip(needle_canon).all(|(&h, &c)| table[usize::from(h)] == c) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `Buffer#toString("utf8")` as code units (WHATWG lossy decoding, a BOM is kept as U+FEFF).
pub fn utf8_lossy(buf: &[u8]) -> Vec<u16> {
    String::from_utf8_lossy(buf).encode_utf16().collect()
}

/// `Buffer#toString("utf16le")`: raw units, an odd trailing byte dropped, lone surrogates kept.
pub fn utf16le(buf: &[u8]) -> Vec<u16> {
    buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// `decodePackedTextBuffer`: `FF FE` means UTF-16LE of the rest, anything else lossy UTF-8.
pub fn decode_packed_text(buf: &[u8]) -> Vec<u16> {
    if buf.len() >= 2 && buf[0] == 0xff && buf[1] == 0xfe {
        utf16le(&buf[2..])
    } else {
        utf8_lossy(buf)
    }
}

/// `Buffer.byteLength(units, "utf8")`: a lone surrogate is encoded as U+FFFD (3 bytes).
pub fn utf8_byte_len(units: &[u16]) -> usize {
    let mut total = 0;
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        total += match u {
            0..=0x7f => 1,
            0x80..=0x7ff => 2,
            0xd800..=0xdbff if i + 1 < units.len() && (0xdc00..=0xdfff).contains(&units[i + 1]) => {
                i += 1;
                4
            }
            _ => 3,
        };
        i += 1;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find() {
        let h = encode("abcabc");
        assert_eq!(find_units(&h, &encode("bc"), 0), Some(1));
        assert_eq!(find_units(&h, &encode("bc"), 2), Some(4));
        assert_eq!(find_units(&h, &encode("bc"), 5), None);
        assert_eq!(find_units(&h, &encode("abcabcd"), 0), None);
        assert_eq!(find_units(&h, &encode("c"), 7), None);
    }

    #[test]
    fn canonical_traps() {
        let canon = |s: &str| encode(s).iter().map(|&u| canon_table()[usize::from(u)]).collect::<Vec<_>>();
        // Non-unicode Canonicalize: a non-ASCII unit never maps onto ASCII, so long s and dotless i stay apart.
        assert_eq!(find_canonical(&encode("\u{17f}S"), &canon("s"), 0), Some(1));
        assert_eq!(find_canonical(&encode("\u{131}I"), &canon("i"), 0), Some(1));
        // Kelvin is already an upper case letter and is not k.
        assert_eq!(find_canonical(&encode("\u{212a}K"), &canon("k"), 0), Some(1));
        // Sigma and final sigma share an upper case.
        assert_eq!(find_canonical(&encode("\u{3c2}"), &canon("\u{3c3}"), 0), Some(0));
        // sharp s has a multi unit upper case, so it stays as is.
        assert_eq!(find_canonical(&encode("\u{1e9e}\u{df}"), &canon("\u{df}"), 0), Some(1));
        // surrogate halves are compared as they are.
        assert_eq!(find_canonical(&encode("a\u{1f600}"), &canon("\u{1f600}"), 0), Some(1));
    }

    #[test]
    fn lowering_matches_js() {
        assert_eq!(to_string(&lower(&encode("\u{130}"))), "i\u{307}");
        assert_eq!(to_string(&lower(&encode("A\u{3a3}"))), "a\u{3c2}");
        assert_eq!(to_string(&lower(&encode("\u{3a3}"))), "\u{3c3}");
        assert_eq!(to_string(&lower(&encode("\u{212a}"))), "k");
        // a lone surrogate ends the final sigma context
        let mut v = encode("A");
        v.push(0xd800);
        v.push(0x3a3);
        assert_eq!(lower(&v), vec![0x61, 0xd800, 0x3c3]);
    }

    #[test]
    fn byte_len() {
        assert_eq!(utf8_byte_len(&encode("a\u{e9}\u{20ac}\u{1f600}")), 1 + 2 + 3 + 4);
        assert_eq!(utf8_byte_len(&[0xd800]), 3);
        assert_eq!(utf8_byte_len(&[0xdc00, 0xd800]), 6);
    }

    #[test]
    fn decoding() {
        assert_eq!(decode_packed_text(&[0xff, 0xfe, 0x61, 0x00, 0x62]), vec![0x61]);
        assert_eq!(decode_packed_text(&[0xef, 0xbb, 0xbf, 0x61]), vec![0xfeff, 0x61]);
        assert_eq!(decode_packed_text(&[0x61, 0xff, 0x62]), vec![0x61, 0xfffd, 0x62]);
        assert_eq!(decode_packed_text(&[0xff]), vec![0xfffd]);
    }
}
