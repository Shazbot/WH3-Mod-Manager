//! The viewer shape of an open pack (S4b-1): `PackViewData` as `getPackViewData` builds it, with the cells serialised
//! straight from the parsed table (no per-cell objects are built). The JSON has the keys and key order of the
//! TypeScript object, `schemaFields` (an `AmendedSchemaField[]`) and `tableSchema` (the schema's `DBVersion`) included.
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use whmm_core::db::{CellValue, DbVersion, FieldType, ParsedTable};
use whmm_features::input::cell_text;
use crate::error::CommandError;

// ---------------------------------------------------------------------------------------------------------------
// Schema with raw JSON

/// A JSON value that keeps what `JSON.parse` + `JSON.stringify` would: first position and last value of a repeated
/// key, array-index keys first in ascending order.
enum J {
    Null,
    Bool(bool),
    Num(serde_json::Number),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl<'de> Deserialize<'de> for J {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = J;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_unit<E>(self) -> Result<J, E> {
                Ok(J::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<J, E> {
                Ok(J::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<J, E> {
                Ok(J::Num(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<J, E> {
                Ok(J::Num(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<J, E> {
                Ok(J::Num(serde_json::Number::from_f64(v).unwrap_or_else(|| 0.into())))
            }
            fn visit_str<E>(self, v: &str) -> Result<J, E> {
                Ok(J::Str(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<J, E> {
                Ok(J::Str(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<J, A::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element()? {
                    out.push(item);
                }
                Ok(J::Arr(out))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<J, A::Error> {
                let mut out: Vec<(String, J)> = Vec::new();
                let mut index: HashMap<String, usize> = HashMap::new();
                while let Some((key, value)) = map.next_entry::<String, J>()? {
                    match index.get(&key) {
                        Some(&i) => out[i].1 = value,
                        None => {
                            index.insert(key.clone(), out.len());
                            out.push((key, value));
                        }
                    }
                }
                Ok(J::Obj(out))
            }
        }
        d.deserialize_any(V)
    }
}

/// A canonical array index (`"0"`, `"17"`, not `"01"`, below 2^32 - 1), which JS objects list first in ascending order.
fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u64>().ok().filter(|n| *n < u64::from(u32::MAX)).map(|n| n as u32)
}

fn write_j(value: &J, out: &mut String) {
    match value {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(&n.to_string()),
        J::Str(s) => out.push_str(&serde_json::to_string(s).expect("string")),
        J::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_j(item, out);
            }
            out.push(']');
        }
        J::Obj(entries) => {
            let mut ordered: Vec<&(String, J)> = entries.iter().collect();
            // Stable: the keys that are not array indices keep their insertion order.
            ordered.sort_by_key(|(k, _)| match array_index(k) {
                Some(n) => (0u8, n),
                None => (1u8, 0),
            });
            out.push('{');
            for (i, (key, item)) in ordered.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).expect("key"));
                out.push(':');
                write_j(item, out);
            }
            out.push('}');
        }
    }
}

/// `processSchemaForGame`'s one mutation of the loaded schema: `is_reference[0]` becomes `<table>_tables`.
fn append_tables_suffix(version: &mut J) {
    let J::Obj(entries) = version else { return };
    for (key, value) in entries.iter_mut() {
        if key != "fields" {
            continue;
        }
        let J::Arr(fields) = value else { continue };
        for field in fields {
            let J::Obj(field_entries) = field else { continue };
            for (field_key, field_value) in field_entries.iter_mut() {
                if field_key != "is_reference" {
                    continue;
                }
                if let J::Arr(reference) = field_value {
                    if let Some(first) = reference.first_mut() {
                        let text = match first {
                            J::Str(s) => s.clone(),
                            J::Num(n) => n.to_string(),
                            J::Bool(b) => b.to_string(),
                            _ => String::new(),
                        };
                        *first = J::Str(format!("{text}_tables"));
                    }
                }
            }
        }
    }
}

/// One schema version: what the parser needs, and the version's JSON the way TypeScript hands it to the viewer.
pub(crate) struct ViewVersion {
    pub db: DbVersion,
    raw: Box<RawValue>,
    json: OnceLock<Arc<str>>,
    localised: OnceLock<Result<Localised, String>>,
}

/// `localised_fields[].name` and `localised_key_order` of a version, parsed from its raw JSON on first use.
#[derive(Default)]
struct Localised {
    field_names: Vec<String>,
    key_order: Vec<usize>,
}

#[derive(Deserialize)]
struct LocalisedRaw {
    #[serde(default)]
    localised_fields: Option<Vec<LocalisedFieldRaw>>,
    #[serde(default)]
    localised_key_order: Option<Vec<usize>>,
}

#[derive(Deserialize)]
struct LocalisedFieldRaw {
    name: String,
}

impl ViewVersion {
    pub(crate) fn new(db: DbVersion, raw: Box<RawValue>) -> Self {
        Self { db, raw, json: OnceLock::new(), localised: OnceLock::new() }
    }

    fn localised(&self) -> Result<&Localised, CommandError> {
        self.localised
            .get_or_init(|| {
                serde_json::from_str::<LocalisedRaw>(self.raw.get())
                    .map(|raw| Localised {
                        field_names: raw.localised_fields.unwrap_or_default().into_iter().map(|field| field.name).collect(),
                        key_order: raw.localised_key_order.unwrap_or_default(),
                    })
                    .map_err(|error| error.to_string())
            })
            .as_ref()
            .map_err(|error| CommandError::invalid_args(format!("Invalid localisation data in the schema: {error}")))
    }

    /// `localised_fields[].name` in order. An error when the version's localisation entries do not parse.
    pub(crate) fn localised_field_names(&self) -> Result<&[String], CommandError> {
        Ok(&self.localised()?.field_names)
    }

    /// `localised_key_order`: the column indexes that make up the localisation key. An error when the version's
    /// localisation entries do not parse.
    pub(crate) fn localised_key_order(&self) -> Result<&[usize], CommandError> {
        Ok(&self.localised()?.key_order)
    }

    /// The `tableSchema` JSON text.
    pub(crate) fn json(&self) -> Arc<str> {
        self.json
            .get_or_init(|| {
                let mut out = String::new();
                match serde_json::from_str::<J>(self.raw.get()) {
                    Ok(mut value) => {
                        append_tables_suffix(&mut value);
                        write_j(&value, &mut out);
                    }
                    Err(_) => out.push_str(self.raw.get()),
                }
                Arc::from(out)
            })
            .clone()
    }
}

/// The bundled schema with the raw JSON of every version, sorted like `DBNameToDBVersions` (newest first, stable).
#[derive(Default)]
pub(crate) struct ViewSchema {
    pub tables: HashMap<String, Vec<ViewVersion>>,
    /// Table names in JSON key order (`Object.keys`): a repeated key keeps its first position.
    pub table_names: Vec<String>,
    refs: OnceLock<crate::db_clone::refs::SchemaRefs>,
    /// Monotonic identity so a dropped schema's address can never be reused as a parsed-table cache key.
    pub revision: u64,
}

static NEXT_SCHEMA_REVISION: AtomicU64 = AtomicU64::new(1);

/// The `definitions` object in JSON key order; a repeated key keeps its first position and its last value, like
/// `JSON.parse` (the same rule as `whmm_core::db::schema`).
#[derive(Default)]
struct RawDefinitions(Vec<(String, Vec<Box<RawValue>>)>);

impl<'de> Deserialize<'de> for RawDefinitions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = RawDefinitions;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a map of table definitions")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<RawDefinitions, A::Error> {
                let mut out: Vec<(String, Vec<Box<RawValue>>)> = Vec::new();
                let mut index: HashMap<String, usize> = HashMap::new();
                while let Some((name, versions)) = map.next_entry::<String, Vec<Box<RawValue>>>()? {
                    match index.get(&name) {
                        Some(&i) => out[i].1 = versions,
                        None => {
                            index.insert(name.clone(), out.len());
                            out.push((name, versions));
                        }
                    }
                }
                Ok(RawDefinitions(out))
            }
        }
        deserializer.deserialize_map(Visit)
    }
}

#[derive(Deserialize)]
struct RawTop {
    #[serde(default)]
    definitions: RawDefinitions,
}

impl ViewSchema {
    pub(crate) fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let top: RawTop = serde_json::from_slice(bytes).map_err(|e| format!("Invalid schema JSON: {e}"))?;
        let mut tables = HashMap::new();
        let mut table_names = Vec::new();
        for (name, raws) in top.definitions.0 {
            let mut versions: Vec<ViewVersion> = raws
                .into_iter()
                .filter_map(|raw| {
                    let db = DbVersion::from_json(raw.get()).ok()?;
                    Some(ViewVersion::new(db, raw))
                })
                .collect();
            versions.sort_by(|a, b| b.db.version.cmp(&a.db.version));
            table_names.push(name.clone());
            tables.insert(name, versions);
        }
        Ok(Self { tables, table_names, refs: OnceLock::new(), revision: NEXT_SCHEMA_REVISION.fetch_add(1, Ordering::Relaxed) })
    }

    /// The ordered reference graph, built on first use (opening a pack view does not build it).
    pub(crate) fn refs(&self) -> &crate::db_clone::refs::SchemaRefs {
        self.refs.get_or_init(|| crate::db_clone::refs::SchemaRefs::build(self))
    }
}

/// `resolveParsedDBVersion`: the version the table was parsed with (an exact match, else version 0), as an index.
pub(crate) fn parse_version_index(versions: &[ViewVersion], packed: Option<i32>) -> Option<usize> {
    let index = packed
        .and_then(|v| versions.iter().position(|c| c.db.version == v))
        .or_else(|| versions.iter().position(|c| c.db.version == 0))?;
    if packed.is_some_and(|v| versions[index].db.version < v) {
        return None;
    }
    Some(index)
}

/// `getDBVersionByTableName`: the version the viewer shows the table with (an exact match, else version 0, else the
/// newest); a version newer than the schema's is none.
pub(crate) fn view_version_index(versions: &[ViewVersion], packed: Option<i32>) -> Option<usize> {
    let index = packed
        .and_then(|v| versions.iter().position(|c| c.db.version == v))
        .or_else(|| versions.iter().position(|c| c.db.version == 0))
        .or(if versions.is_empty() { None } else { Some(0) })?;
    if packed.is_some_and(|v| versions[index].db.version < v) {
        return None;
    }
    Some(index)
}

/// `LocVersion` of `src/packFileTypes.ts` as JSON.
pub(crate) const LOC_VERSION_JSON: &str = concat!(
    r#"{"version":1,"fields":["#,
    r#"{"name":"key","field_type":"StringU16","default_value":"","is_key":true,"is_filename":false,"is_reference":[],"description":"","ca_order":0,"is_bitwise":0,"enum_values":{}},"#,
    r#"{"name":"text","field_type":"StringU16","default_value":"","is_key":true,"is_filename":false,"is_reference":[],"description":"","ca_order":0,"is_bitwise":0,"enum_values":{}},"#,
    r#"{"name":"tooltip","field_type":"Boolean","default_value":"false","is_key":true,"is_filename":false,"is_reference":[],"description":"","ca_order":0,"is_bitwise":0,"enum_values":{}}"#,
    r#"]}"#
);

// ---------------------------------------------------------------------------------------------------------------
// Parsed tables

/// One table file read from a pack: the decompressed payload and what the GUI parse made of it.
pub(crate) struct TableData {
    pub buf: Vec<u8>,
    /// The rows read completely (none when the preamble or the schema version was unusable).
    pub table: Option<ParsedTable>,
    /// Preamble `version` / `guid` / bytes (`readDbTablePreamble`).
    pub version: Option<i32>,
    pub guid: Option<String>,
    pub preamble: Option<Vec<u8>>,
    /// Index of the schema version the rows were parsed with.
    pub parse_version: Option<usize>,
    /// Why the table is not complete; the table is then served read only.
    pub error: Option<String>,
}

impl TableData {
    /// A rough byte estimate for the cache cap.
    pub(crate) fn cost(&self) -> usize {
        let cells: usize = self.table.as_ref().map_or(0, |t| t.rows.iter().map(Vec::len).sum());
        self.buf.len() + cells * 72
    }
}

/// A column of the table as shown: the schema field (`name`, `field_type`, `is_key`).
pub(crate) struct Column {
    pub name: String,
    pub ty: FieldType,
    pub is_key: bool,
}

pub(crate) enum Rows {
    Empty,
    Parsed(Arc<TableData>),
    /// Rows rebuilt from the vanilla DB cache (no source bytes).
    Typed(Vec<Vec<CellValue>>),
}

/// `schemaFields`: the amended cells, row after row.
pub(crate) struct CellsView {
    pub cols: Arc<[Column]>,
    pub rows: Rows,
    pub tsv_export: bool,
}

// ---------------------------------------------------------------------------------------------------------------
// Serialisation

/// `Serialize` for a JS string that may hold lone surrogates: those become `\udXXX` escapes like `JSON.stringify`.
pub(crate) struct JsText<'a>(pub &'a [u16]);

impl Serialize for JsText<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match String::from_utf16(self.0) {
            Ok(text) => s.serialize_str(&text),
            Err(_) => {
                let mut out = String::with_capacity(self.0.len() + 2);
                out.push('"');
                for unit in char::decode_utf16(self.0.iter().copied()) {
                    match unit {
                        Ok(c) => {
                            let quoted = serde_json::to_string(&c.to_string()).expect("char");
                            out.push_str(&quoted[1..quoted.len() - 1]);
                        }
                        Err(e) => out.push_str(&format!("\\u{:04x}", e.unpaired_surrogate())),
                    }
                }
                out.push('"');
                match RawValue::from_string(out) {
                    Ok(raw) => raw.serialize(s),
                    Err(e) => Err(serde::ser::Error::custom(e)),
                }
            }
        }
    }
}

/// Owned JS UTF-16 text for command results that may contain unpaired surrogates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JsTextOwned(pub Vec<u16>);

impl Serialize for JsTextOwned {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        JsText(&self.0).serialize(s)
    }
}

impl<'de> Deserialize<'de> for JsTextOwned {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        let raw = Box::<RawValue>::deserialize(deserializer)?;
        if let Ok(text) = serde_json::from_str::<String>(raw.get()) {
            return Ok(Self(text.encode_utf16().collect()));
        }

        // RawValue has already validated the JSON syntax. Decode each Unicode escape as its original
        // code unit because a JavaScript string can contain a surrogate without its partner.
        let source = raw.get().strip_prefix('"').and_then(|s| s.strip_suffix('"')).ok_or_else(|| D::Error::custom("Expected a string"))?;
        let mut units = Vec::with_capacity(source.len());
        let mut chars = source.chars();
        while let Some(ch) = chars.next() {
            let ch = if ch == '\\' {
                match chars.next() {
                    Some('u') => {
                        let mut unit = 0_u16;
                        for _ in 0..4 {
                            let digit = chars.next().and_then(|digit| digit.to_digit(16)).ok_or_else(|| D::Error::custom("Invalid Unicode escape"))?;
                            unit = (unit << 4) | digit as u16;
                        }
                        units.push(unit);
                        continue;
                    }
                    Some('b') => '\u{08}',
                    Some('f') => '\u{0c}',
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some('t') => '\t',
                    Some(ch @ ('"' | '\\' | '/')) => ch,
                    _ => return Err(D::Error::custom("Invalid string escape")),
                }
            } else {
                ch
            };
            units.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
        }
        Ok(Self(units))
    }
}

#[cfg(test)]
#[test]
fn js_text_reads_unpaired_surrogates_and_standard_escapes() {
    let original = r#""é\uD800\n\\\uDC00🚀""#;
    let decoded: JsTextOwned = serde_json::from_str(original).unwrap();
    assert_eq!(decoded.0, [0x00e9, 0xd800, 10, 92, 0xdc00, 0xd83d, 0xde80]);
    assert!(serde_json::from_str::<JsTextOwned>("null").is_err());
}

struct TypedVal<'a> {
    ty: &'static str,
    val: Val<'a>,
}

enum Val<'a> {
    Int(i64),
    Float(f64),
    Text(&'a str),
    Units(&'a [u16]),
}

impl Serialize for TypedVal<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("type", self.ty)?;
        match &self.val {
            Val::Int(v) => map.serialize_entry("val", v)?,
            Val::Float(v) => map.serialize_entry("val", v)?,
            Val::Text(v) => map.serialize_entry("val", v)?,
            Val::Units(v) => map.serialize_entry("val", &JsText(v))?,
        }
        map.end()
    }
}

/// The `Field[]` of one cell, as `parseTypeBuffer` (GUI mode) or `buildStringCellFields` / `buildNumericCellFields`
/// make it. `raw` is the source buffer and the cell's start in it, when there is one: it holds the string length and
/// the optional flag exactly as stored.
struct FieldsSer<'a> {
    value: &'a CellValue,
    raw: Option<(&'a [u8], usize)>,
    tsv_export: bool,
}

fn float_val<'a>(value: f64, tsv_export: bool) -> Val<'a> {
    if tsv_export && !value.is_finite() {
        Val::Text(if value.is_nan() { "NaN".into() } else if value.is_sign_negative() { "-Infinity".into() } else { "Infinity".into() })
    } else {
        Val::Float(value)
    }
}

impl FieldsSer<'_> {
    fn u8_length(&self, at: usize, text: &str) -> i64 {
        match self.raw {
            Some((buf, _)) => i64::from(u16::from_le_bytes([buf[at], buf[at + 1]])),
            None => text.len() as i64,
        }
    }
}

impl Serialize for FieldsSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let one = |s: S, ty: &'static str, val: Val| -> Result<S::Ok, S::Error> {
            let mut seq = s.serialize_seq(Some(1))?;
            seq.serialize_element(&TypedVal { ty, val })?;
            seq.end()
        };
        match self.value {
            CellValue::Boolean(v) => one(s, "UInt8", Val::Int(i64::from(*v))),
            CellValue::I16(v) => one(s, "I16", Val::Int(i64::from(*v))),
            CellValue::I32(v) => one(s, "I32", Val::Int(i64::from(*v))),
            CellValue::I64(v) => one(s, "I64", Val::Int(*v)),
            CellValue::F32(v) => one(s, "F32", float_val(f64::from(*v), self.tsv_export)),
            CellValue::F64(v) => one(s, "F64", float_val(*v, self.tsv_export)),
            CellValue::StringU16(units) => one(s, "String", Val::Units(units)),
            CellValue::StringU8(text) => {
                let length = self.u8_length(self.raw.map_or(0, |(_, at)| at), text);
                let mut seq = s.serialize_seq(Some(2))?;
                seq.serialize_element(&TypedVal { ty: "Int16", val: Val::Int(length) })?;
                seq.serialize_element(&TypedVal { ty: "String", val: Val::Text(text) })?;
                seq.end()
            }
            CellValue::OptionalStringU8(None) => {
                let flag = self.raw.map_or(0, |(buf, at)| i64::from(buf[at]));
                one(s, "Int8", Val::Int(flag))
            }
            CellValue::OptionalStringU8(Some(text)) => {
                let length = self.u8_length(self.raw.map_or(0, |(_, at)| at + 1), text);
                let mut seq = s.serialize_seq(Some(3))?;
                seq.serialize_element(&TypedVal { ty: "Int8", val: Val::Int(1) })?;
                seq.serialize_element(&TypedVal { ty: "Int16", val: Val::Int(length) })?;
                seq.serialize_element(&TypedVal { ty: "String", val: Val::Text(text) })?;
                seq.end()
            }
        }
    }
}

/// `resolveKeyValue` of a cell.
pub(crate) enum Resolved<'a> {
    Text(String),
    Units(&'a [u16]),
}

pub(crate) fn resolved_key_value<'a>(value: &'a CellValue, raw: Option<(&[u8], usize)>) -> Resolved<'a> {
    match value {
        CellValue::StringU16(units) => Resolved::Units(units),
        // A flag above 1 (kept raw by the GUI parse) resolves to the flag itself.
        CellValue::OptionalStringU8(None) => match raw {
            Some((buf, at)) if buf[at] > 1 => Resolved::Text(buf[at].to_string()),
            _ => Resolved::Text(String::new()),
        },
        other => Resolved::Text(cell_text(other)),
    }
}

struct CellSer<'a> {
    col: &'a Column,
    value: &'a CellValue,
    raw: Option<(&'a [u8], usize)>,
    tsv_export: bool,
}

impl Serialize for CellSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(if self.col.is_key { 5 } else { 4 }))?;
        map.serialize_entry("name", &self.col.name)?;
        match resolved_key_value(self.value, self.raw) {
            Resolved::Text(text) => map.serialize_entry("resolvedKeyValue", &text)?,
            Resolved::Units(units) => map.serialize_entry("resolvedKeyValue", &JsText(units))?,
        }
        map.serialize_entry("type", self.col.ty.name())?;
        map.serialize_entry("fields", &FieldsSer { value: self.value, raw: self.raw, tsv_export: self.tsv_export })?;
        if self.col.is_key {
            map.serialize_entry("isKey", &true)?;
        }
        map.end()
    }
}

impl CellsView {
    fn row_count(&self) -> usize {
        match &self.rows {
            Rows::Empty => 0,
            Rows::Parsed(data) => data.table.as_ref().map_or(0, |t| t.rows.len()),
            Rows::Typed(rows) => rows.len(),
        }
    }
}

impl Serialize for CellsView {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.row_count() * self.cols.len()))?;
        match &self.rows {
            Rows::Empty => {}
            Rows::Parsed(data) => {
                if let Some(table) = &data.table {
                    for row in &table.rows {
                        for (col, cell) in self.cols.iter().zip(row) {
                            seq.serialize_element(&CellSer {
                                col,
                                value: &cell.value,
                                raw: Some((&data.buf, cell.range.start)),
                                tsv_export: self.tsv_export,
                            })?;
                        }
                    }
                }
            }
            Rows::Typed(rows) => {
                for row in rows {
                    for (col, value) in self.cols.iter().zip(row) {
                        seq.serialize_element(&CellSer { col, value, raw: None, tsv_export: self.tsv_export })?;
                    }
                }
            }
        }
        seq.end()
    }
}

/// The table schema as raw JSON text.
pub(crate) struct RawText(pub Arc<str>);

impl Serialize for RawText {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match serde_json::from_str::<&RawValue>(&self.0) {
            Ok(raw) => raw.serialize(s),
            Err(e) => Err(serde::ser::Error::custom(e)),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The view types

/// TypeScript `AmendedSchemaField`; documents the shape of `schemaFields` (serialised from the parsed table).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct AmendedSchemaField {
    pub name: String,
    pub resolved_key_value: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub fields: Vec<ViewField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_key: Option<bool>,
}

/// TypeScript `Field`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[allow(dead_code)]
pub struct ViewField {
    #[serde(rename = "type")]
    pub kind: String,
    /// A number, or a string for the string types. `NaN` and the infinities are `null` (JSON has no such numbers).
    pub val: Option<ViewFieldValue>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(untagged)]
#[allow(dead_code)]
pub enum ViewFieldValue {
    Number(f64),
    Text(String),
}

/// TypeScript `DBVersion` (the schema's own JSON; unlisted fields are passed through).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[allow(dead_code)]
pub struct DbVersionView {
    pub version: i32,
    pub fields: Vec<DbFieldView>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[allow(dead_code)]
pub struct DbFieldView {
    pub name: String,
    pub field_type: String,
    pub is_key: bool,
    pub default_value: String,
    pub is_filename: bool,
    pub is_reference: Option<Vec<String>>,
    pub description: String,
    pub ca_order: f64,
    pub is_bitwise: f64,
}

/// A `PackedFile` as the viewer receives it. Key order is the TypeScript object's: the index fields, then (for a table
/// parsed from the pack) `guid`, `version`, `dbPreamble`, then `schemaFields` and `tableSchema`.
#[derive(Serialize, specta::Type)]
pub struct PackedFileView {
    pub name: String,
    pub file_size: u32,
    /// A JSON number (JavaScript's `Number`; packs stay far below 2^53 bytes).
    #[specta(type = f64)]
    pub start_pos: u64,
    pub is_compressed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name_hash: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    /// The preamble bytes as a number array (TypeScript has a `Buffer`, which structured clone turns into a typed array).
    #[serde(rename = "dbPreamble", skip_serializing_if = "Option::is_none")]
    pub db_preamble: Option<Vec<u8>>,
    #[serde(rename = "schemaFields")]
    #[specta(type = Vec<AmendedSchemaField>)]
    pub schema_fields: CellsView,
    #[serde(rename = "tableSchema")]
    #[specta(type = DbVersionView)]
    pub table_schema: RawText,
    /// New. Set when the table could not be read completely: why reading stopped. The rows listed are those read
    /// before that point; the file must not be edited from this view.
    #[serde(rename = "parseError", skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    /// New. `true` exactly when `parseError` is set.
    #[serde(rename = "readOnly", skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

/// The same file served from the vanilla DB cache: `fillPackedFileFromVanillaCache` sets `version` and `guid` after
/// the schema fields, and no `dbPreamble`.
#[derive(Serialize)]
pub(crate) struct VanillaPackedFileView {
    pub name: String,
    pub file_size: u32,
    pub start_pos: u64,
    pub is_compressed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name_hash: Option<u32>,
    #[serde(rename = "schemaFields")]
    pub schema_fields: CellsView,
    #[serde(rename = "tableSchema")]
    pub table_schema: RawText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
}

pub(crate) enum PackedFileEntry {
    Pack(PackedFileView),
    Vanilla(VanillaPackedFileView),
}

impl Serialize for PackedFileEntry {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            PackedFileEntry::Pack(view) => view.serialize(s),
            PackedFileEntry::Vanilla(view) => view.serialize(s),
        }
    }
}

/// The packed files keyed by name, in insertion order (first insertion position, last value).
pub(crate) struct PackedFilesMap(pub Vec<(String, PackedFileEntry)>);

impl Serialize for PackedFilesMap {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (name, entry) in &self.0 {
            map.serialize_entry(name, entry)?;
        }
        map.end()
    }
}

/// TypeScript `PackViewData`.
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackViewData {
    pub pack_name: String,
    pub pack_path: String,
    pub tables: Vec<String>,
    #[specta(type = HashMap<String, PackedFileView>)]
    pub(crate) packed_files: PackedFilesMap,
}

/// The `pack_view` result: `PackViewData` as JSON text (serialised on the worker thread), or `null` where TypeScript's
/// `getPackViewData` returns `undefined` (a selected file has no schema for the viewer).
#[derive(specta::Type)]
#[specta(type = Option<PackViewData>)]
pub struct PackViewJson(pub Box<RawValue>);

impl Serialize for PackViewJson {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}
