//! Staged edits of a pack: the stage, staging, staged view and discard commands.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use whmm_core::db::{parse_db_table_gui_partial, parse_loc_table_gui_partial, read_preamble, CellValue, FieldType};
use whmm_core::pack_write::normalize_pack_file_path_key;
use whmm_features::input::cell_text;

use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::pack_view::{
    parse_version_index, view_version_index, CellsView, JsTextOwned, PackViewData, PackViewJson, PackedFileEntry,
    PackedFileView, PackedFilesMap, RawText, Rows, ViewSchema, LOC_VERSION_JSON,
};
use super::registry::{NEXT_REVISION, OpenPack, StagedFile, Staging, stamp_of, view_schema};
use super::{PackPathArgs, base_name, game_of, is_loc_name, parse_db_table_path};
use super::tables::{db_columns, loc_columns, read_db_table_bytes, read_loc_table_bytes};
use super::files::decode_packed_text;
use super::save::writer_error;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PackStageOperation {
    UpsertBytes {
        name: String,
        bytes_base64: String,
    },
    UpsertText {
        name: String,
        text: String,
    },
    UpsertDb {
        name: String,
        #[specta(type = Vec<crate::pack_view::AmendedSchemaField>)]
        schema_fields: Box<RawValue>,
        #[specta(type = crate::pack_view::DbVersionView)]
        table_schema: serde_json::Value,
        #[specta(optional)]
        version: Option<i32>,
        #[specta(optional)]
        db_preamble: Option<Vec<u8>>,
    },
    UpsertLoc {
        name: String,
        #[specta(type = Vec<crate::pack_view::AmendedSchemaField>)]
        schema_fields: Box<RawValue>,
        #[specta(type = Option<crate::pack_view::DbVersionView>, optional)]
        table_schema: Option<serde_json::Value>,
    },
    Delete {
        name: String,
    },
}

impl<'de> Deserialize<'de> for PackStageOperation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        struct Kind {
            kind: String,
        }
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let kind: Kind = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
        // Parse variants from the original JSON slice. This keeps nested JS strings with lone UTF-16
        // surrogates opaque until their string fields are decoded individually.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Bytes {
            name: String,
            bytes_base64: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Text {
            name: String,
            text: JsTextOwned,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Db {
            name: String,
            schema_fields: Box<RawValue>,
            table_schema: serde_json::Value,
            version: Option<i32>,
            db_preamble: Option<Vec<u8>>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Loc {
            name: String,
            schema_fields: Box<RawValue>,
            table_schema: Option<serde_json::Value>,
        }
        #[derive(Deserialize)]
        struct Delete {
            name: String,
        }
        fn parse<T: for<'a> Deserialize<'a>, E: Error>(raw: &RawValue) -> Result<T, E> {
            serde_json::from_str(raw.get()).map_err(E::custom)
        }
        Ok(match kind.kind.as_str() {
            "upsertBytes" => {
                let v: Bytes = parse(raw.as_ref())?;
                Self::UpsertBytes {
                    name: v.name,
                    bytes_base64: v.bytes_base64,
                }
            }
            "upsertText" => {
                let v: Text = parse(raw.as_ref())?;
                Self::UpsertText {
                    name: v.name,
                    text: String::from_utf16_lossy(&v.text.0),
                }
            }
            "upsertDb" => {
                let v: Db = parse(raw.as_ref())?;
                Self::UpsertDb {
                    name: v.name,
                    schema_fields: v.schema_fields,
                    table_schema: v.table_schema,
                    version: v.version,
                    db_preamble: v.db_preamble,
                }
            }
            "upsertLoc" => {
                let v: Loc = parse(raw.as_ref())?;
                Self::UpsertLoc {
                    name: v.name,
                    schema_fields: v.schema_fields,
                    table_schema: v.table_schema,
                }
            }
            "delete" => {
                let v: Delete = parse(raw.as_ref())?;
                Self::Delete { name: v.name }
            }
            _ => {
                return Err(D::Error::custom(format!(
                    "Unknown pack stage operation kind {}",
                    kind.kind
                )))
            }
        })
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackStageArgs {
    pub path: String,
    pub game: String,
    #[specta(optional)]
    pub schema_path: Option<String>,
    /// The caller just completed a known external write and wants the existing overlay rebased to its new stamp.
    #[serde(default)]
    pub rebase_source: bool,
    #[serde(default)]
    pub operations: Vec<PackStageOperation>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagedPackState {
    pub upserts: Vec<StagedPackFile>,
    pub deleted: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagedPackFile {
    pub name: String,
    pub size: u32,
    pub revision: u32,
}

/// What every page is told when a pack's staged edits change: names and sizes, never file contents.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackStagingReport {
    pub path: String,
    pub files: Vec<StagedPackFile>,
    pub deleted: Vec<String>,
    /// Set when the edits left the staging because they were written to a pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedStaging>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedStaging {
    pub files: Vec<StagedPackFile>,
    pub deleted: Vec<String>,
    pub replaced_original: bool,
}

/// The one place that reports a staging change. Call it while the pack's operation lock is held, so reports
/// arrive in the order of the changes.
pub(super) fn report_staging(backend: &crate::Backend, path: &str, staging: &Staging, saved: Option<SavedStaging>) {
    let state = staged_state(staging);
    let report = PackStagingReport {
        path: path.to_owned(),
        files: state.upserts,
        deleted: state.deleted,
        saved,
    };
    match serde_json::to_string(&report) {
        Ok(json) => backend.shared.sink.pack_staging_changed(json),
        Err(error) => log::error!("staging report failed to serialise: {error}"),
    }
}

pub(super) fn staged_state(staging: &Staging) -> StagedPackState {
    StagedPackState {
        upserts: staging
            .upserts
            .iter()
            .map(|f| StagedPackFile {
                name: f.name.clone(),
                size: f.bytes.len() as u32,
                revision: f.revision,
            })
            .collect(),
        deleted: staging.deleted.clone(),
    }
}

fn stage_upsert(staging: &mut Staging, name: String, bytes: Vec<u8>) {
    let key = normalize_pack_file_path_key(&name);
    let bytes: Arc<[u8]> = bytes.into();
    let revision = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
    if let Some(index) = staging
        .upserts
        .iter()
        .position(|f| normalize_pack_file_path_key(&f.name) == key)
    {
        staging.upserts[index] = StagedFile { name, bytes, revision };
    } else {
        staging.upserts.push(StagedFile {
            name: name.clone(),
            bytes,
            revision,
        });
    }
    staging
        .deleted
        .retain(|n| normalize_pack_file_path_key(n) != key);
}

fn stage_delete(staging: &mut Staging, name: String) {
    let key = normalize_pack_file_path_key(&name);
    staging
        .upserts
        .retain(|f| normalize_pack_file_path_key(&f.name) != key);
    if !staging
        .deleted
        .iter()
        .any(|n| normalize_pack_file_path_key(n) == key)
    {
        staging.deleted.push(name);
    }
}

#[derive(Deserialize)]
struct IncomingSchemaField {
    fields: Vec<IncomingFieldValue>,
}

#[derive(Deserialize)]
pub(super) struct IncomingFieldValue {
    val: Box<RawValue>,
}

pub(super) fn view_field_value(
    fields: &[IncomingFieldValue],
    ty: &FieldType,
) -> Result<CellValue, CommandError> {
    let value = |i: usize| fields.get(i).map(|f| f.val.as_ref());
    let last = || {
        value(fields.len().saturating_sub(1))
            .ok_or_else(|| CommandError::invalid_args("Invalid schemaFields cell value"))
    };
    let parse_i = |v: &RawValue| {
        serde_json::from_str::<i64>(v.get())
            .map_err(|_| CommandError::invalid_args("Invalid schemaFields integer"))
    };
    let parse_f = |v: &RawValue| {
        serde_json::from_str::<f64>(v.get())
            .map_err(|_| CommandError::invalid_args("Invalid schemaFields number"))
    };
    let parse_text = |v: &RawValue| {
        serde_json::from_str::<JsTextOwned>(v.get())
            .map(|s| String::from_utf16_lossy(&s.0))
            .map_err(|e| CommandError::invalid_args(format!("Invalid schemaFields string: {e}")))
    };
    Ok(match ty {
        FieldType::Boolean => {
            CellValue::Boolean(u8::try_from(parse_i(last()?)?).map_err(|_| {
                CommandError::invalid_args("Boolean schemaFields value is out of range")
            })?)
        }
        FieldType::I16 => {
            CellValue::I16(i16::try_from(parse_i(last()?)?).map_err(|_| {
                CommandError::invalid_args("I16 schemaFields value is out of range")
            })?)
        }
        FieldType::I32 | FieldType::ColourRGB => {
            CellValue::I32(i32::try_from(parse_i(last()?)?).map_err(|_| {
                CommandError::invalid_args("I32 schemaFields value is out of range")
            })?)
        }
        FieldType::I64 => {
            let v = last()?;
            let n = serde_json::from_str::<String>(v.get())
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| parse_i(v).ok())
                .ok_or_else(|| CommandError::invalid_args("Invalid I64 schemaFields value"))?;
            CellValue::I64(n)
        }
        FieldType::F32 => CellValue::F32(parse_f(last()?)? as f32),
        FieldType::F64 => CellValue::F64(parse_f(last()?)?),
        FieldType::StringU8 => CellValue::StringU8(parse_text(last()?)?),
        FieldType::OptionalStringU8 => match value(0).map(parse_i).transpose()?.unwrap_or(0) {
            0 => CellValue::OptionalStringU8(None),
            1 => CellValue::OptionalStringU8(Some(parse_text(last()?)?)),
            _ => return Err(CommandError::invalid_args("Invalid OptionalStringU8 flag")),
        },
        FieldType::StringU16 => {
            let v = last()?;
            let units = if v.get().starts_with('"') {
                serde_json::from_str::<JsTextOwned>(v.get())
                    .map_err(|e| {
                        CommandError::invalid_args(format!(
                            "Invalid StringU16 schemaFields value: {e}"
                        ))
                    })?
                    .0
            } else {
                #[derive(Deserialize)]
                struct Units {
                    u16: Vec<u16>,
                }
                serde_json::from_str::<Units>(v.get())
                    .map_err(|_| {
                        CommandError::invalid_args("Invalid StringU16 schemaFields value")
                    })?
                    .u16
            };
            CellValue::StringU16(units)
        }
        FieldType::Unknown(name) => {
            return Err(CommandError::invalid_args(format!(
                "Unsupported DB field type {name}"
            )))
        }
    })
}

fn incoming_fields(
    fields: &RawValue,
    width: usize,
) -> Result<Vec<IncomingSchemaField>, CommandError> {
    let fields: Vec<IncomingSchemaField> = serde_json::from_str(fields.get())
        .map_err(|e| CommandError::invalid_args(format!("Invalid schemaFields: {e}")))?;
    if (!fields.is_empty() && width == 0) || fields.len() % width.max(1) != 0 {
        return Err(CommandError::invalid_args(format!(
            "schemaFields has {} fields for a {width}-column table",
            fields.len()
        )));
    }
    Ok(fields)
}

fn edit_cell(
    field: &IncomingSchemaField,
    kind: &FieldType,
    original: Option<&whmm_core::db::Cell>,
    payload: &[u8],
) -> Result<whmm_core::db::RowCell, CommandError> {
    use whmm_core::db::RowCell;

    let raw = field
        .fields
        .last()
        .map(|value| value.val.get())
        .unwrap_or_default();
    if let Some(old) = original {
        let original_bytes = || RowCell::Original(old.range.clone());
        match &old.value {
            // JavaScript receives I64 as a Number. A decimal-string edit, in contrast, carries its exact value.
            CellValue::I64(n)
                if !raw.starts_with('"')
                    && serde_json::from_str::<f64>(raw).ok() == Some(*n as f64) =>
            {
                return Ok(original_bytes());
            }
            CellValue::F32(n) if !n.is_finite() && raw == "null" => return Ok(original_bytes()),
            CellValue::F64(n) if !n.is_finite() && raw == "null" => return Ok(original_bytes()),
            CellValue::OptionalStringU8(None) if payload[old.range.start] > 1 => {
                if field.fields.len() == 1
                    && serde_json::from_str::<u8>(raw).ok() == Some(payload[old.range.start])
                {
                    return Ok(original_bytes());
                }
                return Ok(RowCell::Value(view_field_value(&field.fields, kind)?));
            }
            _ => {}
        }
        let value = view_field_value(&field.fields, kind)?;
        return Ok(if old.value == value {
            original_bytes()
        } else {
            RowCell::Value(value)
        });
    }
    view_field_value(&field.fields, kind).map(RowCell::Value)
}

fn original_row_indices(
    incoming: &[IncomingSchemaField],
    schema: &whmm_core::db::DbVersion,
    originals: &[Vec<whmm_core::db::Cell>],
) -> Vec<Option<usize>> {
    let width = schema.fields.len().max(1);
    let mut key_columns: Vec<_> = schema
        .fields
        .iter()
        .enumerate()
        .filter_map(|(column, field)| field.is_key.then_some(column))
        .collect();
    if key_columns.is_empty() {
        key_columns.extend(0..schema.fields.len());
    }
    let mut by_key = HashMap::new();
    for (index, row) in originals.iter().enumerate() {
        let key: Vec<_> = key_columns
            .iter()
            .map(|&column| cell_text(&row[column].value))
            .collect();
        by_key
            .entry(key)
            .and_modify(|index| *index = None)
            .or_insert(Some(index));
    }
    let mut used = std::collections::HashSet::new();
    let mut origins: Vec<_> = incoming
        .chunks(width)
        .map(|row| {
            let key: Vec<_> = key_columns
                .iter()
                .map(|&column| {
                    view_field_value(&row[column].fields, &schema.fields[column].field_type)
                        .ok()
                        .map(|value| cell_text(&value))
                })
                .collect::<Option<_>>()?;
            by_key
                .get(&key)
                .copied()
                .flatten()
                .filter(|index| used.insert(*index))
        })
        .collect();
    // A key can itself be edited. For same-length updates, use a still-unmatched row in place.
    if origins.len() == originals.len() {
        for (index, origin) in origins.iter_mut().enumerate() {
            if origin.is_none() && used.insert(index) {
                *origin = Some(index);
            }
        }
    }
    origins
}

fn pack_file_index(pack: &OpenPack, name: &str) -> Option<usize> {
    let key = normalize_pack_file_path_key(name);
    pack.sorted()
        .find(|(_, entry)| entry.name == name)
        .or_else(|| {
            pack.sorted()
                .find(|(_, entry)| normalize_pack_file_path_key(&entry.name) == key)
        })
        .map(|(index, _)| index)
}

fn encode_view_table(
    pack: Option<&OpenPack>,
    schema_path: Option<&str>,
    op: PackStageOperation,
) -> Result<(String, Vec<u8>), CommandError> {
    let (name, fields, db) = match op {
        PackStageOperation::UpsertDb {
            name,
            schema_fields,
            table_schema,
            version,
            db_preamble,
        } => (
            name,
            schema_fields,
            Some((table_schema, version, db_preamble)),
        ),
        PackStageOperation::UpsertLoc {
            name,
            schema_fields,
            ..
        } => (name, schema_fields, None),
        _ => return Err(CommandError::invalid_args("Expected a DB or LOC table")),
    };
    let invalid = |error: whmm_core::db::DbError| CommandError::invalid_args(error.to_string());
    let payload = pack
        .and_then(|pack| {
            let index = pack_file_index(pack, &name)?;
            Some(pack.payload(index))
        })
        .transpose()
        .map_err(CommandError::internal)?;
    let (schema, original, header) = if let Some((provided, version, preamble)) = db {
        let (_, db_name, _) = parse_db_table_path(&name)
            .ok_or_else(|| CommandError::invalid_args("Expected a DB table path"))?;
        let schema = whmm_core::db::DbVersion::from_json(&provided.to_string()).map_err(invalid)?;
        let original = if let Some(payload) = &payload {
            let schema_path = schema_path.ok_or_else(|| {
                CommandError::invalid_args("schemaPath is required to edit a DB table on disk")
            })?;
            let trusted = view_schema(schema_path)?;
            let versions = trusted
                .tables
                .get(db_name)
                .ok_or_else(|| CommandError::invalid_args(format!("No schema for {db_name}")))?;
            let parsed_version = read_preamble(payload).map_err(invalid)?.version;
            let trusted = parse_version_index(versions, parsed_version)
                .map(|index| &versions[index].db)
                .ok_or_else(|| {
                    CommandError::invalid_args(format!(
                        "Cannot edit {name} with an unsupported table version"
                    ))
                })?;
            if schema.version != trusted.version
                || schema.fields.len() != trusted.fields.len()
                || schema
                    .fields
                    .iter()
                    .zip(&trusted.fields)
                    .any(|(a, b)| a.name != b.name || a.field_type != b.field_type)
            {
                return Err(CommandError::invalid_args(format!(
                    "The edit schema for {name} does not match the original table"
                )));
            }
            Some(parse_db_table_gui_partial(payload, trusted).map_err(invalid)?)
        } else {
            None
        };
        (
            schema,
            original,
            Some(whmm_core::db::DbHeader {
                preamble,
                version,
                ..Default::default()
            }),
        )
    } else {
        if !is_loc_name(&name) {
            return Err(CommandError::invalid_args("Expected a LOC file path"));
        }
        let original = payload
            .as_deref()
            .map(parse_loc_table_gui_partial)
            .transpose()
            .map_err(invalid)?;
        (whmm_core::db::loc_version(), original, None)
    };
    let incoming = incoming_fields(&fields, schema.fields.len())?;
    let width = schema.fields.len().max(1);
    let bytes = if let (Some(original), Some(payload)) = (original, payload) {
        if let Some(error) = original.error {
            return Err(CommandError::invalid_args(format!(
                "Cannot edit an incomplete table {name}: {error}"
            )));
        }
        let table = original.table;
        let origins = original_row_indices(&incoming, &schema, &table.rows);
        let rows: Vec<Vec<whmm_core::db::RowCell>> = incoming
            .chunks(width)
            .enumerate()
            .map(|(row_index, row)| {
                row.iter()
                    .zip(&schema.fields)
                    .enumerate()
                    .map(|(column, (field, definition))| {
                        let old =
                            origins[row_index].and_then(|index| table.rows[index].get(column));
                        edit_cell(field, &definition.field_type, old, &payload)
                    })
                    .collect::<Result<_, _>>()
            })
            .collect::<Result<_, _>>()?;
        whmm_core::db::rewrite_rows(&payload, &table, &schema, &rows).map_err(invalid)?
    } else {
        let rows: Vec<Vec<CellValue>> = incoming
            .chunks(width)
            .map(|row| {
                row.iter()
                    .zip(&schema.fields)
                    .map(|(field, definition)| {
                        view_field_value(&field.fields, &definition.field_type)
                    })
                    .collect::<Result<_, _>>()
            })
            .collect::<Result<_, _>>()?;
        match header {
            Some(header) => {
                whmm_core::db::encode_db_table(&header, &schema, &rows).map_err(invalid)?
            }
            None => whmm_core::db::encode_loc_table(&rows).map_err(invalid)?,
        }
    };
    Ok((name, bytes))
}

pub async fn pack_stage(
    ctx: CommandContext,
    args: PackStageArgs,
) -> Result<StagedPackState, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    let path = args.path;
    backend
        .clone()
        .spawn_cpu(move || {
            let slot = backend.shared.packs.slot(&path)?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let pack = (!path.starts_with("memory://"))
                .then(|| backend.shared.packs.open_slot(&path, game, &slot))
                .transpose()?;
            let initial_stamp = pack.as_ref().map(|pack| pack.stamp);
            if args.rebase_source
                && !matches!(
                    args.operations.as_slice(),
                    [PackStageOperation::UpsertText { .. }]
                )
            {
                return Err(CommandError::invalid_args(
                    "Source rebasing requires exactly one text upsert operation",
                ));
            }
            enum Prepared {
                Upsert(String, Vec<u8>),
                Text(String, String, Option<String>),
                Delete(String),
            }
            let mut prepared = Vec::with_capacity(args.operations.len());
            for op in args.operations {
                match op {
                    PackStageOperation::UpsertBytes { name, bytes_base64 } => {
                        let bytes = whmm_core::db::base64_decode(&bytes_base64)
                            .map_err(|e| CommandError::invalid_args(e.to_string()))?;
                        prepared.push(Prepared::Upsert(name, bytes));
                    }
                    PackStageOperation::UpsertText { name, text } => {
                        let original = pack.as_deref().and_then(|pack| original_text(pack, &name));
                        prepared.push(Prepared::Text(name, text, original));
                    }
                    op @ (PackStageOperation::UpsertDb { .. }
                    | PackStageOperation::UpsertLoc { .. }) => {
                        let (name, bytes) =
                            encode_view_table(pack.as_deref(), args.schema_path.as_deref(), op)?;
                        prepared.push(Prepared::Upsert(name, bytes));
                    }
                    PackStageOperation::Delete { name } => prepared.push(Prepared::Delete(name)),
                }
            }
            if initial_stamp.is_some_and(|stamp| stamp_of(&path).ok() != Some(stamp)) {
                return Err(writer_error(
                    whmm_core::pack_write::PackSaveError::SourceChanged,
                ));
            }
            let mut state = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?;
            let mut next = state.staging.clone();
            if args.rebase_source {
                next.source_stamp = initial_stamp;
            }
            for op in prepared {
                match op {
                    Prepared::Upsert(name, bytes) => stage_upsert(&mut next, name, bytes),
                    Prepared::Delete(name) => stage_delete(&mut next, name),
                    Prepared::Text(name, text, original) => {
                        if args.rebase_source
                            && !original.as_deref().is_some_and(|source| {
                                normalize_text(source) == normalize_text(&text)
                            })
                        {
                            return Err(CommandError::new(
                                "PACK_REBASE_MISMATCH",
                                "The rebased text does not match the newly written pack contents",
                            ));
                        }
                        let key = normalize_pack_file_path_key(&name);
                        if original
                            .is_some_and(|source| normalize_text(&source) == normalize_text(&text))
                        {
                            next.upserts
                                .retain(|f| normalize_pack_file_path_key(&f.name) != key);
                            next.deleted
                                .retain(|n| normalize_pack_file_path_key(n) != key);
                        } else {
                            let spelling = next
                                .upserts
                                .iter()
                                .find(|f| normalize_pack_file_path_key(&f.name) == key)
                                .map(|f| f.name.clone())
                                .unwrap_or(name);
                            stage_upsert(&mut next, spelling, text.into_bytes());
                        }
                    }
                }
            }
            if next.source_stamp.is_none() && (!next.upserts.is_empty() || !next.deleted.is_empty())
            {
                next.source_stamp = initial_stamp;
            }
            if next.upserts.is_empty() && next.deleted.is_empty() {
                next.source_stamp = None;
                next.source_replaced = false;
            }
            state.staging = next;
            let staging = state.staging.clone();
            drop(state);
            report_staging(&backend, &path, &staging, None);
            Ok(staged_state(&staging))
        })
        .await?
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn original_text(pack: &OpenPack, name: &str) -> Option<String> {
    let bytes = pack.payload(pack_file_index(pack, name)?).ok()?;
    Some(String::from_utf16_lossy(&decode_packed_text(&bytes).0))
}

pub async fn pack_staging(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<StagedPackState, CommandError> {
    Ok(staged_state(
        &ctx.backend().shared.packs.staging(&args.path)?,
    ))
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackStagedViewArgs {
    pub path: String,
    pub schema_path: String,
    pub names: Vec<String>,
}

/// The staged DB and LOC files among `names`, in the shape `pack_view` gives a file, for a page that did not stage
/// them itself. Other files are left out: their readers ask for the content with `pack_read_file`.
pub async fn pack_staged_view(
    ctx: CommandContext,
    args: PackStagedViewArgs,
) -> Result<PackViewJson, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let schema = view_schema(&args.schema_path)?;
            let staging = backend.shared.packs.staging(&args.path)?;
            let wanted: HashSet<_> = args
                .names
                .iter()
                .map(|name| normalize_pack_file_path_key(name))
                .collect();
            let packed = staging
                .upserts
                .iter()
                .filter(|file| wanted.contains(&normalize_pack_file_path_key(&file.name)))
                .filter_map(|file| {
                    staged_table_view(file, &schema)
                        .map(|view| (file.name.clone(), PackedFileEntry::Pack(view)))
                })
                .collect();
            let view = PackViewData {
                pack_name: base_name(&args.path),
                pack_path: args.path,
                tables: Vec::new(),
                packed_files: PackedFilesMap(packed),
            };
            let text = serde_json::to_string(&view).map_err(|e| {
                CommandError::internal(format!("staged view failed to serialise: {e}"))
            })?;
            let raw =
                RawValue::from_string(text).map_err(|e| CommandError::internal(e.to_string()))?;
            Ok(PackViewJson(raw))
        })
        .await?
}

/// One staged file of a DB table.
pub(crate) struct StagedTable {
    pub(crate) name: String,
    /// The table folder (`units_tables`).
    pub(crate) table: String,
    pub(crate) revision: u32,
    bytes: Arc<[u8]>,
}

impl StagedTable {
    pub(crate) fn read(&self, schema: &ViewSchema) -> crate::pack_view::TableData {
        read_db_table_bytes(self.bytes.to_vec(), &self.table, schema)
    }
}

/// One staged localisation file.
pub(crate) struct StagedLoc {
    pub(crate) name: String,
    bytes: Arc<[u8]>,
}

impl StagedLoc {
    pub(crate) fn read(&self) -> crate::pack_view::TableData {
        read_loc_table_bytes(self.bytes.to_vec())
    }
}

/// The staged edits of one pack as a reader of its `db` tables and loc files needs them.
pub(crate) struct StagedTables {
    pub(crate) upserts: Vec<StagedTable>,
    pub(crate) locs: Vec<StagedLoc>,
    /// Normalised names of every staged or deleted file.
    replaced: HashSet<String>,
}

impl StagedTables {
    /// Whether the file on disk is no longer the pack's content: it was edited or deleted.
    pub(crate) fn replaces(&self, name: &str) -> bool {
        !self.replaced.is_empty() && self.replaced.contains(&normalize_pack_file_path_key(name))
    }
}

impl super::registry::PackRegistry {
    pub(crate) fn staged_tables(&self, path: &str) -> StagedTables {
        let staging = self.staging(path).unwrap_or_default();
        let names = staging.upserts.iter().map(|file| &file.name).chain(&staging.deleted);
        StagedTables {
            replaced: names.map(|name| normalize_pack_file_path_key(name)).collect(),
            locs: staging
                .upserts
                .iter()
                .filter(|file| is_loc_name(&file.name))
                .map(|file| StagedLoc { name: file.name.clone(), bytes: file.bytes.clone() })
                .collect(),
            upserts: staging
                .upserts
                .iter()
                .filter_map(|file| {
                    let ("db", table, _) = parse_db_table_path(&file.name)? else { return None };
                    Some(StagedTable {
                        name: file.name.clone(),
                        table: table.to_owned(),
                        revision: file.revision,
                        bytes: file.bytes.clone(),
                    })
                })
                .collect(),
        }
    }
}

fn staged_table_view(file: &StagedFile, schema: &Arc<ViewSchema>) -> Option<PackedFileView> {
    let (data, columns, table_schema) = if is_loc_name(&file.name) {
        let data = read_loc_table_bytes(file.bytes.to_vec());
        (data, loc_columns(), RawText(Arc::from(LOC_VERSION_JSON)))
    } else {
        let (_, db_name, _) = parse_db_table_path(&file.name)?;
        let versions = schema.tables.get(db_name)?;
        let data = read_db_table_bytes(file.bytes.to_vec(), db_name, schema);
        let view_index = view_version_index(versions, data.version)?;
        let columns = db_columns(schema, db_name, view_index);
        (data, columns, RawText(versions[view_index].json()))
    };
    let is_loc = is_loc_name(&file.name);
    let data = Arc::new(data);
    let rows = match &data.table {
        Some(_) if is_loc => Rows::Parsed(data.clone()),
        Some(_) => {
            let (_, db_name, _) = parse_db_table_path(&file.name)?;
            let view_index = view_version_index(schema.tables.get(db_name)?, data.version);
            if data.parse_version == view_index {
                Rows::Parsed(data.clone())
            } else {
                Rows::Empty
            }
        }
        None => Rows::Empty,
    };
    Some(PackedFileView {
        name: file.name.clone(),
        file_size: file.bytes.len() as u32,
        start_pos: 0,
        is_compressed: false,
        file_name_hash: None,
        guid: (!is_loc).then(|| data.guid.clone()).flatten(),
        version: (!is_loc).then_some(data.version).flatten(),
        db_preamble: (!is_loc).then(|| data.preamble.clone()).flatten(),
        schema_fields: CellsView {
            cols: columns,
            rows,
            tsv_export: false,
        },
        table_schema,
        parse_error: data.error.clone(),
        read_only: data.error.is_some().then_some(true),
    })
}

pub async fn pack_discard(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<StagedPackState, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            if let Some(slot) = backend.shared.packs.find_slot(&args.path)? {
                let operation = slot
                    .lock()
                    .map_err(|_| CommandError::internal("pack slot poisoned"))?
                    .operation
                    .clone();
                let _operation = operation
                    .lock()
                    .map_err(|_| CommandError::internal("pack operation poisoned"))?;
                let previous = std::mem::take(
                    &mut slot
                        .lock()
                        .map_err(|_| CommandError::internal("pack slot poisoned"))?
                        .staging,
                );
                if !previous.upserts.is_empty() || !previous.deleted.is_empty() {
                    report_staging(&backend, &args.path, &Staging::default(), None);
                }
                backend.shared.packs.forget_empty_slot(&args.path, &slot);
            }
            Ok(staged_state(&Staging::default()))
        })
        .await?
}
