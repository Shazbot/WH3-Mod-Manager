//! Packs with DB tables of the bundled schema and loc files, for the tests.
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use serde_json::Value as J;
use whmm_automation::tables::bundled_schema;
use whmm_core::db::{encode_db_table, encode_loc_table, CellValue, DbHeader, FieldType};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

pub type Entry = (String, Vec<u8>);

fn cell(field_type: &FieldType, value: &J) -> CellValue {
    let text = value.as_str().unwrap_or_default().to_string();
    let number = value.as_i64().unwrap_or_default();
    match field_type {
        FieldType::Boolean => CellValue::Boolean(u8::from(value.as_bool().unwrap_or_default())),
        FieldType::I16 => CellValue::I16(number as i16),
        FieldType::I64 => CellValue::I64(number),
        FieldType::F32 => CellValue::F32(value.as_f64().unwrap_or_default() as f32),
        FieldType::F64 => CellValue::F64(value.as_f64().unwrap_or_default()),
        FieldType::StringU8 => CellValue::StringU8(text),
        FieldType::OptionalStringU8 => {
            CellValue::OptionalStringU8(Some(text).filter(|text| !text.is_empty()))
        }
        FieldType::StringU16 => CellValue::StringU16(text.encode_utf16().collect()),
        _ => CellValue::I32(number as i32),
    }
}

/// `db\<table>_tables\<file>` of the newest schema version; a column a row does not name is empty or zero.
pub fn db_file(table: &str, file: &str, rows: &[J]) -> Entry {
    let name = format!("{table}_tables");
    let versions = bundled_schema()
        .versions(&name)
        .unwrap_or_else(|| panic!("no table {name}"));
    let version = versions.iter().max_by_key(|v| v.version).unwrap();
    for row in rows {
        for column in row.as_object().unwrap().keys() {
            assert!(
                version.fields.iter().any(|field| &field.name == column),
                "{name} has no column {column}"
            );
        }
    }
    let cells: Vec<Vec<CellValue>> = rows
        .iter()
        .map(|row| {
            version
                .fields
                .iter()
                .map(|field| cell(&field.field_type, &row[field.name.as_str()]))
                .collect()
        })
        .collect();
    let header = DbHeader {
        version: Some(version.version),
        ..DbHeader::default()
    };
    (
        format!("db\\{name}\\{file}"),
        encode_db_table(&header, version, &cells).unwrap(),
    )
}

pub fn db(table: &str, rows: &[J]) -> Entry {
    db_file(table, "data", rows)
}

pub fn loc(entries: &[(&str, &str)]) -> Entry {
    let string = |text: &str| CellValue::StringU16(text.encode_utf16().collect());
    let rows: Vec<Vec<CellValue>> = entries
        .iter()
        .map(|(key, text)| vec![string(key), string(text), CellValue::Boolean(0)])
        .collect();
    ("text\\names.loc".into(), encode_loc_table(&rows).unwrap())
}

pub fn file(name: &str, content: &[u8]) -> Entry {
    (name.to_string(), content.to_vec())
}

pub fn write_pack(path: &str, entries: &[Entry]) {
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [0xff, 0xff, 0xff, 0x7f],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    let entries: Vec<PackWriteEntry> = entries
        .iter()
        .map(|(name, bytes)| PackWriteEntry::buffer(name.as_str(), bytes.clone(), false))
        .collect();
    write_raw_pack(path, &entries, &metadata).unwrap();
}
