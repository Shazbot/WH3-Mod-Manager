//! Localised names of DB rows.
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::db::CellValue;
use whmm_core::pack_write::compare_packed_file_names;
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;

use super::sources::{PackOrigin, ToolPack};
use super::Sources;
use crate::error::CommandError;
use crate::pack_view::{TableData, ViewVersion};
use crate::packs::read_loc_table;
use crate::vanilla_cache::loc_reader;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RowNamesArgs {
    pub table: String,
    pub file_path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RowNamesResult {
    /// The first non-empty localised text of each row that has one, by row index.
    names: BTreeMap<usize, String>,
    /// False when the vanilla texts could not be read, so that only the mods' texts are there.
    has_vanilla_texts: bool,
}

/// The localisation entry of one localised field of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocEntry {
    pub field: String,
    pub loc_key: String,
    /// `None` when no loc file has the key.
    pub text: Option<String>,
}

type ModTexts = HashMap<Vec<u16>, Vec<u16>>;

/// Localisation lookups of one request, also used by `keys` and `check`: the packs of the request (staged edits
/// included) over the vanilla localisation cache. Both are read once, on first use.
pub(crate) struct NameLookup<'a> {
    sources: &'a Sources<'a>,
    vanilla: OnceCell<Option<Arc<VanillaLocCache>>>,
    mods: OnceCell<ModTexts>,
}

impl<'a> NameLookup<'a> {
    pub(crate) fn new(sources: &'a Sources<'a>) -> Self {
        Self { sources, vanilla: OnceCell::new(), mods: OnceCell::new() }
    }

    fn vanilla(&self) -> Option<&VanillaLocCache> {
        let env = self.sources.env;
        self.vanilla
            .get_or_init(|| env.loc_cache_path.as_deref().and_then(|path| loc_reader(&env.shared.caches, path).ok()))
            .as_deref()
    }

    /// Whether lookups can answer. Without the vanilla cache a missing text means nothing.
    pub(crate) fn is_available(&self) -> bool {
        self.vanilla().is_some()
    }

    /// One entry per localised field of the version, in schema order; empty for a table without localised fields.
    /// `cell` answers the resolved text of the row's column.
    pub(crate) fn row_entries(
        &self,
        table: &str,
        version: &ViewVersion,
        cell: &dyn Fn(usize) -> Option<String>,
    ) -> Vec<LocEntry> {
        let fields = version.localised_field_names().unwrap_or_default();
        if fields.is_empty() {
            return Vec::new();
        }
        let Some(row_key) = self.row_key(table, version, cell) else { return Vec::new() };
        let prefix = table.strip_suffix("_tables").unwrap_or(table);
        fields
            .iter()
            .map(|field| {
                let loc_key = format!("{prefix}_{field}_{row_key}");
                LocEntry { field: field.clone(), text: self.text(&loc_key), loc_key }
            })
            .collect()
    }

    /// The key columns' texts in a row. The columns are chosen as DB Clone does (`db_clone/execute.rs`): the schema's
    /// order, else the only column other tables reference, else the first key column.
    fn row_key(&self, table: &str, version: &ViewVersion, cell: &dyn Fn(usize) -> Option<String>) -> Option<String> {
        let order = version.localised_key_order().ok()?;
        if !order.is_empty() {
            return order.iter().map(|&column| cell(column)).collect();
        }
        let fields = &version.db.fields;
        let column = match self.sources.schema().refs().references().get(table).map(Vec::as_slice) {
            Some([name]) if !name.is_empty() => fields.iter().position(|field| field.name == *name),
            _ => fields.iter().position(|field| field.is_key),
        };
        cell(column?)
    }

    fn text(&self, loc_key: &str) -> Option<String> {
        let key: Vec<u16> = loc_key.encode_utf16().collect();
        if let Some(text) = self.mods.get_or_init(|| self.read_mod_texts()).get(&key) {
            return Some(String::from_utf16_lossy(text));
        }
        self.vanilla()?.get_utf16(&key).ok().flatten()
    }

    fn read_mod_texts(&self) -> ModTexts {
        let mut texts = ModTexts::new();
        for pack in self.sources.env.packs.iter().filter(|pack| pack.origin != PackOrigin::Vanilla) {
            // As everywhere else in the app: in one pack the last file in name order and its last row win.
            for file in self.loc_files(pack).iter().rev() {
                for row in file.table.iter().flat_map(|table| table.rows.iter().rev()) {
                    let [key, text, ..] = row.as_slice() else { continue };
                    let (CellValue::StringU16(key), CellValue::StringU16(text)) = (&key.value, &text.value) else {
                        continue;
                    };
                    if !key.is_empty() && !texts.contains_key(key) {
                        texts.insert(key.clone(), text.clone());
                    }
                }
            }
        }
        texts
    }

    /// The pack's loc files in name order, staged ones in place of those on disk.
    fn loc_files(&self, pack: &ToolPack) -> Vec<Arc<TableData>> {
        let env = self.sources.env;
        let staged = env.shared.packs.staged_tables(&pack.path);
        let mut files: Vec<(String, Arc<TableData>)> = Vec::new();
        if let Ok(open) = env.shared.packs.open(&pack.path, env.game) {
            let mut visited = HashSet::new();
            // Of two entries with the same name only the last is visible.
            for (index, entry) in open.sorted().rev() {
                if !entry.name.to_lowercase().ends_with(".loc")
                    || !visited.insert(entry.name.as_str())
                    || staged.replaces(&entry.name)
                {
                    continue;
                }
                files.push((entry.name.clone(), open.table((index, 0), || read_loc_table(&open, index))));
            }
        }
        files.extend(staged.locs.iter().map(|file| (file.name.clone(), Arc::new(file.read()))));
        files.sort_by(|a, b| compare_packed_file_names(&a.0, &b.0));
        files.into_iter().map(|(_, data)| data).collect()
    }
}

pub(crate) fn row_names(sources: &Sources<'_>, args: &RowNamesArgs) -> Result<RowNamesResult, CommandError> {
    let lookup = NameLookup::new(sources);
    let mut names = BTreeMap::new();
    let files = sources.tables(&args.table, &[PackOrigin::Current]);
    let file = files
        .iter()
        .find(|file| file.file_name == args.file_path)
        .ok_or_else(|| CommandError::invalid_args(format!("{} is not in the pack", args.file_path)))?;
    if let Some(version) = file.version(sources.schema(), &args.table) {
        for row in 0..file.row_count() {
            let entries = lookup.row_entries(&args.table, version, &|column| file.cell_text(row, column));
            if let Some(text) = entries.into_iter().filter_map(|entry| entry.text).find(|text| !text.trim().is_empty()) {
                names.insert(row, text);
            }
        }
    }
    Ok(RowNamesResult { names, has_vanilla_texts: lookup.is_available() })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use serde_json::json;
    use whmm_core::pack::PackGame;
    use whmm_core::vanilla_loc_cache::{build_vanilla_loc_cache, LocPackSpec};

    use super::*;
    use crate::db_tools::ToolEnv;
    use crate::packs::tests::{backend, build_pack, call, loc_file, temp_dir, things, Entry};
    use crate::packs::{base64, view_schema};
    use crate::Backend;

    const TABLE: &str = "db\\things_tables\\mod";

    /// `things_tables` with a localised name and description, keyed by `order`.
    fn schema(dir: &Path, order: &[usize]) -> String {
        let field = |name: &str, ty: &str, key: bool| {
            json!({"name": name, "field_type": ty, "is_key": key, "default_value": "", "is_filename": false,
                   "is_reference": [], "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
        };
        let localised = |name: &str| field(name, "StringU8", false);
        let definitions = json!({"things_tables": [{
            "version": 0,
            "fields": [field("id", "StringU8", true), field("n", "I32", true), field("f", "F32", false),
                       field("opt", "OptionalStringU8", false)],
            "localised_fields": [localised("name"), localised("description")],
            "localised_key_order": order,
        }]});
        let text = json!({ "definitions": definitions }).to_string();
        let path = dir.join(format!("schema_{}.json.zst", order.len()));
        std::fs::write(&path, whmm_core::zstd_codec::compress(text.as_bytes(), 3).unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn write(dir: &Path, name: &str, entries: &[Entry]) -> String {
        let path = dir.join(name);
        std::fs::write(&path, build_pack(entries)).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn vanilla_cache(dir: &Path, rows: &[(&str, &str)]) -> String {
        let pack = write(dir, "local_en.pack", &[Entry { name: "text\\v.loc", payload: loc_file(rows) }]);
        let spec = LocPackSpec { path: pack, entries: vec!["text\\v.loc".into()] };
        let built = build_vanilla_loc_cache(PackGame::Wh3, &[spec], None, &AtomicBool::new(false)).unwrap();
        let path = dir.join("loc.bin");
        std::fs::write(&path, built.bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn env(b: &Backend, schema: &str, packs: &[(&str, PackOrigin)], cache: Option<String>) -> ToolEnv {
        ToolEnv {
            shared: b.shared.clone(),
            game: PackGame::Wh3,
            schema: view_schema(schema).unwrap(),
            data_folder: None,
            db_pack_name: "db.pack".into(),
            vanilla_index: None,
            packs: packs
                .iter()
                .map(|(path, origin)| ToolPack { path: path.to_string(), label: String::new(), origin: *origin })
                .collect(),
            loc_cache_path: cache,
        }
    }

    fn names(env: &ToolEnv) -> serde_json::Value {
        let args = RowNamesArgs { table: "things_tables".into(), file_path: TABLE.into() };
        serde_json::to_value(row_names(&Sources::new(env), &args).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn packs_come_before_vanilla_and_staged_texts_replace_the_ones_on_disk() {
        let dir = temp_dir("row-names");
        let rows = [("a", 1, 0.0, None), ("b", 2, 0.0, None), ("c", 3, 0.0, None), ("d", 4, 0.0, None)];
        let table = Entry { name: TABLE, payload: things(&rows, 0) };
        let current = write(
            &dir,
            "current.pack",
            &[
                table,
                Entry { name: "text\\a.loc", payload: loc_file(&[("things_name_a", "first file")]) },
                Entry { name: "text\\b.loc", payload: loc_file(&[("things_name_a", "old"), ("things_name_a", "on disk")]) },
            ],
        );
        let other = write(
            &dir,
            "other.pack",
            &[Entry { name: "text\\o.loc", payload: loc_file(&[("things_name_a", "other"), ("things_name_b", "other b")]) }],
        );
        let cache = vanilla_cache(
            &dir,
            &[("things_name_b", "vanilla b"), ("things_name_c", ""), ("things_description_c", "about c")],
        );
        let schema = schema(&dir, &[]);
        let b = backend();
        let packs = [(current.as_str(), PackOrigin::Current), (other.as_str(), PackOrigin::EnabledMod)];
        let env = env(&b, &schema, &packs, Some(cache));
        // c has an empty name, so its description stands in; d has no text at all.
        assert_eq!(
            names(&env),
            json!({"names": {"0": "on disk", "1": "other b", "2": "about c"}, "hasVanillaTexts": true})
        );

        let staged = base64(&loc_file(&[("things_name_d", "new")]));
        let operations = json!([{"kind": "upsertBytes", "name": "text\\b.loc", "bytesBase64": staged}]);
        call(&b, "pack_stage", json!({"path": current, "game": "wh3", "operations": operations})).await.unwrap();
        assert_eq!(names(&env)["names"], json!({"0": "first file", "1": "other b", "2": "about c", "3": "new"}));
    }

    #[test]
    fn the_key_joins_the_columns_in_the_schemas_order() {
        let dir = temp_dir("row-names-order");
        let table = Entry { name: TABLE, payload: things(&[("a", 7, 0.0, None)], 0) };
        let loc = Entry { name: "text\\a.loc", payload: loc_file(&[("things_name_7a", "seven")]) };
        let current = write(&dir, "current.pack", &[table, loc]);
        let schema = schema(&dir, &[1, 0]);
        let b = backend();
        let env = env(&b, &schema, &[(&current, PackOrigin::Current)], None);
        assert_eq!(names(&env), json!({"names": {"0": "seven"}, "hasVanillaTexts": false}));

        let sources = Sources::new(&env);
        let lookup = NameLookup::new(&sources);
        let version = &sources.schema().tables["things_tables"][0];
        let entries = lookup.row_entries("things_tables", version, &|column| Some(["x", "1"][column].into()));
        let entry = |field: &str| LocEntry { field: field.into(), loc_key: format!("things_{field}_1x"), text: None };
        assert_eq!(entries, [entry("name"), entry("description")]);
        assert!(!lookup.is_available());
    }
}
