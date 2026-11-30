//! DB Clone numeric ID allocation.
use std::collections::{hash_map::RandomState, HashSet};
use std::hash::BuildHasher;

use whmm_core::db::{CellValue, FieldType};
use whmm_features::input::cell_text;

use crate::error::CommandError;

#[derive(Debug, Clone)]
pub struct DbCloneAllocatedId {
    pub value: String,
}

pub(crate) fn numeric_id_key(value: &str) -> &str {
    let integer = value.strip_suffix(".000").unwrap_or(value);
    if integer == "-0" {
        "0"
    } else {
        integer
    }
}

/// The collision keys of GUI-resolved values: values with lone surrogates cannot collide with a number.
pub(crate) fn occupied_keys<'a>(values: impl Iterator<Item = &'a [u16]>) -> HashSet<String> {
    values
        .filter_map(|value| String::from_utf16(value).ok())
        .map(|value| numeric_id_key(&value).to_owned())
        .collect()
}

/// One random unused value per field type, reserving each key in `occupied` (collision keys, see [`occupied_keys`]).
pub(crate) fn allocate_ids(
    table_name: &str,
    column_name: &str,
    field_types: &[FieldType],
    occupied: &mut HashSet<String>,
) -> Result<Vec<DbCloneAllocatedId>, CommandError> {
    let random = RandomState::new();
    let mut nonce = 0_u64;
    field_types
        .iter()
        .map(|field| {
            let name = field.name();
            let upper = match field {
                FieldType::I32 | FieldType::F32 => (1_u64 << 31) - 1,
                FieldType::I64 | FieldType::F64 => (1_u64 << 63) - 1,
                FieldType::Boolean => 256,
                FieldType::Unknown(_) => {
                    return Err(CommandError::invalid_args(format!(
                        "Invalid DB Clone {name} value"
                    )));
                }
                _ => (1_u64 << 15) - 1,
            };
            for _ in 0..1000 {
                let candidate = random.hash_one(nonce) % upper;
                nonce += 1;
                // Reserve the GUI-resolved key of the value that will decode from the saved cell.
                let (value, resolved) = match field {
                    FieldType::I64 => (candidate, cell_text(&CellValue::I64(candidate as i64))),
                    FieldType::F32 => {
                        let encoded = candidate as f32;
                        (encoded as u64, cell_text(&CellValue::F32(encoded)))
                    }
                    FieldType::F64 => {
                        let encoded = candidate as f64;
                        (encoded as u64, cell_text(&CellValue::F64(encoded)))
                    }
                    FieldType::ColourRGB => {
                        let decoded = i32::from_le_bytes((candidate as i32).to_be_bytes());
                        (candidate, decoded.to_string())
                    }
                    _ => (candidate, candidate.to_string()),
                };
                let collision_key = numeric_id_key(&resolved).to_owned();
                if occupied.insert(collision_key.clone()) {
                    return Ok(DbCloneAllocatedId {
                        value: value.to_string(),
                    });
                }
            }
            Err(CommandError::new(
                "PACK_DB_CLONE_ID_EXHAUSTED",
                format!(
                    "Could not generate unique numeric id for {}.{}",
                    table_name, column_name
                ),
            ))
        })
        .collect()
}
