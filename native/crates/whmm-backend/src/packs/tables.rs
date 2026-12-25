//! Reading DB and loc table files of an open pack.

use std::sync::Arc;

use whmm_core::db::{parse_db_table_gui_partial, parse_loc_table_gui_partial, read_preamble, DbError, FieldType};

use crate::pack_view::{parse_version_index, Column, TableData, ViewSchema};
use super::registry::OpenPack;

// ---------------------------------------------------------------------------------------------------------------
// Reading table files

fn msg(e: DbError) -> String {
    e.0
}

/// What `readDBPackedFiles` makes of one table file, keeping a partial table's rows.
pub(crate) fn read_db_table(
    pack: &OpenPack,
    index: usize,
    db_name: &str,
    schema: &ViewSchema,
) -> TableData {
    match pack.payload(index) {
        Ok(buf) => read_db_table_bytes(buf, db_name, schema),
        Err(error) => TableData {
            buf: Vec::new(),
            table: None,
            version: None,
            guid: None,
            preamble: None,
            parse_version: None,
            error: Some(error),
        },
    }
}

pub(super) fn read_db_table_bytes(buf: Vec<u8>, db_name: &str, schema: &ViewSchema) -> TableData {
    let mut data = TableData {
        buf,
        table: None,
        version: None,
        guid: None,
        preamble: None,
        parse_version: None,
        error: None,
    };
    let preamble = match read_preamble(&data.buf) {
        Ok(preamble) => preamble,
        Err(e) => {
            data.error = Some(msg(e));
            return data;
        }
    };
    data.version = preamble.version;
    data.guid = preamble.guid.clone();
    data.preamble = Some(data.buf[..preamble.bytes_len].to_vec());
    let versions = schema.tables.get(db_name).map(Vec::as_slice).unwrap_or(&[]);
    let Some(chosen) = parse_version_index(versions, preamble.version) else {
        data.error = Some(match preamble.version {
            Some(v) => format!("No supported schema version {v} exists for table {db_name}"),
            None => format!("No compatible unversioned schema exists for table {db_name}"),
        });
        return data;
    };
    data.parse_version = Some(chosen);
    match parse_db_table_gui_partial(&data.buf, &versions[chosen].db) {
        Ok(partial) => {
            data.table = Some(partial.table);
            data.error = partial.error.map(msg);
        }
        Err(e) => data.error = Some(msg(e)),
    }
    data
}

pub(crate) fn read_loc_table(pack: &OpenPack, index: usize) -> TableData {
    match pack.payload(index) {
        Ok(buf) => read_loc_table_bytes(buf),
        Err(error) => TableData {
            buf: Vec::new(),
            table: None,
            version: None,
            guid: None,
            preamble: None,
            parse_version: None,
            error: Some(error),
        },
    }
}

pub(super) fn read_loc_table_bytes(buf: Vec<u8>) -> TableData {
    let mut data = TableData {
        buf,
        table: None,
        version: None,
        guid: None,
        preamble: None,
        parse_version: None,
        error: None,
    };
    match parse_loc_table_gui_partial(&data.buf) {
        Ok(partial) => {
            data.table = Some(partial.table);
            data.error = partial.error.map(msg);
        }
        Err(e) => data.error = Some(msg(e)),
    }
    data
}

pub(super) fn loc_columns() -> Arc<[Column]> {
    ["key", "text", "tooltip"]
        .iter()
        .zip([
            FieldType::StringU16,
            FieldType::StringU16,
            FieldType::Boolean,
        ])
        .map(|(name, ty)| Column {
            name: (*name).to_string(),
            ty,
            is_key: true,
        })
        .collect()
}

pub(super) fn db_columns(schema: &ViewSchema, db_name: &str, version: usize) -> Arc<[Column]> {
    schema.tables[db_name][version]
        .db
        .fields
        .iter()
        .map(|f| Column {
            name: f.name.clone(),
            ty: f.field_type.clone(),
            is_key: f.is_key,
        })
        .collect()
}
