//! A request's session over a [`Store`]: diagnostics and completeness, and the effective DB files and rows, whose
//! first use is where their diagnostics are reported.
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rayon::prelude::*;

use whmm_core::collation;
use whmm_core::js::{cmp_utf16, number_to_string};

use super::store::{is_fatal, Store, TableData};
use super::Candidate;
use crate::error::{Code, Result};
use crate::object;
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};
use crate::tables::parse_db_table_path;
use crate::value::Value;

/// `AutomationDiagnostic`.
pub fn diagnostic_with(
    code: &str,
    message: impl Into<String>,
    severity: &str,
    path: Option<&str>,
) -> Value {
    let mut value = object!("code" => code, "message" => message.into(), "severity" => severity);
    if let Some(path) = path.filter(|path| !path.is_empty()) {
        value.set("path", path);
    }
    value
}

/// A warning.
pub fn diagnostic(code: &str, message: impl Into<String>, path: Option<&str>) -> Value {
    diagnostic_with(code, message, "warning", path)
}

/// `String(value ?? "")`.
pub fn js_text(value: &Value) -> String {
    match value {
        Value::Null | Value::Undefined => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Num(number) => number_to_string(*number),
        Value::Str(text) => text.clone(),
        Value::Utf16(units) => String::from_utf16_lossy(units),
        other => other.to_json(),
    }
}

/// `tableLogicalName`: `db\<table>` for a packed path in the live DB folder.
pub fn table_logical_name(path: &str) -> Option<String> {
    let key = pack_file_path_key(path);
    parse_db_table_path(&key)
        .filter(|parsed| parsed.folder == "db")
        .map(|parsed| canonical_table(&format!("db\\{}", parsed.name)))
}

/// `getCanonicalLogicalTableName`.
pub fn canonical_table(name: &str) -> String {
    let normalized = slashes(name).to_lowercase();
    let mut parts = normalized.split('\\');
    match (parts.next(), parts.next()) {
        (Some("db"), Some(table)) if !table.is_empty() => format!("db\\{table}"),
        _ => normalized,
    }
}

/// Every run of slashes as one backslash.
fn slashes(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '/' | '\\' if out.ends_with('\\') => {}
            '/' | '\\' => out.push('\\'),
            other => out.push(other),
        }
    }
    out
}

/// One row of a loaded DB file.
#[derive(Clone)]
pub struct RowRef {
    pub data: Arc<TableData>,
    pub file: Candidate,
    pub logical: Rc<str>,
    pub row_index: usize,
}

impl RowRef {
    pub fn cells(&self) -> &[Value] {
        &self.data.rows[self.row_index]
    }

    /// The value of a column; `Undefined` for a column the table does not have.
    pub fn get(&self, field: &str) -> &Value {
        self.data
            .column(field)
            .and_then(|column| self.cells().get(column))
            .unwrap_or(&Value::Undefined)
    }

    pub fn text(&self, field: &str) -> String {
        js_text(self.get(field))
    }

    /// The row object.
    pub fn value(&self) -> Value {
        Value::Obj(
            self.data
                .version
                .fields
                .iter()
                .zip(self.cells())
                .map(|(field, cell)| (field.name.clone(), cell.clone()))
                .collect(),
        )
    }

    /// The key columns and their values.
    pub fn keys(&self) -> Vec<(String, Value)> {
        self.data
            .version
            .fields
            .iter()
            .zip(self.cells())
            .filter(|(field, _)| field.is_key)
            .map(|(field, cell)| (field.name.clone(), cell.clone()))
            .collect()
    }

    pub fn id(&self, store: &Store) -> String {
        format!(
            "dbrow:{}::{}::{}",
            store.pack_path(self.file),
            pack_file_path_key(store.entry_name(self.file)),
            self.row_index
        )
    }

    /// `rowEvidence`.
    pub fn evidence(&self, store: &Store) -> Value {
        object!(
            "table" => &*self.logical,
            "packPath" => store.pack_path(self.file),
            "filePath" => store.entry_name(self.file),
            "rowIndex" => self.row_index,
            "row" => self.value(),
        )
    }

    /// `identity`: the key values of a row that has all of them.
    fn identity(&self) -> Option<String> {
        let keys = self.keys();
        let complete = !keys.is_empty() && keys.iter().all(|(_, value)| *value != Value::Null);
        complete.then(|| {
            let keys = keys
                .into_iter()
                .map(|(name, value)| Value::Arr(vec![Value::Str(name), value]))
                .collect();
            Value::Arr(vec![Value::from(&*self.logical), Value::Arr(keys)]).to_json()
        })
    }
}

type ColumnIndex = HashMap<String, Vec<usize>>;

/// The effective rows of a logical table.
pub struct Table {
    pub rows: Vec<RowRef>,
    exact: RefCell<HashMap<String, Rc<ColumnIndex>>>,
    folded: RefCell<HashMap<String, Rc<ColumnIndex>>>,
}

impl Table {
    fn new(rows: Vec<RowRef>) -> Self {
        Self {
            rows,
            exact: RefCell::default(),
            folded: RefCell::default(),
        }
    }

    fn index(
        &self,
        cache: &RefCell<HashMap<String, Rc<ColumnIndex>>>,
        field: &str,
        key: impl Fn(&Value) -> Option<String>,
    ) -> Rc<ColumnIndex> {
        if let Some(index) = cache.borrow().get(field) {
            return index.clone();
        }
        let mut index = ColumnIndex::new();
        for (position, row) in self.rows.iter().enumerate() {
            if let Some(key) = key(row.get(field)) {
                index.entry(key).or_default().push(position);
            }
        }
        let index = Rc::new(index);
        cache.borrow_mut().insert(field.to_string(), index.clone());
        index
    }

    /// `rows.filter((row) => row.row[field] === value)`.
    pub fn strict(&self, field: &str, value: &Value) -> Vec<RowRef> {
        let index = self.index(&self.exact, field, |cell| {
            (*cell != Value::Undefined).then(|| cell.to_json())
        });
        index.get(&value.to_json()).map_or_else(Vec::new, |found| {
            found.iter().map(|&at| self.rows[at].clone()).collect()
        })
    }

    /// The positions of the rows whose column is `value`, ignoring case.
    pub fn folded(&self, field: &str, value: &str) -> Vec<usize> {
        let index = self.index(&self.folded, field, |cell| {
            Some(js_text(cell).to_lowercase())
        });
        index
            .get(&value.to_lowercase())
            .cloned()
            .unwrap_or_default()
    }
}

/// A DB file that wins its path.
#[derive(Clone, Copy)]
pub struct DbFile {
    pub candidate: Candidate,
}

pub struct Session<'s, 'a> {
    pub store: &'s Store<'a>,
    pub complete: bool,
    pub diagnostics: Vec<Value>,
    files: HashMap<String, Rc<Vec<DbFile>>>,
    exact_rows: HashMap<String, Rc<Vec<RowRef>>>,
    tables: HashMap<String, Rc<Table>>,
}

fn same_schema(first: &TableData, next: &TableData) -> bool {
    first.is_loc == next.is_loc
        && first.version.version == next.version.version
        && first.version.fields.len() == next.version.fields.len()
        && first
            .version
            .fields
            .iter()
            .zip(&next.version.fields)
            .all(|(a, b)| a.name == b.name && a.field_type == b.field_type && a.is_key == b.is_key)
}

impl<'s, 'a> Session<'s, 'a> {
    pub fn new(store: &'s Store<'a>) -> Self {
        Self {
            store,
            complete: store.env.complete,
            diagnostics: store.env.diagnostics.clone(),
            files: HashMap::new(),
            exact_rows: HashMap::new(),
            tables: HashMap::new(),
        }
    }

    pub fn check(&self) -> Result<()> {
        self.store.context.cancel.check()
    }

    pub fn warn(&mut self, code: &str, message: impl Into<String>, path: Option<&str>) {
        self.diagnostics.push(diagnostic(code, message, path));
    }

    /// `getEffectiveDbFileRefs`.
    pub fn db_files(&mut self, logical: &str) -> Rc<Vec<DbFile>> {
        if let Some(files) = self.files.get(logical) {
            return files.clone();
        }
        let store = self.store;
        // By path key, in the order the paths were first seen.
        let mut paths: Vec<Vec<Candidate>> = Vec::new();
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for &candidate in store.env.db_files.get(logical) {
            let key = pack_file_path_key(store.entry_name(candidate));
            let position = *by_key.entry(key).or_insert(paths.len());
            if position == paths.len() {
                paths.push(Vec::new());
            }
            paths[position].push(candidate);
        }
        let mut files = Vec::new();
        for refs in paths {
            let highest = refs.last().map(|c| c.provider);
            let mut top = refs.iter().filter(|c| Some(c.provider) == highest);
            let Some(&first) = top.next() else { continue };
            let ambiguous = top.next().is_some();
            let count = 1 + usize::from(ambiguous) + top.count();
            let name = store.entry_name(first).to_string();
            if refs.len() > count {
                self.diagnostics.push(diagnostic_with(
                    "SHADOWED_DB_FILE",
                    "A higher-priority pack supplies this DB file path",
                    "info",
                    Some(&name),
                ));
            }
            if ambiguous {
                self.complete = false;
                self.warn(
                    "AMBIGUOUS_DB_FILE",
                    "DB path occurs more than once in the winning pack and was excluded from row resolution",
                    Some(&name),
                );
                continue;
            }
            files.push(DbFile { candidate: first });
        }
        let files = Rc::new(files);
        self.files.insert(logical.to_string(), files.clone());
        files
    }

    /// `loadExactDbFileRows`: the rows of the winning provider of one packed DB file path.
    pub fn exact_rows(&mut self, packed_path: &str) -> Result<Rc<Vec<RowRef>>> {
        let path = pack_file_path_key(&normalize_internal_pack_path(packed_path)?);
        if let Some(rows) = self.exact_rows.get(&path) {
            return Ok(rows.clone());
        }
        let store = self.store;
        let mut rows = Vec::new();
        if let Some(logical) = table_logical_name(&path) {
            let found = self
                .db_files(&logical)
                .iter()
                .find(|file| pack_file_path_key(store.entry_name(file.candidate)) == path)
                .copied();
            if let Some(file) = found {
                match store.table(file.candidate) {
                    Ok(data) if !data.is_loc => {
                        let data: Arc<TableData> = data;
                        let logical: Rc<str> = logical.into();
                        rows = (0..data.rows.len())
                            .map(|row_index| RowRef {
                                data: data.clone(),
                                file: file.candidate,
                                logical: logical.clone(),
                                row_index,
                            })
                            .collect();
                    }
                    Ok(_) => {}
                    Err(error) if is_fatal(&error) => return Err(error),
                    Err(error) => {
                        self.complete = false;
                        let code = match error.code {
                            Code::Unsupported => "UNSUPPORTED_DB_TABLE",
                            _ => "INVALID_DB_TABLE",
                        };
                        let name = store.entry_name(file.candidate).to_string();
                        self.warn(code, error.message, Some(&name));
                    }
                }
            }
        }
        let rows = Rc::new(rows);
        self.exact_rows.insert(path, rows.clone());
        Ok(rows)
    }

    /// Decodes the files of the tables in parallel; the sequential loads that follow then find them.
    pub fn prefetch(&self, logical: &[String]) {
        let store = self.store;
        let files: Vec<Candidate> = logical
            .iter()
            .filter(|name| !self.tables.contains_key(*name))
            .flat_map(|name| store.env.db_files.get(name).iter().copied())
            .collect();
        files.par_iter().for_each(|&file| {
            if !store.context.cancel.is_cancelled() {
                // A failure is reported by the load that follows.
                let _ = store.table(file);
            }
        });
    }

    /// `loadEffectiveDbRows`.
    pub fn table(&mut self, logical_table: &str) -> Result<Rc<Table>> {
        let canonical = canonical_table(logical_table);
        if let Some(table) = self.tables.get(&canonical) {
            return Ok(table.clone());
        }
        let store = self.store;
        let mut parsed = Vec::new();
        for file in self.db_files(&canonical).iter() {
            let rows = self.exact_rows(store.entry_name(file.candidate))?;
            if !rows.is_empty() {
                parsed.push((file.candidate, rows));
            }
        }
        for index in 1..parsed.len() {
            if !same_schema(&parsed[0].1[0].data, &parsed[index].1[0].data) {
                self.complete = false;
                let name = store.entry_name(parsed[index].0).to_string();
                self.warn(
                    "DB_SCHEMA_MISMATCH",
                    format!("DB table files for {canonical} use different schemas"),
                    Some(&name),
                );
            }
        }

        let normalized = |row: &RowRef| slashes(store.entry_name(row.file)).to_lowercase();
        let mut rows: Vec<RowRef> = Vec::new();
        let mut winners: Vec<RowRef> = Vec::new();
        let mut by_identity: HashMap<String, usize> = HashMap::new();
        for (_, values) in &parsed {
            for item in values.iter() {
                self.check()?;
                let Some(identity) = item.identity() else {
                    rows.push(item.clone());
                    continue;
                };
                match by_identity.get(&identity) {
                    Some(&at) => {
                        if cmp_utf16(&normalized(item), &normalized(&winners[at])).is_lt() {
                            winners[at] = item.clone();
                        }
                    }
                    None => {
                        by_identity.insert(identity, winners.len());
                        winners.push(item.clone());
                    }
                }
            }
        }
        rows.append(&mut winners);
        rows.sort_by(|left, right| {
            left.file
                .provider
                .cmp(&right.file.provider)
                .then_with(|| match left.file.entry == right.file.entry {
                    true => std::cmp::Ordering::Equal,
                    false => collation::compare(
                        store.entry_name(left.file),
                        store.entry_name(right.file),
                    ),
                })
                .then_with(|| left.row_index.cmp(&right.row_index))
        });
        let table = Rc::new(Table::new(rows));
        self.tables.insert(canonical, table.clone());
        Ok(table)
    }
}
