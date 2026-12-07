//! JSON bridge used by the Node addon: `ParsedDbTable`-shaped output and patch values in.
//! Encodings: buffers are base64, I64 a decimal string, F32/F64 numbers (non-finite values the
//! strings "NaN"/"Infinity"/"-Infinity"), StringU16 a string, or `{ "u16": [code units] }` when it
//! is not valid UTF-16.
use std::fmt::Write;

use serde_json::Value;

use super::codec::*;
use super::{err, DbError, DbVersion, FieldType, Schema};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8], out: &mut String) {
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
}

fn push_str(s: &str, out: &mut String) {
    // serde_json escapes exactly like JSON.stringify for valid Unicode.
    out.push_str(&serde_json::to_string(s).expect("string serializes"));
}

fn push_f64(v: f64, out: &mut String) {
    if v.is_nan() {
        out.push_str("\"NaN\"");
    } else if v.is_infinite() {
        out.push_str(if v > 0.0 { "\"Infinity\"" } else { "\"-Infinity\"" });
    } else {
        out.push_str(&serde_json::to_string(&v).expect("finite float serializes"));
    }
}

fn push_b64(bytes: &[u8], out: &mut String) {
    out.push('"');
    base64_encode(bytes, out);
    out.push('"');
}

/// Appends the `Field[]` array TypeScript's `parseTypeBufferExact` produces for `value`.
fn push_fields(value: &CellValue, out: &mut String) {
    let typed = |out: &mut String, ty: &str| {
        let _ = write!(out, "{{\"type\":\"{ty}\",\"val\":");
    };
    out.push('[');
    match value {
        CellValue::Boolean(v) => {
            typed(out, "UInt8");
            let _ = write!(out, "{v}}}");
        }
        CellValue::I16(v) => {
            typed(out, "I16");
            let _ = write!(out, "{v}}}");
        }
        CellValue::I32(v) => {
            typed(out, "I32");
            let _ = write!(out, "{v}}}");
        }
        CellValue::I64(v) => {
            typed(out, "I64");
            let _ = write!(out, "\"{v}\"}}");
        }
        CellValue::F32(v) => {
            typed(out, "F32");
            push_f64(f64::from(*v), out);
            out.push('}');
        }
        CellValue::F64(v) => {
            typed(out, "F64");
            push_f64(*v, out);
            out.push('}');
        }
        CellValue::StringU8(s) => push_u8_pair(s, out),
        CellValue::OptionalStringU8(opt) => {
            typed(out, "Int8");
            match opt {
                None => out.push_str("0}"),
                Some(s) => {
                    out.push_str("1},");
                    push_u8_pair(s, out);
                }
            }
        }
        CellValue::StringU16(units) => {
            typed(out, "String");
            push_u16(units, out);
            out.push('}');
        }
    }
    out.push(']');
}

fn push_u8_pair(s: &str, out: &mut String) {
    let _ = write!(out, "{{\"type\":\"Int16\",\"val\":{}}},{{\"type\":\"String\",\"val\":", s.len());
    push_str(s, out);
    out.push('}');
}

fn push_u16(units: &[u16], out: &mut String) {
    match String::from_utf16(units) {
        Ok(s) => push_str(&s, out),
        Err(_) => {
            out.push_str("{\"u16\":[");
            for (i, u) in units.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{u}");
            }
            out.push_str("]}");
        }
    }
}

/// One JSON document shaped like TS `ParsedDbTable` (schema reduced to `version` and
/// `fields[].{name, field_type, is_key}`).
pub fn parsed_table_to_json(src: &[u8], table: &ParsedTable, schema: &DbVersion) -> String {
    let p = &table.preamble;
    let mut out = String::with_capacity(src.len() * 4 + 256);
    out.push_str("{\"preamble\":{");
    if let Some(guid) = &p.guid {
        out.push_str("\"guid\":");
        push_str(guid, &mut out);
        out.push(',');
    }
    if let Some(version) = p.version {
        let _ = write!(out, "\"version\":{version},");
    }
    out.push_str("\"bytes\":");
    push_b64(&src[..p.bytes_len], &mut out);
    let _ = write!(out, ",\"rowCount\":{},\"rowCountBytes\":", p.row_count);
    push_b64(&src[p.row_count_range()], &mut out);
    let _ = write!(out, ",\"dataPosition\":{}}},\"schema\":{{\"version\":{},\"fields\":[", p.data_position(), schema.version);
    for (i, f) in schema.fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        push_str(&f.name, &mut out);
        out.push_str(",\"field_type\":");
        push_str(f.field_type.name(), &mut out);
        let _ = write!(out, ",\"is_key\":{}}}", f.is_key);
    }
    out.push_str("]},\"rows\":[");
    for (r, row) in table.rows.iter().enumerate() {
        if r > 0 {
            out.push(',');
        }
        out.push_str("{\"cells\":[");
        for (c, cell) in row.iter().enumerate() {
            if c > 0 {
                out.push(',');
            }
            let _ = write!(out, "{{\"fieldIndex\":{},\"fields\":", cell.field_index);
            push_partial_fields(src, cell, &mut out);
            out.push_str(",\"bytes\":");
            push_b64(&src[cell.range.clone()], &mut out);
            out.push('}');
        }
        out.push_str("]}");
    }
    out.push_str("],\"trailingBytes\":");
    push_b64(&src[table.trailing.clone()], &mut out);
    out.push('}');
    out
}

/// GUI partial parse projection used by the desktop serializer. Keeps raw cell fields and the first parse failure.
pub fn partial_table_to_json(src: &[u8], partial: &PartialTable, schema: &DbVersion) -> String {
    let mut out = parsed_table_to_json(src, &partial.table, schema);
    out.pop();
    out.push_str(",\"partialCells\":[");
    for (index, cell) in partial.partial_row.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"fieldIndex\":{},\"fields\":", cell.field_index);
        push_partial_fields(src, cell, &mut out);
        out.push_str(",\"bytes\":");
        push_b64(&src[cell.range.clone()], &mut out);
        out.push('}');
    }
    out.push(']');
    if let Some(error) = &partial.error {
        out.push_str(",\"parseError\":");
        push_str(&error.0, &mut out);
    }
    out.push('}');
    out
}

fn push_partial_fields(src: &[u8], cell: &Cell, out: &mut String) {
    if matches!(cell.value, CellValue::OptionalStringU8(None))
        && cell.range.len() == 1
        && src[cell.range.start] > 1
    {
        let _ = write!(out, "[{{\"type\":\"Int8\",\"val\":{}}}]", src[cell.range.start]);
    } else {
        push_fields(&cell.value, out);
    }
}

fn parse_f64_json(v: &Value, what: &str) -> Result<f64, DbError> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => match s.as_str() {
            "NaN" => Ok(f64::NAN),
            "Infinity" => Ok(f64::INFINITY),
            "-Infinity" => Ok(f64::NEG_INFINITY),
            _ => err(format!("Invalid {what} value {s}")),
        },
        _ => err(format!("Invalid {what} value")),
    }
}

fn parse_int_json(v: &Value, ty: &str, min: i64, max: i64) -> Result<i64, DbError> {
    let n = v.as_i64().ok_or_else(|| DbError(format!("Invalid {ty} value {v}")))?;
    if n < min || n > max {
        return err(format!("{ty} value {n} is out of range"));
    }
    Ok(n)
}

fn string_json(v: &Value, ty: &str) -> Result<String, DbError> {
    v.as_str().map(str::to_string).ok_or_else(|| DbError(format!("Invalid {ty} value")))
}

/// Decodes a patch value (the output encodings above) for a field of type `ty`.
pub fn cell_value_from_json(ty: &FieldType, v: &Value) -> Result<CellValue, DbError> {
    let name = ty.name();
    Ok(match ty {
        FieldType::Boolean => CellValue::Boolean(parse_int_json(v, name, 0, 255)? as u8),
        FieldType::I16 => CellValue::I16(parse_int_json(v, name, i16::MIN.into(), i16::MAX.into())? as i16),
        FieldType::I32 | FieldType::ColourRGB => {
            CellValue::I32(parse_int_json(v, name, i32::MIN.into(), i32::MAX.into())? as i32)
        }
        FieldType::I64 => CellValue::I64(
            v.as_str().and_then(|s| s.parse::<i64>().ok()).ok_or_else(|| DbError(format!("Invalid {name} value {v}")))?,
        ),
        FieldType::F32 => CellValue::F32(parse_f64_json(v, name)? as f32),
        FieldType::F64 => CellValue::F64(parse_f64_json(v, name)?),
        FieldType::StringU8 => CellValue::StringU8(string_json(v, name)?),
        FieldType::OptionalStringU8 => {
            CellValue::OptionalStringU8(if v.is_null() { None } else { Some(string_json(v, name)?) })
        }
        FieldType::StringU16 => match v {
            Value::String(s) => CellValue::StringU16(s.encode_utf16().collect()),
            Value::Object(o) => {
                let arr = o.get("u16").and_then(Value::as_array).ok_or_else(|| DbError("Invalid StringU16 value".into()))?;
                let units = arr
                    .iter()
                    .map(|u| u.as_u64().filter(|n| *n <= 0xffff).map(|n| n as u16))
                    .collect::<Option<Vec<u16>>>()
                    .ok_or_else(|| DbError("Invalid StringU16 value".into()))?;
                CellValue::StringU16(units)
            }
            _ => return err("Invalid StringU16 value"),
        },
        FieldType::Unknown(n) => return err(format!("Unsupported DB field type {n}")),
    })
}

/// Decodes `[{rowIndex, fieldIndex, value}]`. Patches whose indices are out of range are kept
/// (value decoding is skipped with a placeholder) so `patch_cells` reports the TypeScript error.
pub fn patches_from_json(json: &str, schema: &DbVersion) -> Result<Vec<CellPatch>, DbError> {
    let items: Vec<Value> = serde_json::from_str(json).map_err(|e| DbError(format!("Invalid patches JSON: {e}")))?;
    let mut out = Vec::with_capacity(items.len());
    for item in &items {
        let num = |key: &str| item.get(key).and_then(Value::as_f64).unwrap_or(f64::NAN);
        let (row_index, field_index) = (num("rowIndex"), num("fieldIndex"));
        let in_range = field_index.fract() == 0.0 && field_index >= 0.0 && field_index < schema.fields.len() as f64;
        let value = if in_range {
            cell_value_from_json(&schema.fields[field_index as usize].field_type, item.get("value").unwrap_or(&Value::Null))?
        } else {
            CellValue::Boolean(0)
        };
        out.push(CellPatch { row_index, field_index, value });
    }
    Ok(out)
}

/// Which stage of `loadPackedTable` failed; only used to apply its message wrappers.
fn wrap(label: Option<&str>, what: &str, e: DbError) -> DbError {
    match label {
        Some(path) => DbError(format!("Invalid {what} {path}: {}", e.0)),
        None => e,
    }
}

/// `loadPackedTable` for a DB table: schema checks, preamble, version selection, parse.
/// `label` (the packed path) adds the `Invalid DB preamble/table <path>: ` wrappers.
/// `version` overrides the preamble version for selection (the parse still checks the preamble).
pub fn parse_with_schema<'a>(
    buf: &[u8],
    schema: &'a Schema,
    table: &str,
    version: Option<i32>,
    label: Option<&str>,
) -> Result<(ParsedTable, &'a DbVersion), DbError> {
    if schema.table_names().is_empty() {
        return err("Bundled WH3 DB schema is unavailable");
    }
    if schema.versions(table).is_none_or(<[DbVersion]>::is_empty) {
        return err(format!("No bundled schema exists for table {table}"));
    }
    let preamble = read_preamble(buf).map_err(|e| wrap(label, "DB preamble", e))?;
    let wanted = version.or(preamble.version);
    let chosen = schema.select_version(table, wanted).ok_or_else(|| super::selection_error(schema, table, wanted))?;
    let parsed = parse_db_table_ctx(buf, chosen, Some("wh3")).map_err(|e| wrap(label, "DB table", e))?;
    Ok((parsed, chosen))
}

/// GUI partial parsing with the same schema/version choice as `parse_with_schema`.
pub fn parse_with_schema_gui_partial<'a>(
    buf: &[u8],
    schema: &'a Schema,
    table: &str,
    label: Option<&str>,
) -> Result<(PartialTable, &'a DbVersion), DbError> {
    if schema.table_names().is_empty() {
        return err("Bundled WH3 DB schema is unavailable");
    }
    if schema.versions(table).is_none_or(<[DbVersion]>::is_empty) {
        return err(format!("No bundled schema exists for table {table}"));
    }
    let preamble = read_preamble(buf).map_err(|e| wrap(label, "DB preamble", e))?;
    let versions = schema.versions(table).expect("validated table versions");
    let chosen = versions
        .iter()
        .find(|version| Some(version.version) == preamble.version)
        .or_else(|| versions.iter().find(|version| version.version == 0))
        .filter(|version| preamble.version.is_none_or(|wanted| version.version >= wanted))
        .ok_or_else(|| super::selection_error(schema, table, preamble.version))?;
    let partial = parse_db_table_gui_partial(buf, chosen).map_err(|e| wrap(label, "DB table", e))?;
    Ok((partial, chosen))
}

pub fn parse_db_table_to_json(buf: &[u8], schema: &DbVersion) -> Result<String, DbError> {
    let table = parse_db_table(buf, schema)?;
    Ok(parsed_table_to_json(buf, &table, schema))
}

pub fn parse_loc_table_to_json(buf: &[u8]) -> Result<String, DbError> {
    let table = parse_loc_table(buf)?;
    Ok(parsed_table_to_json(buf, &table, &loc_version()))
}

pub fn parse_loc_table_gui_partial_to_json(buf: &[u8]) -> Result<String, DbError> {
    let partial = parse_loc_table_gui_partial(buf)?;
    Ok(partial_table_to_json(buf, &partial, &loc_version()))
}

pub fn rewrite_db_table_patched(buf: &[u8], schema: &DbVersion, patches_json: &str) -> Result<Vec<u8>, DbError> {
    let table = parse_db_table(buf, schema)?;
    patch_cells(buf, &table, schema, &patches_from_json(patches_json, schema)?)
}

pub fn rewrite_loc_table_patched(buf: &[u8], patches_json: &str) -> Result<Vec<u8>, DbError> {
    let schema = loc_version();
    let table = parse_loc_table(buf)?;
    patch_cells(buf, &table, &schema, &patches_from_json(patches_json, &schema)?)
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>, DbError> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in text.bytes() {
        if c == b'=' {
            break;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return err("Invalid base64 value"),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn rows_from_json(v: Option<&Value>, types: &[FieldType]) -> Result<Vec<Vec<CellValue>>, DbError> {
    let rows = v.and_then(Value::as_array).ok_or_else(|| DbError("Invalid rows JSON".into()))?;
    rows.iter()
        .enumerate()
        .map(|(row_index, row)| {
            let cells = row.as_array().ok_or_else(|| DbError("Invalid rows JSON".into()))?;
            if cells.len() != types.len() {
                return err(format!("Row {row_index} has {} fields; schema requires {}", cells.len(), types.len()));
            }
            cells.iter().zip(types).map(|(cell, ty)| cell_value_from_json(ty, cell)).collect()
        })
        .collect()
}

/// `encodeDbTableNative` input: `{ schema: DBVersion, rows: [[value]], preamble?: base64, guid?: string,
/// version?: number, tableFlag?: number }` with the patch value encodings.
pub fn encode_db_table_json(json: &str) -> Result<Vec<u8>, DbError> {
    let doc: Value = serde_json::from_str(json).map_err(|e| DbError(format!("Invalid table JSON: {e}")))?;
    let schema_text = doc.get("schema").map(Value::to_string).unwrap_or_default();
    let schema = DbVersion::from_json(&schema_text)?;
    let types: Vec<FieldType> = schema.fields.iter().map(|f| f.field_type.clone()).collect();
    let rows = rows_from_json(doc.get("rows"), &types)?;
    let mut header = DbHeader::default();
    if let Some(p) = doc.get("preamble").and_then(Value::as_str) {
        header.preamble = Some(base64_decode(p)?);
    }
    header.guid = doc.get("guid").and_then(Value::as_str).map(|g| g.encode_utf16().collect());
    header.version = doc.get("version").and_then(Value::as_i64).map(|v| v as i32);
    if let Some(f) = doc.get("tableFlag").and_then(Value::as_u64) {
        header.table_flag = f as u8;
    }
    encode_db_table(&header, &schema, &rows)
}

/// `encodeLocTableNative` input: `{ rows: [[key, text, tooltip]] }`.
pub fn encode_loc_table_json(json: &str) -> Result<Vec<u8>, DbError> {
    let doc: Value = serde_json::from_str(json).map_err(|e| DbError(format!("Invalid table JSON: {e}")))?;
    let types: Vec<FieldType> = loc_version().fields.iter().map(|f| f.field_type.clone()).collect();
    encode_loc_table(&rows_from_json(doc.get("rows"), &types)?)
}

fn gui_rows(table: &ParsedTable) -> Vec<Vec<CellValue>> {
    table.rows.iter().map(|r| r.iter().map(|c| c.value.clone()).collect()).collect()
}

/// The GUI round trip: GUI parse (`parseTypeBuffer` rules), then the GUI serialize (`dbPreamble` kept
/// verbatim, trailing bytes dropped). Test and parity hook.
pub fn reencode_db_table_gui(buf: &[u8], schema: &DbVersion) -> Result<Vec<u8>, DbError> {
    let table = parse_db_table_gui(buf, schema)?;
    let header = DbHeader { preamble: Some(buf[..table.preamble.bytes_len].to_vec()), ..DbHeader::default() };
    encode_db_table(&header, schema, &gui_rows(&table))
}

pub fn reencode_loc_table_gui(buf: &[u8]) -> Result<Vec<u8>, DbError> {
    let table = parse_loc_table_gui(buf)?;
    encode_loc_table(&gui_rows(&table))
}
