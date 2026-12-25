//! The pure rules of the Visuals file session (S17-1b): which pack names are searchable, how per-pack lists merge,
//! the pack priority order, the `.variantmeshdefinition` completion rule, the packed-text decoder and the search
//! paging of `searchVisualsFiles`. No I/O; `whmm-backend::visuals_session` drives these over real packs.
//!
//! Priority (user decision D-PRIORITY, 2026-12-09): the FIRST sorted mod wins, then `data.pack`, then the
//! `variants*.pack` files from the last down (today's relative vanilla order). The TypeScript resolver let the last
//! sorted mod win; that is the one deliberate difference.
use std::collections::HashMap;

use serde_json::Value;
use whmm_core::collation;
use whmm_core::js::lower;

use super::{normalize_pack_file_path, to_variant_mesh_definition_path};

/// `getVisualsFileExtension`: the five searchable kinds, in its precedence.
pub fn file_extension(name: &str) -> Option<&'static str> {
    let lowered = lower(name);
    [".xml.material", ".variantmeshdefinition", ".wsmodel", ".rigid_model_v2", ".dds"]
        .into_iter()
        .find(|suffix| lowered.ends_with(suffix))
        .map(|suffix| &suffix[1..])
}

/// `getVisualsFilesFromNames`: the names that have a searchable extension, with their original spelling.
pub fn visuals_file_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    names.into_iter().filter(|name| file_extension(name).is_some()).map(str::to_string).collect()
}

/// One entry of the merged file list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualsFile {
    /// The winning pack's spelling.
    pub path: String,
    pub ext: &'static str,
    /// `normalizePackFilePathKey(path)`, what a search matches against.
    pub key: String,
}

/// `normalizePackFilePathKey`.
pub fn path_key(value: &str) -> String {
    lower(&normalize_pack_file_path(value))
}

/// `mergeVisualsFileContributions`: contributions are given low to high priority; a later one replaces an earlier
/// one with the same `path.replace("/", "\\").toLowerCase()` key (keeping the first position, taking the later
/// spelling); the result is sorted with `localeCompare(..., "en")` (`whmm_core::collation`, exact for ASCII), stable.
pub fn merge_file_contributions<'a>(contributions: impl IntoIterator<Item = &'a [String]>) -> Vec<VisualsFile> {
    let mut files: Vec<&'a str> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for contribution in contributions {
        for path in contribution {
            let key = lower(&path.replace('/', "\\"));
            match by_key.get(&key) {
                Some(&index) => files[index] = path,
                None => {
                    by_key.insert(key, files.len());
                    files.push(path);
                }
            }
        }
    }
    files.sort_by(|a, b| collation::compare(a, b));
    files
        .into_iter()
        .filter_map(|path| {
            Some(VisualsFile { path: path.to_string(), ext: file_extension(path)?, key: path_key(path) })
        })
        .collect()
}

/// The packs of a session in file-list contribution order, low to high priority: the vanilla packs as given (low to
/// high), then the mods from the last sorted to the first, so the first sorted mod is applied last and wins. `true`
/// marks a mod.
pub fn contribution_order<'a>(vanilla_low_to_high: &'a [String], mods_sorted: &'a [String]) -> Vec<(&'a str, bool)> {
    vanilla_low_to_high
        .iter()
        .map(|path| (path.as_str(), false))
        .chain(mods_sorted.iter().rev().map(|path| (path.as_str(), true)))
        .collect()
}

/// The order a resolve tries the packs: the preferred pack first when it is one of the session's packs (exact
/// string), then the mods in sorted order, then the vanilla packs from the highest priority down.
pub fn search_order<'a>(
    mods_sorted: &'a [String],
    vanilla_low_to_high: &'a [String],
    preferred: Option<&str>,
) -> Vec<&'a str> {
    let all: Vec<&'a str> =
        mods_sorted.iter().map(String::as_str).chain(vanilla_low_to_high.iter().rev().map(String::as_str)).collect();
    let preferred = preferred.filter(|preferred| !preferred.is_empty());
    match preferred.and_then(|preferred| all.iter().copied().find(|path| *path == preferred)) {
        Some(found) => {
            let mut ordered = vec![found];
            ordered.extend(all.iter().copied().filter(|path| *path != found));
            ordered
        }
        None => all,
    }
}

/// `/\.[a-z0-9_]+$/i` over an already lower-cased string.
fn ends_with_dot_extension(lowered: &str) -> bool {
    let tail = lowered.trim_end_matches(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    tail.len() < lowered.len() && tail.ends_with('.')
}

/// The path a resolve looks for: `normalizePackFilePath(fileName)`, and with `variant_mesh_definition_fallback` the
/// `.variantmeshdefinition` completion unless the name already has another extension (any `.` plus word characters
/// counts, so `emp.ch.karl` is left alone). Empty when the name is empty after normalizing.
pub fn requested_path(file_name: &str, variant_mesh_definition_fallback: bool) -> String {
    let requested = normalize_pack_file_path(file_name);
    if requested.is_empty() || !variant_mesh_definition_fallback {
        return requested;
    }
    let lowered = lower(&requested);
    if ends_with_dot_extension(&lowered) && !lowered.ends_with(".variantmeshdefinition") {
        return requested;
    }
    to_variant_mesh_definition_path(&requested)
}

/// `decodePackedFileText` for a read buffer: `FF FE` is UTF-16LE (an odd trailing byte is dropped), `EF BB BF` is
/// stripped, anything else is UTF-8 with invalid bytes replaced. (Lone UTF-16 surrogates become U+FFFD; a Rust string
/// cannot hold them.)
pub fn decode_packed_file_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)).into_owned()
}

/// JavaScript `ToNumber` for an argument that arrived as JSON (`NaN` arrives as `null`).
pub fn js_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(flag) => f64::from(u8::from(*flag)),
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::String(text) => string_to_number(text),
        Value::Array(items) => match items.as_slice() {
            [] => 0.0,
            [single] => js_number(&Value::String(match single {
                Value::Null => String::new(),
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })),
            _ => f64::NAN,
        },
        Value::Object(_) => f64::NAN,
    }
}

// Not core::js `Number`: trims U+0085, accepts "+-1" and "0x+1", radix literals past u64 give NaN.
/// `Number(text)` for the forms a caller would send: decimal, exponent, `0x`/`0o`/`0b`, `Infinity`, blank is 0.
fn string_to_number(text: &str) -> f64 {
    // Not core::js trim: Rust whitespace plus U+FEFF, so U+0085 is trimmed too.
    let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if trimmed.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    let (sign, body) = match trimmed.as_bytes()[0] {
        b'-' => (-1.0, &trimmed[1..]),
        b'+' => (1.0, &trimmed[1..]),
        _ => (1.0, trimmed),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    let plain = body.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if !plain || body.starts_with(['e', 'E']) {
        return f64::NAN;
    }
    body.parse::<f64>().map_or(f64::NAN, |n| sign * n)
}

/// `Array.prototype.slice(start, end)` bounds for non-negative `start`: both are truncated, then clamped.
fn slice_bounds(start: f64, end: f64, len: usize) -> (usize, usize) {
    let clamp = |value: f64| -> usize {
        if value.is_nan() {
            0
        } else {
            value.trunc().min(len as f64).max(0.0) as usize
        }
    };
    let (start, end) = (clamp(start), clamp(end));
    (start, end.max(start))
}

/// `searchVisualsFiles`: a case-insensitive substring match of the normalized query over the file keys (an empty
/// query matches all), then `slice(offset, offset + limit)` with `offset = Math.max(0, offset || 0)` and
/// `limit = Math.max(1, Math.min(1000, limit || 1000))`. Returns the total match count and the page.
pub fn search_files<'a>(
    files: &'a [VisualsFile],
    query: &str,
    offset: Option<&Value>,
    limit: Option<&Value>,
) -> (usize, Vec<&'a VisualsFile>) {
    let query = path_key(query);
    let matches: Vec<&VisualsFile> =
        files.iter().filter(|file| query.is_empty() || file.key.contains(&query)).collect();
    // `value || fallback`: a falsy value (0, NaN, "", null, false) takes the fallback.
    let truthy = |value: Option<&Value>, fallback: f64| -> f64 {
        let number = value.map_or(0.0, js_number);
        let falsy = match value {
            None | Some(Value::Null) | Some(Value::Bool(false)) => true,
            Some(Value::String(text)) => text.is_empty(),
            Some(Value::Number(_)) => number == 0.0 || number.is_nan(),
            Some(_) => false,
        };
        if falsy {
            fallback
        } else {
            number
        }
    };
    // `Math.max`/`Math.min` with a NaN (an array or object argument) give NaN; slice then reads it as 0.
    let safe_offset = js_max(0.0, truthy(offset, 0.0));
    let safe_limit = js_max(1.0, js_min(1000.0, truthy(limit, 1000.0)));
    let (start, end) = slice_bounds(safe_offset, safe_offset + safe_limit, matches.len());
    (matches.len(), matches[start..end].to_vec())
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn strings(files: &[&VisualsFile]) -> Vec<String> {
        files.iter().map(|f| f.path.clone()).collect()
    }

    #[test]
    fn extension_precedence_and_filter() {
        assert_eq!(file_extension("a\\B.XML.MATERIAL"), Some("xml.material"));
        assert_eq!(file_extension("a.VariantMeshDefinition"), Some("variantmeshdefinition"));
        assert_eq!(file_extension("a.wsmodel"), Some("wsmodel"));
        assert_eq!(file_extension("a.rigid_model_v2"), Some("rigid_model_v2"));
        assert_eq!(file_extension("a.DDS"), Some("dds"));
        assert_eq!(file_extension("a.material"), None);
        assert_eq!(file_extension("a.xml"), None);
        assert_eq!(file_extension("dds"), None);
        assert_eq!(visuals_file_names(["x.dds", "x.txt", "Y.WSMODEL"]), ["x.dds", "Y.WSMODEL"]);
    }

    #[test]
    fn merge_later_wins_keeps_spelling_and_sorts() {
        let low = names(&["a\\Same.dds", "a\\only_low.dds"]);
        let high = names(&["A/SAME.DDS", "b\\only_high.wsmodel"]);
        let merged = merge_file_contributions([low.as_slice(), high.as_slice()]);
        let paths: Vec<&str> = merged.iter().map(|f| f.path.as_str()).collect();
        // the forward slash key equals the backslash key; the later spelling is kept
        assert_eq!(paths, ["A/SAME.DDS", "a\\only_low.dds", "b\\only_high.wsmodel"]);
        assert_eq!(merged[0].ext, "dds");
        assert_eq!(merged[0].key, "a\\same.dds");
    }

    #[test]
    fn first_sorted_mod_is_applied_last_and_wins_the_spelling() {
        let vanilla = names(&["v1.pack", "v2.pack"]);
        let mods = names(&["!!a.pack", "b.pack"]);
        let order = contribution_order(&vanilla, &mods);
        assert_eq!(order, [("v1.pack", false), ("v2.pack", false), ("b.pack", true), ("!!a.pack", true)]);
        let (a, b) = (names(&["WM_Spell.dds"]), names(&["wm_spell.dds"]));
        // contributions in `order`: b first, then !!a
        let merged = merge_file_contributions([b.as_slice(), a.as_slice()]);
        assert_eq!(merged[0].path, "WM_Spell.dds");
    }

    #[test]
    fn search_order_without_and_with_a_preferred_pack() {
        let vanilla = names(&["variants.pack", "variants2.pack", "data.pack"]);
        let mods = names(&["!!a.pack", "!a.pack", "b.pack"]);
        assert_eq!(
            search_order(&mods, &vanilla, None),
            ["!!a.pack", "!a.pack", "b.pack", "data.pack", "variants2.pack", "variants.pack"]
        );
        assert_eq!(
            search_order(&mods, &vanilla, Some("b.pack")),
            ["b.pack", "!!a.pack", "!a.pack", "data.pack", "variants2.pack", "variants.pack"]
        );
        assert_eq!(search_order(&mods, &vanilla, Some("variants.pack"))[0], "variants.pack");
        // exact string only: another case, an unknown pack and an empty string are ignored
        for ignored in ["B.PACK", "c:\\nope.pack", ""] {
            assert_eq!(search_order(&mods, &vanilla, Some(ignored)), search_order(&mods, &vanilla, None), "{ignored}");
        }
    }

    #[test]
    fn requested_path_rules() {
        assert_eq!(requested_path("/wm//All  ", false), "wm\\All");
        assert_eq!(requested_path("", true), "");
        assert_eq!(requested_path("\\ ", true), "");
        assert_eq!(
            requested_path("wm_all", true),
            "variantmeshes\\variantmeshdefinitions\\wm_all.variantmeshdefinition"
        );
        // another extension is kept, a dotted name counts as having one, and a vmd is completed to its folder
        assert_eq!(requested_path("a\\b.dds", true), "a\\b.dds");
        assert_eq!(requested_path("emp.ch.karl", true), "emp.ch.karl");
        assert_eq!(requested_path("a.", true), "variantmeshes\\variantmeshdefinitions\\a..variantmeshdefinition");
        assert_eq!(
            requested_path("variantmeshes\\x.VARIANTMESHDEFINITION", true),
            "variantmeshes\\variantmeshdefinitions\\x.VARIANTMESHDEFINITION"
        );
        assert_eq!(requested_path("x.é", true), "variantmeshes\\variantmeshdefinitions\\x.é.variantmeshdefinition");
        assert_eq!(requested_path("x.K_1", true), "x.K_1");
    }

    #[test]
    fn text_decoder_rules() {
        assert_eq!(decode_packed_file_text(b"plain"), "plain");
        assert_eq!(decode_packed_file_text(&[0xEF, 0xBB, 0xBF, b'a', b'b']), "ab");
        assert_eq!(decode_packed_file_text(&[0xEF, 0xBB, b'a']), "\u{fffd}a");
        // UTF-16LE with a BOM, and an odd trailing byte dropped
        assert_eq!(decode_packed_file_text(&[0xFF, 0xFE, b'h', 0, 0xE9, 0, 0x7F]), "h\u{e9}");
        assert_eq!(decode_packed_file_text(&[0xFF, 0xFE]), "");
        assert_eq!(decode_packed_file_text(&[0xFF]), "\u{fffd}");
        // UTF-16BE is not detected
        assert_eq!(decode_packed_file_text(&[0xFE, 0xFF, 0, b'a']), "\u{fffd}\u{fffd}\0a");
        assert_eq!(decode_packed_file_text(b""), "");
        assert_eq!(decode_packed_file_text(&[b'a', 0xFF, b'b']), "a\u{fffd}b");
    }

    fn list(count: usize) -> Vec<VisualsFile> {
        (0..count)
            .map(|i| VisualsFile { path: format!("f{i:03}.dds"), ext: "dds", key: format!("f{i:03}.dds") })
            .collect()
    }

    fn page(files: &[VisualsFile], offset: Option<Value>, limit: Option<Value>) -> (usize, Vec<String>) {
        let (total, results) = search_files(files, "", offset.as_ref(), limit.as_ref());
        (total, strings(&results))
    }

    #[test]
    fn paging_clamps_like_the_handler() {
        let files = list(1200);
        let count = |offset: Option<Value>, limit: Option<Value>| page(&files, offset, limit).1.len();
        assert_eq!(count(None, None), 1000);
        assert_eq!(count(Some(json!(0)), Some(json!(0))), 1000, "limit 0 is 1000");
        assert_eq!(count(Some(json!(0)), Some(json!(null))), 1000, "NaN arrives as null");
        assert_eq!(count(Some(json!(0)), Some(json!(-3))), 1, "negative is 1");
        assert_eq!(count(Some(json!(0)), Some(json!(5000))), 1000);
        assert_eq!(count(Some(json!(0)), Some(json!(2.7))), 2);
        assert_eq!(count(Some(json!(0)), Some(json!(0.5))), 1, "Math.max(1, 0.5) is 1");
        assert_eq!(count(Some(json!(0)), Some(json!("2"))), 2, "numeric strings work");
        assert_eq!(page(&files, Some(json!("3")), Some(json!("2"))).1, ["f003.dds", "f004.dds"]);
        assert_eq!(page(&files, Some(json!(2.7)), Some(json!(5))).1[0], "f002.dds");
        assert_eq!(page(&files, Some(json!(2.7)), Some(json!(5))).1.len(), 5);
        assert_eq!(page(&files, Some(json!(0.9)), Some(json!(3))).1, ["f000.dds", "f001.dds", "f002.dds"]);
        assert_eq!(page(&files, Some(json!(-4)), Some(json!(3))).1[0], "f000.dds");
        assert_eq!(page(&files, Some(json!(null)), Some(json!(3))).1[0], "f000.dds");
        assert_eq!(page(&files, Some(json!(999)), Some(json!(10))).1.len(), 10);
        assert_eq!(page(&files, Some(json!(1195)), Some(json!(10))).1.len(), 5);
        assert_eq!(page(&files, Some(json!(5000)), Some(json!(10))), (1200, Vec::new()));
        assert_eq!(page(&files, Some(json!("Infinity")), None).1.len(), 0);
        assert_eq!(page(&files, Some(json!(true)), Some(json!(1))).1, ["f001.dds"], "true is 1");
        assert!(
            page(&files, Some(json!("abc")), Some(json!(2))).1.is_empty(),
            "a NaN offset makes slice(NaN, NaN) empty"
        );
    }

    #[test]
    fn query_is_a_normalized_case_insensitive_substring() {
        let files = vec![
            VisualsFile { path: "a\\WM_All.dds".into(), ext: "dds", key: path_key("a\\WM_All.dds") },
            VisualsFile { path: "a\\other.dds".into(), ext: "dds", key: path_key("a\\other.dds") },
        ];
        for query in ["wm_all", "WM_ALL", "  wm_all  ", "A/wm_", "\\wm_all", ".DDS"] {
            assert!(!search_files(&files, query, None, None).1.is_empty(), "{query}");
        }
        assert_eq!(search_files(&files, "", None, None).0, 2);
        assert_eq!(search_files(&files, "zzz", None, None), (0, Vec::new()));
    }

    #[test]
    fn js_number_forms() {
        assert_eq!(js_number(&json!(" 12 ")), 12.0);
        assert_eq!(js_number(&json!("0x10")), 16.0);
        assert_eq!(js_number(&json!("1e2")), 100.0);
        assert_eq!(js_number(&json!("")), 0.0);
        assert!(js_number(&json!("1 2")).is_nan());
        assert!(js_number(&json!("e5")).is_nan());
        assert_eq!(js_number(&json!("-Infinity")), f64::NEG_INFINITY);
        assert_eq!(js_number(&json!([7])), 7.0);
        assert!(js_number(&json!({})).is_nan());
        assert!(js_number(&json!([1, 2])).is_nan());
    }
}
