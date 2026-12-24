//! `path.posix.matchesGlob` (Node's bundled minimatch: no escapes, no negation, no comments, dot files only matched
//! by a leading dot). Segments with magic become the same kind of JavaScript regex minimatch builds.
use regress::{Flags, Regex};

use crate::error::{AutomationError, Code, Result};

const MAX_PATTERN_LENGTH: usize = 64 * 1024;
/// Bounds brace expansion.
const MAX_EXPANSIONS: usize = 10_000;

#[derive(Debug)]
enum Part {
    GlobStar,
    Literal(Vec<u16>),
    Magic { regex: Regex, dot_allowed: bool },
}

#[derive(Debug)]
pub struct Glob {
    alternatives: Vec<Vec<Part>>,
}

impl Glob {
    pub fn new(pattern: &str) -> Result<Glob> {
        if pattern.encode_utf16().count() > MAX_PATTERN_LENGTH {
            return Err(AutomationError::new(Code::Internal, "pattern is too long"));
        }
        let mut alternatives: Vec<Vec<Part>> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for expanded in brace_expand(pattern) {
            if !seen.insert(expanded.clone()) {
                continue;
            }
            let segments = optimize(expanded.split('/').collect());
            alternatives.push(segments.iter().map(|segment| compile(segment)).collect());
        }
        Ok(Glob { alternatives })
    }

    pub fn matches(&self, path: &str) -> bool {
        let segments = optimize_path(path.split('/').collect());
        let file: Vec<Vec<u16>> = segments
            .iter()
            .map(|s| s.encode_utf16().collect())
            .collect();
        self.alternatives
            .iter()
            .any(|pattern| match_parts(&file, pattern))
    }
}

/// minimatch's level two preprocessing of a pattern.
fn optimize(mut parts: Vec<&str>) -> Vec<&str> {
    // Repeated slashes and `.` portions.
    let mut index = 1;
    while index + 1 < parts.len() {
        if (parts[index].is_empty() || parts[index] == ".") && !(index == 1 && parts[0].is_empty())
        {
            parts.remove(index);
        } else {
            index += 1;
        }
    }
    if parts.len() == 2 && parts[0] == "." && (parts[1] == "." || parts[1].is_empty()) {
        parts.pop();
    }
    // Adjacent globstars, and `x/..`.
    let mut index = 1;
    while index < parts.len() {
        if parts[index] == "**" && parts[index - 1] == "**" {
            parts.remove(index);
        } else if parts[index] == ".." && !matches!(parts[index - 1], "" | "." | ".." | "**") {
            parts.drain(index - 1..=index);
            index = index.saturating_sub(1).max(1);
        } else {
            index += 1;
        }
    }
    if parts.is_empty() {
        parts.push("");
    }
    parts
}

/// The same for the path that is matched.
fn optimize_path(mut parts: Vec<&str>) -> Vec<&str> {
    let mut index = 1;
    while index + 1 < parts.len() {
        if (parts[index].is_empty() || parts[index] == ".") && !(index == 1 && parts[0].is_empty())
        {
            parts.remove(index);
        } else {
            index += 1;
        }
    }
    if parts.len() == 2 && parts[0] == "." && (parts[1] == "." || parts[1].is_empty()) {
        parts.pop();
    }
    let mut index = 1;
    while index < parts.len() {
        if parts[index] == ".." && !matches!(parts[index - 1], "" | "." | ".." | "**") {
            parts.drain(index - 1..=index);
            index = index.saturating_sub(1).max(1);
        } else {
            index += 1;
        }
    }
    if parts.is_empty() {
        parts.push("");
    }
    parts
}

fn dot_segment(segment: &[u16]) -> bool {
    segment.first() == Some(&(b'.' as u16))
}

fn part_matches(segment: &[u16], part: &Part) -> bool {
    match part {
        Part::GlobStar => false,
        Part::Literal(literal) => literal == segment,
        Part::Magic { regex, dot_allowed } => {
            let dot_or_dots = segment == [46] || segment == [46, 46];
            (*dot_allowed || !dot_segment(segment))
                && !(dot_or_dots && !*dot_allowed)
                && regex.find_from_ucs2(segment, 0).next().is_some()
        }
    }
}

/// `matchOne`, without the partial mode.
fn match_parts(file: &[Vec<u16>], pattern: &[Part]) -> bool {
    // Positions (file, pattern) already found not to match, so that several globstars stay polynomial.
    fn go(file: &[Vec<u16>], pattern: &[Part], f: usize, p: usize, failed: &mut Vec<bool>) -> bool {
        let slot = f * (pattern.len() + 1) + p;
        if failed[slot] {
            return false;
        }
        let matched = if p == pattern.len() {
            // A pattern also matches a path with one trailing slash.
            f == file.len() || (f + 1 == file.len() && file[f].is_empty())
        } else if matches!(pattern[p], Part::GlobStar) {
            if p + 1 == pattern.len() {
                // A final `**` takes the rest, but never a dot segment.
                file[f..].iter().all(|segment| !dot_segment(segment))
            } else {
                let mut start = f;
                loop {
                    if start < file.len() && go(file, pattern, start, p + 1, failed) {
                        break true;
                    }
                    if start >= file.len() || dot_segment(&file[start]) {
                        break false;
                    }
                    start += 1;
                }
            }
        } else {
            f < file.len()
                && part_matches(&file[f], &pattern[p])
                && go(file, pattern, f + 1, p + 1, failed)
        };
        failed[slot] = !matched;
        matched
    }
    let mut failed = vec![false; (file.len() + 1) * (pattern.len() + 1)];
    go(file, pattern, 0, 0, &mut failed)
}

/// `brace-expansion`: `{a,b}` lists and `{1..3}` / `{a..c}` sequences.
fn brace_expand(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut budget = MAX_EXPANSIONS;
    expand(&chars, &mut budget)
}

fn expand(chars: &[char], budget: &mut usize) -> Vec<String> {
    let literal = |chars: &[char]| vec![chars.iter().collect::<String>()];
    let mut open = 0;
    while open < chars.len() {
        if chars[open] != '{' || (open > 0 && chars[open - 1] == '$') {
            open += 1;
            continue;
        }
        let mut depth = 0usize;
        let mut close = None;
        let mut commas = Vec::new();
        for (index, c) in chars.iter().enumerate().skip(open) {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(index);
                        break;
                    }
                }
                ',' if depth == 1 => commas.push(index),
                _ => {}
            }
        }
        let Some(close) = close else {
            open += 1;
            continue;
        };
        let body = &chars[open + 1..close];
        let options: Vec<String> = if !commas.is_empty() {
            let mut start = open + 1;
            let mut options = Vec::new();
            for end in commas.iter().copied().chain([close]) {
                options.extend(expand(&chars[start..end], budget));
                start = end + 1;
            }
            options
        } else if let Some(sequence) = sequence(body) {
            sequence
        } else {
            open += 1;
            continue;
        };
        let prefix: String = chars[..open].iter().collect();
        let suffixes = expand(&chars[close + 1..], budget);
        let mut out = Vec::new();
        for option in &options {
            for suffix in &suffixes {
                if *budget == 0 {
                    return out;
                }
                *budget -= 1;
                out.push(format!("{prefix}{option}{suffix}"));
            }
        }
        return out;
    }
    literal(chars)
}

fn sequence(body: &[char]) -> Option<Vec<String>> {
    let text: String = body.iter().collect();
    let parts: Vec<&str> = text.split("..").collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let integer = |s: &str| -> Option<i64> {
        let digits = s.strip_prefix('-').unwrap_or(s);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    let step = match parts.get(2) {
        Some(step) => integer(step)?.unsigned_abs().max(1),
        None => 1,
    };
    let letter = |s: &str| {
        (s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic()).then(|| i64::from(s.as_bytes()[0]))
    };
    let (first, last, letters) = match (integer(parts[0]), integer(parts[1])) {
        (Some(a), Some(b)) => (a, b, false),
        _ => (letter(parts[0])?, letter(parts[1])?, true),
    };
    let padded =
        |s: &str| s.trim_start_matches('-').len() > 1 && s.trim_start_matches('-').starts_with('0');
    let width = if !letters && (padded(parts[0]) || padded(parts[1])) {
        parts[0].len().max(parts[1].len())
    } else {
        0
    };
    let count = (first.abs_diff(last) / step).min(MAX_EXPANSIONS as u64 - 1) + 1;
    Some(
        (0..count)
            .map(|i| {
                let offset = (i * step) as i64;
                let value = if first <= last {
                    first + offset
                } else {
                    first - offset
                };
                if letters {
                    (value as u8 as char).to_string()
                } else if value < 0 {
                    format!(
                        "-{:0>pad$}",
                        value.unsigned_abs(),
                        pad = width.saturating_sub(1)
                    )
                } else {
                    format!("{value:0>width$}")
                }
            })
            .collect(),
    )
}

fn escape(c: char, out: &mut String) {
    // Only syntax characters, which the `u` flag also accepts escaped.
    if "[]{}()*+?.\\^$|/".contains(c) {
        out.push('\\');
    }
    out.push(c);
}

struct Translation {
    source: String,
    magic: bool,
    unicode: bool,
}

/// The POSIX class names minimatch knows: regex source, needs the `u` flag, negated.
const POSIX_CLASSES: [(&str, &str, bool, bool); 14] = [
    ("[:alnum:]", "\\p{L}\\p{Nl}\\p{Nd}", true, false),
    ("[:alpha:]", "\\p{L}\\p{Nl}", true, false),
    ("[:ascii:]", "\\x00-\\x7f", false, false),
    ("[:blank:]", "\\p{Zs}\\t", true, false),
    ("[:cntrl:]", "\\p{Cc}", true, false),
    ("[:digit:]", "\\p{Nd}", true, false),
    ("[:graph:]", "\\p{Z}\\p{C}", true, true),
    ("[:lower:]", "\\p{Ll}", true, false),
    ("[:print:]", "\\p{C}", true, false),
    ("[:punct:]", "\\p{P}", true, false),
    ("[:space:]", "\\p{Z}\\t\\r\\n\\v\\f", true, false),
    ("[:upper:]", "\\p{Lu}", true, false),
    ("[:word:]", "\\p{L}\\p{Nl}\\p{Nd}\\p{Pc}", true, false),
    ("[:xdigit:]", "A-Fa-f0-9", false, false),
];

/// `parseClass` for the `[` at `start`: the regex source, the characters consumed, and whether it is magic.
fn parse_class(chars: &[char], start: usize, unicode: &mut bool) -> Option<(String, usize, bool)> {
    let mut ranges: Vec<String> = Vec::new();
    let mut negated_ranges: Vec<String> = Vec::new();
    let mut i = start + 1;
    let mut negate = false;
    let mut range_start: Option<char> = None;
    let mut saw_start = false;
    let mut end = None;
    let class_char = |c: char| {
        if "[]\\-^".contains(c) {
            format!("\\{c}")
        } else {
            c.to_string()
        }
    };
    'outer: while i < chars.len() {
        let c = chars[i];
        if (c == '!' || c == '^') && i == start + 1 {
            negate = true;
            i += 1;
            continue;
        }
        if c == ']' && saw_start {
            end = Some(i + 1);
            break;
        }
        saw_start = true;
        if c == '[' {
            let rest: String = chars[i..chars.len().min(i + 10)].iter().collect();
            for (name, source, needs_unicode, negated) in POSIX_CLASSES {
                if rest.starts_with(name) {
                    if range_start.is_some() {
                        // An invalid range: the whole class matches nothing.
                        return Some(("(?!)".to_string(), chars.len() - start, true));
                    }
                    i += name.len();
                    *unicode |= needs_unicode;
                    if negated {
                        negated_ranges.push(source.to_string());
                    } else {
                        ranges.push(source.to_string());
                    }
                    continue 'outer;
                }
            }
        }
        if let Some(low) = range_start.take() {
            if c > low {
                ranges.push(format!("{}-{}", class_char(low), class_char(c)));
            } else if c == low {
                ranges.push(class_char(c));
            }
            i += 1;
            continue;
        }
        if chars.get(i + 1) == Some(&'-') && chars.get(i + 2) == Some(&']') {
            ranges.push(class_char(c));
            ranges.push("\\-".to_string());
            i += 2;
            continue;
        }
        if chars.get(i + 1) == Some(&'-') {
            range_start = Some(c);
            i += 2;
            continue;
        }
        ranges.push(class_char(c));
        i += 1;
    }
    let end = end?;
    if ranges.is_empty() && negated_ranges.is_empty() {
        return Some(("(?!)".to_string(), chars.len() - start, true));
    }
    // `[x]` is the literal x.
    if negated_ranges.is_empty() && ranges.len() == 1 && !negate {
        let only = &ranges[0];
        let mut letters = only.chars();
        let first = letters.next();
        let literal = match (first, letters.next(), letters.next()) {
            (Some('\\'), Some(c), None) => Some(c),
            (Some(c), None, _) => Some(c),
            _ => None,
        };
        if let Some(c) = literal {
            let mut source = String::new();
            escape(c, &mut source);
            return Some((source, end - start, false));
        }
    }
    let class = |items: &[String], negated: bool| {
        format!("[{}{}]", if negated { "^" } else { "" }, items.concat())
    };
    let source = match (ranges.is_empty(), negated_ranges.is_empty()) {
        (false, true) => class(&ranges, negate),
        (true, false) => class(&negated_ranges, !negate),
        _ => format!(
            "({}|{})",
            class(&ranges, negate),
            class(&negated_ranges, !negate)
        ),
    };
    Some((source, end - start, true))
}

/// The end of the extglob group opened at `open` (the `(`), and its `|` positions.
fn group_end(chars: &[char], open: usize) -> Option<(usize, Vec<usize>)> {
    let mut depth = 0usize;
    let mut bars = Vec::new();
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '[' => {
                if let Some((_, used, _)) = parse_class(chars, index, &mut false) {
                    index += used;
                    continue;
                }
            }
            '(' if index == open || (index > 0 && "?*+@!".contains(chars[index - 1])) => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((index, bars));
                }
            }
            '|' if depth == 1 => bars.push(index),
            _ => {}
        }
        index += 1;
    }
    None
}

/// Translates `chars[from..to]`; `tail` is what follows the enclosing groups (for `!(…)`).
fn translate(
    chars: &[char],
    from: usize,
    to: usize,
    tail: &str,
    out: &mut Translation,
    depth: usize,
) {
    let mut i = from;
    while i < to {
        let c = chars[i];
        if "?*+@!".contains(c) && chars.get(i + 1) == Some(&'(') && depth < 10 {
            if let Some((close, bars)) = group_end(chars, i + 1).filter(|(close, _)| *close < to) {
                out.magic = true;
                let mut rest = Translation {
                    source: String::new(),
                    magic: false,
                    unicode: false,
                };
                if c == '!' {
                    translate(chars, close + 1, to, tail, &mut rest, depth);
                }
                let after = format!("{}{tail}", rest.source);
                let mut alternatives = Vec::new();
                let mut start = i + 2;
                for end in bars.into_iter().chain([close]) {
                    let mut alternative = Translation {
                        source: String::new(),
                        magic: false,
                        unicode: false,
                    };
                    translate(chars, start, end, &after, &mut alternative, depth + 1);
                    out.unicode |= alternative.unicode;
                    alternatives.push(alternative.source);
                    start = end + 1;
                }
                let body = alternatives.join("|");
                match c {
                    '!' => out
                        .source
                        .push_str(&format!("(?:(?!(?:{body}){after}$)[^/]*?)")),
                    '@' => out.source.push_str(&format!("(?:{body})")),
                    other => out.source.push_str(&format!("(?:{body}){other}")),
                }
                i = close + 1;
                continue;
            }
        }
        match c {
            '*' => {
                while chars.get(i + 1) == Some(&'*') && chars.get(i + 2) != Some(&'(') && i + 1 < to
                {
                    i += 1;
                }
                out.magic = true;
                out.source.push_str("[^/]*?");
            }
            '?' => {
                out.magic = true;
                out.source.push_str("[^/]");
            }
            '[' => match parse_class(chars, i, &mut out.unicode)
                .filter(|(_, used, _)| i + used <= to)
            {
                Some((source, used, magic)) => {
                    out.magic |= magic;
                    out.source.push_str(&source);
                    i += used;
                    continue;
                }
                None => out.source.push_str("\\["),
            },
            other => escape(other, &mut out.source),
        }
        i += 1;
    }
}

fn compile(segment: &str) -> Part {
    if segment == "**" {
        return Part::GlobStar;
    }
    let chars: Vec<char> = segment.chars().collect();
    let mut translation = Translation {
        source: String::new(),
        magic: false,
        unicode: false,
    };
    translate(&chars, 0, chars.len(), "", &mut translation, 0);
    if !translation.magic {
        // A literal segment: `[x]` stands for x.
        let mut literal = String::new();
        let mut i = 0;
        while i < chars.len() {
            match (chars[i] == '[')
                .then(|| parse_class(&chars, i, &mut false))
                .flatten()
            {
                Some((source, used, false)) => {
                    literal.extend(source.chars().last());
                    i += used;
                }
                _ => {
                    literal.push(chars[i]);
                    i += 1;
                }
            }
        }
        return Part::Literal(literal.encode_utf16().collect());
    }
    // Only stars: the segment must not be empty.
    let body = if !chars.is_empty() && chars.iter().all(|c| *c == '*') {
        "[^/]+?"
    } else {
        &translation.source
    };
    let dot_allowed = segment.starts_with('.')
        || segment.starts_with("[.]")
        || segment.starts_with("\\.")
        || ["@(.", "?(.", "+(.", "*(."]
            .iter()
            .any(|start| segment.starts_with(start));
    let flags = Flags {
        unicode: translation.unicode,
        ..Flags::default()
    };
    match Regex::from_unicode(format!("^(?:{body})$").chars().map(u32::from), flags) {
        Ok(regex) => Part::Magic { regex, dot_allowed },
        // minimatch falls back to the literal text.
        Err(_) => Part::Literal(segment.encode_utf16().collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::Glob;

    // Each answer is what `path.posix.matchesGlob` gives.
    #[test]
    fn matches_as_node_does() {
        for (pattern, path, expected) in [
            ("*.lua", "a.lua", true),
            ("*.lua", "x/a.lua", false),
            ("**/*.lua", "a.lua", true),
            ("**/*.lua", "x/y/a.lua", true),
            ("**", "x/.hidden", false),
            ("*", ".hidden", false),
            (".*", ".hidden", true),
            ("x/**", "x", true),
            ("x/*", "x", false),
            ("{a,b}/{1..3}.txt", "b/2.txt", true),
            ("[!a]?", "bc", true),
            ("!(a).txt", "b.txt", true),
            ("!(a).txt", "a.txt", false),
            ("@(a|b)*", "bz", true),
            ("[[:digit:]]*", "1a", true),
            ("a//b", "a/b", true),
        ] {
            assert_eq!(
                Glob::new(pattern).unwrap().matches(path),
                expected,
                "{pattern} {path}"
            );
        }
    }
}
