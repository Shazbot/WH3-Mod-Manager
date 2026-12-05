//! Output packs: what Save Changes puts together and writes. `OutFile` is TypeScript's `NewPackedFile`: a table
//! (cells serialised when the pack is written) or a raw entry (bytes written as they are). The merge with an earlier
//! output of the same path (`loadExistingOutputPackFiles`, `mergeOutputPackFiles`) and the table serialiser
//! (`serializePackFileDataToBuffer` over `serializeSchemaFieldToBuffer`, `src/packCore/dbCodec.ts`) live here.
//!
//! **Serialisation is by the cell's own `fields`, not by the column type**: each `{type, val}` is written by its
//! field type with `Buffer.write*` semantics (out-of-range numbers throw `RangeError`s, fractions truncate, `NaN` is 0),
//! so a hand-built cell (a Group By aggregate holding a float in an `I32` field, a left join's `Buffer` field) is
//! written as TypeScript writes it. The row count is `cells / schema width` (a fraction truncates), the preamble is the
//! version marker and version when the table has one, then the flag byte 1: a GUID or a preamble the file was read with
//! is not kept. Not ported: the size limit `readNativePatchPackEntry` puts on a contribution entry.
use std::sync::Arc;

use whmm_core::pack_write::normalize_pack_file_path_key;

use crate::context::FlowContext;
use crate::js_coerce::to_number;
use crate::json::Json;
use crate::tables::{pack_index, read_pack_tables, PackedTable, RowCell};

/// `NewPackedFile`.
#[derive(Clone, Debug)]
pub enum OutFile {
    /// A table: its rows (and the cells a short tail left over) under `field_count` schema columns.
    Table { name: String, table: Arc<PackedTable>, version: Option<i32>, field_count: usize },
    /// A table whose cells are already JSON (the adjusted cells of a ChangedColumnSelection).
    Cells { name: String, cells: Arc<Vec<Json>>, version: Option<i32>, field_count: usize },
    /// Bytes written as they are (a raw LOC, an undecodable table, a contribution file).
    Raw { name: String, bytes: Arc<Vec<u8>> },
}

impl OutFile {
    pub fn name(&self) -> &str {
        match self {
            OutFile::Table { name, .. } | OutFile::Cells { name, .. } | OutFile::Raw { name, .. } => name,
        }
    }
}

const VERSION_MARKER: [u8; 4] = [0xfc, 0xfd, 0xfe, 0xff];

// ---------------------------------------------------------------------------------------------------------------
// Node's `Buffer.write*` argument checks

/// `ERR_OUT_OF_RANGE`'s rendering of the received value: integers beyond 2^32 get `_` separators.
fn received(value: f64) -> String {
    let text = Json::Num(value).to_js_string();
    if value.is_finite() && value.fract() == 0.0 && value.abs() > 4_294_967_296.0 {
        let (sign, digits) = text.strip_prefix('-').map_or(("", text.as_str()), |rest| ("-", rest));
        if digits.chars().all(|ch| ch.is_ascii_digit()) {
            let mut out = String::new();
            for (index, ch) in digits.chars().enumerate() {
                if index > 0 && (digits.len() - index) % 3 == 0 {
                    out.push('_');
                }
                out.push(ch);
            }
            return format!("{sign}{out}");
        }
    }
    text
}

fn out_of_range(range: &str, value: f64) -> String {
    format!("The value of \"value\" is out of range. It must be {range}. Received {}", received(value))
}

/// `checkInt(value, min, max)` then the store: `Err` when out of range, else the truncated integer (`NaN` is 0).
fn int_in(value: f64, min: f64, max: f64) -> Result<i64, String> {
    if value > max || value < min {
        return Err(out_of_range(&format!(">= {} and <= {}", min as i64, max as i64), value));
    }
    Ok(if value.is_nan() { 0 } else { value.trunc() as i64 })
}

/// `BigInt(value)` for `writeBigInt64LE`, range checked as a signed 64-bit integer.
fn big_int_64(value: &Json) -> Result<i64, String> {
    let range = ">= -(2n ** 63n) and < 2n ** 63n";
    let separated = |digits: &str| {
        let (sign, body) = digits.strip_prefix('-').map_or(("", digits), |rest| ("-", rest));
        let mut out = String::new();
        for (index, ch) in body.chars().enumerate() {
            if index > 0 && (body.len() - index) % 3 == 0 {
                out.push('_');
            }
            out.push(ch);
        }
        format!("{sign}{out}n")
    };
    match value {
        Json::Num(number) => {
            if !number.is_finite() || number.fract() != 0.0 {
                return Err(format!("The number {} cannot be converted to a BigInt because it is not an integer", Json::Num(*number).to_js_string()));
            }
            if *number >= 9_223_372_036_854_775_808.0 || *number < -9_223_372_036_854_775_808.0 {
                return Err(format!("The value of \"value\" is out of range. It must be {range}. Received {}", separated(&format!("{number:.0}"))));
            }
            Ok(*number as i64)
        }
        Json::Bool(flag) => Ok(i64::from(*flag)),
        Json::Str(text) => {
            let trimmed = crate::js_coerce::js_trim(text);
            if trimmed.is_empty() {
                return Ok(0);
            }
            let parsed = if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
                i128::from_str_radix(hex, 16).ok()
            } else if let Some(octal) = trimmed.strip_prefix("0o").or_else(|| trimmed.strip_prefix("0O")) {
                i128::from_str_radix(octal, 8).ok()
            } else if let Some(binary) = trimmed.strip_prefix("0b").or_else(|| trimmed.strip_prefix("0B")) {
                i128::from_str_radix(binary, 2).ok()
            } else {
                let unsigned = trimmed.strip_prefix('+').unwrap_or(trimmed);
                if unsigned.is_empty() || !unsigned.trim_start_matches('-').chars().all(|ch| ch.is_ascii_digit()) || unsigned.matches('-').count() > 1 || (unsigned.contains('-') && !unsigned.starts_with('-')) || unsigned == "-" {
                    None
                } else {
                    unsigned.parse::<i128>().ok().or_else(|| Some(if unsigned.starts_with('-') { i128::MIN } else { i128::MAX }))
                }
            };
            let Some(number) = parsed else { return Err(format!("Cannot convert {text} to a BigInt")) };
            i64::try_from(number).map_err(|_| format!("The value of \"value\" is out of range. It must be {range}. Received {}", separated(&number.to_string())))
        }
        other => Err(format!("Cannot convert {} to a BigInt", other.to_js_string())),
    }
}

/// `String(value ?? "")`.
fn text_of(value: Option<&Json>) -> String {
    match value {
        None | Some(Json::Null) => String::new(),
        // A `Buffer` stringifies as its bytes read as UTF-8 (a pre-encoded cell reaching a string branch).
        Some(Json::Obj(object)) if object.get("$bytesHex").is_some() => {
            let hex = object.get("$bytesHex").and_then(Json::as_str).unwrap_or("");
            let bytes: Vec<u8> = hex.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("00"), 16).unwrap_or(0)).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        Some(other) => other.to_js_string(),
    }
}

/// `serializeSchemaFieldToBuffer`: one cell, `{type, fields: [{type, val}]}`.
pub fn serialize_cell(cell: &Json) -> Result<Vec<u8>, String> {
    let cell_type = cell.get("type").map(Json::to_js_string).unwrap_or_default();
    let fields: &[Json] = cell.get("fields").and_then(Json::as_arr).map_or(&[], Vec::as_slice);
    if cell_type == "StringU16" && fields.len() == 1 {
        let value = text_of(fields[0].get("val"));
        let units: Vec<u16> = value.encode_utf16().collect();
        if units.len() > 0xffff {
            return Err(format!("StringU16 value is too long: {}", units.len()));
        }
        let mut out = (units.len() as u16).to_le_bytes().to_vec();
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        return Ok(out);
    }
    let is_u8_string = cell_type == "StringU8" || cell_type == "OptionalStringU8";
    let mut out: Vec<u8> = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let field_type = field.get("type").map(Json::to_js_string).unwrap_or_default();
        let value = field.get("val");
        if is_u8_string && field_type == "Int16" {
            if let Some(next) = fields.get(index + 1).filter(|next| next.get("type").and_then(Json::as_str) == Some("String")) {
                let byte_length = text_of(next.get("val")).len();
                if byte_length > 0xffff {
                    return Err(format!("{cell_type} value is too long: {byte_length} bytes"));
                }
                out.extend_from_slice(&(byte_length as u16).to_le_bytes());
                continue;
            }
        }
        let number = to_number(value);
        match field_type.as_str() {
            "UInt8" | "Int8" => out.push(int_in(number, 0.0, 255.0)? as u8),
            "Int16" => out.extend_from_slice(&(int_in(number, 0.0, 65535.0)? as u16).to_le_bytes()),
            "I16" => out.extend_from_slice(&(int_in(number, -32768.0, 32767.0)? as i16).to_le_bytes()),
            "I32" => out.extend_from_slice(&(int_in(number, -2147483648.0, 2147483647.0)? as i32).to_le_bytes()),
            "I64" => out.extend_from_slice(&big_int_64(value.unwrap_or(&Json::Null))?.to_le_bytes()),
            "F32" => out.extend_from_slice(&(number as f32).to_le_bytes()),
            "F64" => out.extend_from_slice(&number.to_le_bytes()),
            "String" => out.extend_from_slice(text_of(value).as_bytes()),
            "Buffer" => match value.and_then(|value| value.get("$bytesHex")).and_then(Json::as_str) {
                Some(hex) => {
                    for pair in hex.as_bytes().chunks(2) {
                        out.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("00"), 16).unwrap_or(0));
                    }
                }
                None => return Err("A Buffer field has no bytes".into()),
            },
            other => return Err(format!("Unsupported serialized field type {other}")),
        }
    }
    Ok(out)
}

/// The preamble and the row count of `serializePackFileDataToBuffer`.
fn table_header(name: &str, version: Option<i32>, field_count: usize, cell_count: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    if name.ends_with(".loc") {
        out.extend_from_slice(&[0xff, 0xfe, 0x4c, 0x4f, 0x43, 0x00]);
        out.extend_from_slice(&1i32.to_le_bytes());
    } else {
        if let Some(version) = version {
            out.extend_from_slice(&VERSION_MARKER);
            out.extend_from_slice(&version.to_le_bytes());
        }
        out.push(1);
    }
    let row_count = if field_count == 0 {
        if cell_count == 0 { 0.0 } else { f64::INFINITY }
    } else {
        cell_count as f64 / field_count as f64
    };
    out.extend_from_slice(&(int_in(row_count, -2147483648.0, 2147483647.0)? as i32).to_le_bytes());
    Ok(out)
}

/// `serializePackFileDataToBuffer` of a table.
fn serialize_table(name: &str, table: &PackedTable, version: Option<i32>, field_count: usize) -> Result<Vec<u8>, String> {
    let rows = table.rows.as_deref().unwrap_or(&[]);
    let cell_count: usize = rows.iter().map(Vec::len).sum::<usize>() + table.tail.len();
    let mut out = table_header(name, version, field_count, cell_count)?;
    let columns = table.columns();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            let json = match cell {
                RowCell::Synth(cell) => std::borrow::Cow::Borrowed(&cell.0),
                typed => std::borrow::Cow::Owned(table.cell_synth(&columns, index, typed).0),
            };
            out.extend(serialize_cell(&json)?);
        }
    }
    for cell in &table.tail {
        out.extend(serialize_cell(&cell.0)?);
    }
    Ok(out)
}

/// The bytes an entry is written with.
pub fn serialize_out_file(file: &OutFile) -> Result<Vec<u8>, String> {
    match file {
        OutFile::Raw { bytes, .. } => Ok((**bytes).clone()),
        OutFile::Cells { name, cells, version, field_count } => {
            let mut out = table_header(name, *version, *field_count, cells.len())?;
            for cell in cells.iter() {
                out.extend(serialize_cell(cell)?);
            }
            Ok(out)
        }
        OutFile::Table { name, table, version, field_count } => serialize_table(name, table, *version, *field_count),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Merging into an earlier output pack

/// `loadExistingOutputPackFiles`.
pub fn load_existing_output_files(ctx: &mut FlowContext, pack_path: &str) -> Result<Vec<OutFile>, String> {
    if let Some(cached) = ctx.output_packs.get(pack_path) {
        return Ok(cached.clone());
    }
    // A manual run regenerates its output: only saves made in this context are merged.
    if ctx.is_manual_run {
        return Ok(Vec::new());
    }
    if !std::path::Path::new(pack_path).exists() {
        return Ok(Vec::new());
    }
    let index = pack_index(ctx, pack_path)
        .map_err(|message| format!("Cannot append to existing output pack {pack_path}: failed to read its pack index ({message})"))?;
    let mut table_names: Vec<String> = Vec::new();
    for file in index.files.iter().filter(|file| file.name.to_lowercase().starts_with("db\\")) {
        let parts: Vec<&str> = file.name.split('\\').collect();
        let name = if parts.len() >= 2 { format!("{}\\{}", parts[0], parts[1]) } else { file.name.clone() };
        if !table_names.contains(&name) {
            table_names.push(name);
        }
    }
    let mut tables: Vec<Arc<PackedTable>> = Vec::new();
    if !table_names.is_empty() {
        let (_, matching) = read_pack_tables(ctx, pack_path, &table_names).map_err(|message| format!("Cannot append to existing output pack {pack_path}: failed to read its pack index ({message})"))?;
        tables = matching.into_iter().flatten().collect();
    }
    let mut output: Vec<OutFile> = Vec::new();
    for table in tables.iter().filter(|table| table.has_schema_rows() && !table.is_partial()) {
        let field_count = table.table_schema.as_ref().map_or(0, |schema| schema.parsed.fields.len());
        output.push(OutFile::Table { name: table.name.clone(), table: Arc::clone(table), version: table.version, field_count });
    }
    // A table the reader could not decode has no cells to re-serialise: its bytes go through.
    let raw_names: Vec<&str> = index
        .files
        .iter()
        .filter(|file| {
            if file.name.ends_with(".loc") {
                return true;
            }
            if !file.name.to_lowercase().starts_with("db\\") {
                return false;
            }
            !tables.iter().any(|table| table.name == file.name && table.has_schema_rows() && !table.is_partial())
        })
        .map(|file| file.name.as_str())
        .collect();
    for name in raw_names {
        let bytes = index.payload_of(name).map_err(|_| format!("Cannot preserve existing packed file '{name}': raw payload is unavailable"))?;
        output.push(OutFile::Raw { name: name.to_string(), bytes: Arc::new(bytes) });
    }
    for file in index.files.iter() {
        let key = normalize_pack_file_path_key(&file.name).replace('\\', "/");
        let is_contribution = key.starts_with("whmm_patch_contributions/v1/") && key.ends_with(".wh3patchcontrib.json") && key.len() > "whmm_patch_contributions/v1/".len() + ".wh3patchcontrib.json".len();
        if !is_contribution {
            continue;
        }
        // `readNativePatchPackEntry(..., MAX_NATIVE_PATCH_FLOW_CONTRIBUTION_BYTES)`: a bounded read.
        let bytes = crate::nodes::nativepatch::read_entry(&index, &file.name, crate::nodes::nativepatch::MAX_CONTRIBUTION_BYTES, None)?;
        output.push(OutFile::Raw { name: file.name.clone(), bytes: Arc::new(bytes) });
    }
    ctx.output_packs.insert(pack_path.to_string(), output.clone());
    Ok(output)
}

/// `mergeOutputPackFiles`.
pub fn merge_output_pack_files(ctx: &mut FlowContext, pack_path: &str, new_files: Vec<OutFile>) -> Result<Vec<OutFile>, String> {
    let existing = load_existing_output_files(ctx, pack_path)?;
    if existing.is_empty() {
        ctx.output_packs.insert(pack_path.to_string(), new_files.clone());
        return Ok(new_files);
    }
    let mut merged: Vec<OutFile> = Vec::new();
    for file in existing.into_iter().chain(new_files) {
        match merged.iter().position(|candidate| candidate.name() == file.name()) {
            Some(position) => merged[position] = file,
            None => merged.push(file),
        }
    }
    ctx.output_packs.insert(pack_path.to_string(), merged.clone());
    Ok(merged)
}

// ---------------------------------------------------------------------------------------------------------------
// `Math.random().toString(36).substring(2, 8)`

/// V8's `DoubleToRadixCString` for a non-negative double.
fn double_to_radix_string(value: f64, radix: u32) -> String {
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut integer = value.floor();
    let mut fraction = value - integer;
    let next = if value == 0.0 { f64::from_bits(1) } else { f64::from_bits(value.to_bits() + 1) };
    let mut delta = 0.5 * (next - value);
    delta = delta.max(f64::from_bits(1));
    let mut digits: Vec<u8> = Vec::new();
    if fraction >= delta {
        loop {
            fraction *= f64::from(radix);
            delta *= f64::from(radix);
            let digit = fraction as u32;
            digits.push(CHARS[digit as usize]);
            fraction -= f64::from(digit);
            if (fraction > 0.5 || (fraction == 0.5 && (digit & 1) == 1)) && fraction + delta > 1.0 {
                {
                    loop {
                        match digits.pop() {
                            None => {
                                integer += 1.0;
                                break;
                            }
                            Some(c) => {
                                let digit = if c > b'9' { u32::from(c - b'a') + 10 } else { u32::from(c - b'0') };
                                if digit + 1 < radix {
                                    digits.push(CHARS[(digit + 1) as usize]);
                                    break;
                                }
                            }
                        }
                    }
                    break;
                }
            }
            if fraction < delta {
                break;
            }
        }
    }
    let mut whole = String::new();
    if integer == 0.0 {
        whole.push('0');
    } else {
        let mut rest = integer;
        let mut reversed: Vec<u8> = Vec::new();
        while rest > 0.0 {
            let digit = (rest % f64::from(radix)) as usize;
            reversed.push(CHARS[digit]);
            rest = (rest / f64::from(radix)).floor();
        }
        reversed.reverse();
        whole = String::from_utf8_lossy(&reversed).into_owned();
    }
    if digits.is_empty() {
        whole
    } else {
        format!("{whole}.{}", String::from_utf8_lossy(&digits))
    }
}

/// `Math.random().toString(36).substring(2, 8)` for a drawn value.
pub fn random_suffix(random: f64) -> String {
    double_to_radix_string(random, 36).chars().skip(2).take(6).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::obj;

    fn cell(cell_type: &str, fields: Vec<(&str, Json)>) -> Json {
        obj([
            ("type", Json::Str(cell_type.into())),
            ("fields", Json::Arr(fields.into_iter().map(|(ty, val)| obj([("type", Json::Str(ty.into())), ("val", val)])).collect())),
        ])
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn cells_are_written_by_their_own_fields() {
        let string = cell("StringU8", vec![("Int16", Json::Num(99.0)), ("String", Json::Str("aé".into()))]);
        assert_eq!(hex(&serialize_cell(&string).unwrap()), "030061c3a9", "the length is derived from the string");
        let float_in_int = cell("I32", vec![("I32", Json::Num(2.9))]);
        assert_eq!(hex(&serialize_cell(&float_in_int).unwrap()), "02000000");
        let nan = cell("I32", vec![("I32", Json::Num(f64::NAN))]);
        assert_eq!(hex(&serialize_cell(&nan).unwrap()), "00000000");
        let optional = cell("OptionalStringU8", vec![("Int8", Json::Num(0.0))]);
        assert_eq!(hex(&serialize_cell(&optional).unwrap()), "00");
        let wide = cell("StringU16", vec![("String", Json::Str("aé".into()))]);
        assert_eq!(hex(&serialize_cell(&wide).unwrap()), "02006100e900");
        let buffer = cell("I32", vec![("Buffer", obj([("$bytesHex", Json::Str("0a0b".into()))]))]);
        assert_eq!(hex(&serialize_cell(&buffer).unwrap()), "0a0b");
        let i64_text = cell("I64", vec![("I64", Json::Str("-3".into()))]);
        assert_eq!(hex(&serialize_cell(&i64_text).unwrap()), "fdffffffffffffff");
    }

    #[test]
    fn out_of_range_numbers_throw_like_buffer_write() {
        let big = cell("I32", vec![("I32", Json::Num(3_000_000_000.0))]);
        assert_eq!(serialize_cell(&big).unwrap_err(), "The value of \"value\" is out of range. It must be >= -2147483648 and <= 2147483647. Received 3000000000");
        let wider = cell("I32", vec![("I32", Json::Num(5_000_000_000.0))]);
        assert!(serialize_cell(&wider).unwrap_err().ends_with("Received 5_000_000_000"));
        let byte = cell("Boolean", vec![("UInt8", Json::Num(300.0))]);
        assert_eq!(serialize_cell(&byte).unwrap_err(), "The value of \"value\" is out of range. It must be >= 0 and <= 255. Received 300");
        let huge = cell("I64", vec![("I64", Json::Num(1e19))]);
        assert_eq!(serialize_cell(&huge).unwrap_err(), "The value of \"value\" is out of range. It must be >= -(2n ** 63n) and < 2n ** 63n. Received 10_000_000_000_000_000_000n");
        let fraction = cell("I64", vec![("I64", Json::Num(1.5))]);
        assert_eq!(serialize_cell(&fraction).unwrap_err(), "The number 1.5 cannot be converted to a BigInt because it is not an integer");
        let unknown = cell("I32", vec![("Mystery", Json::Num(1.0))]);
        assert_eq!(serialize_cell(&unknown).unwrap_err(), "Unsupported serialized field type Mystery");
    }

    #[test]
    fn the_random_suffix_is_the_base_36_digits_after_the_point() {
        // Values and results taken from Node: `Math.random().toString(36).substring(2, 8)`.
        assert_eq!(random_suffix(0.5), "i");
        assert_eq!(random_suffix(0.123456789), "4fzzzx");
        assert_eq!(random_suffix(0.7100320369936526), "pk7964");
        assert_eq!(random_suffix(0.286336648510769), "ab3bm6");
        assert_eq!(random_suffix(0.9519026265479624), "y9nyvr");
        assert_eq!(random_suffix(0.000001), "0001og");
        assert_eq!(random_suffix(0.999999999999), "zzzzzz");
    }
}
