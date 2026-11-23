//! Per-file text analyses that `findPackTableReferencesOptimized` drives while it walks a pack: script listener
//! names, XML and Lua syntax errors and the file-to-file reference registry. One pass per pack, independent of the
//! other packs, so packs run in parallel; the cross-pack work (collisions, reference filtering) happens afterwards.
use std::collections::HashSet;

use rayon::prelude::*;
use whmm_core::lua_check::check_lua_many;
use whmm_core::pack::{PackReader, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::xml_check::{check_files, Kind};

use crate::js::{is_js_whitespace, lower};
use crate::model::PackData;
use crate::result::{FileAnalysisError, FileToFileReference, ScriptListener, XmlFallbackFile};

/// Everything one pack contributes, in file order.
#[derive(Debug, Default)]
pub struct PackAnalysis {
    /// `(packed file name, error)`.
    pub errors: Vec<(String, FileAnalysisError)>,
    /// `(packed file name, listeners in match order)`, only files with at least one listener.
    pub listeners: Vec<(String, Vec<ScriptListener>)>,
    /// Names passed to `core:remove_listener` anywhere in the pack.
    pub removed_listeners: Vec<String>,
    /// `(packed file name, references that are not in this pack)`, only files with at least one.
    pub missing_refs: Vec<(String, Vec<FileToFileReference>)>,
    pub xml_fallbacks: Vec<XmlFallbackFile>,
    pub warnings: Vec<String>,
}

fn xml_kind(name: &str) -> (Kind, &'static str) {
    if name.ends_with(".variantmeshdefinition") {
        (Kind::Vmd, "vmd")
    } else if name.ends_with(".wsmodel") {
        (Kind::Wsmodel, "wsmodel")
    } else if name.ends_with(".xml.material") {
        (Kind::Material, "material")
    } else {
        (Kind::Xml, "xml")
    }
}

fn is_xml_name(name: &str) -> bool {
    name.ends_with(".xml") || name.ends_with(".xml.material") || name.ends_with(".variantmeshdefinition") || name.ends_with(".wsmodel")
}

/// `decodePackedTextBuffer` to UTF-16 units: a FF FE prefix selects UTF-16LE, everything else is lossy UTF-8.
fn decode_xml(buf: &[u8]) -> Vec<u16> {
    if buf.len() >= 2 && buf[0] == 0xff && buf[1] == 0xfe {
        buf[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect()
    } else {
        String::from_utf8_lossy(buf).encode_utf16().collect()
    }
}

fn read_payload(reader: &PackReader, entry: u32) -> Result<Vec<u8>, String> {
    reader.read_payload(entry as usize, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).map_err(|e| e.0)
}

/// Units of XML text held at once while checking (bounds memory for a vanilla pack with thousands of files).
const XML_CHUNK_UNITS: usize = 32 * 1024 * 1024;

/// Runs the analyses over every `.lua` and XML-ish file of the pack. `check_wh3_listeners` is true for WH3 only.
pub fn analyse_pack(pack: &PackData, check_wh3_listeners: bool) -> PackAnalysis {
    let mut out = PackAnalysis::default();
    let Some(reader) = pack.reader.as_ref() else { return out };

    // Own file names, lower case: references are looked up there (`packedFilesNames` in `appendToFileToFileRegistry`).
    let mut own_names: Option<HashSet<String>> = None;

    // Lua first (they share nothing with XML), then XML, but results are merged back in file order below.
    let mut lua_files: Vec<(usize, String)> = Vec::new();
    let mut xml_files: Vec<(usize, Vec<u16>)> = Vec::new();
    let mut xml_units = 0usize;
    let mut per_file: Vec<Option<FileResult>> = (0..pack.files.len()).map(|_| None).collect();

    let flush_xml = |xml_files: &mut Vec<(usize, Vec<u16>)>, per_file: &mut Vec<Option<FileResult>>| {
        if xml_files.is_empty() {
            return;
        }
        let batch: Vec<(Kind, &[u16])> =
            xml_files.iter().map(|(i, units)| (xml_kind(&pack.files[*i].name).0, units.as_slice())).collect();
        let started = std::time::Instant::now();
        let results = check_files(&batch);
        if std::env::var_os("WHMM_COMPAT_TRACE").is_some() {
            eprintln!("[compat]     {} xml: {} files, {} ms", pack.name, batch.len(), started.elapsed().as_millis());
        }
        for ((i, _), result) in xml_files.iter().zip(results) {
            per_file[*i] = Some(FileResult::Xml(result));
        }
        xml_files.clear();
    };

    for (i, file) in pack.files.iter().enumerate() {
        let name = file.name.as_str();
        let is_lua = name.ends_with(".lua");
        let is_xml = is_xml_name(name);
        if !is_lua && !is_xml {
            continue;
        }
        let buf = match read_payload(reader, file.entry) {
            Ok(b) => b,
            Err(message) => {
                out.warnings.push(format!("Cannot read {name} in {}: {message}", pack.name));
                continue;
            }
        };
        if is_lua {
            let text = String::from_utf8_lossy(&buf).into_owned();
            if !text.is_empty() {
                lua_files.push((i, text));
            }
        } else {
            let units = decode_xml(&buf);
            if units.is_empty() {
                continue;
            }
            xml_units += units.len();
            xml_files.push((i, units));
            if xml_units >= XML_CHUNK_UNITS {
                flush_xml(&mut xml_files, &mut per_file);
                xml_units = 0;
            }
        }
    }
    flush_xml(&mut xml_files, &mut per_file);

    // Lua: listeners are scanned in parallel with the syntax check.
    let texts: Vec<&str> = lua_files.iter().map(|(_, t)| t.as_str()).collect();
    let lua_started = std::time::Instant::now();
    let verdicts = check_lua_many(&texts);
    let lua_ms = lua_started.elapsed().as_millis();
    let scans: Vec<LuaScan> = lua_files.par_iter().map(|(_, text)| scan_lua(text, check_wh3_listeners)).collect();
    if std::env::var_os("WHMM_COMPAT_TRACE").is_some() && !lua_files.is_empty() {
        let bytes: usize = lua_files.iter().map(|(_, t)| t.len()).sum();
        eprintln!("[compat]     {} lua: {} files, {} bytes, syntax {lua_ms} ms", pack.name, lua_files.len(), bytes);
    }
    for (((i, _), verdict), scan) in lua_files.iter().zip(verdicts).zip(scans) {
        per_file[*i] = Some(FileResult::Lua { syntax: verdict.err().map(|e| e.to_string()), scan });
    }

    for (i, result) in per_file.into_iter().enumerate() {
        let Some(result) = result else { continue };
        let file = &pack.files[i];
        match result {
            FileResult::Lua { syntax, scan } => {
                out.removed_listeners.extend(scan.removed);
                if !scan.listeners.is_empty() {
                    let listeners = scan
                        .listeners
                        .into_iter()
                        .map(|(value, position)| ScriptListener {
                            value,
                            pack_file_name: file.name.clone(),
                            pack_name: pack.name.clone(),
                            position,
                        })
                        .collect();
                    out.listeners.push((file.name.clone(), listeners));
                }
                if let Some(msg) = syntax {
                    let error = FileAnalysisError {
                        msg,
                        line_num: None,
                        col_num: None,
                        pack_name: pack.name.clone(),
                        pack_file_name: file.name.clone(),
                    };
                    push_error(&mut out.errors, &file.name, error);
                }
            }
            FileResult::Xml(check) => {
                if check.fallback {
                    out.xml_fallbacks.push(XmlFallbackFile {
                        pack_name: pack.name.clone(),
                        pack_file_name: file.name.clone(),
                        kind: xml_kind(&file.name).1.to_string(),
                    });
                    continue;
                }
                if let Some(values) = check.values {
                    let names = own_names.get_or_insert_with(|| pack.files.iter().map(|f| lower(&f.name)).collect());
                    let mut refs: Vec<FileToFileReference> = Vec::new();
                    for value in values {
                        let reference = lower(&String::from_utf16_lossy(&value).replace('/', "\\"));
                        if names.contains(&reference) {
                            continue;
                        }
                        let duplicate = refs.iter().any(|r| r.reference == reference);
                        if duplicate {
                            continue;
                        }
                        refs.push(FileToFileReference { reference, pack_name: pack.name.clone(), pack_file_name: file.name.clone() });
                    }
                    if !refs.is_empty() {
                        out.missing_refs.push((file.name.clone(), refs));
                    }
                } else if let Some(error) = check.error {
                    let error = FileAnalysisError {
                        msg: String::from_utf16_lossy(&error.msg),
                        line_num: Some(error.line),
                        col_num: error.col,
                        pack_name: pack.name.clone(),
                        pack_file_name: file.name.clone(),
                    };
                    push_error(&mut out.errors, &file.name, error);
                }
            }
        }
    }
    out
}

enum FileResult {
    Lua { syntax: Option<String>, scan: LuaScan },
    Xml(whmm_core::xml_check::FileCheck),
}

/// `pushFileError` / the Lua variant: an identical error on the same file is only recorded once.
fn push_error(errors: &mut Vec<(String, FileAnalysisError)>, file: &str, error: FileAnalysisError) {
    if errors.iter().any(|(f, e)| f == file && *e == error) {
        return;
    }
    errors.push((file.to_string(), error));
}

#[derive(Default)]
struct LuaScan {
    /// `(name, UTF-16 index of the match)`.
    listeners: Vec<(String, u32)>,
    removed: Vec<String>,
}

fn scan_lua(text: &str, check_listeners: bool) -> LuaScan {
    let mut scan = LuaScan::default();
    if !check_listeners {
        return scan;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    scan.removed = find_removed_listeners(&units);
    scan.listeners = find_add_listeners(&units);
    scan
}

fn starts_with_at(units: &[u16], at: usize, literal: &str) -> bool {
    literal.bytes().zip(at..).all(|(b, i)| i < units.len() && units[i] == u16::from(b))
}

fn skip_ws(units: &[u16], mut i: usize) -> usize {
    while i < units.len() && is_js_whitespace(units[i]) {
        i += 1;
    }
    i
}

fn is_quote(c: u16) -> bool {
    c == u16::from(b'\'') || c == u16::from(b'"')
}

/// After `core:<fn>\s*\(\s*['"]\s*`: the start of the group `[^'"]+` and the quote that ends it, honouring the
/// backtracking of the regular expression (a `\s*` that swallowed the whole group gives one character back).
fn group_span(units: &[u16], quote_at: usize) -> Option<(usize, usize)> {
    let ws_start = quote_at + 1;
    let ws_end = skip_ws(units, ws_start);
    let group_start = if ws_end < units.len() && !is_quote(units[ws_end]) {
        ws_end
    } else if ws_end > ws_start {
        ws_end - 1
    } else {
        return None;
    };
    let mut end = group_start;
    while end < units.len() && !is_quote(units[end]) {
        end += 1;
    }
    if end >= units.len() || end == group_start {
        return None;
    }
    Some((group_start, end))
}

/// `/core:add_listener\s*\(\s*['"]\s*([^'"]+)\s*['"]\s*,/g`: `(group 1, match index)`.
pub fn find_add_listeners(units: &[u16]) -> Vec<(String, u32)> {
    const HEAD: &str = "core:add_listener";
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        if units[i] != u16::from(b'c') || !starts_with_at(units, i, HEAD) {
            i += 1;
            continue;
        }
        let after = skip_ws(units, i + HEAD.len());
        let mut matched = None;
        if after < units.len() && units[after] == u16::from(b'(') {
            let q = skip_ws(units, after + 1);
            if q < units.len() && is_quote(units[q]) {
                if let Some((start, end)) = group_span(units, q) {
                    // The group ends at the closing quote; then `\s*['"]\s*,`.
                    let comma = skip_ws(units, end + 1);
                    if comma < units.len() && units[comma] == u16::from(b',') {
                        matched = Some((String::from_utf16_lossy(&units[start..end]), comma + 1));
                    }
                }
            }
        }
        match matched {
            Some((value, end)) => {
                out.push((value, i as u32));
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

/// `/core:remove_listener\s*\(\s*['"]\s*([^'"]+?)\s*['"]\s*\)/g`: the lazy group 1 of every match.
pub fn find_removed_listeners(units: &[u16]) -> Vec<String> {
    const HEAD: &str = "core:remove_listener";
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        if units[i] != u16::from(b'c') || !starts_with_at(units, i, HEAD) {
            i += 1;
            continue;
        }
        let after = skip_ws(units, i + HEAD.len());
        let mut matched = None;
        if after < units.len() && units[after] == u16::from(b'(') {
            let q = skip_ws(units, after + 1);
            if q < units.len() && is_quote(units[q]) {
                if let Some((start, end)) = group_span(units, q) {
                    let close = skip_ws(units, end + 1);
                    if close < units.len() && units[close] == u16::from(b')') {
                        // Lazy group: it stops before the whitespace that precedes the closing quote.
                        let mut group_end = end;
                        while group_end > start + 1 && is_js_whitespace(units[group_end - 1]) {
                            group_end -= 1;
                        }
                        matched = Some((String::from_utf16_lossy(&units[start..group_end]), close + 1));
                    }
                }
            }
        }
        match matched {
            Some((value, end)) => {
                out.push(value);
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn add_listener_regex() {
        let text = "x core:add_listener ( 'my_name' , function() end)\ncore:add_listener(\"other\",\n  a)";
        let found = find_add_listeners(&units(text));
        assert_eq!(found, vec![("my_name".to_string(), 2), ("other".to_string(), 50)]);
    }

    #[test]
    fn add_listener_keeps_whitespace_inside_group() {
        let found = find_add_listeners(&units("core:add_listener('a b  ',x)"));
        assert_eq!(found[0].0, "a b  ");
        assert!(find_add_listeners(&units("core:add_listener('nocomma')")).is_empty());
        assert!(find_add_listeners(&units("core:add_listener('unterminated, x")).is_empty());
        assert!(find_add_listeners(&units("core:add_listener('', x)")).is_empty());
    }

    #[test]
    fn remove_listener_regex() {
        let found = find_removed_listeners(&units("core:remove_listener( ' name '  ) core:remove_listener('b')core:remove_listener('c',1)"));
        assert_eq!(found, vec!["name".to_string(), "b".to_string()]);
    }

    #[test]
    fn utf16_positions() {
        let found = find_add_listeners(&units("\u{1F600}core:add_listener('n',x)"));
        assert_eq!(found[0].1, 2);
    }
}
