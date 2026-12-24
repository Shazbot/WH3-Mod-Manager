//! The RPFM TSV export text (`buildRpfmTsvContent` of `utility/rpfmTsv.ts` with `formatting: "rpfm"`, which is all
//! the headless tools use).
use whmm_core::db::{CellValue, FieldType};
use whmm_core::js::{number_to_string, to_fixed};

use crate::tables::{field_extras, LoadedTable};

/// `Number(value)` of a numeric cell.
fn number(value: &CellValue) -> f64 {
    match value {
        CellValue::Boolean(v) => f64::from(*v),
        CellValue::I16(v) => f64::from(*v),
        CellValue::I32(v) => f64::from(*v),
        CellValue::I64(v) => *v as f64,
        CellValue::F32(v) => f64::from(*v),
        CellValue::F64(v) => *v,
        _ => 0.0,
    }
}

/// `value >>> 0` for a finite number.
fn to_uint32(value: f64) -> u32 {
    if value.is_finite() {
        value.trunc().rem_euclid(4_294_967_296.0) as u32
    } else {
        0
    }
}

fn text(value: &CellValue) -> String {
    match value {
        CellValue::Boolean(v) => (*v != 0).to_string(),
        CellValue::I16(v) => v.to_string(),
        CellValue::I32(v) => v.to_string(),
        CellValue::I64(v) => v.to_string(),
        CellValue::F32(_) | CellValue::F64(_) => to_fixed(number(value), 4),
        CellValue::StringU8(text) => text.clone(),
        CellValue::OptionalStringU8(text) => text.clone().unwrap_or_default(),
        CellValue::StringU16(units) => String::from_utf16_lossy(units),
    }
}

/// One cell. RPFM escapes the control characters of a loc twice.
fn cell(field_type: &FieldType, value: &CellValue, is_loc: bool) -> String {
    let raw = match field_type {
        FieldType::ColourRGB => format!("{:06X}", to_uint32(number(value))),
        _ => text(value),
    };
    let prefix = if is_loc { "\\\\" } else { "\\" };
    if !raw.contains(['\n', '\r', '\t']) {
        return raw;
    }
    raw.replace('\n', &format!("{prefix}n"))
        .replace('\r', &format!("{prefix}r"))
        .replace('\t', &format!("{prefix}t"))
}

enum Source {
    Field(usize),
    /// The fields of one colour, red, green and blue.
    Colour(Vec<usize>),
}

struct Column {
    name: String,
    is_key: bool,
    source: Source,
}

/// `name.replace(/(?:red|green|blue|r|g|b)$/i, "")`.
fn colour_prefix(name: &str) -> &str {
    // The leftmost match ends the string, so the longest suffix wins.
    for suffix in ["green", "blue", "red", "r", "g", "b"] {
        if let Some(at) = name.len().checked_sub(suffix.len()) {
            if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(suffix) {
                return &name[..at];
            }
        }
    }
    name
}

fn columns(table: &LoadedTable) -> Result<Vec<Column>, String> {
    let fields = &table.version.fields;
    let extras = match table.is_loc {
        true => Vec::new(),
        false => field_extras(&table.table, table.version.version),
    };
    let mut columns = Vec::new();
    // Colour groups by number, each channel with its order.
    let mut colours: Vec<(f64, Vec<(usize, f64)>)> = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        match extras.get(index).and_then(|e| e.is_part_of_colour) {
            Some(group) => {
                let order = extras[index].ca_order;
                match colours.iter_mut().find(|(g, _)| *g == group) {
                    Some((_, channels)) => channels.push((index, order)),
                    None => colours.push((group, vec![(index, order)])),
                }
            }
            None => columns.push(Column {
                name: field.name.clone(),
                is_key: field.is_key,
                source: Source::Field(index),
            }),
        }
    }
    colours.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (group, mut channels) in colours {
        let group = number_to_string(group);
        if channels.len() != 3 {
            return Err(format!(
                "Invalid RGB colour group {group} in {}",
                table.table
            ));
        }
        let prefixes: Vec<&str> = channels
            .iter()
            .map(|(index, _)| colour_prefix(&fields[*index].name))
            .collect();
        let name = match prefixes[0] {
            prefix if !prefix.is_empty() && prefixes.iter().all(|p| *p == prefix) => {
                format!("{prefix}hex")
            }
            _ => format!("unnamed colour group_{group}"),
        };
        channels.sort_by(|a, b| a.1.total_cmp(&b.1));
        columns.push(Column {
            name,
            is_key: false,
            source: Source::Colour(channels.into_iter().map(|(index, _)| index).collect()),
        });
    }
    Ok(columns)
}

/// The export of a loaded table; `packed_path` goes into the metadata line. The error is a colour group that does
/// not have three channels.
pub fn export(
    packed_path: &str,
    table_name: &str,
    table: &LoadedTable,
    keys_first: bool,
) -> Result<String, String> {
    let is_loc = packed_path.to_lowercase().ends_with(".loc");
    let mut columns = columns(table)?;
    if keys_first {
        columns.sort_by_key(|column| !column.is_key);
    }
    let (name, version) = match is_loc {
        true => ("Loc", whmm_core::db::loc_version().version),
        false => (table_name, table.version.version),
    };
    let mut out = columns
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join("\t");
    out.push('\n');
    out.push_str(&format!(
        "#{name};{version};{}",
        packed_path.replace('\\', "/")
    ));
    out.extend(std::iter::repeat_n('\t', columns.len().saturating_sub(1)));
    out.push('\n');
    let fields = &table.version.fields;
    for row in &table.parsed.rows {
        for (position, column) in columns.iter().enumerate() {
            if position > 0 {
                out.push('\t');
            }
            match &column.source {
                Source::Field(index) => {
                    if let Some(value) = row.get(*index) {
                        out.push_str(&cell(&fields[*index].field_type, &value.value, is_loc));
                    }
                }
                Source::Colour(channels) => {
                    for index in channels {
                        let value = row.get(*index).map_or(0.0, |c| number(&c.value));
                        out.push_str(&format!("{:02X}", to_uint32(value) & 255));
                    }
                }
            }
        }
        out.push('\n');
    }
    Ok(out)
}
