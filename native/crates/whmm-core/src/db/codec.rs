use std::ops::Range;

use super::{err, DbError, DbField, DbVersion, FieldType};

const GUID_MARKER: [u8; 4] = [0xfd, 0xfe, 0xfc, 0xff];
const VERSION_MARKER: [u8; 4] = [0xfc, 0xfd, 0xfe, 0xff];
const INVALID_UTF8: &str = "The encoded data was not valid for encoding utf-8";

/// One decoded cell. `ColourRGB` decodes to `I32`, like the TS `Field` shape.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    /// Raw byte; strict parsing only accepts 0 and 1.
    Boolean(u8),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    StringU8(String),
    /// `None` is flag 0.
    OptionalStringU8(Option<String>),
    /// UTF-16 code units: JS strings may hold lone surrogates, Rust `String` cannot.
    StringU16(Vec<u16>),
}

/// A parsed cell. `range` indexes the source buffer, so no bytes are copied.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub field_index: usize,
    pub range: Range<usize>,
    pub value: CellValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preamble {
    pub guid: Option<String>,
    pub version: Option<i32>,
    /// Length of the bytes before the row count (markers and table flag byte).
    pub bytes_len: usize,
    pub row_count: i32,
}

impl Preamble {
    pub fn row_count_range(&self) -> Range<usize> {
        self.bytes_len..self.bytes_len + 4
    }
    pub fn data_position(&self) -> usize {
        self.bytes_len + 4
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTable {
    pub preamble: Preamble,
    pub rows: Vec<Vec<Cell>>,
    /// Bytes after the last row.
    pub trailing: Range<usize>,
}

fn require(buf: &[u8], pos: usize, size: usize, ty: &str) -> Result<(), DbError> {
    if pos + size > buf.len() {
        return err(format!("Truncated {ty} at {pos}: need {size} bytes, have {}", buf.len() as i64 - pos as i64));
    }
    Ok(())
}

fn le16(buf: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([buf[at], buf[at + 1]])
}

fn le32(buf: &[u8], at: usize) -> [u8; 4] {
    [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]
}

fn read_string_u8(buf: &[u8], at: usize) -> Result<(String, usize), DbError> {
    require(buf, at, 2, "StringU8 length")?;
    let len = le16(buf, at) as usize;
    require(buf, at + 2, len, "StringU8 data")?;
    // Strict UTF-8, BOM kept: same acceptance set as TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).
    let s = std::str::from_utf8(&buf[at + 2..at + 2 + len]).map_err(|_| DbError(INVALID_UTF8.to_string()))?;
    Ok((s.to_string(), at + 2 + len))
}

/// Port of `parseTypeBufferExact` (strict, UTF-8). Returns the value and the next position.
pub fn parse_field(buf: &[u8], pos: usize, ty: &FieldType) -> Result<(CellValue, usize), DbError> {
    let name = ty.name();
    match ty {
        FieldType::Boolean => {
            require(buf, pos, 1, name)?;
            let v = buf[pos];
            if v > 1 {
                return err(format!("Invalid Boolean value {v} at {pos}"));
            }
            Ok((CellValue::Boolean(v), pos + 1))
        }
        FieldType::ColourRGB | FieldType::I32 => {
            require(buf, pos, 4, name)?;
            Ok((CellValue::I32(i32::from_le_bytes(le32(buf, pos))), pos + 4))
        }
        FieldType::StringU16 => {
            require(buf, pos, 2, "StringU16 length")?;
            let len = le16(buf, pos) as usize;
            let byte_len = len * 2;
            require(buf, pos + 2, byte_len, "StringU16 data")?;
            let units = buf[pos + 2..pos + 2 + byte_len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            Ok((CellValue::StringU16(units), pos + 2 + byte_len))
        }
        FieldType::StringU8 => {
            let (s, next) = read_string_u8(buf, pos)?;
            Ok((CellValue::StringU8(s), next))
        }
        FieldType::OptionalStringU8 => {
            require(buf, pos, 1, name)?;
            let exists = buf[pos];
            if exists > 1 {
                return err(format!("Invalid OptionalStringU8 flag {exists} at {pos}"));
            }
            if exists == 1 {
                let (s, next) = read_string_u8(buf, pos + 1)?;
                Ok((CellValue::OptionalStringU8(Some(s)), next))
            } else {
                Ok((CellValue::OptionalStringU8(None), pos + 1))
            }
        }
        FieldType::F32 => {
            require(buf, pos, 4, name)?;
            Ok((CellValue::F32(f32::from_le_bytes(le32(buf, pos))), pos + 4))
        }
        FieldType::I16 => {
            require(buf, pos, 2, name)?;
            Ok((CellValue::I16(le16(buf, pos) as i16), pos + 2))
        }
        FieldType::F64 | FieldType::I64 => {
            require(buf, pos, 8, name)?;
            let mut b = [0u8; 8];
            b.copy_from_slice(&buf[pos..pos + 8]);
            let v = if *ty == FieldType::F64 { CellValue::F64(f64::from_le_bytes(b)) } else { CellValue::I64(i64::from_le_bytes(b)) };
            Ok((v, pos + 8))
        }
        FieldType::Unknown(n) => err(format!("Unsupported DB field type {n}")),
    }
}

/// Port of `readDbTablePreamble`.
pub fn read_preamble(buf: &[u8]) -> Result<Preamble, DbError> {
    let mut position = 0usize;
    let mut guid: Option<String> = None;
    let mut version: Option<i32> = None;
    loop {
        require(buf, position, 4, "DB preamble marker or table flag")?;
        let marker = &buf[position..position + 4];
        if marker == GUID_MARKER {
            if guid.is_some() {
                return err("DB preamble contains duplicate GUID markers");
            }
            position += 4;
            require(buf, position, 2, "DB GUID length")?;
            let length = le16(buf, position) as i16;
            position += 2;
            if length < 0 {
                return err(format!("Invalid negative DB GUID length {length}"));
            }
            let byte_len = length as usize * 2;
            require(buf, position, byte_len, "DB GUID data")?;
            // Buffer#toString("utf8") is lossy; String::from_utf8_lossy replaces the same maximal subparts.
            guid = Some(String::from_utf8_lossy(&buf[position..position + byte_len]).into_owned());
            position += byte_len;
            continue;
        }
        if marker == VERSION_MARKER {
            if version.is_some() {
                return err("DB preamble contains duplicate version markers");
            }
            position += 4;
            require(buf, position, 4, "DB version")?;
            version = Some(i32::from_le_bytes(le32(buf, position)));
            position += 4;
            continue;
        }
        break;
    }
    // The one-byte table flag is kept verbatim as part of the preamble bytes.
    position += 1;
    require(buf, position, 4, "DB row count")?;
    let row_count = i32::from_le_bytes(le32(buf, position));
    if row_count < 0 {
        return err(format!("Invalid negative DB row count {row_count}"));
    }
    Ok(Preamble { guid, version, bytes_len: position, row_count })
}

/// Port of `parseDbTable` without the game context suffix on the version error.
pub fn parse_db_table(buf: &[u8], schema: &DbVersion) -> Result<ParsedTable, DbError> {
    parse_db_table_ctx(buf, schema, None)
}

/// `game` is the optional `context.game` that TypeScript appends to the version mismatch error.
pub fn parse_db_table_ctx(buf: &[u8], schema: &DbVersion, game: Option<&str>) -> Result<ParsedTable, DbError> {
    let preamble = read_preamble(buf)?;
    parse_rows(buf, preamble, schema, game)
}

fn parse_rows(buf: &[u8], preamble: Preamble, schema: &DbVersion, game: Option<&str>) -> Result<ParsedTable, DbError> {
    if let Some(v) = preamble.version {
        if v != schema.version {
            let ctx = game.map(|g| format!(" for {g}")).unwrap_or_default();
            return err(format!("DB table declares version {v}, but explicit schema version {} was provided{ctx}", schema.version));
        }
    }
    if schema.fields.is_empty() && preamble.row_count > 0 {
        return err("Cannot parse DB rows with an empty schema");
    }
    // None means NaN in TypeScript, which makes the fit check below false.
    let minimum: Option<usize> = schema.fields.iter().try_fold(0usize, |sum, f| f.field_type.min_bytes().map(|n| sum + n));
    let data_position = preamble.data_position();
    if let Some(min) = minimum {
        if min > 0 && (preamble.row_count as f64) > (buf.len() - data_position) as f64 / min as f64 {
            return err(format!("DB row count {} cannot fit in the remaining payload", preamble.row_count));
        }
    }
    let mut position = data_position;
    let mut rows = Vec::with_capacity((preamble.row_count as usize).min(buf.len()));
    for _ in 0..preamble.row_count {
        let mut cells = Vec::with_capacity(schema.fields.len());
        for (field_index, field) in schema.fields.iter().enumerate() {
            let start = position;
            let (value, next) = parse_field(buf, position, &field.field_type)?;
            position = next;
            cells.push(Cell { field_index, range: start..position, value });
        }
        rows.push(cells);
    }
    Ok(ParsedTable { preamble, rows, trailing: position..buf.len() })
}

/// The LOC schema (`LocFields` in `src/packFileTypes.ts`): key and text StringU16, tooltip Boolean.
pub fn loc_version() -> DbVersion {
    let field = |name: &str, field_type: FieldType| DbField { name: name.to_string(), field_type, is_key: true, is_reference: None };
    DbVersion {
        version: 1,
        fields: vec![field("key", FieldType::StringU16), field("text", FieldType::StringU16), field("tooltip", FieldType::Boolean)],
    }
}

/// Port of `parseLocTable`. Rows are parsed from the same synthetic buffer TypeScript builds
/// (flag byte plus everything after the row-count field's header), so positions inside error
/// messages match; cell ranges are then shifted back onto `buf`.
pub fn parse_loc_table(buf: &[u8]) -> Result<ParsedTable, DbError> {
    require(buf, 0, 14, "LOC header")?;
    if buf[0] != 0xff || buf[1] != 0xfe {
        return err("LOC header has no FF FE marker");
    }
    // Node's "ascii" decoding clears the high bit of every byte.
    if buf[2..5].iter().map(|b| b & 0x7f).collect::<Vec<_>>() != b"LOC" {
        return err("LOC header marker is invalid");
    }
    let version = i32::from_le_bytes(le32(buf, 6));
    if version != 1 {
        return err(format!("Unsupported LOC version {version}"));
    }
    let mut synthetic = Vec::with_capacity(buf.len() - 9);
    synthetic.push(buf[5]);
    synthetic.extend_from_slice(&buf[10..]);
    let mut parsed = parse_db_table(&synthetic, &loc_version())?;
    let shift = |r: &Range<usize>| r.start + 9..r.end + 9;
    for cell in parsed.rows.iter_mut().flatten() {
        cell.range = shift(&cell.range);
    }
    parsed.trailing = shift(&parsed.trailing);
    parsed.preamble = Preamble { guid: None, version: Some(version), bytes_len: 10, row_count: parsed.preamble.row_count };
    Ok(parsed)
}

fn node_range_error(max: usize, received: usize) -> DbError {
    DbError(format!("The value of \"value\" is out of range. It must be >= 0 and <= {max}. Received {received}"))
}

/// Appends the bytes `serializeSchemaFieldToBuffer` writes for a field of type `ty`.
pub fn serialize_cell(ty: &FieldType, value: &CellValue, out: &mut Vec<u8>) -> Result<(), DbError> {
    fn string_u8(s: &str, out: &mut Vec<u8>) -> Result<(), DbError> {
        if s.len() > 0xffff {
            return Err(node_range_error(0xffff, s.len()));
        }
        out.extend_from_slice(&(s.len() as u16).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        Ok(())
    }
    match (ty, value) {
        (FieldType::Boolean, CellValue::Boolean(v)) => out.push(*v),
        (FieldType::I16, CellValue::I16(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::I32 | FieldType::ColourRGB, CellValue::I32(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::I64, CellValue::I64(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::F32, CellValue::F32(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::F64, CellValue::F64(v)) => out.extend_from_slice(&v.to_le_bytes()),
        (FieldType::StringU8, CellValue::StringU8(s)) => string_u8(s, out)?,
        (FieldType::OptionalStringU8, CellValue::OptionalStringU8(None)) => out.push(0),
        (FieldType::OptionalStringU8, CellValue::OptionalStringU8(Some(s))) => {
            out.push(1);
            string_u8(s, out)?;
        }
        (FieldType::StringU16, CellValue::StringU16(units)) => {
            if units.len() > 0xffff {
                return err(format!("StringU16 value is too long: {}", units.len()));
            }
            out.extend_from_slice(&(units.len() as u16).to_le_bytes());
            for u in units {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        (ty, _) => return err(format!("Value does not match DB field type {}", ty.name())),
    }
    Ok(())
}

/// A cell in a rewritten row: copy the original bytes, or serialize a new value.
#[derive(Debug, Clone, PartialEq)]
pub enum RowCell {
    Original(Range<usize>),
    Value(CellValue),
}

fn push_original(src: &[u8], range: &Range<usize>, out: &mut Vec<u8>) -> Result<(), DbError> {
    match src.get(range.clone()) {
        Some(bytes) => {
            out.extend_from_slice(bytes);
            Ok(())
        }
        None => err(format!("Original cell range {}..{} is outside the source buffer", range.start, range.end)),
    }
}

fn write_row_count(src: &[u8], table: &ParsedTable, count: usize, out: &mut Vec<u8>) {
    if count as i64 == i64::from(table.preamble.row_count) {
        out.extend_from_slice(&src[table.preamble.row_count_range()]);
    } else {
        out.extend_from_slice(&(count as i32).to_le_bytes());
    }
}

/// Port of `rewriteDbTableRows`: preamble, row count and trailing bytes are copied verbatim.
pub fn rewrite_rows(src: &[u8], table: &ParsedTable, schema: &DbVersion, rows: &[Vec<RowCell>]) -> Result<Vec<u8>, DbError> {
    if rows.len() > 0x7fff_ffff {
        return err("DB table row count exceeds the format limit");
    }
    let mut out = Vec::with_capacity(src.len());
    out.extend_from_slice(&src[..table.preamble.bytes_len]);
    write_row_count(src, table, rows.len(), &mut out);
    for (row_index, row) in rows.iter().enumerate() {
        if row.len() != schema.fields.len() {
            return err(format!("Row {row_index} has {} cells; schema requires {}", row.len(), schema.fields.len()));
        }
        for (field_index, cell) in row.iter().enumerate() {
            match cell {
                RowCell::Original(range) => push_original(src, range, &mut out)?,
                RowCell::Value(v) => serialize_cell(&schema.fields[field_index].field_type, v, &mut out)?,
            }
        }
    }
    out.extend_from_slice(&src[table.trailing.clone()]);
    Ok(out)
}

/// A `DbCellPatch`. Indices are f64 so non-integers hit the TypeScript validation messages.
#[derive(Debug, Clone, PartialEq)]
pub struct CellPatch {
    pub row_index: f64,
    pub field_index: f64,
    pub value: CellValue,
}

/// `${number}` as JavaScript prints it, for the cases that can occur here.
pub fn js_number(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        format!("{v}")
    }
}

/// Port of `patchDbTableCells`.
pub fn patch_cells(src: &[u8], table: &ParsedTable, schema: &DbVersion, patches: &[CellPatch]) -> Result<Vec<u8>, DbError> {
    use std::collections::HashMap;
    let mut by_cell: HashMap<(usize, usize), &CellValue> = HashMap::new();
    for patch in patches {
        let (r, f) = (patch.row_index, patch.field_index);
        if r.fract() != 0.0 || !r.is_finite() || r < 0.0 || r >= table.rows.len() as f64 {
            return err(format!("DB row index {} is outside the parsed table", js_number(r)));
        }
        if f.fract() != 0.0 || !f.is_finite() || f < 0.0 || f >= schema.fields.len() as f64 {
            return err(format!("DB field index {} is outside the parsed schema", js_number(f)));
        }
        if by_cell.insert((r as usize, f as usize), &patch.value).is_some() {
            return err(format!("Duplicate DB cell patch for {}:{}", js_number(r), js_number(f)));
        }
    }
    let mut out = Vec::with_capacity(src.len());
    out.extend_from_slice(&src[..table.preamble.bytes_len]);
    write_row_count(src, table, table.rows.len(), &mut out);
    for (row_index, row) in table.rows.iter().enumerate() {
        for cell in row {
            match by_cell.get(&(row_index, cell.field_index)) {
                Some(v) => serialize_cell(&schema.fields[cell.field_index].field_type, v, &mut out)?,
                None => push_original(src, &cell.range, &mut out)?,
            }
        }
    }
    out.extend_from_slice(&src[table.trailing.clone()]);
    Ok(out)
}
