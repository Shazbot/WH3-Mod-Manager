//! `tables.ts` `loadPackedTable` and `tableRowsToJson`, for reading.
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use serde::Deserialize;
use serde_json::value::RawValue;

use whmm_platform::file_identity::RawStat;
use whmm_core::db::{
    parse_db_table_ctx, parse_loc_table, read_preamble, CellValue, DbVersion, FieldType,
    ParsedTable, Schema,
};

use whmm_core::pack::PackGame;

use crate::cache::{Key, Kind};
use crate::context::{Context, CACHE_CONTENT};
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::policy::normalize_internal_pack_path;
use crate::value::Value;

fn schema_json() -> &'static [u8] {
    static JSON: OnceLock<Vec<u8>> = OnceLock::new();
    JSON.get_or_init(|| {
        whmm_core::zstd_codec::decompress(include_bytes!("../../../../schema/schema_wh3.json.zst"))
            .unwrap_or_default()
    })
}

/// The bundled WH3 schema, part of the program.
pub fn bundled_schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| Schema::from_json_bytes(schema_json()).unwrap_or_default())
}

/// What writing and exporting a table need of a field beyond what decoding it does.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FieldExtra {
    /// `null` for most columns of the bundled schema.
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub ca_order: f64,
    /// The colour group of one channel of an RGB value.
    #[serde(default)]
    pub is_part_of_colour: Option<f64>,
    #[serde(default)]
    pub is_filename: bool,
    #[serde(default)]
    pub filename_relative_path: Option<String>,
}

#[derive(Deserialize)]
struct ExtraVersion {
    version: i32,
    #[serde(default)]
    fields: Vec<FieldExtra>,
    #[serde(default)]
    localised_fields: Option<Vec<LocalisedField>>,
    #[serde(default)]
    localised_key_order: Option<Vec<i64>>,
}

#[derive(Deserialize)]
struct LocalisedField {
    name: String,
}

/// What references and localization need of one table version beyond what decoding it does.
#[derive(Debug, Default)]
pub struct VersionExtra {
    pub fields: Vec<FieldExtra>,
    /// The names of the columns whose text is in loc files.
    pub localised_fields: Vec<String>,
    pub localised_key_order: Vec<i64>,
}

#[derive(Deserialize)]
struct ExtraTop<'a> {
    #[serde(default, borrow)]
    definitions: HashMap<String, &'a RawValue>,
}

fn extra_versions(table: &str) -> Vec<ExtraVersion> {
    static TABLES: OnceLock<HashMap<String, &'static RawValue>> = OnceLock::new();
    let tables = TABLES.get_or_init(|| {
        serde_json::from_slice::<ExtraTop<'static>>(schema_json())
            .map(|top| top.definitions)
            .unwrap_or_default()
    });
    tables
        .get(table)
        .and_then(|raw| serde_json::from_str::<Vec<ExtraVersion>>(raw.get()).ok())
        .unwrap_or_default()
}

/// The extra data of the fields of one table version, in the order of its fields.
pub fn field_extras(table: &str, version: i32) -> Vec<FieldExtra> {
    version_extra(table, version).fields
}

/// The extra data of one table version.
pub fn version_extra(table: &str, version: i32) -> VersionExtra {
    extra_versions(table)
        .into_iter()
        .find(|v| v.version == version)
        .map(|v| VersionExtra {
            fields: v.fields,
            localised_fields: v
                .localised_fields
                .unwrap_or_default()
                .into_iter()
                .map(|field| field.name)
                .collect(),
            localised_key_order: v.localised_key_order.unwrap_or_default(),
        })
        .unwrap_or_default()
}

/// The localised columns of every version of the table.
pub fn localised_field_names(table: &str) -> Vec<String> {
    extra_versions(table)
        .into_iter()
        .flat_map(|v| v.localised_fields.unwrap_or_default())
        .map(|field| field.name)
        .collect()
}

pub struct DbPath<'a> {
    pub folder: &'a str,
    pub name: &'a str,
}

/// `parseDBTablePath`: a table in one of the DB folders, else a loc file.
pub fn parse_db_table_path(name: &str) -> Option<DbPath<'_>> {
    for folder in ["db", "unusedtables"] {
        let Some(rest) = name
            .strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix('\\'))
        else {
            continue;
        };
        match rest.find('\\') {
            Some(separator) if separator >= 1 && separator + 1 < rest.len() => {
                return Some(DbPath {
                    folder: &name[..folder.len()],
                    name: &rest[..separator],
                });
            }
            _ => break,
        }
    }
    if !name.to_lowercase().ends_with(".loc") {
        return None;
    }
    let last = name.rfind('\\').filter(|last| *last >= 1)?;
    let previous = name[..last].rfind('\\');
    Some(DbPath {
        folder: previous.map_or("", |previous| &name[..previous]),
        name: &name[previous.map_or(0, |previous| previous + 1)..last],
    })
}

pub struct LoadedTable {
    /// The table's name in the schema; empty for a loc file.
    pub table: String,
    pub parsed: ParsedTable,
    pub version: DbVersion,
    pub is_loc: bool,
}

pub fn load_packed_table(path: &str, buffer: &[u8]) -> Result<LoadedTable> {
    load_packed_table_for_game(PackGame::Wh3, path, buffer)
}

fn load_packed_table_for_game(game: PackGame, path: &str, buffer: &[u8]) -> Result<LoadedTable> {
    let packed = normalize_internal_pack_path(path)?;
    if packed.to_lowercase().ends_with(".loc") {
        let parsed = parse_loc_table(buffer).map_err(|e| {
            AutomationError::new(Code::Validation, format!("Invalid LOC table {packed}: {e}"))
        })?;
        return Ok(LoadedTable {
            table: String::new(),
            parsed,
            version: whmm_core::db::loc_version(),
            is_loc: true,
        });
    }
    let lower = packed.to_lowercase();
    let table = parse_db_table_path(&lower)
        .filter(|parsed| !parsed.name.is_empty() && parsed.name != "db")
        .ok_or_else(|| {
            AutomationError::invalid(format!(
                "Packed path is not a DB table or LOC file: {packed}"
            ))
        })?
        .name;
    let unsupported = |message: String| AutomationError::new(Code::Unsupported, message);
    let schema = match game {
        PackGame::Troy => {
            static TROY: OnceLock<Schema> = OnceLock::new();
            TROY.get_or_init(|| {
                Schema::from_zst_bytes(include_bytes!("../../../../schema/schema_troy.json.zst")).unwrap_or_default()
            })
        }
        _ => bundled_schema(),
    };
    if schema.table_names().is_empty() {
        return Err(unsupported(if game == PackGame::Troy {
            "Bundled Troy DB schema is unavailable".to_string()
        } else {
            "Bundled WH3 DB schema is unavailable".to_string()
        }));
    }
    if schema.versions(table).is_none_or(<[DbVersion]>::is_empty) {
        return Err(unsupported(format!(
            "No bundled schema exists for table {table}"
        )));
    }
    let preamble = read_preamble(buffer).map_err(|e| {
        AutomationError::new(
            Code::Validation,
            format!("Invalid DB preamble {packed}: {e}"),
        )
    })?;
    let version = schema
        .select_version(table, preamble.version)
        .ok_or_else(|| {
            let message = whmm_core::db::selection_error(schema, table, preamble.version).0;
            let mut details = object!("table" => table);
            if let Some(version) = preamble.version {
                details.set("version", version);
            }
            AutomationError::with(Code::Unsupported, message, details)
        })?;
    let parsed = parse_db_table_ctx(buffer, version, Some(game.id())).map_err(|e| {
        AutomationError::new(Code::Validation, format!("Invalid DB table {packed}: {e}"))
    })?;
    Ok(LoadedTable {
        table: table.to_string(),
        parsed,
        version: version.clone(),
        is_loc: false,
    })
}

/// `jsonValueFromCell`.
pub fn cell_json(field_type: &FieldType, value: &CellValue) -> Result<Value> {
    let number = |number: f64| {
        if matches!(field_type, FieldType::F32 | FieldType::F64) && !number.is_finite() {
            let text = whmm_core::js::number_to_string(number);
            return Err(AutomationError::with(
                Code::Unsupported,
                format!(
                    "Non-finite {} value cannot be represented in JSON",
                    field_type.name()
                ),
                object!("fieldType" => field_type.name(), "value" => text),
            ));
        }
        Ok(Value::Num(number))
    };
    Ok(match value {
        CellValue::Boolean(flag) => Value::Bool(*flag == 1),
        CellValue::I16(v) => number(f64::from(*v))?,
        CellValue::I32(v) => number(f64::from(*v))?,
        CellValue::I64(v) => Value::Str(v.to_string()),
        CellValue::F32(v) => number(f64::from(*v))?,
        CellValue::F64(v) => number(*v)?,
        CellValue::StringU8(text) => Value::from(text),
        CellValue::OptionalStringU8(text) => text.as_ref().map_or(Value::Null, Value::from),
        CellValue::StringU16(units) => Value::utf16(units),
    })
}

/// `tableRowsToJson`: each row as the values of the schema's fields, in order.
pub fn table_rows(table: &LoadedTable) -> Result<Vec<Vec<Value>>> {
    let fields = &table.version.fields;
    for field in fields {
        if fields
            .iter()
            .filter(|other| other.name == field.name)
            .count()
            != 1
        {
            return Err(AutomationError::invalid(format!(
                "Ambiguous table field name: {}",
                field.name
            )));
        }
    }
    table
        .parsed
        .rows
        .iter()
        .map(|row| {
            fields
                .iter()
                .enumerate()
                .map(|(index, field)| match row.get(index) {
                    Some(cell) => cell_json(&field.field_type, &cell.value),
                    None => Err(AutomationError::new(
                        Code::Internal,
                        "Table row is shorter than its schema",
                    )),
                })
                .collect()
        })
        .collect()
}

/// A decoded DB or loc table with its rows as JSON values in schema field order.
pub struct TableData {
    pub is_loc: bool,
    pub version: DbVersion,
    pub extra: VersionExtra,
    pub rows: Vec<Vec<Value>>,
}

impl TableData {
    pub fn column(&self, name: &str) -> Option<usize> {
        self.version
            .fields
            .iter()
            .position(|field| field.name == name)
    }

    /// A conservative size in memory.
    pub fn bytes(&self) -> u64 {
        fn heap(value: &Value) -> usize {
            match value {
                Value::Str(text) => text.len() + 16,
                Value::Utf16(units) => units.len() * 2 + 16,
                Value::Arr(items) => items
                    .iter()
                    .map(|item| std::mem::size_of::<Value>() + heap(item))
                    .sum(),
                Value::Obj(entries) => entries
                    .iter()
                    .map(|(key, item)| key.len() + 48 + heap(item))
                    .sum(),
                _ => 0,
            }
        }
        let rows: usize = self
            .rows
            .iter()
            .map(|row| {
                40 + row
                    .iter()
                    .map(|cell| std::mem::size_of::<Value>() + heap(cell))
                    .sum::<usize>()
            })
            .sum();
        (1024 + self.version.fields.len() * 256 + rows) as u64
    }
}

/// Decodes a table file, with what the schema says of its version.
pub fn decode_table(name: &str, payload: &[u8]) -> Result<TableData> {
    decode_table_for_game(PackGame::Wh3, name, payload)
}

pub(crate) fn decode_table_for_game(game: PackGame, name: &str, payload: &[u8]) -> Result<TableData> {
    let loaded = load_packed_table_for_game(game, name, payload)?;
    let rows = table_rows(&loaded)?;
    let extra = match (loaded.is_loc, game) {
        (false, PackGame::Wh3) => version_extra(&loaded.table, loaded.version.version),
        _ => VersionExtra::default(),
    };
    Ok(TableData {
        is_loc: loaded.is_loc,
        version: loaded.version,
        extra,
        rows,
    })
}

/// The table of an entry, from the cache or decoded from what `payload` reads and then kept.
pub fn cached_table(
    context: &Context,
    path: &str,
    identity: Option<&RawStat>,
    entry: usize,
    name: &str,
    payload: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Arc<TableData>> {
    let cache = context.cache(CACHE_CONTENT);
    let key = cache.zip(identity).map(|(_, stat)| {
        Key::new(
            path,
            stat,
            Kind::Table,
            entry as u32,
            context.max_payload_bytes,
        )
    });
    if let Some((cache, key)) = cache.zip(key.as_ref()) {
        context.cancel.check()?;
        if let Some(table) = cache.get::<TableData>(key) {
            if let Some(stat) = identity {
                context.check_later(path, stat);
            }
            return Ok(table);
        }
    }
    let table = Arc::new(decode_table_for_game(context.pack_game, name, &payload()?)?);
    if let Some((cache, key)) = cache.zip(key) {
        cache.count_source_fallback();
        cache.insert(key, table.clone(), table.bytes());
    }
    Ok(table)
}
