//! The keys a reference column may hold.
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use whmm_core::db::FieldType;

use super::names::{LocEntry, NameLookup};
use super::sources::{PackOrigin, ALL_ORIGINS};
use super::Sources;
use crate::error::CommandError;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReferenceKeysArgs {
    /// The referenced table and column.
    pub table: String,
    pub column: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReferenceKeysResult {
    /// The distinct keys, sorted without regard to case.
    pub keys: Vec<String>,
    /// The localised name of each key, "" without one. Empty when no key has a name.
    pub names: Vec<String>,
    /// The packs, other than vanilla ones, that keys come from.
    pub packs: Vec<KeySource>,
    /// Index in `keys` -> index in `packs`. A key that is not listed comes from vanilla.
    pub sources: BTreeMap<usize, usize>,
    /// Whether a key that is not listed is known not to exist: the vanilla table and every mod's files were read.
    pub complete: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct KeySource {
    pub label: String,
    pub origin: PackOrigin,
}

/// Long names only cost space: the list shows one line of each.
const NAME_CHARS: usize = 100;

/// The row's name among its localised texts: a field called a name first, since a row may have a description too.
fn display_name(entries: Vec<LocEntry>) -> String {
    let mut texts: Vec<(bool, String)> = entries
        .into_iter()
        .filter_map(|entry| Some((!entry.field.contains("name"), entry.text.filter(|text| !text.trim().is_empty())?)))
        .collect();
    texts.sort_by_key(|(not_a_name, _)| *not_a_name);
    let text = texts.into_iter().next().map(|(_, text)| text).unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_CHARS).collect()
}

/// Every value of `column` in the files of `table` of those packs, as resolved UTF-16 text. Also used by `check`.
/// `None` when no file of the table could be read, so a caller does not take a missing table for an empty one.
pub(crate) fn column_values(
    sources: &Sources<'_>,
    table: &str,
    column: &str,
    origins: &[PackOrigin],
) -> Option<HashSet<Vec<u16>>> {
    let mut values = None;
    for file in sources.tables(table, origins) {
        let Some(version) = file.version(sources.schema(), table) else { continue };
        let Some(index) = version.db.fields.iter().rposition(|field| field.name == column) else { continue };
        let values = values.get_or_insert_with(HashSet::new);
        values.extend((0..file.row_count()).filter_map(|row| file.cell(row, index)));
    }
    values
}

pub(crate) fn reference_keys(sources: &Sources<'_>, args: &ReferenceKeysArgs) -> Result<ReferenceKeysResult, CommandError> {
    struct Key {
        text: String,
        name: String,
        source: Option<usize>,
    }
    let lookup = NameLookup::new(sources);
    let has_lookup = lookup.is_available();
    let mut packs: Vec<KeySource> = Vec::new();
    let mut last_pack = None;
    let mut seen = HashSet::new();
    let mut keys: Vec<Key> = Vec::new();
    let (mut has_vanilla, mut all_read) = (false, true);

    for file in sources.tables(&args.table, ALL_ORIGINS) {
        all_read &= file.data.error.is_none();
        let Some(version) = file.version(sources.schema(), &args.table) else {
            all_read = false;
            continue;
        };
        let is_vanilla = file.pack.origin == PackOrigin::Vanilla;
        has_vanilla |= is_vanilla;
        let fields = &version.db.fields;
        let Some(index) = fields.iter().rposition(|field| field.name == args.column) else { continue };
        let is_optional = fields[index].field_type == FieldType::OptionalStringU8;
        // The localised texts belong to the whole key, so they only name the value when it is all of the key.
        let is_named = has_lookup && fields.iter().enumerate().all(|(at, field)| field.is_key == (at == index));
        for row in 0..file.row_count() {
            let Some(text) = file.cell_text(row, index) else { continue };
            // An empty optional cell resolves to "0".
            if text.is_empty() || (is_optional && text == "0") || seen.contains(&text) {
                continue;
            }
            seen.insert(text.clone());
            let name = if is_named {
                display_name(lookup.row_entries(&args.table, version, &|column| file.cell_text(row, column)))
            } else {
                String::new()
            };
            let source = (!is_vanilla).then(|| {
                // Files come pack by pack, so a pack is new when it is not the last one.
                if last_pack.as_ref() != Some(&file.pack.path) {
                    last_pack = Some(file.pack.path.clone());
                    packs.push(KeySource { label: file.pack.label.clone(), origin: file.pack.origin });
                }
                packs.len() - 1
            });
            keys.push(Key { text, name, source });
        }
    }

    keys.sort_by_cached_key(|key| (key.text.to_lowercase(), key.text.clone()));
    let sources = keys.iter().enumerate().filter_map(|(at, key)| Some((at, key.source?))).collect();
    let has_names = keys.iter().any(|key| !key.name.is_empty());
    let (keys, mut names): (Vec<_>, Vec<_>) = keys.into_iter().map(|key| (key.text, key.name)).unzip();
    if !has_names {
        names.clear();
    }
    Ok(ReferenceKeysResult { keys, names, packs, sources, complete: has_vanilla && all_read })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use whmm_core::pack::PackGame;

    use super::super::sources::{ToolEnv, ToolPack};
    use super::*;
    use crate::packs::tests::{backend, build_pack, schema_file, temp_dir, things, Entry};
    use crate::packs::view_schema;

    type Row<'a> = (&'a str, i32, f32, Option<&'a str>);

    fn pack(dir: &Path, name: &str, origin: PackOrigin, rows: &[Row<'_>], cut: usize) -> ToolPack {
        let path = dir.join(name);
        let entry = Entry { name: "db\\things_tables\\data__", payload: things(rows, cut) };
        std::fs::write(&path, build_pack(&[entry])).unwrap();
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

    fn keys(env: &ToolEnv, table: &str, column: &str) -> ReferenceKeysResult {
        let args = ReferenceKeysArgs { table: table.to_owned(), column: column.to_owned() };
        reference_keys(&Sources::new(env), &args).unwrap()
    }

    fn row<'a>(key: &'a str, opt: Option<&'a str>) -> Row<'a> {
        (key, 1, 1.0, opt)
    }

    #[test]
    fn lists_each_key_once_with_the_first_pack_that_has_it() {
        let dir = temp_dir("reference-keys");
        let schema = schema_file(&dir);
        let env = env(&schema, vec![
            pack(&dir, "mine.pack", PackOrigin::Current, &[row("b_mine", None), row("shared", None), row("", None)], 0),
            pack(&dir, "unused.pack", PackOrigin::Open, &[row("shared", None)], 0),
            pack(&dir, "mod.pack", PackOrigin::EnabledMod, &[row("C_mod", None), row("shared", None)], 0),
            pack(&dir, "db.pack", PackOrigin::Vanilla, &[row("a", None), row("shared", None), row("d", None)], 0),
        ]);
        let result = keys(&env, "things_tables", "key");
        assert_eq!(result.keys, ["a", "b_mine", "C_mod", "d", "shared"]);
        assert_eq!(result.packs.iter().map(|pack| pack.label.as_str()).collect::<Vec<_>>(), ["mine.pack", "mod.pack"]);
        assert_eq!(result.sources, BTreeMap::from([(1, 0), (2, 1), (4, 0)]));
        assert!(result.complete);
    }

    #[test]
    fn an_empty_optional_cell_is_no_key() {
        let dir = temp_dir("reference-keys-optional");
        let schema = schema_file(&dir);
        let rows = [row("a", None), row("b", Some("x")), row("c", Some(""))];
        let env = env(&schema, vec![pack(&dir, "db.pack", PackOrigin::Vanilla, &rows, 0)]);
        assert_eq!(keys(&env, "things_tables", "opt").keys, ["x"]);
    }

    #[test]
    fn is_incomplete_without_vanilla_or_after_a_read_error() {
        let dir = temp_dir("reference-keys-incomplete");
        let schema = schema_file(&dir);
        let mine = pack(&dir, "mine.pack", PackOrigin::Current, &[row("a", None), row("b", None)], 1);
        let vanilla = pack(&dir, "db.pack", PackOrigin::Vanilla, &[row("c", None)], 0);
        assert!(!keys(&env(&schema, Vec::new()), "things_tables", "key").complete);
        assert!(!keys(&env(&schema, vec![mine.clone()]), "things_tables", "key").complete);
        let damaged = keys(&env(&schema, vec![mine, vanilla]), "things_tables", "key");
        assert_eq!((damaged.keys.first().map(String::as_str), damaged.complete), (Some("a"), false));
    }

    #[test]
    fn prefers_the_name_over_other_texts_of_the_row() {
        let entry = |field: &str, text: Option<&str>| LocEntry {
            field: field.to_owned(),
            loc_key: String::new(),
            text: text.map(str::to_owned),
        };
        let description = entry("description", Some("Long  text\nhere"));
        assert_eq!(display_name(vec![description.clone(), entry("onscreen_name", Some("Swordsmen"))]), "Swordsmen");
        assert_eq!(display_name(vec![description, entry("onscreen_name", None)]), "Long text here");
        assert_eq!(display_name(Vec::new()), "");
    }

    /// `WHMM_GAME_DATA=<data folder> cargo test -p whmm-backend --release --lib db_tools::keys -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the installed game"]
    fn vanilla_timing() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut env = env(&root.join("schema/schema_wh3.json.zst").to_string_lossy(), Vec::new());
        env.data_folder = Some(std::env::var("WHMM_GAME_DATA").unwrap());
        for (table, column) in [("land_units_tables", "key"), ("effects_tables", "effect"), ("models_building_tables", "key")] {
            for run in ["cold", "warm"] {
                let start = std::time::Instant::now();
                let result = keys(&env, table, column);
                println!("{table} {run}: {:?}, {} keys, complete {}", start.elapsed(), result.keys.len(), result.complete);
            }
        }
    }
}
