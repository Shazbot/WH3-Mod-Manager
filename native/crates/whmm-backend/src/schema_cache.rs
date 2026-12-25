//! Renderer schema payloads and the header-only default-table-version store used by S9-2.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use specta_typescript::Unknown;
use whmm_core::db::read_preamble;
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{
    PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::pack_view::ViewSchema;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

const DEFAULT_VERSIONS_FILE: &str = "default-table-versions-cache.bin";
const LIVE_DB_ROOT: &str = "db\\";

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDbVersionsArgs {
    pub game: String,
    pub schema_path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeepCloneReferences {
    #[specta(type = Unknown)]
    pub referenced_columns_by_table: Json,
    #[specta(type = Unknown)]
    pub reverse_references_by_table: Json,
    #[specta(type = Unknown)]
    pub numeric_id_field_by_table: Json,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDbVersionsResult {
    #[specta(type = Unknown)]
    pub versions: Json,
    #[specta(type = Unknown)]
    pub that_reference: Json,
    #[specta(type = Unknown)]
    pub references: Json,
    pub deep_clone_references: DeepCloneReferences,
}

pub(crate) struct FlowSchemaData {
    pub(crate) schemas: Json,
    pub(crate) default_table_versions: Json,
    pub(crate) deep_clone_references: Json,
}

fn object(entries: impl IntoIterator<Item = (String, Json)>) -> Json {
    Json::Obj(entries.into_iter().collect())
}

fn renderer_versions(schema: &ViewSchema) -> Json {
    object(schema.table_names.iter().filter_map(|table| {
        schema.tables.get(table).map(|items| {
            let json = items
                .iter()
                .map(|version| serde_json::from_str::<Json>(&version.json()).unwrap_or(Json::Null))
                .collect();
            (table.clone(), Json::Arr(json))
        })
    }))
}

fn deep_clone_payload(schema: &ViewSchema, game: &str) -> DeepCloneReferences {
    let refs = schema.refs();
    let referenced_columns = object(refs.references().iter().map(|(table, fields)| {
        (
            table.to_string(),
            Json::Arr(fields.iter().cloned().map(Json::from).collect()),
        )
    }));
    let reverse_references = object(refs.referenced_by().iter().map(|(table, fields)| {
        (
            table.to_string(),
            object(fields.iter().map(|(field, pairs)| {
                (
                    field.to_string(),
                    Json::Arr(
                        pairs
                            .iter()
                            .map(|(source_table, source_field)| {
                                Json::Arr(vec![
                                    Json::from(source_table.clone()),
                                    Json::from(source_field.clone()),
                                ])
                            })
                            .collect(),
                    ),
                )
            })),
        )
    }));
    let numeric_ids = object(
        whmm_compat::checks::WH3_NUMERIC_ID_TABLES
            .iter()
            .map(|(table, field)| ((*table).to_string(), Json::from((*field).to_string())))
            .filter(|_| game == "wh3"),
    );
    DeepCloneReferences {
        referenced_columns_by_table: referenced_columns,
        reverse_references_by_table: reverse_references,
        numeric_id_field_by_table: numeric_ids,
    }
}

fn schema_payload(schema: &ViewSchema, game: &str) -> SchemaDbVersionsResult {
    let refs = schema.refs();
    let that_reference = object(refs.that_reference().iter().map(|(table, fields)| {
        (
            table.to_string(),
            object(
                fields
                    .iter()
                    .map(|(field, (referenced_table, referenced_field))| {
                        (
                            field.to_string(),
                            Json::Arr(vec![
                                Json::from(referenced_table.clone()),
                                Json::from(referenced_field.clone()),
                            ]),
                        )
                    }),
            ),
        )
    }));
    let deep_clone_references = deep_clone_payload(schema, game);
    SchemaDbVersionsResult {
        versions: renderer_versions(schema),
        that_reference,
        references: deep_clone_references.referenced_columns_by_table.clone(),
        deep_clone_references,
    }
}

pub(crate) fn db_pack_path(data_folder: &str, game: &str) -> Option<String> {
    if data_folder.is_empty() {
        return None;
    }
    Some(
        Path::new(data_folder)
            .join(whmm_flows::nodes::sources::base_pack_name(game)?)
            .to_string_lossy()
            .into_owned(),
    )
}

/// Builds the schema, default versions and Deep Clone payloads used by one Rust flow request. A missing path keeps the
/// historical `null` values for requests that cannot have schema/default data.
pub(crate) fn prepare_flow_schema_data(
    game: &str,
    schema_path: Option<&str>,
    data_folder: &str,
    user_data_path: Option<&str>,
    include_default_versions: bool,
    include_deep_clone_references: bool,
    defaults_optional: bool,
) -> Result<FlowSchemaData, CommandError> {
    let Some(schema_path) = schema_path.filter(|path| !path.is_empty()) else {
        return Ok(FlowSchemaData {
            schemas: Json::Null,
            default_table_versions: Json::Null,
            deep_clone_references: Json::Null,
        });
    };
    let schema = crate::packs::view_schema(schema_path)?;
    let defaults: Result<Option<Json>, CommandError> = (|| {
        if !include_default_versions {
            return Ok(None);
        }
        let Some(pack_path) = db_pack_path(data_folder, game) else {
            return Ok(None);
        };
        let args = DefaultTableVersionsArgs {
            game: game.to_string(),
            db_pack_path: Some(pack_path.clone()),
            schema_path: schema_path.to_string(),
            user_data_path: user_data_path.unwrap_or("").to_string(),
        };
        match user_data_path.filter(|path| !path.is_empty()) {
            Some(_) => Ok(default_table_versions_inner(args)?.map(|record| record.versions)),
            None => {
                let pack_game = PackGame::from_id(game).ok_or_else(|| {
                    CommandError::invalid_args(format!("Unsupported game {game}"))
                })?;
                Ok(Some(build_default_versions(
                    &pack_path, pack_game, &schema,
                )?))
            }
        }
    })();
    let defaults = match defaults {
        Ok(result) => result,
        Err(error) if defaults_optional => {
            log::warn!("Could not prepare launch-flow default table versions: {error}");
            None
        }
        Err(error) => return Err(error),
    };
    let deep_clone_references = if include_deep_clone_references {
        let references = deep_clone_payload(&schema, game);
        let mut object = JsonObject::new();
        object.insert(
            "referencedColumnsByTable",
            references.referenced_columns_by_table,
        );
        object.insert(
            "reverseReferencesByTable",
            references.reverse_references_by_table,
        );
        object.insert(
            "numericIdFieldByTable",
            references.numeric_id_field_by_table,
        );
        Json::Obj(object)
    } else {
        Json::Null
    };
    Ok(FlowSchemaData {
        schemas: renderer_versions(&schema),
        default_table_versions: defaults.unwrap_or(Json::Null),
        deep_clone_references,
    })
}

/// Full, ordered schema versions and the reference payloads used by the renderer and Deep Clone.
#[specta::specta]
pub async fn schema_db_versions(
    ctx: CommandContext,
    args: SchemaDbVersionsArgs,
) -> Result<SchemaDbVersionsResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let schema = crate::packs::view_schema(&args.schema_path)?;
            Ok(schema_payload(&schema, &args.game))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DefaultTableVersionsArgs {
    pub game: String,
    /// Full path to that game's vanilla DB pack; absent when no data folder is configured.
    pub db_pack_path: Option<String>,
    pub schema_path: String,
    pub user_data_path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DefaultTableVersionsResult {
    #[specta(type = Unknown)]
    pub versions: Json,
    pub db_pack_size: f64,
    pub db_pack_mtime_ms: f64,
}

fn game_from_cache(game: &Json, size: f64, mtime: f64) -> Option<DefaultTableVersionsResult> {
    let record = game.as_obj()?;
    let number = |value: &Json| match value {
        Json::Num(number) => Some(*number),
        _ => None,
    };
    if number(record.get("dbPackSize")?)? != size || number(record.get("dbPackMtimeMs")?)? != mtime
    {
        return None;
    }
    let values = record.get("tableNameToVersion")?.as_obj()?;
    if values
        .iter()
        .any(|(_, value)| !matches!(value, Json::Num(version) if version.is_finite()))
    {
        return None;
    }
    Some(DefaultTableVersionsResult {
        versions: Json::Obj(values.clone()),
        db_pack_size: size,
        db_pack_mtime_ms: mtime,
    })
}

fn db_pack_stamp(path: &Path) -> Result<(f64, f64), CommandError> {
    let metadata = std::fs::metadata(path).map_err(|e| {
        CommandError::internal(format!("Cannot stat DB pack {}: {e}", path.display()))
    })?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(whmm_core::js::node_mtime_ms)
        .ok_or_else(|| {
            CommandError::internal(format!(
                "Cannot read DB pack modification time: {}",
                path.display()
            ))
        })?;
    Ok((metadata.len() as f64, mtime))
}

fn parse_live_table_name(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(LIVE_DB_ROOT)?;
    let separator = rest.find('\\')?;
    (separator > 0 && separator + 1 < rest.len()).then_some(&rest[..separator])
}

fn build_default_versions(
    path: &str,
    game: PackGame,
    schema: &ViewSchema,
) -> Result<Json, CommandError> {
    let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| CommandError::internal(format!("Cannot read vanilla DB pack {path}: {e}")))?;
    let mut order: Vec<usize> = (0..reader.index().entries.len()).collect();
    order.sort_by(|&a, &b| {
        whmm_core::js::cmp_utf16(
            &reader.index().entries[a].name,
            &reader.index().entries[b].name,
        )
    });
    let mut table_versions = JsonObject::new();
    for index in order {
        let entry = &reader.index().entries[index];
        let Some(table_name) = parse_live_table_name(&entry.name) else {
            continue;
        };
        // A table without a schema is deliberately zero; do not touch its potentially large payload.
        let version = if schema.tables.contains_key(table_name) {
            reader
                .read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
                .ok()
                .and_then(|bytes| read_preamble(&bytes).ok())
                .and_then(|preamble| preamble.version)
                .unwrap_or(0)
        } else {
            0
        };
        table_versions.insert(table_name, Json::from(version as f64));
    }
    Ok(Json::Obj(table_versions))
}

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn cache_path(user_data: &str) -> PathBuf {
    Path::new(user_data).join(DEFAULT_VERSIONS_FILE)
}

fn load_store(path: &Path) -> Json {
    std::fs::read(path)
        .ok()
        .and_then(|compressed| whmm_core::zstd_codec::decompress(&compressed).ok())
        .and_then(|json| serde_json::from_slice::<Json>(&json).ok())
        .filter(|value| value.as_obj().is_some())
        .unwrap_or_else(|| Json::Obj(JsonObject::new()))
}

fn save_store(path: &Path, store: &Json) -> Result<(), CommandError> {
    let json = store.to_json_string();
    let compressed =
        whmm_core::zstd_codec::compress(json.as_bytes(), 1).map_err(CommandError::internal)?;
    whmm_core::fs_safe::write_file_safely(path, &compressed).map_err(|e| {
        CommandError::internal(format!(
            "Cannot publish default versions cache {}: {e}",
            path.display()
        ))
    })
}

/// Read or rebuild the zstd cache of vanilla DB preamble versions for one game.
#[specta::specta]
pub async fn default_table_versions(
    ctx: CommandContext,
    args: DefaultTableVersionsArgs,
) -> Result<Option<DefaultTableVersionsResult>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || default_table_versions_inner(args))
        .await?
}

pub(crate) fn default_table_versions_inner(
    args: DefaultTableVersionsArgs,
) -> Result<Option<DefaultTableVersionsResult>, CommandError> {
    let Some(pack_path) = args.db_pack_path else {
        return Ok(None);
    };
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unsupported game {}", args.game)))?;
    let store_path = cache_path(&args.user_data_path);
    let lock = STORE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| CommandError::internal("Default versions cache lock poisoned"))?;
    let Ok((size, mtime)) = db_pack_stamp(Path::new(&pack_path)) else {
        return Ok(None);
    };
    let mut store = load_store(&store_path);
    if let Some(record) = store
        .as_obj()
        .and_then(|store| store.get(&args.game))
        .and_then(|game| game_from_cache(game, size, mtime))
    {
        return Ok(Some(record));
    }
    let schema = crate::packs::view_schema(&args.schema_path)?;
    let versions = build_default_versions(&pack_path, game, &schema)?;
    let record = DefaultTableVersionsResult {
        versions: versions.clone(),
        db_pack_size: size,
        db_pack_mtime_ms: mtime,
    };
    if db_pack_stamp(Path::new(&pack_path)).ok() != Some((size, mtime)) {
        return Ok(Some(record));
    }
    let mut entry = JsonObject::new();
    entry.insert("dbPackSize", Json::from(size));
    entry.insert("dbPackMtimeMs", Json::from(mtime));
    entry.insert("tableNameToVersion", versions);
    store
        .as_obj_mut()
        .expect("cache store object")
        .insert(args.game, Json::Obj(entry));
    let save_result = store_path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .map_err(|e| CommandError::internal(format!("Cannot create cache directory: {e}")))
        .and_then(|()| save_store(&store_path, &store));
    if let Err(error) = save_result {
        log::warn!("{error}");
    }
    drop(lock);
    Ok(Some(record))
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TableSchemasArgs {
    pub game: String,
    pub schema_path: String,
    /// The game's vanilla DB pack: its tables' own versions are preferred; absent gives the newest.
    pub db_pack_path: Option<String>,
    pub user_data_path: String,
    pub tables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TableSchemasResult {
    /// Table to its chosen schema version, in the order of `tables` (tables the schema lacks are left out).
    #[specta(type = Unknown)]
    pub schemas: Json,
}

/// For each table the schema version the vanilla pack carries, else the newest (`versions[0]`): what the Buildings and
/// Ancillaries catalogs hand the renderer to write new rows with.
pub(crate) fn select_table_schemas(schema: &ViewSchema, defaults: Option<&Json>, tables: &[String]) -> Json {
    let mut selected = JsonObject::new();
    for table in tables {
        let Some(items) = schema.tables.get(table).filter(|items| !items.is_empty()) else {
            continue;
        };
        let versions: Vec<Json> = items
            .iter()
            .map(|version| serde_json::from_str::<Json>(&version.json()).unwrap_or(Json::Null))
            .collect();
        let default = defaults.and_then(|defaults| defaults.get(table));
        let chosen = versions.iter().find(|version| version.get("version") == default).unwrap_or(&versions[0]);
        selected.insert(table.clone(), chosen.clone());
    }
    Json::Obj(selected)
}

/// The schema version each of `tables` is written with (no other table's versions are built).
#[specta::specta]
pub async fn table_schemas(ctx: CommandContext, args: TableSchemasArgs) -> Result<TableSchemasResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let schema = crate::packs::view_schema(&args.schema_path)?;
            let defaults = default_table_versions_inner(DefaultTableVersionsArgs {
                game: args.game,
                db_pack_path: args.db_pack_path,
                schema_path: args.schema_path,
                user_data_path: args.user_data_path,
            })?;
            let defaults = defaults.map(|record| record.versions);
            Ok(TableSchemasResult { schemas: select_table_schemas(&schema, defaults.as_ref(), &args.tables) })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![schema_db_versions, default_table_versions, table_schemas]
}

#[cfg(test)]
mod tests {
    use super::*;
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("whmm-s9-2-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn db_payload(version: Option<i32>) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Some(version) = version {
            bytes.extend_from_slice(&[0xfc, 0xfd, 0xfe, 0xff]);
            bytes.extend_from_slice(&version.to_le_bytes());
        }
        bytes.push(0); // table flag
        bytes.extend_from_slice(&0i32.to_le_bytes()); // row count
        bytes
    }

    #[test]
    fn live_paths_require_exact_db_root_and_nonempty_segments() {
        assert_eq!(
            parse_live_table_name("db\\foo_tables\\data__"),
            Some("foo_tables")
        );
        assert_eq!(
            parse_live_table_name("db\\foo_tables\\nested\\x"),
            Some("foo_tables")
        );
        assert_eq!(
            parse_live_table_name("unusedtables\\foo_tables\\data__"),
            None
        );
        assert_eq!(parse_live_table_name("db\\foo_tables"), None);
        assert_eq!(parse_live_table_name("db\\\\data__"), None);
    }

    #[test]
    fn existing_cache_record_keeps_ts_field_names_and_values() {
        let cache: Json = serde_json::from_str(
            r#"{"wh3":{"dbPackSize":17,"dbPackMtimeMs":123.5,"tableNameToVersion":{"a":4}}}"#,
        )
        .unwrap();
        let result =
            game_from_cache(cache.as_obj().unwrap().get("wh3").unwrap(), 17.0, 123.5).unwrap();
        assert_eq!(result.versions, serde_json::from_str(r#"{"a":4}"#).unwrap());
        assert!(
            game_from_cache(cache.as_obj().unwrap().get("wh3").unwrap(), 18.0, 123.5).is_none()
        );
    }

    #[test]
    fn default_versions_match_ts_synthetic_pack_rules() {
        let dir = temp_dir("headers");
        let schema_bytes = br#"{"definitions":{"versioned_tables":[{"version":0,"fields":[]}],"unversioned_tables":[{"version":0,"fields":[]}],"repeated_tables":[{"version":0,"fields":[]}]}}"#;
        let schema = ViewSchema::from_json(schema_bytes).unwrap();
        let pack = dir.join("db.pack");
        let entries = vec![
            PackWriteEntry::buffer("db\\versioned_tables\\data__", db_payload(Some(4)), false),
            PackWriteEntry::buffer("db\\unversioned_tables\\data__", db_payload(None), false),
            PackWriteEntry::buffer(
                "db\\header_only_tables\\data__",
                db_payload(Some(12)),
                false,
            ),
            PackWriteEntry::buffer("db\\repeated_tables\\data__", db_payload(Some(1)), false),
            PackWriteEntry::buffer("db\\repeated_tables\\other", db_payload(Some(7)), false),
            PackWriteEntry::buffer("db\\broken", db_payload(Some(9)), false),
            PackWriteEntry::buffer(
                "unusedtables\\ignored_tables\\data__",
                db_payload(Some(6)),
                false,
            ),
        ];
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0xff, 0xff, 0xff, 0x7f],
            dependencies: vec![],
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        write_raw_pack(pack.to_str().unwrap(), &entries, &metadata).unwrap();
        let actual =
            build_default_versions(pack.to_str().unwrap(), PackGame::Wh3, &schema).unwrap();
        let expected = serde_json::from_str::<Json>(r#"{"header_only_tables":0,"repeated_tables":7,"unversioned_tables":0,"versioned_tables":4}"#).unwrap();
        assert_eq!(actual, expected);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn flow_schema_materialization_matches_ts_schema_defaults_and_reference_fixtures() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../");
        let dir = temp_dir("flow-materialization");
        let data = dir.join("data");
        let user_data = dir.join("userData");
        std::fs::create_dir_all(&data).unwrap();
        let pack_path = data.join("db.pack");
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0xff, 0xff, 0xff, 0x7f],
            dependencies: vec![],
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        write_raw_pack(
            pack_path.to_str().unwrap(),
            &[PackWriteEntry::buffer(
                "db\\main_units_tables\\data__",
                db_payload(Some(2)),
                false,
            )],
            &metadata,
        )
        .unwrap();
        let schema_path = root.join("schema/schema_wh3.json.zst");
        let data_path = data.to_string_lossy();
        let user_data_path = user_data.to_string_lossy();
        let materialized = prepare_flow_schema_data(
            "wh3",
            Some(schema_path.to_str().unwrap()),
            &data_path,
            Some(&user_data_path),
            true,
            true,
            false,
        )
        .unwrap();

        let renderer: Json = serde_json::from_slice(
            &std::fs::read(root.join("test/fixtures/cacheParity/schema/renderer/golden.json"))
                .unwrap(),
        )
        .unwrap();
        let version_hash = renderer
            .get("wh3")
            .unwrap()
            .get("versionMap")
            .unwrap()
            .get("sha256")
            .unwrap()
            .as_str()
            .unwrap();
        assert_eq!(
            whmm_native_patches::hashing::sha256_hex(
                materialized.schemas.to_json_string().as_bytes()
            ),
            version_hash
        );
        assert_eq!(
            materialized.default_table_versions,
            serde_json::from_str::<Json>(r#"{"main_units_tables":2}"#).unwrap()
        );

        let deep_clone: Json = serde_json::from_slice(
            &std::fs::read(root.join("test/fixtures/cacheParity/schema/deep-clone/golden.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            materialized.deep_clone_references,
            *deep_clone.get("request").unwrap(),
            "flow materialization must preserve the complete Deep Clone request"
        );
        let lazy = prepare_flow_schema_data(
            "wh3",
            Some(schema_path.to_str().unwrap()),
            &data_path,
            Some(&user_data_path),
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(lazy.default_table_versions, Json::Null);
        assert_eq!(lazy.deep_clone_references, Json::Null);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bundled_schema_renderer_and_deep_clone_maps_match_ts_goldens() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../");
        let renderer: Json = serde_json::from_slice(
            &std::fs::read(root.join("test/fixtures/cacheParity/schema/renderer/golden.json"))
                .unwrap(),
        )
        .unwrap();
        let deep_clone: Json = serde_json::from_slice(
            &std::fs::read(root.join("test/fixtures/cacheParity/schema/deep-clone/golden.json"))
                .unwrap(),
        )
        .unwrap();
        for game in ["wh3", "wh2"] {
            let compressed =
                std::fs::read(root.join(format!("schema/schema_{game}.json.zst"))).unwrap();
            let schema_json = whmm_core::zstd_codec::decompress(&compressed).unwrap();
            let schema = ViewSchema::from_json(&schema_json).unwrap();
            let actual = schema_payload(&schema, game);
            let expected = renderer.get(game).unwrap();
            let version_json = actual.versions.to_json_string();
            let expected_version = expected.get("versionMap").unwrap();
            assert_eq!(
                whmm_native_patches::hashing::sha256_hex(version_json.as_bytes()),
                expected_version.get("sha256").unwrap().as_str().unwrap(),
                "{game} full renderer schema map"
            );
            let expected_count = match expected_version.get("tableCount").unwrap() {
                Json::Num(n) => *n as usize,
                _ => panic!("golden tableCount must be numeric"),
            };
            assert_eq!(
                actual.versions.as_obj().unwrap().len(),
                expected_count,
                "{game} table count"
            );
            let push = expected.get("push").unwrap();
            for (key, actual_json) in [
                ("versions", &actual.versions),
                ("thatReference", &actual.that_reference),
                ("references", &actual.references),
            ] {
                let expected_entry = push.get(key).unwrap();
                assert_eq!(
                    whmm_native_patches::hashing::sha256_hex(
                        actual_json.to_json_string().as_bytes()
                    ),
                    expected_entry.get("sha256").unwrap().as_str().unwrap(),
                    "{game} {key}"
                );
            }
            if game == "wh3" {
                let expected_request = deep_clone.get("request").unwrap();
                let request = Json::Obj(
                    [
                        (
                            "referencedColumnsByTable".to_string(),
                            actual
                                .deep_clone_references
                                .referenced_columns_by_table
                                .clone(),
                        ),
                        (
                            "reverseReferencesByTable".to_string(),
                            actual
                                .deep_clone_references
                                .reverse_references_by_table
                                .clone(),
                        ),
                        (
                            "numericIdFieldByTable".to_string(),
                            actual
                                .deep_clone_references
                                .numeric_id_field_by_table
                                .clone(),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                );
                assert_eq!(request, *expected_request, "exact Deep Clone request data");
                let expected_hashes = deep_clone.get("hashes").unwrap();
                for (field, value) in [
                    (
                        "referencedColumnsByTable",
                        &actual.deep_clone_references.referenced_columns_by_table,
                    ),
                    (
                        "reverseReferencesByTable",
                        &actual.deep_clone_references.reverse_references_by_table,
                    ),
                    (
                        "numericIdFieldByTable",
                        &actual.deep_clone_references.numeric_id_field_by_table,
                    ),
                ] {
                    assert_eq!(
                        whmm_native_patches::hashing::sha256_hex(value.to_json_string().as_bytes()),
                        expected_hashes
                            .get(field)
                            .unwrap()
                            .get("sha256")
                            .unwrap()
                            .as_str()
                            .unwrap(),
                        "Deep Clone {field}"
                    );
                }
            } else {
                assert!(actual
                    .deep_clone_references
                    .numeric_id_field_by_table
                    .as_obj()
                    .unwrap()
                    .is_empty());
            }
        }
    }

    #[test]
    fn installed_wh3_default_versions_match_read_only_corpus_fixture() {
        if std::env::var("WHMM_CACHE_PARITY_REAL").as_deref() != Ok("1") {
            return;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../");
        let fixture: Json = serde_json::from_slice(
            &std::fs::read(
                root.join("test/fixtures/cacheParity/default-versions/real-wh3/input.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let pack_path = fixture.get("path").unwrap().as_str().unwrap();
        let metadata =
            std::fs::metadata(pack_path).expect("installed WH3 db.pack fixture must be available");
        let size = metadata.len() as f64;
        let mtime = metadata
            .modified()
            .ok()
            .and_then(whmm_core::js::node_mtime_ms)
            .unwrap();
        assert_eq!(
            size,
            match fixture.get("size").unwrap() {
                Json::Num(n) => *n,
                _ => 0.0,
            }
        );
        assert_eq!(
            mtime,
            match fixture.get("mtimeMs").unwrap() {
                Json::Num(n) => *n,
                _ => 0.0,
            }
        );
        let bytes = std::fs::read(pack_path).unwrap();
        assert_eq!(
            whmm_native_patches::hashing::sha256_hex(&bytes),
            fixture.get("sha256").unwrap().as_str().unwrap(),
            "read-only input pack changed; refresh the approved fixture before interpreting parity"
        );
        let compressed = std::fs::read(root.join("schema/schema_wh3.json.zst")).unwrap();
        let schema =
            ViewSchema::from_json(&whmm_core::zstd_codec::decompress(&compressed).unwrap())
                .unwrap();
        let versions = build_default_versions(pack_path, PackGame::Wh3, &schema).unwrap();
        let map = versions.as_obj().unwrap();
        assert_eq!(map.len(), 1604);
        let nonzero = map
            .iter()
            .filter(|(_, value)| matches!(value, Json::Num(n) if *n != 0.0))
            .count();
        assert_eq!(nonzero, 568);
        let golden: Json = serde_json::from_slice(
            &std::fs::read(
                root.join("test/fixtures/cacheParity/default-versions/real-wh3/golden.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            whmm_native_patches::hashing::sha256_hex(versions.to_json_string().as_bytes()),
            golden
                .get("map")
                .unwrap()
                .get("sha256")
                .unwrap()
                .as_str()
                .unwrap()
        );
    }

    #[test]
    fn default_versions_opt_in_benchmark_sample() {
        if std::env::var("WHMM_S9_2_BENCH").as_deref() != Ok("1") {
            return;
        }
        let args = DefaultTableVersionsArgs {
            game: "wh3".into(),
            db_pack_path: Some(std::env::var("WHMM_S9_2_DB_PACK").expect("WHMM_S9_2_DB_PACK")),
            schema_path: std::env::var("WHMM_S9_2_SCHEMA").expect("WHMM_S9_2_SCHEMA"),
            user_data_path: std::env::var("WHMM_S9_2_USER_DATA").expect("WHMM_S9_2_USER_DATA"),
        };
        let cached = args
            .db_pack_path
            .as_deref()
            .and_then(|path| db_pack_stamp(Path::new(path)).ok())
            .and_then(|(size, mtime)| {
                load_store(&cache_path(&args.user_data_path))
                    .as_obj()
                    .and_then(|store| store.get("wh3"))
                    .and_then(|entry| game_from_cache(entry, size, mtime))
            });
        let started = std::time::Instant::now();
        let result = default_table_versions_inner(args).unwrap().unwrap();
        eprintln!(
            "S9-2 default table versions sample: elapsedMs={} tableCount={} cacheMode={}",
            started.elapsed().as_secs_f64() * 1000.0,
            result
                .versions
                .as_obj()
                .map(JsonObject::len)
                .unwrap_or_default(),
            if cached.is_some() {
                "disk-hit"
            } else {
                "cold-build"
            },
        );
    }

    #[test]
    fn the_table_schemas_of_the_buildings_and_ancillaries_lists_equal_the_electron_golden_text() {
        let golden = Json::parse(include_str!("../../../../test/fixtures/buildingsAncillariesTableSchemasGolden.json")).unwrap();
        let schema = crate::packs::view_schema(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schema/schema_wh3.json.zst").to_str().unwrap(),
        )
        .unwrap();
        for (section, tables) in [
            ("buildings", crate::app::feature::tables::BUILDINGS_TABLES),
            ("ancillaries", crate::app::feature::tables::ANCILLARIES_TABLE_NAMES),
        ] {
            let expected = golden.get(section).unwrap();
            // The vanilla pack's own versions are the golden's versions.
            let mut defaults = JsonObject::new();
            for (table, schema) in expected.as_obj().unwrap().iter() {
                defaults.insert(table.clone(), schema.get("version").unwrap().clone());
            }
            let tables: Vec<String> = tables.iter().map(|table| (*table).to_owned()).collect();
            let chosen = select_table_schemas(&schema, Some(&Json::Obj(defaults)), &tables);
            assert_eq!(chosen.to_json_string(), expected.to_json_string(), "{section}");
        }
    }
}
