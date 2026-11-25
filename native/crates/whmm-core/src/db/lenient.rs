//! The lenient table reader shared by the compat check, the global search and the feature input layer: rows are
//! parsed with the exact codec, but a table that fails part way keeps the cells read so far (the legacy reader did).
use super::{parse_field, read_preamble, CellValue, DbField, FieldType, Schema};
use crate::vanilla_db_cache::resolve_parsed_db_version;

/// A leniently parsed table.
#[derive(Debug, Clone)]
pub struct LenientTable<'s> {
    /// The preamble's packed version.
    pub version: Option<i32>,
    /// The schema fields of the selected version (never empty).
    pub fields: &'s [DbField],
    /// Complete rows.
    pub rows: Vec<Vec<CellValue>>,
    /// Cells of a trailing incomplete row.
    pub tail: Vec<CellValue>,
}

/// Parses rows with the exact codec. A table whose preamble fails, whose version has no schema or whose schema has no
/// fields is `None`.
pub fn parse_table_lenient<'s>(buf: &[u8], db_name: &str, schema: &'s Schema) -> Option<LenientTable<'s>> {
    let preamble = read_preamble(buf).ok()?;
    let version = resolve_parsed_db_version(preamble.version, schema.versions(db_name))?;
    if version.fields.is_empty() {
        return None;
    }
    let fields = version.fields.as_slice();
    let mut position = preamble.data_position();
    let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity((preamble.row_count.max(0) as usize).min(buf.len() / 4));
    let mut tail = Vec::new();
    'rows: for _ in 0..preamble.row_count {
        let mut cells = Vec::with_capacity(fields.len());
        for field in fields {
            match parse_field(buf, position, &field.field_type) {
                Ok((value, next)) => {
                    position = next;
                    cells.push(value);
                }
                Err(_) => {
                    tail = cells;
                    break 'rows;
                }
            }
        }
        rows.push(cells);
    }
    Some(LenientTable { version: preamble.version, fields, rows, tail })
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
