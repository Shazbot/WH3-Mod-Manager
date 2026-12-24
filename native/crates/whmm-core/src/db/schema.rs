use std::collections::HashMap;
use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::{err, DbError};

/// `SCHEMA_FIELD_TYPE`. `Unknown` keeps other games' types loadable; parsing a row of one fails
/// with `Unsupported DB field type X` like TypeScript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldType {
    Boolean,
    OptionalStringU8,
    StringU8,
    F32,
    I16,
    I32,
    I64,
    F64,
    ColourRGB,
    StringU16,
    Unknown(String),
}

impl FieldType {
    pub fn from_name(name: &str) -> Self {
        match name {
            "Boolean" => Self::Boolean,
            "OptionalStringU8" => Self::OptionalStringU8,
            "StringU8" => Self::StringU8,
            "F32" => Self::F32,
            "I16" => Self::I16,
            "I32" => Self::I32,
            "I64" => Self::I64,
            "F64" => Self::F64,
            "ColourRGB" => Self::ColourRGB,
            "StringU16" => Self::StringU16,
            other => Self::Unknown(other.to_string()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Boolean => "Boolean",
            Self::OptionalStringU8 => "OptionalStringU8",
            Self::StringU8 => "StringU8",
            Self::F32 => "F32",
            Self::I16 => "I16",
            Self::I32 => "I32",
            Self::I64 => "I64",
            Self::F64 => "F64",
            Self::ColourRGB => "ColourRGB",
            Self::StringU16 => "StringU16",
            Self::Unknown(name) => name,
        }
    }

    /// Mirrors the `minimumRowBytes` switch; `None` for unknown types (TypeScript sums to NaN).
    pub fn min_bytes(&self) -> Option<usize> {
        Some(match self {
            Self::Boolean | Self::OptionalStringU8 => 1,
            Self::StringU8 | Self::StringU16 | Self::I16 => 2,
            Self::I32 | Self::F32 | Self::ColourRGB => 4,
            Self::I64 | Self::F64 => 8,
            Self::Unknown(_) => return None,
        })
    }
}

impl<'de> Deserialize<'de> for FieldType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Ok(Self::from_name(&name))
    }
}

/// The parts of `DBField` the codec needs; unknown JSON fields are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DbField {
    pub name: String,
    pub field_type: FieldType,
    #[serde(default)]
    pub is_key: bool,
    /// `[table, field]` of the referenced key (the table name without the `_tables` suffix), when the field is a reference.
    #[serde(default)]
    pub is_reference: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DbVersion {
    pub version: i32,
    #[serde(default)]
    pub fields: Vec<DbField>,
}

impl DbVersion {
    pub fn from_json(json: &str) -> Result<Self, DbError> {
        serde_json::from_str(json).map_err(|e| DbError(format!("Invalid schema JSON: {e}")))
    }
}

/// Table name to versions sorted newest first (`orderByVersion`, stable), in JSON key order.
#[derive(Debug, Default)]
pub struct Schema {
    names: Vec<String>,
    tables: HashMap<String, Vec<DbVersion>>,
}

struct Definitions(Vec<(String, Vec<DbVersion>)>);

impl<'de> Deserialize<'de> for Definitions {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Definitions;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a map of table definitions")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Definitions, A::Error> {
                let mut out: Vec<(String, Vec<DbVersion>)> = Vec::new();
                let mut index: HashMap<String, usize> = HashMap::new();
                while let Some((name, versions)) = map.next_entry::<String, Vec<DbVersion>>()? {
                    // JSON.parse: a repeated key keeps its first position and the last value.
                    match index.get(&name) {
                        Some(&i) => out[i].1 = versions,
                        None => {
                            index.insert(name.clone(), out.len());
                            out.push((name, versions));
                        }
                    }
                }
                Ok(Definitions(out))
            }
        }
        d.deserialize_map(V)
    }
}

#[derive(Deserialize)]
struct Top {
    #[serde(default)]
    definitions: Option<Definitions>,
}

impl Schema {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, DbError> {
        let top: Top = serde_json::from_slice(bytes).map_err(|e| DbError(format!("Invalid schema JSON: {e}")))?;
        let mut schema = Schema::default();
        for (name, mut versions) in top.definitions.map(|d| d.0).unwrap_or_default() {
            versions.sort_by(|a, b| b.version.cmp(&a.version));
            schema.names.push(name.clone());
            schema.tables.insert(name, versions);
        }
        Ok(schema)
    }

    /// The bytes of a `schema_<game>.json.zst`.
    pub fn from_zst_bytes(compressed: &[u8]) -> Result<Self, DbError> {
        let json = zstd::stream::decode_all(compressed)
            .map_err(|e| DbError(format!("Failed to decompress schema: {e}")))?;
        Self::from_json_bytes(&json)
    }

    /// Reads `schema_<game>.json.zst` (zstd + JSON).
    pub fn load_zst(path: impl AsRef<std::path::Path>) -> Result<Self, DbError> {
        let path = path.as_ref();
        let compressed =
            std::fs::read(path).map_err(|e| DbError(format!("Failed to read schema {}: {e}", path.display())))?;
        let json = zstd::stream::decode_all(compressed.as_slice())
            .map_err(|e| DbError(format!("Failed to decompress schema {}: {e}", path.display())))?;
        Self::from_json_bytes(&json)
    }

    pub fn table_names(&self) -> &[String] {
        &self.names
    }

    pub fn versions(&self, table: &str) -> Option<&[DbVersion]> {
        self.tables.get(table).map(Vec::as_slice)
    }

    /// `loadPackedTable` selection: an exact match when the preamble carries a version, otherwise
    /// `resolveParsedDBVersion(undefined, versions)`, which is the first version 0 entry.
    pub fn select_version(&self, table: &str, preamble_version: Option<i32>) -> Option<&DbVersion> {
        let versions = self.versions(table)?;
        let wanted = preamble_version.unwrap_or(0);
        versions.iter().find(|v| v.version == wanted)
    }
}

/// Selection errors with the `loadPackedTable` messages (no `AutomationError` wrapper).
pub fn selection_error(schema: &Schema, table: &str, preamble_version: Option<i32>) -> DbError {
    let missing: Result<(), DbError> = match schema.versions(table) {
        None => err(format!("No bundled schema exists for table {table}")),
        Some(v) if v.is_empty() => err(format!("No bundled schema exists for table {table}")),
        Some(_) => Ok(()),
    };
    if let Err(e) = missing {
        return e;
    }
    DbError(match preamble_version {
        None => format!("No compatible unversioned schema exists for table {table}"),
        Some(v) => format!("No exact supported schema version {v} exists for table {table}"),
    })
}
