//! The DB and loc rows that differ between the changed tables, and which unit evidence shows each of them.
use std::collections::{HashMap, HashSet};

use super::{payload, Packs, Record, Status};
use crate::context::Context;
use crate::error::{Code, Result};
use crate::object;
use crate::policy::pack_file_path_key;
use crate::references::rows::{canonical_table, diagnostic, js_text};
use crate::references::units::UnitRecord;
use crate::tables::{load_packed_table, parse_db_table_path, table_rows};
use crate::value::Value;

pub(super) const BEFORE: usize = 0;
pub(super) const AFTER: usize = 1;

/// `SemanticRowDelta`.
pub(super) struct Delta {
    pub table: String,
    pub status: &'static str,
    pub identity: Value,
    pub key_fields: Vec<String>,
    /// The file and pack of each side the row is on.
    pub files: [Option<(String, String)>; 2],
    row_index: usize,
    pub changed_fields: Vec<String>,
}

impl Delta {
    /// The sides whose evidence can show the row.
    fn sides(&self) -> &'static [usize] {
        match self.status {
            "changed" => &[BEFORE, AFTER],
            "added" => &[AFTER],
            _ => &[BEFORE],
        }
    }

    fn is_loc(&self) -> bool {
        self.table.starts_with("loc:")
    }
}

/// `logicalTableForEntry`.
fn logical_table(name: &str) -> Option<String> {
    let normalized = pack_file_path_key(name);
    if normalized.ends_with(".loc") {
        return Some(format!("loc:{normalized}"));
    }
    parse_db_table_path(&normalized)
        .filter(|parsed| parsed.folder == "db")
        .map(|parsed| canonical_table(&format!("db\\{}", parsed.name)))
}

/// The rows of one table by their identity.
struct Identified {
    fields: Vec<String>,
    rows: Vec<Vec<Value>>,
    order: Vec<String>,
    groups: HashMap<String, Group>,
}

struct Group {
    identity: Value,
    key_fields: Vec<String>,
    /// The row indexes with this identity.
    rows: Vec<usize>,
}

fn identified(context: &Context, packs: &Packs, side: usize, entry: usize) -> Result<Identified> {
    let pack = match side {
        BEFORE => &packs.before,
        _ => &packs.after,
    };
    let name = &pack.entry(entry).name;
    let loaded = load_packed_table(name, &payload(context, pack, entry)?)?;
    let rows = table_rows(&loaded)?;
    let fields: Vec<String> = loaded
        .version
        .fields
        .iter()
        .map(|f| f.name.clone())
        .collect();
    let keys: Vec<(String, Option<usize>)> = match loaded.is_loc {
        true => vec![("key".to_string(), fields.iter().position(|f| f == "key"))],
        false => loaded
            .version
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| field.is_key)
            .map(|(column, field)| (field.name.clone(), Some(column)))
            .collect(),
    };
    let mut order = Vec::new();
    let mut groups: HashMap<String, Group> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        if index & 255 == 0 {
            context.cancel.check()?;
        }
        let usable = !keys.is_empty()
            && keys
                .iter()
                .all(|(_, column)| column.is_some_and(|column| row[column] != Value::Null));
        let identity = match usable {
            true => Value::Obj(
                keys.iter()
                    .filter_map(|(name, column)| {
                        column.map(|column| (name.clone(), row[column].clone()))
                    })
                    .collect(),
            ),
            false => object!("rowIndex" => index),
        };
        let key = identity.to_json();
        match groups.get_mut(&key) {
            Some(group) => group.rows.push(index),
            None => {
                order.push(key.clone());
                let key_fields = match usable {
                    true => keys.iter().map(|(name, _)| name.clone()).collect(),
                    false => Vec::new(),
                };
                groups.insert(
                    key,
                    Group {
                        identity,
                        key_fields,
                        rows: vec![index],
                    },
                );
            }
        }
    }
    Ok(Identified {
        fields,
        rows,
        order,
        groups,
    })
}

fn cell<'r>(table: &'r Identified, row: usize, field: &str) -> Option<&'r Value> {
    let column = table.fields.iter().position(|f| f == field)?;
    table.rows.get(row)?.get(column)
}

/// `semanticRowsForPair`.
fn pair(
    context: &Context,
    packs: &Packs,
    before: Option<usize>,
    after: Option<usize>,
    diagnostics: &mut Vec<Value>,
) -> Result<Vec<Delta>> {
    let before_name = before.map(|at| packs.before.entry(at).name.as_str());
    let after_name = after.map(|at| packs.after.entry(at).name.as_str());
    let old_table = before_name.and_then(logical_table);
    let new_table = after_name.and_then(logical_table);
    if old_table.is_some() && new_table.is_some() && old_table != new_table {
        return Ok(Vec::new());
    }
    let Some(table) = new_table.or(old_table) else {
        return Ok(Vec::new());
    };
    let name = after_name.or(before_name);
    let loaded = before
        .map(|at| identified(context, packs, BEFORE, at))
        .transpose()
        .and_then(|old| {
            let new = after
                .map(|at| identified(context, packs, AFTER, at))
                .transpose()?;
            Ok((old, new))
        });
    let (old, new) = match loaded {
        Ok(loaded) => loaded,
        Err(error) if matches!(error.code, Code::Cancelled | Code::IoAccess) => return Err(error),
        Err(error) => {
            diagnostics.push(diagnostic(
                "AFFECTED_UNITS_TABLE_DELTA_UNAVAILABLE",
                error.message,
                name,
            ));
            return Ok(Vec::new());
        }
    };
    let side_file = |side: usize| -> Option<(String, String)> {
        match side {
            BEFORE => before_name.map(|n| (n.to_string(), packs.before.path().to_string())),
            _ => after_name.map(|n| (n.to_string(), packs.after.path().to_string())),
        }
    };
    let mut keys: Vec<&String> = old.iter().flat_map(|t| &t.order).collect();
    keys.extend(new.iter().flat_map(|t| &t.order).filter(|key| {
        !old.as_ref()
            .is_some_and(|old| old.groups.contains_key(*key))
    }));
    let mut deltas = Vec::new();
    for (scanned, key) in keys.into_iter().enumerate() {
        if scanned & 255 == 0 {
            context.cancel.check()?;
        }
        let a = old.as_ref().and_then(|t| Some((t, t.groups.get(key)?)));
        let b = new.as_ref().and_then(|t| Some((t, t.groups.get(key)?)));
        if a.is_some_and(|(_, g)| g.rows.len() > 1) || b.is_some_and(|(_, g)| g.rows.len() > 1) {
            diagnostics.push(diagnostic(
                "AFFECTED_UNITS_DUPLICATE_ROW_KEY",
                format!("Duplicate row identity in {table}; unit correlation may be incomplete"),
                name,
            ));
            continue;
        }
        let Some((_, source)) = b.or(a) else { continue };
        let (status, files, changed_fields) = match (a, b) {
            (None, Some((new, _))) => ("added", [None, side_file(AFTER)], new.fields.clone()),
            (Some((old, _)), None) => ("removed", [side_file(BEFORE), None], old.fields.clone()),
            (Some((old, a)), Some((new, b))) => {
                let text = |t: &Identified, row: usize, field: &str| {
                    cell(t, row, field).map(Value::to_json)
                };
                let mut fields = old.fields.clone();
                fields.extend(
                    new.fields
                        .iter()
                        .filter(|f| !old.fields.contains(f))
                        .cloned(),
                );
                let same_layout = old.fields == new.fields;
                if same_layout
                    && Value::Arr(old.rows[a.rows[0]].clone()).to_json()
                        == Value::Arr(new.rows[b.rows[0]].clone()).to_json()
                {
                    continue;
                }
                fields.retain(|f| text(old, a.rows[0], f) != text(new, b.rows[0], f));
                ("changed", [side_file(BEFORE), side_file(AFTER)], fields)
            }
            (None, None) => continue,
        };
        deltas.push(Delta {
            table: table.clone(),
            status,
            identity: source.identity.clone(),
            key_fields: source.key_fields.clone(),
            files,
            row_index: source.rows[0],
            changed_fields,
        });
    }
    Ok(deltas)
}

/// The row differences of all changed tables.
pub(super) fn collect(
    context: &Context,
    packs: &Packs,
    records: &[Record],
    diagnostics: &mut Vec<Value>,
) -> Result<Vec<Delta>> {
    let mut deltas = Vec::new();
    for record in records {
        context.cancel.check()?;
        if record.status == Status::Identical {
            continue;
        }
        deltas.extend(pair(
            context,
            packs,
            record.before.as_ref().map(|s| s.entry),
            record.after.as_ref().map(|s| s.entry),
            diagnostics,
        )?);
    }
    Ok(deltas)
}

/// The deltas of one file of one side, looked up by what a row of evidence says about itself.
#[derive(Default)]
struct FileIndex {
    /// Loc rows by their key, and DB rows by table and position or key values.
    rows: HashMap<String, Vec<usize>>,
    /// The key columns the DB deltas of the file are told apart by.
    key_fields: Vec<Vec<String>>,
}

fn loc_lookup(key: &Value) -> String {
    format!("L\0{}", key.to_json())
}

fn position_lookup(table: &str, row: &Value) -> String {
    format!("I\0{table}\0{}", row.to_json())
}

fn key_lookup<'v>(
    table: &str,
    fields: &[String],
    value: impl Fn(&str) -> Option<&'v Value>,
) -> String {
    let mut out = format!("K\0{table}");
    for field in fields {
        out.push('\0');
        out.push_str(field);
        out.push('\0');
        match value(field) {
            Some(value) => out.push_str(&value.to_json()),
            None => out.push('\u{1}'),
        }
    }
    out
}

fn physical(path: &str) -> String {
    let resolved = crate::policy::resolve(path);
    match cfg!(windows) {
        true => resolved.to_lowercase(),
        false => resolved,
    }
}

/// Finds which deltas the evidence of each unit of one side shows. The Node tools compare every delta with every
/// evidence row of every unit, normalizing both paths each time, which is where their half hour goes.
pub(super) struct Matcher<'d> {
    deltas: &'d [Delta],
    side: usize,
    files: HashMap<String, FileIndex>,
    /// Loc deltas by key, for the unit's own name.
    loc_keys: HashMap<String, Vec<usize>>,
    /// Normalized forms of the strings evidence repeats.
    file_keys: HashMap<String, String>,
    packs: HashMap<String, String>,
    /// `(delta, side, unit)` of every match.
    pub found: Vec<(usize, usize, usize)>,
    unit: usize,
}

impl<'d> Matcher<'d> {
    pub(super) fn new(deltas: &'d [Delta], side: usize) -> Self {
        let mut files: HashMap<String, FileIndex> = HashMap::new();
        let mut loc_keys: HashMap<String, Vec<usize>> = HashMap::new();
        for (position, delta) in deltas.iter().enumerate() {
            if !delta.sides().contains(&side) {
                continue;
            }
            let Some((file, _)) = &delta.files[side] else {
                continue;
            };
            let index = files.entry(pack_file_path_key(file)).or_default();
            let lookup = if delta.is_loc() {
                let key = delta
                    .identity
                    .get("key")
                    .cloned()
                    .unwrap_or(Value::from(""));
                loc_keys.entry(js_text(&key)).or_default().push(position);
                loc_lookup(&key)
            } else {
                let table = pack_file_path_key(&delta.table);
                match delta.key_fields.is_empty() {
                    true => position_lookup(&table, &Value::from(delta.row_index)),
                    false => {
                        if !index.key_fields.contains(&delta.key_fields) {
                            index.key_fields.push(delta.key_fields.clone());
                        }
                        key_lookup(&table, &delta.key_fields, |field| delta.identity.get(field))
                    }
                }
            };
            index.rows.entry(lookup).or_default().push(position);
        }
        Self {
            deltas,
            side,
            files,
            loc_keys,
            file_keys: HashMap::new(),
            packs: HashMap::new(),
            found: Vec::new(),
            unit: 0,
        }
    }

    fn same_pack(&mut self, delta: usize, pack: &str) -> bool {
        let Some((_, wanted)) = &self.deltas[delta].files[self.side] else {
            return false;
        };
        if wanted.is_empty() {
            return true;
        }
        let packs = &mut self.packs;
        let mut resolved = |path: &str| match packs.get(path) {
            Some(found) => found.clone(),
            None => {
                let found = physical(path);
                packs.insert(path.to_string(), found.clone());
                found
            }
        };
        resolved(wanted) == resolved(pack)
    }

    fn file_key(&mut self, path: &str) -> String {
        match self.file_keys.get(path) {
            Some(key) => key.clone(),
            None => {
                let key = pack_file_path_key(path);
                self.file_keys.insert(path.to_string(), key.clone());
                key
            }
        }
    }

    fn evidence(&mut self, record: &Value, matched: &mut HashSet<usize>) {
        let Some(Value::Str(path)) = record.get("filePath") else {
            return;
        };
        let key = self.file_key(path);
        let Some(index) = self.files.get(&key) else {
            return;
        };
        let row = record.get("row");
        let mut candidates = Vec::new();
        let mut add = |lookup: String| {
            if let Some(found) = index.rows.get(&lookup) {
                candidates.extend_from_slice(found);
            }
        };
        if let Some(value) = row.and_then(|row| row.get("key")) {
            add(loc_lookup(value));
        }
        if let Some(Value::Str(table)) = record.get("table") {
            let table = pack_file_path_key(table);
            if let Some(index) = record.get("rowIndex") {
                add(position_lookup(&table, index));
            }
            if let Some(row) = row {
                for fields in &index.key_fields {
                    add(key_lookup(&table, fields, |field| row.get(field)));
                }
            }
        }
        if candidates.is_empty() {
            return;
        }
        let pack = match record.get("packPath") {
            Some(Value::Str(pack)) => Some(pack.clone()),
            _ => None,
        };
        for delta in candidates {
            let wanted = self.deltas[delta].files[self.side]
                .as_ref()
                .is_some_and(|(_, pack)| !pack.is_empty());
            let same = match &pack {
                Some(pack) => self.same_pack(delta, pack),
                None => !wanted,
            };
            if same {
                matched.insert(delta);
            }
        }
    }

    /// The next unit of the side, with its evidence.
    pub(super) fn unit(&mut self, unit: &UnitRecord, evidence: &[Value]) {
        let position = self.unit;
        self.unit += 1;
        let mut matched = HashSet::new();
        if let Some(candidates) = self.loc_keys.get(&unit.loc_key).cloned() {
            let text = |key: &str| match unit.loc_evidence.get(key) {
                Some(Value::Str(text)) if !text.is_empty() => Some(text.clone()),
                _ => None,
            };
            if let (Some(file), Some(pack)) = (text("filePath"), text("packPath")) {
                let file = self.file_key(&file);
                for delta in candidates {
                    let same_file = self.deltas[delta].files[self.side]
                        .as_ref()
                        .is_some_and(|(path, _)| pack_file_path_key(path) == file);
                    if same_file && self.same_pack(delta, &pack) {
                        matched.insert(delta);
                    }
                }
            }
        }
        for record in evidence {
            self.evidence(record, &mut matched);
        }
        let side = self.side;
        self.found
            .extend(matched.into_iter().map(|delta| (delta, side, position)));
    }
}
