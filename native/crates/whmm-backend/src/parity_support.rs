// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Shared helpers of the flow and native patch parity replays (`flow_parity_tests`, `native_patch_parity_tests`): the
//! frozen fixture folders, their hash manifest, the deep comparison and the temp path labels.
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use whmm_core::sha256::sha256_hex;

pub(crate) fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test/fixtures")
}

pub(crate) fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    parse_json(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The stand-in of a lone surrogate `\udXXX`, which a Rust string cannot hold.
const SURROGATE_STAND_IN: u32 = 0x10_F000;

/// JSON that may escape lone surrogates: each becomes a private-use stand-in (`utf16_units` turns it back).
pub(crate) fn parse_json(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(text).or_else(|_| serde_json::from_str(&stand_in_surrogates(text)))
}

fn stand_in_surrogates(text: &str) -> String {
    let unit_at = |at: usize| {
        let escape = text.get(at..at + 6)?.strip_prefix("\\u")?;
        u32::from_str_radix(escape, 16).ok().filter(|unit| (0xD800..0xE000).contains(unit))
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = text[at..].find('\\') {
        out.push_str(&text[at..at + found]);
        at += found;
        match unit_at(at) {
            // A pair stays as it is.
            Some(high) if high < 0xDC00 && unit_at(at + 6).is_some_and(|low| low >= 0xDC00) => {
                out.push_str(&text[at..at + 12]);
                at += 12;
            }
            Some(unit) => {
                out.push(char::from_u32(SURROGATE_STAND_IN + unit - 0xD800).unwrap());
                at += 6;
            }
            // Any other escape, `\\\\` included, is skipped whole.
            None => {
                let length = 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8);
                out.push_str(&text[at..at + length]);
                at += length;
            }
        }
    }
    out.push_str(&text[at..]);
    out
}

pub(crate) fn utf16_units(value: &str) -> Vec<u16> {
    let mut units = Vec::new();
    for c in value.chars() {
        match u32::from(c).checked_sub(SURROGATE_STAND_IN) {
            Some(offset) if offset < 0x800 => units.push(0xD800 + offset as u16),
            _ => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
        }
    }
    units
}

/// Every file under `directory`, by forward-slash path relative to it.
pub(crate) fn files_below(directory: &Path) -> Vec<String> {
    fn walk(directory: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let relative = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &format!("{relative}/"), out);
            } else {
                out.push(relative);
            }
        }
    }
    let mut out = Vec::new();
    walk(directory, "", &mut out);
    out.sort();
    out
}

/// The case folders of `root`, after checking every file against `manifest.json` (no file missing, changed or extra)
/// and that there are exactly `expected` cases, each with the files `required` names.
pub(crate) fn frozen_cases(root: &Path, expected: usize, required: &[&str]) -> Vec<String> {
    let manifest = read_json(&root.join("manifest.json"));
    let manifest = manifest["files"].as_object().expect("manifest files");
    let files: Vec<String> = files_below(root).into_iter().filter(|file| file != "manifest.json").collect();
    let listed: Vec<&String> = manifest.keys().collect();
    assert_eq!(files.iter().collect::<Vec<_>>(), listed, "{}: files differ from manifest.json", root.display());
    for file in &files {
        let hash = sha256_hex(&fs::read(root.join(file)).unwrap());
        assert_eq!(manifest[file].as_str(), Some(hash.as_str()), "{}: {file} differs from manifest.json", root.display());
    }
    let mut cases: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    cases.sort();
    assert_eq!(cases.len(), expected, "{}: case count", root.display());
    for case in &cases {
        for file in required {
            assert!(root.join(case).join(file).is_file(), "{case}: {file} is missing");
        }
    }
    cases
}

/// Deep equality; the first difference as `$.a[0]: actual vs expected`. Numbers compare by value. With `matchers`, an
/// expected `"<any>"` accepts any present value and `"<text-prefix:p>"` any non-empty text starting with `p`.
pub(crate) fn difference(actual: &Value, expected: &Value, matchers: bool) -> Option<String> {
    walk_difference(Some(actual), Some(expected), matchers, "$")
}

fn walk_difference(actual: Option<&Value>, expected: Option<&Value>, matchers: bool, at: &str) -> Option<String> {
    let differs = || {
        let show = |value: Option<&Value>| value.map_or("(absent)".to_string(), |value| value.to_string().chars().take(300).collect());
        Some(format!("{at}: got {} expected {}", show(actual), show(expected)))
    };
    if let Some(Value::String(text)) = expected {
        if matchers && text == "<any>" {
            return if actual.is_some() { None } else { differs() };
        }
        if let Some(prefix) = text.strip_prefix("<text-prefix:").and_then(|rest| rest.strip_suffix('>')).filter(|_| matchers) {
            return match actual {
                Some(Value::String(found)) if !found.is_empty() && found.starts_with(prefix) => None,
                _ => differs(),
            };
        }
    }
    match (actual, expected) {
        (Some(Value::Array(a)), Some(Value::Array(e))) if a.len() == e.len() => {
            a.iter().zip(e).enumerate().find_map(|(index, (a, e))| walk_difference(Some(a), Some(e), matchers, &format!("{at}[{index}]")))
        }
        (Some(Value::Object(a)), Some(Value::Object(e))) => e
            .keys()
            .chain(a.keys().filter(|key| !e.contains_key(*key)))
            .find_map(|key| walk_difference(a.get(key), e.get(key), matchers, &format!("{at}.{key}"))),
        (Some(Value::Number(a)), Some(Value::Number(e))) if a.as_f64() == e.as_f64() => None,
        (Some(Value::Number(_)), _) => differs(),
        (a, e) if a == e => None,
        _ => differs(),
    }
}

/// Replaces every occurrence of `needle` (ASCII case-insensitive) with `label`; with `eat_separator`, a `\` or `/` that
/// follows it goes too.
pub(crate) fn replace_ignoring_case(text: &str, needle: &str, label: &str, eat_separator: bool) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    let (haystack, needle) = (text.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = haystack[at..].find(&needle) {
        out.push_str(&text[at..at + found]);
        out.push_str(label);
        at += found + needle.len();
        if eat_separator && matches!(text.as_bytes().get(at), Some(b'\\' | b'/')) {
            at += 1;
        }
    }
    out.push_str(&text[at..]);
    out
}
