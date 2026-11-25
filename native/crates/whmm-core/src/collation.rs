//! `Intl.Collator("en").compare` for the strings the compat check and the feature builders sort (pack names, numeric ids, listener names).
//!
//! ICU root collation, tertiary strength, non-ignorable punctuation. ASCII is exact (the primary order below was
//! taken from Node's ICU and is re-verified by `test/modCompat/compatRustParity.node.test.ts`): control characters
//! are ignorable, whitespace < punctuation < symbols < digits < letters, letters compare case-insensitively first and
//! lower case sorts before upper case on the first tertiary difference. **Non-ASCII characters are approximated**:
//! they sort after every ASCII letter by code point, ignoring accents and ICU's script ordering. Pack names and ids in
//! practice are ASCII; a pack name with non-ASCII characters can order differently from Node.
use std::cmp::Ordering;

/// ASCII characters from lowest to highest primary weight (letters are lower case; upper case shares the weight).
const ORDER: &[u8] = b"\t\n\x0b\x0c\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";

const fn build_table() -> [u16; 128] {
    let mut table = [0u16; 128];
    let mut i = 0;
    while i < ORDER.len() {
        table[ORDER[i] as usize] = (i + 1) as u16;
        i += 1;
    }
    let mut c = b'A';
    while c <= b'Z' {
        table[c as usize] = table[(c + 32) as usize];
        c += 1;
    }
    table
}

const PRIMARY: [u16; 128] = build_table();

/// (primary weight, is upper case); `None` for ignorable characters.
fn weights(c: char) -> Option<(u32, bool)> {
    if c.is_ascii() {
        let p = PRIMARY[c as usize];
        if p == 0 {
            return None;
        }
        return Some((u32::from(p), c.is_ascii_uppercase()));
    }
    Some((1000 + c as u32, false))
}

pub fn compare(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let mut ia = a.chars().filter_map(weights);
    let mut ib = b.chars().filter_map(weights);
    let mut tertiary = Ordering::Equal;
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return tertiary,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some((pa, ua)), Some((pb, ub))) => {
                if pa != pb {
                    return pa.cmp(&pb);
                }
                if tertiary == Ordering::Equal && ua != ub {
                    tertiary = if ua { Ordering::Greater } else { Ordering::Less };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_icu_samples() {
        assert_eq!(compare("a", "A"), Ordering::Less);
        assert_eq!(compare("A", "a"), Ordering::Greater);
        assert_eq!(compare("aB", "Ab"), Ordering::Less);
        assert_eq!(compare("10", "9"), Ordering::Less);
        assert_eq!(compare("!a.pack", "a.pack"), Ordering::Less);
        assert_eq!(compare("_a", "-a"), Ordering::Less);
        assert_eq!(compare("1", "a"), Ordering::Less);
        assert_eq!(compare("a\u{1}", "a"), Ordering::Equal);
        assert_eq!(compare("ab", "a"), Ordering::Greater);
    }
}
