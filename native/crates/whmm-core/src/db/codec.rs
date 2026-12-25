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

/// How `StringU8` bytes and loose flags are read. `Gui` mirrors `parseTypeBuffer` in `packFileSerializer.ts`
/// (`{ strict: false, legacyGuiEncoding: true }`): Latin-1 fallback for invalid UTF-8, any Boolean byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseMode {
    Strict,
    Gui,
}

/// `decodeLegacyGuiStringU8`: strict UTF-8 (BOM kept), else Latin-1.
pub fn decode_legacy_gui_string_u8(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
    }
}

fn read_string_u8(buf: &[u8], at: usize, mode: ParseMode) -> Result<(String, usize), DbError> {
    require(buf, at, 2, "StringU8 length")?;
    let len = le16(buf, at) as usize;
    require(buf, at + 2, len, "StringU8 data")?;
    let bytes = &buf[at + 2..at + 2 + len];
    if mode == ParseMode::Gui {
        return Ok((decode_legacy_gui_string_u8(bytes), at + 2 + len));
    }
    // Strict UTF-8, BOM kept: same acceptance set as TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).
    let s = std::str::from_utf8(bytes).map_err(|_| DbError(INVALID_UTF8.to_string()))?;
    Ok((s.to_string(), at + 2 + len))
}

/// Port of `parseTypeBufferExact` (strict, UTF-8). Returns the value and the next position.
pub fn parse_field(buf: &[u8], pos: usize, ty: &FieldType) -> Result<(CellValue, usize), DbError> {
    parse_field_mode(buf, pos, ty, ParseMode::Strict)
}

/// `parse_field` with an explicit mode. In `Gui` mode an `OptionalStringU8` flag above 1 is still an error
/// (the TS GUI keeps the raw flag byte, which `CellValue` cannot hold; such a cell must stay `RowCell::Original`).
pub fn parse_field_mode(buf: &[u8], pos: usize, ty: &FieldType, mode: ParseMode) -> Result<(CellValue, usize), DbError> {
    let name = ty.name();
    match ty {
        FieldType::Boolean => {
            require(buf, pos, 1, name)?;
            let v = buf[pos];
            if v > 1 && mode == ParseMode::Strict {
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
            let (s, next) = read_string_u8(buf, pos, mode)?;
            Ok((CellValue::StringU8(s), next))
        }
        FieldType::OptionalStringU8 => {
            require(buf, pos, 1, name)?;
            let exists = buf[pos];
            if exists > 1 {
                return err(format!("Invalid OptionalStringU8 flag {exists} at {pos}"));
            }
            if exists == 1 {
                let (s, next) = read_string_u8(buf, pos + 1, mode)?;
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
    parse_rows(buf, preamble, schema, game, ParseMode::Strict)
}

/// The GUI parse: rows are read under `schema` without the version-match and row-fit checks (the GUI selects the
/// version itself and reads `rowCount` rows), with Latin-1 fallback for `StringU8`. Unlike the GUI, a table that
/// fails part way is an error instead of a partial table.
pub fn parse_db_table_gui(buf: &[u8], schema: &DbVersion) -> Result<ParsedTable, DbError> {
    let preamble = read_preamble(buf)?;
    parse_rows(buf, preamble, schema, None, ParseMode::Gui)
}

/// A GUI-parsed table that may have stopped early (see [`parse_db_table_gui_partial`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PartialTable {
    /// The preamble and the rows that were read completely; `trailing` starts where the last complete row ends.
    pub table: ParsedTable,
    /// Why reading stopped before `row_count` rows, with the message of the failing cell. `None` for a complete table.
    pub error: Option<DbError>,
    /// Cells read from the row that stopped early; the GUI keeps these raw cells in its flat schemaFields array.
    pub partial_row: Vec<Cell>,
}

/// The GUI parse that keeps what it read: like [`parse_db_table_gui`] but a row that fails part way ends the table
/// instead of failing it. `rows` holds the complete rows read before the failure (the failing row's cells are
/// dropped, as `chunkSchemaIntoRows` drops a short trailing row in the TypeScript view) and `error` says why it
/// stopped. Only an unreadable preamble is an `Err`.
///
/// One more difference from [`parse_db_table_gui`]: an `OptionalStringU8` flag above 1 is not an error. The TypeScript
/// GUI keeps the raw flag byte and reads no string, which `CellValue` cannot hold, so the cell is
/// `OptionalStringU8(None)` whose one byte `range` still holds the raw flag.
pub fn parse_db_table_gui_partial(buf: &[u8], schema: &DbVersion) -> Result<PartialTable, DbError> {
    let preamble = read_preamble(buf)?;
    let position = preamble.data_position();
    Ok(read_rows_partial(buf, preamble, schema, position))
}

/// `readLoc`'s reading of a loc file (header marker bytes checked, the version field not), keeping the rows read
/// before a failure like [`parse_db_table_gui_partial`]. A bad header is an `Err` (`readLoc` skips such a file).
pub fn parse_loc_table_gui_partial(buf: &[u8]) -> Result<PartialTable, DbError> {
    if buf.len() < 14 {
        return err("LOC header is truncated");
    }
    if buf[0] != 0xff || buf[1] != 0xfe {
        return err("LOC header has no FF FE marker");
    }
    if buf[2..5] != *b"LOC" {
        return err("LOC header marker is invalid");
    }
    let row_count = i32::from_le_bytes(le32(buf, 10));
    let preamble = Preamble { guid: None, version: Some(i32::from_le_bytes(le32(buf, 6))), bytes_len: 10, row_count: row_count.max(0) };
    Ok(read_rows_partial(buf, preamble, &loc_version(), 14))
}

fn read_rows_partial(buf: &[u8], preamble: Preamble, schema: &DbVersion, start: usize) -> PartialTable {
    let mut position = start;
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut error = None;
    let mut partial_row = Vec::new();
    if !schema.fields.is_empty() {
        rows.reserve((preamble.row_count as usize).min(buf.len() / schema.fields.iter().filter_map(|f| f.field_type.min_bytes()).sum::<usize>().max(1)));
        'rows: for _ in 0..preamble.row_count {
            let mut cells = Vec::with_capacity(schema.fields.len());
            let mut next_position = position;
            for (field_index, field) in schema.fields.iter().enumerate() {
                let at = next_position;
                if field.field_type == FieldType::OptionalStringU8 && at < buf.len() && buf[at] > 1 {
                    cells.push(Cell { field_index, range: at..at + 1, value: CellValue::OptionalStringU8(None) });
                    next_position = at + 1;
                    continue;
                }
                match parse_field_mode(buf, at, &field.field_type, ParseMode::Gui) {
                    Ok((value, next)) => {
                        cells.push(Cell { field_index, range: at..next, value });
                        next_position = next;
                    }
                    Err(e) => {
                        partial_row = cells;
                        error = Some(e);
                        break 'rows;
                    }
                }
            }
            position = next_position;
            rows.push(cells);
        }
    }
    PartialTable { table: ParsedTable { preamble, rows, trailing: position..buf.len() }, error, partial_row }
}

fn parse_rows(buf: &[u8], preamble: Preamble, schema: &DbVersion, game: Option<&str>, mode: ParseMode) -> Result<ParsedTable, DbError> {
    let strict = mode == ParseMode::Strict;
    if let Some(v) = preamble.version.filter(|_| strict) {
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
    if let Some(min) = minimum.filter(|_| strict) {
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
            let (value, next) = parse_field_mode(buf, position, &field.field_type, mode)?;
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
    parse_loc_table_mode(buf, ParseMode::Strict)
}

/// `parse_loc_table` with the GUI reading rules (loc has no `StringU8`, so only the Boolean byte differs).
pub fn parse_loc_table_gui(buf: &[u8]) -> Result<ParsedTable, DbError> {
    parse_loc_table_mode(buf, ParseMode::Gui)
}

fn parse_loc_table_mode(buf: &[u8], mode: ParseMode) -> Result<ParsedTable, DbError> {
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
    let loc = loc_version();
    let preamble = read_preamble(&synthetic)?;
    let mut parsed = parse_rows(&synthetic, preamble, &loc, None, mode)?;
    let shift = |r: &Range<usize>| r.start + 9..r.end + 9;
    for cell in parsed.rows.iter_mut().flatten() {
        cell.range = shift(&cell.range);
    }
    parsed.trailing = shift(&parsed.trailing);
    parsed.preamble = Preamble { guid: None, version: Some(version), bytes_len: 10, row_count: parsed.preamble.row_count };
    Ok(parsed)
}


/// Appends the bytes `serializeSchemaFieldToBuffer` writes for a field of type `ty`.
pub fn serialize_cell(ty: &FieldType, value: &CellValue, out: &mut Vec<u8>) -> Result<(), DbError> {
    // The u16 length is the UTF-8 byte length (TS master: `${type} value is too long: N bytes`).
    fn string_u8(ty: &str, s: &str, out: &mut Vec<u8>) -> Result<(), DbError> {
        if s.len() > 0xffff {
            return err(format!("{ty} value is too long: {} bytes", s.len()));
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
        (FieldType::StringU8, CellValue::StringU8(s)) => string_u8("StringU8", s, out)?,
        (FieldType::OptionalStringU8, CellValue::OptionalStringU8(None)) => out.push(0),
        (FieldType::OptionalStringU8, CellValue::OptionalStringU8(Some(s))) => {
            out.push(1);
            string_u8("OptionalStringU8", s, out)?;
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

// Not core::js `number_to_string`: Display form, so no exponents, and -0 is "-0".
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

/// What precedes the row count of a from-scratch DB table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbHeader {
    /// Verbatim preamble bytes (markers and flag, everything before the row count); wins over the other fields.
    /// This is what the GUI writes for a table it parsed (`dbPreamble`).
    pub preamble: Option<Vec<u8>>,
    /// GUID as UTF-16 code units. TS never builds a GUID, it only keeps `dbPreamble`; pack GUIDs are UTF-16 text.
    pub guid: Option<Vec<u16>>,
    /// Version marker and i32, written when set (GUI: `packFile.version`).
    pub version: Option<i32>,
    /// The table flag byte after the markers (TS writes 1).
    pub table_flag: u8,
}

impl Default for DbHeader {
    fn default() -> Self {
        Self { preamble: None, guid: None, version: None, table_flag: 1 }
    }
}

fn write_row_count_value(count: usize, out: &mut Vec<u8>) -> Result<(), DbError> {
    if count > 0x7fff_ffff {
        return err("DB table row count exceeds the format limit");
    }
    out.extend_from_slice(&(count as i32).to_le_bytes());
    Ok(())
}

/// From-scratch DB table, byte-identical to `serializePackFileDataToBuffer` / `serializeDbTable` for a table
/// without trailing bytes. Rows must match the schema width (messages from `serializeDbTable`).
pub fn encode_db_table(header: &DbHeader, schema: &DbVersion, rows: &[Vec<CellValue>]) -> Result<Vec<u8>, DbError> {
    if schema.fields.is_empty() && !rows.is_empty() {
        return err("Cannot serialize rows with an empty schema");
    }
    for (row_index, row) in rows.iter().enumerate() {
        if row.len() != schema.fields.len() {
            return err(format!("Row {row_index} has {} fields; schema requires {}", row.len(), schema.fields.len()));
        }
    }
    let mut out = encode_db_table_header(header, rows.len())?;
    for row in rows {
        for (cell, field) in row.iter().zip(&schema.fields) {
            serialize_cell(&field.field_type, cell, &mut out)?;
        }
    }
    Ok(out)
}

/// Encodes the preamble and row count for a DB table, including when cells are already encoded.
pub fn encode_db_table_header(header: &DbHeader, row_count: usize) -> Result<Vec<u8>, DbError> {
    let mut out = Vec::new();
    if let Some(p) = &header.preamble {
        out.extend_from_slice(p);
    } else {
        if let Some(guid) = &header.guid {
            if guid.len() > i16::MAX as usize {
                return err(format!("DB GUID is too long: {}", guid.len()));
            }
            out.extend_from_slice(&GUID_MARKER);
            out.extend_from_slice(&(guid.len() as u16).to_le_bytes());
            for u in guid {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        if let Some(version) = header.version {
            out.extend_from_slice(&VERSION_MARKER);
            out.extend_from_slice(&version.to_le_bytes());
        }
        out.push(header.table_flag);
    }
    write_row_count_value(row_count, &mut out)?;
    Ok(out)
}

/// From-scratch LOC table: `FF FE 'LOC' 00`, version 1, row count, then key, text, tooltip per row.
pub fn encode_loc_table(rows: &[Vec<CellValue>]) -> Result<Vec<u8>, DbError> {
    let schema = loc_version();
    let mut out = vec![0xff, 0xfe, 0x4c, 0x4f, 0x43, 0x00];
    out.extend_from_slice(&1i32.to_le_bytes());
    let body = encode_db_table(&DbHeader { preamble: Some(Vec::new()), ..DbHeader::default() }, &schema, rows)?;
    out.extend_from_slice(&body);
    Ok(out)
}
