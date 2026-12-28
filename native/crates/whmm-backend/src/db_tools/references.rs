//! Finds the rows that reference a key.
use serde::{Deserialize, Serialize};
use whmm_core::db::{Cell, CellValue, DbField};

use super::sources::{PackOrigin, ToolTable, ALL_ORIGINS};
use super::Sources;
use crate::error::CommandError;
use crate::pack_view::{resolved_key_value, Resolved};

/// The most matches one answer lists. The counts still cover every match.
const MAX_MATCHES: usize = 2_000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FindReferencesArgs {
    /// The referenced table (`units_tables`) and column.
    pub table: String,
    pub column: String,
    /// The key as the renderer's `resolvedKeyValue`.
    pub value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FindReferencesResult {
    /// The tables with at least one match, by name.
    pub tables: Vec<ReferencingTable>,
    /// Every match, including the ones over the cap that `tables` does not list.
    pub total: usize,
    /// Files of the searched tables that could not be read completely, so a match in them may be missing.
    pub incomplete_files: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReferencingTable {
    pub table: String,
    /// Can be more than `matches` holds.
    pub total: usize,
    pub matches: Vec<ReferenceMatch>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReferenceMatch {
    pub pack_path: String,
    pub pack_label: String,
    pub origin: PackOrigin,
    pub file_path: String,
    pub row_index: usize,
    pub column_name: String,
    /// The primary key of the matching row, its fields separated by ` | `; empty when the table has none.
    pub row_key: String,
}

fn references(field: &DbField, table: &str, column: &str) -> bool {
    field.is_reference.as_ref().is_some_and(|reference| {
        reference.len() >= 2 && reference[1] == column && table.strip_suffix("_tables") == Some(reference[0].as_str())
    })
}

/// Whether the cell's resolved text is the key. Strings are compared in place: this runs for every row of the searched
/// tables. An empty optional string can resolve to "0", which is not a reference to a key named 0.
fn matches_key(cell: &Cell, buf: &[u8], key: &str, key_units: &[u16]) -> bool {
    match &cell.value {
        CellValue::StringU8(text) => text == key,
        CellValue::OptionalStringU8(text) => text.as_deref() == Some(key),
        value => match resolved_key_value(value, Some((buf, cell.range.start))) {
            Resolved::Text(text) => text == key,
            Resolved::Units(units) => units == key_units,
        },
    }
}

fn row_key(file: &ToolTable, fields: &[DbField], row: usize) -> String {
    let keys = fields.iter().enumerate().filter(|(_, field)| field.is_key);
    keys.filter_map(|(column, _)| file.cell_text(row, column)).collect::<Vec<_>>().join(" | ")
}

pub(crate) fn find_references(sources: &Sources<'_>, args: &FindReferencesArgs) -> Result<FindReferencesResult, CommandError> {
    find(sources, args, MAX_MATCHES)
}

fn find(sources: &Sources<'_>, args: &FindReferencesArgs, max_matches: usize) -> Result<FindReferencesResult, CommandError> {
    let mut result = FindReferencesResult { tables: Vec::new(), total: 0, incomplete_files: 0 };
    if args.value.is_empty() {
        return Ok(result);
    }
    let schema = sources.schema();
    let units: Vec<u16> = args.value.encode_utf16().collect();
    // Not `schema.refs()`: it keeps one target per column, the newest version's, and a file can be of a version whose
    // column pointed elsewhere.
    let mut tables: Vec<&str> = schema
        .tables
        .iter()
        .filter(|(_, versions)| {
            versions.iter().any(|version| version.db.fields.iter().any(|field| references(field, &args.table, &args.column)))
        })
        .map(|(name, _)| name.as_str())
        .collect();
    tables.sort_unstable();

    let mut listed = 0;
    for table in tables {
        let mut found = ReferencingTable { table: table.to_owned(), total: 0, matches: Vec::new() };
        for file in sources.tables(table, ALL_ORIGINS) {
            if file.data.error.is_some() || file.data.table.is_none() {
                result.incomplete_files += 1;
            }
            let (Some(version), Some(parsed)) = (file.version(schema, table), &file.data.table) else { continue };
            let fields = &version.db.fields;
            let columns: Vec<usize> =
                (0..fields.len()).filter(|&column| references(&fields[column], &args.table, &args.column)).collect();
            if columns.is_empty() {
                continue;
            }
            for (row, cells) in parsed.rows.iter().enumerate() {
                for &column in &columns {
                    let Some(cell) = cells.get(column) else { continue };
                    if !matches_key(cell, &file.data.buf, &args.value, &units) {
                        continue;
                    }
                    found.total += 1;
                    if listed < max_matches {
                        listed += 1;
                        found.matches.push(ReferenceMatch {
                            pack_path: file.pack.path.clone(),
                            pack_label: file.pack.label.clone(),
                            origin: file.pack.origin,
                            file_path: file.file_name.clone(),
                            row_index: row,
                            column_name: fields[column].name.clone(),
                            row_key: row_key(&file, fields, row),
                        });
                    }
                }
            }
        }
        if found.total > 0 {
            result.total += found.total;
            result.tables.push(found);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{json, Value};

    use super::super::sources::{ToolEnv, ToolPack};
    use super::*;
    use crate::packs::tests::{backend, build_pack, temp_dir, Entry};
    use crate::packs::view_schema;
    use whmm_core::pack::PackGame;

    fn field(name: &str, ty: &str, key: bool, reference: Value) -> Value {
        json!({"name": name, "field_type": ty, "is_key": key, "default_value": "", "is_filename": false,
               "is_reference": reference, "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
    }

    /// `links_tables` changed: version 0 has `unit` second, version 1 first, and version 1's `other` no longer
    /// references a unit.
    fn schema(dir: &Path) -> String {
        let unit = || json!(["units", "key"]);
        let definitions = json!({
            "units_tables": [{"version": 0, "fields": [field("key", "StringU8", true, Value::Null)]}],
            "groups_tables": [{"version": 0, "fields": [field("key", "StringU8", true, Value::Null)]}],
            "links_tables": [
                {"version": 1, "fields": [field("unit", "StringU8", true, unit()), field("other", "StringU8", true, json!(["groups", "key"]))]},
                {"version": 0, "fields": [field("other", "StringU8", true, unit()), field("unit", "StringU8", true, unit())]},
            ],
            "options_tables": [{"version": 0, "fields": [field("id", "StringU8", true, Value::Null), field("unit", "OptionalStringU8", false, unit())]}],
        });
        let path = dir.join("schema_wh3.json.zst");
        let text = json!({ "definitions": definitions }).to_string();
        std::fs::write(&path, whmm_core::zstd_codec::compress(text.as_bytes(), 3).unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn table(version: i32, rows: &[&[&str]], optional: Option<usize>) -> Vec<u8> {
        let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
        out.extend_from_slice(&version.to_le_bytes());
        out.push(1);
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for row in rows {
            for (column, text) in row.iter().enumerate() {
                if optional == Some(column) {
                    out.push(u8::from(!text.is_empty()));
                    if text.is_empty() {
                        continue;
                    }
                }
                out.extend_from_slice(&(text.len() as u16).to_le_bytes());
                out.extend_from_slice(text.as_bytes());
            }
        }
        out
    }

    fn pack(dir: &Path, name: &str, origin: PackOrigin, entries: &[Entry]) -> ToolPack {
        let path = dir.join(name);
        std::fs::write(&path, build_pack(entries)).unwrap();
        ToolPack { path: path.to_string_lossy().into_owned(), label: name.to_owned(), origin }
    }

    fn env(schema_path: &str, packs: Vec<ToolPack>) -> ToolEnv {
        ToolEnv {
            shared: backend().shared.clone(),
            game: PackGame::Wh3,
            schema: view_schema(schema_path).unwrap(),
            data_folder: None,
            db_pack_name: "db.pack".to_owned(),
            vanilla_index: None,
            packs,
            loc_cache_path: None,
        }
    }

    fn args(value: &str) -> FindReferencesArgs {
        FindReferencesArgs { table: "units_tables".into(), column: "key".into(), value: value.into() }
    }

    /// `table pack row column key` of every listed match.
    fn lines(result: &FindReferencesResult) -> Vec<String> {
        let line = |table: &ReferencingTable, m: &ReferenceMatch| {
            format!("{} {} {} {} {}", table.table, m.pack_label, m.row_index, m.column_name, m.row_key)
        };
        result.tables.iter().flat_map(|table| table.matches.iter().map(move |m| line(table, m))).collect()
    }

    #[test]
    fn uses_the_columns_of_each_files_own_version() {
        let dir = temp_dir("references-versions");
        let schema = schema(&dir);
        let old = Entry { name: "db\\links_tables\\old", payload: table(0, &[&["a", "x"], &["x", "a"]], None) };
        let new = Entry { name: "db\\links_tables\\new", payload: table(1, &[&["x", "a"], &["a", "x"], &["A", "x"]], None) };
        let packs = vec![pack(&dir, "one.pack", PackOrigin::Current, &[old]), pack(&dir, "two.pack", PackOrigin::EnabledMod, &[new])];
        let env = env(&schema, packs);
        let result = find_references(&Sources::new(&env), &args("a")).unwrap();
        assert_eq!(
            lines(&result),
            ["links_tables one.pack 0 other a | x", "links_tables one.pack 1 unit x | a", "links_tables two.pack 1 unit a | x"]
        );
        assert_eq!((result.total, result.incomplete_files), (3, 0));
    }

    #[test]
    fn empty_cells_and_an_empty_key_never_match() {
        let dir = temp_dir("references-empty");
        let schema = schema(&dir);
        let options = Entry { name: "db\\options_tables\\data__", payload: table(0, &[&["1", ""], &["2", "0"]], Some(1)) };
        let env = env(&schema, vec![pack(&dir, "one.pack", PackOrigin::Current, &[options])]);
        let sources = Sources::new(&env);
        assert_eq!(lines(&find_references(&sources, &args("0")).unwrap()), ["options_tables one.pack 1 unit 2"]);
        assert_eq!(find_references(&sources, &args("")).unwrap().total, 0);
    }

    #[test]
    fn counts_what_the_cap_leaves_out_and_reports_damaged_files() {
        let dir = temp_dir("references-cap");
        let schema = schema(&dir);
        let links = Entry { name: "db\\links_tables\\data__", payload: table(1, &[&["a", "1"], &["a", "2"], &["a", "3"]], None) };
        let mut cut = table(0, &[&["1", "a"], &["2", "a"]], Some(1));
        cut.truncate(cut.len() - 1);
        let options = Entry { name: "db\\options_tables\\data__", payload: cut };
        let env = env(&schema, vec![pack(&dir, "one.pack", PackOrigin::Current, &[links, options])]);
        let result = find(&Sources::new(&env), &args("a"), 2).unwrap();
        let counts: Vec<_> = result.tables.iter().map(|t| (t.table.as_str(), t.total, t.matches.len())).collect();
        assert_eq!(counts, [("links_tables", 3, 2), ("options_tables", 1, 0)]);
        assert_eq!((result.total, result.incomplete_files), (4, 1));
    }
}
