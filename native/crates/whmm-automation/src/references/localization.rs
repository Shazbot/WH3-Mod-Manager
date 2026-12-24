//! `loadLocalization` and `rowLocalizationKeys` of `localization.ts`: the loc text of the load order, mods over the
//! base game, with `{{tr:...}}` placeholders resolved and game markup removed.
use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;

use whmm_core::js::{is_js_whitespace, lower};

use super::rows::{js_text, RowRef, Session};
use super::store::{is_fatal, TableData};
use super::{Candidate, ProviderKind};
use crate::error::Result;
use crate::object;
use crate::policy::pack_file_path_key;
use crate::value::Value;

struct LocFile {
    candidate: Candidate,
    data: Arc<TableData>,
    text: Option<usize>,
}

/// A row of one of the files.
#[derive(Clone, Copy)]
struct Source {
    file: u32,
    row: u32,
}

/// `LocalizationEntry`.
pub struct Entry {
    pub loc_key: String,
    pub raw_text: Value,
    pub pack_path: String,
    pub file_path: String,
    pub row_index: usize,
    pub text: String,
}

impl Entry {
    pub fn value(&self) -> Value {
        object!(
            "locKey" => &self.loc_key,
            "rawText" => self.raw_text.clone(),
            "packPath" => &self.pack_path,
            "filePath" => &self.file_path,
            "rowIndex" => self.row_index,
            "text" => &self.text,
        )
    }
}

pub struct Localization {
    files: Vec<LocFile>,
    vanilla: HashMap<String, Source>,
    mods: HashMap<String, Source>,
}

/// Where `needle` (ASCII) next occurs at or after `from`, ignoring case. With `same_line`, only before a line break.
fn find(haystack: &str, needle: &str, from: usize, same_line: bool) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let needle = needle.as_bytes();
    let mut at = from;
    while at + needle.len() <= bytes.len() {
        if bytes[at..at + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(at);
        }
        if same_line
            && (matches!(bytes[at], b'\n' | b'\r')
                || bytes[at..].starts_with("\u{2028}".as_bytes())
                || bytes[at..].starts_with("\u{2029}".as_bytes()))
        {
            return None;
        }
        at += 1;
    }
    None
}

/// Every `open ... close` on one line, replaced by what `with` makes of the part between.
fn replace_spans(
    text: &str,
    open: &str,
    close: &str,
    mut with: impl FnMut(&str) -> String,
) -> String {
    let mut out = String::new();
    let (mut copied, mut from) = (0, 0);
    while let Some(start) = find(text, open, from, false) {
        let inner = start + open.len();
        match find(text, close, inner, true) {
            Some(end) => {
                out.push_str(&text[copied..start]);
                out.push_str(&with(&text[inner..end]));
                copied = end + close.len();
                from = copied;
            }
            None => from = start + 1,
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// The length of a `[[b]]`, `[[/i]]` or `[[col:...]]` tag at the start of `text`.
fn tag_length(text: &[u8]) -> Option<usize> {
    let mut at = 2;
    if !text.starts_with(b"[[") {
        return None;
    }
    if text.get(at) == Some(&b'/') {
        at += 1;
    }
    let rest = &text[at..];
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"col") {
        at += 3;
        if text.get(at) == Some(&b':') {
            let length = text[at + 1..].iter().position(|&b| b == b']')?;
            if length == 0 {
                return None;
            }
            at += 1 + length;
        }
    } else if matches!(rest.first(), Some(b'b' | b'B' | b'i' | b'I')) {
        at += 1;
    } else {
        return None;
    }
    text[at..].starts_with(b"]]").then_some(at + 2)
}

/// `stripGameMarkup`.
pub fn strip_game_markup(value: &str) -> String {
    let mut text = value.replace("\\n", "\n");
    if text.contains("[[") {
        text = replace_spans(&text, "[[img:", "]][[/img]]", |_| String::new());
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            match tag_length(&bytes[at..]) {
                Some(length) => at += length,
                None => {
                    out.push(bytes[at]);
                    at += 1;
                }
            }
        }
        text = String::from_utf8_lossy(&out).into_owned();
    }
    text.trim_matches(|c: char| u16::try_from(u32::from(c)).is_ok_and(is_js_whitespace))
        .to_string()
}

/// `resolveTextReplacements`.
fn resolve_replacements(text: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    if !text.contains("{{") {
        return text.to_string();
    }
    let named = |name: &str| {
        get(&format!("ui_text_replacements_localised_text_{name}"))
            .filter(|found| !found.is_empty())
            .or_else(|| get(name))
            .filter(|found| !found.is_empty())
    };
    replace_spans(text, "{{tr:", "}}", |capture| {
        let mut replacement = named(capture);
        // A replacement that is itself one placeholder is followed once.
        let nested = replacement
            .as_deref()
            .filter(|found| found.starts_with("{{tr:") && found.ends_with("}}") && found.len() >= 7)
            .map(|found| found[5..found.len() - 2].to_string())
            .filter(|key| !key.is_empty() && !key.contains(['\n', '\r', '\u{2028}', '\u{2029}']));
        if let Some(key) = nested {
            replacement = named(&key).or(replacement);
        }
        replacement.unwrap_or_else(|| capture.to_string())
    })
}

/// `matchesLookup`.
pub fn matches_lookup(value: &str, query: &str, contains: bool, case_sensitive: bool) -> bool {
    let test = |a: &str, b: &str| match contains {
        true => a.contains(b),
        false => a == b,
    };
    match case_sensitive {
        true => test(value, query),
        false => test(&lower(value), &lower(query)),
    }
}

impl Localization {
    fn raw_text(&self, source: Source) -> &Value {
        let file = &self.files[source.file as usize];
        file.text
            .and_then(|column| file.data.rows[source.row as usize].get(column))
            .unwrap_or(&Value::Null)
    }

    fn raw_string(&self, key: &str) -> Option<String> {
        let source = self.mods.get(key).or_else(|| self.vanilla.get(key))?;
        Some(js_text(self.raw_text(*source)))
    }

    fn text_of(&self, source: Source) -> String {
        let raw = js_text(self.raw_text(source));
        strip_game_markup(&resolve_replacements(&raw, &|key| self.raw_string(key)))
    }

    fn entry_for(
        &self,
        session: &Session,
        key: &str,
        source: Source,
        text: Option<String>,
    ) -> Entry {
        let file = &self.files[source.file as usize];
        let raw = self.raw_text(source);
        Entry {
            loc_key: key.to_string(),
            raw_text: match raw {
                Value::Null => Value::from(""),
                other => other.clone(),
            },
            pack_path: session.store.pack_path(file.candidate).to_string(),
            file_path: session.store.entry_name(file.candidate).to_string(),
            row_index: source.row as usize,
            text: text.unwrap_or_else(|| self.text_of(source)),
        }
    }

    pub fn get(&self, session: &Session, key: &str) -> Option<Entry> {
        let source = *self.mods.get(key).or_else(|| self.vanilla.get(key))?;
        Some(self.entry_for(session, key, source, None))
    }

    /// `get(key)?.text`.
    pub fn text(&self, key: &str) -> Option<String> {
        let source = *self.mods.get(key).or_else(|| self.vanilla.get(key))?;
        Some(self.text_of(source))
    }

    /// The effective entries `keep` accepts. It is given the key and, when `with_text`, the resolved text.
    pub fn filter(
        &self,
        session: &Session,
        with_text: bool,
        keep: impl Fn(&str, &str) -> bool + Sync,
    ) -> Result<Vec<Entry>> {
        let all: Vec<(&str, Source)> = self
            .vanilla
            .iter()
            .filter(|(key, _)| !self.mods.contains_key(*key))
            .chain(self.mods.iter())
            .map(|(key, source)| (key.as_str(), *source))
            .collect();
        let cancel = &session.store.context.cancel;
        let found: Vec<(&str, Source, Option<String>)> = all
            .par_iter()
            .filter_map(|&(key, source)| {
                if cancel.is_cancelled() {
                    return None;
                }
                let text = with_text.then(|| self.text_of(source));
                keep(key, text.as_deref().unwrap_or_default()).then_some((key, source, text))
            })
            .collect();
        session.check()?;
        Ok(found
            .into_iter()
            .map(|(key, source, text)| self.entry_for(session, key, source, text))
            .collect())
    }
}

/// `loadLocalization`.
pub fn load(session: &mut Session) -> Result<Localization> {
    let store = session.store;
    // Every loc entry in load order, and whether its path is duplicated in its pack.
    let mut entries: Vec<(Candidate, ProviderKind, bool)> = Vec::new();
    for kind in [ProviderKind::Vanilla, ProviderKind::Mod] {
        for (provider, source) in store.env.providers.iter().enumerate() {
            if source.kind != kind {
                continue;
            }
            for (entry, packed) in source.pack.index().entries.iter().enumerate() {
                if !packed.name.to_lowercase().ends_with(".loc") {
                    continue;
                }
                let same = store
                    .env
                    .assets
                    .get(&pack_file_path_key(&packed.name))
                    .iter()
                    .filter(|c| c.provider as usize == provider)
                    .count();
                let candidate = Candidate {
                    provider: provider as u32,
                    entry: entry as u32,
                };
                entries.push((candidate, kind, same != 1));
            }
        }
    }
    entries.par_iter().for_each(|&(candidate, _, duplicated)| {
        if !duplicated && !store.context.cancel.is_cancelled() {
            // A failure is reported by the load that follows.
            let _ = store.table(candidate);
        }
    });

    let mut localization = Localization {
        files: Vec::new(),
        vanilla: HashMap::new(),
        mods: HashMap::new(),
    };
    for (candidate, kind, duplicated) in entries {
        session.check()?;
        let name = store.entry_name(candidate);
        if duplicated {
            session.complete = false;
            session.warn(
                "AMBIGUOUS_LOC_FILE",
                "Duplicate localization file path was excluded",
                Some(name),
            );
            continue;
        }
        let data = match store.table(candidate) {
            Ok(data) => data,
            Err(error) if is_fatal(&error) => return Err(error),
            Err(error) => {
                session.complete = false;
                session.warn("INVALID_LOC_FILE", error.message, Some(name));
                continue;
            }
        };
        let file = localization.files.len() as u32;
        let key = data.column("key");
        let text = data.column("text");
        let destination = match kind {
            ProviderKind::Vanilla => &mut localization.vanilla,
            ProviderKind::Mod => &mut localization.mods,
        };
        for (row, cells) in data.rows.iter().enumerate() {
            let loc_key = key
                .and_then(|column| cells.get(column))
                .map_or_else(String::new, js_text);
            if loc_key.is_empty() {
                continue;
            }
            destination.insert(
                loc_key,
                Source {
                    file,
                    row: row as u32,
                },
            );
        }
        localization.files.push(LocFile {
            candidate,
            data,
            text,
        });
    }
    Ok(localization)
}

/// `getLocKeyColumns`: the columns whose values end a row's loc keys.
fn loc_key_columns(data: &TableData) -> Vec<i64> {
    if !data.extra.localised_key_order.is_empty() {
        return data.extra.localised_key_order.clone();
    }
    data.version
        .fields
        .iter()
        .position(|field| field.is_key)
        .map(|column| vec![column as i64])
        .unwrap_or_default()
}

/// `rowLocalizationKeys`: each localised column of the row with its loc key.
pub fn row_loc_keys(row: &RowRef) -> Vec<(String, String)> {
    let columns = loc_key_columns(&row.data);
    if columns.is_empty() {
        return Vec::new();
    }
    let mut suffix = String::new();
    for column in columns {
        let cell = usize::try_from(column)
            .ok()
            .and_then(|column| row.cells().get(column));
        match cell {
            Some(value) if *value != Value::Null => suffix.push_str(&js_text(value)),
            _ => return Vec::new(),
        }
    }
    let table = row.logical.strip_prefix("db\\").unwrap_or(&row.logical);
    let table = table.strip_suffix("_tables").unwrap_or(table);
    row.data
        .extra
        .localised_fields
        .iter()
        .map(|field| (field.clone(), format!("{table}_{field}_{suffix}")))
        .collect()
}
