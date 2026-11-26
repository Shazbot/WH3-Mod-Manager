//! The feature input layer: what every feature builder reads from the packs (S3a).
//!
//! * [`SortedPack`]: a pack opened the way `readPack` leaves it, its entries sorted by name in UTF-16 order
//!   (`comparePackedFileNames`), so "pack order" means the same as in the TypeScript builders.
//! * [`read_tables`]: the DB tables a feature names, with named-field access. Only the requested columns are turned
//!   into text (`resolveKeyValue`); the game's `db.pack` is served from the vanilla DB cache when it holds the table
//!   with exactly the consumer schema's layout, and parsed from the pack otherwise.
//! * [`read_pack_locs`]: the loc entries of one pack as the TypeScript `getLocsTrie(pack).getEntries()` gives them
//!   (the duplicate and falsy-value rules of that trie included).
use std::collections::HashMap;

use whmm_core::db::{parse_loc_rows, parse_table_lenient, CellValue, DbVersion, FieldType, Schema};
use whmm_core::js::{cmp_utf16, to_fixed};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::vanilla_db_cache::reader::{VanillaDbCache, TypedColumn};
use whmm_core::vanilla_db_cache::resolve_parsed_db_version;

/// A pack with its entries in UTF-16 name order.
pub struct SortedPack {
    pub path: String,
    reader: PackReader,
    /// `(entry index, name)` in name order (stable for equal names).
    files: Vec<(usize, String)>,
}

impl SortedPack {
    /// Opens the index of a pack. The error is `readPack`'s message for an unreadable pack.
    pub fn open(path: &str, game: PackGame) -> Result<SortedPack, String> {
        let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| format!("Cannot read pack {path}: {}", e.0))?;
        let mut files: Vec<(usize, String)> =
            reader.index().entries.iter().enumerate().map(|(i, e)| (i, e.name.clone())).collect();
        files.sort_by(|a, b| cmp_utf16(&a.1, &b.1));
        Ok(SortedPack { path: path.to_string(), reader, files })
    }

    pub fn file_names(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|(_, name)| name.as_str())
    }

    /// The payload of the file named `normalized` (lower case, `\\` separated), compared case insensitively.
    pub fn read_file_normalized(&self, normalized: &str) -> Option<Vec<u8>> {
        let (entry, _) = self.files.iter().find(|(_, name)| name.replace('/', "\\").to_lowercase() == normalized)?;
        self.payload(*entry)
    }

    /// The payloads of the files named in `wanted` (lower case, `\\` separated, compared case insensitively) in one pass
    /// over the index; keyed by the wanted name. A file listed twice gives its first entry, like
    /// [`SortedPack::read_file_normalized`].
    pub fn read_files_normalized(&self, wanted: &std::collections::HashSet<&str>) -> HashMap<String, Vec<u8>> {
        let mut out: HashMap<String, Vec<u8>> = HashMap::new();
        for (entry, name) in &self.files {
            let normalized = name.replace('/', "\\").to_lowercase();
            if wanted.contains(normalized.as_str()) && !out.contains_key(&normalized) {
                if let Some(payload) = self.payload(*entry) {
                    out.insert(normalized, payload);
                }
            }
        }
        out
    }

    fn payload(&self, entry: usize) -> Option<Vec<u8>> {
        match self.reader.read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) {
            Ok(payload) => Some(payload),
            Err(e) => {
                log::warn!("features: cannot read an entry of {}: {}", self.path, e.0);
                None
            }
        }
    }
}

/// A table a feature reads: the schema table name and the columns it needs.
#[derive(Debug, Clone, Copy)]
pub struct TableSpec {
    pub name: &'static str,
    pub columns: &'static [&'static str],
}

/// `TableSpec::columns` that asks for every column of the table in schema order (full row records).
pub const ALL_COLUMNS: &[&str] = &["*"];

fn wants_all(columns: &[&str]) -> bool {
    columns == ALL_COLUMNS
}

/// The requested columns of one table file, as text.
#[derive(Debug, Clone, Default)]
pub struct TableRows {
    pub file_name: String,
    pub row_count: usize,
    /// `(column name, one value per row)`.
    pub columns: Vec<(String, Vec<String>)>,
}

impl TableRows {
    pub fn column(&self, name: &str) -> Option<&[String]> {
        self.columns.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_slice())
    }
}

/// Columns of a table resolved for fast row access; a missing column reads as `""`.
pub struct Accessor<'a> {
    columns: Vec<Option<&'a [String]>>,
}

impl<'a> Accessor<'a> {
    pub fn new(table: &'a TableRows, names: &[&str]) -> Self {
        Accessor { columns: names.iter().map(|n| table.column(n)).collect() }
    }

    /// `value(row, name)`: the text of column `index` (position in the `names` given to `new`).
    pub fn get(&self, index: usize, row: usize) -> &'a str {
        self.columns[index].and_then(|c| c.get(row)).map_or("", String::as_str)
    }
}

/// The tables of one pack, per spec name, in file order.
#[derive(Debug, Default)]
pub struct PackTables {
    pub tables: HashMap<&'static str, Vec<TableRows>>,
}

impl PackTables {
    pub fn files(&self, name: &str) -> &[TableRows] {
        self.tables.get(name).map_or(&[], Vec::as_slice)
    }
}

/// `resolveKeyValue` of one parsed cell: integers `toFixed(0)`, floats `toFixed(3)`, strings as they are, everything
/// else its own text. A present but empty optional string falls through `fields[2] || fields[1] || fields[0]` to the
/// length cell, `"0"` (the vanilla typed route says `"0"` too).
pub fn cell_text(cell: &CellValue) -> String {
    match cell {
        CellValue::I16(v) => to_fixed(f64::from(*v), 0),
        CellValue::I32(v) => to_fixed(f64::from(*v), 0),
        CellValue::I64(v) => to_fixed(*v as f64, 0),
        CellValue::F32(v) => to_fixed(f64::from(*v), 3),
        CellValue::F64(v) => to_fixed(*v, 3),
        CellValue::StringU8(s) => s.clone(),
        CellValue::OptionalStringU8(None) => String::new(),
        CellValue::OptionalStringU8(Some(s)) => {
            if s.is_empty() {
                "0".to_string()
            } else {
                s.clone()
            }
        }
        CellValue::StringU16(units) => String::from_utf16_lossy(units),
        CellValue::Boolean(v) => v.to_string(),
    }
}

fn wants<'a>(spec_list: &'a [TableSpec], file_name: &str) -> Option<&'a TableSpec> {
    let rest = file_name.strip_prefix("db\\")?;
    let separator = rest.find('\\')?;
    let table = &rest[..separator];
    spec_list.iter().find(|spec| spec.name == table)
}

/// The text of the typed column the way `formatVanillaDbTypedValue` formats it.
fn typed_column_text(column: &TypedColumn, field_type: &FieldType) -> Vec<String> {
    match column {
        TypedColumn::I64(values) => values.iter().map(|v| to_fixed(v.parse::<f64>().unwrap_or(f64::NAN), 0)).collect(),
        TypedColumn::Strings(values) => values.clone(),
        TypedColumn::OptionalStrings(values, present) => values
            .iter()
            .zip(present)
            .map(|(v, p)| if !*p { String::new() } else if v.is_empty() { "0".to_string() } else { v.clone() })
            .collect(),
        TypedColumn::Booleans(values) => values.iter().map(|v| if *v { "1" } else { "0" }.to_string()).collect(),
        TypedColumn::Numbers(values) => match field_type {
            FieldType::I16 | FieldType::I32 | FieldType::I64 => values.iter().map(|v| to_fixed(*v, 0)).collect(),
            FieldType::F32 | FieldType::F64 => values.iter().map(|v| to_fixed(*v, 3)).collect(),
            _ => values.iter().map(|v| whmm_core::js::number_to_string(*v)).collect(),
        },
    }
}

/// Rows of one table file from the vanilla DB cache, when it holds the table with exactly the layout of `version`.
fn typed_from_cache(
    cache: &VanillaDbCache,
    file_name: &str,
    version: &DbVersion,
    columns: &[&str],
) -> Option<TableRows> {
    let meta = cache.table_meta(file_name)?;
    let fields = &version.fields;
    if meta.columns.len() != fields.len()
        || meta.columns.iter().zip(fields).any(|(c, f)| c.name != f.name || c.field_type != f.field_type.name())
        || meta.schema_version != f64::from(version.version)
    {
        return None;
    }
    let mut out = TableRows { file_name: file_name.to_string(), row_count: meta.row_count as usize, columns: Vec::new() };
    let all: Vec<&str> = if wants_all(columns) { fields.iter().map(|f| f.name.as_str()).collect() } else { Vec::new() };
    let columns = if wants_all(columns) { all.as_slice() } else { columns };
    for name in columns {
        let Some(field) = fields.iter().find(|f| f.name == *name) else { continue };
        let values = match &field.field_type {
            FieldType::I64 => cache
                .column_i64_strings(file_name, name)
                .ok()??
                .iter()
                .map(|v| to_fixed(v.parse::<f64>().unwrap_or(f64::NAN), 0))
                .collect(),
            FieldType::StringU8 | FieldType::StringU16 => cache.column_strings(file_name, name).ok()??,
            FieldType::OptionalStringU8 => {
                // Needs the presence column; the typed table gives both together.
                let typed = cache.typed_table(file_name).ok()??;
                let (_, column) = typed.columns.into_iter().find(|(n, _)| n == name)?;
                typed_column_text(&column, &field.field_type)
            }
            other => {
                let numbers = cache.column_numbers(file_name, name).ok()??;
                typed_column_text(&TypedColumn::Numbers(numbers.as_ref().clone()), other)
            }
        };
        if values.len() != out.row_count {
            return None;
        }
        out.columns.push(((*name).to_string(), values));
    }
    Some(out)
}

/// Rows of one table file parsed from the pack with the lenient reader.
fn parsed_from_pack(pack: &SortedPack, entry: usize, file_name: &str, db_name: &str, schema: &Schema, columns: &[&str]) -> Option<TableRows> {
    let payload = pack.payload(entry)?;
    let table = parse_table_lenient(&payload, db_name, schema)?;
    let mut out = TableRows { file_name: file_name.to_string(), row_count: table.rows.len(), columns: Vec::new() };
    if wants_all(columns) {
        for (index, field) in table.fields.iter().enumerate() {
            out.columns.push((field.name.clone(), table.rows.iter().map(|row| cell_text(&row[index])).collect()));
        }
        return Some(out);
    }
    for name in columns {
        let Some(index) = table.fields.iter().position(|f| f.name == *name) else { continue };
        out.columns.push(((*name).to_string(), table.rows.iter().map(|row| cell_text(&row[index])).collect()));
    }
    Some(out)
}

/// Reads the tables named in `specs` from a pack, every file under `db\<name>\` in pack order.
///
/// `vanilla` is the game's DB cache; it is used for a table only when it was built from this very pack
/// (`db_pack_matches`) and holds the file with the consumer schema's layout, otherwise the pack is parsed.
pub fn read_tables(pack: &SortedPack, specs: &[TableSpec], schema: &Schema, vanilla: Option<&VanillaDbCache>) -> PackTables {
    let serves = vanilla.is_some_and(|cache| {
        cache.meta().db_pack_path.as_deref().is_some_and(|p| same_path(p, &pack.path))
    });
    let mut out = PackTables::default();
    for (entry, name) in &pack.files {
        let Some(spec) = wants(specs, name) else { continue };
        let Some(rest) = name.strip_prefix("db\\").and_then(|r| r.split_once('\\')) else { continue };
        if rest.1.is_empty() {
            continue;
        }
        let from_cache = if serves {
            vanilla.and_then(|cache| {
                let meta = cache.table_meta(name)?;
                let version = resolve_parsed_db_version(meta.packed_file_version.map(|v| v as i32), schema.versions(spec.name))?;
                typed_from_cache(cache, name, version, spec.columns)
            })
        } else {
            None
        };
        let rows = from_cache.or_else(|| parsed_from_pack(pack, *entry, name, spec.name, schema, spec.columns));
        if let Some(rows) = rows {
            out.tables.entry(spec.name).or_default().push(rows);
        }
    }
    out
}

fn same_path(a: &str, b: &str) -> bool {
    let normalise = |p: &str| p.replace('/', "\\").to_lowercase();
    normalise(a) == normalise(b)
}

// ---------------------------------------------------------------------------------------------------------------
// Loc

/// The loc entries of one pack, `getLocsTrie(pack).getEntries()` (insertion order is not meaningful: the keys are unique).
pub type LocEntries = Vec<(String, String)>;

/// The trie of `getLocsTrie`: keys split on `_`, one node per segment, a later `add` of the same key overwrites.
#[derive(Default)]
struct Trie {
    nodes: Vec<TrieNode>,
}

#[derive(Default)]
struct TrieNode {
    children: Vec<(String, usize)>,
    index: HashMap<String, usize>,
    value: Option<String>,
}

impl Trie {
    fn new() -> Trie {
        Trie { nodes: vec![TrieNode::default()] }
    }

    fn add(&mut self, key: &str, value: String) {
        let mut node = 0;
        for segment in key.split('_') {
            node = match self.nodes[node].index.get(segment) {
                Some(&child) => child,
                None => {
                    let child = self.nodes.len();
                    self.nodes.push(TrieNode::default());
                    self.nodes[node].children.push((segment.to_string(), child));
                    self.nodes[node].index.insert(segment.to_string(), child);
                    child
                }
            };
        }
        self.nodes[node].value = Some(value);
    }

    /// `getEntries`: depth first in insertion order. The path is rebuilt as `path ? path + "_" + key : key`, so leading
    /// empty segments vanish, and a node whose value is falsy (`""`) or whose path is empty gives no entry. A later
    /// node that rebuilds to the same path overwrites the earlier one.
    fn entries(&self) -> Vec<(String, String)> {
        let mut acc: Vec<(String, String)> = Vec::new();
        let mut position: HashMap<String, usize> = HashMap::new();
        let mut stack: Vec<(usize, String)> = vec![(0, String::new())];
        // Iterative DFS keeping child order.
        while let Some((node, path)) = stack.pop() {
            let current = &self.nodes[node];
            if let Some(value) = &current.value {
                if !value.is_empty() && !path.is_empty() {
                    match position.get(&path) {
                        Some(&i) => acc[i].1 = value.clone(),
                        None => {
                            position.insert(path.clone(), acc.len());
                            acc.push((path.clone(), value.clone()));
                        }
                    }
                }
            }
            for (key, child) in current.children.iter().rev() {
                let next = if path.is_empty() { key.clone() } else { format!("{path}_{key}") };
                stack.push((*child, next));
            }
        }
        acc
    }
}

/// The loc entries of a pack: every `.loc` file in pack order, rows in file order, rows with an empty key skipped,
/// merged through the trie of the TypeScript (see [`Trie::entries`]).
pub fn read_pack_locs(pack: &SortedPack) -> LocEntries {
    let mut trie = Trie::new();
    for (entry, name) in &pack.files {
        if !name.ends_with(".loc") {
            continue;
        }
        let Some(payload) = pack.payload(*entry) else { continue };
        for (key, text) in parse_loc_rows(&payload) {
            if key.is_empty() {
                continue;
            }
            trie.add(&String::from_utf16_lossy(&key), String::from_utf16_lossy(&text));
        }
    }
    trie.entries()
}

/// The loc texts of a pack as `getLocsTrie(pack).get(key)` sees them: every `.loc` file in pack order, rows with an
/// empty key skipped, a later row of the same key replacing the earlier one, and EMPTY texts kept (the trie stores them
/// and `get` returns `""`; only `getEntries`, which [`read_pack_locs`] mirrors, drops them).
pub fn read_pack_locs_exact(pack: &SortedPack) -> HashMap<String, String> {
    let mut locs = HashMap::new();
    for (entry, name) in &pack.files {
        if !name.ends_with(".loc") {
            continue;
        }
        let Some(payload) = pack.payload(*entry) else { continue };
        for (key, text) in parse_loc_rows(&payload) {
            if key.is_empty() {
                continue;
            }
            locs.insert(String::from_utf16_lossy(&key), String::from_utf16_lossy(&text));
        }
    }
    locs
}

/// Loc entries from already parsed rows (used by tests and the synthetic differential).
pub fn loc_entries_from_rows<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>) -> LocEntries {
    let mut trie = Trie::new();
    for (key, text) in rows {
        if !key.is_empty() {
            trie.add(key, text.to_string());
        }
    }
    trie.entries()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trie_entries_follow_the_typescript_rules() {
        // the last row of a key wins, and an empty last value drops the key
        let entries = loc_entries_from_rows([("a_b", "1"), ("a_b", "2"), ("c", "x"), ("c", "")]);
        assert_eq!(entries, vec![("a_b".to_string(), "2".to_string())]);
        // leading underscores vanish, and the keys collide
        let entries = loc_entries_from_rows([("foo", "plain"), ("_foo", "led")]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "foo");
        // a prefix key and a longer key coexist
        let entries = loc_entries_from_rows([("a", "1"), ("a_b", "2"), ("a__b", "3"), ("a_", "4")]);
        let map: HashMap<_, _> = entries.into_iter().collect();
        assert_eq!(map["a"], "1");
        assert_eq!(map["a_b"], "2");
        assert_eq!(map["a__b"], "3");
        assert_eq!(map["a_"], "4");
        // only underscores: no path
        assert!(loc_entries_from_rows([("_", "x"), ("__", "y")]).is_empty());
    }

    #[test]
    fn cell_text_matches_resolve_key_value() {
        assert_eq!(cell_text(&CellValue::F32(0.1)), "0.100");
        assert_eq!(cell_text(&CellValue::I32(-3)), "-3");
        assert_eq!(cell_text(&CellValue::OptionalStringU8(Some(String::new()))), "0");
        assert_eq!(cell_text(&CellValue::Boolean(1)), "1");
    }
}
