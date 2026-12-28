//! Compares one table file with vanilla and finds the rows another file overrides.
//!
//! These are two questions with separate answers. What the file changes is about the vanilla row of the same key;
//! whether a row takes effect is about the names of all files that hold the key, whichever pack they are in.
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use whmm_core::db::{Cell, CellValue, DbField, FieldType};

use super::sources::{PackOrigin, ToolTable, ALL_ORIGINS};
use super::Sources;
use crate::error::CommandError;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompareTableArgs {
    /// `units_tables`.
    pub table: String,
    /// `db\units_tables\my_mod`.
    pub file_path: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompareTableResult {
    /// False when the table has no key fields: rows cannot be matched and everything else is empty.
    pub has_keys: bool,
    /// Rows whose key vanilla does not have.
    pub new_rows: Vec<usize>,
    pub changed_rows: Vec<ChangedRow>,
    /// Rows without a vanilla row, when a vanilla file could not be compared completely: they may not be new.
    pub unknown_rows: Vec<usize>,
    pub overrides: Vec<Override>,
    /// Files whose rows could not (all) be compared.
    pub skipped_files: Vec<SkippedFile>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangedRow {
    pub row: usize,
    pub cells: Vec<ChangedCell>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangedCell {
    pub col: usize,
    /// The vanilla value as `parseEditedCellValue` reads it for the open file's column.
    pub vanilla: String,
}

/// Rows whose key another file also has, and that the file name does not decide in the open file's favour.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Override {
    /// More than one when several packs have a file of this name.
    pub pack_labels: Vec<String>,
    pub file_path: String,
    /// False when the files have the same name: the name then does not tell which row the game takes.
    pub is_certain: bool,
    pub rows: Vec<usize>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkippedFile {
    pub pack_label: String,
    pub file_path: String,
}

/// A cell's value without its storage type, which can differ between schema versions.
#[derive(Debug, PartialEq, Eq, Hash)]
enum Plain<'a> {
    Int(i64),
    /// Bits of a number that is not an integer.
    Float(u64),
    Text(Cow<'a, str>),
}

fn plain(value: &CellValue) -> Plain<'_> {
    let float = |value: f64| {
        let int = value as i64;
        if int as f64 == value { Plain::Int(int) } else { Plain::Float(value.to_bits()) }
    };
    match value {
        CellValue::Boolean(value) => Plain::Int(i64::from(*value)),
        CellValue::I16(value) => Plain::Int(i64::from(*value)),
        CellValue::I32(value) => Plain::Int(i64::from(*value)),
        CellValue::I64(value) => Plain::Int(*value),
        CellValue::F32(value) => float(f64::from(*value)),
        CellValue::F64(value) => float(*value),
        CellValue::StringU8(text) => Plain::Text(Cow::Borrowed(text)),
        // The viewer cannot tell an absent string from an empty one, or turn one into the other.
        CellValue::OptionalStringU8(text) => Plain::Text(Cow::Borrowed(text.as_deref().unwrap_or_default())),
        CellValue::StringU16(units) => Plain::Text(Cow::Owned(String::from_utf16_lossy(units))),
    }
}

fn same_value(a: &CellValue, b: &CellValue) -> bool {
    match (a, b) {
        (CellValue::F32(single), CellValue::F64(double)) | (CellValue::F64(double), CellValue::F32(single)) => {
            *single == *double as f32
        }
        _ => a == b || plain(a) == plain(b),
    }
}

/// The value as a person would type it into a column of type `target`, at full precision (`resolvedKeyValue` rounds
/// floats to three decimals).
fn typed_text(value: &CellValue, target: &FieldType) -> String {
    match (value, plain(value)) {
        (_, Plain::Int(value)) if *target == FieldType::Boolean => (value != 0).to_string(),
        (CellValue::F32(value), _) => value.to_string(),
        (CellValue::F64(value), _) => value.to_string(),
        (_, Plain::Int(value)) => value.to_string(),
        (_, Plain::Float(bits)) => f64::from_bits(bits).to_string(),
        (_, Plain::Text(text)) => text.into_owned(),
    }
}

/// How the game orders the files of a table: the first one that has a key provides its row.
fn name_rank(file_name: &str) -> Vec<u16> {
    file_name.replace('/', "\\").to_lowercase().encode_utf16().collect()
}

fn rows_of(file: &ToolTable) -> &[Vec<Cell>] {
    file.data.table.as_ref().map_or(&[], |table| &table.rows)
}

/// The columns of `names` in `fields`; `None` when these are not exactly the key fields of this version, as a key of
/// other fields does not identify the same rows.
fn key_columns(fields: &[DbField], names: &[&str]) -> Option<Vec<usize>> {
    if fields.iter().filter(|field| field.is_key).count() != names.len() {
        return None;
    }
    names.iter().map(|name| fields.iter().position(|field| field.is_key && field.name == *name)).collect()
}

fn row_key<'c>(cells: &'c [Cell], columns: &[usize]) -> Option<Vec<Plain<'c>>> {
    columns.iter().map(|&column| Some(plain(&cells.get(column)?.value))).collect()
}

struct OtherFile {
    file: ToolTable,
    rank: Vec<u16>,
    /// For each column of the open file, the column of the same name in this file.
    columns: Vec<Option<usize>>,
    /// Rows of this file by the first row of the open file that has their key.
    rows: HashMap<usize, Vec<usize>>,
}

/// The columns in which `row` differs from the vanilla row, up to `limit` of them.
fn differing_columns(row: &[Cell], vanilla: &[Cell], columns: &[Option<usize>], limit: usize) -> Vec<usize> {
    let differs = |&column: &usize| {
        let vanilla = columns[column].and_then(|column| vanilla.get(column));
        vanilla.is_some_and(|vanilla| !same_value(&row[column].value, &vanilla.value))
    };
    (0..row.len().min(columns.len())).filter(differs).take(limit).collect()
}

pub(crate) fn compare_table(sources: &Sources<'_>, args: &CompareTableArgs) -> Result<CompareTableResult, CommandError> {
    let rank = name_rank(&args.file_path);
    let mut files = sources.tables(&args.table, ALL_ORIGINS);
    let position = files
        .iter()
        .position(|file| file.pack.origin == PackOrigin::Current && name_rank(&file.file_name) == rank)
        .ok_or_else(|| CommandError::invalid_args(format!("{} is not in the pack", args.file_path)))?;
    let own = files.remove(position);
    let Some(version) = own.version(sources.schema(), &args.table) else {
        let reason = own.data.error.clone().unwrap_or_else(|| "The table could not be read".to_owned());
        return Err(CommandError::internal(reason));
    };
    let fields = &version.db.fields;
    let own_key_columns: Vec<usize> = (0..fields.len()).filter(|&column| fields[column].is_key).collect();
    if own_key_columns.is_empty() {
        return Ok(CompareTableResult::default());
    }
    let key_names: Vec<&str> = own_key_columns.iter().map(|&column| fields[column].name.as_str()).collect();

    // Every key of the open file, numbered by the first row that has it.
    let own_rows = rows_of(&own);
    let mut keys: HashMap<Vec<Plain<'_>>, usize> = HashMap::with_capacity(own_rows.len());
    let mut row_keys = Vec::with_capacity(own_rows.len());
    for (row, cells) in own_rows.iter().enumerate() {
        let key = row_key(cells, &own_key_columns)
            .ok_or_else(|| CommandError::internal("A row of the table is not complete"))?;
        row_keys.push(*keys.entry(key).or_insert(row));
    }

    let mut result = CompareTableResult { has_keys: true, ..Default::default() };
    let mut is_vanilla_complete = true;
    let mut others = Vec::new();
    for file in files {
        let other_fields = file.version(sources.schema(), &args.table).map(|version| &version.db.fields);
        let columns = other_fields.and_then(|fields| key_columns(fields, &key_names));
        if columns.is_none() || file.data.error.is_some() {
            is_vanilla_complete &= file.pack.origin != PackOrigin::Vanilla;
            let (pack_label, file_path) = (file.pack.label.clone(), file.file_name.clone());
            result.skipped_files.push(SkippedFile { pack_label, file_path });
        }
        let (Some(other_fields), Some(key_columns)) = (other_fields, columns) else { continue };
        let mut rows: HashMap<usize, Vec<usize>> = HashMap::new();
        for (row, cells) in rows_of(&file).iter().enumerate() {
            if let Some(&key) = row_key(cells, &key_columns).and_then(|key| keys.get(&key)) {
                rows.entry(key).or_default().push(row);
            }
        }
        let columns =
            fields.iter().map(|field| other_fields.iter().position(|other| other.name == field.name)).collect();
        others.push(OtherFile { rank: name_rank(&file.file_name), columns, rows, file });
    }
    // Stable, so files of the same name stay in pack order.
    others.sort_by(|a, b| a.rank.cmp(&b.rank));

    let mut overrides: BTreeMap<Vec<usize>, Vec<usize>> = BTreeMap::new();
    for (row, cells) in own_rows.iter().enumerate() {
        let key = row_keys[row];
        let mut with_key = others.iter().enumerate().filter(|(_, other)| other.rows.contains_key(&key));

        // The first file name decides; the open file's own name is the last one that matters.
        if let Some((_, winner)) = with_key.clone().next().filter(|(_, other)| other.rank <= rank) {
            let same_name = with_key.clone().filter(|(_, other)| other.rank == winner.rank).map(|(index, _)| index);
            overrides.entry(same_name.collect()).or_default().push(row);
        }

        let Some((_, vanilla)) = with_key.find(|(_, other)| other.file.pack.origin == PackOrigin::Vanilla) else {
            if is_vanilla_complete { &mut result.new_rows } else { &mut result.unknown_rows }.push(row);
            continue;
        };
        // Vanilla repeats some keys within a file, where the schema's key fields are not the whole key. The most
        // similar row is then the one this row was made from.
        let vanilla_rows = rows_of(&vanilla.file);
        let mut closest: Option<(Vec<usize>, usize)> = None;
        for &candidate in &vanilla.rows[&key] {
            let limit = closest.as_ref().map_or(usize::MAX, |(columns, _)| columns.len());
            if limit == 0 {
                break;
            }
            let differing = differing_columns(cells, &vanilla_rows[candidate], &vanilla.columns, limit);
            if differing.len() < limit {
                closest = Some((differing, candidate));
            }
        }
        let Some((differing, vanilla_row)) = closest else { continue };
        if differing.is_empty() {
            continue;
        }
        let cells = differing.into_iter().filter_map(|col| {
            let value = &vanilla_rows[vanilla_row][vanilla.columns[col]?].value;
            Some(ChangedCell { col, vanilla: typed_text(value, &fields[col].field_type) })
        });
        result.changed_rows.push(ChangedRow { row, cells: cells.collect() });
    }

    result.overrides = overrides
        .into_iter()
        .map(|(winners, rows)| Override {
            pack_labels: winners.iter().map(|&index| others[index].file.pack.label.clone()).collect(),
            file_path: others[winners[0]].file.file_name.clone(),
            is_certain: others[winners[0]].rank != rank,
            rows,
        })
        .collect();
    Ok(result)
}

#[cfg(test)]
#[path = "compare_tests.rs"]
mod tests;
