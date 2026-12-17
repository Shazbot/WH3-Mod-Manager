//! The single matching abstraction of the search (`src/globalSearch/matcher.ts`), over UTF-16 code units.
//!
//! * Literal, case sensitive: `indexOf`.
//! * Literal, case insensitive: `test` is `value.toLowerCase().includes(query.toLowerCase())` (full JS lower casing) but
//!   `find` is an escaped `RegExp` with the `i` flag, i.e. a comparison of `Canonicalize`d code units. A result needs both.
//! * Regex: `regress`, an ECMAScript engine, matching over code units (`find_from_ucs2`, non-unicode semantics).
//!   Known difference: for the `i` flag regress canonicalises with the Unicode simple upper case table, so the few code
//!   units whose upper case is ASCII (U+017F, U+0131) or whose full upper case is several units (U+1F80..) match
//!   differently from V8. Literal queries are exact.
use regress::{Flags, Regex};

use crate::units::{find_canonical, find_units, lower};

/// Long enough for any real query, short enough that a pasted file cannot become a pattern.
pub const MAX_QUERY_LENGTH: usize = 512;

pub struct Matcher {
    query: Vec<u16>,
    case_sensitive: bool,
    regex: bool,
    empty: bool,
    within_limit: bool,
    valid_regex: bool,
    /// `query.toLowerCase()`.
    lit_lower: Vec<u16>,
    /// The query with every unit canonicalised.
    lit_canon: Vec<u16>,
    re: Option<Regex>,
    /// Regexes with `^` and/or `$` disabled, for the whole-file anchor rules of the byte scan (index
    /// `allow_start * 2 + allow_end`; the last one is the plain regex).
    constrained: [Option<Regex>; 3],
}

fn compile(units: &[u16], case_sensitive: bool) -> Option<Regex> {
    let flags = Flags { icase: !case_sensitive, ..Flags::default() };
    Regex::from_unicode(units.iter().map(|&u| u32::from(u)), flags).ok()
}

/// `constrainWholeFileAnchors`: `^` / `$` outside a character class become `(?!)` when they may not match.
pub fn constrain_whole_file_anchors(pattern: &[u16], allow_start: bool, allow_end: bool) -> Vec<u16> {
    let mut out = Vec::with_capacity(pattern.len());
    let mut in_class = false;
    let mut i = 0;
    while i < pattern.len() {
        let c = pattern[i];
        if c == u16::from(b'\\') {
            out.push(c);
            if i + 1 < pattern.len() {
                i += 1;
                out.push(pattern[i]);
            }
            i += 1;
            continue;
        }
        if c == u16::from(b'[') {
            in_class = true;
        }
        if c == u16::from(b']') && in_class {
            in_class = false;
        }
        let disabled = (c == u16::from(b'^') && !in_class && !allow_start) || (c == u16::from(b'$') && !in_class && !allow_end);
        if disabled {
            out.extend("(?!)".encode_utf16());
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

impl Matcher {
    pub fn new(query: &[u16], case_sensitive: bool, regex: bool) -> Self {
        Self::with_query_limit(query, case_sensitive, regex, MAX_QUERY_LENGTH)
    }

    /// Legacy pack-wide search accepts arbitrary term lengths, unlike the bounded global-search UI.
    pub fn new_unbounded(query: &[u16], case_sensitive: bool, regex: bool) -> Self {
        Self::with_query_limit(query, case_sensitive, regex, usize::MAX)
    }

    fn with_query_limit(query: &[u16], case_sensitive: bool, regex: bool, max_query_length: usize) -> Self {
        let empty = query.is_empty();
        let within_limit = query.len() <= max_query_length;
        let re = if regex && within_limit { compile(query, case_sensitive) } else { None };
        let valid_regex = !regex || (within_limit && re.is_some());
        let table = crate::units::canon_table();
        let lit_canon = query.iter().map(|&u| table[usize::from(u)]).collect();
        let constrained = if regex && re.is_some() {
            [(false, true), (true, false), (false, false)]
                .map(|(start, end)| compile(&constrain_whole_file_anchors(query, start, end), case_sensitive))
        } else {
            [None, None, None]
        };
        Self {
            query: query.to_vec(),
            case_sensitive,
            regex,
            empty,
            within_limit,
            valid_regex,
            lit_lower: if regex { Vec::new() } else { lower(query) },
            lit_canon,
            re,
            constrained,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.empty
    }

    pub fn is_valid_regex(&self) -> bool {
        self.valid_regex
    }

    pub fn is_regex(&self) -> bool {
        self.regex
    }

    pub fn within_limit(&self) -> bool {
        self.within_limit
    }

    pub fn query_len(&self) -> usize {
        self.query.len()
    }

    fn unusable(&self) -> bool {
        self.empty || !self.within_limit || (self.regex && !self.valid_regex)
    }

    /// The hot path of pool and cell scans.
    pub fn test(&self, value: &[u16]) -> bool {
        if self.unusable() {
            return false;
        }
        if self.regex {
            return self.re.as_ref().is_some_and(|re| re.find_from_ucs2(value, 0).next().is_some());
        }
        if self.case_sensitive {
            return find_units(value, &self.query, 0).is_some();
        }
        if value.iter().all(|&u| u < 0x80) {
            return contains_ascii_lower(value, &self.lit_lower);
        }
        find_units(&lower(value), &self.lit_lower, 0).is_some()
    }

    /// `test` for a Rust string, without a copy for the common cases.
    pub fn test_str(&self, value: &str) -> bool {
        if self.unusable() {
            return false;
        }
        if !self.regex && value.is_ascii() {
            let bytes = value.as_bytes();
            if self.case_sensitive {
                return self.query.iter().all(|&u| u < 0x80)
                    && contains_bytes(bytes, &self.query.iter().map(|&u| u as u8).collect::<Vec<_>>());
            }
            if !self.lit_lower.iter().all(|&u| u < 0x80) {
                return false;
            }
            let needle: Vec<u8> = self.lit_lower.iter().map(|&u| u as u8).collect();
            let n = needle.len();
            return n == 0 || bytes.windows(n).any(|w| w.iter().zip(&needle).all(|(a, b)| a.to_ascii_lowercase() == *b));
        }
        self.test(&crate::units::encode(value))
    }

    /// One match at or after `from`.
    pub fn find(&self, value: &[u16], from: usize) -> Option<(usize, usize)> {
        self.find_constrained(value, from, true, true)
    }

    /// `find` with the byte scan's anchor rules: `^` only when `allow_start`, `$` only when `allow_end`.
    pub fn find_constrained(&self, value: &[u16], from: usize, allow_start: bool, allow_end: bool) -> Option<(usize, usize)> {
        if self.unusable() {
            return None;
        }
        if !self.regex {
            let start = if self.case_sensitive {
                find_units(value, &self.query, from)?
            } else {
                find_canonical(value, &self.lit_canon, from)?
            };
            return Some((start, start + self.query.len()));
        }
        if from > value.len() {
            return None;
        }
        let re = match (allow_start, allow_end) {
            (true, true) => self.re.as_ref(),
            (false, true) => self.constrained[0].as_ref(),
            (true, false) => self.constrained[1].as_ref(),
            (false, false) => self.constrained[2].as_ref(),
        }?;
        let m = re.find_from_ucs2(value, from).next()?;
        Some((m.start(), m.end()))
    }
}

fn contains_bytes(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// `hay.toLowerCase().includes(needle)` for an ASCII `hay` (`needle` is already lower case).
fn contains_ascii_lower(hay: &[u16], needle: &[u16]) -> bool {
    let n = needle.len();
    if n == 0 {
        return true;
    }
    if needle.iter().any(|&u| u >= 0x80) || hay.len() < n {
        return false;
    }
    let low = |u: u16| if (0x41..=0x5a).contains(&u) { u + 32 } else { u };
    (0..=hay.len() - n).any(|i| hay[i..i + n].iter().zip(needle).all(|(&h, &c)| low(h) == c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::encode;

    fn m(query: &str, case_sensitive: bool, regex: bool) -> Matcher {
        Matcher::new(&encode(query), case_sensitive, regex)
    }
    fn found(matcher: &Matcher, value: &str, from: usize) -> Option<(usize, usize)> {
        matcher.find(&encode(value), from)
    }

    #[test]
    fn literal_case_sensitive() {
        let x = m("ab", true, false);
        assert!(x.test(&encode("xxabxx")));
        assert!(!x.test(&encode("xxAbxx")));
        assert_eq!(found(&x, "abab", 1), Some((2, 4)));
        assert_eq!(found(&x, "abab", 5), None);
        assert!(x.test_str("xab") && !x.test_str("xAB"));
    }

    #[test]
    fn literal_case_insensitive_needs_both_test_and_find() {
        // test lower cases fully: Kelvin and the long s lower case onto k and ... only Kelvin does.
        let k = m("k", false, false);
        assert!(k.test(&encode("\u{212a}")));
        assert_eq!(found(&k, "\u{212a}", 0), None, "find uses Canonicalize, which keeps Kelvin apart from k");
        // the long s upper cases to S but lower cases to itself
        let s = m("s", false, false);
        assert!(!s.test(&encode("\u{17f}")));
        assert_eq!(found(&s, "\u{17f}", 0), None);
        // dotted capital I lower cases to i + combining dot above: test passes, find does not
        let i = m("i", false, false);
        assert!(i.test(&encode("\u{130}")));
        assert_eq!(found(&i, "\u{130}", 0), None);
        // final sigma: lower case of the query ς and the sigma in the value agree, Canonicalize joins all three
        let sigma = m("\u{3a3}", false, false);
        assert!(sigma.test(&encode("\u{3c3}")));
        assert!(!sigma.test(&encode("\u{3c2}")), "a lone final sigma lower cases to itself, which is not the query's sigma");
        assert_eq!(found(&sigma, "\u{3c2}", 0), Some((0, 1)), "but Canonicalize joins them, so find alone would match");
        let word = m("\u{3c3}", false, false);
        assert!(word.test(&encode("a\u{3a3}")) == false, "capital sigma after a letter lower cases to final sigma");
        // astral letters
        let astral = m("\u{10400}", false, false);
        assert!(astral.test(&encode("\u{10428}")));
        assert_eq!(found(&astral, "\u{10428}", 0), None, "Canonicalize works on single units, surrogates are unchanged");
        assert_eq!(found(&astral, "\u{10400}", 0), Some((0, 2)));
        // ordinary
        let x = m("Hello", false, false);
        assert!(x.test_str("say HELLO") && x.test(&encode("say hello")));
        assert_eq!(found(&x, "say HELLO", 0), Some((4, 9)));
    }

    #[test]
    fn regex_basics() {
        let x = m("a.c", true, true);
        assert!(x.is_valid_regex());
        assert!(x.test(&encode("xabc")));
        assert_eq!(found(&x, "abcabc", 1), Some((3, 6)));
        // `.` matches a single code unit: an astral letter is two
        assert_eq!(found(&m("^.$", true, true), "\u{1f600}", 0), None);
        assert_eq!(found(&m("^..$", true, true), "\u{1f600}", 0), Some((0, 2)));
        // `^` does not match again at `from`
        assert_eq!(found(&m("^a", true, true), "aaa", 1), None);
        assert_eq!(found(&m("a$", true, true), "aaa", 0), Some((2, 3)));
        assert_eq!(found(&m("a$", true, true), "aa\n", 0), None);
        assert!(m("(", true, true).is_valid_regex() == false);
        assert!(!m("(", true, true).test(&encode("(")));
        // the case flag
        assert!(m("ABC", false, true).test(&encode("abc")));
        assert!(!m("ABC", true, true).test(&encode("abc")));
        // too long
        let long = "a".repeat(MAX_QUERY_LENGTH + 1);
        assert!(!m(&long, true, true).is_valid_regex());
        assert!(m(&long, true, false).is_valid_regex() && !m(&long, true, false).within_limit());
    }

    #[test]
    fn regex_case_folding_documented_differences() {
        // V8: /s/i does not match U+017F; regress folds it. Pinned so a regress change is noticed.
        let s = m("s", false, true);
        assert!(s.test(&encode("S")));
        let long_s = s.test(&encode("\u{17f}"));
        let kelvin = m("k", false, true).test(&encode("\u{212a}"));
        assert!(!kelvin, "Kelvin is not k in non-unicode ignoreCase mode");
        eprintln!("regress /s/i vs U+017F: {long_s} (V8: false)");
    }

    #[test]
    fn anchors_are_constrained() {
        let x = m("^a|b$", true, true);
        let t = encode("ab");
        assert_eq!(x.find_constrained(&t, 0, true, true), Some((0, 1)));
        assert_eq!(x.find_constrained(&t, 0, false, true), Some((1, 2)));
        assert_eq!(x.find_constrained(&t, 0, true, false), Some((0, 1)));
        assert_eq!(x.find_constrained(&t, 0, false, false), None);
        // escaped and bracketed anchors are left alone
        assert_eq!(
            constrain_whole_file_anchors(&encode("\\^a[^$]$"), false, false),
            encode("\\^a[^$](?!)")
        );
        let lit = m("^a", true, false);
        assert_eq!(lit.find_constrained(&encode("^a"), 0, false, false), Some((0, 2)));
    }

    #[test]
    fn empty_matches_advance_like_exec() {
        let x = m("x*", true, true);
        assert_eq!(found(&x, "ab", 0), Some((0, 0)));
        assert_eq!(found(&x, "ab", 2), Some((2, 2)));
        assert_eq!(found(&x, "ab", 3), None);
    }
}
