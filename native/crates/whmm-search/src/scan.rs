//! Text and byte scanners (`textScan.ts`, `byteScan.ts`): bounded, editor friendly matches with excerpts.
use std::collections::HashSet;

use crate::matcher::Matcher;
use crate::units::{decode_packed_text, to_string, utf16le, utf8_byte_len, utf8_lossy};

pub const MAX_EXCERPT_LENGTH: i64 = 240;
pub const DEFAULT_CHUNK_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_OVERLAP_BYTES: usize = 64 * 1024;
const ELLIPSIS: u16 = 0x2026;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    pub text: Vec<u16>,
    pub start: i64,
    pub end: i64,
}

fn slice_clamped(value: &[u16], start: i64, end: i64) -> &[u16] {
    let len = value.len() as i64;
    let start = start.clamp(0, len);
    let end = end.clamp(0, len);
    if end <= start {
        &[]
    } else {
        &value[start as usize..end as usize]
    }
}

/// `makeMatchExcerpt`: a bounded excerpt that keeps the complete match visible.
pub fn make_match_excerpt(value: &[u16], match_start: i64, match_end: i64, max_length: i64) -> Excerpt {
    let len = value.len() as i64;
    if len <= max_length {
        return Excerpt { text: value.to_vec(), start: match_start, end: match_end };
    }
    let match_length = (match_end - match_start).max(0);
    let room = (max_length - match_length).max(0);
    let mut start = (match_start - room / 2).max(0);
    let mut end = len.min(start + max_length);
    if end - start < max_length {
        start = (end - max_length).max(0);
    }
    // A pathological regex can match more than the requested excerpt: return the match rather than half of it.
    if match_length > max_length {
        start = match_start;
        end = match_end;
    }
    let prefix = start > 0;
    let suffix = end < len;
    let mut text = Vec::new();
    if prefix {
        text.push(ELLIPSIS);
    }
    text.extend_from_slice(slice_clamped(value, start, end));
    if suffix {
        text.push(ELLIPSIS);
    }
    let shift = i64::from(prefix);
    Excerpt { text, start: shift + match_start - start, end: shift + match_end - start }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    pub line: u32,
    pub column: u32,
    pub offset: u32,
    pub excerpt: String,
    pub match_start_in_excerpt: i32,
    pub match_end_in_excerpt: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan<T> {
    pub matches: Vec<T>,
    /// A further match exists beyond the cap.
    pub truncated: bool,
}

impl<T> Default for Scan<T> {
    fn default() -> Self {
        Self { matches: Vec::new(), truncated: false }
    }
}

fn find_line_end(text: &[u16], line_start: usize) -> usize {
    let mut end = line_start;
    while end < text.len() && text[end] != 0x0d && text[end] != 0x0a {
        end += 1;
    }
    end
}

/// A highlight can start before its excerpt when a match begins on the previous line break (an empty regex match).
fn clamp_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `scanTextForMatches`. `max_matches` follows JS number semantics (`<= 0` finds nothing, infinity is unbounded).
pub fn scan_text(text: &[u16], matcher: &Matcher, max_matches: f64, max_excerpt: i64) -> Scan<TextMatch> {
    let found = scan_text_units(text, matcher, max_matches, max_excerpt);
    Scan {
        matches: found
            .matches
            .into_iter()
            .map(|(mut found, excerpt)| {
                found.excerpt = to_string(&excerpt);
                found
            })
            .collect(),
        truncated: found.truncated,
    }
}

/// [`scan_text`] with each excerpt as UTF-16, which keeps a surrogate pair the excerpt cuts in half; the `excerpt`
/// field of the match is left empty.
pub fn scan_text_units(
    text: &[u16],
    matcher: &Matcher,
    max_matches: f64,
    max_excerpt: i64,
) -> Scan<(TextMatch, Vec<u16>)> {
    let mut out = Scan::default();
    if matcher.is_empty() || !matcher.is_valid_regex() || max_matches <= 0.0 || max_matches.is_nan() {
        return out;
    }
    // A BOM is not content in an editor: line and column accounting start after it.
    let first_content = usize::from(text.first() == Some(&0xfeff));
    let mut line_start = first_content;
    let mut line_number: u32 = 1;
    let mut line_end = find_line_end(text, line_start);
    let mut from = first_content;
    while from <= text.len() {
        let Some((start, end)) = matcher.find(text, from) else { break };
        while start > line_end {
            let newline = if text.get(line_end) == Some(&0x0d) && text.get(line_end + 1) == Some(&0x0a) { 2 } else { 1 };
            line_start = line_end + newline;
            line_number += 1;
            line_end = find_line_end(text, line_start);
        }
        let excerpt = make_match_excerpt(
            &text[line_start.min(text.len())..line_end.min(text.len())],
            start as i64 - line_start as i64,
            end as i64 - line_start as i64,
            max_excerpt,
        );
        out.matches.push((TextMatch {
            line: line_number,
            column: (start as i64 - line_start as i64 + 1).max(0) as u32,
            offset: start as u32,
            excerpt: String::new(),
            match_start_in_excerpt: clamp_i32(excerpt.start),
            match_end_in_excerpt: clamp_i32(excerpt.end),
        }, excerpt.text));
        let next_from = end.max(start + 1);
        if out.matches.len() as f64 >= max_matches {
            out.truncated = matcher.find(text, next_from).is_some();
            break;
        }
        from = next_from;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ByteEncoding {
    Utf8,
    Utf16le,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteMatch {
    pub offset: u32,
    pub encoding: ByteEncoding,
    pub excerpt: String,
    pub match_start_in_excerpt: i32,
    pub match_end_in_excerpt: i32,
}

/// Moves a window start off a UTF-8 continuation byte (at most four positions, like the TypeScript).
fn align_to_utf8_boundary(buffer: &[u8], start: usize) -> usize {
    let limit = buffer.len().min(start + 4);
    let mut aligned = start;
    while aligned < limit && (buffer[aligned] & 0xc0) == 0x80 {
        aligned += 1;
    }
    aligned
}

/// Byte offset of a string index, resolved forward from the previous call.
struct Utf8Cursor {
    last_index: usize,
    last_byte: usize,
}

impl Utf8Cursor {
    fn at(&mut self, value: &[u16], index: usize) -> usize {
        if index < self.last_index {
            self.last_index = 0;
            self.last_byte = 0;
        }
        self.last_byte += utf8_byte_len(&value[self.last_index..index]);
        self.last_index = index;
        self.last_byte
    }
}

/// `forEachDecodedMatch`: every match of the matcher over a decoded window, JS `exec` loop semantics (an empty match
/// advances `lastIndex` by one). `visit` returns false to stop.
fn for_each_decoded_match(
    value: &[u16],
    matcher: &Matcher,
    allow_start: bool,
    allow_end: bool,
    mut visit: impl FnMut(usize, usize) -> bool,
) {
    if !matcher.is_valid_regex() || matcher.is_empty() {
        return;
    }
    let mut position = 0;
    while position <= value.len() {
        let Some((start, end)) = matcher.find_constrained(value, position, allow_start, allow_end) else { break };
        if !visit(start, end) {
            return;
        }
        position = if end == start { end + 1 } else { end };
    }
}

/// `scanBytesForMatches`: the two text decodings of a binary payload over overlapping windows.
pub fn scan_bytes(
    buffer: &[u8],
    matcher: &Matcher,
    max_matches: f64,
    max_excerpt: i64,
    chunk_bytes: usize,
    overlap_bytes: usize,
) -> Scan<ByteMatch> {
    let mut out = Scan::default();
    if matcher.is_empty() || !matcher.is_valid_regex() || max_matches <= 0.0 || max_matches.is_nan() || buffer.is_empty() {
        return out;
    }
    let mut seen: HashSet<(ByteEncoding, u64, usize)> = HashSet::new();
    let safe_chunk = chunk_bytes.max(1);
    let safe_overlap = overlap_bytes.min(safe_chunk);
    let truncated = std::cell::Cell::new(false);

    let mut add_matches = |decoded: &[u16], encoding: ByteEncoding, window_start: usize, alignment: usize, first: bool, last: bool| -> bool {
        let mut cursor = Utf8Cursor { last_index: 0, last_byte: 0 };
        for_each_decoded_match(decoded, matcher, first && alignment == 0, last, |start, end| {
            let offset = match encoding {
                ByteEncoding::Utf8 => window_start + cursor.at(decoded, start),
                ByteEncoding::Utf16le => window_start + alignment + start * 2,
            };
            if !seen.insert((encoding, offset as u64, end - start)) {
                return true;
            }
            // `truncated` means "a further match exists", not "the cap was reached".
            if out.matches.len() as f64 >= max_matches {
                truncated.set(true);
                return false;
            }
            let excerpt = make_match_excerpt(decoded, start as i64, end as i64, max_excerpt);
            out.matches.push(ByteMatch {
                offset: offset as u32,
                encoding,
                excerpt: to_string(&excerpt.text),
                match_start_in_excerpt: clamp_i32(excerpt.start),
                match_end_in_excerpt: clamp_i32(excerpt.end),
            });
            true
        });
        !truncated.get()
    };

    let mut base_start = 0;
    while base_start < buffer.len() && !truncated.get() {
        let window_start = base_start.saturating_sub(safe_overlap);
        let window_end = buffer.len().min(base_start + safe_chunk);
        let is_first = base_start == 0;
        let is_last = window_end == buffer.len();
        let window = &buffer[window_start..window_end];

        let utf8_start = align_to_utf8_boundary(buffer, window_start);
        let utf8_window = if utf8_start == window_start { window } else { &buffer[utf8_start.min(window_end)..window_end] };
        if !add_matches(&utf8_lossy(utf8_window), ByteEncoding::Utf8, utf8_start, 0, is_first && utf8_start == 0, is_last) {
            break;
        }
        if !add_matches(&utf16le(window), ByteEncoding::Utf16le, window_start, 0, is_first, is_last) {
            break;
        }
        if window.len() > 1 && !add_matches(&utf16le(&window[1..]), ByteEncoding::Utf16le, window_start, 1, is_first, is_last) {
            break;
        }
        base_start += safe_chunk;
    }
    out.truncated = truncated.get();
    out
}

/// `scanTextForMatches(decodePackedTextBuffer(buffer))`.
pub fn scan_packed_text(buffer: &[u8], matcher: &Matcher, max_matches: f64) -> Scan<TextMatch> {
    scan_text(&decode_packed_text(buffer), matcher, max_matches, MAX_EXCERPT_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::encode;

    fn lit(q: &str, cs: bool) -> Matcher {
        Matcher::new(&encode(q), cs, false)
    }
    fn rx(q: &str, cs: bool) -> Matcher {
        Matcher::new(&encode(q), cs, true)
    }
    fn txt(e: &Excerpt) -> String {
        to_string(&e.text)
    }

    #[test]
    fn excerpt_short_value_is_untouched() {
        let v = encode("hello world");
        let e = make_match_excerpt(&v, 6, 11, 240);
        assert_eq!((txt(&e), e.start, e.end), ("hello world".into(), 6, 11));
        // a match that runs past the line (a regex matching a newline) keeps its unclamped end
        let e = make_match_excerpt(&v, 6, 20, 240);
        assert_eq!((e.start, e.end), (6, 20));
    }

    #[test]
    fn excerpt_long_value_is_centred_and_marked() {
        let v = encode(&format!("{}NEEDLE{}", "a".repeat(500), "b".repeat(500)));
        let e = make_match_excerpt(&v, 500, 506, 240);
        let t = txt(&e);
        assert!(t.starts_with('\u{2026}') && t.ends_with('\u{2026}'));
        assert_eq!(t.chars().count(), 242);
        assert_eq!(&t.chars().skip(e.start as usize).take(6).collect::<String>(), "NEEDLE");
        // at the start there is no prefix, at the end no suffix
        let e = make_match_excerpt(&v, 0, 3, 240);
        assert!(!txt(&e).starts_with('\u{2026}') && txt(&e).ends_with('\u{2026}'));
        assert_eq!((e.start, e.end), (0, 3));
        let e = make_match_excerpt(&v, 1000, 1006, 240);
        assert!(txt(&e).starts_with('\u{2026}') && !txt(&e).ends_with('\u{2026}'));
        // a match longer than the excerpt is returned whole
        let e = make_match_excerpt(&v, 100, 600, 240);
        assert_eq!(txt(&e).chars().count(), 500 + 2);
        assert_eq!((e.start, e.end), (1, 501));
    }

    #[test]
    fn text_lines_columns_and_bom() {
        let text = encode("\u{feff}first\r\nsecond needle\nthird\rneedle end");
        let scan = scan_text(&text, &lit("needle", true), f64::INFINITY, 240);
        let got: Vec<_> = scan.matches.iter().map(|m| (m.line, m.column, m.offset, m.excerpt.clone())).collect();
        assert_eq!(
            got,
            vec![(2, 8, 15, "second needle".to_string()), (4, 1, 28, "needle end".to_string())]
        );
        assert!(!scan.truncated);
        // a match on the very first content line counts columns after the BOM
        let scan = scan_text(&encode("\u{feff}needle"), &lit("needle", true), 20.0, 240);
        assert_eq!((scan.matches[0].line, scan.matches[0].column, scan.matches[0].offset), (1, 1, 1));
    }

    #[test]
    fn an_empty_match_on_a_line_break_highlights_before_its_excerpt() {
        // the match at the `\n` of a CRLF belongs to the next line's accounting: column 0 and a highlight at -1
        let scan = scan_text(&encode("ab\r\ncd"), &rx("x*", true), f64::INFINITY, 240);
        let at_lf = scan.matches.iter().find(|m| m.offset == 3).expect("match at the line feed");
        assert_eq!((at_lf.line, at_lf.column, at_lf.excerpt.as_str()), (2, 0, "cd"));
        assert_eq!((at_lf.match_start_in_excerpt, at_lf.match_end_in_excerpt), (-1, -1));
    }

    #[test]
    fn text_cap_and_lookahead() {
        let text = encode("a a a");
        let scan = scan_text(&text, &lit("a", true), 2.0, 240);
        assert_eq!((scan.matches.len(), scan.truncated), (2, true));
        let scan = scan_text(&text, &lit("a", true), 3.0, 240);
        assert_eq!((scan.matches.len(), scan.truncated), (3, false));
        assert!(scan_text(&text, &lit("a", true), 0.0, 240).matches.is_empty());
        // empty regex matches advance by one and never loop
        let scan = scan_text(&encode("ab"), &rx("x*", true), f64::INFINITY, 240);
        assert_eq!(scan.matches.iter().map(|m| m.offset).collect::<Vec<_>>(), vec![0, 1, 2]);
        // a regex match spanning a line break keeps its unclamped highlight
        let scan = scan_text(&encode("ab\ncd"), &rx("b\\nc", true), 5.0, 240);
        assert_eq!(
            (scan.matches[0].excerpt.as_str(), scan.matches[0].match_start_in_excerpt, scan.matches[0].match_end_in_excerpt),
            ("ab", 1, 4)
        );
    }

    fn offsets(scan: &Scan<ByteMatch>) -> Vec<(u32, ByteEncoding)> {
        scan.matches.iter().map(|m| (m.offset, m.encoding)).collect()
    }

    #[test]
    fn bytes_find_both_encodings_and_alignments() {
        let mut buf = vec![0u8; 3];
        buf.extend_from_slice(b"needle");
        buf.extend_from_slice(&[0, 0]);
        buf.extend("needle".encode_utf16().flat_map(u16::to_le_bytes));
        // odd alignment: one more byte in front
        buf.push(9);
        buf.extend("needle".encode_utf16().flat_map(u16::to_le_bytes));
        let scan = scan_bytes(&buf, &lit("needle", true), f64::INFINITY, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert_eq!(
            offsets(&scan),
            vec![(3, ByteEncoding::Utf8), (24, ByteEncoding::Utf16le), (11, ByteEncoding::Utf16le)] // window order: utf8, utf16 at alignment 0, then alignment 1
        );
    }

    #[test]
    fn bytes_window_straddle_is_found_once() {
        let mut buf = vec![b'.'; 40];
        buf[18..24].copy_from_slice(b"needle");
        // chunk 20, overlap 8: window 2 starts at 12 and sees the whole match that straddles byte 20
        let scan = scan_bytes(&buf, &lit("needle", true), f64::INFINITY, 240, 20, 8);
        assert_eq!(offsets(&scan), vec![(18, ByteEncoding::Utf8)]);
        // without enough overlap the straddling match is lost, exactly like the TypeScript
        let scan = scan_bytes(&buf, &lit("needle", true), f64::INFINITY, 240, 20, 1);
        assert!(scan.matches.is_empty());
    }

    #[test]
    fn bytes_utf8_alignment_skips_continuation_bytes() {
        // window 2 would start inside a two byte character
        let mut buf = vec![b'.'; 10];
        buf.extend("é".as_bytes()); // 10, 11
        buf.extend_from_slice(b"needle");
        let scan = scan_bytes(&buf, &lit("needle", true), f64::INFINITY, 240, 11, 1);
        assert_eq!(offsets(&scan), vec![(12, ByteEncoding::Utf8)]);
    }

    #[test]
    fn bytes_offsets_count_replacement_characters_as_three_bytes() {
        // an invalid byte decodes to U+FFFD (three bytes when measured back), so later offsets drift like the TypeScript
        let mut buf = vec![0xffu8];
        buf.extend_from_slice(b"needle");
        let scan = scan_bytes(&buf, &lit("needle", true), f64::INFINITY, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert_eq!(offsets(&scan), vec![(3, ByteEncoding::Utf8)]);
    }

    #[test]
    fn bytes_anchor_rules() {
        // `^` matches only at the true start of the file's own alignment-0 decodings
        let buf = b"abc".to_vec();
        let scan = scan_bytes(&buf, &rx("^abc$", true), f64::INFINITY, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert_eq!(offsets(&scan), vec![(0, ByteEncoding::Utf8)]);
        // in a later window `^` and `$` are disabled
        let mut big = vec![b'.'; 30];
        big.extend_from_slice(b"abc");
        let scan = scan_bytes(&big, &rx("^abc", true), f64::INFINITY, 240, 16, 4);
        assert!(scan.matches.is_empty());
        // the odd alignment never allows `^`
        let mut odd = vec![0u8];
        odd.extend("ab".encode_utf16().flat_map(u16::to_le_bytes));
        let scan = scan_bytes(&odd, &rx("^ab", true), f64::INFINITY, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert!(scan.matches.is_empty());
    }

    #[test]
    fn bytes_cap_reports_lookahead_and_zero_length_matches_advance() {
        let buf = b"aaaa".to_vec();
        let scan = scan_bytes(&buf, &lit("a", true), 2.0, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert_eq!((scan.matches.len(), scan.truncated), (2, true));
        let scan = scan_bytes(&buf, &lit("a", true), 4.0, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert_eq!((scan.matches.len(), scan.truncated), (4, false));
        let scan = scan_bytes(&buf, &rx("x*", true), f64::INFINITY, 240, DEFAULT_CHUNK_BYTES, DEFAULT_OVERLAP_BYTES);
        assert!(!scan.matches.is_empty());
    }
}
