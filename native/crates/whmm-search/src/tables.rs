//! Reading DB and loc tables of a pack the way `readPack` does (lenient: a table that fails part way keeps the cells it
//! read) and turning cells into the strings the search matches (`resolveSearchFieldValue`).
use whmm_compat::js::to_fixed;
use whmm_core::db::{parse_field, read_preamble, CellValue, DbField, FieldType, Schema};
use whmm_core::vanilla_db_cache::resolve_parsed_db_version;

use crate::units::encode;

/// A table root folder, table folder and the rest (`ParsedDBTablePath`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TablePath<'a> {
    pub folder: &'a str,
    pub name: &'a str,
    pub subname: &'a str,
}

const DB_ROOTS: [&str; 2] = ["db", "unusedtables"];

fn parse_in_roots(path: &str) -> Option<TablePath<'_>> {
    for folder in DB_ROOTS {
        let Some(rest) = path.strip_prefix(folder).and_then(|r| r.strip_prefix('\\')) else { continue };
        let separator = rest.find('\\')?;
        if separator < 1 {
            return None;
        }
        let (name, subname) = (&rest[..separator], &rest[separator + 1..]);
        if name.is_empty() || subname.is_empty() {
            return None;
        }
        return Some(TablePath { folder, name, subname });
    }
    None
}

/// Loc files are tables too; their own folder plays the part of the table folder (`parseLocPath`).
fn parse_loc_path(path: &str) -> Option<TablePath<'_>> {
    if !path.to_lowercase().ends_with(".loc") {
        return None;
    }
    let last = path.rfind('\\')?;
    if last < 1 {
        return None;
    }
    let previous = path[..last].rfind('\\');
    Some(TablePath {
        folder: previous.map_or("", |p| &path[..p]),
        name: &path[previous.map_or(0, |p| p + 1)..last],
        subname: &path[last + 1..],
    })
}

/// `parseDBTablePath`: table files the viewer can show, including the spare copy folders and loc files.
pub fn parse_db_table_path(path: &str) -> Option<TablePath<'_>> {
    parse_in_roots(path).or_else(|| parse_loc_path(path))
}

pub struct PackTable<'s> {
    pub fields: &'s [DbField],
    /// Complete rows.
    pub rows: Vec<Vec<CellValue>>,
    /// Cells of a trailing incomplete row; a search ignores it.
    pub tail_len: usize,
}

/// Rows with the exact codec. A table whose preamble fails, whose version has no schema, whose schema has no fields or
/// whose first cell fails has no cells (`schemaFields` was never set) and is `None`.
pub fn parse_pack_table<'s>(buf: &[u8], db_name: &str, schema: &'s Schema) -> Option<PackTable<'s>> {
    let preamble = read_preamble(buf).ok()?;
    let version = resolve_parsed_db_version(preamble.version, schema.versions(db_name))?;
    let fields = version.fields.as_slice();
    if fields.is_empty() {
        return None;
    }
    let mut position = preamble.data_position();
    let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity((preamble.row_count.max(0) as usize).min(buf.len() / 4));
    let mut tail_len = 0;
    'rows: for _ in 0..preamble.row_count {
        let mut cells = Vec::with_capacity(fields.len());
        for field in fields {
            match parse_field(buf, position, &field.field_type) {
                Ok((value, next)) => {
                    position = next;
                    cells.push(value);
                }
                Err(_) => {
                    tail_len = cells.len();
                    break 'rows;
                }
            }
        }
        rows.push(cells);
    }
    if rows.is_empty() && tail_len == 0 {
        return None;
    }
    Some(PackTable { fields, rows, tail_len })
}

/// The rows of a loc file as `readLoc` plus `getPackTableData` give them: `(key, text)`, complete rows only.
/// The header is checked the way `readLoc` does (marker bytes only, the version is not checked).
pub fn parse_loc_rows(buf: &[u8]) -> Vec<(Vec<u16>, Vec<u16>)> {
    let mut rows = Vec::new();
    if buf.len() < 14 || buf[0] != 0xff || buf[1] != 0xfe || buf[2..5] != *b"LOC" {
        return rows;
    }
    let count = i32::from_le_bytes([buf[10], buf[11], buf[12], buf[13]]);
    let mut position = 14;
    for _ in 0..count.max(0) {
        let mut cells = Vec::with_capacity(3);
        for field_type in [FieldType::StringU16, FieldType::StringU16, FieldType::Boolean] {
            match parse_field(buf, position, &field_type) {
                Ok((value, next)) => {
                    position = next;
                    cells.push(value);
                }
                Err(_) => return rows,
            }
        }
        let mut cells = cells.into_iter();
        if let (Some(CellValue::StringU16(key)), Some(CellValue::StringU16(text))) = (cells.next(), cells.next()) {
            rows.push((key, text));
        }
    }
    rows
}

/// `resolveSearchFieldValue`, with the JavaScript truthiness chains of the legacy `fields[]` shapes:
///
/// * numbers: `toFixed(0)` for integers, `toFixed(3)` for floats;
/// * `StringU8` / `OptionalStringU8`: `""` when the length (or presence flag) is 0, else
///   `fields[2] || fields[1] || fields[0]`, so a present but empty optional string reads as its flag, `"1"`;
/// * everything else (Boolean, StringU16, ColourRGB): `fields[1] || fields[0]`, so a false Boolean reads `"0"`.
pub fn resolve_search_field_value(field_type: &FieldType, cell: &CellValue) -> Vec<u16> {
    match (field_type, cell) {
        (FieldType::I16 | FieldType::I32 | FieldType::I64, CellValue::I16(v)) => encode(&v.to_string()),
        (FieldType::I16 | FieldType::I32 | FieldType::I64, CellValue::I32(v)) => encode(&v.to_string()),
        (FieldType::I16 | FieldType::I32 | FieldType::I64, CellValue::I64(v)) => encode(&v.to_string()),
        (FieldType::F32 | FieldType::F64, CellValue::F32(v)) => encode(&to_fixed(f64::from(*v), 3)),
        (FieldType::F32 | FieldType::F64, CellValue::F64(v)) => encode(&to_fixed(*v, 3)),
        (FieldType::StringU8 | FieldType::OptionalStringU8, CellValue::StringU8(s)) => encode(s),
        (FieldType::StringU8 | FieldType::OptionalStringU8, CellValue::OptionalStringU8(None)) => Vec::new(),
        (FieldType::StringU8 | FieldType::OptionalStringU8, CellValue::OptionalStringU8(Some(s))) => {
            if s.is_empty() {
                encode("1")
            } else {
                encode(s)
            }
        }
        (_, CellValue::StringU16(units)) => units.clone(),
        (_, CellValue::Boolean(v)) => encode(&v.to_string()),
        (_, CellValue::I16(v)) => encode(&v.to_string()),
        (_, CellValue::I32(v)) => encode(&v.to_string()),
        (_, CellValue::I64(v)) => encode(&v.to_string()),
        (_, CellValue::F32(v)) => encode(&to_fixed(f64::from(*v), 3)),
        (_, CellValue::F64(v)) => encode(&to_fixed(*v, 3)),
        (_, CellValue::StringU8(s)) => encode(s),
        (_, CellValue::OptionalStringU8(s)) => encode(s.as_deref().unwrap_or("")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::to_string;

    fn show(ft: FieldType, cell: CellValue) -> String {
        to_string(&resolve_search_field_value(&ft, &cell))
    }

    #[test]
    fn paths() {
        let p = parse_db_table_path("db\\units_tables\\data__").unwrap();
        assert_eq!((p.folder, p.name, p.subname), ("db", "units_tables", "data__"));
        let p = parse_db_table_path("unusedtables\\units_tables\\a\\b").unwrap();
        assert_eq!((p.folder, p.name, p.subname), ("unusedtables", "units_tables", "a\\b"));
        let p = parse_db_table_path("text\\db\\mymod.loc").unwrap();
        assert_eq!((p.folder, p.name, p.subname), ("text", "db", "mymod.loc"));
        let p = parse_db_table_path("a\\b\\c\\x.LOC").unwrap();
        assert_eq!((p.folder, p.name, p.subname), ("a\\b", "c", "x.LOC"));
        let p = parse_db_table_path("db\\x.loc").unwrap();
        assert_eq!((p.folder, p.name, p.subname), ("", "db", "x.loc"));
        assert!(parse_db_table_path("db\\units_tables").is_none());
        assert!(parse_db_table_path("db\\\\x").is_none());
        assert!(parse_db_table_path("script\\a.lua").is_none());
        assert!(parse_db_table_path("x.loc").is_none());
        assert!(parse_db_table_path("db\\units_tables\\").is_none());
    }

    #[test]
    fn numbers() {
        assert_eq!(show(FieldType::I32, CellValue::I32(-7)), "-7");
        assert_eq!(show(FieldType::I16, CellValue::I16(12)), "12");
        assert_eq!(show(FieldType::I64, CellValue::I64(9007199254740993)), "9007199254740993");
        assert_eq!(show(FieldType::F32, CellValue::F32(0.1)), "0.100");
        assert_eq!(show(FieldType::F32, CellValue::F32(2.5)), "2.500");
        assert_eq!(show(FieldType::F64, CellValue::F64(1.0005)), "1.000");
        assert_eq!(show(FieldType::F64, CellValue::F64(-0.0004)), "-0.000");
        assert_eq!(show(FieldType::F64, CellValue::F64(f64::NAN)), "NaN");
        assert_eq!(show(FieldType::F64, CellValue::F64(1e21)), "1e+21");
    }

    #[test]
    fn string_truthiness_chains() {
        assert_eq!(show(FieldType::StringU8, CellValue::StringU8("abc".into())), "abc");
        assert_eq!(show(FieldType::StringU8, CellValue::StringU8(String::new())), "");
        assert_eq!(show(FieldType::OptionalStringU8, CellValue::OptionalStringU8(None)), "");
        assert_eq!(show(FieldType::OptionalStringU8, CellValue::OptionalStringU8(Some("x".into()))), "x");
        // a present empty optional string falls through every falsy value to the flag itself
        assert_eq!(show(FieldType::OptionalStringU8, CellValue::OptionalStringU8(Some(String::new()))), "1");
    }

    #[test]
    fn generic_chain() {
        assert_eq!(show(FieldType::Boolean, CellValue::Boolean(0)), "0");
        assert_eq!(show(FieldType::Boolean, CellValue::Boolean(1)), "1");
        assert_eq!(show(FieldType::ColourRGB, CellValue::I32(0)), "0");
        assert_eq!(show(FieldType::ColourRGB, CellValue::I32(-65536)), "-65536");
        assert_eq!(show(FieldType::StringU16, CellValue::StringU16(vec![])), "");
        assert_eq!(resolve_search_field_value(&FieldType::StringU16, &CellValue::StringU16(vec![0xd800, 0x61])), vec![0xd800, 0x61]);
    }

    #[test]
    fn loc_rows_are_lenient_and_skip_the_partial_row() {
        let mut buf = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
        buf.extend(3i32.to_le_bytes());
        let string = |s: &str| {
            let mut out = (s.encode_utf16().count() as u16).to_le_bytes().to_vec();
            out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            out
        };
        buf.extend(string("k1"));
        buf.extend(string("v1"));
        buf.push(1);
        buf.extend(string("k2"));
        buf.extend(string("v2"));
        buf.push(0);
        // the third row is cut off inside the tooltip flag
        buf.extend(string("k3"));
        buf.extend(string("v3"));
        let rows = parse_loc_rows(&buf);
        assert_eq!(rows.len(), 2);
        assert_eq!(to_string(&rows[1].0), "k2");
        assert!(parse_loc_rows(&buf[..13]).is_empty());
        let mut bad = buf.clone();
        bad[0] = 0;
        assert!(parse_loc_rows(&bad).is_empty());
    }
}
