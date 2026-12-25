//! What the viewer shows of a pack: the view of selected tables, the file list and the flow entries.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::SystemTime;

use serde::Deserialize;
use serde_json::value::RawValue;
use whmm_core::db::{CellValue, FieldType};
use whmm_core::pack::{PackEntry, PackGame};
use whmm_core::pack_write::normalize_pack_file_path_key;
use whmm_core::vanilla_db_cache::reader::{TypedColumn, TypedTable, VanillaDbCache};

use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::pack_view::{
    view_version_index, CellsView, Column, PackViewData, PackViewJson, PackedFileEntry, PackedFileView,
    PackedFilesMap, RawText, Rows, VanillaPackedFileView, ViewSchema, LOC_VERSION_JSON,
};
use crate::vanilla_cache::{db_reader, registry_key};
use super::registry::{OpenPack, PackRegistry, Stamp, view_schema};
use super::{base_name, game_of, is_loc_name, parse_db_table_path};
use super::tables::{db_columns, loc_columns, read_db_table, read_loc_table};

// ---------------------------------------------------------------------------------------------------------------
// Selection

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PackSelector {
    /// A `DBTable`: every file whose name starts with `<dbFolder>\<dbName>\<dbSubname>`.
    #[serde(rename_all = "camelCase")]
    Table {
        db_name: String,
        db_subname: String,
        /// Absent means the live `db` folder; `""` is a loc one folder deep.
        #[serde(default)]
        #[specta(optional)]
        db_folder: Option<String>,
    },
    /// The file with exactly this name.
    #[serde(rename_all = "camelCase")]
    File { file_name: String },
    /// Bounded exact-file batch used by the viewer's TSV export.
    #[serde(rename_all = "camelCase")]
    Files { file_names: Vec<String> },
}

const MAX_EXACT_FILE_SELECTOR_PATHS: usize = 50;

/// `getDBPackedFilePath`.
pub(super) fn table_path(db_name: &str, db_subname: &str, db_folder: Option<&str>) -> String {
    let folder = db_folder.unwrap_or("db");
    let path = format!("{db_name}\\{db_subname}");
    if folder.is_empty() {
        path
    } else {
        format!("{folder}\\{path}")
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackViewArgs {
    pub path: String,
    pub game: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The table to parse; none gives the pack's file list only.
    #[serde(default)]
    #[specta(optional)]
    pub selector: Option<PackSelector>,
    #[serde(default)]
    pub get_locs: bool,
    /// Serialize non-finite float cell values as text for legacy TSV export.
    #[serde(default)]
    #[specta(optional)]
    pub tsv_export: bool,
    /// The vanilla DB cache (`WDBC`). Used when `path` is the pack the cache was built from, the selector names one
    /// existing table and no locs are asked for; any problem with it falls back to parsing the pack.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
}

/// One file of the view, before it becomes a `PackedFile`.
struct Selected {
    index: usize,
    name: String,
    is_loc: bool,
}

/// A table from the vanilla DB cache, as `fillPackedFileFromVanillaCache` fills it.
struct VanillaFill {
    rows: Vec<Vec<CellValue>>,
    columns: Arc<[Column]>,
    version: Option<i32>,
    guid: Option<String>,
}

fn typed_value(ty: &FieldType, column: &TypedColumn, row: usize) -> Option<CellValue> {
    Some(match column {
        TypedColumn::I64(values) => CellValue::I64(values[row].parse().ok()?),
        TypedColumn::Strings(values) => match ty {
            FieldType::StringU16 => CellValue::StringU16(values[row].encode_utf16().collect()),
            _ => CellValue::StringU8(values[row].clone()),
        },
        TypedColumn::OptionalStrings(values, present) => {
            CellValue::OptionalStringU8(present[row].then(|| values[row].clone()))
        }
        TypedColumn::Booleans(values) => CellValue::Boolean(u8::from(values[row])),
        TypedColumn::Numbers(values) => {
            let v = values[row];
            match ty {
                FieldType::I16 => CellValue::I16(v as i16),
                FieldType::F32 => CellValue::F32(v as f32),
                FieldType::F64 => CellValue::F64(v),
                _ => CellValue::I32(v as i32),
            }
        }
    })
}

fn typed_rows(types: &[FieldType], typed: &TypedTable) -> Option<Vec<Vec<CellValue>>> {
    let mut rows = Vec::with_capacity(typed.row_count);
    for row in 0..typed.row_count {
        let mut cells = Vec::with_capacity(typed.columns.len());
        for (ty, (_, column)) in types.iter().zip(&typed.columns) {
            cells.push(typed_value(ty, column, row)?);
        }
        rows.push(cells);
    }
    Some(rows)
}

pub(super) fn same_path(a: &str, b: &str) -> bool {
    let Ok(a) = std::fs::canonicalize(a) else {
        return false;
    };
    let Ok(b) = std::fs::canonicalize(b) else {
        return false;
    };
    registry_key(&a.to_string_lossy()) == registry_key(&b.to_string_lossy())
}

fn pack_stamp_matches(
    size: u64,
    modified: Option<SystemTime>,
    cache_size: Option<f64>,
    cache_mtime_ns: Option<&str>,
    cache_mtime_ms: Option<f64>,
) -> bool {
    let modified_ns = modified
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().to_string());
    let modified_ms = modified.and_then(whmm_core::js::node_mtime_ms);
    cache_size == Some(size as f64)
        && if let Some(cache_mtime_ns) = cache_mtime_ns {
            Some(cache_mtime_ns) == modified_ns.as_deref()
        } else {
            cache_mtime_ms == modified_ms
        }
}

#[cfg(test)]
mod pack_stamp_identity_tests {
    use super::pack_stamp_matches;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn ns_less_legacy_identity_matches_nodes_split_fractional_milliseconds() {
        let modified = UNIX_EPOCH + Duration::new(1_704_001_234, 1_100);
        let node_value = 1_704_001_234_000.0012;
        let old_rust_value =
            modified.duration_since(UNIX_EPOCH).unwrap().as_nanos() as f64 / 1_000_000.0;
        assert_ne!(old_rust_value, node_value);
        assert!(pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            Some(node_value)
        ));
        assert!(!pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            Some(old_rust_value)
        ));
        assert!(pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            Some("1704001234000001100"),
            None
        ));
    }

    #[test]
    fn times_before_1970_have_no_millisecond_identity() {
        let modified = UNIX_EPOCH - Duration::new(86_400, 0);
        assert!(pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            None
        ));
        assert!(!pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            Some(-86_400_000.0)
        ));
        assert!(!pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            Some("0"),
            None
        ));
    }
}

/// The vanilla cache path of `getPackData`: the table rows rebuilt from the cache, or `None` when TypeScript would
/// fall back to parsing the pack (no cache, another pack, an unknown table, a layout that disagrees with the schema,
/// anything unreadable).
fn vanilla_fill(
    ctx: &CommandContext,
    cache_path: &str,
    pack_path: &str,
    game: PackGame,
    pack_stamp: Stamp,
    name: &str,
    schema: &ViewSchema,
) -> Option<(VanillaFill, usize)> {
    let reader: Arc<VanillaDbCache> = db_reader(&ctx.backend().shared.caches, cache_path).ok()?;
    let meta = reader.meta();
    let (size, modified) = (pack_stamp.size, pack_stamp.modified());
    if meta.game.as_deref() != Some(game.id())
        || !meta
            .db_pack_path
            .as_deref()
            .is_some_and(|p| same_path(p, pack_path))
        || !pack_stamp_matches(
            size,
            modified,
            meta.db_pack_size,
            meta.db_pack_mtime_ns.as_deref(),
            meta.db_pack_mtime_ms,
        )
    {
        return None;
    }
    let meta = reader.table_meta(name)?.clone();
    let packed_version = meta.packed_file_version.map(|v| v as i32);
    let (_, db_name, _) = parse_db_table_path(name)?;
    let versions = schema.tables.get(db_name)?;
    let chosen = view_version_index(versions, packed_version)?;
    // `describeSchemaDisagreement`
    let fields = &versions[chosen].db.fields;
    if versions[chosen].db.version as f64 != meta.schema_version
        || fields.len() != meta.columns.len()
        || fields.iter().zip(&meta.columns).any(|(f, c)| {
            f.name != c.name || f.field_type.name() != c.field_type || f.is_key != c.is_key
        })
    {
        return None;
    }
    let typed = match reader.typed_table(name) {
        Ok(Some(typed)) => typed,
        Ok(None) => return None,
        Err(e) => {
            log::warn!(
                "pack view: vanilla DB cache could not serve {name}, parsing the pack: {}",
                e.message()
            );
            return None;
        }
    };
    let types: Vec<FieldType> = fields.iter().map(|f| f.field_type.clone()).collect();
    let rows = typed_rows(&types, &typed)?;
    let columns: Arc<[Column]> = fields
        .iter()
        .zip(&meta.columns)
        .map(|(f, c)| Column {
            name: f.name.clone(),
            ty: f.field_type.clone(),
            is_key: c.is_key,
        })
        .collect();
    Some((
        VanillaFill {
            rows,
            columns,
            version: packed_version,
            guid: meta.guid.clone(),
        },
        chosen,
    ))
}

fn index_fields(entry: &PackEntry) -> (String, u32, u64, bool, Option<u32>) {
    (
        entry.name.clone(),
        entry.file_size,
        entry.start_pos,
        entry.is_compressed,
        entry.file_name_hash,
    )
}

/// `getPackViewData(readPack(...), selector, getLocs)`. `None` where TypeScript returns `undefined`.
fn build_view(
    ctx: &CommandContext,
    pack: &OpenPack,
    args: &PackViewArgs,
    schema: &Arc<ViewSchema>,
) -> Result<Option<PackViewData>, CommandError> {
    let mut get_locs = args.get_locs;
    let prefix = match &args.selector {
        Some(PackSelector::Table {
            db_name,
            db_subname,
            db_folder,
        }) => {
            let path = table_path(db_name, db_subname, db_folder.as_deref());
            // A loc asked for as a table needs the loc reader on.
            if is_loc_name(&path) {
                get_locs = true;
            }
            Some(path)
        }
        _ => None,
    };
    let exact = match &args.selector {
        Some(PackSelector::File { file_name }) => Some(file_name.as_str()),
        _ => None,
    };
    let exact_files = match &args.selector {
        Some(PackSelector::Files { file_names }) => Some(file_names),
        _ => None,
    };
    let exact_file_keys = exact_files.map(|names| {
        names
            .iter()
            .map(|name| normalize_pack_file_path_key(name))
            .collect::<HashSet<_>>()
    });
    let export_batch = args.tsv_export && exact_files.is_some();

    let mut selected: Vec<Selected> = Vec::new();
    for (index, entry) in pack.sorted() {
        let hit = match (&prefix, exact, exact_files) {
            (Some(p), _, _) => entry.name.starts_with(p.as_str()),
            (_, Some(n), _) => entry.name == n,
            (_, _, Some(_)) => exact_file_keys
                .as_ref()
                .is_some_and(|keys| keys.contains(&normalize_pack_file_path_key(&entry.name))),
            _ => false,
        };
        if hit {
            // Exact TSV export batches name LOC files explicitly, without enabling the viewer's all-LOC mode.
            // Keep those selected entries on the LOC reader path while leaving unrelated LOC files untouched.
            selected.push(Selected {
                index,
                name: entry.name.clone(),
                is_loc: export_batch && is_loc_name(&entry.name),
            });
        }
    }
    let selected_count = selected.len();
    if get_locs {
        for (index, entry) in pack.sorted() {
            if entry.name.ends_with(".loc") {
                selected.push(Selected {
                    index,
                    name: entry.name.clone(),
                    is_loc: true,
                });
            }
        }
    }
    let loc_names: std::collections::HashSet<&str> = selected[selected_count..]
        .iter()
        .map(|s| s.name.as_str())
        .collect();

    // The vanilla cache serves one exact table, never with locs.
    let vanilla = args
        .vanilla_db_cache_path
        .as_deref()
        .filter(|_| !get_locs)
        .and_then(|cache| {
            let wanted = prefix.as_deref()?;
            let hit = selected.iter().find(|s| s.name == wanted)?;
            let (fill, chosen) = vanilla_fill(
                ctx, cache, &pack.path, pack.game, pack.stamp, &hit.name, schema,
            )?;
            Some((hit.index, fill, chosen))
        });

    let mut packed: Vec<(String, PackedFileEntry)> = Vec::new();
    let mut put =
        |name: String, entry: PackedFileEntry| match packed.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = entry,
            None => packed.push((name, entry)),
        };
    let identity = schema.revision;
    let vanilla_index = vanilla.as_ref().map(|(index, _, _)| *index);
    let mut vanilla = vanilla;
    for file in &selected {
        let entry = &pack.entries()[file.index];
        let (name, file_size, start_pos, is_compressed, file_name_hash) = index_fields(entry);
        let as_loc = file.is_loc || loc_names.contains(file.name.as_str());
        if !file.is_loc && vanilla.as_ref().is_some_and(|(i, _, _)| *i == file.index) {
            let (_, fill, chosen) = vanilla.take().expect("checked");
            let (_, db_name, _) =
                parse_db_table_path(&file.name).expect("served table has a db path");
            let version = &schema.tables[db_name][chosen];
            put(
                name,
                PackedFileEntry::Vanilla(VanillaPackedFileView {
                    name: file.name.clone(),
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    schema_fields: CellsView {
                        cols: fill.columns,
                        rows: Rows::Typed(fill.rows),
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(version.json()),
                    version: fill.version,
                    guid: fill.guid,
                }),
            );
            continue;
        }
        // The GUI cache path clones the index and fills one exact descriptor. Prefix siblings remain index-only and
        // are prepared with their viewer schema but no parsed rows.
        if !file.is_loc && vanilla_index.is_some() {
            let Some((_, db_name, _)) = parse_db_table_path(&file.name) else {
                if export_batch {
                    continue;
                }
                return Ok(None);
            };
            let Some(versions) = schema.tables.get(db_name) else {
                if export_batch {
                    continue;
                }
                return Ok(None);
            };
            let Some(view_index) = view_version_index(versions, None) else {
                if export_batch {
                    continue;
                }
                return Ok(None);
            };
            put(
                name.clone(),
                PackedFileEntry::Pack(PackedFileView {
                    name,
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    guid: None,
                    version: None,
                    db_preamble: None,
                    schema_fields: CellsView {
                        cols: db_columns(schema, db_name, view_index),
                        rows: Rows::Empty,
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(versions[view_index].json()),
                    parse_error: None,
                    read_only: None,
                }),
            );
            continue;
        }
        if as_loc {
            let data = pack.table((file.index, 0), || read_loc_table(pack, file.index));
            let read_only = data.error.is_some();
            put(
                name.clone(),
                PackedFileEntry::Pack(PackedFileView {
                    name,
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    guid: None,
                    version: None,
                    db_preamble: None,
                    schema_fields: CellsView {
                        cols: loc_columns(),
                        rows: Rows::Parsed(data.clone()),
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(Arc::from(LOC_VERSION_JSON)),
                    parse_error: data.error.clone(),
                    read_only: read_only.then_some(true),
                }),
            );
            continue;
        }
        if is_loc_name(&file.name) {
            // `getDBVersion` gives a loc file the loc schema even though nothing read its rows.
            put(
                name.clone(),
                PackedFileEntry::Pack(PackedFileView {
                    name,
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    guid: None,
                    version: None,
                    db_preamble: None,
                    schema_fields: CellsView {
                        cols: loc_columns(),
                        rows: Rows::Empty,
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(Arc::from(LOC_VERSION_JSON)),
                    parse_error: None,
                    read_only: None,
                }),
            );
            continue;
        }
        // A file with no schema for the viewer: `getPackViewData` gives up on the whole view.
        let Some((_, db_name, _)) = parse_db_table_path(&file.name) else {
            if export_batch {
                continue;
            }
            return Ok(None);
        };
        let Some(versions) = schema.tables.get(db_name) else {
            if export_batch {
                continue;
            }
            return Ok(None);
        };
        let data = pack.table((file.index, identity), || {
            read_db_table(pack, file.index, db_name, schema)
        });
        let Some(view_index) = view_version_index(versions, data.version) else {
            if export_batch {
                continue;
            }
            return Ok(None);
        };
        let columns = db_columns(schema, db_name, view_index);
        // Rows only exist when the parse used the layout the view shows (always, but for an unusable version).
        let rows = match (&data.table, data.parse_version) {
            (Some(_), Some(parsed)) if parsed == view_index => Rows::Parsed(data.clone()),
            _ => Rows::Empty,
        };
        let read_only = data.error.is_some();
        put(
            name.clone(),
            PackedFileEntry::Pack(PackedFileView {
                name,
                file_size,
                start_pos,
                is_compressed,
                file_name_hash,
                guid: data.guid.clone(),
                version: data.version,
                db_preamble: data.preamble.clone(),
                schema_fields: CellsView {
                    cols: columns,
                    rows,
                    tsv_export: args.tsv_export,
                },
                table_schema: RawText(versions[view_index].json()),
                parse_error: data.error.clone(),
                read_only: read_only.then_some(true),
            }),
        );
    }
    Ok(Some(PackViewData {
        pack_name: base_name(&args.path),
        pack_path: args.path.clone(),
        tables: if args.tsv_export {
            Vec::new()
        } else {
            pack.names()
        },
        packed_files: PackedFilesMap(packed),
    }))
}

/// The pack as the viewer shows it: the file list, plus the selected table files and (with `getLocs`) every loc file,
/// each with its amended cells and schema. A table that failed part way carries the rows read before that,
/// `parseError` and `readOnly: true`. `null` where `getPackViewData` returns `undefined`.
pub async fn pack_view(
    ctx: CommandContext,
    args: PackViewArgs,
) -> Result<PackViewJson, CommandError> {
    if matches!(args.selector.as_ref(), Some(PackSelector::Files { file_names }) if file_names.len() > MAX_EXACT_FILE_SELECTOR_PATHS)
    {
        return Err(CommandError::invalid_args(format!(
            "At most {MAX_EXACT_FILE_SELECTOR_PATHS} exact files can be selected at once"
        )));
    }
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let schema = view_schema(&args.schema_path)?;
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            ctx.check_cancelled()?;
            let view = build_view(&ctx, &pack, &args, &schema)?;
            let text = serde_json::to_string(&view).map_err(|e| {
                CommandError::internal(format!("pack view failed to serialise: {e}"))
            })?;
            let raw =
                RawValue::from_string(text).map_err(|e| CommandError::internal(e.to_string()))?;
            Ok(PackViewJson(raw))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackFilesListArgs {
    pub path: String,
    pub game: String,
}

#[cfg(any(test, feature = "test-harness"))]
/// `getPackFilesList`: the file names in `readPack` order.
pub async fn pack_files_list(
    ctx: CommandContext,
    args: PackFilesListArgs,
) -> Result<Vec<String>, CommandError> {
    let game = game_of(&args.game)?;
    files_list(ctx.backend(), args.path, game).await
}

pub(crate) async fn files_list(
    backend: &crate::Backend,
    path: String,
    game: PackGame,
) -> Result<Vec<String>, CommandError> {
    let backend = backend.clone();
    backend
        .clone()
        .spawn_cpu(move || {
            if path.starts_with("memory://") {
                let staging = backend.shared.packs.staging(&path)?;
                return Ok(staging.upserts.into_iter().map(|file| file.name).collect());
            }
            Ok(backend.shared.packs.open(&path, game)?.names())
        })
        .await?
}

fn is_flow_entry(name: &str) -> bool {
    name.trim().replace('/', "\\").to_ascii_lowercase().starts_with("whmmflows\\")
}

/// List effective flow entries, retaining disk order followed by pending upserts.
pub(crate) fn read_flow_entries(
    registry: &PackRegistry,
    path: &str,
    game: PackGame,
    read_disk: bool,
    read_content: bool,
) -> Result<Vec<(String, Option<String>)>, CommandError> {
    let staging = registry.staging(path)?;
    let pending = staging.upserts.iter().filter(|file| is_flow_entry(&file.name));
    let overridden: std::collections::HashSet<_> = staging.deleted.iter().chain(pending.clone().map(|file| &file.name))
        .map(|name| normalize_pack_file_path_key(name)).collect();
    let mut flows = Vec::new();
    let disk = read_disk && !path.starts_with("memory://");
    let reader = if disk { Some(registry.open(path, game)?) } else { None };
    if let Some(reader) = reader {
        for (index, entry) in reader.sorted().filter(|(_, file)| is_flow_entry(&file.name) && !overridden.contains(&normalize_pack_file_path_key(&file.name))) {
            let content = if read_content {
                let bytes = reader.payload(index).map_err(CommandError::internal)?;
                Some(String::from_utf8_lossy(&bytes).into_owned())
            } else { None };
            flows.push((entry.name.clone(), content));
        }
    }
    flows.extend(pending.map(|file| (file.name.clone(), read_content.then(|| String::from_utf8_lossy(&file.bytes).into_owned()))));
    Ok(flows)
}
