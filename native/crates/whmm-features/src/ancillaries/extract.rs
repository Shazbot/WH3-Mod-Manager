//! The ancillary tables and loc keys of one pack source (`readAncillariesSourceFromPacks`): per table the table files
//! in order as [`Chunk`]s (all columns, `schemaRowToRecord` text) and the loc entries the builder can need, recorded
//! from the pack's own loc lookup so the loc tries are never kept.
use super::js_trim;
use crate::input::{PackTables, TableSpec, ALL_COLUMNS};
use crate::unit_viewer::extract::{Chunk, Row};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ANCILLARY_TABLES: [&str; 8] = [
    "ancillaries_tables",
    "ancillary_info_tables",
    "ancillary_types_tables",
    "ancillary_uniqueness_groupings_tables",
    "ancillaries_categories_tables",
    "ancillaries_subcategories_tables",
    "ancillary_to_effects_tables",
    "effects_tables",
];

pub const T_ANCILLARIES: usize = 0;
pub const T_INFO: usize = 1;
pub const T_TYPES: usize = 2;
pub const T_GROUPINGS: usize = 3;
pub const T_CATEGORIES: usize = 4;
pub const T_SUBCATEGORIES: usize = 5;
pub const T_TO_EFFECTS: usize = 6;
pub const T_EFFECTS: usize = 7;

/// The key columns per table (`ANCILLARY_TABLE_KEY_COLUMNS`), by table index.
pub const KEY_COLUMNS: [&[&str]; 8] =
    [&["key"], &["ancillary"], &["type"], &["group_key"], &["category"], &["subcategory"], &["ancillary", "effect"], &["effect"]];

pub const ANCILLARY_TABLE_SPECS: [TableSpec; 8] = [
    TableSpec { name: ANCILLARY_TABLES[0], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[1], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[2], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[3], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[4], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[5], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[6], columns: ALL_COLUMNS },
    TableSpec { name: ANCILLARY_TABLES[7], columns: ALL_COLUMNS },
];

/// The index of an ancillary table by name.
pub fn table_index(name: &str) -> Option<usize> {
    ANCILLARY_TABLES.iter().position(|t| *t == name)
}

/// Loc key prefixes a mod's own loc entries are scanned for (`ANCILLARY_LOC_PREFIXES`).
pub const ANCILLARY_LOC_PREFIXES: [&str; 9] = [
    "ancillaries_onscreen_name_",
    "ancillaries_explanation_text_",
    "ancillaries_colour_text_",
    "ancillaries_categories_onscreen_name_",
    "ancillaries_subcategories_onscreen_name_",
    "ancillary_uniqueness_groupings_onscreen_name_",
    "ancillary_uniqueness_groupings_description_",
    "effects_description_",
    "ui_text_replacements_localised_text_",
];

/// What one source (the vanilla packs, or one mod) contributes: its table files and the loc entries it consumed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub tables: Vec<Vec<Chunk>>,
    pub localizations: BTreeMap<String, String>,
}

impl Default for Source {
    fn default() -> Self {
        Source { tables: vec![Vec::new(); ANCILLARY_TABLES.len()], localizations: BTreeMap::new() }
    }
}

type GetLoc<'a> = &'a dyn Fn(&str) -> Option<String>;

impl Source {
    /// Whether the table lists match the eight tables and every chunk is consistent (a damaged cache file is a miss).
    pub fn is_valid(&self) -> bool {
        self.tables.len() == ANCILLARY_TABLES.len()
            && self.tables.iter().flatten().all(|c| c.cols.len() == c.data.len() && c.data.iter().all(|d| d.len() == c.rows))
    }

    /// Appends the table files of one pack (vanilla: `origin` `None`; a mod: its path). Zero row files are dropped.
    pub fn apply_pack(&mut self, mut tables: PackTables, origin: Option<&str>) {
        for (index, spec) in ANCILLARY_TABLE_SPECS.iter().enumerate() {
            let Some(files) = tables.tables.remove(spec.name) else { continue };
            for file in files {
                if file.row_count == 0 {
                    continue;
                }
                let (cols, data): (Vec<String>, Vec<Vec<String>>) = file.columns.into_iter().unzip();
                self.tables[index].push(Chunk { cols, data, rows: file.row_count, origin: origin.map(str::to_string) });
            }
        }
    }

    /// The rows of a table in file order.
    pub fn rows(&self, table: usize) -> impl Iterator<Item = Row<'_>> + '_ {
        self.tables[table].iter().flat_map(|chunk| (0..chunk.rows).map(move |row| Row { chunk, row }))
    }

    /// Records the loc entries this source's own rows can need (`record`, `recordWithReplacements`): the names,
    /// explanations and colour texts of its ancillaries, category, subcategory and grouping names, every effect
    /// description, each with the `{{tr:..}}` replacement keys its text names. `get` is this source's loc lookup (a
    /// mod: its own texts only, empty ones included; vanilla: the vanilla loc). A mod's whole own loc table
    /// (`own_entries`, `getEntries()`: empty texts dropped) is then scanned for the panel's key prefixes, which is
    /// what makes a translation-only mod work.
    pub fn capture(&mut self, get: GetLoc<'_>, own_entries: Option<&[(String, String)]>) {
        let mut loc = std::mem::take(&mut self.localizations);
        let keys_of = |source: &Source, table: usize, column: &str| -> Vec<String> {
            source.rows(table).map(|row| js_trim(row.s(column)).to_string()).filter(|k| !k.is_empty()).collect()
        };
        for key in keys_of(self, T_ANCILLARIES, "key") {
            record_with_replacements(get, &mut loc, &format!("ancillaries_onscreen_name_{key}"));
            record_with_replacements(get, &mut loc, &format!("ancillaries_explanation_text_{key}"));
            record_with_replacements(get, &mut loc, &format!("ancillaries_colour_text_{key}"));
        }
        for key in keys_of(self, T_CATEGORIES, "category") {
            record_with_replacements(get, &mut loc, &format!("ancillaries_categories_onscreen_name_{key}"));
        }
        for key in keys_of(self, T_SUBCATEGORIES, "subcategory") {
            record_with_replacements(get, &mut loc, &format!("ancillaries_subcategories_onscreen_name_{key}"));
        }
        for key in keys_of(self, T_GROUPINGS, "group_key") {
            record_with_replacements(get, &mut loc, &format!("ancillary_uniqueness_groupings_onscreen_name_{key}"));
            record_with_replacements(get, &mut loc, &format!("ancillary_uniqueness_groupings_description_{key}"));
        }
        for key in keys_of(self, T_EFFECTS, "effect") {
            record_with_replacements(get, &mut loc, &format!("effects_description_{key}"));
        }
        for (key, value) in own_entries.unwrap_or(&[]) {
            if ANCILLARY_LOC_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
                loc.insert(key.clone(), value.clone());
            }
        }
        self.localizations = loc;
    }
}

fn record(get: GetLoc<'_>, loc: &mut BTreeMap<String, String>, key: &str) -> Option<String> {
    let value = get(key);
    if let Some(text) = &value {
        loc.insert(key.to_string(), text.clone());
    }
    value
}

fn is_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The captures of `/{{tr:(.*?)}}/gi` over `text`.
fn tr_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let opens = |at: usize| {
        chars.len() >= at + 5
            && chars[at] == '{'
            && chars[at + 1] == '{'
            && chars[at + 2].eq_ignore_ascii_case(&'t')
            && chars[at + 3].eq_ignore_ascii_case(&'r')
            && chars[at + 4] == ':'
    };
    let mut out = Vec::new();
    let mut i = 0;
    'scan: while i < chars.len() {
        if opens(i) {
            let mut j = i + 5;
            while j < chars.len() {
                if chars[j] == '}' && j + 1 < chars.len() && chars[j + 1] == '}' {
                    out.push(chars[i + 5..j].iter().collect());
                    i = j + 2;
                    continue 'scan;
                }
                if is_terminator(chars[j]) {
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
    out
}

/// `text.match(/^{{tr:(.*?)}}$/i)?.[1]`.
fn nested_token(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let head_ok = chars.len() >= 7
        && chars[0] == '{'
        && chars[1] == '{'
        && chars[2].eq_ignore_ascii_case(&'t')
        && chars[3].eq_ignore_ascii_case(&'r')
        && chars[4] == ':'
        && chars[chars.len() - 2] == '}'
        && chars[chars.len() - 1] == '}';
    if !head_ok || chars.iter().any(|c| is_terminator(*c)) {
        return None;
    }
    Some(chars[5..chars.len() - 2].iter().collect())
}

/// Records a key and the keys its own text is built out of (one level of nesting included).
pub fn record_with_replacements(get: GetLoc<'_>, loc: &mut BTreeMap<String, String>, key: &str) {
    let Some(text) = record(get, loc, key) else { return };
    for token in tr_tokens(&text) {
        if token.is_empty() {
            continue;
        }
        let replacement = record(get, loc, &format!("ui_text_replacements_localised_text_{token}"))
            .or_else(|| record(get, loc, &token));
        let nested = replacement.as_deref().and_then(nested_token).filter(|n| !n.is_empty());
        if let Some(nested) = nested {
            if record(get, loc, &format!("ui_text_replacements_localised_text_{nested}")).is_none() {
                record(get, loc, &nested);
            }
        }
    }
}
