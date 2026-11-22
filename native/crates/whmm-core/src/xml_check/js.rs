//! JavaScript string helpers on UTF-16 code units.

/// `\s` and `String.prototype.trim` whitespace (WhiteSpace + LineTerminator).
pub fn is_space(u: u16) -> bool {
    matches!(u, 0x09..=0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

pub fn trim(s: &[u16]) -> &[u16] {
    trim_end(trim_start(s))
}

pub fn trim_start(s: &[u16]) -> &[u16] {
    let n = s.iter().take_while(|&&u| is_space(u)).count();
    &s[n..]
}

pub fn trim_end(s: &[u16]) -> &[u16] {
    let n = s.iter().rev().take_while(|&&u| is_space(u)).count();
    &s[..s.len() - n]
}

/// `data[i]`, with `None` for undefined.
#[inline]
pub fn at(d: &[u16], i: usize) -> Option<u16> {
    d.get(i).copied()
}

#[inline]
pub fn is(d: &[u16], i: usize, c: char) -> bool {
    d.get(i).copied() == Some(c as u16)
}

pub fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `String.prototype.substring` (clamps, swaps when start > end).
pub fn substring(d: &[u16], a: usize, b: usize) -> &[u16] {
    let (a, b) = (a.min(d.len()), b.min(d.len()));
    if a <= b {
        &d[a..b]
    } else {
        &d[b..a]
    }
}

/// `indexOf(needle, from)`.
pub fn index_of(d: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if from > d.len() || needle.len() > d.len() - from {
        return None;
    }
    (from..=d.len() - needle.len()).find(|&p| &d[p..p + needle.len()] == needle)
}

pub fn starts_with_at(d: &[u16], needle: &str, i: usize) -> bool {
    needle.encode_utf16().enumerate().all(|(j, c)| d.get(i + j).copied() == Some(c))
}

fn name_start(c: u16) -> bool {
    matches!(c,
        0x3A | 0x41..=0x5A | 0x5F | 0x61..=0x7A | 0xC0..=0xD6 | 0xD8..=0xF6 | 0xF8..=0x2FF | 0x370..=0x37D
        | 0x37F..=0x1FFF | 0x200C..=0x200D | 0x2070..=0x218F | 0x2C00..=0x2FEF | 0x3001..=0xD7FF
        | 0xF900..=0xFDCF | 0xFDF0..=0xFFFD)
}

fn name_char(c: u16) -> bool {
    name_start(c) || matches!(c, 0x2D | 0x2E | 0x30..=0x39 | 0xB7 | 0x300..=0x36F | 0x203F..=0x2040)
}

/// `util.isName`.
pub fn is_name(s: &[u16]) -> bool {
    match s.split_first() {
        Some((&f, rest)) => name_start(f) && rest.iter().all(|&c| name_char(c)),
        None => false,
    }
}

/// Number of non-overlapping `&...;` style matches is computed by callers; this is `\w`.
pub fn is_word(c: u16) -> bool {
    matches!(c, 0x30..=0x39 | 0x41..=0x5A | 0x5F | 0x61..=0x7A)
}

/// 1-based line and column like `getLineNumberForPosition` (split on `\r?\n`, UTF-16 units).
pub fn line_col(d: &[u16], index: usize) -> (u32, u32) {
    let s = &d[..index.min(d.len())];
    let nl = s.iter().filter(|&&c| c == 0x0A).count();
    let last_start = s.iter().rposition(|&c| c == 0x0A).map(|p| p + 1).unwrap_or(0);
    (nl as u32 + 1, (s.len() - last_start) as u32 + 1)
}

/// `str.toUpperCase()` (full case mapping; lone surrogates unchanged).
pub fn to_upper(s: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
    for r in char::decode_utf16(s.iter().copied()) {
        match r {
            Ok(c) => {
                let mut buf = [0u16; 2];
                for up in c.to_uppercase() {
                    out.extend_from_slice(up.encode_utf16(&mut buf));
                }
            }
            Err(e) => out.push(e.unpaired_surrogate()),
        }
    }
    out
}

/// `JSON.stringify(string)` for a code unit string.
pub fn json_string(s: &[u16], out: &mut Vec<u16>) {
    out.push(b'"' as u16);
    let hex = |out: &mut Vec<u16>, c: u16| {
        out.extend("\\u".encode_utf16());
        for sh in [12, 8, 4, 0] {
            out.push(char::from_digit(((c >> sh) & 0xF) as u32, 16).unwrap() as u16);
        }
    };
    let mut k = 0;
    while k < s.len() {
        let c = s[k];
        match c {
            0x22 => out.extend("\\\"".encode_utf16()),
            0x5C => out.extend("\\\\".encode_utf16()),
            0x08 => out.extend("\\b".encode_utf16()),
            0x0C => out.extend("\\f".encode_utf16()),
            0x0A => out.extend("\\n".encode_utf16()),
            0x0D => out.extend("\\r".encode_utf16()),
            0x09 => out.extend("\\t".encode_utf16()),
            0..=0x1F => hex(out, c),
            0xD800..=0xDBFF if matches!(s.get(k + 1), Some(0xDC00..=0xDFFF)) => {
                out.push(c);
                out.push(s[k + 1]);
                k += 1;
            }
            0xD800..=0xDFFF => hex(out, c),
            _ => out.push(c),
        }
        k += 1;
    }
    out.push(b'"' as u16);
}
