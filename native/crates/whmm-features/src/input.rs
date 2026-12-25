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

use whmm_core::db::{parse_loc_rows, parse_table_lenient, DbVersion, FieldType, Schema};
use whmm_core::js::{cmp_utf16, to_fixed};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::physical_path::same_physical_path;
use whmm_core::table_problem::{self, TableProblem};
use whmm_core::vanilla_db_cache::reader::{ReadError, VanillaDbCache};
use whmm_core::vanilla_db_cache::resolve_parsed_db_version;

/// A pack with its entries in UTF-16 name order.
pub struct SortedPack {
    pub path: String,
    reader: PackReader,
    /// Entry indices in name order (stable for equal names). The names stay in the reader's index.
    order: Vec<u32>,
}

impl SortedPack {
    /// Opens the index of a pack. The error is `readPack`'s message for an unreadable pack.
    pub fn open(path: &str, game: PackGame) -> Result<SortedPack, String> {
        let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| format!("Cannot read pack {path}: {}", e.0))?;
        let entries = &reader.index().entries;
        let mut order: Vec<u32> = (0..entries.len() as u32).collect();
        order.sort_by(|&a, &b| cmp_utf16(&entries[a as usize].name, &entries[b as usize].name));
        Ok(SortedPack { path: path.to_string(), reader, order })
    }

    pub fn file_names(&self) -> impl Iterator<Item = &str> {
        self.files().map(|(_, name)| name)
    }

    /// `(entry index, name)` in name order.
    fn files(&self) -> impl Iterator<Item = (usize, &str)> {
        let entries = &self.reader.index().entries;
        self.order.iter().map(move |&i| (i as usize, entries[i as usize].name.as_str()))
    }

    /// The payload of the file named `normalized` (lower case, `\\` separated), compared case insensitively.
    pub fn read_file_normalized(&self, normalized: &str) -> Option<Vec<u8>> {
        let (entry, _) = self.files().find(|(_, name)| name.replace('/', "\\").to_lowercase() == normalized)?;
        self.payload(entry)
    }

    /// The payloads of the files named in `wanted` (lower case, `\\` separated, compared case insensitively) in one pass
    /// over the index; keyed by the wanted name. A file listed twice gives its first entry, like
    /// [`SortedPack::read_file_normalized`].
    pub fn read_files_normalized(&self, wanted: &std::collections::HashSet<&str>) -> HashMap<String, Vec<u8>> {
        let mut out: HashMap<String, Vec<u8>> = HashMap::new();
        for (entry, name) in self.files() {
            let normalized = name.replace('/', "\\").to_lowercase();
            if wanted.contains(normalized.as_str()) && !out.contains_key(&normalized) {
                if let Some(payload) = self.payload(entry) {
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

pub use whmm_core::db::cell_view::cell_text;
#[cfg(test)]
use whmm_core::db::CellValue;

fn wants<'a>(spec_list: &'a [TableSpec], file_name: &str) -> Option<&'a TableSpec> {
    let rest = file_name.strip_prefix("db\\")?;
    let separator = rest.find('\\')?;
    let table = &rest[..separator];
    spec_list.iter().find(|spec| spec.name == table)
}

/// The texts of a numeric column the way `formatVanillaDbTypedValue` formats them.
fn number_texts(values: &[f64], field_type: &FieldType) -> Vec<String> {
    match field_type {
        FieldType::I16 | FieldType::I32 | FieldType::I64 => values.iter().map(|v| to_fixed(*v, 0)).collect(),
        FieldType::F32 | FieldType::F64 => values.iter().map(|v| to_fixed(*v, 3)).collect(),
        _ => values.iter().map(|v| whmm_core::js::number_to_string(*v)).collect(),
    }
}

/// Rows of one table file from the vanilla DB cache, when it holds the table with exactly the layout of `version`.
/// `Err(None)` is a plain miss; `Err(Some(reason))` is a table the cache should have had but could not give.
fn typed_from_cache(
    cache: &VanillaDbCache,
    file_name: &str,
    version: &DbVersion,
    columns: &[&str],
) -> Result<TableRows, Option<String>> {
    let failed = |e: ReadError| Some(e.message());
    let meta = cache.table_meta(file_name).ok_or(None)?;
    let fields = &version.fields;
    if meta.columns.len() != fields.len()
        || meta.columns.iter().zip(fields).any(|(c, f)| c.name != f.name || c.field_type != f.field_type.name())
        || meta.schema_version != f64::from(version.version)
    {
        return Err(None);
    }
    let mut out = TableRows { file_name: file_name.to_string(), row_count: meta.row_count as usize, columns: Vec::new() };
    let all: Vec<&str> = if wants_all(columns) { fields.iter().map(|f| f.name.as_str()).collect() } else { Vec::new() };
    let columns = if wants_all(columns) { all.as_slice() } else { columns };
    for name in columns {
        let Some(field) = fields.iter().find(|f| f.name == *name) else { continue };
        let values = match &field.field_type {
            FieldType::I64 => cache
                .column_i64_strings(file_name, name)
                .map_err(failed)?
                .ok_or(None)?
                .iter()
                .map(|v| to_fixed(v.parse::<f64>().unwrap_or(f64::NAN), 0))
                .collect(),
            FieldType::StringU8 | FieldType::StringU16 => cache.column_strings(file_name, name).map_err(failed)?.ok_or(None)?,
            // Absent is empty, present but empty is "0".
            FieldType::OptionalStringU8 => {
                let (texts, present) = cache.column_optional_strings(file_name, name).map_err(failed)?.ok_or(None)?;
                let texts = texts.into_iter().zip(present.iter());
                texts
                    .map(|(text, present)| match (*present == 1.0, text.is_empty()) {
                        (false, _) => String::new(),
                        (true, true) => "0".to_string(),
                        (true, false) => text,
                    })
                    .collect()
            }
            other => number_texts(&cache.column_numbers(file_name, name).map_err(failed)?.ok_or(None)?, other),
        };
        if values.len() != out.row_count {
            return Err(Some("row count mismatch".to_string()));
        }
        out.columns.push(((*name).to_string(), values));
    }
    Ok(out)
}

/// Rows of one table file parsed from the pack with the lenient reader.
fn parsed_from_pack(
    pack: &SortedPack,
    entry: usize,
    file_name: &str,
    db_name: &str,
    schema: &Schema,
    columns: &[&str],
) -> Result<TableRows, TableProblem> {
    let payload = pack
        .reader
        .read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
        .map_err(|e| TableProblem::Io(e.0))?;
    let table = parse_table_lenient(&payload, db_name, schema).ok_or_else(|| TableProblem::of_unparsed(&payload))?;
    let mut out = TableRows { file_name: file_name.to_string(), row_count: table.rows.len(), columns: Vec::new() };
    if wants_all(columns) {
        for (index, field) in table.fields.iter().enumerate() {
            out.columns.push((field.name.clone(), table.rows.iter().map(|row| cell_text(&row[index])).collect()));
        }
        return Ok(out);
    }
    for name in columns {
        let Some(index) = table.fields.iter().position(|f| f.name == *name) else { continue };
        out.columns.push(((*name).to_string(), table.rows.iter().map(|row| cell_text(&row[index])).collect()));
    }
    Ok(out)
}

/// Reads the tables named in `specs` from a pack, every file under `db\<name>\` in pack order.
///
/// `vanilla` is the game's DB cache; it is used for a table only when it was built from this very pack
/// (`db_pack_matches`) and holds the file with the consumer schema's layout, otherwise the pack is parsed.
/// A table neither route could give is left out, and one log line names what went wrong in the pack.
pub fn read_tables(pack: &SortedPack, specs: &[TableSpec], schema: &Schema, vanilla: Option<&VanillaDbCache>) -> PackTables {
    let (tables, problems) = read_tables_and_problems(pack, specs, schema, vanilla);
    if let Some(line) = table_problem::summary(&problems) {
        log::warn!("features: {}: {line}", pack.path);
    }
    tables
}

fn read_tables_and_problems(
    pack: &SortedPack,
    specs: &[TableSpec],
    schema: &Schema,
    vanilla: Option<&VanillaDbCache>,
) -> (PackTables, Vec<(String, TableProblem)>) {
    let serves = vanilla.is_some_and(|cache| {
        cache.meta().db_pack_path.as_deref().is_some_and(|p| same_physical_path(p, &pack.path))
    });
    let mut out = PackTables::default();
    let mut problems = Vec::new();
    for (entry, name) in pack.files() {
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
                    .map_err(|failure| problems.extend(failure.map(|reason| (name.to_string(), TableProblem::Cache(reason)))))
                    .ok()
            })
        } else {
            None
        };
        let rows = match from_cache {
            Some(rows) => Ok(rows),
            None => parsed_from_pack(pack, entry, name, spec.name, schema, spec.columns),
        };
        match rows {
            Ok(rows) => out.tables.entry(spec.name).or_default().push(rows),
            Err(problem) => problems.push((name.to_string(), problem)),
        }
    }
    (out, problems)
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
    for (entry, name) in pack.files() {
        if !name.ends_with(".loc") {
            continue;
        }
        let Some(payload) = pack.payload(entry) else { continue };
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
    for (entry, name) in pack.files() {
        if !name.ends_with(".loc") {
            continue;
        }
        let Some(payload) = pack.payload(entry) else { continue };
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
    use std::sync::atomic::AtomicBool;

    use whmm_core::vanilla_db_cache::reader::DbCacheIdentity;
    use whmm_core::vanilla_db_cache::{build_vanilla_db_cache, frame, EntrySpec};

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

    const TABLE: &str = "db\\units_tables\\data__";
    const SPECS: &[TableSpec] = &[TableSpec { name: "units_tables", columns: &["key"] }];

    fn units_schema() -> Schema {
        Schema::from_json_bytes(
            br#"{"definitions":{"units_tables":[{"version":0,"fields":[{"name":"key","field_type":"StringU8","is_key":true}]}]}}"#,
        )
        .unwrap()
    }

    /// Writes a pack with the one table file `payload`.
    fn write_pack(path: &std::path::Path, payload: &[u8]) {
        let mut index = (payload.len() as i32).to_le_bytes().to_vec();
        index.push(0);
        index.extend_from_slice(TABLE.as_bytes());
        index.push(0);
        let mut bytes = b"PFH5".to_vec();
        for value in [3, 0, 0, 1, index.len() as i32, 0x7fff_ffff] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&index);
        bytes.extend_from_slice(payload);
        std::fs::write(path, bytes).unwrap();
    }

    /// A DB cache of the pack at `path`; `damaged` flips the last byte, which belongs to the table's column.
    fn cache_of(path: &std::path::Path, damaged: bool) -> VanillaDbCache {
        cache_of_schema(path, &units_schema(), damaged)
    }

    fn cache_of_schema(path: &std::path::Path, schema: &Schema, damaged: bool) -> VanillaDbCache {
        let pack_path = path.to_string_lossy().into_owned();
        let entries = [EntrySpec { index: 0, name: TABLE.to_string(), db_name: "units_tables".to_string() }];
        let built =
            build_vanilla_db_cache(&pack_path, PackGame::Wh3, &entries, schema, Some(1), &AtomicBool::new(false)).unwrap();
        let identity = DbCacheIdentity {
            game: "wh3".to_string(),
            db_pack_path: pack_path,
            db_pack_size: 0.0,
            db_pack_mtime_ms: 0.0,
            db_pack_mtime_ns: None,
            db_pack_ctime_ns: None,
            db_pack_dev: None,
            db_pack_ino: None,
            schema_hash: String::new(),
            source_format: None,
            decoder_revision: None,
        };
        let mut bytes = frame::assemble(&identity, &built.meta_json, &built.payload).unwrap();
        if damaged {
            *bytes.last_mut().unwrap() ^= 0xff;
        }
        let cache_path = path.with_extension("cache");
        std::fs::write(&cache_path, bytes).unwrap();
        VanillaDbCache::open_path(&cache_path, None, 1 << 20).expect("the cache opens")
    }

    /// Writes a pack of `(name, payload)` files in this index order.
    fn write_files(path: &std::path::Path, files: &[(&str, &[u8])]) {
        let mut index = Vec::new();
        for (name, payload) in files {
            index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
            index.push(0);
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut bytes = b"PFH5".to_vec();
        for value in [3, 0, 0, files.len() as i32, index.len() as i32, 0x7fff_ffff] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&index);
        files.iter().for_each(|(_, payload)| bytes.extend_from_slice(payload));
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn files_come_in_utf16_name_order_and_equal_names_keep_their_index_order() {
        let path = std::env::temp_dir().join(format!("whmm-features-order-{}.pack", std::process::id()));
        // U+1F600 sorts before U+FF21 in UTF-16 units, after it by code point
        write_files(&path, &[("\u{ff21}", b"w"), ("b", b"first"), ("\u{1f600}", b"e"), ("a", b"a"), ("b", b"second")]);
        let pack = SortedPack::open(&path.to_string_lossy(), PackGame::Wh3).unwrap();
        assert_eq!(pack.file_names().collect::<Vec<_>>(), ["a", "b", "b", "\u{1f600}", "\u{ff21}"]);
        assert_eq!(pack.read_file_normalized("b").unwrap(), b"first");
        assert_eq!(pack.read_files_normalized(&["b"].into_iter().collect())["b"], b"first");
        std::fs::remove_file(&path).unwrap();
    }

    fn keys(tables: &PackTables) -> Vec<&str> {
        tables.files("units_tables").iter().flat_map(|t| t.column("key").unwrap()).map(String::as_str).collect()
    }

    #[test]
    fn table_problems_are_reported_and_the_pack_is_still_read() {
        let dir = std::env::temp_dir().join(format!("whmm-features-problems-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db.pack");
        let good = [1, 1, 0, 0, 0, 1, 0, b'k'];
        write_pack(&path, &good);
        let open = || SortedPack::open(&path.to_string_lossy(), PackGame::Wh3).unwrap();
        let schema = units_schema();

        let cache = cache_of(&path, false);
        let (tables, problems) = read_tables_and_problems(&open(), SPECS, &schema, Some(&cache));
        assert_eq!((keys(&tables), problems), (vec!["k"], vec![]));

        let damaged = cache_of(&path, true);
        let (tables, problems) = read_tables_and_problems(&open(), SPECS, &schema, Some(&damaged));
        assert_eq!(keys(&tables), ["k"], "the pack serves as the fallback");
        assert!(matches!(&problems[..], [(file, TableProblem::Cache(_))] if file == TABLE), "{problems:?}");

        // Both routes fail.
        write_pack(&path, &[1]);
        let (tables, problems) = read_tables_and_problems(&open(), SPECS, &schema, Some(&damaged));
        assert!(tables.files("units_tables").is_empty());
        assert!(
            matches!(&problems[..], [(_, TableProblem::Cache(_)), (_, TableProblem::Malformed)]),
            "{problems:?}"
        );

        // An empty table is valid; a version the schema does not have is not.
        write_pack(&path, &[1, 0, 0, 0, 0]);
        let (tables, problems) = read_tables_and_problems(&open(), SPECS, &schema, None);
        assert_eq!((tables.files("units_tables").len(), problems), (1, vec![]));
        write_pack(&path, &[0xfc, 0xfd, 0xfe, 0xff, 7, 0, 0, 0, 1, 0, 0, 0, 0]);
        let (tables, problems) = read_tables_and_problems(&open(), SPECS, &schema, None);
        assert!(tables.files("units_tables").is_empty());
        assert_eq!(problems, [(TABLE.to_string(), TableProblem::UnsupportedSchema)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_optional_and_numeric_columns_give_the_same_text_as_before() {
        const COLUMNS: &[&str] = &["opt", "int", "big", "single", "double"];
        const ALL: &[TableSpec] = &[TableSpec { name: "units_tables", columns: COLUMNS }];
        let schema = Schema::from_json_bytes(
            br#"{"definitions":{"units_tables":[{"version":0,"fields":[
                {"name":"opt","field_type":"OptionalStringU8","is_key":false},
                {"name":"int","field_type":"I32","is_key":false},
                {"name":"big","field_type":"I64","is_key":false},
                {"name":"single","field_type":"F32","is_key":false},
                {"name":"double","field_type":"F64","is_key":false}]}]}}"#,
        )
        .unwrap();
        let rows: [(Option<&str>, i32, i64, f32, f64); 3] = [
            (None, 0, 0, 0.0, 0.0),
            (Some(""), i32::MIN, (1 << 53) + 1, 0.1, -2.0005),
            (Some("text"), i32::MAX, i64::MIN, -1234.5678, 1e22),
        ];
        let mut payload = vec![1];
        payload.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for (opt, int, big, single, double) in rows {
            payload.push(u8::from(opt.is_some()));
            if let Some(text) = opt {
                payload.extend_from_slice(&(text.len() as u16).to_le_bytes());
                payload.extend_from_slice(text.as_bytes());
            }
            payload.extend_from_slice(&int.to_le_bytes());
            payload.extend_from_slice(&big.to_le_bytes());
            payload.extend_from_slice(&single.to_le_bytes());
            payload.extend_from_slice(&double.to_le_bytes());
        }
        let dir = std::env::temp_dir().join(format!("whmm-features-texts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db.pack");
        write_pack(&path, &payload);
        let open = || SortedPack::open(&path.to_string_lossy(), PackGame::Wh3).unwrap();
        let parsed = read_tables(&open(), ALL, &schema, None);
        let cache = cache_of_schema(&path, &schema, false);
        // Only the cache holds the rows now.
        write_pack(&path, &[1, 0, 0, 0, 0]);
        let (cached, problems) = read_tables_and_problems(&open(), ALL, &schema, Some(&cache));
        assert_eq!(problems, []);

        let expected: [[&str; 3]; 5] = [
            ["", "0", "text"],
            ["0", "-2147483648", "2147483647"],
            ["0", "9007199254740992", "-9223372036854775808"],
            ["0.000", "0.100", "-1234.568"],
            ["0.000", "-2.001", "1e+22"],
        ];
        for (column, values) in COLUMNS.iter().zip(expected) {
            assert_eq!(cached.files("units_tables")[0].column(column).unwrap(), values, "{column} from the cache");
            assert_eq!(parsed.files("units_tables")[0].column(column).unwrap(), values, "{column} from the pack");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cell_text_matches_resolve_key_value() {
        assert_eq!(cell_text(&CellValue::F32(0.1)), "0.100");
        assert_eq!(cell_text(&CellValue::I32(-3)), "-3");
        assert_eq!(cell_text(&CellValue::OptionalStringU8(Some(String::new()))), "0");
        assert_eq!(cell_text(&CellValue::Boolean(1)), "1");
    }
}
