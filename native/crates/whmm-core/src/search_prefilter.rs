//! Global search pre-filter (M5): names the packed files that definitely contain no match.
//!
//! The TypeScript scanners (`scanTextForMatches`, `scanBytesForMatches`) stay the source of truth.
//! This module only answers "certainly no match" for literal queries, working in UTF-16 code units
//! like JavaScript. Anything it cannot evaluate (read or decompress failure, file above the size
//! limit, duplicate name, oversized output) is simply not reported, so TypeScript handles it.
//!
//! Text files: `decodePackedTextBuffer` (a leading `FF FE` means UTF-16LE of the rest, otherwise
//! lossy UTF-8), then a substring search over the whole text. Rigid models: whole-buffer lossy
//! UTF-8 plus UTF-16LE at byte alignments 0 and 1, which finds a superset of the windowed scan.
//! Case-insensitive search canonicalizes both sides with the ECMAScript non-unicode
//! `Canonicalize` (what `RegExp(escaped, "i")` uses).
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::codec_bench::{default_threads, ByteBudget, DEFAULT_BYTE_BUDGET};
use crate::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};

/// Larger decoded payloads are left to TypeScript (bounds memory; TS allows up to 256 MiB).
const MAX_LOGICAL_BYTES: u64 = 64 * 1024 * 1024;

const TEXT_EXTENSIONS: [&str; 12] = [
    ".css",
    ".htm",
    ".html",
    ".js",
    ".json",
    ".lua",
    ".md",
    ".txt",
    ".variantmeshdefinition",
    ".wsmodel",
    ".xml",
    ".xml.material",
];
const LOAD_ORDER_RULES_PATH: &str = "whmm\\load_order.whmm";

/// `name.replace(/\//g, "\\").toLowerCase()`, the key TS uses for classification and `only_names`.
pub fn normalize_name(name: &str) -> String {
    name.replace('/', "\\").to_lowercase()
}

/// Port of `isTextPackedFilePath`; `lower` is already normalized.
pub fn is_text_path(lower: &str) -> bool {
    if lower.starts_with("whmmflows\\") {
        return true;
    }
    // `isLoadOrderRulesPackedFilePath`: trim, slashes, lower case. (JS trim and Rust trim differ on a
    // few exotic characters; TS applies its own `wanted` afterwards, so either direction is safe.)
    if lower.trim() == LOAD_ORDER_RULES_PATH {
        return true;
    }
    let extension = if lower.ends_with(".xml.material") {
        ".xml.material"
    } else {
        match lower.rfind('.') {
            Some(i) => &lower[i..],
            None => return false,
        }
    };
    TEXT_EXTENSIONS.contains(&extension)
}

pub fn is_rigid_path(lower: &str) -> bool {
    lower.ends_with(".rigid_model_v2")
}

/// ECMAScript `Canonicalize(ch)` for non-unicode regular expressions, on one UTF-16 code unit.
pub fn canonicalize_unit(c: u16) -> u16 {
    if (0xD800..=0xDFFF).contains(&c) {
        return c;
    }
    let Some(ch) = char::from_u32(u32::from(c)) else { return c };
    let mut upper = ch.to_uppercase();
    let Some(u) = upper.next() else { return c };
    if upper.next().is_some() || u32::from(u) > 0xFFFF {
        return c;
    }
    let u = u as u16;
    if c >= 128 && u < 128 {
        return c;
    }
    u
}

fn canon_table() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| (0..=u16::MAX).map(canonicalize_unit).collect())
}

fn canonicalize_in_place(units: &mut [u16]) {
    let table = canon_table();
    for unit in units {
        *unit = table[usize::from(*unit)];
    }
}

/// Substring search over code units. Non-empty `needle`.
fn contains_units(hay: &[u16], needle: &[u16]) -> bool {
    let n = needle.len();
    if n == 0 {
        return true;
    }
    if hay.len() < n {
        return false;
    }
    let first = needle[0];
    let last = needle[n - 1];
    let end = hay.len() - n;
    let mut i = 0;
    while i <= end {
        match hay[i..=end].iter().position(|&u| u == first) {
            None => return false,
            Some(p) => {
                i += p;
                if hay[i + n - 1] == last && hay[i..i + n] == *needle {
                    return true;
                }
                i += 1;
            }
        }
    }
    false
}

/// `Buffer#toString("utf8")` as UTF-16 units (WHATWG lossy decoding).
fn utf8_lossy_units(buf: &[u8], out: &mut Vec<u16>) {
    out.clear();
    out.extend(String::from_utf8_lossy(buf).encode_utf16());
}

/// `Buffer#toString("utf16le")`: raw units, an odd trailing byte dropped, lone surrogates kept.
fn utf16le_units(buf: &[u8], out: &mut Vec<u16>) {
    out.clear();
    out.extend(buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
}

/// Port of `decodePackedTextBuffer`, to code units.
fn decode_text_units(buf: &[u8], out: &mut Vec<u16>) {
    if buf.len() >= 2 && buf[0] == 0xFF && buf[1] == 0xFE {
        utf16le_units(&buf[2..], out);
    } else {
        utf8_lossy_units(buf, out);
    }
}

struct Needle {
    units: Vec<u16>,
    case_sensitive: bool,
}

impl Needle {
    fn new(query: &[u16], case_sensitive: bool) -> Self {
        let mut units = query.to_vec();
        if !case_sensitive {
            canonicalize_in_place(&mut units);
        }
        Self { units, case_sensitive }
    }

    fn found_in(&self, units: &mut [u16]) -> bool {
        if !self.case_sensitive {
            canonicalize_in_place(units);
        }
        contains_units(units, &self.units)
    }
}

/// `true` when the text file might match.
pub fn text_may_match(buf: &[u8], query: &[u16], case_sensitive: bool) -> bool {
    let needle = Needle::new(query, case_sensitive);
    let mut units = Vec::new();
    decode_text_units(buf, &mut units);
    needle.found_in(&mut units)
}

/// `true` when the rigid model buffer might match in any of the three decodings.
pub fn rigid_may_match(buf: &[u8], query: &[u16], case_sensitive: bool) -> bool {
    let needle = Needle::new(query, case_sensitive);
    rigid_needle_may_match(buf, &needle)
}

fn rigid_needle_may_match(buf: &[u8], needle: &Needle) -> bool {
    if buf.is_empty() {
        return false;
    }
    let mut units = Vec::new();
    utf8_lossy_units(buf, &mut units);
    if needle.found_in(&mut units) {
        return true;
    }
    utf16le_units(buf, &mut units);
    if needle.found_in(&mut units) {
        return true;
    }
    if buf.len() > 1 {
        utf16le_units(&buf[1..], &mut units);
        if needle.found_in(&mut units) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
pub struct PrefilterOptions {
    pub game: PackGame,
    /// UTF-16 code units of the query (the core never needs it as a `String`).
    pub query: Vec<u16>,
    pub case_sensitive: bool,
    pub text: bool,
    pub rigid: bool,
    /// Stored (`file_size`) limit, compared like the TS reader does.
    pub max_file_bytes: u64,
    /// Normalized names (`normalize_name`); `None` means every wanted file.
    pub only_names: Option<HashSet<String>>,
    pub threads: Option<usize>,
    pub byte_budget: u64,
}

impl PrefilterOptions {
    pub fn new(game: PackGame, query: Vec<u16>, case_sensitive: bool) -> Self {
        Self {
            game,
            query,
            case_sensitive,
            text: true,
            rigid: true,
            max_file_bytes: 32 * 1024 * 1024,
            only_names: None,
            threads: None,
            byte_budget: DEFAULT_BYTE_BUDGET,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrefilterResult {
    /// Entry names (as stored in the pack) that certainly contain no match, in index order.
    pub no_match: Vec<String>,
    /// Files fully evaluated (no match or possible match).
    pub evaluated: u32,
    /// Wanted files Rust did not evaluate; TypeScript handles them.
    pub uncertain: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefilterError {
    Canceled,
    /// The pack could not be opened or indexed; TypeScript falls back for the whole pack.
    Open(String),
    Setup(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Rigid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    NoMatch,
    MayMatch,
    Uncertain,
}

struct Candidate {
    index: usize,
    kind: Kind,
}

/// The query cannot be pre-filtered: empty, or it contains U+FEFF (BOM handling) or U+FFFD
/// (lossy decoding produces it).
pub fn query_is_unfilterable(query: &[u16]) -> bool {
    query.is_empty() || query.iter().any(|&u| u == 0xFEFF || u == 0xFFFD)
}

fn evaluate(
    reader: &PackReader,
    candidate: &Candidate,
    needle: &Needle,
    max_file_bytes: u64,
    budget: &ByteBudget,
    cancel: &AtomicBool,
) -> Option<Verdict> {
    let entry = &reader.index().entries[candidate.index];
    let stored = u64::from(entry.file_size);
    if stored > max_file_bytes {
        return Some(Verdict::Uncertain);
    }
    // Raw bytes + decoded payload + a UTF-16 copy (+ lossy copy); compressed output is unknown.
    let cost = stored.saturating_mul(if entry.is_compressed { 16 } else { 4 }).max(1);
    if !budget.acquire(cost, cancel) {
        return None;
    }
    let verdict = match reader.read_payload(candidate.index, MAX_LOGICAL_BYTES) {
        Err(_) => Verdict::Uncertain,
        Ok(buf) => {
            if cancel.load(Ordering::Relaxed) {
                budget.release(cost);
                return None;
            }
            let may = match candidate.kind {
                Kind::Text => {
                    let mut units = Vec::new();
                    decode_text_units(&buf, &mut units);
                    needle.found_in(&mut units)
                }
                Kind::Rigid => rigid_needle_may_match(&buf, needle),
            };
            if may {
                Verdict::MayMatch
            } else {
                Verdict::NoMatch
            }
        }
    };
    budget.release(cost);
    Some(verdict)
}

pub fn prefilter_pack(path: &str, opts: &PrefilterOptions, cancel: &AtomicBool) -> Result<PrefilterResult, PrefilterError> {
    let reader = PackReader::open(path, opts.game, DEFAULT_MAX_INDEX_BYTES).map_err(|e| PrefilterError::Open(e.0))?;
    let entries = &reader.index().entries;

    let mut candidates = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let lower = normalize_name(&entry.name);
        if let Some(only) = &opts.only_names {
            if !only.contains(&lower) {
                continue;
            }
        }
        let kind = if opts.rigid && is_rigid_path(&lower) {
            Kind::Rigid
        } else if opts.text && is_text_path(&lower) {
            Kind::Text
        } else {
            continue;
        };
        candidates.push(Candidate { index, kind });
    }

    let mut result = PrefilterResult::default();
    if query_is_unfilterable(&opts.query) || candidates.is_empty() {
        result.uncertain = candidates.len() as u32;
        return Ok(result);
    }

    // Duplicate names are visited once per entry by TS; they stay uncertain.
    let mut name_counts: HashMap<&str, u32> = HashMap::new();
    for c in &candidates {
        *name_counts.entry(entries[c.index].name.as_str()).or_insert(0) += 1;
    }
    let work: Vec<&Candidate> = candidates.iter().filter(|c| name_counts[entries[c.index].name.as_str()] == 1).collect();
    result.uncertain = (candidates.len() - work.len()) as u32;
    if work.is_empty() {
        return Ok(result);
    }

    let needle = Needle::new(&opts.query, opts.case_sensitive);
    let threads = opts.threads.unwrap_or_else(default_threads).clamp(1, work.len());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("whmm-prefilter-{i}"))
        .build()
        .map_err(|e| PrefilterError::Setup(e.to_string()))?;
    let budget = ByteBudget::new(opts.byte_budget);
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Verdict>>> = work.iter().map(|_| Mutex::new(None)).collect();

    pool.scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|_| loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(candidate) = work.get(i) else { return };
                let Some(verdict) = evaluate(&reader, candidate, &needle, opts.max_file_bytes, &budget, cancel) else {
                    return;
                };
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(verdict);
            });
        }
    });

    for (candidate, slot) in work.iter().zip(slots) {
        match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            None => return Err(PrefilterError::Canceled),
            Some(Verdict::NoMatch) => {
                result.evaluated += 1;
                result.no_match.push(entries[candidate.index].name.clone());
            }
            Some(Verdict::MayMatch) => result.evaluated += 1,
            Some(Verdict::Uncertain) => result.uncertain += 1,
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::Write;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn u16le(units: &[u16]) -> Vec<u8> {
        units.iter().flat_map(|u| u.to_le_bytes()).collect()
    }

    #[test]
    fn canonicalize_matches_node_fixture() {
        let fixture = include_str!("canonicalize_js_fixture.txt");
        let mut expected: Vec<u16> = (0..=u16::MAX).collect();
        for line in fixture.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            let (a, b) = line.split_once(' ').unwrap();
            expected[usize::from(u16::from_str_radix(a, 16).unwrap())] = u16::from_str_radix(b, 16).unwrap();
        }
        // Rust's std Unicode tables and the JS engine's ICU can differ by version. What must hold is
        // that Rust never separates two units JS equates (that would be a false negative): every
        // JS equivalence class maps to one Rust value. Rust may equate more (harmless).
        let mut class_rust: HashMap<u16, u16> = HashMap::new();
        for c in 0..=u16::MAX {
            let rust = canonicalize_unit(c);
            let seen = *class_rust.entry(expected[usize::from(c)]).or_insert(rust);
            assert_eq!(seen, rust, "unit {c:04x} splits a JS equivalence class");
        }
        // Differences must be extra mappings only (JS leaves the unit alone); none are expected for
        // the Unicode version recorded in the fixture header, 4 are known for Rust 1.100 vs Node 24.
        let extra: Vec<u16> = (0..=u16::MAX)
            .filter(|&c| canonicalize_unit(c) != expected[usize::from(c)])
            .collect();
        assert!(extra.iter().all(|&c| expected[usize::from(c)] == c), "Rust changed a unit JS maps: {extra:?}");
        assert!(extra.len() <= 8, "unexpected number of Rust-only mappings: {extra:?}");
    }

    #[test]
    fn canonicalize_known_js_results() {
        // Long s and Kelvin sign stay themselves (they would fold into ASCII).
        assert_eq!(canonicalize_unit(0x17F), 0x17F);
        assert_eq!(canonicalize_unit(0x212A), 0x212A);
        assert_ne!(canonicalize_unit(0x17F), canonicalize_unit(u16::from(b's')));
        assert_ne!(canonicalize_unit(0x212A), canonicalize_unit(u16::from(b'k')));
        // Dotted capital I: toUpperCase("i") is "I", the dotless/dotted ones do not join it.
        assert_eq!(canonicalize_unit(0x130), 0x130);
        assert_eq!(canonicalize_unit(0x131), 0x131);
        assert_eq!(canonicalize_unit(u16::from(b'i')), u16::from(b'I'));
        // sharp s: "SS" is two units.
        assert_eq!(canonicalize_unit(0xDF), 0xDF);
        // micro sign joins Greek capital mu through toUpperCase.
        assert_eq!(canonicalize_unit(0xB5), 0x39C);
        assert_eq!(canonicalize_unit(0x3BC), 0x39C);
        // Greek sigma forms all reach capital sigma.
        assert_eq!(canonicalize_unit(0x3C2), 0x3A3);
        assert_eq!(canonicalize_unit(0x3C3), 0x3A3);
        // Surrogates map to themselves; astral letters are never folded.
        for s in [0xD800u16, 0xD801, 0xDC28, 0xDFFF] {
            assert_eq!(canonicalize_unit(s), s);
        }
        assert!(!contains_units(&units("\u{10428}"), &units("\u{10400}")));
        assert_eq!(canonicalize_unit(u16::from(b'a')), u16::from(b'A'));
    }

    fn may(text: &str, query: &str, cs: bool) -> bool {
        text_may_match(text.as_bytes(), &units(query), cs)
    }

    #[test]
    fn text_case_modes() {
        assert!(may("Hello World", "hello", false));
        assert!(!may("Hello World", "hello", true));
        assert!(may("Hello World", "World", true));
        assert!(!may("abc", "abd", false));
        // Folding traps: no match in JS either.
        assert!(!may("\u{17F}", "s", false));
        assert!(!may("s", "\u{17F}", false));
        assert!(may("\u{17F}\u{17F}", "\u{17F}", false));
        assert!(!may("\u{212A}", "k", false));
        assert!(!may("\u{130}", "i", false));
        assert!(may("\u{3C2}", "\u{3C3}", false));
        assert!(may("\u{3C3}", "\u{3A3}", false));
        assert!(may("\u{B5}", "\u{39C}", false));
        assert!(!may("stra\u{DF}e", "STRASSE", false));
        assert!(may("\u{4E2D}\u{6587}", "\u{6587}", true));
        assert!(!may("\u{10428}", "\u{10400}", false));
        assert!(may("x\u{10400}y", "\u{10400}", false));
    }

    #[test]
    fn text_decoding_rules() {
        // UTF-8 BOM stays in the text but is not searched as content.
        assert!(may("\u{FEFF}needle", "needle", true));
        let mut bom16 = vec![0xFF, 0xFE];
        bom16.extend(u16le(&units("Needle")));
        assert!(text_may_match(&bom16, &units("needle"), false));
        assert!(!text_may_match(&bom16, &units("needle"), true));
        // Odd trailing byte is dropped.
        bom16.push(b'x');
        assert!(text_may_match(&bom16, &units("Needle"), true));
        // Lossy utf8: invalid bytes become FFFD and never match around them.
        let bytes = [b'a', 0xFF, b'b'];
        assert!(!text_may_match(&bytes, &units("ab"), true));
        assert!(text_may_match(&bytes, &units("a"), true));
        // FFFE alone is a BOM with empty content, FF alone is invalid utf8.
        assert!(!text_may_match(&[0xFF, 0xFE], &units("a"), true));
        // Lone surrogates survive utf16le decoding and match lone-surrogate queries.
        let mut lone = vec![0xFF, 0xFE];
        lone.extend(u16le(&[0xD800, 0x61]));
        assert!(text_may_match(&lone, &[0xD800], true));
        assert!(!text_may_match(&lone, &[0xDC00], true));
    }

    #[test]
    fn rigid_alignments_and_encodings() {
        let wide = u16le(&units("MeshNeedle"));
        let mut even = vec![1u8, 2, 3, 4];
        even.extend(&wide);
        assert!(rigid_may_match(&even, &units("needle"), false));
        assert!(!rigid_may_match(&even, &units("needle"), true));
        assert!(rigid_may_match(&even, &units("Needle"), true));
        let mut odd = vec![9u8];
        odd.extend(&wide);
        assert!(rigid_may_match(&odd, &units("Needle"), true));
        let mut utf8 = vec![0u8, 0xFF, 0xFE, 1];
        utf8.extend("naive \u{4E2D}\u{6587}".as_bytes());
        assert!(rigid_may_match(&utf8, &units("\u{4E2D}"), true));
        assert!(!rigid_may_match(&utf8, &units("zzz"), true));
        assert!(!rigid_may_match(&[], &units("a"), true));
        // Straddling nothing: a match needs full units, a dropped trailing byte cannot complete one.
        let mut cut = u16le(&units("ab"));
        cut.pop();
        assert!(!rigid_may_match(&cut, &units("ab"), true));
        assert!(rigid_may_match(&cut, &units("a"), true));
    }

    #[test]
    fn classification_matches_ts_rules() {
        for (name, text) in [
            ("scripts/campaign/Main.LUA", true),
            ("ui\\x.xml.material", true),
            ("a.xml", true),
            ("whmmflows\\anything", true),
            ("WHMM/load_order.whmm", true),
            ("whmm\\other.whmm", false),
            ("db\\x_tables\\data__", false),
            ("a.dds", false),
            ("noext", false),
            ("x.material", false),
            ("x.variantmeshdefinition", true),
            ("x.wsmodel", true),
            ("x.rigid_model_v2", false),
        ] {
            assert_eq!(is_text_path(&normalize_name(name)), text, "{name}");
        }
        assert!(is_rigid_path(&normalize_name("V/M.RIGID_MODEL_V2")));
    }

    #[test]
    fn unfilterable_queries() {
        assert!(query_is_unfilterable(&[]));
        assert!(query_is_unfilterable(&units("a\u{FEFF}")));
        assert!(query_is_unfilterable(&units("\u{FFFD}")));
        assert!(!query_is_unfilterable(&[0xD800]));
    }

    struct E {
        name: String,
        payload: Vec<u8>,
        compressed: bool,
    }

    fn e(name: &str, payload: &[u8]) -> E {
        E { name: name.to_string(), payload: payload.to_vec(), compressed: false }
    }

    fn build_pack(entries: &[E]) -> Vec<u8> {
        let mut index = Vec::new();
        for e in entries {
            index.extend_from_slice(&(e.payload.len() as i32).to_le_bytes());
            index.push(u8::from(e.compressed));
            index.extend_from_slice(e.name.as_bytes());
            index.push(0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"PFH5");
        out.extend_from_slice(&3i32.to_le_bytes());
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&(entries.len() as i32).to_le_bytes());
        out.extend_from_slice(&(index.len() as i32).to_le_bytes());
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&index);
        for e in entries {
            out.extend_from_slice(&e.payload);
        }
        out
    }

    fn temp_pack(tag: &str, entries: &[E]) -> String {
        let path = std::env::temp_dir().join(format!("whmm-prefilter-{}-{tag}.pack", std::process::id()));
        std::fs::File::create(&path).unwrap().write_all(&build_pack(entries)).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn opts(query: &str, cs: bool) -> PrefilterOptions {
        PrefilterOptions::new(PackGame::Wh3, units(query), cs)
    }

    fn run(path: &str, o: &PrefilterOptions) -> PrefilterResult {
        let r = prefilter_pack(path, o, &AtomicBool::new(false)).unwrap();
        let _ = std::fs::remove_file(path);
        r
    }

    #[test]
    fn pack_claims_only_certain_files() {
        let zstd_payload = zstd::bulk::compress(b"compressed NEEDLE here", 3).unwrap();
        let zstd_clean = zstd::bulk::compress(b"compressed clean", 3).unwrap();
        let entries = vec![
            e("scripts\\hit.lua", b"a needle b"),
            e("scripts\\miss.lua", b"nothing"),
            e("scripts/slash.txt", b"clean"),
            e("db\\ignored_tables\\data__", b"needle"),
            e("models\\m.rigid_model_v2", &u16le(&units("xxNEEDLE"))),
            e("models\\m2.rigid_model_v2", b"zzzz"),
            E { name: "scripts\\zhit.lua".into(), payload: zstd_payload, compressed: true },
            E { name: "scripts\\zmiss.lua".into(), payload: zstd_clean, compressed: true },
            E { name: "scripts\\corrupt.lua".into(), payload: vec![1, 2, 3, 4, 5, 6, 7], compressed: true },
            e("scripts\\dup.lua", b"nothing"),
            e("scripts\\dup.lua", b"nothing"),
            e("scripts\\big.lua", &vec![b'x'; 100]),
        ];
        let path = temp_pack("claims", &entries);
        let mut o = opts("needle", false);
        o.max_file_bytes = 50;
        let r = run(&path, &o);
        // `big.lua` is above the limit, the corrupt entry is unreadable, `dup.lua` twice.
        assert_eq!(r.no_match, vec!["scripts\\miss.lua", "scripts/slash.txt", "models\\m2.rigid_model_v2", "scripts\\zmiss.lua"]);
        assert_eq!(r.evaluated, 7);
        assert_eq!(r.uncertain, 4);
    }

    #[test]
    fn kinds_and_only_names() {
        let entries = vec![
            e("scripts\\a.lua", b"x"),
            e("Scripts/B.lua", b"x"),
            e("models\\m.rigid_model_v2", b"x"),
        ];
        let path = temp_pack("kinds", &entries);
        let mut o = opts("needle", true);
        o.rigid = false;
        assert_eq!(run(&path, &o).no_match, vec!["scripts\\a.lua", "Scripts/B.lua"]);
        let path = temp_pack("kinds2", &entries);
        let mut o = opts("needle", true);
        o.text = false;
        assert_eq!(run(&path, &o).no_match, vec!["models\\m.rigid_model_v2"]);
        let path = temp_pack("kinds3", &entries);
        let mut o = opts("needle", true);
        o.only_names = Some(["scripts\\b.lua".to_string()].into_iter().collect());
        let r = run(&path, &o);
        assert_eq!(r.no_match, vec!["Scripts/B.lua"]);
        assert_eq!(r.evaluated, 1);
    }

    #[test]
    fn unfilterable_query_claims_nothing() {
        let entries = vec![e("scripts\\a.lua", b"x")];
        for q in ["", "a\u{FEFF}", "\u{FFFD}"] {
            let path = temp_pack(&format!("unf{}", q.len()), &entries);
            let r = run(&path, &opts(q, true));
            assert!(r.no_match.is_empty());
            assert_eq!((r.evaluated, r.uncertain), (0, 1));
        }
    }

    #[test]
    fn open_failure_and_cancel() {
        let missing = prefilter_pack("Z:\\definitely\\missing.pack", &opts("a", true), &AtomicBool::new(false));
        assert!(matches!(missing, Err(PrefilterError::Open(_))));
        let entries: Vec<E> = (0..50).map(|i| e(&format!("scripts\\f{i}.lua"), b"x")).collect();
        let path = temp_pack("cancel", &entries);
        let cancel = AtomicBool::new(true);
        let r = prefilter_pack(&path, &opts("zz", true), &cancel);
        assert_eq!(r, Err(PrefilterError::Canceled));
        let ok = prefilter_pack(&path, &opts("zz", true), &AtomicBool::new(false)).unwrap();
        assert_eq!(ok.no_match.len(), 50);
        let _ = std::fs::remove_file(&path);
    }

    /// Reference implementation straight from the spec: canonicalize both sides, then substring.
    fn reference_contains(hay: &[u16], needle: &[u16], cs: bool) -> bool {
        let h: Vec<u16> = if cs { hay.to_vec() } else { hay.iter().map(|&u| canonicalize_unit(u)).collect() };
        let n: Vec<u16> = if cs { needle.to_vec() } else { needle.iter().map(|&u| canonicalize_unit(u)).collect() };
        h.windows(n.len()).any(|w| w == &n[..])
    }

    fn pool_unit() -> impl Strategy<Value = u16> {
        prop_oneof![
            Just(0x73u16), Just(0x53), Just(0x17F), Just(0x6B), Just(0x4B), Just(0x212A), Just(0x69), Just(0x130),
            Just(0xDF), Just(0xB5), Just(0x3BC), Just(0x39C), Just(0x3C2), Just(0x3C3), Just(0x3A3), Just(0xD800),
            Just(0xDC00), Just(0xD801), Just(0xDC28), Just(0x41), Just(0x61), any::<u16>(),
        ]
    }

    proptest! {
        #[test]
        fn search_agrees_with_reference(
            hay in proptest::collection::vec(pool_unit(), 0..40),
            needle in proptest::collection::vec(pool_unit(), 1..4),
            cs in any::<bool>(),
        ) {
            prop_assume!(!query_is_unfilterable(&needle));
            let mut h = hay.clone();
            let n = Needle::new(&needle, cs);
            prop_assert_eq!(n.found_in(&mut h), reference_contains(&hay, &needle, cs));
        }

        #[test]
        fn utf16le_text_equals_units(
            hay in proptest::collection::vec(pool_unit(), 0..30),
            needle in proptest::collection::vec(pool_unit(), 1..3),
            cs in any::<bool>(),
        ) {
            prop_assume!(!query_is_unfilterable(&needle));
            let mut bytes = vec![0xFF, 0xFE];
            bytes.extend(u16le(&hay));
            prop_assert_eq!(text_may_match(&bytes, &needle, cs), reference_contains(&hay, &needle, cs));
        }

        #[test]
        fn rigid_never_misses_a_utf8_or_utf16_occurrence(
            prefix in proptest::collection::vec(any::<u8>(), 0..9),
            word in "[a-zA-Z\u{17F}\u{212A}\u{3C3}\u{4E2D}]{1,4}",
            wide in any::<bool>(),
            cs in any::<bool>(),
        ) {
            let mut buf = prefix.clone();
            if wide { buf.extend(u16le(&units(&word))) } else { buf.extend(word.as_bytes()) }
            prop_assert!(rigid_may_match(&buf, &units(&word), cs));
        }
    }
}
