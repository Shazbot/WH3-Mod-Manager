//! RPFM TSV to packed DB/Loc table conversion (S24-1a): `getRpfmTsvMetadata` + `convertRpfmTsvToPackedFile` of
//! `src/utility/rpfmTsv.ts` and the `buildRowFromValues` cell building of `src/utility/dbRowCells.ts`, producing the
//! bytes `serializePackFileDataToBuffer` wrote for the converted table.
//!
//! Differences from the TypeScript (user decisions): a table named `constructor` or `__proto__` is just an unknown
//! table (D-TSV-PROTO); an integer cell outside the column's range is a conversion error naming the value, column and
//! file (D-TSV-INT-RANGE), where the TS converted it and the pack writer threw a Node `RangeError` later; the
//! metadata version must be decimal digits (D-TSV-VERSION), so `1e2`, `0x10`, `3.0` and an empty version, which
//! `Number()` accepted, are invalid metadata.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use whmm_core::db::{encode_db_table, encode_loc_table, CellValue, DbField, DbHeader, DbVersion, FieldType};
use whmm_flows::js_coerce::{js_trim, string_to_number};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpfmTsvMetadata {
    pub table_name: String,
    pub version: u64,
    pub packed_file_name: String,
}

/// The path stored in an RPFM metadata line is a packed-file path, not a disk path.
pub fn normalize_packed_file_name(file_name: &str) -> String {
    let slashed = file_name.replace('/', "\\");
    let without_dot = slashed.strip_prefix(".\\").unwrap_or(&slashed);
    match without_dot.len().checked_sub(4) {
        Some(at) if without_dot.is_char_boundary(at) && without_dot[at..].eq_ignore_ascii_case(".tsv") => {
            without_dot[..at].to_owned()
        }
        _ => without_dot.to_owned(),
    }
}

pub fn invalid_metadata(line: &str) -> String {
    format!("Invalid RPFM TSV metadata: {line}")
}

/// `Ok(None)` when the line is not RPFM metadata (no `#`, or fewer than three `;` parts); `Err` when it is but its
/// values are unusable.
pub fn get_rpfm_tsv_metadata(line: &str, fallback_packed_file_name: &str) -> Result<Option<RpfmTsvMetadata>, String> {
    let trimmed = js_trim(line);
    let Some(rest) = trimmed.strip_prefix('#') else { return Ok(None) };
    let parts: Vec<&str> = rest.split(';').collect();
    if parts.len() < 3 {
        return Ok(None);
    }
    let table_name = js_trim(parts[0]);
    let version_text = js_trim(parts[1]);
    let packed_text = js_trim(parts[2]);
    let packed_file_name =
        normalize_packed_file_name(if packed_text.is_empty() { fallback_packed_file_name } else { packed_text });
    let version = (!version_text.is_empty() && version_text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| version_text.parse::<u64>().ok())
        .flatten();
    match version {
        Some(version) if !table_name.is_empty() && !packed_file_name.is_empty() => {
            Ok(Some(RpfmTsvMetadata { table_name: table_name.to_owned(), version, packed_file_name }))
        }
        _ => Err(invalid_metadata(line)),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Schema

#[derive(Debug, Clone)]
pub struct TsvField {
    pub name: String,
    pub field_type: FieldType,
    pub default_value: String,
    pub is_key: bool,
}

#[derive(Debug, Clone)]
pub struct TsvVersion {
    pub version: i32,
    pub fields: Vec<TsvField>,
}

impl TsvVersion {
    fn db_version(&self) -> DbVersion {
        DbVersion {
            version: self.version,
            fields: self
                .fields
                .iter()
                .map(|field| DbField {
                    name: field.name.clone(),
                    field_type: field.field_type.clone(),
                    is_key: field.is_key,
                    is_reference: None,
                })
                .collect(),
        }
    }
}

/// `LocVersion` of packFileTypes.ts.
fn loc_version() -> TsvVersion {
    let field = |name: &str, field_type: FieldType, default: &str| TsvField {
        name: name.to_owned(),
        field_type,
        default_value: default.to_owned(),
        is_key: true,
    };
    TsvVersion {
        version: 1,
        fields: vec![
            field("key", FieldType::StringU16, ""),
            field("text", FieldType::StringU16, ""),
            field("tooltip", FieldType::Boolean, "false"),
        ],
    }
}

#[derive(Deserialize)]
struct RawField {
    name: String,
    field_type: String,
    /// The bundled schemas carry `null` for most columns; the TypeScript read that as "".
    #[serde(default)]
    default_value: Option<String>,
    #[serde(default)]
    is_key: bool,
}

#[derive(Deserialize)]
struct RawVersion {
    version: i32,
    #[serde(default)]
    fields: Vec<RawField>,
}

#[derive(Deserialize)]
struct RawTop {
    #[serde(default)]
    definitions: HashMap<String, Box<RawValue>>,
}

/// The game schema, parsed one table at a time on lookup (a schema file is tens of MB, a TSV names one table).
pub struct TsvSchema {
    tables: HashMap<String, Box<RawValue>>,
}

impl TsvSchema {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        let top: RawTop = serde_json::from_slice(bytes).map_err(|error| format!("Invalid schema JSON: {error}"))?;
        Ok(Self { tables: top.definitions })
    }

    /// `schema_<game>.json.zst`.
    pub fn load_zst(path: &str) -> Result<Self, String> {
        let compressed = std::fs::read(path).map_err(|error| format!("Cannot read schema {path}: {error}"))?;
        let json = whmm_core::zstd_codec::decompress(&compressed)
            .map_err(|error| format!("Failed to decompress schema {path}: {error}"))?;
        Self::from_json_bytes(&json)
    }

    /// `tableSchemas[table]?.find(v => v.version === version)`. A table name is only ever a map key, so
    /// `constructor` and `__proto__` are plain unknown tables (D-TSV-PROTO).
    pub fn find(&self, table: &str, version: u64) -> Result<Option<TsvVersion>, String> {
        let Some(raw) = self.tables.get(table) else { return Ok(None) };
        let versions: Vec<RawVersion> =
            serde_json::from_str(raw.get()).map_err(|error| format!("Invalid schema for {table}: {error}"))?;
        Ok(versions.into_iter().find(|candidate| u64::try_from(candidate.version).ok() == Some(version)).map(|raw| {
            TsvVersion {
                version: raw.version,
                fields: raw
                    .fields
                    .into_iter()
                    .map(|field| TsvField {
                        name: field.name,
                        field_type: FieldType::from_name(&field.field_type),
                        default_value: field.default_value.unwrap_or_default(),
                        is_key: field.is_key,
                    })
                    .collect(),
            }
        }))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Cells

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn range_error(field: &TsvField, text: &str, source_path: &str) -> String {
    format!(
        "RPFM TSV value {text} is out of range for {} column {} in {source_path}",
        field.field_type.name(),
        field.name
    )
}

/// An integer cell from the double `Number()` made of the text, rejecting what its column cannot hold.
fn integer_cell(field: &TsvField, value: f64, text: &str, source_path: &str) -> Result<CellValue, String> {
    let out_of_range = || range_error(field, text, source_path);
    match field.field_type {
        FieldType::I16 if (-32_768.0..=32_767.0).contains(&value) => Ok(CellValue::I16(value as i16)),
        FieldType::I32 | FieldType::ColourRGB if (-2_147_483_648.0..=2_147_483_647.0).contains(&value) => {
            Ok(CellValue::I32(value as i32))
        }
        // 2^63 is the first double past i64::MAX.
        FieldType::I64 if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value) => {
            if value.fract() != 0.0 {
                return Err(out_of_range());
            }
            Ok(CellValue::I64(value as i64))
        }
        _ => Err(out_of_range()),
    }
}

fn float_cell(field: &TsvField, value: f64) -> CellValue {
    if field.field_type == FieldType::F32 {
        CellValue::F32(value as f32)
    } else {
        CellValue::F64(value)
    }
}

fn is_integer_type(field_type: &FieldType) -> bool {
    matches!(field_type, FieldType::I16 | FieldType::I32 | FieldType::I64 | FieldType::ColourRGB)
}

/// `parseEditedCellValue`: `None` when the text is not valid for the column's type (the caller uses the default).
fn parse_cell(field: &TsvField, text: &str, source_path: &str) -> Result<Option<CellValue>, String> {
    Ok(match &field.field_type {
        FieldType::Boolean => match js_trim(text).to_lowercase().as_str() {
            "1" | "true" | "yes" => Some(CellValue::Boolean(1)),
            "0" | "false" | "no" => Some(CellValue::Boolean(0)),
            _ => None,
        },
        FieldType::StringU16 => Some(CellValue::StringU16(utf16(text))),
        FieldType::StringU8 => Some(CellValue::StringU8(text.to_owned())),
        FieldType::OptionalStringU8 => {
            Some(CellValue::OptionalStringU8((!text.is_empty()).then(|| text.to_owned())))
        }
        field_type if is_integer_type(field_type) => {
            let normalized = js_trim(text);
            let digits = normalized.strip_prefix('-').unwrap_or(normalized);
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Ok(None);
            }
            Some(integer_cell(field, string_to_number(normalized), normalized, source_path)?)
        }
        FieldType::F32 | FieldType::F64 => {
            let normalized = js_trim(text);
            if normalized.is_empty() {
                return Ok(None);
            }
            let value = string_to_number(normalized);
            value.is_finite().then(|| float_cell(field, value))
        }
        _ => None,
    })
}

/// `buildDefaultCellValue`: the column's default, for text that is missing or invalid.
fn default_cell(field: &TsvField, source_path: &str) -> Result<CellValue, String> {
    let default = field.default_value.as_str();
    Ok(match &field.field_type {
        FieldType::Boolean => {
            CellValue::Boolean(u8::from(matches!(js_trim(default).to_lowercase().as_str(), "1" | "true" | "yes")))
        }
        FieldType::OptionalStringU8 => {
            let next = if default == "0" { "" } else { default };
            CellValue::OptionalStringU8((!next.is_empty()).then(|| next.to_owned()))
        }
        field_type if is_integer_type(field_type) || matches!(field_type, FieldType::F32 | FieldType::F64) => {
            let normalized = js_trim(default);
            let parsed = if normalized.is_empty() { 0.0 } else { string_to_number(normalized) };
            let value = if parsed.is_finite() { parsed } else { 0.0 };
            if is_integer_type(field_type) {
                integer_cell(field, value, normalized, source_path)?
            } else {
                float_cell(field, value)
            }
        }
        FieldType::StringU16 => CellValue::StringU16(utf16(default)),
        FieldType::StringU8 => CellValue::StringU8(default.to_owned()),
        FieldType::Unknown(name) => return Err(format!("Unsupported DB field type {name}")),
        _ => unreachable!("every known field type is handled above"),
    })
}

/// `buildCellFromString`.
fn build_cell(field: &TsvField, value: Option<&str>, source_path: &str) -> Result<CellValue, String> {
    if let Some(text) = value {
        if let Some(cell) = parse_cell(field, text, source_path)? {
            return Ok(cell);
        }
    }
    default_cell(field, source_path)
}

// ---------------------------------------------------------------------------------------------------------------
// Converter

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedTsv {
    /// The packed file name, from the metadata (a Loc name gets a lower-case `.loc`).
    pub name: String,
    pub version: u64,
    /// The table exactly as `serializePackFileDataToBuffer` writes it.
    pub bytes: Vec<u8>,
}

/// `contents.split(/\r?\n/)`.
fn split_lines(contents: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = contents.split('\n').collect();
    let last = lines.len() - 1;
    for line in &mut lines[..last] {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

fn is_loc_path(name: &str) -> bool {
    name.to_lowercase().ends_with(".loc")
}

/// `parseDBTablePath`: `(dbFolder, dbName, dbSubname)` of a `db\` / `unusedtables\` table path, else of a Loc path
/// (`text\db\x.loc` reads as folder `text`, table `db`).
fn parse_db_table_path(name: &str) -> Option<(String, String, String)> {
    for root in ["db", "unusedtables"] {
        let Some(rest) = name.strip_prefix(root).and_then(|rest| rest.strip_prefix('\\')) else { continue };
        let Some(separator) = rest.find('\\').filter(|separator| *separator >= 1) else { break };
        let (db_name, db_subname) = (&rest[..separator], &rest[separator + 1..]);
        if db_name.is_empty() || db_subname.is_empty() {
            break;
        }
        return Some((root.to_owned(), db_name.to_owned(), db_subname.to_owned()));
    }
    if !is_loc_path(name) {
        return None;
    }
    let last = name.rfind('\\').filter(|last| *last >= 1)?;
    let previous = name[..last].rfind('\\');
    Some((
        previous.map_or(String::new(), |previous| name[..previous].to_owned()),
        name[previous.map_or(0, |previous| previous + 1)..last].to_owned(),
        name[last + 1..].to_owned(),
    ))
}

/// `Ok(None)` when the file is not an RPFM TSV (fewer than two lines, or no usable metadata line).
pub fn convert_rpfm_tsv(
    contents: &str,
    fallback_packed_file_name: &str,
    schema: &TsvSchema,
    source_path: &str,
) -> Result<Option<ConvertedTsv>, String> {
    let lines = split_lines(contents);
    if lines.len() < 2 {
        return Ok(None);
    }
    let Some(metadata) = get_rpfm_tsv_metadata(lines[1], fallback_packed_file_name)? else { return Ok(None) };

    let is_loc = metadata.table_name.to_lowercase() == "loc";
    let parsed_path = parse_db_table_path(&metadata.packed_file_name);
    if !is_loc && parsed_path.is_none() {
        return Err(format!("RPFM TSV metadata does not name a DB table: {source_path}"));
    }
    if let (false, Some((_, db_name, _))) = (is_loc, &parsed_path) {
        if *db_name != metadata.table_name {
            return Err(format!(
                "RPFM TSV table name does not match its path in {source_path}: {} vs {db_name}",
                metadata.table_name
            ));
        }
    }
    if is_loc && !is_loc_path(&metadata.packed_file_name) {
        return Err(format!("RPFM Loc TSV does not name a .loc file in {source_path}: {}", metadata.packed_file_name));
    }
    let packed_file_name = if is_loc {
        format!("{}.loc", &metadata.packed_file_name[..metadata.packed_file_name.len() - ".loc".len()])
    } else {
        metadata.packed_file_name.clone()
    };

    let table = if is_loc { Some(loc_version()) } else { schema.find(&metadata.table_name, metadata.version)? };
    let Some(table) = table else {
        return Err(format!(
            "No schema for RPFM TSV {} version {} in {source_path}",
            metadata.table_name, metadata.version
        ));
    };

    let header_line = lines[0].strip_prefix('\u{feff}').unwrap_or(lines[0]);
    let headers: Vec<&str> = header_line.split('\t').map(js_trim).collect();
    let has_duplicate = headers.iter().enumerate().any(|(index, header)| {
        !header.is_empty() && headers.iter().position(|other| other == header) != Some(index)
    });
    let has_unknown = headers.iter().any(|header| !table.fields.iter().any(|field| field.name == *header));
    if headers.iter().any(|header| header.is_empty()) || has_duplicate || has_unknown {
        return Err(format!("RPFM TSV columns do not match the schema for {}: {source_path}", metadata.table_name));
    }
    let missing: Vec<&str> = table
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .filter(|name| !headers.contains(name))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "RPFM TSV is missing columns for {}: {} ({source_path})",
            metadata.table_name,
            missing.join(", ")
        ));
    }

    let position_of: Vec<usize> = table
        .fields
        .iter()
        .map(|field| headers.iter().position(|header| *header == field.name).expect("every column is present"))
        .collect();
    let mut rows = Vec::new();
    for line in &lines[2..] {
        if line.is_empty() {
            continue;
        }
        let values: Vec<&str> = line.split('\t').collect();
        if values.len() > headers.len() {
            return Err(format!("RPFM TSV row has too many columns in {source_path}"));
        }
        let mut row = Vec::with_capacity(table.fields.len());
        for (field, position) in table.fields.iter().zip(&position_of) {
            row.push(build_cell(field, Some(values.get(*position).copied().unwrap_or("")), source_path)?);
        }
        rows.push(row);
    }

    let bytes = if is_loc {
        encode_loc_table(&rows)
    } else {
        encode_db_table(
            &DbHeader { version: Some(table.version), ..DbHeader::default() },
            &table.db_version(),
            &rows,
        )
    }
    .map_err(|error| error.0)?;
    Ok(Some(ConvertedTsv { name: packed_file_name, version: metadata.version, bytes }))
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RpfmTsvMetadataArgs {
    pub line: String,
    pub fallback_packed_file_name: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RpfmTsvMetadataView {
    pub table_name: String,
    #[specta(type = f64)]
    pub version: u64,
    pub packed_file_name: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RpfmTsvMetadataResult {
    /// `null` when the line is not RPFM metadata.
    pub metadata: Option<RpfmTsvMetadataView>,
}

#[cfg(any(test, feature = "test-harness"))]
/// `getRpfmTsvMetadata`: an unusable metadata line is an `RPFM_TSV` error carrying the TypeScript message.
#[specta::specta]
pub async fn rpfm_tsv_metadata(_ctx: CommandContext, args: RpfmTsvMetadataArgs) -> Result<RpfmTsvMetadataResult, CommandError> {
    let metadata = get_rpfm_tsv_metadata(&args.line, &args.fallback_packed_file_name)
        .map_err(|message| CommandError::new("RPFM_TSV", message))?;
    Ok(RpfmTsvMetadataResult {
        metadata: metadata.map(|meta| RpfmTsvMetadataView {
            table_name: meta.table_name,
            version: meta.version,
            packed_file_name: meta.packed_file_name,
        }),
    })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RpfmTsvConvertArgs {
    pub contents: String,
    pub fallback_packed_file_name: String,
    /// The disk path of the TSV, used in error messages.
    pub source_path: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RpfmTsvConverted {
    pub name: String,
    #[specta(type = f64)]
    pub version: u64,
    /// The serialized DB or Loc table.
    pub table_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RpfmTsvConvertResult {
    /// `null` when the file is not an RPFM TSV (the caller imports it as a plain file).
    pub converted: Option<RpfmTsvConverted>,
}

/// `convertRpfmTsvToPackedFile`; errors are `RPFM_TSV` with the TypeScript messages (or the D-TSV ones).
#[specta::specta]
pub async fn rpfm_tsv_convert(ctx: CommandContext, args: RpfmTsvConvertArgs) -> Result<RpfmTsvConvertResult, CommandError> {
    ctx.backend()
        .spawn_heavy(move || {
            let schema = shared_schema(&args.schema_path).map_err(|message| CommandError::new("RPFM_TSV", message))?;
            convert_rpfm_tsv(&args.contents, &args.fallback_packed_file_name, &schema, &args.source_path)
                .map(|converted| RpfmTsvConvertResult {
                    converted: converted.map(|file| RpfmTsvConverted {
                        name: file.name,
                        version: file.version,
                        table_bytes: file.bytes,
                    }),
                })
                .map_err(|message| CommandError::new("RPFM_TSV", message))
        })
        .await?
}

/// One parsed schema per path and file stamp: an import converts many TSVs against the same schema.
pub(crate) fn shared_schema(path: &str) -> Result<Arc<TsvSchema>, String> {
    use std::sync::{Mutex, OnceLock};
    type Cache = Mutex<Option<(String, (u64, Option<std::time::SystemTime>), Arc<TsvSchema>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let meta = std::fs::metadata(path).map_err(|error| format!("Cannot read schema {path}: {error}"))?;
    let stamp = (meta.len(), meta.modified().ok());
    if let Some((cached_path, cached_stamp, schema)) = cache.lock().ok().and_then(|guard| guard.clone()) {
        if cached_path == path && cached_stamp == stamp {
            return Ok(schema);
        }
    }
    let schema = Arc::new(TsvSchema::load_zst(path)?);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((path.to_owned(), stamp, schema.clone()));
    }
    Ok(schema)
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![rpfm_tsv_metadata, rpfm_tsv_convert]
}

#[cfg(test)]
#[path = "rpfm_tsv_tests.rs"]
pub(crate) mod tests;
