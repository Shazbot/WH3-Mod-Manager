//! Checks the tables of a pack for problems.
//!
//! The schema is not always right about references and keys, and vanilla breaks its own rules in places. So everything
//! found is first held against vanilla: what vanilla does too is not the modder's mistake.
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use whmm_core::db::{DbField, FieldType};

use super::keys::column_values;
use super::names::{LocEntry, NameLookup};
use super::sources::{PackOrigin, ToolTable, ALL_ORIGINS};
use super::Sources;
use crate::error::CommandError;
use crate::pack_view::ViewVersion;
use crate::packs::parse_db_table_path;

/// Listed problems of one kind and severity. The counts are always complete.
const MAX_LISTED: usize = 400;
/// Vanilla rows looked at to decide whether a localised field normally has a text.
const LOC_SAMPLE_ROWS: usize = 2_000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckTablesArgs {
    /// Only this file (`db\units_tables\my_mod`); every table of the pack when absent.
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProblemKind {
    BrokenReference,
    DuplicateKey,
    EmptyKey,
    MissingLocalisation,
    UnreadableTable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Severity {
    Error,
    Warning,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OtherRow {
    pub file_path: String,
    pub row_index: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Problem {
    pub kind: ProblemKind,
    pub severity: Severity,
    pub file_path: String,
    /// Absent for a problem of the whole file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_index: Option<usize>,
    /// The cell to show, and its value. A problem that is not about one cell names the row's first key column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_name: Option<String>,
    pub value: String,
    /// The values of the row's key fields.
    pub row_key: String,
    /// `brokenReference`: the table (`units_tables`) and column that lack the value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<(String, String)>,
    /// `duplicateKey`: a row with the same key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_row: Option<OtherRow>,
    /// `missingLocalisation`: the loc key without a text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loc_key: Option<String>,
    /// `unreadableTable`: the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProblemCount {
    pub kind: ProblemKind,
    pub severity: Severity,
    pub count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckTablesResult {
    /// Errors first, then in file and row order. Capped per kind and severity.
    pub problems: Vec<Problem>,
    /// True numbers, whatever the list was cut to.
    pub counts: Vec<ProblemCount>,
    pub checked_files: usize,
    pub checked_rows: usize,
    /// Reference columns (`units_tables.key`) that could not be checked: the referenced table could not be read.
    pub unchecked_columns: Vec<String>,
    /// False when there was no localisation cache to look texts up in.
    pub localisation_checked: bool,
}

#[derive(Default)]
struct Report {
    problems: Vec<Problem>,
    counts: Vec<ProblemCount>,
}

impl Report {
    fn add(&mut self, problem: Problem) {
        let (kind, severity) = (problem.kind, problem.severity);
        let position = self.counts.iter().position(|count| (count.kind, count.severity) == (kind, severity));
        let position = position.unwrap_or_else(|| {
            self.counts.push(ProblemCount { kind, severity, count: 0 });
            self.counts.len() - 1
        });
        self.counts[position].count += 1;
        if self.counts[position].count <= MAX_LISTED {
            self.problems.push(problem);
        }
    }
}

/// The values of one column; `None` when they are not all known.
type Values = Rc<Option<HashSet<Vec<u16>>>>;
type ColumnKey = (String, String);

/// Answers a repeated question once per request.
struct Memo<K, V>(RefCell<HashMap<K, V>>);

impl<K: Hash + Eq + Clone, V: Clone> Memo<K, V> {
    fn new() -> Self {
        Self(RefCell::default())
    }

    fn get(&self, key: K, make: impl FnOnce() -> V) -> V {
        if let Some(value) = self.0.borrow().get(&key) {
            return value.clone();
        }
        let value = make();
        self.0.borrow_mut().insert(key, value.clone());
        value
    }
}

struct Checker<'a> {
    sources: &'a Sources<'a>,
    names: NameLookup<'a>,
    /// Every value a reference to the column may have, by `(table, column)`.
    targets: Memo<ColumnKey, Values>,
    vanilla: Memo<ColumnKey, Values>,
    vanilla_breaks: Memo<ColumnKey, bool>,
    vanilla_repeats_keys: Memo<String, bool>,
    vanilla_has_texts: Memo<ColumnKey, bool>,
}

/// An optional string without a value resolves to "0".
fn is_empty(field: &DbField, value: &[u16]) -> bool {
    value.is_empty() || (field.field_type == FieldType::OptionalStringU8 && value == [u16::from(b'0')])
}

fn is_text(field: &DbField) -> bool {
    matches!(field.field_type, FieldType::StringU8 | FieldType::StringU16 | FieldType::OptionalStringU8)
}

fn key_columns(version: &ViewVersion) -> Vec<usize> {
    (0..version.db.fields.len()).filter(|&column| version.db.fields[column].is_key).collect()
}

/// The full key of a row, or `None` when a cell is missing.
fn row_key(file: &ToolTable, row: usize, columns: &[usize]) -> Option<Vec<Vec<u16>>> {
    columns.iter().map(|&column| file.cell(row, column)).collect()
}

fn same_file(a: &str, b: &str) -> bool {
    a.replace('/', "\\").to_lowercase() == b.replace('/', "\\").to_lowercase()
}

impl<'a> Checker<'a> {
    fn new(sources: &'a Sources<'a>) -> Self {
        Self {
            sources,
            names: NameLookup::new(sources),
            targets: Memo::new(),
            vanilla: Memo::new(),
            vanilla_breaks: Memo::new(),
            vanilla_repeats_keys: Memo::new(),
            vanilla_has_texts: Memo::new(),
        }
    }

    fn problem(&self, file: &ToolTable, version: &ViewVersion, row: usize, kind: ProblemKind, severity: Severity) -> Problem {
        let keys = key_columns(version);
        let texts: Vec<String> = keys.iter().filter_map(|&column| file.cell_text(row, column)).collect();
        Problem {
            kind,
            severity,
            file_path: file.file_name.clone(),
            row_index: Some(row),
            column_name: keys.first().map(|&column| version.db.fields[column].name.clone()),
            value: texts.first().cloned().unwrap_or_default(),
            row_key: texts.join(", "),
            reference: None,
            other_row: None,
            loc_key: None,
            detail: None,
        }
    }

    /// `None` as well when only a part of the table could be read: the missing rows may hold the value.
    fn target_values(&self, table: &str, column: &str) -> Values {
        self.targets.get((table.to_owned(), column.to_owned()), || {
            let is_partial = self.sources.tables(table, ALL_ORIGINS).iter().any(|file| file.data.error.is_some());
            Rc::new(if is_partial { None } else { column_values(self.sources, table, column, ALL_ORIGINS) })
        })
    }

    fn vanilla_values(&self, table: &str, column: &str) -> Values {
        self.vanilla.get((table.to_owned(), column.to_owned()), || {
            Rc::new(column_values(self.sources, table, column, &[PackOrigin::Vanilla]))
        })
    }

    fn check_references(
        &self,
        table: &str,
        file: &ToolTable,
        version: &ViewVersion,
        report: &mut Report,
        unchecked: &mut Vec<String>,
    ) {
        for (column, field) in version.db.fields.iter().enumerate() {
            let Some([target, target_column, ..]) = field.is_reference.as_deref() else { continue };
            let target = format!("{target}_tables");
            let values = self.target_values(&target, target_column);
            let Some(values) = values.as_ref() else {
                let name = format!("{table}.{}", field.name);
                if file.row_count() > 0 && !unchecked.contains(&name) {
                    unchecked.push(name);
                }
                continue;
            };
            for row in 0..file.row_count() {
                let Some(value) = file.cell(row, column) else { continue };
                if is_empty(field, &value) || values.contains(&value) {
                    continue;
                }
                let vanilla = self.vanilla_values(table, &field.name);
                let Some(vanilla) = vanilla.as_ref() else { continue };
                if vanilla.contains(&value) {
                    continue;
                }
                let is_loose = self.vanilla_breaks.get((table.to_owned(), field.name.clone()), || {
                    vanilla.iter().any(|value| !is_empty(field, value) && !values.contains(value))
                });
                let severity = if is_loose { Severity::Warning } else { Severity::Error };
                report.add(Problem {
                    column_name: Some(field.name.clone()),
                    value: String::from_utf16_lossy(&value),
                    reference: Some((target.clone(), target_column.clone())),
                    ..self.problem(file, version, row, ProblemKind::BrokenReference, severity)
                });
            }
        }
    }

    fn check_empty_keys(&self, table: &str, file: &ToolTable, version: &ViewVersion, report: &mut Report) {
        let keys = key_columns(version);
        for row in 0..file.row_count() {
            let is_empty_at = |column: usize| {
                let field = &version.db.fields[column];
                is_text(field) && file.cell(row, column).is_some_and(|value| is_empty(field, &value))
            };
            let empty: Vec<usize> = keys.iter().copied().filter(|&column| is_empty_at(column)).collect();
            // A row without any key is one problem, not one per key field.
            let is_all_empty = empty.len() == keys.len();
            for &column in if is_all_empty { &empty[..empty.len().min(1)] } else { &empty[..] } {
                let field = &version.db.fields[column];
                // In a table whose key says what a row applies to, empty means "any": most such rows of vanilla and
                // of mods leave several key fields empty.
                let vanilla_does = || {
                    let values = self.vanilla_values(table, &field.name);
                    values.as_ref().as_ref().is_some_and(|values| values.iter().any(|value| is_empty(field, value)))
                };
                if !is_all_empty && vanilla_does() {
                    continue;
                }
                report.add(Problem {
                    column_name: Some(field.name.clone()),
                    value: file.cell_text(row, column).unwrap_or_default(),
                    ..self.problem(file, version, row, ProblemKind::EmptyKey, Severity::Error)
                });
            }
        }
    }

    /// Whether vanilla itself repeats a key inside one file: the schema's key fields are then not the whole key.
    fn vanilla_repeats_keys(&self, table: &str) -> bool {
        self.vanilla_repeats_keys.get(table.to_owned(), || {
            self.sources.tables(table, &[PackOrigin::Vanilla]).iter().any(|file| {
                let Some(version) = file.version(self.sources.schema(), table) else { return false };
                let keys = key_columns(version);
                let mut seen = HashSet::new();
                (0..file.row_count()).filter_map(|row| row_key(file, row, &keys)).any(|key| !seen.insert(key))
            })
        })
    }

    /// `files`: every file of the table in the pack. Only rows of `checked` (all files when `None`) are reported.
    fn check_duplicates(&self, table: &str, files: &[ToolTable], checked: Option<usize>, report: &mut Report) {
        // The first two rows of each key: enough to name another row for any of them.
        let mut rows: HashMap<Vec<Vec<u16>>, [Option<(usize, usize)>; 2]> = HashMap::new();
        for pass in 0..2 {
            for (index, file) in files.iter().enumerate() {
                let Some(version) = file.version(self.sources.schema(), table) else { continue };
                let keys = key_columns(version);
                if keys.is_empty() || (pass == 1 && checked.is_some_and(|checked| checked != index)) {
                    continue;
                }
                for row in 0..file.row_count() {
                    let Some(key) = row_key(file, row, &keys) else { continue };
                    if pass == 0 {
                        match rows.entry(key) {
                            Entry::Vacant(entry) => {
                                entry.insert([Some((index, row)), None]);
                            }
                            Entry::Occupied(mut entry) => {
                                entry.get_mut()[1].get_or_insert((index, row));
                            }
                        }
                        continue;
                    }
                    let Some([Some(first), Some(second)]) = rows.get(&key).copied() else { continue };
                    // The first row is the one the others are held against. It is reported itself only when the others
                    // are in a file that is not checked.
                    let other = if first != (index, row) {
                        first
                    } else if checked.is_some() && second.0 != index {
                        second
                    } else {
                        continue;
                    };
                    // Between two files the game takes the row of one of them, which can be meant.
                    let severity = if other.0 == index { Severity::Error } else { Severity::Warning };
                    if self.vanilla_repeats_keys(table) {
                        return;
                    }
                    let other_row = OtherRow { file_path: files[other.0].file_name.clone(), row_index: other.1 };
                    report.add(Problem {
                        other_row: Some(other_row),
                        ..self.problem(file, version, row, ProblemKind::DuplicateKey, severity)
                    });
                }
            }
        }
    }

    fn loc_entries(&self, table: &str, file: &ToolTable, version: &ViewVersion, row: usize) -> Vec<LocEntry> {
        self.names.row_entries(table, version, &|column| file.cell_text(row, column))
    }

    /// Whether nearly every vanilla row has a text for the field. Many localised fields are usually left out.
    fn vanilla_has_texts(&self, table: &str, field: &str) -> bool {
        self.vanilla_has_texts.get((table.to_owned(), field.to_owned()), || {
            let (mut looked_at, mut with_text) = (0usize, 0usize);
            for file in self.sources.tables(table, &[PackOrigin::Vanilla]) {
                let Some(version) = file.version(self.sources.schema(), table) else { continue };
                for row in (0..file.row_count()).step_by(file.row_count() / LOC_SAMPLE_ROWS + 1) {
                    for entry in self.loc_entries(table, &file, version, row).iter().filter(|entry| entry.field == field) {
                        looked_at += 1;
                        with_text += usize::from(entry.text.as_ref().is_some_and(|text| !text.is_empty()));
                    }
                }
            }
            looked_at > 0 && with_text * 100 >= looked_at * 98
        })
    }

    fn check_localisation(&self, table: &str, file: &ToolTable, version: &ViewVersion, report: &mut Report) {
        let keys = key_columns(version);
        if keys.is_empty() || version.localised_field_names().map_or(true, <[String]>::is_empty) {
            return;
        }
        let mut vanilla_keys: Option<HashSet<Vec<Vec<u16>>>> = None;
        for row in 0..file.row_count() {
            for entry in self.loc_entries(table, file, version, row) {
                // An empty text was put there on purpose: vanilla never leaves the entry out.
                if entry.text.is_some() || !self.vanilla_has_texts(table, &entry.field) {
                    continue;
                }
                let vanilla_keys = vanilla_keys.get_or_insert_with(|| self.vanilla_keys(table, version, &keys));
                if row_key(file, row, &keys).is_none_or(|key| vanilla_keys.contains(&key)) {
                    continue;
                }
                report.add(Problem {
                    loc_key: Some(entry.loc_key),
                    ..self.problem(file, version, row, ProblemKind::MissingLocalisation, Severity::Warning)
                });
            }
        }
    }

    /// The vanilla rows' values of the key fields of `version`, in its order.
    fn vanilla_keys(&self, table: &str, version: &ViewVersion, keys: &[usize]) -> HashSet<Vec<Vec<u16>>> {
        let mut found = HashSet::new();
        for file in self.sources.tables(table, &[PackOrigin::Vanilla]) {
            let Some(other) = file.version(self.sources.schema(), table) else { continue };
            let column_of = |name: &str| other.db.fields.iter().rposition(|field| field.name == name);
            let columns: Option<Vec<usize>> = keys.iter().map(|&key| column_of(&version.db.fields[key].name)).collect();
            let Some(columns) = columns else { continue };
            found.extend((0..file.row_count()).filter_map(|row| row_key(&file, row, &columns)));
        }
        found
    }
}

pub(crate) fn check_tables(sources: &Sources<'_>, args: &CheckTablesArgs) -> Result<CheckTablesResult, CommandError> {
    let checker = Checker::new(sources);
    let only_file = args.file_path.as_deref().map(|path| path.replace('/', "\\"));
    let tables = match &only_file {
        Some(path) => match parse_db_table_path(path) {
            Some(("db", table, _)) => vec![table.to_owned()],
            _ => return Err(CommandError::invalid_args(format!("Not a DB table: {path}"))),
        },
        None => {
            let current = sources.env.packs.iter().find(|pack| pack.origin == PackOrigin::Current);
            current.map(|pack| sources.table_names(&pack.path)).unwrap_or_default()
        }
    };

    let mut report = Report::default();
    let mut unchecked_columns = Vec::new();
    let (mut checked_files, mut checked_rows) = (0, 0);
    for table in &tables {
        let files = sources.tables(table, &[PackOrigin::Current]);
        let checked = match &only_file {
            Some(path) => match files.iter().position(|file| same_file(&file.file_name, path)) {
                Some(index) => Some(index),
                None => return Err(CommandError::invalid_args(format!("The pack has no file {path}"))),
            },
            None => None,
        };
        for (index, file) in files.iter().enumerate() {
            if checked.is_some_and(|checked| checked != index) {
                continue;
            }
            checked_files += 1;
            checked_rows += file.row_count();
            let version = file.version(sources.schema(), table);
            if file.data.error.is_some() || version.is_none() {
                report.add(Problem {
                    kind: ProblemKind::UnreadableTable,
                    severity: Severity::Warning,
                    file_path: file.file_name.clone(),
                    row_index: None,
                    column_name: None,
                    value: String::new(),
                    row_key: String::new(),
                    reference: None,
                    other_row: None,
                    loc_key: None,
                    detail: file.data.error.clone(),
                });
            }
            let Some(version) = version else { continue };
            checker.check_references(table, file, version, &mut report, &mut unchecked_columns);
            checker.check_empty_keys(table, file, version, &mut report);
            if checker.names.is_available() {
                checker.check_localisation(table, file, version, &mut report);
            }
        }
        checker.check_duplicates(table, &files, checked, &mut report);
    }

    let Report { mut problems, mut counts } = report;
    let order: HashMap<String, usize> =
        problems.iter().fold(HashMap::new(), |mut order, problem| {
            let next = order.len();
            order.entry(problem.file_path.clone()).or_insert(next);
            order
        });
    problems.sort_by_key(|problem| (problem.severity, order[&problem.file_path], problem.row_index));
    counts.sort_by_key(|count| count.severity);
    Ok(CheckTablesResult {
        problems,
        counts,
        checked_files,
        checked_rows,
        unchecked_columns,
        localisation_checked: checker.names.is_available(),
    })
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
