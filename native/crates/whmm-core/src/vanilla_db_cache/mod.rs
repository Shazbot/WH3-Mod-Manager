//! Content builder for the vanilla DB cache (`WDBC`). Port of `buildVanillaDbCacheFromTables`
//! (`src/vanillaDbCache/build.ts`) and the parse loop of `buildCacheFile` (`store.ts`).
//!
//! TypeScript keeps the file framing: the metadata block is gzipped by Node's zlib, so Rust returns
//! the metadata as JSON (payload-relative offsets, no identity fields) and the payload bytes. TypeScript
//! merges the identity, encodes the metadata block and header, and concatenates. Entry order (ICU
//! collation) is decided by TypeScript and passed in.
mod codec;
pub mod frame;
pub mod decode;
pub mod reader;
#[cfg(test)]
mod reader_tests;
#[cfg(test)]
mod tests;

pub use codec::*;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use serde_json::{json, Map, Value};

use crate::codec_bench::default_threads;
use crate::db::{parse_db_table_ctx, read_preamble, CellValue, DbVersion, FieldType, ParsedTable, Schema};
use crate::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};

/// `DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES`.
const MAX_LOGICAL_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;

/// One db.pack entry to cache, in the order TypeScript sorted them.
#[derive(Debug, Clone)]
pub struct EntrySpec {
    /// Index into the pack's entries (checked against `name`).
    pub index: usize,
    pub name: String,
    /// `parseDBTablePath(name).dbName`, the schema key.
    pub db_name: String,
}

#[derive(Debug)]
pub enum BuildError {
    Canceled,
    Failed(String),
}

pub struct BuildOutput {
    /// `{ payloadBytes, pool, tables }` shaped like `VanillaDbCacheMeta` minus the identity fields.
    pub meta_json: String,
    /// Everything after the metadata block: pool, checkpoints, then each table's columns.
    pub payload: Vec<u8>,
    pub skipped: Vec<(String, String)>,
    pub table_count: usize,
}

enum ColumnData {
    /// Fully encoded already (numeric and I64 columns do not depend on the pool).
    Encoded { name: String, field_type: String, is_key: bool, payload: Vec<u8> },
    Strings {
        name: String,
        field_type: String,
        is_key: bool,
        optional: bool,
        dictionary: Vec<Vec<u16>>,
        local_ids: Vec<u32>,
        present: Vec<f64>,
    },
}

struct TableData {
    path: String,
    db_name: String,
    row_count: usize,
    schema_version: i32,
    packed_version: Option<i32>,
    guid: Option<String>,
    columns: Vec<ColumnData>,
}

enum Outcome {
    Skipped(String),
    /// A StringU16 cell held an unpaired surrogate.
    Malformed,
    Table(TableData),
}

struct Parsed {
    path: String,
    outcome: Outcome,
}

/// `resolveParsedDBVersion`.
pub fn resolve_parsed_db_version(packed_version: Option<i32>, versions: Option<&[DbVersion]>) -> Option<&DbVersion> {
    let versions = versions?;
    let found = versions
        .iter()
        .find(|v| Some(v.version) == packed_version)
        .or_else(|| versions.iter().find(|v| v.version == 0))?;
    if let Some(p) = packed_version {
        if found.version < p {
            return None;
        }
    }
    Some(found)
}

fn is_encodable(field_type: &FieldType) -> bool {
    !matches!(field_type, FieldType::Unknown(_))
}

fn is_well_formed(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).all(|r| r.is_ok())
}

fn extract_table(parsed: &ParsedTable, spec: &EntrySpec, schema: &DbVersion) -> Outcome {
    let row_count = parsed.rows.len();
    let mut columns = Vec::with_capacity(schema.fields.len());
    for (column, field) in schema.fields.iter().enumerate() {
        let name = field.name.clone();
        let field_type = field.field_type.name().to_string();
        let is_key = field.is_key;
        match &field.field_type {
            FieldType::I64 => {
                let values: Vec<i64> = parsed
                    .rows
                    .iter()
                    .map(|row| match &row[column].value {
                        CellValue::I64(v) => *v,
                        _ => 0,
                    })
                    .collect();
                columns.push(ColumnData::Encoded { name, field_type, is_key, payload: encode_i64_column(&values) });
            }
            FieldType::StringU8 | FieldType::StringU16 | FieldType::OptionalStringU8 => {
                let optional = field.field_type == FieldType::OptionalStringU8;
                let mut index_by_value: HashMap<Vec<u16>, u32> = HashMap::new();
                let mut dictionary: Vec<Vec<u16>> = Vec::new();
                let mut local_ids = Vec::with_capacity(row_count);
                let mut present = Vec::new();
                for row in &parsed.rows {
                    let units: Vec<u16> = match &row[column].value {
                        CellValue::StringU16(units) => units.clone(),
                        CellValue::StringU8(s) => s.encode_utf16().collect(),
                        CellValue::OptionalStringU8(Some(s)) => {
                            present.push(1.0);
                            s.encode_utf16().collect()
                        }
                        CellValue::OptionalStringU8(None) => {
                            present.push(0.0);
                            Vec::new()
                        }
                        _ => Vec::new(),
                    };
                    if !is_well_formed(&units) {
                        return Outcome::Malformed;
                    }
                    let id = match index_by_value.get(&units) {
                        Some(id) => *id,
                        None => {
                            let id = dictionary.len() as u32;
                            index_by_value.insert(units.clone(), id);
                            dictionary.push(units);
                            id
                        }
                    };
                    local_ids.push(id);
                }
                columns.push(ColumnData::Strings { name, field_type, is_key, optional, dictionary, local_ids, present });
            }
            _ => {
                let values: Vec<f64> = parsed
                    .rows
                    .iter()
                    .map(|row| match &row[column].value {
                        CellValue::Boolean(v) => f64::from(*v),
                        CellValue::I16(v) => f64::from(*v),
                        CellValue::I32(v) => f64::from(*v),
                        CellValue::F32(v) => f64::from(*v),
                        CellValue::F64(v) => *v,
                        _ => 0.0,
                    })
                    .collect();
                columns.push(ColumnData::Encoded { name, field_type, is_key, payload: encode_numeric_column(&values) });
            }
        }
    }
    Outcome::Table(TableData {
        path: spec.name.clone(),
        db_name: spec.db_name.clone(),
        row_count,
        schema_version: schema.version,
        packed_version: parsed.preamble.version,
        guid: parsed.preamble.guid.clone(),
        columns,
    })
}

fn parse_entry(reader: &PackReader, spec: &EntrySpec, schema: &Schema, game: &str) -> Outcome {
    let result = (|| -> Result<Outcome, String> {
        let payload = reader.read_payload(spec.index, MAX_LOGICAL_PAYLOAD_BYTES).map_err(|e| e.0)?;
        let preamble = read_preamble(&payload).map_err(|e| e.0)?;
        let Some(version) = resolve_parsed_db_version(preamble.version, schema.versions(&spec.db_name)) else {
            return Ok(Outcome::Skipped("no matching schema".to_string()));
        };
        if let Some(unsupported) = version.fields.iter().find(|f| !is_encodable(&f.field_type)) {
            return Ok(Outcome::Skipped(format!("unsupported field type {}", unsupported.field_type.name())));
        }
        let parsed = parse_db_table_ctx(&payload, version, Some(game)).map_err(|e| e.0)?;
        Ok(extract_table(&parsed, spec, version))
    })();
    match result {
        Ok(outcome) => outcome,
        Err(message) => Outcome::Skipped(format!("parse failed: {message}")),
    }
}

/// `normalizePackFilePathKey`: slashes to backslashes, collapse runs, strip leading, JS trim, lower case.
pub(crate) fn normalize_path_key(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_backslash = false;
    for ch in value.chars() {
        let ch = if ch == '/' { '\\' } else { ch };
        if ch == '\\' {
            if last_backslash {
                continue;
            }
            last_backslash = true;
        } else {
            last_backslash = false;
        }
        out.push(ch);
    }
    let stripped = out.trim_start_matches('\\');
    stripped.trim_matches(is_js_whitespace).to_lowercase()
}

fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// Builds the cache content from `db_pack_path` for the given ordered entries.
pub fn build_vanilla_db_cache(
    db_pack_path: &str,
    game: PackGame,
    entries: &[EntrySpec],
    schema: &Schema,
    threads: Option<usize>,
    cancel: &AtomicBool,
) -> Result<BuildOutput, BuildError> {
    let reader = PackReader::open(db_pack_path, game, DEFAULT_MAX_INDEX_BYTES).map_err(|e| BuildError::Failed(e.0))?;
    for spec in entries {
        match reader.index().entries.get(spec.index) {
            Some(entry) if entry.name == spec.name => {}
            _ => return Err(BuildError::Failed(format!("Pack entry {} does not match {}", spec.index, spec.name))),
        }
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.unwrap_or_else(default_threads).clamp(1, entries.len().max(1)))
        .thread_name(|i| format!("whmm-dbcache-{i}"))
        .build()
        .map_err(|e| BuildError::Failed(e.to_string()))?;

    let game_id = game.id();
    let parsed: Vec<Parsed> = pool.install(|| {
        entries
            .par_iter()
            .map(|spec| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(BuildError::Canceled);
                }
                Ok(Parsed { path: spec.name.clone(), outcome: parse_entry(&reader, spec, schema, game_id) })
            })
            .collect::<Result<Vec<_>, BuildError>>()
    })?;
    drop(reader);

    let mut skipped: Vec<(String, String)> = Vec::new();
    for p in &parsed {
        if let Outcome::Skipped(reason) = &p.outcome {
            skipped.push((p.path.clone(), reason.clone()));
        }
    }

    // `buildVanillaDbCacheFromTables` rejects duplicates among the tables that parsed.
    let mut seen = HashSet::new();
    for p in &parsed {
        if matches!(p.outcome, Outcome::Skipped(_)) {
            continue;
        }
        if !seen.insert(normalize_path_key(&p.path)) {
            return Err(BuildError::Failed(format!("Duplicate normalized DB table path: {}", p.path)));
        }
    }

    let mut tables: Vec<TableData> = Vec::new();
    for p in parsed {
        match p.outcome {
            Outcome::Skipped(_) => {}
            Outcome::Malformed => {
                skipped.push((p.path, "string contains an unpaired UTF-16 surrogate".to_string()));
            }
            Outcome::Table(t) => tables.push(t),
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(BuildError::Canceled);
    }

    // The pool: every string of every kept table plus "", sorted by UTF-16 code units (JS default sort).
    let mut pool_set: HashSet<&[u16]> = HashSet::new();
    pool_set.insert(&[]);
    for table in &tables {
        for column in &table.columns {
            if let ColumnData::Strings { dictionary, .. } = column {
                pool_set.extend(dictionary.iter().map(Vec::as_slice));
            }
        }
    }
    let mut sorted_pool: Vec<&[u16]> = pool_set.into_iter().collect();
    sorted_pool.sort_unstable();
    let rank_by_value: HashMap<&[u16], u32> = sorted_pool.iter().enumerate().map(|(rank, v)| (*v, rank as u32)).collect();
    let block = build_front_coded_block(&sorted_pool);
    let checkpoint_bytes = checkpoint_bytes(&block.checkpoints);

    // Per-table encoding of the pool dependent columns, in parallel, in table order.
    let encoded_tables: Vec<Vec<(String, String, bool, Vec<u8>, Option<Vec<u8>>)>> = pool.install(|| {
        tables
            .par_iter()
            .map(|table| {
                table
                    .columns
                    .iter()
                    .map(|column| match column {
                        ColumnData::Encoded { name, field_type, is_key, payload } => {
                            (name.clone(), field_type.clone(), *is_key, payload.clone(), None)
                        }
                        ColumnData::Strings { name, field_type, is_key, optional, dictionary, local_ids, present } => {
                            let ranks: Vec<u32> = dictionary.iter().map(|v| rank_by_value[v.as_slice()]).collect();
                            let pool_ids: Vec<u32> = local_ids.iter().map(|id| ranks[*id as usize]).collect();
                            let payload = encode_dictionary_column(&pool_ids);
                            let present_payload = optional.then(|| encode_numeric_column(present));
                            (name.clone(), field_type.clone(), *is_key, payload, present_payload)
                        }
                    })
                    .collect()
            })
            .collect()
    });

    let mut payload: Vec<u8> = Vec::new();
    payload.extend_from_slice(&block.bytes);
    payload.extend_from_slice(&checkpoint_bytes);
    let mut cursor = payload.len();

    let mut table_metas = Vec::with_capacity(tables.len());
    for (table, columns) in tables.iter().zip(encoded_tables) {
        if cancel.load(Ordering::Relaxed) {
            return Err(BuildError::Canceled);
        }
        let mut column_metas = Vec::with_capacity(columns.len());
        for (name, field_type, is_key, column_payload, present_payload) in columns {
            let mut meta = Map::new();
            meta.insert("name".into(), json!(name));
            meta.insert("fieldType".into(), json!(field_type));
            meta.insert("offset".into(), json!(cursor));
            meta.insert("length".into(), json!(column_payload.len()));
            meta.insert("checksum".into(), json!(checksum_bytes(&column_payload)));
            if matches!(field_type.as_str(), "StringU8" | "StringU16" | "OptionalStringU8") {
                let probe = &column_payload[..column_payload.len().min(DICTIONARY_PROBE_BYTES)];
                meta.insert("probeChecksum".into(), json!(checksum_bytes(probe)));
            }
            if is_key {
                meta.insert("isKey".into(), json!(true));
            }
            payload.extend_from_slice(&column_payload);
            cursor += column_payload.len();
            if let Some(present) = present_payload {
                meta.insert("presentOffset".into(), json!(cursor));
                meta.insert("presentLength".into(), json!(present.len()));
                meta.insert("presentChecksum".into(), json!(checksum_bytes(&present)));
                payload.extend_from_slice(&present);
                cursor += present.len();
            }
            column_metas.push(Value::Object(meta));
        }
        let mut meta = Map::new();
        meta.insert("packedFilePath".into(), json!(table.path));
        meta.insert("dbName".into(), json!(table.db_name));
        meta.insert("rowCount".into(), json!(table.row_count));
        meta.insert("schemaVersion".into(), json!(table.schema_version));
        if let Some(v) = table.packed_version {
            meta.insert("packedFileVersion".into(), json!(v));
        }
        if let Some(g) = &table.guid {
            meta.insert("guid".into(), json!(g));
        }
        meta.insert("columns".into(), Value::Array(column_metas));
        table_metas.push(Value::Object(meta));
    }

    let chunk_checksums: Vec<u32> = block
        .checkpoints
        .iter()
        .enumerate()
        .map(|(i, start)| {
            let end = block.checkpoints.get(i + 1).map(|e| *e as usize).unwrap_or(block.bytes.len());
            checksum_bytes(&block.bytes[*start as usize..end])
        })
        .collect();
    let meta = json!({
        "payloadBytes": cursor,
        "pool": {
            "offset": 0,
            "length": block.bytes.len(),
            "count": block.count,
            "checkpointsOffset": block.bytes.len(),
            "checkpointsLength": checkpoint_bytes.len(),
            "checksum": checksum_bytes(&block.bytes),
            "checkpointsChecksum": checksum_bytes(&checkpoint_bytes),
            "chunkChecksums": chunk_checksums,
        },
        "tables": table_metas,
    });
    let table_count = tables.len();
    Ok(BuildOutput { meta_json: meta.to_string(), payload, skipped, table_count })
}
