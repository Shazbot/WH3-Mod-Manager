//! How the TypeScript checks turn a parsed cell into text.
//!
//! The legacy `Field[]` of a cell holds `[length, string]` for `StringU8`, `[flag, length, string]` for a present
//! `OptionalStringU8` and `[flag]` for an absent one; the checks index into that array, which gives some odd results
//! that are reproduced here on purpose.
use whmm_core::db::{CellValue, FieldType};

use crate::js::{number_to_string, to_fixed};

fn units_to_string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `(fields[1]?.val != null && fields[1].val.toString()) || fields[0]?.val?.toString()`: the key text used by the
/// table collision check. A `StringU8` that is empty gives its length "0"; a present `OptionalStringU8` gives the
/// byte length of its string (its `fields[1]`), an absent one gives the flag "0".
pub fn collision_key_text(cell: &CellValue) -> String {
    match cell {
        CellValue::Boolean(b) => b.to_string(),
        CellValue::I16(n) => n.to_string(),
        CellValue::I32(n) => n.to_string(),
        CellValue::I64(n) => n.to_string(),
        CellValue::F32(n) => number_to_string(f64::from(*n)),
        CellValue::F64(n) => number_to_string(*n),
        CellValue::StringU16(units) => units_to_string(units),
        CellValue::StringU8(s) => {
            if s.is_empty() {
                "0".to_string()
            } else {
                s.clone()
            }
        }
        CellValue::OptionalStringU8(None) => "0".to_string(),
        CellValue::OptionalStringU8(Some(s)) => s.len().to_string(),
    }
}

fn is_number_type(t: &FieldType) -> bool {
    matches!(t, FieldType::I16 | FieldType::I32 | FieldType::I64 | FieldType::F32 | FieldType::F64)
}

fn is_integer_type(t: &FieldType) -> bool {
    matches!(t, FieldType::I16 | FieldType::I32 | FieldType::I64)
}

fn number_value(cell: &CellValue) -> Option<f64> {
    Some(match cell {
        CellValue::I16(n) => f64::from(*n),
        CellValue::I32(n) => f64::from(*n),
        CellValue::I64(n) => *n as f64,
        CellValue::F32(n) => f64::from(*n),
        CellValue::F64(n) => *n,
        _ => return None,
    })
}

/// `resolveKeyValue(field_type, fields)` (`src/packFileSerializer.ts`).
pub fn resolve_key_value(field_type: &FieldType, cell: &CellValue) -> String {
    if is_number_type(field_type) {
        // I64 prints its exact decimal string where the legacy parser went through `Number`.
        if let CellValue::I64(n) = cell {
            return n.to_string();
        }
        let value = number_value(cell).unwrap_or(0.0);
        return if is_integer_type(field_type) { to_fixed(value, 0) } else { to_fixed(value, 3) };
    }
    if matches!(field_type, FieldType::OptionalStringU8 | FieldType::StringU8) {
        return match cell {
            CellValue::StringU8(s) => s.clone(),
            CellValue::OptionalStringU8(Some(s)) => {
                if s.is_empty() {
                    "0".to_string()
                } else {
                    s.clone()
                }
            }
            _ => String::new(),
        };
    }
    // StringU16, Boolean, ColourRGB: `fields[0].val.toString()`.
    match cell {
        CellValue::Boolean(b) => b.to_string(),
        CellValue::I32(n) => n.to_string(),
        CellValue::StringU16(units) => units_to_string(units),
        other => collision_key_text(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collision_keys() {
        assert_eq!(collision_key_text(&CellValue::StringU8("abc".into())), "abc");
        assert_eq!(collision_key_text(&CellValue::StringU8(String::new())), "0");
        assert_eq!(collision_key_text(&CellValue::OptionalStringU8(None)), "0");
        assert_eq!(collision_key_text(&CellValue::OptionalStringU8(Some("hello".into()))), "5");
        assert_eq!(collision_key_text(&CellValue::OptionalStringU8(Some(String::new()))), "0");
        assert_eq!(collision_key_text(&CellValue::StringU16("x".encode_utf16().collect())), "x");
        assert_eq!(collision_key_text(&CellValue::F32(1.1)), "1.100000023841858");
        assert_eq!(collision_key_text(&CellValue::I32(-5)), "-5");
    }

    #[test]
    fn resolved_keys() {
        assert_eq!(resolve_key_value(&FieldType::I32, &CellValue::I32(42)), "42");
        assert_eq!(resolve_key_value(&FieldType::F32, &CellValue::F32(1.5)), "1.500");
        assert_eq!(resolve_key_value(&FieldType::I64, &CellValue::I64(i64::MAX)), "9223372036854775807");
        assert_eq!(resolve_key_value(&FieldType::StringU8, &CellValue::StringU8(String::new())), "");
        assert_eq!(resolve_key_value(&FieldType::StringU8, &CellValue::StringU8("k".into())), "k");
        assert_eq!(resolve_key_value(&FieldType::OptionalStringU8, &CellValue::OptionalStringU8(None)), "");
        assert_eq!(resolve_key_value(&FieldType::OptionalStringU8, &CellValue::OptionalStringU8(Some(String::new()))), "0");
        assert_eq!(resolve_key_value(&FieldType::Boolean, &CellValue::Boolean(1)), "1");
        assert_eq!(resolve_key_value(&FieldType::ColourRGB, &CellValue::I32(7)), "7");
    }
}
